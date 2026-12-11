use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{path, template::Template};
use crate::{
    adapters::AdapterError,
    model::{Media, NormalizedItem},
};

/// Shared item mapping for the generic HTTP connector and pipeline `map`
/// steps. It is deliberately data-only: no transforms or code paths live in a
/// source config.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Mapping {
    pub items: Option<String>,
    pub id: Option<String>,
    pub id_template: Option<String>,
    pub title: Option<String>,
    pub title_template: Option<String>,
    pub title_fallbacks: Option<Vec<String>>,
    pub url: Option<String>,
    pub url_fallback: Option<String>,
    pub url_template: Option<String>,
    pub published: Option<String>,
    pub author: Option<String>,
    pub author_url: Option<String>,
    pub author_url_template: Option<String>,
    pub summary: Option<String>,
    pub content: Option<String>,
    pub content_format: Option<String>,
    pub tags: Option<String>,
    pub tags_separator: Option<String>,
    pub language: Option<String>,
    pub default_language: Option<String>,
    pub media: Option<String>,
    pub media_url: Option<String>,
    pub media_preview: Option<String>,
    pub media_alt: Option<String>,
    pub media_width: Option<String>,
    pub media_height: Option<String>,
    pub score: Option<String>,
    pub comments: Option<String>,
    pub content_warning: Option<String>,
    pub sensitive_media: Option<String>,
    pub sensitive_media_values: Option<Vec<String>>,
    pub next_url: Option<String>,
    /// Trusted per-source labels that are applied to every mapped item. This
    /// replaces the old recipe-level `static_tags` hook.
    pub static_tags: Option<Vec<String>>,
    /// Optional canonical URL path used for cross-source grouping.
    pub dedupe_url: Option<String>,
    pub dedupe_url_template: Option<String>,
}

impl Default for Mapping {
    fn default() -> Self {
        Self {
            items: None,
            id: Some("id".to_string()),
            id_template: None,
            title: Some("title".to_string()),
            title_template: None,
            title_fallbacks: None,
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
            static_tags: None,
            dedupe_url: None,
            dedupe_url_template: None,
        }
    }
}

impl Mapping {
    pub fn from_config(config: &Value) -> Result<Self, AdapterError> {
        let Some(raw) = config.get("mapping") else {
            return Ok(Self::default());
        };
        Self::from_value(raw)
    }

    pub fn from_value(raw: &Value) -> Result<Self, AdapterError> {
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
        mapping.validate()?;
        Ok(mapping)
    }

    fn validate(&self) -> Result<(), AdapterError> {
        if let Some(format) = self.content_format.as_deref()
            && !matches!(format, "auto" | "html" | "text")
        {
            return Err(AdapterError::InvalidConfig(
                "mapping.content_format must be auto, html, or text".to_string(),
            ));
        }
        for (name, path) in [
            ("items", &self.items),
            ("id", &self.id),
            ("id_template", &self.id_template),
            ("title", &self.title),
            ("title_template", &self.title_template),
            ("url", &self.url),
            ("url_fallback", &self.url_fallback),
            ("url_template", &self.url_template),
            ("published", &self.published),
            ("author", &self.author),
            ("author_url", &self.author_url),
            ("author_url_template", &self.author_url_template),
            ("summary", &self.summary),
            ("content", &self.content),
            ("tags", &self.tags),
            ("language", &self.language),
            ("media", &self.media),
            ("media_url", &self.media_url),
            ("media_preview", &self.media_preview),
            ("media_alt", &self.media_alt),
            ("media_width", &self.media_width),
            ("media_height", &self.media_height),
            ("score", &self.score),
            ("comments", &self.comments),
            ("content_warning", &self.content_warning),
            ("sensitive_media", &self.sensitive_media),
            ("next_url", &self.next_url),
            ("dedupe_url", &self.dedupe_url),
            ("dedupe_url_template", &self.dedupe_url_template),
        ] {
            if let Some(path) = path
                && path.trim().is_empty()
            {
                return Err(AdapterError::InvalidConfig(format!(
                    "mapping.{name} must not be empty"
                )));
            }
        }
        if let Some(paths) = &self.title_fallbacks
            && (paths.is_empty() || paths.iter().any(|path| path.trim().is_empty()))
        {
            return Err(AdapterError::InvalidConfig(
                "mapping.title_fallbacks must contain non-empty paths".to_string(),
            ));
        }
        if self.tags_separator.as_deref().is_some_and(str::is_empty) {
            return Err(AdapterError::InvalidConfig(
                "mapping.tags_separator must not be empty".to_string(),
            ));
        }
        if let Some(tags) = &self.static_tags {
            if tags.len() > 20 {
                return Err(AdapterError::InvalidConfig(
                    "mapping.static_tags may contain at most 20 tags".to_string(),
                ));
            }
            if tags.iter().any(|tag| tag.trim().is_empty()) {
                return Err(AdapterError::InvalidConfig(
                    "mapping.static_tags must not contain empty tags".to_string(),
                ));
            }
        }
        Ok(())
    }
}

/// Map a JSON array into normalized items. Returns the mapped items and the
/// number skipped because they had neither an id nor a URL.
pub fn map_items(
    items: &[Value],
    mapping: &Mapping,
    base_url: &str,
    max_items: usize,
) -> (Vec<NormalizedItem>, usize) {
    let mut skipped = 0;
    let mapped = items
        .iter()
        .take(max_items)
        .filter_map(|item| match map_item(item, mapping, base_url) {
            Some(item) => Some(item),
            None => {
                skipped += 1;
                None
            }
        })
        .collect();
    (mapped, skipped)
}

pub fn map_item(item: &Value, mapping: &Mapping, base_url: &str) -> Option<NormalizedItem> {
    let url = mapping
        .url_template
        .as_deref()
        .and_then(|template| expand_template(template, item))
        .or_else(|| {
            mapping
                .url
                .as_deref()
                .and_then(|path| path::resolve(item, path))
                .and_then(value_string)
        })
        .or_else(|| {
            mapping
                .url_fallback
                .as_deref()
                .and_then(|path| path::resolve(item, path))
                .and_then(value_string)
        })
        .and_then(|raw| absolute_url(&raw, base_url));
    let id = mapping
        .id_template
        .as_deref()
        .and_then(|template| expand_template(template, item))
        .or_else(|| {
            mapping
                .id
                .as_deref()
                .and_then(|path| path::resolve(item, path))
                .and_then(value_string)
        })
        .or_else(|| url.clone())?;
    let title = mapping
        .title_template
        .as_deref()
        .and_then(|template| expand_template(template, item))
        .or_else(|| {
            mapping
                .title
                .as_deref()
                .and_then(|path| path::resolve(item, path))
                .and_then(value_string)
        })
        .or_else(|| {
            mapping.title_fallbacks.as_ref().and_then(|paths| {
                paths
                    .iter()
                    .find_map(|path| path::resolve(item, path).and_then(value_string))
            })
        })
        .unwrap_or_else(|| "(untitled)".to_string());
    let published_at = mapping
        .published
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .and_then(parse_date);
    let author = mapping
        .author
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .and_then(value_string);
    let author_url = mapping
        .author_url_template
        .as_deref()
        .and_then(|template| expand_template(template, item))
        .or_else(|| {
            mapping
                .author_url
                .as_deref()
                .and_then(|path| path::resolve(item, path))
                .and_then(value_string)
        })
        .and_then(|raw| absolute_url(&raw, base_url));
    let summary = mapping
        .summary
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .and_then(value_string);
    let content = mapping
        .content
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .and_then(value_string);
    let content_format = mapping.content_format.as_deref().unwrap_or("auto");
    let (content_html, content_text) = match content {
        Some(body) if content_format == "html" => (Some(body), None),
        Some(body) if content_format == "text" => (None, Some(body)),
        Some(body) if body.contains('<') => (Some(body), None),
        Some(body) => (None, Some(body)),
        None => (None, None),
    };
    let mut tags = mapping
        .tags
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .map(|value| value_strings(value, mapping.tags_separator.as_deref().unwrap_or(",")))
        .unwrap_or_default();
    if let Some(static_tags) = &mapping.static_tags {
        for tag in static_tags {
            let tag = tag.trim();
            if !tag.is_empty()
                && !tags
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(tag))
            {
                tags.push(tag.to_string());
            }
        }
    }
    let language = mapping
        .language
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .and_then(value_string)
        .or_else(|| mapping.default_language.clone());
    let media = mapping
        .media
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .map(|value| map_media(value, mapping, base_url, item))
        .unwrap_or_default();
    let score = mapping
        .score
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .and_then(value_f64);
    let comments = mapping
        .comments
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .and_then(value_i64);
    let content_warning = mapping
        .content_warning
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .and_then(value_warning);
    let sensitive_media = mapping
        .sensitive_media
        .as_deref()
        .and_then(|path| path::resolve(item, path))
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
    let dedupe_url = mapping
        .dedupe_url_template
        .as_deref()
        .and_then(|template| expand_template(template, item))
        .or_else(|| {
            mapping
                .dedupe_url
                .as_deref()
                .and_then(|path| path::resolve(item, path))
                .and_then(value_string)
        })
        .and_then(|raw| absolute_url(&raw, base_url));
    let raw = serde_json::to_string(item)
        .ok()
        .filter(|raw| raw.len() <= 64 * 1024);
    Some(NormalizedItem {
        external_id: id,
        url,
        dedupe_url,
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
                    .and_then(|path| path::resolve(entry, path))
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
                .and_then(|path| path::resolve(context, path))
                .and_then(value_string)
                .and_then(|raw| absolute_url(&raw, base_url));
            let alt = mapping
                .media_alt
                .as_deref()
                .and_then(|path| path::resolve(context, path))
                .and_then(value_string);
            let width = mapping
                .media_width
                .as_deref()
                .and_then(|path| path::resolve(context, path))
                .and_then(value_i64)
                .and_then(|value| u32::try_from(value).ok());
            let height = mapping
                .media_height
                .as_deref()
                .and_then(|path| path::resolve(context, path))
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

pub fn value_string(value: &Value) -> Option<String> {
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

pub fn absolute_url(raw: &str, base_url: &str) -> Option<String> {
    let parsed = url::Url::parse(raw)
        .or_else(|_| url::Url::parse(base_url).and_then(|base| base.join(raw)))
        .ok()?;
    (matches!(parsed.scheme(), "http" | "https")
        && parsed.host_str().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none())
    .then(|| parsed.to_string())
}

fn expand_template(template: &str, item: &Value) -> Option<String> {
    let template = Template::parse(template).ok()?;
    let rendered = template.render_string(item).ok()?;
    let rendered = rendered.trim();
    (!rendered.is_empty()).then(|| rendered.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_apply_to_an_empty_mapping() {
        let mapping = Mapping::from_config(&json!({})).expect("mapping");
        assert_eq!(mapping.id.as_deref(), Some("id"));
        assert_eq!(mapping.title.as_deref(), Some("title"));
        assert!(mapping.static_tags.is_none());
    }

    #[test]
    fn accepts_a_mapping_stored_as_json_text() {
        let mapping = Mapping::from_config(&json!({
            "mapping": "{\"items\":\"data\",\"id\":\"uuid\"}"
        }))
        .expect("mapping");
        assert_eq!(mapping.items.as_deref(), Some("data"));
        assert_eq!(mapping.id.as_deref(), Some("uuid"));
    }

    #[test]
    fn validates_static_tags_and_new_paths() {
        let mapping = Mapping::from_value(&json!({
            "static_tags": ["news", "tech"],
            "dedupe_url": "canonical"
        }))
        .expect("mapping");
        assert_eq!(
            mapping.static_tags.as_deref(),
            Some(&["news".to_string(), "tech".to_string()][..])
        );
        assert!(Mapping::from_value(&json!({ "static_tags": ["ok", ""] })).is_err());
        assert!(Mapping::from_value(&json!({ "dedupe_url": " " })).is_err());
        assert!(Mapping::from_value(&json!({ "title_fallbacks": [""] })).is_err());
    }

    #[test]
    fn maps_id_title_fallbacks_and_dedupe_templates() {
        let mapping = Mapping::from_value(&json!({
            "id_template": "anilist:{id}",
            "title_fallbacks": ["title.english", "title.romaji"],
            "url_template": "https://anilist.co/anime/{id}",
            "dedupe_url_template": "https://myanimelist.net/anime/{idMal}"
        }))
        .expect("mapping");
        let item = map_item(
            &json!({
                "id": 7,
                "idMal": 9,
                "title": { "english": null, "romaji": "Example" }
            }),
            &mapping,
            "https://graphql.anilist.co",
        )
        .expect("item");
        assert_eq!(item.external_id, "anilist:7");
        assert_eq!(item.title, "Example");
        assert_eq!(
            item.dedupe_url.as_deref(),
            Some("https://myanimelist.net/anime/9")
        );
    }
}
