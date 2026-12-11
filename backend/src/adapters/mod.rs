use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::{
    auth::AuthManager,
    http_client::{HostLimiter, HttpError, SafeClient},
    model::NormalizedItem,
};

pub mod pipeline;
pub mod rss;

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

pub struct AdapterRegistry {
    adapters: HashMap<&'static str, Arc<dyn Adapter>>,
}

impl AdapterRegistry {
    pub fn built_in() -> Self {
        let mut adapters: HashMap<&'static str, Arc<dyn Adapter>> = HashMap::new();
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

pub fn host_of(url: &str) -> Result<String, AdapterError> {
    url::Url::parse(url)
        .map_err(|error| AdapterError::InvalidConfig(format!("invalid URL: {error}")))?
        .host_str()
        .map(|host| host.to_ascii_lowercase())
        .ok_or_else(|| AdapterError::InvalidConfig("URL has no host".to_string()))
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
    fn registry_contains_only_the_pipeline_engine() {
        let registry = AdapterRegistry::built_in();
        assert!(registry.get("pipeline").is_some());
        assert!(registry.get("rss").is_none());
        assert!(registry.get("hackernews").is_none());
    }
}
