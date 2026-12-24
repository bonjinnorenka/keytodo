//! ステートレスなMCP(Streamable HTTP)の必要な部分だけの実装。
//!
//! 2つの世代に対応する。
//!
//! - 2025-11-25以前: `initialize` でバージョンを交渉する。エラーはHTTP 200で返す。
//! - 2026-07-28: `_meta` とヘッダーでリクエストごとにバージョンを伝える。ハンドシェイクの代わりに
//!   `server/discover` があり、エラーの一部はHTTP 400・404で返す。
//!
//! セッション、サーバーからの通知、ストリーミングには対応しない。

use std::sync::Arc;

use async_trait::async_trait;
use base64::{Engine, prelude::BASE64_STANDARD};
use http::{Uri, uri::Authority};
use runbridge::{Error, Handler, Request, Response};
use serde_json::{Map, Value, json};

use crate::{HttpConfig, Token, tools::Tools};

const MODERN: &str = "2026-07-28";
const LATEST_LEGACY: &str = "2025-11-25";
const VERSIONS: [&str; 5] = [
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    LATEST_LEGACY,
    MODERN,
];

const VERSION_HEADER: &str = "mcp-protocol-version";
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
#[cfg(not(target_arch = "wasm32"))]
const INTERNAL_ERROR: i32 = -32603;
const HEADER_MISMATCH: i32 = -32020;
const UNSUPPORTED_VERSION: i32 = -32022;

pub(crate) struct McpHandler {
    tools: Arc<Tools>,
    allowed_hosts: Vec<String>,
    allowed_origins: Vec<String>,
    token: Option<Token>,
}

/// JSON-RPCのエラー応答。
struct Failure {
    status: u16,
    code: i32,
    message: String,
    data: Option<Value>,
}

impl Failure {
    fn new(status: u16, code: i32, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            data: None,
        }
    }

    fn header_mismatch(message: impl Into<String>) -> Self {
        Self::new(400, HEADER_MISMATCH, message)
    }
}

#[async_trait]
impl Handler for McpHandler {
    async fn handle(&self, request: Request) -> Result<Response, Error> {
        Ok(self.respond(request).await.unwrap_or_else(|early| early))
    }
}

impl McpHandler {
    pub fn new(tools: Tools, http: &HttpConfig) -> Self {
        Self {
            tools: Arc::new(tools),
            allowed_hosts: http.allowed_hosts.clone(),
            allowed_origins: http.allowed_origins.clone(),
            token: http.token.clone(),
        }
    }

    /// `Err` は本文を解釈する前に拒否した応答。
    async fn respond(&self, request: Request) -> Result<Response, Response> {
        self.check_source(&request)?;
        self.check_token(&request)?;
        check_media_types(&request)?;

        let body = request.body.as_deref().unwrap_or_default();
        let message: Value = serde_json::from_slice(body).map_err(|e| {
            let failure = Failure::new(400, PARSE_ERROR, format!("Parse error: {e}"));
            failure_response(None, failure)
        })?;
        let id = message
            .get("id")
            .filter(|id| id.is_string() || id.is_number())
            .cloned();
        let invalid = |message: &str| {
            let failure = Failure::new(400, INVALID_REQUEST, message);
            failure_response(id.clone(), failure)
        };
        let method = message.get("method").and_then(Value::as_str);
        let Some(method) = method.filter(|_| message["jsonrpc"] == "2.0") else {
            let is_response = message.get("result").or(message.get("error")).is_some();
            return Err(invalid(if is_response {
                "stateless server does not accept JSON-RPC responses"
            } else {
                "Invalid request: unrecognized JSON-RPC message"
            }));
        };
        let params = match message.get("params") {
            // 省略する代わりにnullを送るクライアントもある。
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(params)) => params.clone(),
            Some(_) => return Err(invalid("Invalid request: params must be an object")),
        };
        if message.get("id").is_some() && id.is_none() {
            return Err(invalid("Invalid request: id must be a string or a number"));
        }

        let fail = |failure| failure_response(id.clone(), failure);
        check_headers(&request, method, &params, id.is_some()).map_err(fail)?;
        // 通知には応答しない。
        let Some(id) = id.clone() else {
            return Ok(Response::new(202));
        };
        Ok(match self.dispatch(&request, method, params).await {
            Ok(result) => json_response(
                200,
                &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            ),
            Err(failure) => failure_response(Some(id), failure),
        })
    }

    /// DNSリバインディングを防ぐため、HostとOriginを確認する。
    fn check_source(&self, request: &Request) -> Result<(), Response> {
        let any_host = self.allowed_hosts.iter().any(|host| host == "*");
        if !any_host {
            let host = request
                .header("host")
                .and_then(|host| host.parse::<Authority>().ok())
                .ok_or_else(|| text_response(400, "Bad Request: missing or invalid Host header"))?;
            if !self
                .allowed_hosts
                .iter()
                .any(|allowed| host_matches(allowed, &host))
            {
                log::warn!("rejected request: Host {:?} is not allowed", host.as_str());
                return Err(text_response(403, "Forbidden: Host header is not allowed"));
            }
        }
        if let Some(origin) = request.header("origin")
            && !self
                .allowed_origins
                .iter()
                .any(|allowed| origin_matches(allowed, origin))
        {
            log::warn!("rejected request: Origin {origin:?} is not allowed");
            return Err(text_response(
                403,
                "Forbidden: Origin header is not allowed",
            ));
        }
        Ok(())
    }

    fn check_token(&self, request: &Request) -> Result<(), Response> {
        let Some(token) = &self.token else {
            return Ok(());
        };
        let authorized = request
            .header("authorization")
            .and_then(|value| value.split_once(' '))
            .is_some_and(|(scheme, value)| {
                scheme.eq_ignore_ascii_case("bearer") && token.matches(value.trim())
            });
        if authorized {
            return Ok(());
        }
        log::warn!("rejected request: missing or invalid bearer token");
        Err(text_response(401, "Unauthorized").with_header("WWW-Authenticate", "Bearer"))
    }

    async fn dispatch(
        &self,
        request: &Request,
        method: &str,
        params: Map<String, Value>,
    ) -> Result<Value, Failure> {
        // ハンドシェイクは `_meta` の有無によらず旧世代として扱う。
        if method == "initialize" {
            return self.initialize(&params);
        }
        let meta = params.get("_meta");
        let version = meta.and_then(|meta| meta[META_VERSION].as_str());
        let header = request.header(VERSION_HEADER);
        let needs_meta =
            method == "server/discover" || header.is_some_and(|version| version >= MODERN);
        match version {
            None if needs_meta => {
                return Err(Failure::new(
                    400,
                    INVALID_PARAMS,
                    format!(
                        "Invalid params: request _meta requires {META_VERSION} and {META_CAPABILITIES}"
                    ),
                ));
            }
            None => return self.invoke(method, params).await,
            Some(_) => {}
        }

        // ここからは、リクエストごとにバージョンを指定するクライアント。
        let version = version.unwrap_or_default().to_string();
        if header != Some(version.as_str()) {
            return Err(Failure::header_mismatch(format!(
                "MCP-Protocol-Version header does not match request _meta protocolVersion ({version})"
            )));
        }
        if !VERSIONS.contains(&version.as_str()) {
            return Err(Failure {
                data: Some(json!({ "requested": version, "supported": VERSIONS })),
                ..Failure::new(400, UNSUPPORTED_VERSION, "Unsupported protocol version")
            });
        }
        let modern = version.as_str() >= MODERN;
        if modern && !meta.is_some_and(|meta| meta[META_CAPABILITIES].is_object()) {
            return Err(Failure::new(
                400,
                INVALID_PARAMS,
                format!("Invalid params: request _meta requires {META_CAPABILITIES}"),
            ));
        }

        let result = match method {
            "server/discover" => Ok(self.discover()),
            // 2026-07-28で廃止された。
            "ping" if modern => Err(method_not_found(method)),
            _ => self.invoke(method, params).await,
        };
        match result {
            Ok(mut result) => {
                if modern {
                    result["resultType"] = json!("complete");
                    if method == "tools/list" {
                        result["ttlMs"] = json!(0);
                        result["cacheScope"] = json!("public");
                    }
                }
                Ok(result)
            }
            Err(mut failure) => {
                if failure.code == METHOD_NOT_FOUND {
                    failure.status = 404;
                }
                Err(failure)
            }
        }
    }

    /// 両世代に共通するメソッド。
    async fn invoke(&self, method: &str, mut params: Map<String, Value>) -> Result<Value, Failure> {
        match method {
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": self.tools.definitions() })),
            "tools/call" => {
                let arguments = match params.remove("arguments") {
                    None | Some(Value::Null) => Map::new(),
                    Some(Value::Object(arguments)) => arguments,
                    Some(_) => {
                        return Err(Failure::new(
                            200,
                            INVALID_PARAMS,
                            "arguments must be an object",
                        ));
                    }
                };
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                self.call_tool(name, Value::Object(arguments))
                    .await?
                    .ok_or_else(|| Failure::new(200, INVALID_PARAMS, "tool not found"))
            }
            _ => Err(method_not_found(method)),
        }
    }

    /// Toolを別のタスクで実行する。接続が切れるとサーバーはこのfutureを破棄するが、
    /// 移動や削除を途中で止めるとタスクが重複して残るため、最後まで実行する。
    #[cfg(not(target_arch = "wasm32"))]
    async fn call_tool(&self, name: String, arguments: Value) -> Result<Option<Value>, Failure> {
        let tools = self.tools.clone();
        tokio::spawn(async move { tools.call(&name, arguments).await })
            .await
            .map_err(|_| Failure::new(500, INTERNAL_ERROR, "tool execution failed"))
    }

    #[cfg(target_arch = "wasm32")]
    async fn call_tool(&self, name: String, arguments: Value) -> Result<Option<Value>, Failure> {
        Ok(self.tools.call(&name, arguments).await)
    }

    fn initialize(&self, params: &Map<String, Value>) -> Result<Value, Failure> {
        let requested = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .ok_or_else(|| Failure::new(200, INVALID_PARAMS, "protocolVersion is required"))?;
        // 2026-07-28にはハンドシェイクがないので、旧世代の最新を返す。
        let version = if VERSIONS.contains(&requested) && requested < MODERN {
            requested
        } else {
            LATEST_LEGACY
        };
        Ok(json!({
            "protocolVersion": version,
            "capabilities": { "tools": {} },
            "serverInfo": server_info(),
            "instructions": self.tools.instructions(),
        }))
    }

    fn discover(&self) -> Value {
        json!({
            "supportedVersions": VERSIONS,
            "capabilities": { "tools": {} },
            "instructions": self.tools.instructions(),
            "ttlMs": 0,
            "cacheScope": "private",
            "_meta": { META_SERVER_INFO: server_info() },
        })
    }
}

fn server_info() -> Value {
    json!({ "name": "keytodo", "version": env!("CARGO_PKG_VERSION") })
}

fn method_not_found(method: &str) -> Failure {
    Failure::new(200, METHOD_NOT_FOUND, method)
}

fn check_media_types(request: &Request) -> Result<(), Response> {
    let essence = |value: &str| {
        value
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
    };
    let accepted: Vec<String> = request
        .headers
        .get_all("accept")
        .iter()
        .flat_map(|value| value.split(','))
        .map(essence)
        .collect();
    let accepts = |media: &str| accepted.iter().any(|value| value == media);
    if !accepts("application/json") || !accepts("text/event-stream") {
        return Err(text_response(
            406,
            "Not Acceptable: Client must accept both application/json and text/event-stream",
        ));
    }
    if request.header("content-type").map(essence).as_deref() != Some("application/json") {
        return Err(text_response(
            415,
            "Unsupported Media Type: Content-Type must be application/json",
        ));
    }
    Ok(())
}

/// 本文を見ずに振り分ける中継器のため、ヘッダーは本文と一致しなければならない。
fn check_headers(
    request: &Request,
    method: &str,
    params: &Map<String, Value>,
    is_request: bool,
) -> Result<(), Failure> {
    if request.headers.get_all(VERSION_HEADER).len() > 1 {
        return Err(Failure::header_mismatch(
            "duplicate mcp-protocol-version header",
        ));
    }
    let header = request.header(VERSION_HEADER);
    if method == "initialize" {
        let body = params.get("protocolVersion").and_then(Value::as_str);
        if header.is_some() && header != body {
            return Err(Failure::new(
                400,
                INVALID_REQUEST,
                "MCP-Protocol-Version header does not match params.protocolVersion",
            ));
        }
        // ハンドシェイクでは省略できるが、付けるなら一致しなければならない。
        if header.is_some_and(|version| version >= MODERN)
            && request.headers.contains_key("Mcp-Method")
        {
            require_header(request, "Mcp-Method", method)?;
        }
        return Ok(());
    }
    let per_request = is_request
        && params
            .get("_meta")
            .is_some_and(|meta| meta[META_VERSION].is_string());
    // バージョンを `_meta` で指定する場合は、未対応の版も後で専用のエラーにする。
    if let Some(version) = header
        && !per_request
        && !VERSIONS.contains(&version)
    {
        return Err(Failure::new(
            400,
            INVALID_REQUEST,
            format!("Unsupported MCP-Protocol-Version: {version}"),
        ));
    }
    if header.is_none_or(|version| version < MODERN) {
        return Ok(());
    }

    require_header(request, "Mcp-Method", method)?;
    if method == "tools/call" {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        require_header(request, "Mcp-Name", name)?;
    }
    Ok(())
}

fn require_header(request: &Request, name: &str, expected: &str) -> Result<(), Failure> {
    let values = request.headers.get_all(name);
    let [value] = values[..] else {
        return Err(Failure::header_mismatch(format!(
            "exactly one {name} header is required"
        )));
    };
    if decode_header(value).as_deref() != Some(expected) {
        return Err(Failure::header_mismatch(format!(
            "{name} header does not match the request body"
        )));
    }
    Ok(())
}

/// ヘッダーに直接書けない値は `=?base64?...?=` で送られる。
fn decode_header(value: &str) -> Option<String> {
    match value
        .strip_prefix("=?base64?")
        .and_then(|value| value.strip_suffix("?="))
    {
        Some(encoded) => String::from_utf8(BASE64_STANDARD.decode(encoded).ok()?).ok(),
        None => Some(value.to_string()),
    }
}

fn bare_host(host: &str) -> String {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

/// ポートを省略した許可値は、どのポートにも一致する。
fn host_matches(allowed: &str, host: &Authority) -> bool {
    let (name, port) = match allowed.parse::<Authority>() {
        Ok(allowed) => (bare_host(allowed.host()), allowed.port_u16()),
        // `::1` のように括弧のないIPv6アドレス。
        Err(_) => (bare_host(allowed), None),
    };
    name == bare_host(host.host()) && port.is_none_or(|port| host.port_u16() == Some(port))
}

/// ポートを省略した許可値、または `:*` は、どのポートにも一致する。
fn origin_matches(allowed: &str, origin: &str) -> bool {
    if origin.eq_ignore_ascii_case("null") {
        return allowed.eq_ignore_ascii_case("null");
    }
    let parse = |value: &str| {
        let uri = value.parse::<Uri>().ok()?;
        let authority = uri.authority()?;
        Some((
            uri.scheme_str()?.to_ascii_lowercase(),
            bare_host(authority.host()),
            authority.port_u16(),
        ))
    };
    let allowed = allowed.strip_suffix(":*").unwrap_or(allowed);
    let (Some((scheme, host, port)), Some(origin)) = (parse(allowed), parse(origin)) else {
        return false;
    };
    // 既定のポートはOriginから省略される。
    let default = match scheme.as_str() {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    };
    scheme == origin.0
        && host == origin.1
        && port.is_none_or(|port| origin.2.or(default) == Some(port))
}

fn json_response(status: u16, body: &Value) -> Response {
    Response::new(status)
        .with_header("Content-Type", "application/json")
        .with_body(body.to_string())
}

fn text_response(status: u16, body: &'static str) -> Response {
    Response::new(status)
        .with_header("Content-Type", "text/plain")
        .with_body(body)
}

fn failure_response(id: Option<Value>, failure: Failure) -> Response {
    let mut body = json!({
        "jsonrpc": "2.0",
        "error": { "code": failure.code, "message": failure.message },
    });
    if let Some(id) = id {
        body["id"] = id;
    }
    if let Some(data) = failure.data {
        body["error"]["data"] = data;
    }
    json_response(failure.status, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_origins_match_with_optional_ports() {
        let host = |value: &str| value.parse::<Authority>().unwrap();
        for (allowed, actual, expected) in [
            ("localhost", "LOCALHOST:8080", true),
            ("::1", "[::1]:8080", true),
            ("a.example:443", "a.example:443", true),
            ("a.example:443", "a.example", false),
            ("a.example", "b.a.example", false),
        ] {
            assert_eq!(
                host_matches(allowed, &host(actual)),
                expected,
                "{allowed} {actual}"
            );
        }
        for (allowed, origin, expected) in [
            ("https://a.example", "https://a.example:8443", true),
            ("https://a.example:443", "https://a.example", true),
            ("https://a.example:*", "https://a.example:1", true),
            ("https://a.example", "http://a.example", false),
            ("null", "null", true),
            ("https://a.example", "null", false),
        ] {
            assert_eq!(
                origin_matches(allowed, origin),
                expected,
                "{allowed} {origin}"
            );
        }
    }
}
