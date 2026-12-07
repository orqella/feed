use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use axum::{
    Json, Router,
    extract::{Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::SqlitePool;
use tower_http::{limit::RequestBodyLimitLayer, trace::TraceLayer};

use crate::{
    catalog,
    config::{ModuleConfig, Settings},
    db::{self, StatusSnapshot},
};

const API_VERSION: &str = "1";
const MAX_BODY_BYTES: usize = 256 * 1024;

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub token: Arc<str>,
    pub started_at: DateTime<Utc>,
    pub started: Instant,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub config: ModuleConfig,
    pub node: Option<String>,
}

impl AppState {
    pub fn from_settings(pool: SqlitePool, settings: Settings) -> Self {
        Self {
            pool,
            token: Arc::from(settings.token),
            started_at: Utc::now(),
            started: Instant::now(),
            data_dir: settings.data_dir,
            db_path: settings.db_path,
            config: settings.module_config,
            node: settings.node,
        }
    }

    fn uptime_seconds(&self) -> u64 {
        self.started.elapsed().as_secs()
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/v1/meta", get(meta))
        .route("/api/v1/status", get(status))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .layer(middleware::from_fn_with_state(state.clone(), require_token))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn require_token(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let provided = request
        .headers()
        .get("x-orqella-module-token")
        .and_then(|value| value.to_str().ok());

    match provided {
        Some(value) if constant_time_eq(value.as_bytes(), state.token.as_bytes()) => {
            Ok(next.run(request).await)
        }
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left, right) in a.iter().zip(b) {
        difference |= left ^ right;
    }
    difference == 0
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
    api_version: &'static str,
    uptime_seconds: u64,
}

async fn health(State(state): State<AppState>) -> Response {
    let healthy = db::ping(&state.pool).await.is_ok();
    let body = HealthResponse {
        status: if healthy { "ok" } else { "degraded" },
        version: env!("CARGO_PKG_VERSION"),
        api_version: API_VERSION,
        uptime_seconds: state.uptime_seconds(),
    };
    if healthy {
        (StatusCode::OK, Json(body)).into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response()
    }
}

#[derive(Serialize)]
struct Features {
    ingestion: bool,
    recommendations: bool,
    search: bool,
    fts5: bool,
    embeddings: bool,
    remote_images: bool,
}

#[derive(Serialize)]
struct MetaResponse {
    name: &'static str,
    version: &'static str,
    api_version: &'static str,
    node_scope: &'static str,
    source_kinds: Vec<catalog::SourceKindMeta>,
    features: Features,
}

async fn meta(State(state): State<AppState>) -> Result<Json<MetaResponse>, ApiError> {
    let fts5 = db::meta_value(&state.pool, "fts5")
        .await
        .map(|value| value.as_deref() == Some("1"))
        .unwrap_or(false);

    Ok(Json(MetaResponse {
        name: "Feed",
        version: env!("CARGO_PKG_VERSION"),
        api_version: API_VERSION,
        node_scope: "hub",
        source_kinds: catalog::source_kinds(),
        features: Features {
            // These flip to true as the corresponding phases land. Keeping
            // them explicit lets the UI avoid advertising unfinished paths.
            ingestion: false,
            recommendations: false,
            search: fts5,
            fts5,
            embeddings: false,
            remote_images: state.config.load_remote_images,
        },
    }))
}

#[derive(Serialize)]
struct SchedulerStatus {
    running: bool,
    due_sources: i64,
}

#[derive(Serialize)]
struct StatusResponse {
    version: &'static str,
    api_version: &'static str,
    node: Option<String>,
    data_dir: String,
    db_path: String,
    started_at: String,
    uptime_seconds: u64,
    config: ModuleConfigView,
    storage: StatusSnapshot,
    scheduler: SchedulerStatus,
}

#[derive(Serialize)]
struct ModuleConfigView {
    default_refresh_minutes: u64,
    default_refresh_seconds: u64,
    retention_days: u64,
    recommendations: bool,
    load_remote_images: bool,
    log_level: String,
}

async fn status(State(state): State<AppState>) -> Result<Json<StatusResponse>, ApiError> {
    let storage = db::snapshot(&state.pool, &state.db_path)
        .await
        .map_err(|error| ApiError::internal("status_unavailable", error))?;

    let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_sources = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM sources
         WHERE enabled = 1 AND (next_fetch_at IS NULL OR next_fetch_at <= ?)",
    )
    .bind(&now)
    .fetch_one(&state.pool)
    .await
    .unwrap_or(0);

    Ok(Json(StatusResponse {
        version: env!("CARGO_PKG_VERSION"),
        api_version: API_VERSION,
        node: state.node.clone(),
        data_dir: state.data_dir.display().to_string(),
        db_path: state.db_path.display().to_string(),
        started_at: state
            .started_at
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        uptime_seconds: state.uptime_seconds(),
        config: ModuleConfigView {
            default_refresh_minutes: state.config.default_refresh_minutes,
            default_refresh_seconds: state.config.refresh_seconds(),
            retention_days: state.config.retention_days(),
            recommendations: state.config.recommendations,
            load_remote_images: state.config.load_remote_images,
            log_level: state.config.log_filter(),
        },
        storage,
        scheduler: SchedulerStatus {
            // The scheduler is introduced in Phase 1. Reporting the truth is
            // more useful than pretending it is running.
            running: false,
            due_sources,
        },
    }))
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Debug, Serialize)]
struct ErrorDetail {
    code: &'static str,
    message: String,
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn internal(code: &'static str, error: impl std::fmt::Display) -> Self {
        tracing::error!(%error, "api error");
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code,
            message: "The Feed sidecar could not complete the request.".to_string(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ErrorBody {
                error: ErrorDetail {
                    code: self.code,
                    message: self.message,
                },
            }),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, header};
    use http_body_util::BodyExt;
    use sqlx::sqlite::SqlitePoolOptions;
    use tower::ServiceExt;

    async fn test_state() -> AppState {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("migrations");

        AppState {
            pool,
            token: Arc::from("test-token-0123456789"),
            started_at: Utc::now(),
            started: Instant::now(),
            data_dir: PathBuf::from("/tmp/feed-test"),
            db_path: PathBuf::from("/tmp/feed-test/feed.db"),
            config: ModuleConfig::default(),
            node: Some("test-node".to_string()),
        }
    }

    #[tokio::test]
    async fn health_requires_the_module_token() {
        let app = router(test_state().await);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn health_accepts_the_module_token() {
        let app = router(test_state().await);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header(
                        header::HeaderName::from_static("x-orqella-module-token"),
                        "test-token-0123456789",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["status"], "ok");
    }

    #[tokio::test]
    async fn status_reports_an_empty_store() {
        let app = router(test_state().await);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/status")
                    .header(
                        header::HeaderName::from_static("x-orqella-module-token"),
                        "test-token-0123456789",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["storage"]["sources"], 0);
        assert_eq!(json["storage"]["items"], 0);
        assert_eq!(json["scheduler"]["running"], false);
    }
}
