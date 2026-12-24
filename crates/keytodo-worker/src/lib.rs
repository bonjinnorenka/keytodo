//! KeyTodoのMCP ServerをCloudflare Workersで動かすエントリーポイント。
//!
//! 設定はネイティブと同じ名前のvarsとsecretsから読む。
#![cfg(target_arch = "wasm32")]

use std::sync::OnceLock;

use keytodo_core::KeyTodo;
use keytodo_mcp::{Config, router};
use runbridge::RunBridge;
use worker::{Context, Env, Request, Response, Result, console_error, console_log, event};

/// Workersではstderrが読めないため、consoleへ出力する。
struct ConsoleLogger;

impl log::Log for ConsoleLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        // rmcpは詳細なログにToolの引数(タスクの内容)をそのまま出力する。
        metadata.level()
            <= if metadata.target().starts_with("rmcp") {
                log::Level::Warn
            } else {
                log::Level::Info
            }
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            console_log!("{} {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

#[event(start)]
fn start() {
    if log::set_logger(&ConsoleLogger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

fn build_app(env: &Env) -> keytodo_core::Result<RunBridge> {
    let config = Config::from_lookup(|name| env.var(name).ok().map(|value| value.to_string()))?;
    let todo = KeyTodo::new(&config.s3)?;
    Ok(RunBridge::builder()
        .router(router(todo, config.s3.time_zone.clone(), &config.http))
        .build())
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, ctx: Context) -> Result<Response> {
    static APP: OnceLock<RunBridge> = OnceLock::new();
    let app = match APP.get() {
        Some(app) => app,
        None => match build_app(&env) {
            Ok(app) => APP.get_or_init(|| app),
            Err(e) => {
                console_error!("invalid configuration: {e}");
                return Response::error("Internal Server Error", 500);
            }
        },
    };
    runbridge::cloudflare::handle_fetch(app, req, env, ctx).await
}
