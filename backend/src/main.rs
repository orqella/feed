mod catalog;
mod config;
mod db;
mod http;

use anyhow::{Context, Result};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    let settings = config::Settings::from_env()?;

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(settings.module_config.log_filter()));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        port = settings.port,
        data_dir = %settings.data_dir_display(),
        "starting feed-server"
    );

    let pool = db::connect(&settings.db_path).await?;
    let shutdown_pool = pool.clone();
    let state = http::AppState::from_settings(pool, settings.clone());
    let app = http::router(state);

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", settings.port))
        .await
        .with_context(|| format!("could not bind 127.0.0.1:{}", settings.port))?;

    tracing::info!(port = settings.port, "feed-server listening on loopback");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP server failed")?;

    tracing::info!("shutting down feed-server");
    let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&shutdown_pool)
        .await;
    shutdown_pool.close().await;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::warn!(%error, "could not install SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
