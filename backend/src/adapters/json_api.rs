use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use super::{
    Adapter, AdapterError, FetchContext, FetchMode, FetchResult, ValidatedConfig, checking_url,
    host_of, optional_text, require_text,
};
use crate::model::{Media, NormalizedItem};

/// A declarative JSON API adapter. The config carries a URL and a small
/// mapping document, so a new public JSON source can be added without a
/// rebuild. It deliberately has no scripting hooks: every request still goes
/// through the safe client and every field is plain data.
pub struct JsonApiAdapter;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
struct Mapping {
    items: Option<String>,
    id: Option<String>,
    title: Option<String>,
    title_template: Option<String>,
    url: Option<String>,
    url_fallback: Option<String>,
    url_template: Option<String>,
    published: Option<String>,
    author: Option<String>,
    author_url: Option<String>,
    author_url_template: Option<String>,
    summary: Option<String>,
    content: Option<String>,
    content_format: Option<String>,
    tags: Option<String>,
    tags_separator: Option<String>,
    language: Option<String>,
    default_language: Option<String>,
    media: Option<String>,
    media_url: Option<String>,
    media_preview: Option<String>,
    media_alt: Option<String>,
    media_width: Option<String>,
    media_height: Option<String>,
    score: Option<String>,
    comments: Option<String>,
    content_warning: Option<String>,
    sensitive_media: Option<String>,
    sensitive_media_values: Option<Vec<String>>,
    next_url: Option<String>,
}

impl Default for Mapping {
    fn default() -> Self {
        Self {
            items: None,
            id: Some("id".to_string()),
            title: Some("title".to_string()),
            title_template: None,
            url: Some("url".to_string()),
            url_fallback: None,
            url_template: None,
            published: Some("published_at".to_string()),
            author: Some("author".to_string()),
            author_url: Some("author_url".to_string()),
            author_url_template: None,
            summary: Some("summary".to_string()),
            content: Some("content".to_string()),
            content_format: None,
            tags: Some("tags".to_string()),
            tags_separator: None,
            language: Some("language".to_string()),
            default_language: None,
            media: Some("media".to_string()),
            media_url: Some("url".to_string()),
            media_preview: None,
            media_alt: Some("alt".to_string()),
            media_width: Some("width".to_string()),
            media_height: Some("height".to_string()),
            score: Some("score".to_string()),
            comments: Some("comments".to_string()),
            content_warning: Some("content_warning".to_string()),
            sensitive_media: None,
            sensitive_media_values: None,
            next_url: None,
        }
    }
}

impl Mapping {
    fn from_config(config: &Value) -> Result<Self, AdapterError> {
        let Some(raw) = config.get("mapping") else {
            return Ok(Self::default());
        };
        if raw.is_null() {
            return Ok(Self::default());
        }
        let raw = if let Some(text) = raw.as_str() {
            serde_json::from_str::<Value>(text).map_err(|error| {
                AdapterError::InvalidConfig(format!("mapping is not valid JSON: {error}"))
            })?
        } else {
            raw.clone()
        };
        if !raw.is_object() {
            return Err(AdapterError::InvalidConfig(
                "mapping must be a JSON object".to_string(),
            ));
        }
        let mapping: Self = serde_json::from_value(raw)
            .map_err(|error| AdapterError::InvalidConfig(format!("invalid mapping: {error}")))?;
        if let Some(format) = mapping.content_format.as_deref()
            && !matches!(format, "auto" | "html" | "text")
        {
            return Err(AdapterError::InvalidConfig(
                "mapping.content_format must be auto, html, or text".to_string(),
            ));
        }
        for (name, path) in [
            ("items", &mapping.items),
            ("id", &mapping.id),
            ("title", &mapping.title),
            ("title_template", &mapping.title_template),
            ("url", &mapping.url),
            ("url_fallback", &mapping.url_fallback),
            ("url_template", &mapping.url_template),
            ("published", &mapping.published),
            ("author", &mapping.author),
            ("author_url", &mapping.author_url),
            ("author_url_template", &mapping.author_url_template),
            ("summary", &mapping.summary),
            ("content", &mapping.content),
            ("tags", &mapping.tags),
            ("language", &mapping.language),
            ("media", &mapping.media),
            ("media_url", &mapping.media_url),
            ("media_preview", &mapping.media_preview),
            ("media_alt", &mapping.media_alt),
            ("media_width", &mapping.media_width),
            ("media_height", &mapping.media_height),
            ("score", &mapping.score),
            ("comments", &mapping.comments),
            ("content_warning", &mapping.content_warning),
            ("sensitive_media", &mapping.sensitive_media),
            ("next_url", &mapping.next_url),
        ] {
            if let Some(path) = path
                && path.trim().is_empty()
            {
                return Err(AdapterError::InvalidConfig(format!(
                    "mapping.{name} must not be empty"
                )));
            }
        }
        if mapping.tags_separator.as_deref().is_some_and(str::is_empty) {
            return Err(AdapterError::InvalidConfig(
                "mapping.tags_separator must not be empty".to_string(),
            ));
        }
        Ok(mapping)
    }
}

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
            Some(path) => path_value(&value, path).ok_or_else(|| {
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
                .and_then(|path| path_value(&value, path))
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

fn map_item(item: &Value, mapping: &Mapping, base_url: &str) -> Option<NormalizedItem> {
    let url = mapping
        .url_template
        .as_deref()
        .and_then(|template| expand_template(template, item))
        .or_else(|| {
            mapping
                .url
                .as_deref()
                .and_then(|path| path_value(item, path))
                .and_then(value_string)
        })
        .or_else(|| {
            mapping
                .url_fallback
                .as_deref()
                .and_then(|path| path_value(item, path))
                .and_then(value_string)
        })
        .and_then(|raw| absolute_url(&raw, base_url));
    let id = mapping
        .id
        .as_deref()
        .and_then(|path| path_value(item, path))
        .and_then(value_string)
        .or_else(|| url.clone())?;
    let title = mapping
        .title_template
        .as_deref()
        .and_then(|template| expand_template(template, item))
        .or_else(|| {
            mapping
                .title
                .as_deref()
                .and_then(|path| path_value(item, path))
                .and_then(value_string)
        })
        .unwrap_or_else(|| "(untitled)".to_string());
    let published_at = mapping
        .published
        .as_deref()
        .and_then(|path| path_value(item, path))
        .and_then(parse_date);
    let author = mapping
        .author
        .as_deref()
        .and_then(|path| path_value(item, path))
        .and_then(value_string);
    let author_url = mapping
        .author_url_template
        .as_deref()
        .and_then(|template| expand_template(template, item))
        .or_else(|| {
            mapping
                .author_url
                .as_deref()
                .and_then(|path| path_value(item, path))
                .and_then(value_string)
        })
        .and_then(|raw| absolute_url(&raw, base_url));
    let summary = mapping
        .summary
        .as_deref()
        .and_then(|path| path_value(item, path))
        .and_then(value_string);
    let content = mapping
        .content
        .as_deref()
        .and_then(|path| path_value(item, path))
        .and_then(value_string);
    let content_format = mapping.content_format.as_deref().unwrap_or("auto");
    let (content_html, content_text) = match content {
        Some(body) if content_format == "html" => (Some(body), None),
        Some(body) if content_format == "text" => (None, Some(body)),
        Some(body) if body.contains('<') => (Some(body), None),
        Some(body) => (None, Some(body)),
        None => (None, None),
    };
    let tags = mapping
        .tags
        .as_deref()
        .and_then(|path| path_value(item, path))
        .map(|value| value_strings(value, mapping.tags_separator.as_deref().unwrap_or(",")))
        .unwrap_or_default();
    let language = mapping
        .language
        .as_deref()
        .and_then(|path| path_value(item, path))
        .and_then(value_string)
        .or_else(|| mapping.default_language.clone());
    let media = mapping
        .media
        .as_deref()
        .and_then(|path| path_value(item, path))
        .map(|value| map_media(value, mapping, base_url, item))
        .unwrap_or_default();
    let score = mapping
        .score
        .as_deref()
        .and_then(|path| path_value(item, path))
        .and_then(value_f64);
    let comments = mapping
        .comments
        .as_deref()
        .and_then(|path| path_value(item, path))
        .and_then(value_i64);
    let content_warning = mapping
        .content_warning
        .as_deref()
        .and_then(|path| path_value(item, path))
        .and_then(value_warning);
    let sensitive_media = mapping
        .sensitive_media
        .as_deref()
        .and_then(|path| path_value(item, path))
        .map(|value| {
            value.as_bool().unwrap_or_else(|| {
                value.as_str().is_some_and(|label| {
                    mapping
                        .sensitive_media_values
                        .as_ref()
                        .is_some_and(|values| {
                            values.iter().any(|value| value.eq_ignore_ascii_case(label))
                        })
                })
            })
        })
        .unwrap_or(false);
    let raw = serde_json::to_string(item)
        .ok()
        .filter(|raw| raw.len() <= 64 * 1024);
    Some(NormalizedItem {
        external_id: id,
        url,
        dedupe_url: None,
        title,
        author,
        author_url,
        published_at,
        summary_html: summary,
        content_warning,
        sensitive_media,
        content_html,
        content_text,
        language,
        tags,
        media,
        score,
        comments_count: comments,
        raw_json: raw,
    })
}

fn map_media(value: &Value, mapping: &Mapping, base_url: &str, item: &Value) -> Vec<Media> {
    let entries: Vec<&Value> = match value {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    entries
        .into_iter()
        .take(8)
        .filter_map(|entry| {
            let raw_url = if entry.is_object() {
                mapping
                    .media_url
                    .as_deref()
                    .and_then(|path| path_value(entry, path))
                    .and_then(value_string)
                    .or_else(|| {
                        ["url", "image", "src"]
                            .iter()
                            .find_map(|key| entry.get(*key).and_then(value_string))
                    })
            } else {
                value_string(entry)
            }?;
            let context = if entry.is_object() { entry } else { item };
            let url = absolute_url(&raw_url, base_url)?;
            let preview_url = mapping
                .media_preview
                .as_deref()
                .and_then(|path| path_value(context, path))
                .and_then(value_string)
                .and_then(|raw| absolute_url(&raw, base_url));
            let alt = mapping
                .media_alt
                .as_deref()
                .and_then(|path| path_value(context, path))
                .and_then(value_string);
            let width = mapping
                .media_width
                .as_deref()
                .and_then(|path| path_value(context, path))
                .and_then(value_i64)
                .and_then(|value| u32::try_from(value).ok());
            let height = mapping
                .media_height
                .as_deref()
                .and_then(|path| path_value(context, path))
                .and_then(value_i64)
                .and_then(|value| u32::try_from(value).ok());
            Some(Media {
                url,
                preview_url,
                kind: "image".to_string(),
                alt,
                width,
                height,
            })
        })
        .collect()
}

fn path_value<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let path = path.trim();
    if path.is_empty() {
        return Some(value);
    }
    if path.starts_with('/') {
        return value.pointer(path);
    }
    let mut current = value;
    for part in path.split('.') {
        current = if let Ok(index) = part.parse::<usize>() {
            current.get(index)?
        } else {
            current.get(part)?
        };
    }
    Some(current)
}

fn expand_template(template: &str, item: &Value) -> Option<String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after.find('}')?;
        let path = &after[..end];
        out.push_str(path_value(item, path).and_then(value_string)?.as_str());
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    (!out.is_empty()).then_some(out)
}

fn value_string(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => {
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_string())
        }
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

fn value_strings(value: &Value, separator: &str) -> Vec<String> {
    match value {
        Value::Array(items) => items.iter().filter_map(value_string).take(20).collect(),
        Value::String(value) => value
            .split(separator)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .take(20)
            .map(ToOwned::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn value_f64(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| {
        value
            .as_str()
            .and_then(|value| value.trim().parse::<f64>().ok())
    })
}

fn value_i64(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        value
            .as_str()
            .and_then(|value| value.trim().parse::<i64>().ok())
    })
}

fn value_warning(value: &Value) -> Option<String> {
    match value {
        Value::Bool(true) => Some("Sensitive content".to_string()),
        Value::String(value) => {
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_string())
        }
        _ => None,
    }
}

fn parse_date(value: &Value) -> Option<DateTime<Utc>> {
    if let Some(number) = value.as_i64() {
        let seconds = if number > 1_000_000_000_000 {
            number / 1000
        } else {
            number
        };
        return DateTime::<Utc>::from_timestamp(seconds, 0);
    }
    let raw = value.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(seconds) = raw.parse::<i64>() {
        let seconds = if seconds > 1_000_000_000_000 {
            seconds / 1000
        } else {
            seconds
        };
        return DateTime::<Utc>::from_timestamp(seconds, 0);
    }
    if let Ok(value) = DateTime::parse_from_rfc3339(raw) {
        return Some(value.with_timezone(&Utc));
    }
    if let Ok(value) = DateTime::parse_from_rfc2822(raw) {
        return Some(value.with_timezone(&Utc));
    }
    if let Ok(value) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S") {
        return Some(value.and_utc());
    }
    if let Ok(value) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S") {
        return Some(value.and_utc());
    }
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .ok()
        .and_then(|value| value.and_hms_opt(0, 0, 0))
        .map(|value| value.and_utc())
}

fn absolute_url(raw: &str, base_url: &str) -> Option<String> {
    let parsed = url::Url::parse(raw)
        .or_else(|_| url::Url::parse(base_url).and_then(|base| base.join(raw)))
        .ok()?;
    (matches!(parsed.scheme(), "http" | "https")
        && parsed.host_str().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none())
    .then(|| parsed.to_string())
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
