use keytodo_core::KeyTodo;
use keytodo_mcp::{Config, router};
use runbridge::RunBridge;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into());
    keytodo_mcp::logger(&filter).init();

    let config = Config::from_env()?;
    let todo = KeyTodo::new(&config.s3)?;
    let app = RunBridge::builder()
        .router(router(todo, config.s3.time_zone.clone(), &config.http))
        .build();

    #[cfg(feature = "cloud_run")]
    runbridge::cloudrun::run_cloud_run(app, &config.http.host, config.http.port).await?;
    #[cfg(feature = "lambda")]
    runbridge::lambda::run_lambda(app).await?;
    #[cfg(feature = "cgi")]
    runbridge::cgi::run_cgi(app).await?;

    Ok(())
}
