use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    filter::{self, Condition, FilterMode},
    path,
    template::Template,
};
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
    pub url_fallback_template: Option<String>,
    pub url_template: Option<String>,
    pub published: Option<String>,
    pub author: Option<String>,
    pub author_fallbacks: Option<Vec<String>>,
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
    pub score_fallbacks: Option<Vec<String>>,
    pub comments: Option<String>,
    pub comments_fallbacks: Option<Vec<String>>,
    pub content_warning: Option<String>,
    pub sensitive_media: Option<String>,
    pub sensitive_media_values: Option<Vec<String>>,
    pub media_filter: Option<MediaFilter>,
    pub language_detect: Option<LanguageDetect>,
    pub next_url: Option<String>,
    /// Trusted per-source labels that are applied to every mapped item. This
    /// replaces the old recipe-level `static_tags` hook.
    pub static_tags: Option<Vec<String>>,
    pub tags_extra: Option<Vec<String>>,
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
            url_fallback_template: None,
            url_template: None,
            published: Some("published_at".to_string()),
            author: Some("author".to_string()),
            author_fallbacks: None,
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
            score_fallbacks: None,
            comments: Some("comments".to_string()),
            comments_fallbacks: None,
            content_warning: Some("content_warning".to_string()),
            sensitive_media: None,
            sensitive_media_values: None,
            media_filter: None,
            language_detect: None,
            next_url: None,
            static_tags: None,
            tags_extra: None,
            dedupe_url: None,
            dedupe_url_template: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaFilter {
    #[serde(default = "default_media_limit")]
    pub max_items: usize,
    #[serde(default, rename = "where")]
    pub conditions: Vec<Condition>,
    #[serde(default)]
    pub mode: FilterMode,
    /// Record an item as sensitive when any media entry matches
    /// `sensitive_where`.
    #[serde(default)]
    pub sensitive: bool,
    #[serde(default, rename = "sensitive_where")]
    pub sensitive_conditions: Vec<Condition>,
    #[serde(default)]
    pub sensitive_mode: FilterMode,
}

impl Default for MediaFilter {
    fn default() -> Self {
        Self {
            max_items: default_media_limit(),
            conditions: Vec::new(),
            mode: FilterMode::All,
            sensitive: false,
            sensitive_conditions: Vec::new(),
            sensitive_mode: FilterMode::All,
        }
    }
}

fn default_media_limit() -> usize {
    8
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LanguageDetect {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub strip_html: bool,
    #[serde(default)]
    pub reliable_only: bool,
    /// Drop the item when the detected language is not in this list.
    #[serde(default)]
    pub allowed: Vec<String>,
    /// Only write the detected language when it is in this list. Empty writes
    /// every reliable detection.
    #[serde(default)]
    pub set: Vec<String>,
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
            ("url_fallback_template", &self.url_fallback_template),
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
        for (name, paths) in [
            ("score_fallbacks", &self.score_fallbacks),
            ("comments_fallbacks", &self.comments_fallbacks),
            ("author_fallbacks", &self.author_fallbacks),
            ("tags_extra", &self.tags_extra),
        ] {
            if let Some(paths) = paths
                && paths.iter().any(|path| path.trim().is_empty())
            {
                return Err(AdapterError::InvalidConfig(format!(
                    "mapping.{name} must contain non-empty paths"
                )));
            }
        }
        if let Some(filter) = &self.media_filter {
            if filter.max_items == 0 || filter.max_items > 8 {
                return Err(AdapterError::InvalidConfig(
                    "mapping.media_filter.max_items must be between 1 and 8".to_string(),
                ));
            }
            if !filter.conditions.is_empty() {
                filter::validate_conditions(&filter.conditions, filter.mode)
                    .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
            }
            if !filter.sensitive_conditions.is_empty() {
                filter::validate_conditions(&filter.sensitive_conditions, filter.sensitive_mode)
                    .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
            }
        }
        if let Some(detect) = &self.language_detect {
            if detect.paths.is_empty() || detect.paths.iter().any(|path| path.trim().is_empty()) {
                return Err(AdapterError::InvalidConfig(
                    "mapping.language_detect.paths must contain non-empty paths".to_string(),
                ));
            }
            if detect
                .allowed
                .iter()
                .chain(detect.set.iter())
                .any(|code| code.trim().is_empty())
            {
                return Err(AdapterError::InvalidConfig(
                    "mapping.language_detect codes must not be empty".to_string(),
                ));
            }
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
        .or_else(|| {
            mapping
                .url_fallback_template
                .as_deref()
                .and_then(|template| expand_template(template, item))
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
        .and_then(value_string)
        .or_else(|| {
            mapping.author_fallbacks.as_deref().and_then(|paths| {
                paths
                    .iter()
                    .find_map(|path| path::resolve(item, path).and_then(value_string))
            })
        });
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
    if let Some(paths) = &mapping.tags_extra {
        for path in paths {
            let Some(value) = path::resolve(item, path) else {
                continue;
            };
            for tag in value_strings(value, mapping.tags_separator.as_deref().unwrap_or(",")) {
                if !tags
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&tag))
                {
                    tags.push(tag);
                }
            }
        }
    }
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
    let detected_language = mapping
        .language_detect
        .as_ref()
        .and_then(|spec| detect_language(item, spec));
    if let Some(spec) = &mapping.language_detect
        && !spec.allowed.is_empty()
        && !detected_language
            .as_ref()
            .is_some_and(|code| spec.allowed.iter().any(|allowed| allowed == code))
    {
        return None;
    }
    let language = mapping
        .language
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .and_then(value_string)
        .or_else(|| {
            let code = detected_language?;
            let spec = mapping.language_detect.as_ref()?;
            (spec.set.is_empty() || spec.set.iter().any(|allowed| allowed == &code)).then_some(code)
        })
        .or_else(|| mapping.default_language.clone());
    let (media, sensitive_from_media) = mapping
        .media
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .map(|value| map_media(value, mapping, base_url, item))
        .unwrap_or_default();
    let score = mapping
        .score
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .and_then(value_f64)
        .or_else(|| {
            mapping
                .score_fallbacks
                .as_deref()
                .and_then(|paths| first_path_f64(item, paths))
        });
    let comments = mapping
        .comments
        .as_deref()
        .and_then(|path| path::resolve(item, path))
        .and_then(value_i64)
        .or_else(|| {
            mapping
                .comments_fallbacks
                .as_deref()
                .and_then(|paths| first_path_i64(item, paths))
        });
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
    let sensitive_media = sensitive_media || sensitive_from_media;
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

fn map_media(value: &Value, mapping: &Mapping, base_url: &str, item: &Value) -> (Vec<Media>, bool) {
    let entries: Vec<&Value> = match value {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let filter = mapping.media_filter.as_ref();
    let sensitive = filter.is_some_and(|filter| {
        filter.sensitive
            && !filter.sensitive_conditions.is_empty()
            && entries.iter().any(|entry| {
                filter::matches(entry, &filter.sensitive_conditions, filter.sensitive_mode)
            })
    });
    let max_items = filter.map_or(8, |filter| filter.max_items);
    let media = entries
        .into_iter()
        .filter(|entry| {
            filter.is_none_or(|filter| {
                filter.conditions.is_empty()
                    || filter::matches(entry, &filter.conditions, filter.mode)
            })
        })
        .take(max_items)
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
        .collect();
    (media, sensitive)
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

fn first_path_f64(item: &Value, paths: &[String]) -> Option<f64> {
    paths
        .iter()
        .find_map(|path| path::resolve(item, path).and_then(value_f64))
}

fn first_path_i64(item: &Value, paths: &[String]) -> Option<i64> {
    paths
        .iter()
        .find_map(|path| path::resolve(item, path).and_then(value_i64))
}

fn detect_language(item: &Value, spec: &LanguageDetect) -> Option<String> {
    let text = spec
        .paths
        .iter()
        .filter_map(|path| path::resolve(item, path).and_then(value_string))
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        return None;
    }
    let text = if spec.strip_html {
        crate::normalize::html_to_text(&text)
    } else {
        text
    };
    let info = whatlang::detect(&text)?;
    if spec.reliable_only && !info.is_reliable() {
        return None;
    }
    Some(language_code(info.lang()))
}

fn language_code(language: whatlang::Lang) -> String {
    match language {
        whatlang::Lang::Eng => "en",
        whatlang::Lang::Rus => "ru",
        whatlang::Lang::Deu => "de",
        whatlang::Lang::Fra => "fr",
        whatlang::Lang::Spa => "es",
        whatlang::Lang::Jpn => "ja",
        whatlang::Lang::Cmn => "zh",
        whatlang::Lang::Por => "pt",
        whatlang::Lang::Ita => "it",
        whatlang::Lang::Kor => "ko",
        whatlang::Lang::Nld => "nl",
        whatlang::Lang::Pol => "pl",
        whatlang::Lang::Tur => "tr",
        whatlang::Lang::Ukr => "uk",
        other => other.code(),
    }
    .to_string()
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
