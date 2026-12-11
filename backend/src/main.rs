mod adapters;
mod auth;
mod catalog;
mod config;
mod config_transfer;
mod db;
mod eval;
mod http;
mod http_client;
mod ingest;
mod model;
mod normalize;
mod opml;
mod pipeline;
mod rank;
mod readability;
mod recipes;
mod repo;
mod semantic;

use std::sync::Arc;

use anyhow::{Context, Result};
use tracing_subscriber::EnvFilter;

use crate::{
    adapters::AdapterRegistry,
    ingest::{IngestSettings, Ingestor},
};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("migrate") {
        return pipeline::migrate::run_cli(&args[2..]).await;
    }
    if args.get(1).map(String::as_str) == Some("eval") {
        return eval::run_cli(&args[2..]).await;
    }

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
    let backfilled = repo::backfill_content_html(&pool).await?;
    if backfilled > 0 {
        tracing::info!(items = backfilled, "backfilled missing content HTML");
    }
    let media_backfilled = repo::backfill_item_media(&pool).await?;
    if media_backfilled > 0 {
        tracing::info!(items = media_backfilled, "backfilled item thumbnails");
    }
    let sensitive_backfilled = repo::backfill_sensitive_media(&pool).await?;
    if sensitive_backfilled > 0 {
        tracing::info!(
            items = sensitive_backfilled,
            "moved legacy NSFW warnings to sensitive media"
        );
    }
    let channels_backfilled = repo::backfill_channel_explicit_sources(&pool).await?;
    if channels_backfilled > 0 {
        tracing::info!(
            channels = channels_backfilled,
            "backfilled channel source scope"
        );
    }
    if repo::backfill_all_channel(&pool).await? {
        tracing::info!("seeded editable All channel");
    }
    let fts_enabled = db::fts_enabled(&pool).await;
    let shutdown_pool = pool.clone();

    let registry = Arc::new(AdapterRegistry::built_in());
    let ingestor = Ingestor::new(
        pool.clone(),
        registry.clone(),
        IngestSettings {
            default_interval_seconds: settings.module_config.refresh_seconds(),
            retention_days: settings.module_config.retention_days(),
            db_size_limit_bytes: settings.module_config.db_size_limit_bytes(),
            db_path: settings.db_path.clone(),
            max_items: 100,
            fts_enabled,
        },
    );

    let state = http::AppState::new(
        pool,
        settings.clone(),
        registry,
        ingestor.clone(),
        fts_enabled,
    );
    let semantic = state.semantic.clone();
    let app = http::router(state);

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", settings.port))
        .await
        .with_context(|| format!("could not bind 127.0.0.1:{}", settings.port))?;

    if std::env::var("FEED_DISABLE_SCHEDULER").as_deref() != Ok("1") {
        tokio::spawn(ingestor.clone().run_scheduler());
        tokio::spawn(ingestor.run_maintenance());
    }
    tokio::spawn(semantic.run());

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
