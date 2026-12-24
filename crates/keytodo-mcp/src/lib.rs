//! KeyTodoのMCP Server。
//!
//! RunBridgeのHandlerとしてStateless Streamable HTTPを提供する。認証は [`HttpConfig::token`] による
//! 共有Bearerトークンのみで、ほかの方式はRunBridgeのMiddlewareを追加して外側から組み込める。

mod config;
mod protocol;
mod tools;

use keytodo_core::KeyTodo;
use runbridge::{Method, Request, Response, Router, handler};

pub use config::{Config, HttpConfig, Token};

/// `POST /mcp` と `GET /health` を持つRouterを作る。
pub fn router(todo: KeyTodo, time_zone: jiff::tz::TimeZone, http: &HttpConfig) -> Router {
    let tools = tools::Tools::new(todo, time_zone);
    Router::new()
        .route(handler::route(
            Method::POST,
            "/mcp",
            protocol::McpHandler::new(tools, http),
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
    builder.parse_filters(filter);
    builder
}
