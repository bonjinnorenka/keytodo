//! 障害を注入できるインメモリのS3互換サーバー。
//!
//! 署名の正しさは実ストレージに対する `tests/storage.rs` で検証する。

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::Bytes,
    extract::{Request, State},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use jiff::{Timestamp, ToSpan};
use keytodo_core::{Credentials, KeyTodo, S3Config};
use tokio::sync::{mpsc, oneshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Put,
    Copy,
    Get,
    Delete,
    List,
}

#[derive(Clone, Copy, Debug)]
pub enum Fault {
    /// 何もせず指定のステータスを返す。
    Status(u16),
    /// HTTP 200の本文でエラーを返す。
    ErrorInBody,
    /// COPYヘッダーを無視し、空のオブジェクトをPUTしたものとして扱う。
    IgnoreCopyHeader,
    /// COPYは成功させるが、応答にCopyObjectResultを含めない。
    CopyWithoutResult,
    /// 続きがあると示しながら、continuation tokenを返さない。
    TruncateWithoutToken,
}

#[derive(Default)]
pub struct Inner {
    pub objects: BTreeMap<String, (Vec<u8>, Timestamp)>,
    pub log: Vec<Op>,
    /// (対象の操作, 残り回数, 障害)
    faults: Vec<(Op, usize, Fault)>,
    ticks: i64,
    frozen: bool,
    /// 設定すると、全リクエストがテスト側の許可を待ってから処理される。
    gate: Option<mpsc::UnboundedSender<(String, Op, oneshot::Sender<()>)>>,
}

#[derive(Clone, Default)]
pub struct FakeS3(pub Arc<Mutex<Inner>>);

impl FakeS3 {
    pub async fn start() -> (Self, S3Config) {
        let fake = Self::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(handle).with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = S3Config::new(
            endpoint,
            "test",
            "bucket",
            Credentials {
                access_key_id: "key".into(),
                secret_access_key: "secret".into(),
                session_token: None,
            },
        );
        (fake, config)
    }

    pub async fn start_default() -> (Self, KeyTodo) {
        let (fake, config) = Self::start().await;
        (fake, KeyTodo::new(&config).unwrap())
    }

    pub fn fail(&self, op: Op, times: usize, fault: Fault) {
        self.0.lock().unwrap().faults.push((op, times, fault));
    }

    /// LastModifiedを進めず、秒精度による同時刻を再現する。
    pub fn freeze_clock(&self) {
        self.0.lock().unwrap().frozen = true;
    }

    /// `a` と `b` (アクセスキーが "a" と "b" のクライアント)を1リクエストずつ交互に進める。
    ///
    /// 両方が待っている時点で次に進める側を `schedule` から順に選び(trueならb)、
    /// 使い切った後はaを選ぶ。実際に行った選択を返す。両方とも読み取りなら、
    /// どちらを先に進めても結果は同じなので選択の対象にしない。
    pub async fn interleave<A, B>(
        &self,
        a: impl Future<Output = A>,
        b: impl Future<Output = B>,
        schedule: &[bool],
    ) -> Vec<bool> {
        let (sender, mut arrivals) = mpsc::unbounded_channel();
        self.0.lock().unwrap().gate = Some(sender);
        let (mut a, mut b) = (std::pin::pin!(a), std::pin::pin!(b));
        let mut done = [false; 2];
        let mut waiting: [Option<(Op, oneshot::Sender<()>)>; 2] = [None, None];
        let mut choices = Vec::new();
        while !(done[0] && done[1]) {
            if (0..2).all(|i| done[i] || waiting[i].is_some()) {
                let is_read = |op: Op| matches!(op, Op::List | Op::Get);
                let next = if let [Some((a, _)), Some((b, _))] = &waiting
                    && !(is_read(*a) && is_read(*b))
                {
                    let choice = schedule.get(choices.len()).copied().unwrap_or(false);
                    choices.push(choice);
                    usize::from(choice)
                } else {
                    usize::from(waiting[0].is_none())
                };
                waiting[next].take().unwrap().1.send(()).unwrap();
            }
            tokio::select! {
                _ = &mut a, if !done[0] => done[0] = true,
                _ = &mut b, if !done[1] => done[1] = true,
                Some((client, op, permit)) = arrivals.recv() => {
                    waiting[usize::from(client == "b")] = Some((op, permit));
                }
            }
        }
        self.0.lock().unwrap().gate = None;
        choices
    }

    pub fn insert(&self, key: &str, body: &str) {
        let mut inner = self.0.lock().unwrap();
        let now = inner.now();
        inner.objects.insert(key.into(), (body.into(), now));
    }

    pub fn keys(&self) -> Vec<String> {
        self.0.lock().unwrap().objects.keys().cloned().collect()
    }

    pub fn take_log(&self) -> Vec<Op> {
        std::mem::take(&mut self.0.lock().unwrap().log)
    }
}

impl Inner {
    fn now(&mut self) -> Timestamp {
        if !self.frozen {
            self.ticks += 1;
        }
        Timestamp::from_second(1_800_000_000).unwrap() + self.ticks.seconds()
    }
}

fn error(status: u16, code: &str) -> Response {
    let body = format!(
        "<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>injected</Message></Error>"
    );
    (StatusCode::from_u16(status).unwrap(), body).into_response()
}

async fn handle(State(fake): State<FakeS3>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body: Bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    assert!(parts.headers.contains_key("authorization"));
    if parts.method == Method::PUT {
        assert!(parts.headers.contains_key("content-length"));
    }
    let key = parts
        .uri
        .path()
        .strip_prefix("/bucket/")
        .unwrap()
        .to_string();
    let copy_source = parts.headers.get("x-amz-copy-source").map(|v| {
        v.to_str()
            .unwrap()
            .strip_prefix("bucket/")
            .unwrap()
            .to_string()
    });
    let op = match (&parts.method, &copy_source) {
        (&Method::PUT, Some(_)) => Op::Copy,
        (&Method::PUT, None) => Op::Put,
        (&Method::DELETE, _) => Op::Delete,
        (&Method::GET, _) if key.is_empty() => Op::List,
        _ => Op::Get,
    };

    let gate = fake.0.lock().unwrap().gate.clone();
    if let Some(gate) = gate {
        let authorization = parts.headers["authorization"].to_str().unwrap();
        let client = authorization.split(['=', '/']).nth(1).unwrap();
        let (permit, permitted) = oneshot::channel();
        gate.send((client.to_string(), op, permit)).unwrap();
        permitted.await.unwrap();
    }

    let mut inner = fake.0.lock().unwrap();
    inner.log.push(op);
    // ファイル名の上限に由来する、MinIO等の制限。
    if op != Op::List && key.split('/').any(|segment| segment.len() > 255) {
        return error(400, "KeyTooLongError");
    }
    let fault = inner
        .faults
        .iter_mut()
        .find(|(target, times, _)| *target == op && *times > 0)
        .map(|entry| {
            entry.1 -= 1;
            entry.2
        });
    match fault {
        Some(Fault::Status(status)) => {
            let code = if status == 501 {
                "NotImplemented"
            } else {
                "InternalError"
            };
            return error(status, code);
        }
        Some(Fault::ErrorInBody) => return error(200, "InternalError"),
        Some(Fault::IgnoreCopyHeader) => {
            let now = inner.now();
            inner.objects.insert(key, (vec![], now));
            return StatusCode::OK.into_response();
        }
        Some(Fault::CopyWithoutResult) => {
            let Some((body, _)) = inner.objects.get(&copy_source.unwrap()).cloned() else {
                return error(404, "NoSuchKey");
            };
            let now = inner.now();
            inner.objects.insert(key, (body, now));
            return StatusCode::OK.into_response();
        }
        Some(Fault::TruncateWithoutToken) => {
            return "<ListBucketResult><IsTruncated>true</IsTruncated></ListBucketResult>"
                .into_response();
        }
        None => {}
    }

    match op {
        Op::Put => {
            let now = inner.now();
            inner.objects.insert(key, (body.to_vec(), now));
            StatusCode::OK.into_response()
        }
        Op::Copy => {
            let Some((body, _)) = inner.objects.get(&copy_source.unwrap()).cloned() else {
                return error(404, "NoSuchKey");
            };
            let now = inner.now();
            inner.objects.insert(key, (body, now));
            format!("<CopyObjectResult><LastModified>{now}</LastModified></CopyObjectResult>")
                .into_response()
        }
        Op::Get => match inner.objects.get(&key) {
            Some((body, _)) => body.clone().into_response(),
            None => error(404, "NoSuchKey"),
        },
        Op::Delete => {
            inner.objects.remove(&key);
            StatusCode::NO_CONTENT.into_response()
        }
        Op::List => {
            // テストで使うprefixとキーに必要なのは "/" の復号だけである。
            let query: BTreeMap<&str, String> = parts
                .uri
                .query()
                .unwrap()
                .split('&')
                .map(|pair| pair.split_once('=').unwrap())
                .map(|(k, v)| (k, v.replace("%2F", "/")))
                .collect();
            let limit: usize = query.get("max-keys").map_or(1000, |v| v.parse().unwrap());
            let after = query.get("continuation-token").cloned().unwrap_or_default();
            let matching: Vec<_> = inner
                .objects
                .iter()
                .filter(|(k, _)| k.starts_with(&query["prefix"]) && **k > after)
                .collect();
            let page = &matching[..matching.len().min(limit)];
            let truncated = page.len() < matching.len();
            let mut xml = format!(
                "<ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><IsTruncated>{truncated}</IsTruncated>"
            );
            for (key, (body, modified)) in page {
                xml += &format!(
                    "<Contents><Key>{key}</Key><LastModified>{modified}</LastModified><Size>{}</Size></Contents>",
                    body.len()
                );
            }
            if truncated {
                xml += &format!(
                    "<NextContinuationToken>{}</NextContinuationToken>",
                    page.last().unwrap().0
                );
            }
            (xml + "</ListBucketResult>").into_response()
        }
    }
}
