// Phase 1 lands the primitives before the runner and UI consume them. They are
// exercised by unit tests now and wired in during the next phases.
#![allow(dead_code)]

pub mod budget;
pub mod editor;
pub mod filter;
pub mod mapping;
pub mod migrate;
pub mod migration;
pub mod path;
pub mod runner;
pub mod schema;
pub mod template;
pub mod templates;
pub mod transform;

/// Errors raised by pipeline primitives before they are converted into an
/// adapter error. Keeping this separate keeps path/template/filter code
/// independent of the source registry.
#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    #[error("invalid pipeline: {0}")]
    Invalid(String),
    #[error("invalid template: {0}")]
    Template(String),
    #[error("invalid path: {0}")]
    Path(String),
    #[error("invalid filter: {0}")]
    Filter(String),
    #[error("invalid transform: {0}")]
    Transform(String),
}

/// Metadata used by the source row when a pipeline source is created or
/// updated. Legacy source kinds store `template = None` and `article`.
pub fn source_metadata(config: &serde_json::Value) -> (Option<String>, &'static str) {
    let template = config
        .get("template")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    let explicit_mode = config
        .get("content_mode")
        .and_then(serde_json::Value::as_str);
    let pipeline_mode = config
        .get("pipeline")
        .and_then(|value| {
            if let Some(text) = value.as_str() {
                serde_json::from_str::<serde_json::Value>(text).ok()
            } else {
                Some(value.clone())
            }
        })
        .and_then(|value| serde_json::from_value::<schema::Pipeline>(value).ok())
        .map(|pipeline| match pipeline.output.content_mode {
            schema::ContentMode::Media => "media",
            schema::ContentMode::Article => "article",
        });
    let content_mode = match explicit_mode.or(pipeline_mode) {
        Some("media") => "media",
        _ => "article",
    };
    (template, content_mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pipeline(mode: &str) -> serde_json::Value {
        json!({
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
            "output": { "content_mode": mode }
        })
    }

    #[test]
    fn source_metadata_uses_template_and_pipeline_mode() {
        let config = json!({ "pipeline": pipeline("media"), "template": "video" });
        assert_eq!(
            source_metadata(&config),
            (Some("video".to_string()), "media")
        );

        let explicit = json!({
            "pipeline": pipeline("media"),
            "template": "video",
            "content_mode": "article"
        });
        assert_eq!(
            source_metadata(&explicit),
            (Some("video".to_string()), "article")
        );
    }

    #[test]
    fn legacy_configs_default_to_article_without_a_template() {
        assert_eq!(
            source_metadata(&json!({ "url": "https://example.com" })),
            (None, "article")
        );
    }
}
