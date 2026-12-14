use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tokio::sync::Mutex;
use tower_http::{limit::RequestBodyLimitLayer, trace::TraceLayer};
use url::Url;

use crate::{
    adapters::{Adapter, AdapterError, AdapterRegistry},
    config::{ModuleConfig, Settings},
    db::{self, StatusSnapshot},
    http_client::SafeClient,
    ingest::{Ingestor, TestOutcome},
    model::{
        ChannelFilter, ChannelView, ChannelViewFilter, Counts, FolderRow, ItemDetail,
        ItemListResponse, ItemStateView, SourceRow, SourceView,
    },
    opml, rank, readability, repo,
    semantic::{SemanticService, SemanticStatus},
};

const API_VERSION: &str = "1";
// Imports can carry a full source export; the admin token still gates this.
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

type RankedItems = Arc<Vec<rank::ScoredItem>>;
type RankCache = Arc<Mutex<HashMap<String, (Instant, RankedItems)>>>;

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
    pub registry: Arc<AdapterRegistry>,
    pub ingestor: Arc<Ingestor>,
    pub fts_enabled: bool,
    pub semantic: Arc<SemanticService>,
    reader_client: SafeClient,
    media_client: SafeClient,
    channel_counts: Arc<Mutex<HashMap<String, (Instant, Counts)>>>,
    rank_cache: RankCache,
    learning_lock: Arc<Mutex<()>>,
}

impl AppState {
    pub fn new(
        pool: SqlitePool,
        settings: Settings,
        registry: Arc<AdapterRegistry>,
        ingestor: Arc<Ingestor>,
        fts_enabled: bool,
    ) -> Self {
        let semantic = Arc::new(SemanticService::new(
            pool.clone(),
            settings.data_dir.clone(),
            settings.module_config.semantic_embeddings,
        ));
        Self {
            pool,
            token: Arc::from(settings.token),
            started_at: Utc::now(),
            started: Instant::now(),
            data_dir: settings.data_dir,
            db_path: settings.db_path,
            config: settings.module_config,
            node: settings.node,
            registry,
            ingestor,
            fts_enabled,
            semantic,
            reader_client: SafeClient::new(format!(
                "Feed/{} (+https://orqella.io; Orqella module)",
                env!("CARGO_PKG_VERSION")
            )),
            media_client: SafeClient::new(format!(
                "Feed/{} (+https://orqella.io; Orqella module)",
                env!("CARGO_PKG_VERSION")
            )),
            channel_counts: Arc::new(Mutex::new(HashMap::new())),
            rank_cache: Arc::new(Mutex::new(HashMap::new())),
            learning_lock: Arc::new(Mutex::new(())),
        }
    }

    fn uptime_seconds(&self) -> u64 {
        self.started.elapsed().as_secs()
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/media", get(media_proxy))
        .route("/api/v1/meta", get(meta))
        .route(
            "/api/v1/pipeline/editor-schema",
            get(pipeline_editor_schema),
        )
        .route("/api/v1/status", get(status))
        .route("/api/v1/items", get(list_items))
        .route("/api/v1/items/fetch-more", post(fetch_more_items))
        .route("/api/v1/items/read-all", post(mark_all_read))
        .route("/api/v1/items/hidden", get(list_hidden_items))
        .route("/api/v1/items/{id}", get(get_item))
        .route("/api/v1/items/{id}/related", get(get_item_related))
        .route("/api/v1/items/{id}/reader", post(get_item_reader))
        .route("/api/v1/items/{id}/state", post(set_item_state))
        .route("/api/v1/items/{id}/interactions", post(record_interaction))
        .route("/api/v1/impressions", post(record_impressions))
        .route("/api/v1/sources", get(list_sources).post(create_source))
        .route("/api/v1/sources/test", post(test_source))
        .route("/api/v1/sources/pipeline/build", post(build_pipeline))
        .route("/api/v1/sources/pipeline/validate", post(validate_pipeline))
        .route("/api/v1/sources/pipeline/trace", post(trace_pipeline))
        .route(
            "/api/v1/sources/{id}",
            get(get_source).patch(update_source).delete(delete_source),
        )
        .route("/api/v1/sources/{id}/refresh", post(refresh_source))
        .route("/api/v1/sources/{id}/backfill", post(backfill_source))
        .route("/api/v1/folders", get(list_folders).post(create_folder))
        .route(
            "/api/v1/folders/{id}",
            axum::routing::patch(update_folder).delete(delete_folder),
        )
        .route("/api/v1/channels", get(list_channels).post(create_channel))
        .route("/api/v1/rank/status", get(rank_status))
        .route("/api/v1/rank/reset", post(reset_rank))
        .route("/api/v1/channels/preview", post(preview_channel))
        .route("/api/v1/channels/reorder", post(reorder_channels))
        .route(
            "/api/v1/channels/{id}",
            axum::routing::patch(update_channel).delete(delete_channel),
        )
        .route("/api/v1/export", get(export))
        .route("/api/v1/import", post(import))
        .route("/api/v1/config/export", post(export_config))
        .route("/api/v1/config/inspect", post(inspect_config))
        .route("/api/v1/config/import", post(import_config))
        .route("/api/v1/config/exports/{id}", get(download_config))
        .route("/api/mcp/state", post(mcp_state))
        .route("/api/mcp/catalog", post(mcp_catalog))
        .route("/api/mcp/create-source", post(mcp_create_source))
        .route("/api/mcp/create-channel", post(mcp_create_channel))
        .route("/api/mcp/add-sources", post(mcp_add_sources))
        .route("/api/mcp/create-folder", post(mcp_create_folder))
        .route(
            "/api/v1/credentials",
            get(list_credentials).post(create_credential),
        )
        .route(
            "/api/v1/credentials/{id}",
            axum::routing::patch(update_credential).delete(delete_credential),
        )
        .route("/api/v1/credentials/{id}/test", post(test_credential))
        .route("/api/v1/scheduler/auto", post(set_auto_refresh))
        .route("/api/v1/maintenance/prune", post(prune))
        .route("/api/v1/maintenance/backup", post(backup))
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
    online_learning: bool,
    reader_mode: bool,
    remote_images: bool,
    thumbnails: bool,
    auto_read_seconds: u64,
}

#[derive(Serialize)]
struct MetaResponse {
    name: &'static str,
    version: &'static str,
    api_version: &'static str,
    node_scope: &'static str,
    pipeline_examples: Vec<crate::pipeline::editor::ExampleMeta>,
    credential_kinds: Vec<crate::pipeline::editor::OptionItem>,
    builtin_channels: Vec<&'static str>,
    features: Features,
}

async fn meta(State(state): State<AppState>) -> Json<MetaResponse> {
    Json(MetaResponse {
        name: "Feed",
        version: env!("CARGO_PKG_VERSION"),
        api_version: API_VERSION,
        node_scope: "hub",
        pipeline_examples: crate::pipeline::editor::schema().examples,
        credential_kinds: crate::pipeline::editor::credential_kinds(),
        builtin_channels: vec!["for-you", "today", "saved"],
        features: Features {
            ingestion: true,
            recommendations: state.config.recommendations,
            search: state.fts_enabled,
            fts5: state.fts_enabled,
            embeddings: state.semantic.enabled(),
            online_learning: state.config.recommendations,
            reader_mode: true,
            remote_images: state.config.load_remote_images,
            thumbnails: state.config.show_thumbnails && state.config.load_remote_images,
            auto_read_seconds: state.config.auto_read_seconds.clamp(0, 30),
        },
    })
}

#[derive(Debug, Deserialize)]
struct CreateFolderRequest {
    name: String,
    #[serde(default)]
    parent_id: Option<String>,
    #[serde(default)]
    hidden: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct PatchFolderRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    parent_id: Option<String>,
    #[serde(default)]
    hidden: Option<bool>,
}

fn clean_folder_name(raw: &str) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "folder_name_required",
            "A folder name is required.",
        ));
    }
    if name.chars().count() > 80 {
        return Err(ApiError::bad_request(
            "folder_name_too_long",
            "Folder names are limited to 80 characters.",
        ));
    }
    Ok(name.to_string())
}

fn clean_folder_parent(raw: Option<String>) -> Option<String> {
    raw.map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

async fn validate_folder_parent(
    state: &AppState,
    parent_id: Option<String>,
) -> Result<Option<String>, ApiError> {
    let Some(parent_id) = parent_id else {
        return Ok(None);
    };
    if repo::get_folder(&state.pool, &parent_id)
        .await
        .map_err(|error| ApiError::internal("folders_unavailable", error))?
        .is_none()
    {
        return Err(ApiError::bad_request(
            "unknown_folder",
            "That parent folder does not exist.",
        ));
    }
    Ok(Some(parent_id))
}

async fn list_folders(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let folders = repo::list_folders(&state.pool)
        .await
        .map_err(|error| ApiError::internal("folders_unavailable", error))?;
    Ok(Json(json!({ "folders": folders })))
}

async fn create_folder(
    State(state): State<AppState>,
    Json(body): Json<CreateFolderRequest>,
) -> Result<Response, ApiError> {
    let name = clean_folder_name(&body.name)?;
    let parent_id = validate_folder_parent(&state, clean_folder_parent(body.parent_id)).await?;
    let folder = repo::create_folder(
        &state.pool,
        &name,
        parent_id.as_deref(),
        body.hidden.unwrap_or(false),
    )
    .await
    .map_err(|error| ApiError::internal("folder_create_failed", error))?;
    Ok((StatusCode::CREATED, Json(folder)).into_response())
}

async fn update_folder(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<PatchFolderRequest>,
) -> Result<Json<crate::model::FolderRow>, ApiError> {
    let existing = repo::get_folder(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("folder_unavailable", error))?
        .ok_or_else(|| ApiError::not_found("folder_not_found", "That folder does not exist."))?;
    let existing_hidden = existing.hidden();
    let name = match body.name.as_deref() {
        Some(name) => clean_folder_name(name)?,
        None => existing.name,
    };
    let parent_id = match body.parent_id {
        Some(raw) => clean_folder_parent(Some(raw)),
        None => existing.parent_id,
    };
    if parent_id.as_deref() == Some(id.as_str()) {
        return Err(ApiError::bad_request(
            "folder_cycle",
            "A folder cannot contain itself.",
        ));
    }
    if let Some(parent_id) = parent_id.as_deref() {
        let parent_exists = repo::get_folder(&state.pool, parent_id)
            .await
            .map_err(|error| ApiError::internal("folders_unavailable", error))?
            .is_some();
        if !parent_exists {
            return Err(ApiError::bad_request(
                "unknown_folder",
                "That parent folder does not exist.",
            ));
        }
        if repo::folder_is_within(&state.pool, parent_id, &id)
            .await
            .map_err(|error| ApiError::internal("folders_unavailable", error))?
        {
            return Err(ApiError::bad_request(
                "folder_cycle",
                "A folder cannot be moved inside one of its descendants.",
            ));
        }
    }
    let folder = repo::update_folder(
        &state.pool,
        &id,
        &name,
        parent_id.as_deref(),
        body.hidden.unwrap_or(existing_hidden),
    )
    .await
    .map_err(|error| ApiError::internal("folder_update_failed", error))?
    .ok_or_else(|| ApiError::not_found("folder_not_found", "That folder does not exist."))?;
    Ok(Json(folder))
}

#[derive(Debug, Deserialize)]
struct DeleteFolderParams {
    #[serde(default)]
    delete_sources: Option<bool>,
}

async fn delete_folder(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<DeleteFolderParams>,
) -> Result<StatusCode, ApiError> {
    let deleted = repo::delete_folder(&state.pool, &id, params.delete_sources.unwrap_or(false))
        .await
        .map_err(|error| ApiError::internal("folder_delete_failed", error))?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(
            "folder_not_found",
            "That folder does not exist.",
        ))
    }
}

async fn validate_source_credential(state: &AppState, config: &Value) -> Result<(), ApiError> {
    let pipeline =
        crate::adapters::pipeline::parse_source_config(config).map_err(api_error_from_adapter)?;
    let credentials = crate::adapters::pipeline::auth_credentials(&pipeline);
    if credentials.is_empty() {
        return Ok(());
    }
    let source_credential = config
        .get("credential_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if credentials.iter().any(Option::is_none) && source_credential.is_none() {
        return Err(ApiError::bad_request(
            "credential_required",
            "Choose a connection for this source, or name one on every auth step.",
        ));
    }
    let mut checked = std::collections::HashSet::new();
    for credential in credentials {
        let Some(id) = credential
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or(source_credential)
        else {
            continue;
        };
        if id.contains('{') || !checked.insert(id.to_string()) {
            continue;
        }
        crate::auth::get_credential(&state.pool, id)
            .await
            .map_err(|error| ApiError::internal("credentials_unavailable", error))?
            .ok_or_else(|| {
                ApiError::bad_request(
                    "unknown_credential",
                    format!("Connection `{id}` does not exist."),
                )
            })?;
    }
    Ok(())
}

async fn validate_source_folder(
    state: &AppState,
    raw: Option<String>,
) -> Result<Option<String>, ApiError> {
    let Some(folder_id) = clean_folder_parent(raw) else {
        return Ok(None);
    };
    if repo::get_folder(&state.pool, &folder_id)
        .await
        .map_err(|error| ApiError::internal("folders_unavailable", error))?
        .is_none()
    {
        return Err(ApiError::bad_request(
            "unknown_folder",
            "That source folder does not exist.",
        ));
    }
    Ok(Some(folder_id))
}

fn validate_source_retention(days: Option<u64>) -> Result<Option<i64>, ApiError> {
    let Some(days) = days else {
        return Ok(None);
    };
    if (1..=repo::SOURCE_RETENTION_MAX_DAYS as u64).contains(&days) {
        return Ok(Some(days as i64));
    }
    Err(ApiError::bad_request(
        "invalid_retention",
        format!(
            "Retention must be between 1 and {} days.",
            repo::SOURCE_RETENTION_MAX_DAYS
        ),
    ))
}

#[derive(Serialize)]
struct SchedulerStatus {
    running: bool,
    auto_refresh: bool,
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
    semantic: SemanticStatus,
}

#[derive(Serialize)]
struct ModuleConfigView {
    default_refresh_minutes: u64,
    default_refresh_seconds: u64,
    retention_days: u64,
    db_size_limit_mb: u64,
    db_size_limit_bytes: u64,
    recommendations: bool,
    semantic_embeddings: bool,
    load_remote_images: bool,
    show_thumbnails: bool,
    log_level: String,
}

async fn status(
    State(state): State<AppState>,
    Query(params): Query<VisibilityParams>,
) -> Result<Json<StatusResponse>, ApiError> {
    let storage = db::snapshot(
        &state.pool,
        &state.db_path,
        params.include_hidden_sources.unwrap_or(false),
    )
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
            db_size_limit_mb: state.config.db_size_limit_mb,
            db_size_limit_bytes: state.config.db_size_limit_bytes(),
            recommendations: state.config.recommendations,
            semantic_embeddings: state.config.semantic_embeddings,
            load_remote_images: state.config.load_remote_images,
            show_thumbnails: state.config.show_thumbnails,
            log_level: state.config.log_filter(),
        },
        storage,
        scheduler: SchedulerStatus {
            running: true,
            auto_refresh: repo::auto_refresh_enabled(&state.pool)
                .await
                .unwrap_or(true),
            due_sources,
        },
        semantic: state.semantic.status().await,
    }))
}

#[derive(Serialize)]
struct SourcesResponse {
    sources: Vec<SourceView>,
}

async fn list_sources(State(state): State<AppState>) -> Result<Json<SourcesResponse>, ApiError> {
    let sources = repo::source_views(&state.pool)
        .await
        .map_err(|error| ApiError::internal("sources_unavailable", error))?;
    Ok(Json(SourcesResponse { sources }))
}

async fn get_source(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SourceView>, ApiError> {
    repo::source_view(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("source_unavailable", error))?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("source_not_found", "That source does not exist."))
}

#[derive(Debug, Deserialize)]
struct CreateSourceRequest {
    kind: String,
    #[serde(default)]
    name: Option<String>,
    config: Value,
    #[serde(default)]
    labels: Option<Vec<String>>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    hidden: Option<bool>,
    #[serde(default)]
    folder_id: Option<String>,
    #[serde(default)]
    interval_seconds: Option<u64>,
    #[serde(default)]
    retention_days: Option<u64>,
}

fn source_feed_url(config: &Value) -> Option<String> {
    let pipeline = crate::pipeline::templates::pipeline_from_config(config)?;
    pipeline.steps.iter().find_map(|step| match step {
        crate::pipeline::schema::Step::Feed(step) => Some(step.url.clone()),
        _ => None,
    })
}

fn normalize_source_config(kind: &str, config: Value) -> Result<(Value, Option<String>), ApiError> {
    if kind == "pipeline" {
        if config.get("pipeline").is_some() {
            let template = config
                .get("template")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            return Ok((config, template));
        }
        if let Some(template_id) = config.get("template").and_then(Value::as_str) {
            return normalize_template_source(
                template_id,
                config.get("params").cloned().unwrap_or(Value::Null),
            );
        }
        return Err(ApiError::bad_request(
            "invalid_config",
            "A pipeline source needs a pipeline document or a template.",
        ));
    }
    normalize_template_source(kind, config)
}

fn normalize_template_source(
    template_id: &str,
    params: Value,
) -> Result<(Value, Option<String>), ApiError> {
    let template = crate::pipeline::templates::template(template_id)
        .ok_or_else(|| ApiError::bad_request("unknown_kind", "Unknown source kind or template."))?;
    let pipeline = (template.build)(&params).map_err(|error| {
        ApiError::bad_request("invalid_config", format!("invalid pipeline: {error}"))
    })?;
    let credential_id = params
        .get("credential_id")
        .cloned()
        .or_else(|| params.get("credential").cloned());
    Ok((
        json!({
            "pipeline": pipeline,
            "template": template_id,
            "params": params,
            "credential_id": credential_id,
        }),
        Some(template_id.to_string()),
    ))
}

async fn insert_source(
    state: &AppState,
    body: CreateSourceRequest,
) -> Result<SourceView, ApiError> {
    let (config, template_id) = normalize_source_config(&body.kind, body.config)?;
    let adapter = state
        .registry
        .get("pipeline")
        .ok_or_else(|| ApiError::internal("unknown_kind", "Pipeline adapter missing."))?;
    let validated = adapter.validate(&config).map_err(api_error_from_adapter)?;
    validate_source_credential(state, &validated.config).await?;
    let template_meta = template_id
        .as_deref()
        .and_then(crate::pipeline::templates::template);
    let name = body
        .name
        .and_then(clean_source_name)
        .or(validated.name)
        .unwrap_or_else(|| {
            template_meta
                .as_ref()
                .map(|template| template.label.to_string())
                .unwrap_or_else(|| fallback_name(&body.kind, &validated.config))
        });
    let interval = body
        .interval_seconds
        .unwrap_or_else(|| {
            template_meta
                .as_ref()
                .map(|template| template.default_interval_seconds)
                .unwrap_or_else(|| adapter.default_interval_seconds())
        })
        .clamp(
            template_meta
                .as_ref()
                .map(|template| template.min_interval_seconds)
                .unwrap_or_else(|| adapter.min_interval_seconds()),
            7 * 24 * 60 * 60,
        );
    let labels = body.labels.unwrap_or(validated.labels);
    let folder_id = validate_source_folder(state, body.folder_id).await?;
    let retention_days = validate_source_retention(body.retention_days)?;

    let source = repo::create_source(
        &state.pool,
        repo::NewSource {
            kind: "pipeline".to_string(),
            name,
            config: validated.config,
            labels,
            enabled: body.enabled.unwrap_or(true),
            hidden: body.hidden.unwrap_or(false),
            folder_id,
            interval_seconds: interval as i64,
            retention_days,
        },
    )
    .await
    .map_err(|error| ApiError::internal("source_create_failed", error))?;

    repo::source_view(&state.pool, &source.id)
        .await
        .map_err(|error| ApiError::internal("source_unavailable", error))?
        .ok_or_else(|| ApiError::internal("source_unavailable", "Source disappeared"))
}

async fn create_source(
    State(state): State<AppState>,
    Json(body): Json<CreateSourceRequest>,
) -> Result<Response, ApiError> {
    let view = insert_source(&state, body).await?;
    Ok((StatusCode::CREATED, Json(view)).into_response())
}

#[derive(Debug, Default)]
enum NullableRetention {
    #[default]
    Missing,
    Days(u64),
    Null,
    Invalid,
}

impl<'de> Deserialize<'de> for NullableRetention {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        Ok(match value {
            Value::Null => Self::Null,
            Value::Number(number) => match number.as_u64() {
                Some(days) => Self::Days(days),
                None => Self::Invalid,
            },
            _ => Self::Invalid,
        })
    }
}

#[derive(Debug, Deserialize)]
struct PatchSourceRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    config: Option<Value>,
    #[serde(default)]
    labels: Option<Vec<String>>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    hidden: Option<bool>,
    #[serde(default)]
    folder_id: Option<String>,
    #[serde(default)]
    interval_seconds: Option<u64>,
    #[serde(default)]
    retention_days: NullableRetention,
}

async fn update_source(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<PatchSourceRequest>,
) -> Result<Json<SourceView>, ApiError> {
    let source_lock = state.ingestor.source_lock(&id).await;
    let _guard = source_lock.lock().await;
    let existing = repo::get_source(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("source_unavailable", error))?
        .ok_or_else(|| ApiError::not_found("source_not_found", "That source does not exist."))?;
    let adapter = state
        .registry
        .get("pipeline")
        .ok_or_else(|| ApiError::internal("unknown_kind", "Pipeline adapter missing."))?;

    let provided_config = body.config.is_some();
    let config = match body.config.clone() {
        Some(config) if config.get("pipeline").is_some() => config,
        Some(config) => {
            let edit_kind = existing
                .template
                .clone()
                .unwrap_or_else(|| existing.kind.clone());
            normalize_source_config(&edit_kind, config)?.0
        }
        None => existing.config(),
    };
    let validated = adapter.validate(&config).map_err(api_error_from_adapter)?;
    validate_source_credential(&state, &validated.config).await?;
    let reset_fetch_state = provided_config && validated.config != existing.config();
    let name = body
        .name
        .and_then(clean_source_name)
        .unwrap_or(existing.name.clone());
    let labels = body.labels.unwrap_or_else(|| existing.labels());
    let interval = body
        .interval_seconds
        .unwrap_or(existing.interval_seconds.max(60) as u64)
        .clamp(adapter.min_interval_seconds(), 7 * 24 * 60 * 60);
    let folder_id = match body.folder_id {
        Some(raw) => validate_source_folder(&state, Some(raw)).await?,
        None => existing.folder_id.clone(),
    };
    let retention_days = match body.retention_days {
        NullableRetention::Missing => existing.retention_days,
        NullableRetention::Null => None,
        NullableRetention::Days(days) => validate_source_retention(Some(days))?,
        NullableRetention::Invalid => {
            return Err(ApiError::bad_request(
                "invalid_retention",
                "Retention must be a whole number of days or null.",
            ));
        }
    };

    let updated = repo::update_source(
        &state.pool,
        &id,
        repo::SourceUpdate {
            name,
            config: validated.config,
            labels,
            enabled: body.enabled.unwrap_or(existing.enabled()),
            hidden: body.hidden.unwrap_or(existing.hidden != 0),
            folder_id,
            interval_seconds: interval as i64,
            retention_days,
            reset_fetch_state,
        },
    )
    .await
    .map_err(|error| ApiError::internal("source_update_failed", error))?;
    if updated.is_none() {
        return Err(ApiError::not_found(
            "source_not_found",
            "That source does not exist.",
        ));
    }

    let view = repo::source_view(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("source_unavailable", error))?
        .ok_or_else(|| ApiError::not_found("source_not_found", "That source does not exist."))?;
    Ok(Json(view))
}

async fn delete_source(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let source_lock = state.ingestor.source_lock(&id).await;
    let _guard = source_lock.lock().await;
    let deleted = repo::delete_source(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("source_delete_failed", error))?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(
            "source_not_found",
            "That source does not exist.",
        ))
    }
}

async fn refresh_source(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let exists = repo::get_source(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("source_unavailable", error))?;
    if exists.is_none() {
        return Err(ApiError::not_found(
            "source_not_found",
            "That source does not exist.",
        ));
    }
    let ingestor = state.ingestor.clone();
    tokio::spawn(async move {
        let _ = ingestor.refresh_source(&id, true).await;
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "queued": true }))))
}

async fn backfill_source(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let source = repo::get_source(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("source_unavailable", error))?;
    let Some(source) = source else {
        return Err(ApiError::not_found(
            "source_not_found",
            "That source does not exist.",
        ));
    };
    let adapter = state
        .registry
        .get(&source.kind)
        .ok_or_else(|| ApiError::bad_request("unknown_kind", "Unknown source kind."))?;
    if !adapter.supports_backfill_for(&source.config()) {
        return Err(ApiError::bad_request(
            "backfill_unsupported",
            "This source does not fetch older pages.",
        ));
    }
    let ingestor = state.ingestor.clone();
    tokio::spawn(async move {
        let _ = ingestor.backfill_source(&id).await;
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "queued": true }))))
}

#[derive(Debug, Deserialize)]
struct TestSourceRequest {
    kind: String,
    config: Value,
}

async fn test_source(
    State(state): State<AppState>,
    Json(body): Json<TestSourceRequest>,
) -> Result<Json<TestOutcome>, ApiError> {
    let (config, _) = normalize_source_config(&body.kind, body.config)?;
    state
        .ingestor
        .test_source("pipeline", &config)
        .await
        .map(Json)
        .map_err(|error| match error {
            crate::ingest::IngestError::Adapter(error) => api_error_from_adapter(error),
            other => ApiError::internal("source_test_failed", other),
        })
}

#[derive(Debug, Deserialize)]
struct PipelineRequest {
    pipeline: Value,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    credential_id: Option<String>,
    #[serde(default)]
    template: Option<String>,
    #[serde(default)]
    content_mode: Option<String>,
    #[serde(default)]
    max_items: Option<usize>,
    #[serde(default)]
    include_outputs: bool,
}

impl PipelineRequest {
    fn config(&self) -> Value {
        json!({
            "pipeline": self.pipeline,
            "params": self.params,
            "credential_id": self.credential_id,
            "template": self.template,
            "content_mode": self.content_mode,
        })
    }
}

#[derive(Debug, Deserialize)]
struct BuildPipelineRequest {
    template: String,
    #[serde(default)]
    params: Value,
}

async fn build_pipeline(Json(body): Json<BuildPipelineRequest>) -> Result<Json<Value>, ApiError> {
    let template = crate::pipeline::templates::template(&body.template)
        .ok_or_else(|| ApiError::bad_request("unknown_template", "Unknown pipeline template."))?;
    let pipeline = (template.build)(&body.params).map_err(|error| {
        ApiError::bad_request("invalid_config", format!("invalid pipeline: {error}"))
    })?;
    pipeline.validate().map_err(|error| {
        ApiError::bad_request("invalid_config", format!("invalid pipeline: {error}"))
    })?;
    let config = json!({
        "pipeline": pipeline,
        "template": body.template,
        "params": body.params,
    });
    let adapter = crate::adapters::pipeline::PipelineAdapter;
    let validated = adapter.validate(&config).map_err(api_error_from_adapter)?;
    let content_mode = match crate::adapters::pipeline::source_content_mode(&config, &pipeline) {
        crate::pipeline::schema::ContentMode::Media => "media",
        crate::pipeline::schema::ContentMode::Article => "article",
    };
    Ok(Json(json!({
        "pipeline": pipeline,
        "template": body.template,
        "content_mode": content_mode,
        "supports_backfill": pipeline.supports_backfill(),
        "host": validated.host,
    })))
}

async fn pipeline_editor_schema() -> Json<crate::pipeline::editor::EditorSchema> {
    Json(crate::pipeline::editor::schema())
}

async fn validate_pipeline(Json(body): Json<PipelineRequest>) -> Result<Json<Value>, ApiError> {
    let config = body.config();
    match pipeline_validation(&config) {
        Ok(value) => Ok(Json(value)),
        Err(error) if error.status == StatusCode::BAD_REQUEST => Ok(Json(json!({
            "valid": false,
            "errors": [{
                "path": editor_error_path(&error.message),
                "message": error.message,
            }],
        }))),
        Err(error) => Err(error),
    }
}

fn pipeline_validation(config: &Value) -> Result<Value, ApiError> {
    let adapter = crate::adapters::pipeline::PipelineAdapter;
    let validated = adapter.validate(config).map_err(api_error_from_adapter)?;
    let pipeline =
        crate::adapters::pipeline::parse_source_config(config).map_err(api_error_from_adapter)?;
    let content_mode = match crate::adapters::pipeline::source_content_mode(config, &pipeline) {
        crate::pipeline::schema::ContentMode::Media => "media",
        crate::pipeline::schema::ContentMode::Article => "article",
    };
    Ok(json!({
        "valid": true,
        "errors": [],
        "host": validated.host,
        "template": crate::adapters::pipeline::source_template(config),
        "content_mode": content_mode,
        "supports_backfill": adapter.supports_backfill_for(config),
        "credential_required": crate::adapters::pipeline::auth_requires_credential(&pipeline),
    }))
}

/// Best-effort mapping from a validation message to the field that owns it.
/// Messages are written by the schema validators and start with a dotted path.
fn editor_error_path(message: &str) -> &str {
    let mut message = message.trim();
    for prefix in [
        "invalid pipeline: ",
        "invalid mapping: ",
        "invalid filter: ",
    ] {
        while let Some(rest) = message.strip_prefix(prefix) {
            message = rest.trim();
        }
    }
    let candidate = message
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches(':');
    for prefix in [
        "http.",
        "feed.",
        "expand.",
        "resolve.",
        "transform.",
        "filter.",
        "map.",
        "fallback.",
        "sample.",
        "pagination.",
        "backfill.",
        "limits.",
        "auth.",
        "mapping.",
        "output.",
    ] {
        if candidate.starts_with(prefix) {
            return candidate;
        }
    }
    ""
}

async fn trace_pipeline(
    State(state): State<AppState>,
    Json(body): Json<PipelineRequest>,
) -> Result<Json<crate::ingest::PipelineTrace>, ApiError> {
    let config = body.config();
    state
        .ingestor
        .trace_pipeline(&config, body.max_items.unwrap_or(3), body.include_outputs)
        .await
        .map(Json)
        .map_err(|error| match error {
            crate::ingest::IngestError::Adapter(error) => api_error_from_adapter(error),
            other => ApiError::internal("pipeline_trace_failed", other),
        })
}

#[derive(Serialize)]
struct ChannelsResponse {
    channels: Vec<ChannelView>,
}

#[derive(Debug, Deserialize)]
struct VisibilityParams {
    #[serde(default)]
    include_hidden_sources: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct ChannelListParams {
    include_hidden_sources: Option<bool>,
    include_counts: Option<bool>,
}

// Rail, editor and ranked pages can share totals only for the same scope.
fn channel_count_key(
    row: &crate::model::ChannelRow,
    view: Option<&str>,
    include_hidden_sources: bool,
) -> String {
    format!(
        "channel:{}:{}:{}:{include_hidden_sources}",
        row.id,
        row.updated_at,
        view.unwrap_or_default()
    )
}

async fn list_channels(
    State(state): State<AppState>,
    Query(params): Query<ChannelListParams>,
) -> Result<Json<ChannelsResponse>, ApiError> {
    Ok(Json(ChannelsResponse {
        channels: channel_views(
            &state,
            params.include_hidden_sources.unwrap_or(false),
            params.include_counts.unwrap_or(true),
        )
        .await?,
    }))
}

async fn channel_views(
    state: &AppState,
    include_hidden_sources: bool,
    include_counts: bool,
) -> Result<Vec<ChannelView>, ApiError> {
    let generation = repo::content_generation(&state.pool)
        .await
        .map_err(|error| ApiError::internal("channels_unavailable", error))?;
    let mut views = Vec::new();
    for (id, name, base_sort) in [
        ("for-you", "For You", "new"),
        ("today", "Today", "new"),
        ("saved", "Saved", "saved"),
    ] {
        let mut sort = base_sort.to_string();
        let mut filter = None;
        if id == "for-you" && state.config.recommendations {
            sort = "recommended".to_string();
            filter = Some(for_you_filter());
        }
        if id == "today" {
            if state.config.recommendations {
                sort = "recommended".to_string();
            }
            filter = Some(today_filter());
        }
        let query = repo::ItemQuery {
            channel: id.to_string(),
            state: "all".to_string(),
            sort: if sort == "recommended" {
                "new".to_string()
            } else {
                sort.clone()
            },
            limit: 30,
            filter,
            include_hidden_sources,
            ..repo::ItemQuery::default()
        };
        let counts = if include_counts {
            let key = format!("builtin:{id}:{include_hidden_sources}:{generation}");
            Some(cached_channel_counts(state, key, query).await?)
        } else {
            None
        };
        views.push(ChannelView {
            id: id.to_string(),
            name: name.to_string(),
            builtin: true,
            filter: None,
            sort: sort.to_string(),
            position: 0,
            enabled: true,
            hidden: false,
            views: Vec::new(),
            source_ids: Vec::new(),
            unread_count: counts
                .as_ref()
                .map(|c| if id == "saved" { c.total } else { c.unread }),
            total_count: counts.map(|c| c.total),
            created_at: None,
            updated_at: None,
        });
    }

    for row in repo::list_channels(&state.pool)
        .await
        .map_err(|error| ApiError::internal("channels_unavailable", error))?
    {
        let source_ids = repo::channel_source_ids(&state.pool, &row.id)
            .await
            .map_err(|error| ApiError::internal("channels_unavailable", error))?;
        let counts = if include_counts {
            let query = channel_query(&row, &source_ids, "all", include_hidden_sources);
            let key = channel_count_key(&row, None, include_hidden_sources);
            Some(cached_channel_counts(state, format!("{key}:{generation}"), query).await?)
        } else {
            None
        };
        let filter = row.filter();
        let enabled = row.enabled();
        let hidden = row.hidden();
        let channel_views = row.views();
        views.push(ChannelView {
            id: row.id,
            name: row.name,
            builtin: false,
            filter: Some(filter),
            sort: row.sort,
            position: row.position,
            enabled,
            hidden,
            views: channel_views,
            source_ids,
            unread_count: counts.as_ref().map(|c| c.unread),
            total_count: counts.map(|c| c.total),
            created_at: Some(row.created_at),
            updated_at: Some(row.updated_at),
        });
    }
    Ok(views)
}

fn channel_query(
    row: &crate::model::ChannelRow,
    source_ids: &[String],
    state_name: &str,
    include_hidden_sources: bool,
) -> repo::ItemQuery {
    repo::ItemQuery {
        channel: "all".to_string(),
        state: state_name.to_string(),
        sort: if row.sort == "top" {
            "top"
        } else if row.sort == "recommended" {
            "recommended"
        } else {
            "new"
        }
        .to_string(),
        limit: 30,
        filter: Some(row.filter()),
        channel_sources: source_ids.to_vec(),
        include_hidden_sources,
        ..repo::ItemQuery::default()
    }
}

async fn cached_channel_counts(
    state: &AppState,
    key: String,
    query: repo::ItemQuery,
) -> Result<Counts, ApiError> {
    {
        let cache = state.channel_counts.lock().await;
        if let Some((at, counts)) = cache.get(&key)
            && at.elapsed() < Duration::from_secs(30)
        {
            return Ok(counts.clone());
        }
    }
    let counts = repo::item_counts(&state.pool, &query, state.fts_enabled)
        .await
        .map_err(|error| ApiError::internal("channel_counts_unavailable", error))?;
    let mut cache = state.channel_counts.lock().await;
    cache.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(300));
    cache.insert(key, (Instant::now(), counts.clone()));
    Ok(counts)
}

fn channel_name(raw: &str) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "channel_name_required",
            "A channel name is required.",
        ));
    }
    if name.chars().count() > 80 {
        return Err(ApiError::bad_request(
            "channel_name_too_long",
            "Channel names are limited to 80 characters.",
        ));
    }
    Ok(name.to_string())
}

fn channel_sort(raw: Option<&str>) -> Result<String, ApiError> {
    match raw.unwrap_or("new") {
        "new" => Ok("new".to_string()),
        "recommended" => Ok("recommended".to_string()),
        "top" => Ok("top".to_string()),
        _ => Err(ApiError::bad_request(
            "invalid_channel_sort",
            "Channel sort must be new, recommended, or top.",
        )),
    }
}

fn sanitize_channel_filter(filter: ChannelFilter) -> Result<ChannelFilter, ApiError> {
    filter
        .sanitize()
        .map_err(|message| ApiError::bad_request("invalid_channel_filter", message))
}

async fn validate_source_ids(
    state: &AppState,
    source_ids: Vec<String>,
) -> Result<Vec<String>, ApiError> {
    let existing: HashSet<String> = repo::list_sources(&state.pool)
        .await
        .map_err(|error| ApiError::internal("sources_unavailable", error))?
        .into_iter()
        .map(|source| source.id)
        .collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in source_ids {
        let id = id.trim().to_string();
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        if !existing.contains(&id) {
            return Err(ApiError::bad_request(
                "unknown_source",
                "A selected channel source does not exist.",
            ));
        }
        out.push(id);
    }
    Ok(out)
}

async fn validate_folder_ids(state: &AppState, folder_ids: &[String]) -> Result<(), ApiError> {
    if folder_ids.is_empty() {
        return Ok(());
    }
    let existing: HashSet<String> = repo::list_folders(&state.pool)
        .await
        .map_err(|error| ApiError::internal("folders_unavailable", error))?
        .into_iter()
        .map(|folder| folder.id)
        .collect();
    if let Some(missing) = folder_ids
        .iter()
        .find(|folder_id| !existing.contains(*folder_id))
    {
        return Err(ApiError::bad_request(
            "unknown_folder",
            format!("The selected channel folder `{missing}` does not exist."),
        ));
    }
    Ok(())
}

async fn validate_channel_folders(
    state: &AppState,
    filter: &ChannelFilter,
) -> Result<(), ApiError> {
    validate_folder_ids(state, &filter.folder_ids).await
}

async fn validate_channel_view_folders(
    state: &AppState,
    views: &[ChannelViewFilter],
) -> Result<(), ApiError> {
    let folder_ids = views
        .iter()
        .flat_map(|view| view.folder_ids.iter().cloned())
        .collect::<Vec<_>>();
    validate_folder_ids(state, &folder_ids).await
}

fn sanitize_channel_views(
    views: Vec<ChannelViewFilter>,
) -> Result<Vec<ChannelViewFilter>, ApiError> {
    if views.len() > 12 {
        return Err(ApiError::bad_request(
            "too_many_channel_views",
            "A channel can have at most 12 view filters.",
        ));
    }
    let mut out = Vec::new();
    let mut ids = HashSet::new();
    for view in views {
        let mut view = view
            .sanitize()
            .map_err(|message| ApiError::bad_request("invalid_channel_view", message))?;
        if view.id.trim().is_empty() || !ids.insert(view.id.clone()) {
            view.id = repo::new_id();
            ids.insert(view.id.clone());
        }
        out.push(view);
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
struct CreateChannelRequest {
    name: String,
    #[serde(default)]
    filter: ChannelFilter,
    #[serde(default)]
    sort: Option<String>,
    #[serde(default)]
    source_ids: Vec<String>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    hidden: Option<bool>,
    #[serde(default)]
    views: Vec<ChannelViewFilter>,
    #[serde(default)]
    position: Option<i64>,
}

async fn insert_channel(
    state: &AppState,
    body: CreateChannelRequest,
) -> Result<ChannelView, ApiError> {
    let name = channel_name(&body.name)?;
    let mut filter = sanitize_channel_filter(body.filter)?;
    validate_channel_folders(state, &filter).await?;
    let sort = channel_sort(body.sort.as_deref())?;
    let source_ids = validate_source_ids(state, body.source_ids).await?;
    let views = sanitize_channel_views(body.views)?;
    validate_channel_view_folders(state, &views).await?;
    filter.explicit_sources = !source_ids.is_empty() || filter.explicit_sources;
    let row = repo::create_channel(
        &state.pool,
        repo::NewChannel {
            name,
            filter,
            sort,
            position: body.position,
            enabled: body.enabled.unwrap_or(true),
            hidden: body.hidden.unwrap_or(false),
            views,
            source_ids,
        },
    )
    .await
    .map_err(|error| ApiError::internal("channel_create_failed", error))?;
    let source_ids = repo::channel_source_ids(&state.pool, &row.id)
        .await
        .map_err(|error| ApiError::internal("channel_unavailable", error))?;
    let query = channel_query(&row, &source_ids, "all", false);
    let generation = repo::content_generation(&state.pool)
        .await
        .map_err(|error| ApiError::internal("channel_unavailable", error))?;
    let key = channel_count_key(&row, None, false);
    let counts = cached_channel_counts(state, format!("{key}:{generation}"), query).await?;
    let filter = row.filter();
    let enabled = row.enabled();
    let hidden = row.hidden();
    let channel_views = row.views();
    Ok(ChannelView {
        id: row.id,
        name: row.name,
        builtin: false,
        filter: Some(filter),
        sort: row.sort,
        position: row.position,
        enabled,
        hidden,
        views: channel_views,
        source_ids,
        unread_count: Some(counts.unread),
        total_count: Some(counts.total),
        created_at: Some(row.created_at),
        updated_at: Some(row.updated_at),
    })
}

async fn create_channel(
    State(state): State<AppState>,
    Json(body): Json<CreateChannelRequest>,
) -> Result<Response, ApiError> {
    let view = insert_channel(&state, body).await?;
    Ok((StatusCode::CREATED, Json(view)).into_response())
}

#[derive(Debug, Deserialize)]
struct PatchChannelRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    filter: Option<ChannelFilter>,
    #[serde(default)]
    sort: Option<String>,
    #[serde(default)]
    source_ids: Option<Vec<String>>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    hidden: Option<bool>,
    #[serde(default)]
    views: Option<Vec<ChannelViewFilter>>,
    #[serde(default)]
    position: Option<i64>,
}

async fn update_channel(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<PatchChannelRequest>,
) -> Result<Json<ChannelView>, ApiError> {
    let existing = repo::get_channel(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("channel_unavailable", error))?
        .ok_or_else(|| ApiError::not_found("channel_not_found", "That channel does not exist."))?;
    let name = match body.name.as_deref() {
        Some(name) => channel_name(name)?,
        None => existing.name.clone(),
    };
    let mut filter = match body.filter {
        Some(filter) => sanitize_channel_filter(filter)?,
        None => existing.filter(),
    };
    validate_channel_folders(&state, &filter).await?;
    let sort = channel_sort(body.sort.as_deref().or(Some(existing.sort.as_str())))?;
    let views = match body.views {
        Some(views) => sanitize_channel_views(views)?,
        None => existing.views(),
    };
    validate_channel_view_folders(&state, &views).await?;
    let source_ids = match body.source_ids {
        Some(ids) => validate_source_ids(&state, ids).await?,
        None => repo::channel_source_ids(&state.pool, &id)
            .await
            .map_err(|error| ApiError::internal("channel_unavailable", error))?,
    };
    filter.explicit_sources = !source_ids.is_empty() || filter.explicit_sources;
    let row = repo::update_channel(
        &state.pool,
        &id,
        repo::ChannelUpdate {
            name,
            filter,
            sort,
            position: body.position.unwrap_or(existing.position),
            enabled: body.enabled.unwrap_or(existing.enabled()),
            hidden: body.hidden.unwrap_or(existing.hidden()),
            views,
            source_ids,
        },
    )
    .await
    .map_err(|error| ApiError::internal("channel_update_failed", error))?
    .ok_or_else(|| ApiError::not_found("channel_not_found", "That channel does not exist."))?;
    let source_ids = repo::channel_source_ids(&state.pool, &row.id)
        .await
        .map_err(|error| ApiError::internal("channel_unavailable", error))?;
    let query = channel_query(&row, &source_ids, "all", false);
    let generation = repo::content_generation(&state.pool)
        .await
        .map_err(|error| ApiError::internal("channel_unavailable", error))?;
    let key = channel_count_key(&row, None, false);
    let counts = cached_channel_counts(&state, format!("{key}:{generation}"), query).await?;
    let filter = row.filter();
    let enabled = row.enabled();
    let hidden = row.hidden();
    let channel_views = row.views();
    Ok(Json(ChannelView {
        id: row.id,
        name: row.name,
        builtin: false,
        filter: Some(filter),
        sort: row.sort,
        position: row.position,
        enabled,
        hidden,
        views: channel_views,
        source_ids,
        unread_count: Some(counts.unread),
        total_count: Some(counts.total),
        created_at: Some(row.created_at),
        updated_at: Some(row.updated_at),
    }))
}

async fn delete_channel(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let deleted = repo::delete_channel(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("channel_delete_failed", error))?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(
            "channel_not_found",
            "That channel does not exist.",
        ))
    }
}

#[derive(Debug, Deserialize)]
struct ReorderChannelsRequest {
    #[serde(default)]
    ids: Vec<String>,
}

async fn reorder_channels(
    State(state): State<AppState>,
    Query(params): Query<VisibilityParams>,
    Json(body): Json<ReorderChannelsRequest>,
) -> Result<Json<ChannelsResponse>, ApiError> {
    repo::reorder_channels(&state.pool, &body.ids)
        .await
        .map_err(|error| ApiError::internal("channel_reorder_failed", error))?;
    Ok(Json(ChannelsResponse {
        channels: channel_views(&state, params.include_hidden_sources.unwrap_or(false), true)
            .await?,
    }))
}

#[derive(Debug, Deserialize)]
struct PreviewChannelRequest {
    #[serde(default)]
    filter: ChannelFilter,
    #[serde(default)]
    source_ids: Vec<String>,
}

async fn preview_channel(
    State(state): State<AppState>,
    Json(body): Json<PreviewChannelRequest>,
) -> Result<Json<Counts>, ApiError> {
    let mut filter = sanitize_channel_filter(body.filter)?;
    validate_channel_folders(&state, &filter).await?;
    let source_ids = validate_source_ids(&state, body.source_ids).await?;
    filter.explicit_sources = !source_ids.is_empty() || filter.explicit_sources;
    let query = repo::ItemQuery {
        channel: "all".to_string(),
        state: "all".to_string(),
        sort: "new".to_string(),
        limit: 30,
        filter: Some(filter),
        channel_sources: source_ids,
        ..repo::ItemQuery::default()
    };
    let counts = repo::item_counts(&state.pool, &query, state.fts_enabled)
        .await
        .map_err(|error| ApiError::internal("channel_preview_failed", error))?;
    Ok(Json(counts))
}

#[derive(Serialize)]
struct RankStatus {
    learned_events: i64,
    blend: f64,
    weights: usize,
    bias: f64,
    model_ready: bool,
}

async fn rank_status(State(state): State<AppState>) -> Result<Json<RankStatus>, ApiError> {
    let rows = repo::interest_weights(&state.pool)
        .await
        .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    let learned_events = repo::learned_event_count(&state.pool)
        .await
        .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    let model = rank::LearnedModel::from_rows(&rows, learned_events, Utc::now());
    Ok(Json(RankStatus {
        learned_events,
        blend: model.blend(),
        weights: model.weights.len(),
        bias: model.bias,
        model_ready: learned_events > 0 && !model.weights.is_empty(),
    }))
}

async fn reset_rank(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let _guard = state.learning_lock.lock().await;
    let (weights, interactions) = repo::reset_learning(&state.pool)
        .await
        .map_err(|error| ApiError::internal("ranking_reset_failed", error))?;
    Ok(Json(json!({
        "weights_cleared": weights,
        "interactions_cleared": interactions,
    })))
}

fn for_you_filter() -> ChannelFilter {
    ChannelFilter {
        max_age_hours: Some(14 * 24),
        ..ChannelFilter::default()
    }
}

fn today_filter() -> ChannelFilter {
    ChannelFilter {
        max_age_hours: Some(24),
        ..ChannelFilter::default()
    }
}

struct ChannelQuerySpec {
    query: repo::ItemQuery,
    ranked: bool,
    explicit_sources: bool,
    count_key: Option<String>,
}

struct ChannelQueryInput {
    channel_id: String,
    state_name: String,
    sort: String,
    source: Option<String>,
    q: Option<String>,
    cursor: Option<String>,
    limit: i64,
    view: Option<String>,
    include_hidden_sources: bool,
}

async fn resolve_channel_query(
    state: &AppState,
    input: ChannelQueryInput,
) -> Result<ChannelQuerySpec, ApiError> {
    let ChannelQueryInput {
        channel_id,
        state_name,
        mut sort,
        source,
        q,
        cursor,
        limit,
        view,
        include_hidden_sources,
    } = input;
    let mut channel = channel_id.clone();

    let mut filter = None;
    let mut channel_sources = Vec::new();
    let mut view_source_labels = Vec::new();
    let mut view_exclude_source_labels = Vec::new();
    let mut view_folder_ids = Vec::new();
    let mut explicit_sources = false;
    let mut rankable = false;
    let mut count_key = None;
    let simple_counts =
        source.is_none() && q.as_deref().unwrap_or("").trim().is_empty() && state_name == "all";

    if !matches!(channel_id.as_str(), "all" | "for-you" | "today" | "saved") {
        let row = repo::get_channel(&state.pool, &channel_id)
            .await
            .map_err(|error| ApiError::internal("channel_unavailable", error))?
            .ok_or_else(|| {
                ApiError::not_found("channel_not_found", "That channel does not exist.")
            })?;
        channel_sources = repo::channel_source_ids(&state.pool, &row.id)
            .await
            .map_err(|error| ApiError::internal("channel_unavailable", error))?;
        let mut base_filter = row.filter();
        if let Some(view) = view
            .as_deref()
            .and_then(|view_id| row.views().into_iter().find(|entry| entry.id == view_id))
        {
            view.merge_into(&mut base_filter);
            view_source_labels = view.source_labels;
            view_exclude_source_labels = view.exclude_source_labels;
            view_folder_ids = view.folder_ids;
        }
        filter = Some(base_filter);
        explicit_sources = !channel_sources.is_empty()
            || filter
                .as_ref()
                .map(|value| !value.labels.is_empty())
                .unwrap_or(false);
        if simple_counts {
            count_key = Some(channel_count_key(
                &row,
                view.as_deref(),
                include_hidden_sources,
            ));
        }
        sort = row.sort;
        channel = "all".to_string();
        rankable = true;
    } else if channel_id == "for-you" && state.config.recommendations {
        sort = "recommended".to_string();
        filter = Some(for_you_filter());
        rankable = true;
    } else if channel_id == "today" {
        filter = Some(today_filter());
        if state.config.recommendations {
            sort = "recommended".to_string();
            rankable = true;
        }
    }
    if simple_counts && count_key.is_none() {
        count_key = Some(format!("builtin:{channel_id}:{}", include_hidden_sources));
    }

    let ranked = rankable && state.config.recommendations && sort == "recommended";
    if !ranked && sort == "recommended" {
        sort = "new".to_string();
    }

    Ok(ChannelQuerySpec {
        query: repo::ItemQuery {
            omit_counts: false,
            channel,
            source,
            ids: Vec::new(),
            state: state_name,
            q,
            sort,
            cursor,
            limit,
            filter,
            channel_sources,
            view_source_labels,
            view_exclude_source_labels,
            view_folder_ids,
            include_hidden_sources,
        },
        ranked,
        explicit_sources,
        count_key,
    })
}

fn encode_ranked_cursor(offset: i64) -> String {
    URL_SAFE_NO_PAD
        .encode(serde_json::json!({ "sort": "recommended", "offset": offset }).to_string())
}

fn decode_ranked_cursor(raw: Option<&str>) -> i64 {
    raw.and_then(|value| URL_SAFE_NO_PAD.decode(value).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value.get("offset").and_then(Value::as_i64))
        .unwrap_or(0)
        .max(0)
}

fn rank_cache_key(
    query: &repo::ItemQuery,
    explicit_sources: bool,
    learned_events: i64,
    interactions: i64,
    generation: i64,
    include_hidden_sources: bool,
) -> String {
    let filter = query
        .filter
        .as_ref()
        .and_then(|value| serde_json::to_string(value).ok())
        .unwrap_or_default();
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
        query.channel,
        query.source.as_deref().unwrap_or_default(),
        query.state,
        query.q.as_deref().unwrap_or_default(),
        query.sort,
        query.channel_sources.join(","),
        query.view_source_labels.join(","),
        query.view_exclude_source_labels.join(","),
        explicit_sources,
        learned_events,
        interactions,
        generation,
        include_hidden_sources,
        filter
    )
}

async fn ranked_items_for_query(
    state: &AppState,
    query: &repo::ItemQuery,
    explicit_sources: bool,
    learned_events: i64,
    interactions: i64,
    generation: i64,
    rank_generation: i64,
) -> Result<Arc<Vec<rank::ScoredItem>>, ApiError> {
    let key = format!(
        "{}|imp:{}",
        rank_cache_key(
            query,
            explicit_sources,
            learned_events,
            interactions,
            generation,
            query.include_hidden_sources,
        ),
        rank_generation
    );
    {
        let cache = state.rank_cache.lock().await;
        if let Some((at, ranked)) = cache.get(&key)
            && at.elapsed() < Duration::from_secs(30)
        {
            return Ok(ranked.clone());
        }
    }
    let candidates =
        repo::candidate_rows(&state.pool, query, state.fts_enabled, rank::CANDIDATE_LIMIT)
            .await
            .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    let events = repo::affinity_events(&state.pool)
        .await
        .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    let affinity = rank::AffinitySnapshot::from_events(&events);
    let learned_rows = repo::interest_weights(&state.pool)
        .await
        .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    let learned = rank::LearnedModel::from_rows(&learned_rows, learned_events, Utc::now());
    let semantic = if state.semantic.enabled() {
        let events = repo::semantic_interest_events(&state.pool, 5_000)
            .await
            .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
        if let Some(interest) = crate::semantic::interest_vector(&events, Utc::now()) {
            let rows = repo::recent_embedding_vectors(&state.pool, 5_000)
                .await
                .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
            Some(rank::SemanticSignals {
                interest,
                items: crate::semantic::vectors_to_map(&rows),
            })
        } else {
            None
        }
    } else {
        None
    };
    let context = rank::RankContext {
        affinity: &affinity,
        learned: Some(&learned),
        semantic: semantic.as_ref(),
        now: Utc::now(),
        explicit_sources,
    };
    let ranked = Arc::new(rank::diversify(rank::rank(candidates, &context)));
    let mut cache = state.rank_cache.lock().await;
    cache.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(120));
    if cache.len() >= 8
        && let Some(key) = cache
            .iter()
            .min_by_key(|(_, (at, _))| *at)
            .map(|(key, _)| key.clone())
    {
        cache.remove(&key);
    }
    cache.insert(key, (Instant::now(), ranked.clone()));
    Ok(ranked)
}

async fn ranked_list_response(
    state: &AppState,
    spec: &ChannelQuerySpec,
) -> Result<ItemListResponse, ApiError> {
    let learned_events = repo::learned_event_count(&state.pool)
        .await
        .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    let interactions = repo::interaction_count(&state.pool)
        .await
        .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    let generation = repo::content_generation(&state.pool)
        .await
        .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    let rank_generation = repo::rank_generation(&state.pool)
        .await
        .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    let ranked = ranked_items_for_query(
        state,
        &spec.query,
        spec.explicit_sources,
        learned_events,
        interactions,
        generation,
        rank_generation,
    )
    .await?;
    let offset = decode_ranked_cursor(spec.query.cursor.as_deref()) as usize;
    let limit = spec.query.limit.clamp(1, 100) as usize;
    let start = offset.min(ranked.len());
    let end = (start + limit).min(ranked.len());
    let items = ranked[start..end]
        .iter()
        .map(|entry| entry.candidate.to_summary())
        .collect();
    let next_cursor = if end < ranked.len() {
        Some(encode_ranked_cursor(end as i64))
    } else {
        None
    };
    let counts = if spec.query.omit_counts {
        None
    } else {
        let count_key = spec.count_key.clone().unwrap_or_else(|| {
            format!(
                "rank-count:{}",
                rank_cache_key(
                    &spec.query,
                    spec.explicit_sources,
                    learned_events,
                    interactions,
                    generation,
                    spec.query.include_hidden_sources
                )
            )
        });
        let count_key = format!("{count_key}:{generation}");
        Some(cached_channel_counts(state, count_key, spec.query.clone()).await?)
    };
    Ok(ItemListResponse {
        items,
        next_cursor,
        counts,
        generated_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    })
}

#[derive(Serialize)]
struct RelatedResponse {
    items: Vec<crate::model::ItemSummary>,
}

async fn get_item_related(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<RelatedResponse>, ApiError> {
    if !state.semantic.enabled() {
        return Ok(Json(RelatedResponse { items: Vec::new() }));
    }
    let target = repo::item_embedding(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("semantic_unavailable", error))?;
    let Some(target) = target else {
        return Ok(Json(RelatedResponse { items: Vec::new() }));
    };
    let dedupe_key = repo::item_dedupe_key(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("semantic_unavailable", error))?;
    let candidates = repo::related_candidates(&state.pool, &id, 5_000)
        .await
        .map_err(|error| ApiError::internal("semantic_unavailable", error))?;
    let mut scored: Vec<(f64, String)> = candidates
        .into_iter()
        .filter(|candidate| {
            dedupe_key.is_none() || candidate.dedupe_key.as_ref() != dedupe_key.as_ref()
        })
        .map(|candidate| {
            (
                crate::semantic::cosine(&target, &candidate.vector),
                candidate.item_id,
            )
        })
        .filter(|(score, _)| *score > 0.05)
        .collect();
    scored.sort_by(|left, right| {
        right
            .0
            .partial_cmp(&left.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.1.cmp(&right.1))
    });
    scored.truncate(5);
    let mut items = Vec::new();
    for (_, item_id) in scored {
        if let Some(summary) = repo::item_summary_by_id(&state.pool, &item_id)
            .await
            .map_err(|error| ApiError::internal("semantic_unavailable", error))?
        {
            items.push(summary);
        }
    }
    Ok(Json(RelatedResponse { items }))
}

#[derive(Debug, Deserialize)]
struct ItemsParams {
    include_counts: Option<bool>,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    sort: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    include_hidden_sources: Option<bool>,
}

async fn list_items(
    State(state): State<AppState>,
    Query(params): Query<ItemsParams>,
) -> Result<Json<ItemListResponse>, ApiError> {
    let channel_id = params.channel.unwrap_or_else(|| "all".to_string());
    let state_name = params.state.unwrap_or_else(|| {
        if channel_id == "saved" {
            "all"
        } else {
            "unread"
        }
        .to_string()
    });
    let mut spec = resolve_channel_query(
        &state,
        ChannelQueryInput {
            channel_id,
            state_name,
            sort: params.sort.unwrap_or_else(|| "new".to_string()),
            source: params.source,
            q: params.q,
            cursor: params.cursor,
            limit: params.limit.unwrap_or(30),
            view: params.view,
            include_hidden_sources: params.include_hidden_sources.unwrap_or(false),
        },
    )
    .await?;
    spec.query.omit_counts = params.include_counts == Some(false);
    if spec.ranked {
        return Ok(Json(ranked_list_response(&state, &spec).await?));
    }
    let response = repo::list_items(&state.pool, &spec.query, state.fts_enabled)
        .await
        .map_err(|error| ApiError::internal("items_unavailable", error))?;
    Ok(Json(response))
}

#[derive(Debug, Deserialize)]
struct FetchMoreRequest {
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    include_hidden_sources: Option<bool>,
}

#[derive(Debug, Serialize)]
struct FetchMoreSource {
    id: String,
    name: String,
    kind: String,
    mode: &'static str,
    seen: usize,
    new: usize,
    error: Option<String>,
    note: Option<String>,
}

/// Load more first walks the local item cursor. When that cursor is exhausted
/// this endpoint asks the sources behind the visible channel for another page.
/// Kinds with real backfill fetch older items; the rest refresh their current
/// window. The cap keeps a click from opening a large number of upstream calls.
async fn fetch_more_items(
    State(state): State<AppState>,
    Json(body): Json<FetchMoreRequest>,
) -> Result<Json<Value>, ApiError> {
    let FetchMoreRequest {
        channel,
        source,
        view,
        q,
        include_hidden_sources,
    } = body;
    let channel_id = channel.unwrap_or_else(|| "all".to_string());
    if channel_id == "saved" {
        return Ok(Json(json!({
            "attempted": 0,
            "matching_sources": 0,
            "remaining_sources": 0,
            "new": 0,
            "seen": 0,
            "errors": [],
            "sources": [],
            "items": [],
            "counts": null,
        })));
    }
    let include_hidden = include_hidden_sources.unwrap_or(false);
    let all_sources = repo::list_sources(&state.pool)
        .await
        .map_err(|error| ApiError::internal("sources_unavailable", error))?;
    let mut selected = if let Some(source_id) = source.clone() {
        let source = all_sources
            .into_iter()
            .find(|source| source.id == source_id)
            .ok_or_else(|| {
                ApiError::not_found("source_not_found", "That source does not exist.")
            })?;
        if source.enabled() {
            vec![source]
        } else {
            Vec::new()
        }
    } else if !matches!(channel_id.as_str(), "all" | "for-you" | "today") {
        let row = repo::get_channel(&state.pool, &channel_id)
            .await
            .map_err(|error| ApiError::internal("channel_unavailable", error))?
            .ok_or_else(|| {
                ApiError::not_found("channel_not_found", "That channel does not exist.")
            })?;
        let filter = row.filter();
        let source_ids = repo::channel_source_ids(&state.pool, &row.id)
            .await
            .map_err(|error| ApiError::internal("channel_unavailable", error))?;
        let folders = repo::list_folders(&state.pool)
            .await
            .map_err(|error| ApiError::internal("folders_unavailable", error))?;
        let views = row.views();
        let view = view
            .as_deref()
            .and_then(|id| views.into_iter().find(|view| view.id == id));
        matching_channel_sources(
            all_sources,
            &folders,
            &filter,
            &source_ids,
            view.as_ref(),
            include_hidden,
        )
    } else {
        all_sources
            .into_iter()
            .filter(|source| source.enabled() && (include_hidden || source.hidden == 0))
            .collect()
    };
    selected.sort_by(|left, right| {
        left.last_fetch_at
            .cmp(&right.last_fetch_at)
            .then_with(|| left.name.cmp(&right.name))
    });
    let matching_sources = selected.len();
    selected.truncate(3);
    let mut results = Vec::new();
    let mut errors = Vec::new();
    let mut total_new = 0usize;
    let mut total_seen = 0usize;
    let mut new_ids = Vec::new();
    for source in selected {
        let Some(adapter) = state.registry.get(&source.kind) else {
            let message = format!("unknown source kind `{}`", source.kind);
            errors.push(format!("{}: {message}", source.name));
            results.push(FetchMoreSource {
                id: source.id,
                name: source.name,
                kind: source.kind,
                mode: "refresh",
                seen: 0,
                new: 0,
                error: Some(message),
                note: None,
            });
            continue;
        };
        let supports_backfill = adapter.supports_backfill_for(&source.config());
        let mode = if supports_backfill {
            "backfill"
        } else {
            "refresh"
        };
        let outcome = if supports_backfill {
            state.ingestor.backfill_source(&source.id).await
        } else {
            state.ingestor.refresh_source(&source.id, true).await
        };
        match outcome {
            Ok(outcome) => {
                total_new += outcome.new;
                total_seen += outcome.seen;
                new_ids.extend(outcome.new_ids);
                let note = (outcome.new == 0 && source.kind == "youtube")
                    .then(|| outcome.warnings.first().cloned())
                    .flatten();
                results.push(FetchMoreSource {
                    id: source.id,
                    name: source.name,
                    kind: source.kind,
                    mode,
                    seen: outcome.seen,
                    new: outcome.new,
                    error: None,
                    note,
                });
            }
            Err(error) => {
                let message = error.to_string();
                errors.push(format!("{}: {message}", source.name));
                results.push(FetchMoreSource {
                    id: source.id,
                    name: source.name,
                    kind: source.kind,
                    mode,
                    seen: 0,
                    new: 0,
                    error: Some(message),
                    note: None,
                });
            }
        }
    }
    let attempted = results.len();
    new_ids.sort();
    new_ids.dedup();
    let mut items = Vec::new();
    let mut counts = None;
    if !new_ids.is_empty() {
        let spec = resolve_channel_query(
            &state,
            ChannelQueryInput {
                channel_id: channel_id.clone(),
                state_name: "all".to_string(),
                sort: "new".to_string(),
                source: source.clone(),
                q: q.clone(),
                cursor: None,
                limit: 100,
                view: view.clone(),
                include_hidden_sources: include_hidden,
            },
        )
        .await?;
        counts = Some(
            repo::item_counts(&state.pool, &spec.query, state.fts_enabled)
                .await
                .map_err(|error| ApiError::internal("items_unavailable", error))?,
        );
        for chunk in new_ids.chunks(100) {
            let mut query = spec.query.clone();
            query.omit_counts = true;
            query.ids = chunk.to_vec();
            query.limit = chunk.len() as i64;
            let page = repo::list_items(&state.pool, &query, state.fts_enabled)
                .await
                .map_err(|error| ApiError::internal("items_unavailable", error))?;
            items.extend(page.items);
        }
    }
    Ok(Json(json!({
        "attempted": attempted,
        "matching_sources": matching_sources,
        "remaining_sources": matching_sources.saturating_sub(attempted),
        "new": total_new,
        "seen": total_seen,
        "errors": errors,
        "sources": results,
        "items": items,
        "counts": counts,
    })))
}

fn folder_subtree(folders: &[FolderRow], roots: &[String]) -> HashSet<String> {
    if roots.is_empty() {
        return HashSet::new();
    }
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    for folder in folders {
        if let Some(parent) = folder.parent_id.as_ref() {
            children
                .entry(parent.clone())
                .or_default()
                .push(folder.id.clone());
        }
    }
    let mut out = HashSet::new();
    let mut stack = roots.to_vec();
    while let Some(id) = stack.pop() {
        if out.insert(id.clone())
            && let Some(children) = children.get(&id)
        {
            stack.extend(children.iter().cloned());
        }
    }
    out
}

fn matching_channel_sources(
    sources: Vec<SourceRow>,
    folders: &[FolderRow],
    filter: &ChannelFilter,
    source_ids: &[String],
    view: Option<&ChannelViewFilter>,
    include_hidden: bool,
) -> Vec<SourceRow> {
    if filter.explicit_sources && source_ids.is_empty() {
        return Vec::new();
    }
    let allowed_sources: Option<HashSet<&str>> = filter
        .explicit_sources
        .then(|| source_ids.iter().map(String::as_str).collect());
    let base_labels: HashSet<String> = filter
        .labels
        .iter()
        .map(|label| label.to_lowercase())
        .collect();
    let base_folders = folder_subtree(folders, &filter.folder_ids);
    let view_labels: HashSet<String> = view
        .map(|view| {
            view.source_labels
                .iter()
                .map(|label| label.to_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let view_exclude_labels: HashSet<String> = view
        .map(|view| {
            view.exclude_source_labels
                .iter()
                .map(|label| label.to_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let view_folders = view
        .map(|view| folder_subtree(folders, &view.folder_ids))
        .unwrap_or_default();
    let view_has_folder_rule = view
        .map(|view| !view.folder_ids.is_empty())
        .unwrap_or(false);
    sources
        .into_iter()
        .filter(|source| {
            if !source.enabled() || (!include_hidden && source.hidden != 0) {
                return false;
            }
            if let Some(allowed) = allowed_sources.as_ref()
                && !allowed.contains(source.id.as_str())
            {
                return false;
            }
            let labels: HashSet<String> = source
                .labels()
                .iter()
                .map(|label| label.to_lowercase())
                .collect();
            if !base_labels.is_empty() && !base_labels.iter().any(|label| labels.contains(label)) {
                return false;
            }
            if !view_labels.is_empty() && !view_labels.iter().any(|label| labels.contains(label)) {
                return false;
            }
            if view_exclude_labels
                .iter()
                .any(|label| labels.contains(label))
            {
                return false;
            }
            if !filter.folder_ids.is_empty() {
                let Some(folder_id) = source.folder_id.as_deref() else {
                    return false;
                };
                if !base_folders.contains(folder_id) {
                    return false;
                }
            }
            if view_has_folder_rule {
                let Some(folder_id) = source.folder_id.as_deref() else {
                    return false;
                };
                if !view_folders.contains(folder_id) {
                    return false;
                }
            }
            true
        })
        .collect()
}

#[derive(Debug, Deserialize)]
struct MarkAllReadRequest {
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    include_hidden_sources: Option<bool>,
}

async fn mark_all_read(
    State(state): State<AppState>,
    Json(body): Json<MarkAllReadRequest>,
) -> Result<Json<Value>, ApiError> {
    let channel_id = body.channel.unwrap_or_else(|| "all".to_string());
    let spec = resolve_channel_query(
        &state,
        ChannelQueryInput {
            channel_id,
            state_name: "unread".to_string(),
            sort: "new".to_string(),
            source: body.source,
            q: body.q,
            cursor: None,
            limit: 1,
            view: body.view,
            include_hidden_sources: body.include_hidden_sources.unwrap_or(false),
        },
    )
    .await?;
    let marked = repo::mark_items_read(&state.pool, &spec.query, state.fts_enabled)
        .await
        .map_err(|error| ApiError::internal("mark_read_failed", error))?;
    Ok(Json(json!({ "marked": marked })))
}

#[derive(Debug, Deserialize)]
struct HiddenParams {
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_hidden_items(
    State(state): State<AppState>,
    Query(params): Query<HiddenParams>,
) -> Result<Json<Value>, ApiError> {
    let items = repo::list_hidden_items(&state.pool, params.limit.unwrap_or(100))
        .await
        .map_err(|error| ApiError::internal("hidden_unavailable", error))?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
struct MediaParams {
    url: Option<String>,
    #[serde(default)]
    full: Option<bool>,
}

const MAX_MEDIA_BYTES: usize = 2 * 1024 * 1024;
const MAX_FULL_MEDIA_BYTES: usize = 8 * 1024 * 1024;

async fn media_proxy(
    State(state): State<AppState>,
    Query(params): Query<MediaParams>,
) -> Result<Response, ApiError> {
    let raw = params.url.unwrap_or_default();
    let parsed = Url::parse(raw.trim())
        .map_err(|_| ApiError::bad_request("media_url_invalid", "That media URL is not valid."))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(ApiError::bad_request(
            "media_url_invalid",
            "Only public http(s) image URLs are supported.",
        ));
    }
    let url = parsed.to_string();
    let full = params.full.unwrap_or(false);
    let max_bytes = if full {
        MAX_FULL_MEDIA_BYTES
    } else {
        MAX_MEDIA_BYTES
    };
    let hash = hex_sha256(&url);
    if let Some((content_type, bytes)) = repo::get_cached_media(&state.pool, &hash)
        .await
        .map_err(|error| ApiError::internal("media_cache_unavailable", error))?
    {
        return Ok(media_response(content_type, bytes));
    }

    let response = state
        .media_client
        .get(
            &url,
            &[(
                "Accept",
                "image/avif,image/webp,image/png,image/jpeg,image/gif;q=0.9,*/*;q=0.1",
            )],
            max_bytes,
        )
        .await
        .map_err(|error| match error {
            crate::http_client::HttpError::TooLarge => ApiError::bad_request(
                "media_too_large",
                if full {
                    "That image exceeds the 8 MB reader limit."
                } else {
                    "That image exceeds the 2 MB thumbnail limit."
                },
            ),
            crate::http_client::HttpError::BlockedAddress(_) => {
                ApiError::bad_request("media_blocked", "That image host is not allowed.")
            }
            other => ApiError::bad_request(
                "media_unavailable",
                format!("Could not fetch the image: {other}"),
            ),
        })?;
    if !response.is_success() {
        return Err(ApiError::bad_request(
            "media_unavailable",
            "The image host did not return a successful response.",
        ));
    }
    let declared = response
        .content_type
        .as_deref()
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let content_type = sniff_image_type(&response.body)
        .or_else(|| {
            (!declared.is_empty() && declared.starts_with("image/") && declared != "image/svg+xml")
                .then_some(declared)
        })
        .ok_or_else(|| {
            ApiError::bad_request(
                "media_unsupported",
                "That URL did not return a supported image.",
            )
        })?;
    repo::store_cached_media(&state.pool, &hash, &url, &content_type, &response.body)
        .await
        .map_err(|error| ApiError::internal("media_cache_failed", error))?;
    Ok(media_response(content_type, response.body))
}

fn hex_sha256(value: &str) -> String {
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn sniff_image_type(bytes: &[u8]) -> Option<String> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg".to_string());
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png".to_string());
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif".to_string());
    }
    if bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("image/webp".to_string());
    }
    if bytes.len() > 12
        && &bytes[4..8] == b"ftyp"
        && (&bytes[8..12] == b"avif" || &bytes[8..12] == b"avis")
    {
        return Some("image/avif".to_string());
    }
    None
}

fn media_response(content_type: String, bytes: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(bytes));
    if let Ok(value) = header::HeaderValue::from_str(&content_type) {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, max-age=86400"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    response
}

async fn get_item(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ItemDetail>, ApiError> {
    repo::get_item(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("item_unavailable", error))?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("item_not_found", "That item does not exist."))
}

#[derive(Serialize)]
struct ReaderResponse {
    url: String,
    host: String,
    title: Option<String>,
    content_html: String,
    content_text: String,
    truncated: bool,
}

async fn get_item_reader(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ReaderResponse>, ApiError> {
    let detail = repo::get_item(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("item_unavailable", error))?
        .ok_or_else(|| ApiError::not_found("item_not_found", "That item does not exist."))?;
    let url = detail
        .summary
        .url
        .clone()
        .filter(|value| value.starts_with("http://") || value.starts_with("https://"))
        .ok_or_else(|| {
            ApiError::bad_request(
                "reader_url_missing",
                "This item has no web page to extract.",
            )
        })?;
    let host = url::Url::parse(&url)
        .ok()
        .and_then(|value| value.host_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "unknown".to_string());
    let response = state
        .reader_client
        .get_capped(
            &url,
            &[("Accept", "text/html,application/xhtml+xml;q=0.9,*/*;q=0.1")],
            2 * 1024 * 1024,
        )
        .await
        .map_err(|error| api_error_from_adapter(AdapterError::from(error)))?;
    if !response.is_success() {
        return Err(ApiError::bad_request(
            "reader_unavailable",
            "The original page did not return a readable response.",
        ));
    }
    if let Some(content_type) = response.content_type.as_deref()
        && !content_type.to_ascii_lowercase().contains("html")
    {
        return Err(ApiError::bad_request(
            "reader_unsupported",
            "The original page is not an HTML article.",
        ));
    }
    let html = String::from_utf8_lossy(&response.body);
    let article = readability::extract(&html, &url, response.truncated).ok_or_else(|| {
        ApiError::bad_request(
            "reader_unavailable",
            "A readable article body was not found on the original page.",
        )
    })?;
    Ok(Json(ReaderResponse {
        url,
        host,
        title: article.title,
        content_html: article.content_html,
        content_text: article.content_text,
        truncated: article.truncated,
    }))
}

#[derive(Debug, Deserialize)]
struct StateRequest {
    #[serde(default)]
    read: Option<bool>,
    #[serde(default)]
    saved: Option<bool>,
    #[serde(default)]
    hidden: Option<bool>,
}

#[derive(Serialize)]
struct StateResponse {
    state: ItemStateView,
}

async fn set_item_state(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<StateRequest>,
) -> Result<Json<StateResponse>, ApiError> {
    let state_view = repo::set_item_state(
        &state.pool,
        &id,
        repo::StatePatch {
            read: body.read,
            saved: body.saved,
            hidden: body.hidden,
        },
    )
    .await
    .map_err(|error| ApiError::internal("state_update_failed", error))?
    .ok_or_else(|| ApiError::not_found("item_not_found", "That item does not exist."))?;
    Ok(Json(StateResponse { state: state_view }))
}

async fn learn_from_interaction(
    state: &AppState,
    item_id: &str,
    kind: &str,
    value: f64,
) -> Result<(), ApiError> {
    let _guard = state.learning_lock.lock().await;
    let learned_events = repo::learned_event_count(&state.pool)
        .await
        .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    let Some((label, learning_rate)) = rank::learning_signal(kind, value, learned_events) else {
        return Ok(());
    };
    let Some(feature_row) = repo::item_feature_row(&state.pool, item_id)
        .await
        .map_err(|error| ApiError::internal("ranking_unavailable", error))?
    else {
        return Ok(());
    };
    let features = rank::features_for_item(
        &feature_row.source_id,
        &feature_row.kind,
        feature_row.author.as_deref(),
        feature_row.canonical_url.as_deref(),
        &feature_row.tags_json,
        feature_row.language.as_deref(),
        &feature_row.media_json,
    );

    if let Some(positive) = rank::explicit_polarity(kind)
        && let Some(opposite) = repo::recent_opposite_feature_row(&state.pool, !positive, item_id)
            .await
            .map_err(|error| ApiError::internal("ranking_unavailable", error))?
    {
        let opposite_features = rank::features_for_item(
            &opposite.source_id,
            &opposite.kind,
            opposite.author.as_deref(),
            opposite.canonical_url.as_deref(),
            &opposite.tags_json,
            opposite.language.as_deref(),
            &opposite.media_json,
        );
        let mut union: Vec<String> = features
            .iter()
            .chain(opposite_features.iter())
            .cloned()
            .collect();
        union.sort();
        union.dedup();
        let rows = repo::interest_weights_for(&state.pool, &union)
            .await
            .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
        let mut model = rank::LearnedModel::from_rows(&rows, learned_events, Utc::now());
        if positive {
            model.pairwise_update(&features, &opposite_features, learning_rate);
        } else {
            model.pairwise_update(&opposite_features, &features, learning_rate);
        }
        repo::save_interest_weights(&state.pool, &model.exported_weights_for(&union), model.bias)
            .await
            .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
        return Ok(());
    }

    let rows = repo::interest_weights_for(&state.pool, &features)
        .await
        .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    let mut model = rank::LearnedModel::from_rows(&rows, learned_events, Utc::now());
    model.update(&features, label, learning_rate);
    repo::save_interest_weights(
        &state.pool,
        &model.exported_weights_for(&features),
        model.bias,
    )
    .await
    .map_err(|error| ApiError::internal("ranking_unavailable", error))?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct InteractionRequest {
    kind: String,
    #[serde(default)]
    value: Option<f64>,
    #[serde(default)]
    surface: Option<String>,
}

async fn record_interaction(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<InteractionRequest>,
) -> Result<Json<Value>, ApiError> {
    let allowed = [
        "open",
        "dwell",
        "save",
        "unsave",
        "hide",
        "unhide",
        "more_like",
        "less_like",
        "open_original",
        "mark_read",
        "mark_unread",
    ];
    if !allowed.contains(&body.kind.as_str()) {
        return Err(ApiError::bad_request(
            "invalid_interaction",
            "Unknown interaction kind.",
        ));
    }
    let value = body.value.unwrap_or(1.0);
    let found =
        repo::record_interaction(&state.pool, &id, &body.kind, value, body.surface.as_deref())
            .await
            .map_err(|error| ApiError::internal("interaction_failed", error))?;
    if !found {
        return Err(ApiError::not_found(
            "item_not_found",
            "That item does not exist.",
        ));
    }
    if state.config.recommendations
        && let Err(error) = learn_from_interaction(&state, &id, &body.kind, value).await
    {
        tracing::warn!(?error, "learned ranking update failed");
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
struct ImpressionsRequest {
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    surface: Option<String>,
}

async fn record_impressions(
    State(state): State<AppState>,
    Json(body): Json<ImpressionsRequest>,
) -> Result<Json<Value>, ApiError> {
    repo::record_impressions(&state.pool, &body.ids, body.surface.as_deref())
        .await
        .map_err(|error| ApiError::internal("impressions_failed", error))?;
    Ok(Json(json!({ "ok": true })))
}

const MAX_CONFIG_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct ConfigExportRequest {
    #[serde(default)]
    source_ids: Vec<String>,
    #[serde(default)]
    channel_ids: Vec<String>,
}

#[derive(Serialize)]
struct ConfigExportResponse {
    id: String,
    filename: String,
    content: String,
}

fn prune_config_exports(directory: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(48 * 60 * 60);
    for entry in entries.flatten() {
        let path = entry.path();
        let is_json = path.extension().and_then(|value| value.to_str()) == Some("json");
        if !is_json {
            continue;
        }
        if let Ok(modified) = entry.metadata().and_then(|meta| meta.modified())
            && modified < cutoff
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

async fn export_config(
    State(state): State<AppState>,
    Json(body): Json<ConfigExportRequest>,
) -> Result<Json<ConfigExportResponse>, ApiError> {
    let file =
        crate::config_transfer::build_export(&state.pool, &body.source_ids, &body.channel_ids)
            .await
            .map_err(|error| ApiError::bad_request("config_export_failed", format!("{error:#}")))?;
    if file.sources.is_empty() && file.channels.is_empty() {
        return Err(ApiError::bad_request(
            "config_empty",
            "Select at least one source or channel.",
        ));
    }
    let content = serde_json::to_string_pretty(&file)
        .map_err(|error| ApiError::internal("config_export_failed", error))?;
    let directory = state.data_dir.join("exports");
    std::fs::create_dir_all(&directory)
        .map_err(|error| ApiError::internal("config_export_failed", error))?;
    prune_config_exports(&directory);
    let id = repo::new_id();
    let path = directory.join(format!("{id}.json"));
    std::fs::write(&path, content.as_bytes())
        .map_err(|error| ApiError::internal("config_export_failed", error))?;
    let filename = format!("feed-config-{}.json", Utc::now().format("%Y%m%d-%H%M"));
    Ok(Json(ConfigExportResponse {
        id,
        filename,
        content,
    }))
}

async fn download_config(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    if id.is_empty()
        || id.len() > 80
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
    {
        return Err(ApiError::not_found(
            "config_export_not_found",
            "That export does not exist.",
        ));
    }
    let path = state.data_dir.join("exports").join(format!("{id}.json"));
    let bytes = std::fs::read(&path).map_err(|_| {
        ApiError::not_found("config_export_not_found", "That export does not exist.")
    })?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(bytes))
        .map_err(|error| ApiError::internal("config_export_failed", error))
}

#[derive(Debug, Deserialize)]
struct ConfigInspectRequest {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

async fn config_content(
    state: &AppState,
    content: Option<String>,
    url: Option<String>,
) -> Result<String, ApiError> {
    if let Some(content) = content.filter(|value| !value.trim().is_empty()) {
        return Ok(content);
    }
    let Some(url) = url
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    else {
        return Err(ApiError::bad_request(
            "config_missing",
            "Provide a config file or a direct URL.",
        ));
    };
    let parsed = Url::parse(&url)
        .map_err(|_| ApiError::bad_request("config_url_invalid", "Enter a valid URL."))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ApiError::bad_request(
            "config_url_invalid",
            "Only http and https URLs are allowed.",
        ));
    }
    let response = state
        .reader_client
        .get(
            &url,
            &[("Accept", "application/json, text/plain;q=0.9")],
            MAX_CONFIG_BYTES,
        )
        .await
        .map_err(|error| ApiError::bad_request("config_fetch_failed", error.to_string()))?;
    if !response.is_success() {
        return Err(ApiError::bad_request(
            "config_fetch_failed",
            format!("The URL returned HTTP {}.", response.status),
        ));
    }
    String::from_utf8(response.body)
        .map_err(|_| ApiError::bad_request("config_fetch_failed", "The URL is not UTF-8 text."))
}

async fn inspect_config(
    State(state): State<AppState>,
    Json(body): Json<ConfigInspectRequest>,
) -> Result<Json<crate::config_transfer::InspectResult>, ApiError> {
    let content = config_content(&state, body.content, body.url).await?;
    let result = crate::config_transfer::inspect(&state.pool, &state.registry, &content)
        .await
        .map_err(|error| ApiError::bad_request("config_invalid", format!("{error:#}")))?;
    Ok(Json(result))
}

#[derive(Debug, Deserialize)]
struct ConfigImportRequest {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    source_keys: Vec<String>,
    #[serde(default)]
    channel_keys: Vec<String>,
}

async fn import_config(
    State(state): State<AppState>,
    Json(body): Json<ConfigImportRequest>,
) -> Result<Json<crate::config_transfer::ImportResult>, ApiError> {
    let content = config_content(&state, body.content, body.url).await?;
    let result = crate::config_transfer::import(
        &state.pool,
        &state.registry,
        &content,
        &body.source_keys,
        &body.channel_keys,
    )
    .await
    .map_err(|error| ApiError::bad_request("config_import_failed", format!("{error:#}")))?;
    Ok(Json(result))
}

fn mcp_source_summary(source: &SourceView) -> Value {
    json!({
        "id": source.id,
        "name": source.name,
        "kind": source.kind,
        "template": source.template,
        "content_mode": source.content_mode,
        "supports_backfill": source.supports_backfill,
        "labels": source.labels,
        "enabled": source.enabled,
        "hidden": source.hidden,
        "folder_id": source.folder_id,
        "interval_seconds": source.interval_seconds,
        "retention_days": source.retention_days,
        "item_count": source.item_count,
        "last_success_at": source.last_success_at,
        "last_error": source.last_error,
    })
}

async fn mcp_state(
    State(state): State<AppState>,
    _body: Option<Json<Value>>,
) -> Result<Json<Value>, ApiError> {
    let sources = repo::source_views(&state.pool)
        .await
        .map_err(|error| ApiError::internal("mcp_state_unavailable", error))?;
    let channels = channel_views(&state, true, true).await?;
    let folders = repo::list_folders(&state.pool)
        .await
        .map_err(|error| ApiError::internal("mcp_state_unavailable", error))?;
    let credentials = crate::auth::list_credentials(&state.pool)
        .await
        .map_err(|error| ApiError::internal("mcp_state_unavailable", error))?;
    Ok(Json(json!({
        "generated_at": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "sources": sources.iter().map(mcp_source_summary).collect::<Vec<_>>(),
        "channels": channels,
        "folders": folders,
        "credentials": credentials,
        "notes": [
            "Source configs are omitted from this view because they can contain credentials.",
            "Use the catalog tool for the pipeline editor schema and full example pipelines.",
            "Channels are saved views; adding sources does not copy items."
        ],
    })))
}

async fn mcp_catalog(
    State(_state): State<AppState>,
    _body: Option<Json<Value>>,
) -> Result<Json<Value>, ApiError> {
    let schema = crate::pipeline::editor::schema();
    let examples = schema.examples.clone();
    Ok(Json(json!({
        "source_engine": "pipeline",
        "workflow": [
            "Call module_feed_state to see existing sources, folders, and credentials.",
            "Call module_feed_catalog before creating or editing a source.",
            "Start from the closest pipeline_examples[].pipeline, then change the URL, query, extract, and mapping paths for the target site.",
            "Send kind \"pipeline\" with config {pipeline, template, params} to module_feed_create_source. A built-in template id plus params is also accepted.",
            "If the source needs auth, reuse an existing connection id from module_feed_state. If none fits, ask the user to add one in Sources → Connections; never put a secret in the config.",
            "Call module_feed_state to confirm the created source, then use module_feed_add_sources_to_channel or module_feed_create_channel."
        ],
        "pipeline_contract": {
            "config": {
                "pipeline": "Required JSON document with version=1 and a steps array.",
                "template": "Optional example id used only as a label.",
                "params": "Optional template parameters retained for display and migration.",
                "credential_id": "Optional saved connection id used by auth steps that do not name their own connection. Never put a secret in the config."
            },
            "credentials": {
                "kinds": "token, api_key, basic, twitch, youtube",
                "shape": "Auth steps use {credential: <connection-id>, inject?: bearer|header|query, name?: <header-or-query-name>}. Empty credential uses config.credential_id. Empty inject or name uses the connection defaults.",
                "secrets": "Connections are created in the Feed UI or API. A pipeline config never contains a token, API key, password, or cookie."
            },
            "steps": {
                "http": "Fetch a URL, optionally POST JSON and inject auth.",
                "feed": "Parse RSS, Atom, or JSON Feed.",
                "expand": "Fetch one URL per item; nested expand steps are not supported.",
                "resolve": "Fetch a value, extract JSON, regex, or a URL part, optionally transform it.",
                "transform": "Apply one fixed transform from the editor_schema.transform list.",
                "filter": "Keep items where all or any conditions match.",
                "map": "Convert the input into normalized feed items using the mapping sections.",
                "fallback": "Try ordered branches on HTTP, parse, empty, or any error.",
                "sample": "Draw a stable sample from one or more earlier steps."
            },
            "rules": [
                "Steps run in order. A step may reference only earlier step ids.",
                "The final step must be map, feed, fallback, or sample.",
                "Templates use {path} tokens and {{ or }} for literal braces.",
                "Step references in from fields use <step-id>, <step-id>.<path>, or config.params.KEY.",
                "There is no scripting or expression language; use the fixed conditions and transforms.",
                "Only public http/https URLs are allowed; private, loopback, and link-local hosts are rejected.",
                "Auth steps reference a saved connection id or the source-level credential_id; secrets never appear in the pipeline."
            ],
            "create_example": {
                "kind": "pipeline",
                "name": "Example JSON API",
                "config": {
                    "pipeline": {
                        "version": 1,
                        "steps": [
                            { "type": "http", "id": "page", "url": "https://example.com/api" },
                            {
                                "type": "map",
                                "id": "items",
                                "from": "page",
                                "mapping": { "id": "id", "title": "title", "url": "url" }
                            }
                        ]
                    },
                    "template": null,
                    "params": {}
                },
                "labels": ["api"],
                "interval_seconds": 1800
            }
        },
        "editor_schema": schema,
        "pipeline_examples": examples,
        "builtin_channels": ["for-you", "today", "saved"],
        "channel_filter": {
            "labels": ["Match source labels"],
            "folder_ids": ["Match sources in these folders or their subfolders"],
            "include_tags": ["Require any listed tag"],
            "exclude_tags": ["Reject listed tags"],
            "include_keywords": ["Require any listed keyword"],
            "exclude_keywords": ["Reject listed keywords"],
            "include_authors": ["Require any listed author"],
            "exclude_authors": ["Reject listed authors"],
            "include_domains": ["Require any listed domain"],
            "exclude_domains": ["Reject listed domains"],
            "languages": ["Require any listed language code"],
            "media_only": "Only items with media",
            "max_age_hours": "Maximum item age in hours, or null",
            "explicit_sources": "Set automatically when source_ids are used"
        },
        "channel_views": {
            "name": "Toggle label",
            "source_labels": ["Require any of these source labels"],
            "exclude_source_labels": ["Reject any of these source labels"],
            "folder_ids": ["Require sources in these folders or their subfolders"],
            "include_tags": ["Require any listed tag"],
            "exclude_tags": ["Reject listed tags"],
            "include_keywords": ["Require any listed keyword"],
            "exclude_keywords": ["Reject listed keywords"],
            "include_authors": ["Require any listed author"],
            "exclude_authors": ["Reject listed authors"],
            "include_domains": ["Require any listed domain"],
            "exclude_domains": ["Reject listed domains"],
            "languages": ["Require any listed language code"],
            "media_only": "Only items with media",
            "max_age_hours": "Maximum item age in hours, or null"
        }
    })))
}

async fn mcp_create_source(
    State(state): State<AppState>,
    Json(body): Json<CreateSourceRequest>,
) -> Result<Json<Value>, ApiError> {
    let source = insert_source(&state, body).await?;
    Ok(Json(json!({ "source": mcp_source_summary(&source) })))
}

async fn mcp_create_channel(
    State(state): State<AppState>,
    Json(body): Json<CreateChannelRequest>,
) -> Result<Json<Value>, ApiError> {
    let channel = insert_channel(&state, body).await?;
    Ok(Json(json!({ "channel": channel })))
}

#[derive(Debug, Deserialize)]
struct McpAddSourcesRequest {
    channel_id: String,
    #[serde(default)]
    source_ids: Vec<String>,
}

async fn mcp_add_sources(
    State(state): State<AppState>,
    Json(body): Json<McpAddSourcesRequest>,
) -> Result<Json<Value>, ApiError> {
    let existing = repo::get_channel(&state.pool, &body.channel_id)
        .await
        .map_err(|error| ApiError::internal("channel_unavailable", error))?
        .ok_or_else(|| ApiError::not_found("channel_not_found", "That channel does not exist."))?;
    let mut filter = existing.filter();
    if !filter.explicit_sources {
        return Err(ApiError::bad_request(
            "channel_uses_all_sources",
            "This channel already includes all sources; adding source membership would not change it.",
        ));
    }
    let incoming = validate_source_ids(&state, body.source_ids).await?;
    let mut source_ids = repo::channel_source_ids(&state.pool, &existing.id)
        .await
        .map_err(|error| ApiError::internal("channel_unavailable", error))?;
    let before = source_ids.len();
    source_ids.extend(incoming);
    source_ids.sort();
    source_ids.dedup();
    if source_ids.len() == before {
        return Ok(Json(json!({
            "channel_id": existing.id,
            "source_ids": source_ids,
            "added": 0
        })));
    }
    filter.explicit_sources = true;
    let updated = repo::update_channel(
        &state.pool,
        &existing.id,
        repo::ChannelUpdate {
            name: existing.name.clone(),
            filter,
            sort: existing.sort.clone(),
            position: existing.position,
            enabled: existing.enabled(),
            hidden: existing.hidden(),
            views: existing.views(),
            source_ids: source_ids.clone(),
        },
    )
    .await
    .map_err(|error| ApiError::internal("channel_update_failed", error))?
    .ok_or_else(|| ApiError::not_found("channel_not_found", "That channel does not exist."))?;
    Ok(Json(json!({
        "channel_id": updated.id,
        "source_ids": source_ids,
        "added": source_ids.len().saturating_sub(before)
    })))
}

#[derive(Debug, Deserialize)]
struct McpCreateFolderRequest {
    name: String,
    #[serde(default)]
    parent_id: Option<String>,
    #[serde(default)]
    hidden: Option<bool>,
}

async fn mcp_create_folder(
    State(state): State<AppState>,
    Json(body): Json<McpCreateFolderRequest>,
) -> Result<Json<Value>, ApiError> {
    let name = clean_folder_name(&body.name)?;
    let parent_id = validate_folder_parent(&state, clean_folder_parent(body.parent_id)).await?;
    let folder = repo::create_folder(
        &state.pool,
        &name,
        parent_id.as_deref(),
        body.hidden.unwrap_or(false),
    )
    .await
    .map_err(|error| ApiError::internal("folder_create_failed", error))?;
    Ok(Json(json!({ "folder": folder })))
}

#[derive(Debug, Deserialize)]
struct ExportParams {
    #[serde(default)]
    format: Option<String>,
}

#[derive(Serialize)]
struct ExportResponse {
    format: &'static str,
    content: String,
}

async fn export(
    State(state): State<AppState>,
    Query(params): Query<ExportParams>,
) -> Result<Json<ExportResponse>, ApiError> {
    let format = params.format.as_deref().unwrap_or("opml");
    let sources = repo::list_sources(&state.pool)
        .await
        .map_err(|error| ApiError::internal("export_failed", error))?;
    match format {
        "opml" => Ok(Json(ExportResponse {
            format: "opml",
            content: opml::export(&sources),
        })),
        "json" => {
            let views = repo::source_views(&state.pool)
                .await
                .map_err(|error| ApiError::internal("export_failed", error))?;
            let content = serde_json::to_string_pretty(&views)
                .map_err(|error| ApiError::internal("export_failed", error))?;
            Ok(Json(ExportResponse {
                format: "json",
                content,
            }))
        }
        _ => Err(ApiError::bad_request(
            "unsupported_format",
            "Export format must be opml or json.",
        )),
    }
}

#[derive(Debug, Deserialize)]
struct ImportRequest {
    #[serde(default)]
    format: Option<String>,
    content: String,
}

async fn import(
    State(state): State<AppState>,
    Json(body): Json<ImportRequest>,
) -> Result<Json<Value>, ApiError> {
    let format = body.format.as_deref().unwrap_or_else(|| {
        if body
            .content
            .trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with('<')
        {
            "opml"
        } else {
            "json"
        }
    });
    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut errors: Vec<String> = Vec::new();
    match format {
        "opml" => {
            let feeds = opml::import(&body.content)
                .map_err(|error| ApiError::bad_request("opml_invalid", error))?;
            let mut existing: HashSet<String> = repo::list_sources(&state.pool)
                .await
                .map_err(|error| ApiError::internal("import_failed", error))?
                .into_iter()
                .filter(|source| source.template.as_deref() == Some("rss"))
                .filter_map(|source| source_feed_url(&source.config()))
                .collect();
            let mut pending = Vec::new();
            for feed in feeds {
                if existing.contains(&feed.url) {
                    skipped += 1;
                    continue;
                }
                existing.insert(feed.url.clone());
                let (config, _) = normalize_template_source("rss", json!({ "url": feed.url }))?;
                let adapter = state.registry.get("pipeline").ok_or_else(|| {
                    ApiError::internal("import_failed", "Pipeline adapter missing")
                })?;
                let validated = match adapter.validate(&config) {
                    Ok(validated) => validated,
                    Err(error) => {
                        errors.push(format!("{}: {error}", feed.url));
                        continue;
                    }
                };
                let name = clean_source_name(feed.name).unwrap_or_else(|| "RSS feed".to_string());
                pending.push(repo::NewSource {
                    kind: "pipeline".to_string(),
                    name,
                    config: validated.config,
                    labels: feed.labels,
                    enabled: true,
                    hidden: false,
                    folder_id: None,
                    interval_seconds: 1800,
                    retention_days: None,
                });
            }
            if !pending.is_empty() {
                imported = repo::create_sources(&state.pool, pending)
                    .await
                    .map_err(|error| ApiError::internal("import_failed", error))?;
            }
        }

        "json" => {
            let value: Value = serde_json::from_str(&body.content)
                .map_err(|error| ApiError::bad_request("json_invalid", error.to_string()))?;
            let entries = match value {
                Value::Array(entries) => entries,
                Value::Object(mut object) => object
                    .remove("sources")
                    .and_then(|value| value.as_array().cloned())
                    .ok_or_else(|| {
                        ApiError::bad_request(
                            "json_invalid",
                            "JSON import expects an array or an object with a sources array.",
                        )
                    })?,
                _ => {
                    return Err(ApiError::bad_request(
                        "json_invalid",
                        "JSON import expects an array or an object with a sources array.",
                    ));
                }
            };
            let mut existing: HashSet<String> = repo::list_sources(&state.pool)
                .await
                .map_err(|error| ApiError::internal("import_failed", error))?
                .into_iter()
                .map(|source| {
                    format!(
                        "{}:{}",
                        source.kind,
                        serde_json::to_string(&source.config()).unwrap_or_default()
                    )
                })
                .collect();
            let mut pending = Vec::new();
            for (index, entry) in entries.into_iter().enumerate() {
                let Some(kind) = entry.get("kind").and_then(Value::as_str) else {
                    errors.push(format!("entry {index}: missing kind"));
                    continue;
                };
                let Some(config) = entry.get("config").cloned() else {
                    errors.push(format!("entry {index}: missing config"));
                    continue;
                };
                let (config, template_id) = match normalize_source_config(kind, config) {
                    Ok(value) => value,
                    Err(error) => {
                        errors.push(format!("entry {index}: {}", error.message));
                        continue;
                    }
                };
                let adapter = match state.registry.get("pipeline") {
                    Some(adapter) => adapter,
                    None => {
                        errors.push(format!("entry {index}: pipeline adapter missing"));
                        continue;
                    }
                };
                let validated = match adapter.validate(&config) {
                    Ok(validated) => validated,
                    Err(error) => {
                        errors.push(format!("entry {index}: {error}"));
                        continue;
                    }
                };
                let config_key = format!(
                    "pipeline:{}",
                    serde_json::to_string(&validated.config).unwrap_or_default()
                );
                if existing.contains(&config_key) {
                    skipped += 1;
                    continue;
                }
                existing.insert(config_key);
                let name = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .and_then(clean_source_name)
                    .or(validated.name)
                    .unwrap_or_else(|| fallback_name(kind, &validated.config));
                let labels = entry
                    .get("labels")
                    .and_then(Value::as_array)
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(Value::as_str)
                            .map(ToOwned::to_owned)
                            .collect()
                    })
                    .unwrap_or(validated.labels);
                let enabled = entry
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let hidden = entry
                    .get("hidden")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let template_meta = template_id
                    .as_deref()
                    .and_then(crate::pipeline::templates::template);
                let interval = entry
                    .get("interval_seconds")
                    .and_then(Value::as_u64)
                    .unwrap_or_else(|| {
                        template_meta
                            .as_ref()
                            .map(|template| template.default_interval_seconds)
                            .unwrap_or_else(|| adapter.default_interval_seconds())
                    })
                    .clamp(
                        template_meta
                            .as_ref()
                            .map(|template| template.min_interval_seconds)
                            .unwrap_or_else(|| adapter.min_interval_seconds()),
                        7 * 24 * 60 * 60,
                    );
                let retention_days = entry.get("retention_days").and_then(Value::as_u64);
                let retention_days = match retention_days {
                    None => None,
                    Some(days) if (1..=repo::SOURCE_RETENTION_MAX_DAYS as u64).contains(&days) => {
                        Some(days as i64)
                    }
                    Some(_) => {
                        errors.push(format!(
                            "entry {index}: retention must be between 1 and {} days",
                            repo::SOURCE_RETENTION_MAX_DAYS
                        ));
                        continue;
                    }
                };
                pending.push(repo::NewSource {
                    kind: "pipeline".to_string(),
                    name,
                    config: validated.config,
                    labels,
                    enabled,
                    hidden,
                    folder_id: None,
                    interval_seconds: interval as i64,
                    retention_days,
                });
            }
            if !pending.is_empty() {
                imported = repo::create_sources(&state.pool, pending)
                    .await
                    .map_err(|error| ApiError::internal("import_failed", error))?;
            }
        }
        _ => {
            return Err(ApiError::bad_request(
                "unsupported_format",
                "Import format must be opml or json.",
            ));
        }
    }
    Ok(Json(
        json!({ "imported": imported, "skipped": skipped, "errors": errors }),
    ))
}

fn generated_backup_name(name: &str) -> bool {
    if !name.starts_with("feed-") || !name.ends_with(".db") {
        return false;
    }
    let stem = &name[5..name.len() - 3];
    let bytes = stem.as_bytes();
    bytes.len() == 19
        && bytes[8] == b'-'
        && bytes[15] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 8 || index == 15 || byte.is_ascii_digit())
}

/// Keep only the newest generated backups. Manual files (for example
/// `feed-pre-upgrade.db`) are never matched or deleted, and the freshly
/// created backup is always preserved even if the clock moves backwards.
fn prune_old_backups(directory: &std::path::Path, keep: usize, current: &std::path::Path) {
    let Some(current_name) = current.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| generated_backup_name(name) && name != current_name)
        .collect();
    names.sort();
    let keep_others = keep.saturating_sub(1);
    for name in names.into_iter().rev().skip(keep_others) {
        let _ = std::fs::remove_file(directory.join(name));
    }
}

#[derive(Serialize)]
struct BackupResponse {
    path: String,
    bytes: u64,
}

async fn backup(State(state): State<AppState>) -> Result<Json<BackupResponse>, ApiError> {
    let name = format!("feed-{}.db", Utc::now().format("%Y%m%d-%H%M%S-%3f"));
    let path = state.data_dir.join("backups").join(name);
    let bytes = db::backup(&state.pool, &path)
        .await
        .map_err(|error| ApiError::internal("backup_failed", error))?;
    if let Some(directory) = path.parent() {
        prune_old_backups(directory, 20, &path);
    }
    Ok(Json(BackupResponse {
        path: path.display().to_string(),
        bytes,
    }))
}

#[derive(Debug, Deserialize)]
struct CreateCredentialRequest {
    #[serde(default, alias = "provider")]
    kind: String,
    name: String,
    #[serde(default)]
    inject: Option<String>,
    #[serde(default)]
    header_name: Option<String>,
    secret: Value,
}

#[derive(Debug, Deserialize)]
struct PatchCredentialRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    inject: Option<String>,
    #[serde(default)]
    header_name: Option<String>,
    #[serde(default)]
    secret: Option<Value>,
}

fn credential_name(raw: &str) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "credential_name_required",
            "A connection name is required.",
        ));
    }
    Ok(name.chars().take(80).collect())
}

async fn list_credentials(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let credentials = crate::auth::list_credentials(&state.pool)
        .await
        .map_err(|error| ApiError::internal("credentials_unavailable", error))?;
    Ok(Json(json!({ "credentials": credentials })))
}

async fn create_credential(
    State(state): State<AppState>,
    Json(body): Json<CreateCredentialRequest>,
) -> Result<Response, ApiError> {
    crate::auth::validate_kind(&body.kind)
        .map_err(|message| ApiError::bad_request("invalid_kind", message))?;
    let (inject, header_name) = crate::auth::normalize_injection(
        &body.kind,
        body.inject.as_deref(),
        body.header_name.as_deref(),
    )
    .map_err(|message| ApiError::bad_request("invalid_credential", message))?;
    let secret = crate::auth::validate_secret(&body.kind, &body.secret)
        .map_err(|message| ApiError::bad_request("invalid_credential", message))?;
    let name = credential_name(&body.name)?;
    let row = crate::auth::create_credential(
        &state.pool,
        &body.kind,
        &name,
        &inject,
        header_name.as_deref(),
        secret,
    )
    .await
    .map_err(|error| ApiError::internal("credential_create_failed", error))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": row.id,
            "kind": row.kind,
            "name": row.name,
            "inject": row.inject,
            "header_name": row.header_name,
        })),
    )
        .into_response())
}

async fn update_credential(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<PatchCredentialRequest>,
) -> Result<Json<Value>, ApiError> {
    let existing = crate::auth::get_credential(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("credential_unavailable", error))?
        .ok_or_else(|| {
            ApiError::not_found("credential_not_found", "That connection does not exist.")
        })?;
    let name = match body.name.as_deref() {
        Some(name) => credential_name(name)?,
        None => existing.name,
    };
    let inject = body.inject.as_deref().unwrap_or(&existing.inject);
    let header_name = body
        .header_name
        .as_deref()
        .or(existing.header_name.as_deref());
    let (inject, header_name) =
        crate::auth::normalize_injection(&existing.kind, Some(inject), header_name)
            .map_err(|message| ApiError::bad_request("invalid_credential", message))?;
    let secret = match body.secret {
        Some(secret) => Some(
            crate::auth::validate_secret(&existing.kind, &secret)
                .map_err(|message| ApiError::bad_request("invalid_credential", message))?,
        ),
        None => None,
    };
    let row = crate::auth::update_credential(
        &state.pool,
        &id,
        &name,
        &inject,
        header_name.as_deref(),
        secret,
    )
    .await
    .map_err(|error| ApiError::internal("credential_update_failed", error))?
    .ok_or_else(|| {
        ApiError::not_found("credential_not_found", "That connection does not exist.")
    })?;
    Ok(Json(json!({
        "id": row.id,
        "kind": row.kind,
        "name": row.name,
        "inject": row.inject,
        "header_name": row.header_name,
    })))
}

async fn delete_credential(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let usage = crate::auth::source_usage(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("credential_unavailable", error))?;
    if usage > 0 {
        return Err(ApiError::conflict(
            "credential_in_use",
            format!("This connection is used by {usage} source(s); remove or reassign them first."),
        ));
    }
    let deleted = crate::auth::delete_credential(&state.pool, &id)
        .await
        .map_err(|error| ApiError::internal("credential_delete_failed", error))?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(
            "credential_not_found",
            "That connection does not exist.",
        ))
    }
}

async fn test_credential(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = crate::auth::AuthManager::new(state.pool.clone());
    auth.test(&id)
        .await
        .map_err(|error| ApiError::bad_request("credential_test_failed", error.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
struct AutoRefreshRequest {
    enabled: bool,
}

async fn set_auto_refresh(
    State(state): State<AppState>,
    Json(body): Json<AutoRefreshRequest>,
) -> Result<Json<Value>, ApiError> {
    repo::set_auto_refresh(&state.pool, body.enabled)
        .await
        .map_err(|error| ApiError::internal("auto_refresh_failed", error))?;
    Ok(Json(json!({ "enabled": body.enabled })))
}

async fn prune(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let removed = repo::prune(
        &state.pool,
        state.config.retention_days(),
        state.fts_enabled,
    )
    .await
    .map_err(|error| ApiError::internal("prune_failed", error))?;
    let media_removed = repo::prune_media_cache(&state.pool)
        .await
        .map_err(|error| ApiError::internal("prune_failed", error))?;
    let size = repo::enforce_db_size_limit(
        &state.pool,
        &state.db_path,
        state.config.db_size_limit_bytes(),
        state.fts_enabled,
    )
    .await
    .map_err(|error| ApiError::internal("prune_failed", error))?;
    Ok(Json(json!({
        "removed": removed,
        "media_removed": media_removed,
        "size_deleted": size.deleted,
        "size_media_cleared": size.media_cleared,
        "db_bytes": size.db_bytes,
        "wal_bytes": size.wal_bytes,
        "limit_bytes": size.limit_bytes,
        "over_limit": size.over_limit,
        "saved_items": size.saved_items,
        "saved_bytes": size.saved_bytes,
    })))
}

fn clean_source_name(raw: String) -> Option<String> {
    let name = raw.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.chars().take(120).collect())
    }
}

fn fallback_name(kind: &str, config: &Value) -> String {
    if let Some(url) = config.get("url").and_then(Value::as_str)
        && let Ok(parsed) = url::Url::parse(url)
    {
        return parsed
            .host_str()
            .map(|host| format!("{kind} · {host}"))
            .unwrap_or_else(|| kind.to_string());
    }
    kind.to_string()
}

fn api_error_from_adapter(error: AdapterError) -> ApiError {
    match error {
        AdapterError::InvalidConfig(message) => ApiError::bad_request("invalid_config", message),
        AdapterError::Auth(message) => ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "source_auth",
            message: format!("The source requires authentication: {message}"),
        },
        AdapterError::RateLimited { message, .. } => ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "source_rate_limited",
            message: format!("The source rate-limited this request: {message}"),
        },
        AdapterError::Transient(message)
        | AdapterError::Parse(message)
        | AdapterError::Permanent(message) => ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "source_error",
            message,
        },
    }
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

    fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            code,
            message: message.into(),
        }
    }

    fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code,
            message: message.into(),
        }
    }

    fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            code,
            message: message.into(),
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

    use crate::ingest::IngestSettings;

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
        crate::repo::backfill_all_channel(&pool)
            .await
            .expect("seed all channel");

        let registry = Arc::new(AdapterRegistry::built_in());
        let settings = Settings {
            port: 0,
            token: "test-token-0123456789".to_string(),
            data_dir: PathBuf::from("/tmp/feed-test"),
            db_path: PathBuf::from("/tmp/feed-test/feed.db"),
            module_config: ModuleConfig::default(),
            node: Some("test-node".to_string()),
        };
        let ingestor = Ingestor::new(
            pool.clone(),
            registry.clone(),
            IngestSettings {
                default_interval_seconds: 900,
                retention_days: 90,
                db_size_limit_bytes: 0,
                db_path: PathBuf::from("/tmp/feed-test/feed.db"),
                max_items: 10,
                fts_enabled: false,
            },
        );
        AppState::new(pool, settings, registry, ingestor, false)
    }

    fn token_header() -> (header::HeaderName, &'static str) {
        (
            header::HeaderName::from_static("x-orqella-module-token"),
            "test-token-0123456789",
        )
    }

    fn test_source_row(
        id: &str,
        name: &str,
        labels: &[&str],
        folder_id: Option<&str>,
        hidden: bool,
        enabled: bool,
    ) -> SourceRow {
        SourceRow {
            retention_days: None,
            id: id.to_string(),
            kind: "rss".to_string(),
            template: None,
            content_mode: "article".to_string(),
            name: name.to_string(),
            config_json: "{}".to_string(),
            labels_json: serde_json::to_string(labels).unwrap(),
            enabled: if enabled { 1 } else { 0 },
            hidden: if hidden { 1 } else { 0 },
            folder_id: folder_id.map(ToOwned::to_owned),
            interval_seconds: 1800,
            next_fetch_at: None,
            etag: None,
            last_modified: None,
            cursor_json: None,
            backfill_cursor_json: None,
            last_fetch_at: None,
            last_success_at: None,
            last_error: None,
            last_error_kind: None,
            consecutive_failures: 0,
            created_at: "2026-12-10T00:00:00.000Z".to_string(),
        }
    }

    fn test_folder_row(id: &str, parent_id: Option<&str>) -> FolderRow {
        FolderRow {
            id: id.to_string(),
            name: id.to_string(),
            parent_id: parent_id.map(ToOwned::to_owned),
            position: 0,
            hidden: 0,
            created_at: "2026-12-10T00:00:00.000Z".to_string(),
            updated_at: "2026-12-10T00:00:00.000Z".to_string(),
        }
    }

    #[test]
    fn channel_source_scope_respects_labels_folders_and_views() {
        let folders = vec![
            test_folder_row("root", None),
            test_folder_row("child", Some("root")),
            test_folder_row("outside", None),
        ];
        let sources = vec![
            test_source_row("a", "Root animals", &["animals"], Some("root"), false, true),
            test_source_row(
                "b",
                "Child lizards",
                &["lizards"],
                Some("child"),
                false,
                true,
            ),
            test_source_row("c", "Outside food", &["food"], Some("outside"), false, true),
            test_source_row(
                "d",
                "Hidden animals",
                &["animals"],
                Some("root"),
                true,
                true,
            ),
            test_source_row(
                "e",
                "Paused animals",
                &["animals"],
                Some("root"),
                false,
                false,
            ),
        ];
        let filter = ChannelFilter {
            labels: vec!["animals".to_string(), "lizards".to_string()],
            folder_ids: vec!["root".to_string()],
            ..ChannelFilter::default()
        };
        let selected =
            matching_channel_sources(sources.clone(), &folders, &filter, &[], None, false);
        let ids = selected
            .iter()
            .map(|source| source.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["a", "b"]);

        let view = ChannelViewFilter {
            id: "child".to_string(),
            name: "Child".to_string(),
            folder_ids: vec!["child".to_string()],
            ..ChannelViewFilter::default()
        };
        let selected =
            matching_channel_sources(sources.clone(), &folders, &filter, &[], Some(&view), false);
        let ids = selected
            .iter()
            .map(|source| source.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["b"]);

        let explicit = ChannelFilter {
            explicit_sources: true,
            ..ChannelFilter::default()
        };
        let selected =
            matching_channel_sources(sources, &folders, &explicit, &["c".to_string()], None, true);
        let ids = selected
            .iter()
            .map(|source| source.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["c"]);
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
        let (name, value) = token_header();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header(name, value)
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
        let (name, value) = token_header();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/status")
                    .header(name, value)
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
        assert_eq!(json["scheduler"]["running"], true);
    }

    #[tokio::test]
    async fn creates_and_lists_an_rss_source() {
        let app = router(test_state().await);
        let (name, value) = token_header();
        let payload = serde_json::json!({
            "kind": "rss",
            "name": "Example feed",
            "config": { "url": "https://example.com/feed.xml" }
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sources")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let (name, value) = token_header();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/sources")
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["sources"].as_array().unwrap().len(), 1);
        assert_eq!(json["sources"][0]["kind"], "pipeline");
        assert_eq!(json["sources"][0]["template"], "rss");
    }
    #[tokio::test]
    async fn source_retention_override_round_trips_and_validates() {
        let app = router(test_state().await);
        async fn call(
            app: &axum::Router,
            method: &str,
            uri: &str,
            payload: serde_json::Value,
        ) -> (StatusCode, serde_json::Value) {
            let (name, value) = token_header();
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .header(name, value)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(payload.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let json = if body.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null)
            };
            (status, json)
        }

        let base = serde_json::json!({
            "kind": "rss",
            "name": "Retention feed",
            "config": { "url": "https://example.com/retention.xml" }
        });
        let mut invalid = base.clone();
        invalid["retention_days"] = serde_json::json!(0);
        let (status, _) = call(&app, "POST", "/api/v1/sources", invalid).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let mut create = base;
        create["retention_days"] = serde_json::json!(14);
        let (status, source) = call(&app, "POST", "/api/v1/sources", create).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(source["retention_days"], 14);
        let id = source["id"].as_str().unwrap().to_string();

        let (status, source) = call(
            &app,
            "PATCH",
            &format!("/api/v1/sources/{id}"),
            serde_json::json!({ "retention_days": 3 }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(source["retention_days"], 3);

        let (status, source) = call(
            &app,
            "PATCH",
            &format!("/api/v1/sources/{id}"),
            serde_json::json!({ "retention_days": null }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(source["retention_days"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn credentials_gate_authenticated_sources() {
        let app = router(test_state().await);
        let (name, value) = token_header();
        let payload = serde_json::json!({
            "provider": "twitch",
            "name": "Twitch app",
            "secret": { "client_id": "client-id", "client_secret": "client-secret" }
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/credentials")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let credential: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let credential_id = credential["id"].as_str().unwrap().to_string();

        let (name, value) = token_header();
        let payload = serde_json::json!({
            "kind": "twitch",
            "name": "Twitch channel",
            "config": {
                "credential_id": credential_id,
                "channel": "example_channel",
                "content": "both"
            },
            "interval_seconds": 1800
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sources")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let source: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let source_id = source["id"].as_str().unwrap().to_string();
        assert_eq!(source["config"]["credential_id"], credential_id);

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/credentials/{credential_id}"))
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/sources/{source_id}"))
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);

        let (name, value) = token_header();
        let response = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/credentials/{credential_id}"))
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn resolves_a_channel_view_filter() {
        let state = test_state().await;
        let channel = repo::create_channel(
            &state.pool,
            repo::NewChannel {
                name: "VTuber".to_string(),
                filter: ChannelFilter {
                    labels: vec!["vtuber".to_string()],
                    ..ChannelFilter::default()
                },
                sort: "new".to_string(),
                position: None,
                enabled: true,
                hidden: true,
                views: vec![ChannelViewFilter {
                    id: "clips".to_string(),
                    name: "Clips".to_string(),
                    source_labels: vec!["vtuber-clips".to_string()],
                    include_keywords: vec!["clip".to_string()],
                    ..ChannelViewFilter::default()
                }],
                source_ids: Vec::new(),
            },
        )
        .await
        .unwrap();
        let spec = resolve_channel_query(
            &state,
            ChannelQueryInput {
                channel_id: channel.id,
                state_name: "all".to_string(),
                sort: "new".to_string(),
                source: None,
                q: None,
                cursor: None,
                limit: 10,
                view: Some("clips".to_string()),
                include_hidden_sources: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(spec.query.view_source_labels, vec!["vtuber-clips"]);
        assert!(
            spec.query
                .filter
                .as_ref()
                .unwrap()
                .include_keywords
                .contains(&"clip".to_string())
        );
    }

    #[tokio::test]
    async fn validates_and_creates_pipeline_sources() {
        let app = router(test_state().await);
        let (name, value) = token_header();
        let pipeline = serde_json::json!({
            "version": 1,
            "steps": [
                { "type": "http", "id": "page", "url": "https://example.com/api" },
                {
                    "type": "map",
                    "id": "items",
                    "from": "page",
                    "mapping": { "id": "id", "title": "title", "url": "url" }
                }
            ],
            "backfill": { "type": "next_url", "from": "page", "path": "next" }
        });
        let validation = serde_json::json!({
            "pipeline": pipeline,
            "template": "example",
            "content_mode": "media"
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sources/pipeline/validate")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(validation.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let validated: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(validated["valid"], true);
        assert_eq!(validated["template"], "example");
        assert_eq!(validated["content_mode"], "media");
        assert_eq!(validated["supports_backfill"], true);

        let (name, value) = token_header();
        let payload = serde_json::json!({
            "kind": "pipeline",
            "name": "Pipeline example",
            "config": validation,
            "interval_seconds": 600
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sources")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let created: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(created["kind"], "pipeline");
        assert_eq!(created["template"], "example");
        assert_eq!(created["content_mode"], "media");
        assert_eq!(created["supports_backfill"], true);

        let id = created["id"].as_str().expect("source id");
        let patch_pipeline = serde_json::json!({
            "version": 1,
            "steps": [
                { "type": "http", "id": "page", "url": "https://example.org/api" },
                {
                    "type": "map",
                    "id": "items",
                    "from": "page",
                    "mapping": { "id": "id", "title": "title", "url": "url" }
                }
            ],
            "backfill": { "type": "next_url", "from": "page", "path": "next" }
        });
        let (name, value) = token_header();
        let patch = serde_json::json!({
            "config": {
                "pipeline": patch_pipeline,
                "template": "example2",
                "content_mode": "article"
            }
        });
        let response = app
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/v1/sources/{id}"))
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(patch.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let updated: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(updated["template"], "example2");
        assert_eq!(updated["content_mode"], "article");
        assert_eq!(updated["supports_backfill"], true);
    }

    #[tokio::test]
    async fn exposes_editor_schema_and_structured_validation_errors() {
        let app = router(test_state().await);
        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/pipeline/editor-schema")
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let schema: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(schema["version"], 1);
        let steps: Vec<&str> = schema["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|step| step["id"].as_str())
            .collect();
        for expected in [
            "http",
            "feed",
            "expand",
            "resolve",
            "transform",
            "filter",
            "map",
            "fallback",
            "sample",
        ] {
            assert!(steps.contains(&expected), "missing step {expected}");
        }
        assert!(
            schema["mapping_sections"].as_array().unwrap().len() >= 8,
            "mapping sections should be complete"
        );
        assert!(
            schema["examples"].as_array().unwrap().len() >= 15,
            "examples should cover the built-in templates"
        );

        let (name, value) = token_header();
        let invalid = serde_json::json!({
            "pipeline": { "version": 1, "steps": [] }
        });
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sources/pipeline/validate")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(invalid.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let result: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(result["valid"], false);
        assert!(result["errors"].as_array().unwrap().len() == 1);
        assert!(
            result["errors"][0]["message"]
                .as_str()
                .unwrap()
                .contains("at least one step")
        );
    }

    #[tokio::test]
    async fn generic_connections_validate_pipeline_auth_steps() {
        let app = router(test_state().await);
        let (name, value) = token_header();
        let payload = serde_json::json!({
            "kind": "token",
            "name": "API token",
            "inject": "header",
            "header_name": "X-Auth",
            "secret": { "token": "secret-token" }
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/credentials")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let credential: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(credential["kind"], "token");
        assert_eq!(credential["inject"], "header");
        assert_eq!(credential["header_name"], "X-Auth");
        let credential_id = credential["id"].as_str().unwrap().to_string();

        let pipeline = |credential: Option<&str>| {
            let mut auth = serde_json::json!({});
            if let Some(id) = credential {
                auth["credential"] = serde_json::json!(id);
            }
            serde_json::json!({
                "version": 1,
                "steps": [
                    {
                        "type": "http",
                        "id": "page",
                        "url": "https://example.com/api",
                        "auth": auth
                    },
                    {
                        "type": "map",
                        "id": "items",
                        "from": "page",
                        "mapping": { "id": "id", "title": "title", "url": "url" }
                    }
                ]
            })
        };
        let create = |pipeline: serde_json::Value| {
            serde_json::json!({
                "kind": "pipeline",
                "name": "Authenticated pipeline",
                "config": { "pipeline": pipeline, "template": null, "params": {} },
                "interval_seconds": 600
            })
        };

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sources")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(create(pipeline(None)).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sources")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(create(pipeline(Some("missing"))).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sources")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        create(pipeline(Some(&credential_id))).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let source: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let source_id = source["id"].as_str().unwrap().to_string();

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/credentials/{credential_id}/test"))
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/credentials/{credential_id}"))
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);

        let (name, value) = token_header();
        let response = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/sources/{source_id}"))
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn creates_nested_folders_and_assigns_sources() {
        let app = router(test_state().await);
        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/folders")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"name":"Video"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let root: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let root_id = root["id"].as_str().unwrap().to_string();

        let (name, value) = token_header();
        let payload = serde_json::json!({ "name": "YouTube", "parent_id": root_id });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/folders")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let child: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let child_id = child["id"].as_str().unwrap().to_string();
        assert_eq!(child["parent_id"], root_id);

        // A folder cannot be moved under its own child.
        let (name, value) = token_header();
        let payload = serde_json::json!({ "parent_id": child_id });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/v1/folders/{root_id}"))
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let (name, value) = token_header();
        let payload = serde_json::json!({
            "kind": "rss",
            "name": "Channel",
            "config": { "url": "https://example.com/feed" },
            "folder_id": child_id,
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sources")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let source: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let source_id = source["id"].as_str().unwrap().to_string();
        assert_eq!(source["folder_id"], child_id);

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/folders/{root_id}"))
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/sources/{source_id}"))
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let source: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(source["folder_id"], child_id);
    }

    #[tokio::test]
    async fn mcp_tools_create_sources_channels_and_folders() {
        let app = router(test_state().await);

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/mcp/create-folder")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"name":"Agent folder"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let folder: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(folder["folder"]["name"], "Agent folder");
        let folder_id = folder["folder"]["id"].as_str().unwrap();

        let mut source_ids = Vec::new();
        for index in 0..2 {
            let (name, value) = token_header();
            let payload = serde_json::json!({
                "kind": "rss",
                "name": format!("Agent feed {index}"),
                "config": { "url": format!("https://example.com/agent-{index}.xml") },
                "labels": ["agent"],
                "folder_id": folder_id,
            });
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/mcp/create-source")
                        .header(name, value)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(payload.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let source: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert!(source["source"].get("config").is_none());
            source_ids.push(source["source"]["id"].as_str().unwrap().to_string());
        }

        let (name, value) = token_header();
        let payload = serde_json::json!({
            "name": "Agent channel",
            "sort": "new",
            "source_ids": [source_ids[0]],
            "filter": { "explicit_sources": true }
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/mcp/create-channel")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let channel: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let channel_id = channel["channel"]["id"].as_str().unwrap().to_string();

        let (name, value) = token_header();
        let payload = serde_json::json!({
            "channel_id": channel_id,
            "source_ids": [source_ids[1]]
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/mcp/add-sources")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let added: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(added["added"], 1);

        let (name, value) = token_header();
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/mcp/state")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let state: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(state["sources"].as_array().unwrap().len(), 2);
        assert!(state["sources"][0].get("config").is_none());
        assert!(state["channels"].as_array().unwrap().len() >= 5);
        assert_eq!(state["folders"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn creates_previews_and_deletes_a_channel() {
        let app = router(test_state().await);
        let (name, value) = token_header();
        let source_payload = serde_json::json!({
            "kind": "rss",
            "name": "Example feed",
            "config": { "url": "https://example.com/feed.xml" }
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/sources")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(source_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let source: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let source_id = source["id"].as_str().unwrap().to_string();

        let (name, value) = token_header();
        let channel_payload = serde_json::json!({
            "name": "Rust",
            "filter": {
                "include_tags": ["rust"],
                "exclude_keywords": ["crypto"],
                "media_only": false,
                "max_age_hours": 24
            },
            "sort": "top",
            "hidden": true,
            "source_ids": [source_id]
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/channels")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(channel_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let channel: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let channel_id = channel["id"].as_str().unwrap().to_string();
        assert_eq!(channel["name"], "Rust");
        assert_eq!(channel["sort"], "top");
        assert_eq!(channel["hidden"], true);

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/channels")
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let channels: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(channels["channels"].as_array().unwrap().len(), 5);

        let (name, value) = token_header();
        let preview_payload = serde_json::json!({
            "filter": { "include_tags": ["rust"] },
            "source_ids": [source_id]
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/channels/preview")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(preview_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/items?channel={channel_id}&state=all"))
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let (name, value) = token_header();
        let patch_payload = serde_json::json!({ "name": "Rust and AI", "hidden": false });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/v1/channels/{channel_id}"))
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(patch_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let channel: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(channel["name"], "Rust and AI");
        assert_eq!(channel["hidden"], false);

        let (name, value) = token_header();
        let response = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/channels/{channel_id}"))
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }
    #[tokio::test]
    async fn channel_list_has_one_normal_all_channel() {
        let state = test_state().await;
        let app = router(state.clone());
        let (name, value) = token_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/channels?include_counts=false")
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let fast: Value = serde_json::from_slice(&body).unwrap();
        assert!(state.channel_counts.lock().await.is_empty());
        let (name, value) = token_header();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/channels")
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let channels: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let channels = channels["channels"].as_array().unwrap();
        let mut metadata = channels.clone();
        for channel in &mut metadata {
            let row = channel.as_object_mut().unwrap();
            assert_eq!(row.remove("total_count"), Some(json!(0)));
            assert_eq!(row.remove("unread_count"), Some(json!(0)));
        }
        assert_eq!(fast["channels"], json!(metadata));
        assert!(channels.iter().all(|channel| channel["id"] != "all"));
        let all: Vec<_> = channels
            .iter()
            .filter(|channel| channel["name"] == "All")
            .collect();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0]["builtin"], false);
        assert_eq!(all[0]["filter"]["explicit_sources"], false);
    }

    fn ranked_test_item(
        external_id: &str,
        title: &str,
        hours_old: i64,
        score: f64,
    ) -> crate::normalize::PreparedItem {
        let published = (Utc::now() - chrono::Duration::hours(hours_old))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        crate::normalize::prepare(
            crate::model::NormalizedItem {
                external_id: external_id.to_string(),
                url: Some(format!("https://example.com/{external_id}")),
                dedupe_url: None,
                title: title.to_string(),
                author: Some("alice".to_string()),
                author_url: None,
                published_at: Some(
                    DateTime::parse_from_rfc3339(&published)
                        .unwrap()
                        .with_timezone(&Utc),
                ),
                summary_html: None,
                content_warning: None,
                sensitive_media: false,
                content_html: None,
                content_text: Some(title.to_string()),
                language: Some("en".to_string()),
                tags: vec!["rust".to_string()],
                media: Vec::new(),
                score: Some(score),
                comments_count: Some(1),
                raw_json: None,
            },
            "rss",
        )
    }

    #[tokio::test]
    async fn ranks_for_you() {
        let state = test_state().await;
        let source = repo::create_source(
            &state.pool,
            repo::NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Ranking".to_string(),
                config: serde_json::json!({"url": "https://example.com/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        repo::upsert_items(
            &state.pool,
            &source.id,
            &[
                ranked_test_item("fresh", "Fresh item", 1, 100.0),
                ranked_test_item("old", "Old item", 72, 0.0),
            ],
            false,
        )
        .await
        .unwrap();

        let app = router(state.clone());
        for channel in ["for-you", "all"] {
            let mut pages = Vec::new();
            for suffix in ["&include_counts=false", ""] {
                let (name, value) = token_header();
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri(format!(
                                "/api/v1/items?channel={channel}&state=all&limit=1{suffix}"
                            ))
                            .header(name, value)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let body = response.into_body().collect().await.unwrap().to_bytes();
                pages.push(serde_json::from_slice::<Value>(&body).unwrap());
            }
            assert!(pages[0].get("counts").is_none());
            assert_eq!(pages[1]["counts"], json!({"total": 2, "unread": 2}));
            assert_eq!(pages[0]["items"][0]["title"], "Fresh item");
            assert_eq!(pages[0]["items"], pages[1]["items"]);
            assert!(pages[0]["next_cursor"].is_string());
            assert_eq!(pages[0]["next_cursor"], pages[1]["next_cursor"]);
        }
    }

    #[tokio::test]
    async fn imports_sources_from_json() {
        let app = router(test_state().await);
        let (name, value) = token_header();
        let payload = serde_json::json!({
            "content": serde_json::to_string(&serde_json::json!([
                {
                    "kind": "rss",
                    "name": "Imported",
                    "config": { "url": "https://example.com/imported.xml" },
                    "labels": ["test"],
                    "enabled": true,
                    "interval_seconds": 1800
                }
            ])).unwrap()
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/import")
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["imported"], 1);
        assert_eq!(json["errors"].as_array().unwrap().len(), 0);

        let (name, value) = token_header();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/sources")
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["sources"][0]["name"], "Imported");
    }
    #[tokio::test]
    async fn today_channel_resolves_as_a_builtin_view() {
        let app = router(test_state().await);
        let (name, value) = token_header();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/items?channel=today&state=all")
                    .header(name, value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(json["items"].as_array().is_some());
    }

    #[tokio::test]
    async fn media_proxy_rejects_non_http_and_credentialed_urls() {
        let app = router(test_state().await);
        for url in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "http://user:pass@example.com/image.png",
        ] {
            let (name, value) = token_header();
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/media?url={}", urlencoding(url)))
                        .header(name, value)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{url}");
        }
    }

    fn urlencoding(value: &str) -> String {
        value
            .replace('%', "%25")
            .replace(':', "%3A")
            .replace('/', "%2F")
            .replace('?', "%3F")
            .replace('&', "%26")
            .replace('=', "%3D")
            .replace('@', "%40")
            .replace('#', "%23")
    }

    #[test]
    fn backup_retention_preserves_manual_files_and_the_current_backup() {
        let directory =
            std::env::temp_dir().join(format!("feed-backup-retention-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        for index in 0..25 {
            let name = format!("feed-20260101-0000{index:02}-000.db");
            std::fs::write(directory.join(name), b"backup").unwrap();
        }
        std::fs::write(directory.join("feed-pre-upgrade.db"), b"manual").unwrap();
        let current = directory.join("feed-20261208-000000-000.db");
        std::fs::write(&current, b"current").unwrap();
        prune_old_backups(&directory, 20, &current);
        assert!(current.exists());
        assert!(directory.join("feed-pre-upgrade.db").exists());
        let generated = std::fs::read_dir(&directory)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| generated_backup_name(&entry.file_name().to_string_lossy()))
            .count();
        assert_eq!(generated, 20);
        let _ = std::fs::remove_dir_all(&directory);
    }
}
