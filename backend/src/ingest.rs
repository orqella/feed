use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::Utc;
use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::{
    adapters::{Adapter, AdapterError, AdapterRegistry, FetchContext, FetchMode},
    auth::AuthManager,
    http_client::{HostLimiter, SafeClient},
    model::SourceRow,
    normalize,
    repo::{self, FetchRunFinish, FetchSuccess},
};

#[derive(Debug, Clone)]
pub struct IngestSettings {
    pub default_interval_seconds: u64,
    pub retention_days: u64,
    pub db_size_limit_bytes: u64,
    pub db_path: PathBuf,
    pub max_items: usize,
    pub fts_enabled: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum IngestError {
    #[error("source not found")]
    NotFound,
    #[error("source is already refreshing")]
    Busy,
    #[error(transparent)]
    Adapter(#[from] AdapterError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct RefreshOutcome {
    pub source_id: String,
    pub seen: usize,
    pub new: usize,
    pub new_ids: Vec<String>,
    pub not_modified: bool,
    pub warnings: Vec<String>,
    pub next_fetch_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TestItem {
    pub title: String,
    pub url: Option<String>,
    pub author: Option<String>,
    pub published_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TestOutcome {
    pub host: String,
    pub items: Vec<TestItem>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PipelineTrace {
    pub host: String,
    pub steps: Vec<crate::pipeline::runner::TraceStep>,
    pub items: Vec<TestItem>,
    pub warnings: Vec<String>,
    pub supports_backfill: bool,
}

pub struct Ingestor {
    pool: SqlitePool,
    registry: Arc<AdapterRegistry>,
    client: SafeClient,
    auth: Arc<AuthManager>,
    limiter: HostLimiter,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    concurrency: tokio::sync::Semaphore,
    settings: IngestSettings,
}

impl Ingestor {
    pub fn new(
        pool: SqlitePool,
        registry: Arc<AdapterRegistry>,
        settings: IngestSettings,
    ) -> Arc<Self> {
        let auth = AuthManager::new(pool.clone());
        Arc::new(Self {
            pool,
            registry,
            client: SafeClient::new(format!(
                "Feed/{} (+https://orqella.io; Orqella module)",
                env!("CARGO_PKG_VERSION")
            )),
            auth,
            limiter: HostLimiter::new(),
            locks: Mutex::new(HashMap::new()),
            concurrency: tokio::sync::Semaphore::new(4),
            settings,
        })
    }

    /// Return the per-source lock so config changes can wait for an in-flight
    /// fetch instead of racing it. Entries stay small and are reused.
    pub async fn source_lock(&self, source_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.locks.lock().await;
        locks
            .entry(source_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    pub async fn refresh_source(
        &self,
        source_id: &str,
        manual: bool,
    ) -> Result<RefreshOutcome, IngestError> {
        self.refresh_with_mode(source_id, manual, false).await
    }

    /// Fetch one older upstream page. Scheduled polls still fetch the first
    /// page, so new items are never missed while backfilling.
    pub async fn backfill_source(&self, source_id: &str) -> Result<RefreshOutcome, IngestError> {
        self.refresh_with_mode(source_id, true, true).await
    }

    async fn refresh_with_mode(
        &self,
        source_id: &str,
        manual: bool,
        backfill: bool,
    ) -> Result<RefreshOutcome, IngestError> {
        // Manual refreshes and scheduler runs share one ingest budget. Without
        // this, a "refresh all" click can open a dozen SQLite writers at once
        // and the last ones hit SQLITE_BUSY.
        let _permit = self
            .concurrency
            .acquire()
            .await
            .map_err(|_| IngestError::Other("ingest queue closed".to_string()))?;

        // A source edit/delete takes this same lock. Read the source snapshot
        // only after acquiring it, so a reset cannot be overwritten by a fetch
        // that started with an older config.
        let source_lock = self.source_lock(source_id).await;
        let Ok(_guard) = source_lock.try_lock() else {
            return Err(IngestError::Busy);
        };
        let Some(source) = repo::get_source(&self.pool, source_id).await? else {
            return Err(IngestError::NotFound);
        };

        let result = self.refresh_locked(&source, manual, backfill).await;
        if let Err(error) = &result {
            if !backfill && matches!(error, IngestError::Database(_)) {
                let next_fetch_at =
                    self.backoff_at(&source, &AdapterError::Transient(error.to_string()));
                let _ = repo::mark_fetch_failure(
                    &self.pool,
                    &source.id,
                    &next_fetch_at,
                    &error.to_string(),
                    ingest_error_kind(error),
                )
                .await;
            }
            tracing::warn!(
                source = %source.id,
                kind = %source.kind,
                %error,
                "source refresh failed"
            );
        }
        result
    }

    async fn refresh_locked(
        &self,
        source: &SourceRow,
        manual: bool,
        backfill: bool,
    ) -> Result<RefreshOutcome, IngestError> {
        let adapter = self
            .registry
            .get(&source.kind)
            .ok_or_else(|| IngestError::Other(format!("unknown source kind `{}`", source.kind)))?;
        let validated = adapter.validate(&source.config())?;
        // Space requests to the same site regardless of how many sources are
        // due. This is a request gap, not the per-source refresh interval.
        let minimum = if manual || backfill {
            Duration::from_secs(2)
        } else {
            Duration::from_millis(750)
        };
        self.limiter.wait(&validated.host, minimum).await;

        let run_id = repo::start_fetch_run(&self.pool, &source.id).await?;
        let started = Instant::now();
        if backfill && !adapter.supports_backfill_for(&validated.config) {
            return Err(IngestError::Other(
                "this source kind does not support fetching older pages".to_string(),
            ));
        }
        let cursor = source.cursor();
        let backfill_cursor = source.backfill_cursor();
        let oldest_external_id = if backfill && backfill_cursor.is_none() {
            repo::oldest_item_external_id(&self.pool, &source.id).await?
        } else {
            None
        };
        let ctx = FetchContext {
            client: &self.client,
            auth: &self.auth,
            limiter: Some(&self.limiter),
            config: &validated.config,
            cursor: cursor.as_ref(),
            backfill: backfill_cursor.as_ref(),
            oldest_external_id: oldest_external_id.as_deref(),
            mode: if backfill {
                FetchMode::Backfill
            } else {
                FetchMode::Scheduled
            },
            etag: if backfill {
                None
            } else {
                source.etag.as_deref()
            },
            last_modified: if backfill {
                None
            } else {
                source.last_modified.as_deref()
            },
            max_items: self.settings.max_items,
        };

        let result = adapter.fetch(&ctx).await;
        match result {
            Ok(fetch) => {
                let prepared: Vec<_> = fetch
                    .items
                    .into_iter()
                    .map(|item| normalize::prepare(item, &source.kind))
                    .collect();
                let outcome = repo::upsert_items(
                    &self.pool,
                    &source.id,
                    &prepared,
                    self.settings.fts_enabled,
                )
                .await?;
                let next_fetch_at = if backfill {
                    source.next_fetch_at.clone().unwrap_or_else(|| {
                        Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                    })
                } else {
                    self.next_fetch_at(source, adapter.min_interval_seconds())
                };
                let cursor_json = fetch
                    .next_cursor
                    .as_ref()
                    .and_then(|value| serde_json::to_string(value).ok());
                let backfill_cursor_json = fetch
                    .next_backfill
                    .as_ref()
                    .and_then(|value| serde_json::to_string(value).ok());
                let etag = if backfill {
                    source.etag.as_deref()
                } else {
                    fetch.etag.as_deref().or(source.etag.as_deref())
                };
                let last_modified = if backfill {
                    source.last_modified.as_deref()
                } else {
                    fetch
                        .last_modified
                        .as_deref()
                        .or(source.last_modified.as_deref())
                };
                if fetch.not_modified {
                    repo::mark_fetch_not_modified(
                        &self.pool,
                        &source.id,
                        &next_fetch_at,
                        etag,
                        last_modified,
                        backfill_cursor_json.as_deref(),
                    )
                    .await?;
                } else {
                    repo::mark_fetch_success(
                        &self.pool,
                        &source.id,
                        FetchSuccess {
                            next_fetch_at: &next_fetch_at,
                            etag,
                            last_modified,
                            cursor_json: cursor_json.as_deref(),
                            backfill_cursor_json: backfill_cursor_json.as_deref(),
                        },
                    )
                    .await?;
                }

                let status = if fetch.not_modified {
                    "not_modified"
                } else {
                    "ok"
                };
                repo::finish_fetch_run(
                    &self.pool,
                    run_id,
                    FetchRunFinish {
                        status,
                        http_status: None,
                        items_seen: outcome.seen as i64,
                        items_new: outcome.new as i64,
                        error: None,
                        duration_ms: started.elapsed().as_millis() as i64,
                    },
                )
                .await?;

                for warning in &fetch.warnings {
                    tracing::warn!(source = %source.id, kind = %source.kind, "{warning}");
                }

                Ok(RefreshOutcome {
                    source_id: source.id.clone(),
                    seen: outcome.seen,
                    new: outcome.new,
                    new_ids: outcome.new_ids,
                    not_modified: fetch.not_modified,
                    warnings: fetch.warnings,
                    next_fetch_at,
                })
            }
            Err(error) => {
                if let AdapterError::RateLimited { retry_after, .. } = &error {
                    let seconds = retry_after
                        .as_deref()
                        .and_then(parse_retry_after)
                        .unwrap_or(60)
                        .clamp(30, 3600);
                    tracing::warn!(
                        source = %source.id,
                        host = %validated.host,
                        seconds,
                        "cooling down host after a rate limit"
                    );
                    self.limiter
                        .cool_down(&validated.host, Duration::from_secs(seconds))
                        .await;
                }
                if !backfill {
                    let next_fetch_at = self.backoff_at(source, &error);
                    repo::mark_fetch_failure(
                        &self.pool,
                        &source.id,
                        &next_fetch_at,
                        &error.to_string(),
                        adapter_error_kind(&error),
                    )
                    .await?;
                }
                repo::finish_fetch_run(
                    &self.pool,
                    run_id,
                    FetchRunFinish {
                        status: "error",
                        http_status: None,
                        items_seen: 0,
                        items_new: 0,
                        error: Some(&error.to_string()),
                        duration_ms: started.elapsed().as_millis() as i64,
                    },
                )
                .await?;
                Err(IngestError::Adapter(error))
            }
        }
    }

    pub async fn trace_pipeline(
        &self,
        config: &Value,
        max_items: usize,
    ) -> Result<PipelineTrace, IngestError> {
        let adapter = crate::adapters::pipeline::PipelineAdapter;
        let validated = adapter.validate(config)?;
        self.limiter
            .wait(&validated.host, Duration::from_secs(2))
            .await;
        let ctx = FetchContext {
            client: &self.client,
            auth: &self.auth,
            limiter: Some(&self.limiter),
            config,
            cursor: None,
            backfill: None,
            oldest_external_id: None,
            mode: FetchMode::Scheduled,
            etag: None,
            last_modified: None,
            max_items: max_items.clamp(1, 10),
        };
        let trace = adapter.trace(&ctx, config).await?;
        let items = trace
            .result
            .items
            .into_iter()
            .map(|item| TestItem {
                title: item.title,
                url: item.url,
                author: item.author,
                published_at: item
                    .published_at
                    .map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
            })
            .collect();
        Ok(PipelineTrace {
            host: validated.host,
            steps: trace.steps,
            items,
            warnings: trace.result.warnings,
            supports_backfill: adapter.supports_backfill_for(config),
        })
    }

    pub async fn test_source(
        &self,
        kind: &str,
        config: &Value,
    ) -> Result<TestOutcome, IngestError> {
        let adapter = self
            .registry
            .get(kind)
            .ok_or_else(|| IngestError::Other(format!("unknown source kind `{kind}`")))?;
        let validated = adapter.validate(config)?;
        // Keep repeated "Test" clicks from hammering the same host.
        self.limiter
            .wait(&validated.host, Duration::from_secs(2))
            .await;
        let ctx = FetchContext {
            client: &self.client,
            auth: &self.auth,
            limiter: Some(&self.limiter),
            config: &validated.config,
            cursor: None,
            backfill: None,
            oldest_external_id: None,
            mode: crate::adapters::FetchMode::Scheduled,
            etag: None,
            last_modified: None,
            max_items: 1,
        };
        let result = adapter.fetch(&ctx).await?;
        let items = result
            .items
            .into_iter()
            .map(|item| TestItem {
                title: item.title,
                url: item.url,
                author: item.author,
                published_at: item
                    .published_at
                    .map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
            })
            .collect();
        Ok(TestOutcome {
            host: validated.host,
            items,
            warnings: result.warnings,
        })
    }

    fn next_fetch_at(&self, source: &SourceRow, adapter_minimum: u64) -> String {
        let interval = (source.interval_seconds.max(adapter_minimum as i64).max(60)) as u64;
        let jittered = jitter(interval);
        (Utc::now() + chrono::Duration::seconds(jittered as i64))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }

    fn backoff_at(&self, source: &SourceRow, error: &AdapterError) -> String {
        let base = source
            .interval_seconds
            .max(self.settings.default_interval_seconds as i64)
            .max(300) as u64;
        let failures = source.consecutive_failures.max(0) as u32 + 1;
        let multiplier = 1u64.checked_shl(failures.min(5)).unwrap_or(32);
        let mut delay = base.saturating_mul(multiplier).clamp(300, 86_400);
        if let Some(retry_after) = error.retry_after().and_then(parse_retry_after) {
            delay = retry_after.clamp(60, 86_400);
        }
        delay = match error {
            AdapterError::Auth(_) => delay.max(21_600),
            AdapterError::Permanent(_) => delay.max(86_400),
            _ => delay,
        };
        (Utc::now() + chrono::Duration::seconds(delay as i64))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }

    pub async fn run_scheduler(self: Arc<Self>) {
        let semaphore = Arc::new(tokio::sync::Semaphore::new(4));
        let mut ticker = tokio::time::interval(Duration::from_secs(15));
        loop {
            ticker.tick().await;
            if !repo::auto_refresh_enabled(&self.pool).await.unwrap_or(true) {
                continue;
            }
            let due = match repo::due_sources(&self.pool, 20).await {
                Ok(due) => due,
                Err(error) => {
                    tracing::warn!(%error, "could not query due sources");
                    continue;
                }
            };
            for source in due {
                let permit = match semaphore.clone().acquire_owned().await {
                    Ok(permit) => permit,
                    Err(_) => continue,
                };
                let ingestor = self.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    if let Err(error) = ingestor.refresh_source(&source.id, false).await {
                        tracing::debug!(
                            source = %source.id,
                            kind = %source.kind,
                            %error,
                            "scheduled refresh did not complete"
                        );
                    }
                });
            }
        }
    }

    pub async fn run_maintenance(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(Duration::from_secs(60 * 60));
        loop {
            ticker.tick().await;
            if let Err(error) = repo::prune(
                &self.pool,
                self.settings.retention_days,
                self.settings.fts_enabled,
            )
            .await
            {
                tracing::warn!(%error, "feed retention prune failed");
            }
            match repo::enforce_db_size_limit(
                &self.pool,
                &self.settings.db_path,
                self.settings.db_size_limit_bytes,
                self.settings.fts_enabled,
            )
            .await
            {
                Ok(outcome) if outcome.over_limit => {
                    tracing::warn!(
                        deleted = outcome.deleted,
                        db_bytes = outcome.db_bytes,
                        wal_bytes = outcome.wal_bytes,
                        limit_bytes = outcome.limit_bytes,
                        saved_bytes = outcome.saved_bytes,
                        "database remains over its size limit"
                    );
                }
                Ok(_) => {}
                Err(error) => tracing::warn!(%error, "database size prune failed"),
            }
        }
    }
}

fn jitter(base: u64) -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos() as u64)
        .unwrap_or(0);
    let percent = 90 + nanos % 21; // 90..=110
    (base.saturating_mul(percent) / 100).max(60)
}

fn parse_retry_after(value: &str) -> Option<u64> {
    if let Ok(seconds) = value.trim().parse::<u64>() {
        return Some(seconds);
    }
    chrono::DateTime::parse_from_rfc2822(value.trim())
        .ok()
        .map(|date| (date.with_timezone(&Utc) - Utc::now()).num_seconds().max(0) as u64)
}

fn adapter_error_kind(error: &AdapterError) -> &'static str {
    match error {
        AdapterError::InvalidConfig(_) => "invalid_config",
        AdapterError::Auth(_) => "auth",
        AdapterError::RateLimited { .. } => "rate_limited",
        AdapterError::Transient(_) => "transient",
        AdapterError::Parse(_) => "parse",
        AdapterError::Permanent(_) => "permanent",
    }
}

fn ingest_error_kind(error: &IngestError) -> &'static str {
    match error {
        IngestError::Adapter(error) => adapter_error_kind(error),
        IngestError::Database(_) => "database",
        IngestError::NotFound => "not_found",
        IngestError::Busy => "busy",
        IngestError::Other(_) => "internal",
    }
}
