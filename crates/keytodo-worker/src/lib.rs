//! KeyTodoのMCP ServerをCloudflare Workersで動かすエントリーポイント。
//!
//! 設定はネイティブと同じ名前のvarsとsecretsから読む。
#![cfg(target_arch = "wasm32")]

use std::{cell::RefCell, sync::OnceLock};

use futures_channel::oneshot;
use keytodo_core::{Error, KeyTodo};
use keytodo_mcp::{Config, router};
use runbridge::RunBridge;
use worker::{Context, Env, Request, Response, Result, console_error, console_log, event, js_sys};

/// Workersではstderrが読めないため、consoleへ出力する。
struct ConsoleLogger;

impl log::Log for ConsoleLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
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

/// `[vars]` は文字列のほか数値や真偽値でも書けるので、いずれも文字列にして読む。
/// それ以外の型は、黙って既定値にせず設定の誤りにする。
fn load_config(env: &Env) -> keytodo_core::Result<Config> {
    let invalid = RefCell::new(None);
    let config = Config::from_lookup(|name| {
        let value = js_sys::Reflect::get(env, &name.into()).ok()?;
        if value.is_undefined() {
            return None;
        }
        let text = value
            .as_string()
            .or_else(|| value.as_f64().map(|number| number.to_string()))
            .or_else(|| value.as_bool().map(|flag| flag.to_string()));
        if text.is_none() {
            invalid.replace(Some(name.to_string()));
        }
        text
    });
    match invalid.into_inner() {
        Some(name) => Err(Error::Config(format!(
            "{name} must be a string or a number"
        ))),
        None => config,
    }
}

fn build_app(env: &Env) -> keytodo_core::Result<RunBridge> {
    let config = load_config(env)?;
    // Workersは公開URLを持つため、認証の設定漏れがあれば動かさない。
    config.http.require_auth()?;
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
    handle_to_completion(app, req, env, ctx).await
}

/// 接続が切れるとWorkersはfetchの処理を打ち切る。移動や削除を途中で止めるとタスクが重複して
/// 残るため、処理は `wait_until` に登録して最後まで実行し、応答だけをここで受け取る。
async fn handle_to_completion(
    app: &'static RunBridge,
    req: Request,
    env: Env,
    ctx: Context,
) -> Result<Response> {
    let (context_tx, context_rx) = oneshot::channel();
    let (response_tx, response_rx) = oneshot::channel();
    ctx.wait_until(async move {
        // `wait_until` が `ctx` を借用するため、RunBridgeに渡す `ctx` は後から受け取る。
        let Ok(ctx) = context_rx.await else {
            return;
        };
        let response = runbridge::cloudflare::handle_fetch(app, req, env, ctx).await;
        // 切断済みなら受け取る側がいない。
        let _ = response_tx.send(response);
    });
    let _ = context_tx.send(ctx);
    response_rx
        .await
        .map_err(|_| worker::Error::RustError("request handling was aborted".into()))?
}
