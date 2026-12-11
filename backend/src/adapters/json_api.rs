use async_trait::async_trait;
use serde_json::Value;

use super::{
    Adapter, AdapterError, FetchContext, FetchMode, FetchResult, ValidatedConfig, checking_url,
    host_of, optional_text, require_text,
};
use crate::model::NormalizedItem;
use crate::pipeline::mapping::{Mapping, absolute_url, map_item, value_string};

/// A declarative JSON API adapter. The config carries a URL and a small
/// mapping document, so a new public JSON source can be added without a
/// rebuild. It deliberately has no scripting hooks: every request still goes
/// through the safe client and every field is plain data.
pub struct JsonApiAdapter;

#[async_trait]
impl Adapter for JsonApiAdapter {
    fn kind(&self) -> &'static str {
        "json"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let url = require_text(config, "url")?;
        checking_url(&url)?;
        let host = host_of(&url)?;
        Mapping::from_config(config)?;
        Ok(ValidatedConfig {
            config: config.clone(),
            host,
            name: optional_text(config, "name"),
            labels: vec!["json".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let base_url = require_text(ctx.config, "url")?;
        checking_url(&base_url)?;
        let mapping = Mapping::from_config(ctx.config)?;
        let backfill_url = (ctx.mode == FetchMode::Backfill)
            .then(|| {
                ctx.backfill
                    .and_then(|value| value.get("url"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            })
            .flatten();
        let fetch_url = backfill_url.as_deref().unwrap_or(&base_url);
        let mut headers = Vec::new();
        if ctx.mode != FetchMode::Backfill {
            if let Some(etag) = ctx.etag {
                headers.push(("If-None-Match", etag));
            }
            if let Some(last_modified) = ctx.last_modified {
                headers.push(("If-Modified-Since", last_modified));
            }
        }
        let response = ctx
            .client
            .get(fetch_url, &headers, 10 * 1024 * 1024)
            .await?;
        if response.is_not_modified() {
            return Ok(FetchResult {
                items: Vec::new(),
                next_cursor: None,
                next_backfill: None,
                etag: response.etag,
                last_modified: response.last_modified,
                not_modified: true,
                warnings: Vec::new(),
            });
        }
        if !response.is_success() {
            return Err(AdapterError::from(crate::http_client::HttpError::Status {
                status: response.status,
                retry_after: response.retry_after,
            }));
        }
        let value: Value = serde_json::from_slice(&response.body)
            .map_err(|error| AdapterError::Parse(error.to_string()))?;
        let items_value = match mapping.items.as_deref() {
            Some(path) => crate::pipeline::path::resolve(&value, path).ok_or_else(|| {
                AdapterError::Parse(format!("mapping.items path `{path}` was not found"))
            })?,
            None => &value,
        };
        let items = items_value.as_array().ok_or_else(|| {
            AdapterError::Parse("mapping.items did not point at a JSON array".to_string())
        })?;
        let mut warnings = Vec::new();
        let mut skipped = 0usize;
        let mapped: Vec<NormalizedItem> = items
            .iter()
            .take(ctx.max_items)
            .filter_map(|item| match map_item(item, &mapping, fetch_url) {
                Some(item) => Some(item),
                None => {
                    skipped += 1;
                    None
                }
            })
            .collect();
        if skipped > 0 {
            warnings.push(format!(
                "{skipped} item(s) skipped because they had no id or URL"
            ));
        }
        let next_backfill = if ctx.mode == FetchMode::Backfill {
            mapping
                .next_url
                .as_deref()
                .and_then(|path| crate::pipeline::path::resolve(&value, path))
                .and_then(value_string)
                .and_then(|raw| absolute_url(&raw, fetch_url))
                .map(|url| serde_json::json!({ "url": url }))
        } else {
            None
        };
        let has_next = next_backfill.is_some();
        Ok(FetchResult {
            items: mapped,
            next_cursor: None,
            next_backfill,
            etag: if has_next { None } else { response.etag },
            last_modified: if has_next {
                None
            } else {
                response.last_modified
            },
            not_modified: false,
            warnings,
        })
    }

    fn default_interval_seconds(&self) -> u64 {
        1800
    }

    fn min_interval_seconds(&self) -> u64 {
        600
    }

    fn supports_backfill(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping() -> Mapping {
        Mapping {
            items: Some("data".to_string()),
            id: Some("id".to_string()),
            title: Some("title".to_string()),
            url: Some("link".to_string()),
            published: Some("published".to_string()),
            author: Some("user.name".to_string()),
            summary: Some("summary".to_string()),
            content: Some("body".to_string()),
            tags: Some("tags".to_string()),
            media: Some("images".to_string()),
            media_url: Some("src".to_string()),
            media_alt: Some("alt".to_string()),
            content_warning: Some("sensitive".to_string()),
            ..Mapping::default()
        }
    }

    #[test]
    fn maps_a_json_item_and_resolves_relative_urls() {
        let item = serde_json::json!({
            "id": 42,
            "title": "A post",
            "link": "/posts/42",
            "published": "2026-12-08T10:00:00Z",
            "user": {"name": "alice"},
            "summary": "Summary",
            "body": "<p>Body</p>",
            "tags": ["rust", "testing"],
            "images": [{"src": "/image.png", "alt": "Alt"}],
            "sensitive": true
        });
        let mapped = map_item(&item, &mapping(), "https://example.com/api/items").unwrap();
        assert_eq!(mapped.external_id, "42");
        assert_eq!(mapped.url.as_deref(), Some("https://example.com/posts/42"));
        assert_eq!(mapped.author.as_deref(), Some("alice"));
        assert_eq!(mapped.content_warning.as_deref(), Some("Sensitive content"));
        assert_eq!(mapped.tags, vec!["rust", "testing"]);
        assert_eq!(mapped.media[0].url, "https://example.com/image.png");
        assert_eq!(mapped.content_html.as_deref(), Some("<p>Body</p>"));
    }

    #[test]
    fn accepts_root_arrays_and_numeric_dates() {
        let value = serde_json::json!([
            {"id": "a", "title": "A", "url": "https://example.com/a", "published_at": 1765188000}
        ]);
        let items = value.as_array().unwrap();
        let mapped = map_item(&items[0], &Mapping::default(), "https://example.com").unwrap();
        assert_eq!(mapped.external_id, "a");
        assert!(mapped.published_at.is_some());
    }

    #[test]
    fn expands_templates_and_splits_space_separated_tags() {
        let item = serde_json::json!({
            "id": 7393160,
            "owner": "hinata28",
            "tags": "1girl arknights long_hair",
            "change": 1796743658,
            "preview_url": "https://safebooru.org/thumb.jpg"
        });
        let mapping = Mapping {
            title_template: Some("Safebooru #{id}".to_string()),
            url_template: Some(
                "https://safebooru.org/index.php?page=post&s=view&id={id}".to_string(),
            ),
            url: None,
            published: Some("change".to_string()),
            tags: Some("tags".to_string()),
            tags_separator: Some(" ".to_string()),
            media: Some("preview_url".to_string()),
            ..Mapping::default()
        };
        let mapped = map_item(&item, &mapping, "https://safebooru.org").unwrap();
        assert_eq!(mapped.title, "Safebooru #7393160");
        assert_eq!(
            mapped.url.as_deref(),
            Some("https://safebooru.org/index.php?page=post&s=view&id=7393160")
        );
        assert_eq!(mapped.tags, vec!["1girl", "arknights", "long_hair"]);
        assert!(mapped.published_at.is_some());
        assert_eq!(mapped.media[0].url, "https://safebooru.org/thumb.jpg");
    }

    #[test]
    fn maps_rating_values_to_sensitive_media() {
        let item = serde_json::json!({
            "id": 1,
            "title": "Post",
            "url": "https://example.com/post/1",
            "rating": "explicit"
        });
        let mapping = Mapping {
            sensitive_media: Some("rating".to_string()),
            sensitive_media_values: Some(vec!["questionable".to_string(), "explicit".to_string()]),
            ..Mapping::default()
        };
        let mapped = map_item(&item, &mapping, "https://example.com").unwrap();
        assert!(mapped.sensitive_media);
    }

    #[test]
    fn maps_string_media_with_item_level_preview_and_dimensions() {
        let item = serde_json::json!({
            "id": 1,
            "title": "Post",
            "file_url": "https://cdn.example/full.jpg",
            "preview_url": "https://cdn.example/thumb.jpg",
            "width": 1200,
            "height": 1600
        });
        let mapping = Mapping {
            media: Some("file_url".to_string()),
            media_preview: Some("preview_url".to_string()),
            media_width: Some("width".to_string()),
            media_height: Some("height".to_string()),
            ..Mapping::default()
        };
        let mapped = map_item(&item, &mapping, "https://example.com").unwrap();
        assert_eq!(mapped.media[0].url, "https://cdn.example/full.jpg");
        assert_eq!(
            mapped.media[0].preview_url.as_deref(),
            Some("https://cdn.example/thumb.jpg")
        );
        assert_eq!(mapped.media[0].width, Some(1200));
        assert_eq!(mapped.media[0].height, Some(1600));
    }

    #[test]
    fn accepts_a_mapping_stored_as_a_json_string() {
        let mapping = Mapping::from_config(&serde_json::json!({
            "url": "https://example.com/api",
            "mapping": "{\"items\":\"data\",\"title\":\"name\"}"
        }))
        .unwrap();
        assert_eq!(mapping.items.as_deref(), Some("data"));
        assert_eq!(mapping.title.as_deref(), Some("name"));
        assert_eq!(mapping.id.as_deref(), Some("id"));
    }

    #[test]
    fn maps_url_fallbacks_author_templates_and_default_language() {
        let item = serde_json::json!({
            "id": "abc",
            "title": "Text post",
            "url": "",
            "short_id_url": "https://example.com/s/abc",
            "submitter_user": "alice"
        });
        let mapping = Mapping {
            url: Some("url".to_string()),
            url_fallback: Some("short_id_url".to_string()),
            author: Some("submitter_user".to_string()),
            author_url_template: Some("https://example.com/~{submitter_user}".to_string()),
            author_url: None,
            default_language: Some("en".to_string()),
            language: None,
            ..Mapping::default()
        };
        let mapped = map_item(&item, &mapping, "https://example.com").unwrap();
        assert_eq!(mapped.url.as_deref(), Some("https://example.com/s/abc"));
        assert_eq!(
            mapped.author_url.as_deref(),
            Some("https://example.com/~alice")
        );
        assert_eq!(mapped.language.as_deref(), Some("en"));
    }

    #[test]
    fn rejects_invalid_mapping_and_relative_urls() {
        let adapter = JsonApiAdapter;
        assert!(
            adapter
                .validate(&serde_json::json!({
                    "url": "https://example.com/api",
                    "mapping": {"content_format": "script"}
                }))
                .is_err()
        );
        assert!(
            adapter
                .validate(&serde_json::json!({
                    "url": "/relative",
                    "mapping": {}
                }))
                .is_err()
        );
    }
}
