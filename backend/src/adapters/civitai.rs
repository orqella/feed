use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use super::{
    Adapter, AdapterError, FetchContext, FetchResult, ValidatedConfig, optional_bool,
    optional_text, optional_u64,
};
use crate::model::{Media, NormalizedItem};

const ALLOWED_SITES: &[&str] = &["civitai.com", "civitai.red"];

pub struct CivitaiAdapter;

#[derive(Debug, Deserialize)]
struct CivitaiResponse {
    #[serde(default)]
    items: Vec<CivitaiModel>,
}

#[derive(Debug, Deserialize)]
struct CivitaiModel {
    id: i64,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    nsfw: bool,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    creator: Option<CivitaiCreator>,
    #[serde(default)]
    stats: Option<CivitaiStats>,
    #[serde(default, rename = "modelVersions")]
    versions: Vec<CivitaiVersion>,
}

#[derive(Debug, Deserialize)]
struct CivitaiCreator {
    #[serde(default)]
    username: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CivitaiStats {
    #[serde(default, rename = "downloadCount")]
    downloads: Option<i64>,
    #[serde(default, rename = "thumbsUpCount")]
    thumbs_up: Option<i64>,
    #[serde(default, rename = "commentCount")]
    comments: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct CivitaiVersion {
    id: i64,
    #[serde(default)]
    name: String,
    #[serde(default, rename = "publishedAt")]
    published_at: Option<String>,
    #[serde(default, rename = "baseModel")]
    base_model: Option<String>,
    #[serde(default)]
    images: Vec<CivitaiImage>,
    #[serde(default)]
    stats: Option<CivitaiStats>,
}

#[derive(Debug, Deserialize)]
struct CivitaiImage {
    url: String,
    #[serde(default, rename = "nsfwLevel")]
    nsfw_level: i32,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    minor: bool,
    #[serde(default)]
    poi: bool,
}

#[async_trait]
impl Adapter for CivitaiAdapter {
    fn kind(&self) -> &'static str {
        "civitai"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let site = config
            .get("site")
            .and_then(Value::as_str)
            .unwrap_or("civitai.com")
            .to_ascii_lowercase();
        if !ALLOWED_SITES.contains(&site.as_str()) {
            return Err(AdapterError::InvalidConfig(
                "site must be civitai.com or civitai.red".to_string(),
            ));
        }
        let sort = config
            .get("sort")
            .and_then(Value::as_str)
            .unwrap_or("Most Downloaded")
            .to_string();
        let period = config
            .get("period")
            .and_then(Value::as_str)
            .unwrap_or("Week")
            .to_string();
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("site".to_string(), Value::String(site.clone()));
            object.insert("sort".to_string(), Value::String(sort.clone()));
            object.insert("period".to_string(), Value::String(period));
            object.insert(
                "limit".to_string(),
                Value::Number(optional_u64(config, "limit", 20).clamp(1, 100).into()),
            );
        }
        Ok(ValidatedConfig {
            config: normalized,
            host: site.clone(),
            name: Some(format!("Civitai · {sort}")),
            labels: vec!["ai".to_string(), "models".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let site = ctx
            .config
            .get("site")
            .and_then(Value::as_str)
            .unwrap_or("civitai.com");
        let limit = optional_u64(ctx.config, "limit", 20).clamp(1, 100);
        let sort = ctx
            .config
            .get("sort")
            .and_then(Value::as_str)
            .unwrap_or("Most Downloaded");
        let period = ctx
            .config
            .get("period")
            .and_then(Value::as_str)
            .unwrap_or("Week");
        let nsfw = optional_bool(ctx.config, "nsfw", false);
        let query = optional_text(ctx.config, "query");
        let tag = optional_text(ctx.config, "tag");
        let types = optional_text(ctx.config, "types");

        let mut url = url::Url::parse(&format!("https://{site}/api/v1/models"))
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("limit", &limit.to_string())
                .append_pair("sort", sort)
                .append_pair("period", period)
                .append_pair("nsfw", if nsfw { "true" } else { "false" });
            if let Some(query) = query {
                pairs.append_pair("query", &query);
            }
            if let Some(tag) = tag {
                pairs.append_pair("tag", &tag);
            }
            if let Some(types) = types {
                pairs.append_pair("types", &types);
            }
        }

        let mut headers = Vec::new();
        if let Some(etag) = ctx.etag {
            headers.push(("If-None-Match", etag));
        }
        if let Some(last_modified) = ctx.last_modified {
            headers.push(("If-Modified-Since", last_modified));
        }

        let response = ctx
            .client
            .get(url.as_str(), &headers, 10 * 1024 * 1024)
            .await?;
        if response.is_not_modified() {
            return Ok(FetchResult {
                next_cursor: None,
                not_modified: true,
                etag: response.etag,
                last_modified: response.last_modified,
                ..FetchResult::default()
            });
        }
        if !response.is_success() {
            return Err(AdapterError::from(crate::http_client::HttpError::Status {
                status: response.status,
                retry_after: response.retry_after,
            }));
        }

        let payload: CivitaiResponse = serde_json::from_slice(&response.body)
            .map_err(|error| AdapterError::Parse(error.to_string()))?;
        let mut warnings = Vec::new();
        if payload.items.is_empty() {
            warnings.push("Civitai returned no models".to_string());
        }

        let items = payload
            .items
            .into_iter()
            .take(ctx.max_items)
            .filter_map(|model| map_model(model, site, nsfw))
            .collect();

        Ok(FetchResult {
            items,
            next_backfill: None,
            next_cursor: None,
            // A top list starts at the top on every run; do not persist the
            // API cursor or a new model above the cursor would be missed.
            etag: response.etag,
            last_modified: response.last_modified,
            not_modified: false,
            warnings,
        })
    }

    fn default_interval_seconds(&self) -> u64 {
        3600
    }

    fn min_interval_seconds(&self) -> u64 {
        900
    }
}

fn map_model(model: CivitaiModel, site: &str, include_nsfw: bool) -> Option<NormalizedItem> {
    if !include_nsfw && model.nsfw {
        return None;
    }
    let version = model.versions.first()?;
    let published_at = version
        .published_at
        .as_deref()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|value| value.with_timezone(&Utc));

    let author = model
        .creator
        .as_ref()
        .and_then(|creator| creator.username.clone());
    let author_url = author
        .as_ref()
        .map(|username| format!("https://{site}/user/{username}"));

    let mut tags = model.tags.clone();
    tags.push(model.kind.clone());
    tags.push("civitai".to_string());
    if let Some(base_model) = version.base_model.clone() {
        tags.push(base_model);
    }

    let media = version
        .images
        .iter()
        .filter(|image| include_nsfw || (image.nsfw_level <= 1 && !image.minor && !image.poi))
        .take(4)
        .map(|image| Media {
            url: image.url.clone(),
            kind: "image".to_string(),
            alt: Some(model.name.clone()),
            width: image.width,
            height: image.height,
        })
        .collect();

    let stats = version.stats.as_ref().or(model.stats.as_ref());
    let score = stats
        .and_then(|stats| stats.downloads.or(stats.thumbs_up))
        .map(|value| value as f64);
    let has_nsfw_media = include_nsfw
        && version
            .images
            .iter()
            .any(|image| image.nsfw_level > 1 || image.minor || image.poi);
    let content_warning = if model.nsfw {
        Some("NSFW model".to_string())
    } else if has_nsfw_media {
        Some("NSFW media".to_string())
    } else {
        None
    };

    Some(NormalizedItem {
        external_id: model.id.to_string(),
        url: Some(format!(
            "https://{site}/models/{}?modelVersionId={}",
            model.id, version.id
        )),
        title: model.name,
        author,
        author_url,
        published_at,
        summary_html: Some(model.description),
        content_warning,
        content_html: None,
        content_text: None,
        language: None,
        tags,
        media,
        score,
        comments_count: stats.and_then(|stats| stats.comments),
        dedupe_url: None,
        raw_json: serde_json::to_string(&serde_json::json!({
            "id": model.id,
            "type": model.kind,
            "nsfw": model.nsfw,
            "version": version.name,
        }))
        .ok(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_nsfw_models_when_disabled() {
        let model = CivitaiModel {
            id: 9,
            name: "NSFW model".to_string(),
            description: String::new(),
            kind: "LORA".to_string(),
            nsfw: true,
            tags: Vec::new(),
            creator: None,
            stats: None,
            versions: Vec::new(),
        };
        assert!(map_model(model, "civitai.com", false).is_none());
    }

    #[test]
    fn maps_a_model_and_filters_nsfw_images() {
        let model = CivitaiModel {
            id: 7,
            name: "A model".to_string(),
            description: "<p>About</p>".to_string(),
            kind: "Checkpoint".to_string(),
            nsfw: false,
            tags: vec!["art".to_string()],
            creator: Some(CivitaiCreator {
                username: Some("alice".to_string()),
            }),
            stats: Some(CivitaiStats {
                downloads: Some(123),
                thumbs_up: Some(10),
                comments: Some(2),
            }),
            versions: vec![CivitaiVersion {
                id: 8,
                name: "v1".to_string(),
                published_at: Some("2026-12-01T00:00:00Z".to_string()),
                base_model: Some("SDXL".to_string()),
                images: vec![
                    CivitaiImage {
                        url: "https://example.com/safe.jpg".to_string(),
                        nsfw_level: 1,
                        width: Some(1024),
                        height: Some(1024),
                        minor: false,
                        poi: false,
                    },
                    CivitaiImage {
                        url: "https://example.com/nsfw.jpg".to_string(),
                        nsfw_level: 4,
                        width: None,
                        height: None,
                        minor: false,
                        poi: false,
                    },
                ],
                stats: None,
            }],
        };
        let mapped = map_model(model, "civitai.com", false).expect("model maps");
        assert_eq!(mapped.external_id, "7");
        assert_eq!(mapped.author.as_deref(), Some("alice"));
        assert_eq!(mapped.media.len(), 1);
        assert_eq!(mapped.media[0].url, "https://example.com/safe.jpg");
        assert_eq!(mapped.score, Some(123.0));
        assert!(mapped.tags.contains(&"SDXL".to_string()));
    }

    #[test]
    fn marks_included_nsfw_models_with_a_content_warning() {
        let model = CivitaiModel {
            id: 12,
            name: "NSFW model".to_string(),
            description: String::new(),
            kind: "LORA".to_string(),
            nsfw: true,
            tags: Vec::new(),
            creator: None,
            stats: None,
            versions: vec![CivitaiVersion {
                id: 13,
                name: "v1".to_string(),
                published_at: None,
                base_model: None,
                images: vec![CivitaiImage {
                    url: "https://example.com/nsfw.jpg".to_string(),
                    nsfw_level: 4,
                    width: None,
                    height: None,
                    minor: false,
                    poi: false,
                }],
                stats: None,
            }],
        };
        let mapped = map_model(model, "civitai.red", true).expect("nsfw model maps");
        assert_eq!(mapped.content_warning.as_deref(), Some("NSFW model"));
        assert_eq!(mapped.media.len(), 1);
    }
}
