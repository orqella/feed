use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::adapters::AdapterError;

/// Shared item mapping for the generic HTTP connector and pipeline `map`
/// steps. It is deliberately data-only: no transforms or code paths live in a
/// source config.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Mapping {
    pub items: Option<String>,
    pub id: Option<String>,
    pub title: Option<String>,
    pub title_template: Option<String>,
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
            static_tags: None,
            dedupe_url: None,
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
        ] {
            if let Some(path) = path
                && path.trim().is_empty()
            {
                return Err(AdapterError::InvalidConfig(format!(
                    "mapping.{name} must not be empty"
                )));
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
    }
}
