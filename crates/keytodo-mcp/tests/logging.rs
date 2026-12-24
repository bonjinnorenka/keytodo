//! ログとエラー応答にタスクの内容や認証情報が出ないことを確認する。
//! ロガーはプロセス全体で共有されるため、専用のファイルに置く。

use std::sync::Mutex;

use keytodo_core::{Credentials, KeyTodo, S3Config};
use keytodo_mcp::{HttpConfig, router};
use runbridge::{Method, Request, RunBridge};
use serde_json::{Value, json};

static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 実際に使うロガーと同じ条件で選別する。
struct Capture(env_logger::Logger);

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        if !self.0.matches(record) {
            return;
        }
        let line = format!("{} {}: {}", record.level(), record.target(), record.args());
        LINES.lock().unwrap().push(line);
    }
    fn flush(&self) {}
}

/// リクエストのパスとタスク名をエラーの本文に含めて返す、行儀の悪いストレージ。
async fn echoing_storage() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = vec![0; 16384];
            let length = stream.read(&mut buffer).await.unwrap();
            let request = String::from_utf8_lossy(&buffer[..length]);
            let body = format!(
                "<Error><Code>Bad</Code><Message>secret-task {}</Message></Error>",
                request.replace(['<', '>', '&'], " ")
            );
            let response = format!(
                "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    endpoint
}

async fn call(endpoint: &str, tool: &str, arguments: Value) -> Value {
    let credentials = Credentials {
        access_key_id: "secret-access-id".into(),
        secret_access_key: "secret-access-key".into(),
        session_token: Some("secret-session-token".into()),
    };
    let config = S3Config::new(endpoint, "test", "bucket", credentials);
    let http = HttpConfig {
        host: "127.0.0.1".into(),
        port: 0,
        allowed_hosts: vec!["localhost".into()],
        allowed_origins: vec![],
        token: None,
        allow_unauthenticated: false,
    };
    let todo = KeyTodo::new(&config).unwrap();
    let app = RunBridge::builder()
        .router(router(todo, config.time_zone.clone(), &http))
        .build();
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let request = Request::new(Method::POST, "/mcp".into())
        .with_header("Host", "localhost")
        .with_header("Content-Type", "application/json")
        .with_header("Accept", "application/json, text/event-stream")
        .with_body(body.to_string());
    let response = app.handle_request(request).await;
    serde_json::from_slice(response.body.as_ref().unwrap()).unwrap()
}

async fn reject_foreign_sources() {
    let credentials = Credentials {
        access_key_id: "id".into(),
        secret_access_key: "key".into(),
        session_token: None,
    };
    let config = S3Config::new("http://127.0.0.1:1", "test", "bucket", credentials);
    let http = HttpConfig {
        host: "127.0.0.1".into(),
        port: 0,
        allowed_hosts: vec!["localhost".into()],
        allowed_origins: vec![],
        token: None,
        allow_unauthenticated: false,
    };
    let todo = KeyTodo::new(&config).unwrap();
    let app = RunBridge::builder()
        .router(router(todo, config.time_zone.clone(), &http))
        .build();
    let request = |host: &str| Request::new(Method::POST, "/mcp".into()).with_header("Host", host);
    let host = app.handle_request(request("todo.example.com")).await;
    let origin = request("localhost").with_header("Origin", "https://app.example.com");
    let origin = app.handle_request(origin).await;
    assert_eq!((host.status, origin.status), (403, 403));
}

#[tokio::test]
async fn logs_and_responses_contain_no_task_content_or_credentials() {
    log::set_boxed_logger(Box::new(Capture(keytodo_mcp::logger("trace").build()))).unwrap();
    log::set_max_level(log::LevelFilter::Trace);

    let storage = echoing_storage().await;
    let task =
        json!({ "name": "secret-task", "category": "secret-task", "description": "secret-task" });
    for (endpoint, tool, arguments, code) in [
        (
            "http://127.0.0.1:1",
            "create_task",
            task.clone(),
            "storage_error",
        ),
        (storage.as_str(), "create_task", task, "storage_error"),
        (storage.as_str(), "list_tasks", json!({}), "storage_error"),
        (
            storage.as_str(),
            "create_task",
            json!({ "name": "a", "due": "secret-task" }),
            "invalid_input",
        ),
        (
            storage.as_str(),
            "get_task",
            json!({ "id": "secret-task" }),
            "invalid_input",
        ),
    ] {
        let response = call(endpoint, tool, arguments).await;
        let error = &response["result"]["structuredContent"]["error"];
        assert_eq!(error["code"], code, "{response}");
        // 入力値の誤りは、呼び出し元が渡した値をそのまま示してよい。
        if code == "storage_error" {
            assert_no_secrets(&response.to_string());
        }
    }

    reject_foreign_sources().await;

    let lines = std::mem::take(&mut *LINES.lock().unwrap());
    // 許可の設定漏れに気付けるよう、拒否した値を残す。
    for rejected in [
        r#"Host "todo.example.com" is not allowed"#,
        r#"Origin "https://app.example.com" is not allowed"#,
    ] {
        assert!(
            lines.iter().any(|line| line.contains(rejected)),
            "{rejected}"
        );
    }
    let failures = lines
        .iter()
        .filter(|line| line.contains("tool call failed"));
    assert_eq!(failures.count(), 5);
    for line in lines.iter() {
        assert_no_secrets(line);
    }
}

fn assert_no_secrets(text: &str) {
    // "c2VjcmV0LXRhc2s" はBase64URLの "secret-task"。
    for secret in ["secret-", "c2VjcmV0LXRhc2s", "Signature="] {
        assert!(!text.contains(secret), "leaked {secret:?}: {text}");
    }
}
