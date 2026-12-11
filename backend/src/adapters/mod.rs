use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{
    auth::AuthManager,
    http_client::{HostLimiter, HttpError, HttpResponse, SafeClient},
    model::NormalizedItem,
    recipes::{Recipe, RecipeBuild},
};

pub mod anilist;
pub mod bluesky;
pub mod civitai;
pub mod hackernews;
pub mod huggingface;
pub mod json_api;
pub mod lemmy;
pub mod mastodon;
pub mod piefed;
pub mod pipeline;
pub mod rss;
pub mod steam;
pub mod twitch;
pub mod wander;
pub mod youtube;

#[derive(Debug, thiserror::Error)]
pub enum AdapterError {
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),
    #[error("transient error: {0}")]
    Transient(String),
    #[error("rate limited: {message}")]
    RateLimited {
        message: String,
        retry_after: Option<String>,
    },
    #[error("authentication required: {0}")]
    Auth(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("permanent error: {0}")]
    Permanent(String),
}

impl AdapterError {
    pub fn retry_after(&self) -> Option<&str> {
        match self {
            Self::RateLimited { retry_after, .. } => retry_after.as_deref(),
            _ => None,
        }
    }
}

impl From<HttpError> for AdapterError {
    fn from(error: HttpError) -> Self {
        match error {
            HttpError::InvalidUrl(message) => Self::Permanent(message),
            HttpError::BlockedAddress(message) => {
                Self::Permanent(format!("blocked address: {message}"))
            }
            HttpError::TooLarge => Self::Permanent("response exceeded the size limit".to_string()),
            HttpError::Dns(message) => Self::Transient(message),
            HttpError::Network(error) => Self::Transient(error.to_string()),
            HttpError::Parse(message) => Self::Parse(message),
            HttpError::Status {
                status,
                retry_after,
            } => match status {
                401 | 403 => Self::Auth(format!("HTTP {status}")),
                404 | 410 => Self::Permanent(format!("HTTP {status}")),
                429 => Self::RateLimited {
                    message: "HTTP 429".to_string(),
                    retry_after,
                },
                500..=599 => Self::Transient(format!("HTTP {status}")),
                _ => Self::Permanent(format!("HTTP {status}")),
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct ValidatedConfig {
    pub config: Value,
    pub host: String,
    pub name: Option<String>,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchMode {
    Scheduled,
    Backfill,
}

pub struct FetchContext<'a> {
    pub client: &'a SafeClient,
    pub auth: &'a AuthManager,
    pub limiter: Option<&'a HostLimiter>,
    pub config: &'a Value,
    pub cursor: Option<&'a Value>,
    pub backfill: Option<&'a Value>,
    /// Oldest stored external id for this source, used as a backfill fallback.
    pub oldest_external_id: Option<&'a str>,
    pub mode: FetchMode,
    pub etag: Option<&'a str>,
    pub last_modified: Option<&'a str>,
    pub max_items: usize,
}

#[derive(Debug, Default)]
pub struct FetchResult {
    pub items: Vec<NormalizedItem>,
    pub next_cursor: Option<Value>,
    pub next_backfill: Option<Value>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub not_modified: bool,
    pub warnings: Vec<String>,
}

#[async_trait]
pub trait Adapter: Send + Sync {
    #[allow(dead_code)]
    fn kind(&self) -> &'static str;
    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError>;
    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError>;
    fn default_interval_seconds(&self) -> u64;
    fn min_interval_seconds(&self) -> u64;

    /// Provider credential kind required by this adapter, if any.
    fn credential_provider(&self) -> Option<&'static str> {
        None
    }

    /// Config-aware provider lookup. Legacy adapters fall back to the static
    /// method; pipeline sources derive the provider from their auth step.
    fn credential_provider_for(&self, _config: &Value) -> Option<&'static str> {
        self.credential_provider()
    }

    /// Whether `POST /sources/{id}/backfill` can request older upstream pages.
    fn supports_backfill(&self) -> bool {
        false
    }

    /// Config-aware backfill lookup. Legacy adapters fall back to the static
    /// method; pipeline sources derive it from their backfill declaration.
    fn supports_backfill_for(&self, _config: &Value) -> bool {
        self.supports_backfill()
    }
}

pub struct RecipeAdapter {
    recipe: Recipe,
    connector: Arc<dyn Adapter>,
}

impl RecipeAdapter {
    fn build(&self, config: &Value) -> Result<RecipeBuild, AdapterError> {
        let build = self
            .recipe
            .build
            .ok_or_else(|| AdapterError::InvalidConfig("recipe has no builder".to_string()))?;
        build(config)
    }
}

#[async_trait]
impl Adapter for RecipeAdapter {
    fn kind(&self) -> &'static str {
        self.recipe.meta.kind
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        if self.recipe.build.is_none() {
            return self.connector.validate(config);
        }
        let built = self.build(config)?;
        self.connector.validate(&built.config)?;
        Ok(ValidatedConfig {
            config: config.clone(),
            host: built.host,
            name: built.name,
            labels: built.labels,
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        if self.recipe.build.is_none() {
            return self.connector.fetch(ctx).await;
        }
        let built = self.build(ctx.config)?;
        let connector_ctx = FetchContext {
            client: ctx.client,
            auth: ctx.auth,
            limiter: ctx.limiter,
            config: &built.config,
            cursor: ctx.cursor,
            backfill: ctx.backfill,
            oldest_external_id: ctx.oldest_external_id,
            mode: ctx.mode,
            etag: ctx.etag,
            last_modified: ctx.last_modified,
            max_items: ctx.max_items,
        };
        let mut result = self.connector.fetch(&connector_ctx).await?;
        for tag in built.static_tags {
            for item in &mut result.items {
                if !item.tags.iter().any(|existing| existing == &tag) {
                    item.tags.push(tag.clone());
                }
            }
        }
        if let Some(postprocess) = built.postprocess {
            postprocess(&mut result);
        }
        Ok(result)
    }

    fn default_interval_seconds(&self) -> u64 {
        self.recipe.meta.default_interval_seconds
    }

    fn min_interval_seconds(&self) -> u64 {
        self.recipe.meta.min_interval_seconds
    }

    fn credential_provider(&self) -> Option<&'static str> {
        self.connector.credential_provider()
    }

    fn credential_provider_for(&self, config: &Value) -> Option<&'static str> {
        if self.recipe.build.is_none() {
            self.connector.credential_provider_for(config)
        } else {
            self.connector.credential_provider()
        }
    }

    fn supports_backfill(&self) -> bool {
        self.recipe.meta.supports_backfill
    }

    fn supports_backfill_for(&self, config: &Value) -> bool {
        if self.recipe.build.is_none() {
            self.connector.supports_backfill_for(config)
        } else {
            self.recipe.meta.supports_backfill
        }
    }
}

pub struct AdapterRegistry {
    adapters: HashMap<&'static str, Arc<dyn Adapter>>,
}

impl AdapterRegistry {
    pub fn built_in() -> Self {
        let connectors: HashMap<&'static str, Arc<dyn Adapter>> = [
            ("feed", Arc::new(rss::RssAdapter) as Arc<dyn Adapter>),
            (
                "http",
                Arc::new(json_api::JsonApiAdapter) as Arc<dyn Adapter>,
            ),
            (
                "hackernews",
                Arc::new(hackernews::HackerNewsAdapter) as Arc<dyn Adapter>,
            ),
            (
                "atproto",
                Arc::new(bluesky::BlueskyAdapter) as Arc<dyn Adapter>,
            ),
            (
                "mastodon",
                Arc::new(mastodon::MastodonAdapter) as Arc<dyn Adapter>,
            ),
            ("lemmy", Arc::new(lemmy::LemmyAdapter) as Arc<dyn Adapter>),
            (
                "piefed",
                Arc::new(piefed::PieFedAdapter) as Arc<dyn Adapter>,
            ),
            (
                "civitai",
                Arc::new(civitai::CivitaiAdapter) as Arc<dyn Adapter>,
            ),
            ("steam", Arc::new(steam::SteamAdapter) as Arc<dyn Adapter>),
            (
                "huggingface",
                Arc::new(huggingface::HuggingFaceAdapter) as Arc<dyn Adapter>,
            ),
            (
                "twitch",
                Arc::new(twitch::TwitchAdapter) as Arc<dyn Adapter>,
            ),
            (
                "youtube",
                Arc::new(youtube::YouTubeAdapter) as Arc<dyn Adapter>,
            ),
            (
                "anilist",
                Arc::new(anilist::AniListAdapter) as Arc<dyn Adapter>,
            ),
            (
                "wander",
                Arc::new(wander::WanderAdapter) as Arc<dyn Adapter>,
            ),
            (
                "pipeline",
                Arc::new(pipeline::PipelineAdapter) as Arc<dyn Adapter>,
            ),
        ]
        .into_iter()
        .collect();
        let mut adapters: HashMap<&'static str, Arc<dyn Adapter>> = crate::recipes::recipes()
            .into_iter()
            .filter(|recipe| recipe.meta.kind != "pipeline")
            .map(|recipe| {
                let connector = connectors
                    .get(recipe.meta.connector)
                    .cloned()
                    .unwrap_or_else(|| {
                        panic!(
                            "recipe `{}` references missing connector `{}`",
                            recipe.meta.kind, recipe.meta.connector
                        )
                    });
                (
                    recipe.meta.kind,
                    Arc::new(RecipeAdapter { recipe, connector }) as Arc<dyn Adapter>,
                )
            })
            .collect();
        adapters.insert(
            "pipeline",
            Arc::new(pipeline::PipelineAdapter) as Arc<dyn Adapter>,
        );
        Self { adapters }
    }

    pub fn get(&self, kind: &str) -> Option<Arc<dyn Adapter>> {
        self.adapters.get(kind).cloned()
    }
}

pub fn require_text(config: &Value, key: &str) -> Result<String, AdapterError> {
    config
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| AdapterError::InvalidConfig(format!("{key} is required")))
}

pub fn optional_text(config: &Value, key: &str) -> Option<String> {
    config
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

pub fn optional_bool(config: &Value, key: &str, default: bool) -> bool {
    config.get(key).and_then(Value::as_bool).unwrap_or(default)
}

pub fn optional_u64(config: &Value, key: &str, default: u64) -> u64 {
    config.get(key).and_then(Value::as_u64).unwrap_or(default)
}

pub fn host_of(url: &str) -> Result<String, AdapterError> {
    url::Url::parse(url)
        .map_err(|error| AdapterError::InvalidConfig(format!("invalid URL: {error}")))?
        .host_str()
        .map(|host| host.to_ascii_lowercase())
        .ok_or_else(|| AdapterError::InvalidConfig("URL has no host".to_string()))
}

pub async fn conditional_get(
    ctx: &FetchContext<'_>,
    url: &str,
) -> Result<Option<HttpResponse>, AdapterError> {
    let mut headers = Vec::new();
    if let Some(etag) = ctx.etag {
        headers.push(("If-None-Match", etag));
    }
    if let Some(last_modified) = ctx.last_modified {
        headers.push(("If-Modified-Since", last_modified));
    }
    let response = ctx.client.get(url, &headers, 10 * 1024 * 1024).await?;
    if response.is_not_modified() {
        return Ok(None);
    }
    if !response.is_success() {
        return Err(AdapterError::from(HttpError::Status {
            status: response.status,
            retry_after: response.retry_after.clone(),
        }));
    }
    Ok(Some(response))
}

pub async fn conditional_json<T: DeserializeOwned>(
    ctx: &FetchContext<'_>,
    url: &str,
) -> Result<Option<(T, HttpResponse)>, AdapterError> {
    let Some(response) = conditional_get(ctx, url).await? else {
        return Ok(None);
    };
    let value = serde_json::from_slice(&response.body)
        .map_err(|error| AdapterError::Parse(error.to_string()))?;
    Ok(Some((value, response)))
}

/// Accept `example.social`, `https://example.social`, and a trailing slash;
/// return the origin with no path. Credentials and unsupported schemes are
/// rejected. The safe HTTP client still resolves and checks the host.
pub fn normalize_instance(raw: &str) -> Result<String, AdapterError> {
    let raw = raw.trim().trim_end_matches('/');
    if raw.is_empty() {
        return Err(AdapterError::InvalidConfig(
            "instance is required".to_string(),
        ));
    }
    let candidate = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    let url = url::Url::parse(&candidate)
        .map_err(|error| AdapterError::InvalidConfig(format!("invalid instance: {error}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(AdapterError::InvalidConfig(
            "instance must be http or https".to_string(),
        ));
    }
    if url.host_str().is_none() {
        return Err(AdapterError::InvalidConfig(
            "instance has no host".to_string(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(AdapterError::InvalidConfig(
            "instance credentials are not allowed".to_string(),
        ));
    }
    if url.path() != "/" && !url.path().is_empty() {
        return Err(AdapterError::InvalidConfig(
            "instance must be an origin, not a path".to_string(),
        ));
    }
    Ok(
        format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default())
            + url
                .port()
                .map(|port| format!(":{port}"))
                .unwrap_or_default()
                .as_str(),
    )
}

pub fn checking_url(url: &str) -> Result<(), AdapterError> {
    let parsed = url::Url::parse(url)
        .map_err(|error| AdapterError::InvalidConfig(format!("invalid URL: {error}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AdapterError::InvalidConfig(
            "only http and https URLs are supported".to_string(),
        ));
    }
    if parsed.host_str().is_none() {
        return Err(AdapterError::InvalidConfig("URL has no host".to_string()));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AdapterError::InvalidConfig(
            "URL credentials are not allowed".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_covers_every_catalog_recipe() {
        let registry = AdapterRegistry::built_in();
        for kind in crate::catalog::source_kinds() {
            assert!(
                registry.get(kind.kind).is_some(),
                "{} is missing from the adapter registry",
                kind.kind
            );
        }
    }

    #[test]
    fn normalizes_instances_and_rejects_paths() {
        assert_eq!(
            normalize_instance("example.social/").expect("host"),
            "https://example.social"
        );
        assert_eq!(
            normalize_instance("http://example.social:8080").expect("host"),
            "http://example.social:8080"
        );
        assert!(normalize_instance("https://example.social/about").is_err());
        assert!(normalize_instance("https://user@example.social").is_err());
        assert!(normalize_instance("file:///etc/passwd").is_err());
        assert!(normalize_instance("").is_err());
    }
}
