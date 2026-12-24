//! KeyTodoのMCP Server。
//!
//! RunBridgeのHandlerとしてStateless Streamable HTTPを提供する。認証は実装していないが、
//! [`router`] に対してRunBridgeのMiddlewareを追加することで外側から組み込める。

mod bridge;
mod config;
#[cfg(target_arch = "wasm32")]
mod driver;
mod tools;

use std::sync::Arc;

use keytodo_core::KeyTodo;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
};
use runbridge::{Method, Request, Response, Router, handler};

pub use config::{Config, HttpConfig};

/// `POST /mcp` と `GET /health` を持つRouterを作る。
pub fn router(todo: KeyTodo, time_zone: jiff::tz::TimeZone, http: &HttpConfig) -> Router {
    let mut config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_sse_keep_alive(None)
        // 本文の上限はRunBridge(RUNBRIDGE_MAX_BODY_SIZE)に一本化する。
        .with_max_request_body_bytes(usize::MAX)
        .with_allowed_origins(http.allowed_origins.clone())
        .enforce_origin_validation();
    config = if http.allowed_hosts.iter().any(|host| host == "*") {
        config.disable_allowed_hosts()
    } else {
        config.with_allowed_hosts(http.allowed_hosts.clone())
    };

    let server = tools::Server::new(todo, time_zone);
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    Router::new()
        .route(handler::route(
            Method::POST,
            "/mcp",
            bridge::McpHandler::new(service),
        ))
        .route(handler::get("/health", |_: Request| {
            Ok(Response::ok()
                .with_header("Content-Type", "text/plain")
                .with_body("ok"))
        }))
}

/// `filter` (RUST_LOGと同じ書式)に従うロガーを作る。
#[cfg(not(target_arch = "wasm32"))]
pub fn logger(filter: &str) -> env_logger::Builder {
    let mut builder = env_logger::Builder::new();
    // rmcpは詳細なログにToolの引数(タスクの内容)をそのまま出力する。
    builder
        .parse_filters(filter)
        .filter_module("rmcp", log::LevelFilter::Warn);
    builder
}
