//! RunBridge経由でMCPのリクエストを処理するテスト。

use keytodo_core::{Credentials, KeyTodo, S3Config};
use keytodo_mcp::{HttpConfig, router};
use runbridge::{Error, Method, Middleware, Next, Request, Response, RunBridge};
use serde_json::{Value, json};

const LATEST: &str = "2026-07-28";
const LEGACY: &str = "2025-06-18";

fn s3_config(endpoint: &str) -> S3Config {
    let credentials = Credentials {
        access_key_id: "id".into(),
        secret_access_key: "secret".into(),
        session_token: None,
    };
    let mut config = S3Config::new(endpoint, "test", "bucket", credentials);
    config.time_zone = jiff::tz::TimeZone::get("Asia/Tokyo").unwrap();
    config
}

fn mcp_router(config: &S3Config) -> runbridge::Router {
    let http = HttpConfig {
        host: "127.0.0.1".into(),
        port: 0,
        allowed_hosts: vec!["localhost".into()],
        allowed_origins: vec![],
    };
    router(
        KeyTodo::new(config).unwrap(),
        config.time_zone.clone(),
        &http,
    )
}

/// ストレージに到達しないテスト用。
fn offline_app() -> RunBridge {
    RunBridge::builder()
        .router(mcp_router(&s3_config("http://127.0.0.1:1")))
        .build()
}

fn request(version: &str, method: &str, mut params: Value) -> Request {
    let mut request = Request::new(Method::POST, "/mcp".into())
        .with_header("Host", "localhost:8080")
        .with_header("Content-Type", "application/json")
        .with_header("Accept", "application/json, text/event-stream")
        .with_header("MCP-Protocol-Version", version);
    if version == LATEST {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": version,
            "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        request = request.with_header("Mcp-Method", method);
        if let Some(name) = params["name"].as_str() {
            request = request.with_header("Mcp-Name", name);
        }
    }
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    request.with_body(body.to_string())
}

fn body(response: &Response) -> Value {
    serde_json::from_slice(response.body.as_ref().unwrap())
        .unwrap_or_else(|e| panic!("{e}: {response:?}"))
}

/// (isError, structuredContent)
async fn call(app: &RunBridge, version: &str, tool: &str, arguments: Value) -> (bool, Value) {
    let params = json!({ "name": tool, "arguments": arguments });
    let response = app
        .handle_request(request(version, "tools/call", params))
        .await;
    assert_eq!(response.status, 200, "{response:?}");
    let result = body(&response)["result"].clone();
    (
        result["isError"].as_bool().unwrap(),
        result["structuredContent"].clone(),
    )
}

#[tokio::test]
async fn legacy_clients_initialize_without_a_session() {
    let params = json!({
        "protocolVersion": LEGACY,
        "capabilities": {},
        "clientInfo": { "name": "test", "version": "1" },
    });
    let response = offline_app()
        .handle_request(request(LEGACY, "initialize", params))
        .await;
    assert_eq!(response.status, 200);
    assert_eq!(
        response.headers.get("content-type"),
        Some("application/json")
    );
    assert_eq!(response.headers.get("mcp-session-id"), None);
    let result = &body(&response)["result"];
    assert_eq!(result["protocolVersion"], LEGACY);
    assert_eq!(result["serverInfo"]["name"], "keytodo");
}

#[tokio::test]
async fn every_tool_is_listed_for_both_protocol_generations() {
    for version in [LEGACY, LATEST] {
        let response = offline_app()
            .handle_request(request(version, "tools/list", json!({})))
            .await;
        assert_eq!(response.status, 200, "{response:?}");
        let body = body(&response);
        let mut names: Vec<_> = body["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "complete_task",
                "create_task",
                "delete_task",
                "get_task",
                "list_tasks",
                "reopen_task",
                "update_task"
            ]
        );
    }
}

#[tokio::test]
async fn long_lived_streams_are_refused() {
    // RunBridgeは応答全体を返すため、終わらないストリームを受け付けると応答できなくなる。
    let params = json!({ "notifications": { "toolsListChanged": true } });
    let app = offline_app();
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        app.handle_request(request(LATEST, "subscriptions/listen", params)),
    )
    .await
    .expect("must not hang");
    assert!(body(&response)["error"].is_object(), "{response:?}");

    let get = Request::new(Method::GET, "/mcp".into());
    assert_eq!(app.handle_request(get).await.status, 405);
}

#[tokio::test]
async fn foreign_hosts_and_origins_are_refused() {
    let app = offline_app();
    let mut rebinding = request(LEGACY, "tools/list", json!({}));
    rebinding.headers.insert("Host", "evil.example.com");
    assert_eq!(app.handle_request(rebinding).await.status, 403);

    let browser =
        request(LEGACY, "tools/list", json!({})).with_header("Origin", "https://evil.example.com");
    assert_eq!(app.handle_request(browser).await.status, 403);
}

#[tokio::test]
async fn failures_are_reported_as_tool_errors() {
    let app = offline_app();
    for (tool, arguments, code) in [
        ("create_task", json!({ "name": "" }), "invalid_input"),
        (
            "create_task",
            json!({ "name": "a", "due": "tomorrow" }),
            "invalid_input",
        ),
        ("get_task", json!({ "id": "1" }), "invalid_input"),
        ("list_tasks", json!({}), "storage_error"),
    ] {
        let (is_error, content) = call(&app, LATEST, tool, arguments).await;
        assert!(is_error);
        assert_eq!(content["error"]["code"], code, "{content}");
    }
}

#[tokio::test]
async fn authentication_can_be_added_as_middleware() {
    struct RequireToken;

    #[async_trait::async_trait]
    impl Middleware for RequireToken {
        async fn handle(&self, request: Request, next: Next<'_>) -> Result<Response, Error> {
            if request.header("authorization") == Some("Bearer token") {
                next.run(request).await
            } else {
                Ok(Response::unauthorized())
            }
        }
    }

    let app = RunBridge::builder()
        .middleware(RequireToken)
        .router(mcp_router(&s3_config("http://127.0.0.1:1")))
        .build();
    let list = || request(LATEST, "tools/list", json!({}));
    assert_eq!(app.handle_request(list()).await.status, 401);
    let authorized = list().with_header("Authorization", "Bearer token");
    assert_eq!(app.handle_request(authorized).await.status, 200);
}

#[tokio::test]
#[ignore = "requires S3-compatible storage"]
async fn tools_work_against_real_storage() {
    let var = |name: &str| std::env::var(format!("KEYTODO_TEST_S3_{name}")).unwrap();
    let mut config = s3_config(&var("ENDPOINT"));
    config.region = var("REGION");
    config.bucket = var("BUCKET");
    config.credentials.access_key_id = var("ACCESS_KEY_ID");
    config.credentials.secret_access_key = var("SECRET_ACCESS_KEY");
    config.root_prefix = format!("mcp-{}", jiff::Timestamp::now().as_nanosecond());
    let app = RunBridge::builder().router(mcp_router(&config)).build();

    let arguments = json!({
        "name": "牛乳を買う",
        "due": "2026-12-24",
        "category": "買い物",
        "tags": ["急ぎ", "家"],
        "description": "2本",
    });
    let (is_error, created) = call(&app, LATEST, "create_task", arguments).await;
    assert!(!is_error, "{created}");
    assert_eq!(created["task"]["due"], "2026-12-24T23:59:00+09:00");
    let id = created["task"]["id"].clone();

    let (_, list) = call(&app, LEGACY, "list_tasks", json!({ "tags": ["家"] })).await;
    assert_eq!((&list["total"], &list["tasks"][0]["id"]), (&json!(1), &id));
    let (_, list) = call(&app, LATEST, "list_tasks", json!({ "category": "仕事" })).await;
    assert_eq!(list["total"], 0);

    // 省略した項目は変わらず、空文字列は未設定に戻す。
    let arguments = json!({ "id": id, "name": "豆乳を買う", "due": "" });
    let (_, updated) = call(&app, LATEST, "update_task", arguments).await;
    assert_eq!(updated["task"]["due"], Value::Null);
    assert_eq!(updated["task"]["category"], "買い物");

    let (_, done) = call(&app, LATEST, "complete_task", json!({ "id": id })).await;
    assert_eq!(done["task"]["status"], "archive");
    let (_, open) = call(&app, LATEST, "reopen_task", json!({ "id": id })).await;
    assert_eq!(open["task"]["status"], "active");
    let (_, detail) = call(&app, LATEST, "get_task", json!({ "id": id })).await;
    assert_eq!(detail["description"], "2本");
    assert_eq!(detail["task"]["name"], "豆乳を買う");

    let (_, deleted) = call(&app, LATEST, "delete_task", json!({ "id": id })).await;
    assert_eq!(deleted["deleted"], true);
    let (is_error, missing) = call(&app, LATEST, "get_task", json!({ "id": id })).await;
    assert!(is_error);
    assert_eq!(missing["error"]["code"], "not_found");
}
