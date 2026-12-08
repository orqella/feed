use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use super::{Adapter, AdapterError, FetchContext, FetchResult, ValidatedConfig, optional_text};
use crate::model::NormalizedItem;

pub struct LobstersAdapter;

#[derive(Debug, Deserialize)]
struct Story {
    short_id: String,
    created_at: String,
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    score: Option<i64>,
    #[serde(default)]
    comment_count: Option<i64>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    description_plain: String,
    #[serde(default)]
    submitter_user: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    short_id_url: String,
}

#[async_trait]
impl Adapter for LobstersAdapter {
    fn kind(&self) -> &'static str {
        "lobsters"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let feed = config
            .get("feed")
            .and_then(Value::as_str)
            .unwrap_or("hottest");
        if !matches!(feed, "hottest" | "newest") {
            return Err(AdapterError::InvalidConfig(
                "lobsters feed must be hottest or newest".to_string(),
            ));
        }
        let tag = optional_text(config, "tag");
        if let Some(tag) = tag.as_deref()
            && !tag
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        {
            return Err(AdapterError::InvalidConfig(
                "lobsters tag contains unsupported characters".to_string(),
            ));
        }
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("feed".to_string(), Value::String(feed.to_string()));
            if let Some(tag) = tag.as_ref() {
                object.insert("tag".to_string(), Value::String(tag.clone()));
            }
        }
        Ok(ValidatedConfig {
            config: normalized,
            host: "lobste.rs".to_string(),
            name: Some(match tag.as_deref() {
                Some(tag) => format!("Lobsters · {tag}"),
                None => format!("Lobsters · {feed}"),
            }),
            labels: vec!["news".to_string(), "tech".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let feed = ctx
            .config
            .get("feed")
            .and_then(Value::as_str)
            .unwrap_or("hottest");
        let tag = ctx
            .config
            .get("tag")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty());
        let url = match tag {
            Some(tag) => format!("https://lobste.rs/t/{tag}.json"),
            None => format!("https://lobste.rs/{feed}.json"),
        };

        let mut headers = Vec::new();
        if let Some(etag) = ctx.etag {
            headers.push(("If-None-Match", etag));
        }
        if let Some(last_modified) = ctx.last_modified {
            headers.push(("If-Modified-Since", last_modified));
        }

        let response = ctx.client.get(&url, &headers, 10 * 1024 * 1024).await?;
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

        let stories: Vec<Story> = serde_json::from_slice(&response.body)
            .map_err(|error| AdapterError::Parse(error.to_string()))?;
        let items = stories
            .into_iter()
            .take(ctx.max_items)
            .map(map_story)
            .collect();

        Ok(FetchResult {
            items,
            next_backfill: None,
            next_cursor: None,
            etag: response.etag,
            last_modified: response.last_modified,
            not_modified: false,
            warnings: Vec::new(),
        })
    }

    fn default_interval_seconds(&self) -> u64 {
        600
    }

    fn min_interval_seconds(&self) -> u64 {
        300
    }
}

fn map_story(story: Story) -> NormalizedItem {
    let published_at = DateTime::parse_from_rfc3339(&story.created_at)
        .ok()
        .map(|value| value.with_timezone(&Utc));
    let url = if story.url.trim().is_empty() {
        non_empty(&story.short_id_url)
    } else {
        non_empty(&story.url)
    };
    NormalizedItem {
        external_id: story.short_id,
        url,
        title: story.title,
        author: non_empty(&story.submitter_user),
        author_url: non_empty(&story.submitter_user)
            .map(|author| format!("https://lobste.rs/~{author}")),
        published_at,
        summary_html: non_empty(&story.description),
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: non_empty(&story.description_plain),
        language: Some("en".to_string()),
        tags: story.tags,
        media: Vec::new(),
        score: story.score.map(|value| value as f64),
        comments_count: story.comment_count,
        dedupe_url: None,
        raw_json: None,
    }
}

fn non_empty(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_a_story() {
        let story = Story {
            short_id: "abc123".to_string(),
            created_at: "2026-12-07T12:00:00-06:00".to_string(),
            title: "A Lobsters story".to_string(),
            url: "https://example.com/story".to_string(),
            score: Some(11),
            comment_count: Some(4),
            description: "<p>Summary</p>".to_string(),
            description_plain: "Summary".to_string(),
            submitter_user: "alice".to_string(),
            tags: vec!["rust".to_string()],
            short_id_url: "https://lobste.rs/s/abc123".to_string(),
        };
        let mapped = map_story(story);
        assert_eq!(mapped.external_id, "abc123");
        assert_eq!(mapped.title, "A Lobsters story");
        assert_eq!(mapped.author.as_deref(), Some("alice"));
        assert_eq!(mapped.score, Some(11.0));
        assert_eq!(mapped.tags, vec!["rust"]);
        assert!(mapped.published_at.is_some());
    }
}
