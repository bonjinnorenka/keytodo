//! KeyTodoが必要とする操作だけを備えた、最小限のS3クライアント。

use jiff::Timestamp;
use quick_xml::{Reader, events::Event};
use reqwest::{Client, Method, StatusCode, Url};
use serde::{Deserialize, de::DeserializeOwned};

use crate::{
    AddressingStyle, CopyMode, Credentials, Error, Result, S3Config,
    sigv4::{SigningRequest, sign, uri_encode},
};

const CONTENT_TYPE: &str = "text/plain; charset=utf-8";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Object {
    pub key: String,
    pub last_modified: Timestamp,
}

#[derive(Debug, Clone)]
pub(crate) struct S3Client {
    http: Client,
    /// `https://host[:port]`
    origin: String,
    host: String,
    /// バケットまでのエンコード済みパス。末尾の `/` は含まない。
    base_path: String,
    bucket: String,
    region: String,
    credentials: Credentials,
    copy_mode: CopyMode,
    list_page_size: Option<u16>,
}

enum CopyOutcome {
    Copied(Option<Timestamp>),
    /// 非対応として明示的に拒否された。コピー先には何も書かれていない。
    Rejected(Error),
    /// 成功応答だがCOPYの結果を含まない。COPYヘッダーが無視され、
    /// コピー先に空のオブジェクトが作られた可能性がある。
    Ignored,
}

impl S3Client {
    pub fn new(config: &S3Config) -> Result<Self> {
        let invalid = |message: String| Error::Config(message);
        let url = Url::parse(&config.endpoint)
            .map_err(|e| invalid(format!("invalid endpoint {:?}: {e}", config.endpoint)))?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid(
                "endpoint must be an http(s) URL without credentials, query or fragment".into(),
            ));
        }
        for (name, value) in [
            ("region", &config.region),
            ("bucket", &config.bucket),
            ("access key", &config.credentials.access_key_id),
            ("secret key", &config.credentials.secret_access_key),
        ] {
            if value.is_empty() {
                return Err(invalid(format!("{name} must not be empty")));
            }
        }
        if !config
            .bucket
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
            || matches!(config.bucket.as_str(), "." | "..")
        {
            return Err(invalid(format!("invalid bucket name: {:?}", config.bucket)));
        }

        let mut host = url.host_str().unwrap_or_default().to_string();
        let mut base_path = url.path().trim_end_matches('/').to_string();
        match config.addressing_style {
            AddressingStyle::Path => base_path = format!("{base_path}/{}", config.bucket),
            AddressingStyle::VirtualHosted => {
                if host.starts_with('[') || host.parse::<std::net::Ipv4Addr>().is_ok() {
                    return Err(invalid(
                        "virtual-hosted-style requires a host name, not an IP address".into(),
                    ));
                }
                host = format!("{}.{host}", config.bucket);
            }
        }
        if let Some(port) = url.port() {
            host = format!("{host}:{port}");
        }

        let http = Client::builder().timeout(config.timeout);
        // 署名はホストとパスに結び付くため、リダイレクト先には追従できない。
        let http = http.redirect(reqwest::redirect::Policy::none());
        let http = http
            .build()
            .map_err(|e| invalid(format!("failed to build HTTP client: {e}")))?;

        Ok(Self {
            http,
            origin: format!("{}://{host}", url.scheme()),
            host,
            base_path,
            bucket: config.bucket.clone(),
            region: config.region.clone(),
            credentials: config.credentials.clone(),
            copy_mode: config.copy_mode,
            list_page_size: config.list_page_size,
        })
    }

    /// 2xxの本文を返す。それ以外はエラーにする。
    async fn send(
        &self,
        operation: &'static str,
        method: Method,
        key: &str,
        mut query: Vec<(&str, String)>,
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
    ) -> Result<Vec<u8>> {
        query.sort_unstable();
        let query = query
            .iter()
            .map(|(k, v)| format!("{}={}", uri_encode(k, false), uri_encode(v, false)))
            .collect::<Vec<_>>()
            .join("&");
        let path = format!("{}/{}", self.base_path, uri_encode(key, true));
        let headers = sign(
            SigningRequest {
                method: method.as_str(),
                host: &self.host,
                path: &path,
                query: &query,
                headers,
                body: &body,
            },
            &self.credentials,
            &self.region,
            Timestamp::now(),
        );

        let separator = if query.is_empty() { "" } else { "?" };
        let mut request = self.http.request(
            method.clone(),
            format!("{}{path}{separator}{query}", self.origin),
        );
        for (name, value) in headers {
            request = request.header(name, value);
        }
        if method == Method::PUT {
            // 本文が空のPUTでもContent-Lengthを必須とするストレージがある。
            request = request
                .header(reqwest::header::CONTENT_LENGTH, body.len())
                .body(body);
        }

        let transport = |source| Error::Transport { operation, source };
        let response = request.send().await.map_err(transport)?;
        let status = response.status();
        let body = response.bytes().await.map_err(transport)?.to_vec();
        if status.is_success() {
            Ok(body)
        } else {
            Err(storage_error(operation, status, &body))
        }
    }

    pub async fn put(&self, key: &str, body: Vec<u8>) -> Result<()> {
        let headers = vec![("content-type", CONTENT_TYPE.to_string())];
        self.send("PUT", Method::PUT, key, vec![], headers, body)
            .await
            .map(drop)
    }

    pub async fn get(&self, key: &str) -> Result<Vec<u8>> {
        self.send("GET", Method::GET, key, vec![], vec![], vec![])
            .await
    }

    /// 対象が既に存在しない場合も成功とする。
    pub async fn delete(&self, key: &str) -> Result<()> {
        match self
            .send("DELETE", Method::DELETE, key, vec![], vec![], vec![])
            .await
        {
            Err(e) if is_no_such_key(&e) => Ok(()),
            result => result.map(drop),
        }
    }

    /// 全ページを取得する。途中で失敗した場合に部分的な結果は返さない。
    pub async fn list(&self, prefix: &str) -> Result<Vec<Object>> {
        let mut objects = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut query = vec![
                ("list-type", "2".to_string()),
                ("prefix", prefix.to_string()),
            ];
            if let Some(size) = self.list_page_size {
                query.push(("max-keys", size.to_string()));
            }
            if let Some(token) = &token {
                query.push(("continuation-token", token.clone()));
            }
            let body = self
                .send("LIST", Method::GET, "", query, vec![], vec![])
                .await?;
            let page: ListBucketResult = parse_xml("LIST", "ListBucketResult", &body)?;
            for item in page.contents {
                objects.push(Object {
                    last_modified: parse_timestamp("LIST", &item.last_modified)?,
                    key: item.key,
                });
            }
            if !page.is_truncated {
                return Ok(objects);
            }
            // 欠けた一覧を完全なものとして返さず、同じページの繰り返しにも陥らないようにする。
            let next = page.next_continuation_token.filter(|t| !t.is_empty());
            if next.is_none() || next == token {
                return Err(Error::InvalidResponse {
                    operation: "LIST",
                    message: "truncated listing without a new continuation token".into(),
                });
            }
            token = next;
        }
    }

    /// `source` を `destination` に複製する。Okなら複製の成功を確認済みで、元を削除してよい。
    pub async fn copy(&self, source: &str, destination: &str) -> Result<Option<Timestamp>> {
        if self.copy_mode == CopyMode::GetPut {
            return self.get_put(source, destination).await;
        }
        let auto = self.copy_mode == CopyMode::Auto;
        match self.native_copy(source, destination).await? {
            CopyOutcome::Copied(last_modified) => Ok(last_modified),
            CopyOutcome::Rejected(_) if auto => self.get_put(source, destination).await,
            CopyOutcome::Rejected(error) => Err(error),
            CopyOutcome::Ignored => {
                let result = if auto {
                    self.get_put(source, destination).await
                } else {
                    Err(Error::InvalidResponse {
                        operation: "COPY",
                        message: "response does not contain CopyObjectResult".into(),
                    })
                };
                if result.is_err() {
                    // 空のオブジェクトが残ると、LastModifiedが新しいため正しいデータより優先されてしまう。
                    let _ = self.delete(destination).await;
                }
                result
            }
        }
    }

    async fn get_put(&self, source: &str, destination: &str) -> Result<Option<Timestamp>> {
        let body = self.get(source).await?;
        self.put(destination, body).await?;
        Ok(None)
    }

    async fn native_copy(&self, source: &str, destination: &str) -> Result<CopyOutcome> {
        let headers = vec![(
            "x-amz-copy-source",
            format!("{}/{}", self.bucket, uri_encode(source, true)),
        )];
        let body = match self
            .send("COPY", Method::PUT, destination, vec![], headers, vec![])
            .await
        {
            Ok(body) => body,
            Err(e) if is_unsupported(&e) => return Ok(CopyOutcome::Rejected(e)),
            Err(e) => return Err(e),
        };
        // COPYはHTTP 200でも本文でエラーを返すことがある。
        match root_element(&body).as_deref() {
            Some("CopyObjectResult") => {
                let result: CopyObjectResult = parse_xml("COPY", "CopyObjectResult", &body)?;
                Ok(CopyOutcome::Copied(
                    result.last_modified.and_then(|value| value.parse().ok()),
                ))
            }
            Some("Error") => {
                let error = storage_error("COPY", StatusCode::OK, &body);
                if is_unsupported(&error) {
                    Ok(CopyOutcome::Rejected(error))
                } else {
                    Err(error)
                }
            }
            _ => Ok(CopyOutcome::Ignored),
        }
    }
}

pub(crate) fn is_no_such_key(error: &Error) -> bool {
    matches!(error, Error::Storage { status: 404, code, .. } if code != "NoSuchBucket")
}

fn is_unsupported(error: &Error) -> bool {
    matches!(error, Error::Storage { status, code, .. }
        if matches!(status, 405 | 501) || matches!(code.as_str(), "NotImplemented" | "MethodNotAllowed"))
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ListBucketResult {
    #[serde(default)]
    contents: Vec<ListItem>,
    is_truncated: bool,
    next_continuation_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ListItem {
    key: String,
    last_modified: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CopyObjectResult {
    last_modified: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct ErrorBody {
    code: String,
    message: String,
}

fn root_element(body: &[u8]) -> Option<String> {
    let mut reader = Reader::from_reader(body);
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer).ok()? {
            Event::Start(e) | Event::Empty(e) => {
                return Some(e.local_name().as_ref().to_owned());
            }
            Event::Eof => return None,
            _ => buffer.clear(),
        }
    }
}

fn parse_xml<T: DeserializeOwned>(
    operation: &'static str,
    expected_root: &str,
    body: &[u8],
) -> Result<T> {
    if root_element(body).as_deref() != Some(expected_root) {
        return Err(Error::InvalidResponse {
            operation,
            message: format!("response is not {expected_root}"),
        });
    }
    quick_xml::de::from_reader(body).map_err(|e| Error::InvalidResponse {
        operation,
        message: e.to_string(),
    })
}

fn parse_timestamp(operation: &'static str, value: &str) -> Result<Timestamp> {
    value.parse().map_err(|e| Error::InvalidResponse {
        operation,
        message: format!("invalid LastModified {value:?}: {e}"),
    })
}

fn storage_error(operation: &'static str, status: StatusCode, body: &[u8]) -> Error {
    let detail: ErrorBody = parse_xml(operation, "Error", body).unwrap_or_default();
    Error::Storage {
        operation,
        status: status.as_u16(),
        code: detail.code,
        message: detail.message,
    }
}
