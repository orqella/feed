use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use super::{
    Adapter, AdapterError, FetchContext, FetchResult, ValidatedConfig, conditional_json,
    normalize_instance, optional_bool, optional_text,
};
use crate::{
    model::{Media, NormalizedItem},
    normalize::html_to_text,
};

pub struct MastodonAdapter;

#[derive(Debug, Deserialize)]
struct Status {
    id: String,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    content: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    uri: Option<String>,
    account: Account,
    #[serde(default)]
    tags: Vec<Tag>,
    #[serde(default)]
    media_attachments: Vec<Attachment>,
    #[serde(default)]
    spoiler_text: String,
    #[serde(default)]
    favourites_count: Option<i64>,
    #[serde(default)]
    reblogs_count: Option<i64>,
    #[serde(default)]
    replies_count: Option<i64>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    reblog: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct Account {
    #[serde(default)]
    display_name: Option<String>,
    acct: String,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Tag {
    name: String,
}

#[derive(Debug, Deserialize)]
struct Attachment {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    preview_url: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[async_trait]
impl Adapter for MastodonAdapter {
    fn kind(&self) -> &'static str {
        "mastodon"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let instance = normalize_instance(
            config
                .get("instance")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )?;
        let host = url::Url::parse(&instance)
            .ok()
            .and_then(|url| url.host_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| "mastodon".to_string());
        let mode = config
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("tag")
            .to_string();
        if !matches!(mode.as_str(), "tag" | "public" | "trends") {
            return Err(AdapterError::InvalidConfig(
                "mastodon mode must be tag, public, or trends".to_string(),
            ));
        }
        let tag = optional_text(config, "tag");
        if mode == "tag" && tag.is_none() {
            return Err(AdapterError::InvalidConfig(
                "a hashtag is required for a Mastodon tag feed".to_string(),
            ));
        }
        if let Some(tag) = tag.as_deref()
            && !tag.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
        {
            return Err(AdapterError::InvalidConfig(
                "mastodon hashtag contains unsupported characters".to_string(),
            ));
        }
        let local = optional_bool(config, "local", true);
        let name = match (mode.as_str(), tag.as_deref()) {
            ("tag", Some(tag)) => format!("Mastodon · #{tag} @ {host}"),
            _ => format!("Mastodon · {mode} @ {host}"),
        };
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("instance".to_string(), Value::String(instance));
            object.insert("mode".to_string(), Value::String(mode));
            object.insert("local".to_string(), Value::Bool(local));
            if let Some(tag) = tag {
                object.insert("tag".to_string(), Value::String(tag));
            }
        }
        Ok(ValidatedConfig {
            config: normalized,
            host,
            name: Some(name),
            labels: vec!["social".to_string(), "mastodon".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let instance = ctx
            .config
            .get("instance")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::InvalidConfig("instance is required".to_string()))?;
        let mode = ctx
            .config
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("tag");
        let local = optional_bool(ctx.config, "local", true);
        let tag = optional_text(ctx.config, "tag");

        let mut url = match mode {
            "tag" => {
                let tag = tag.ok_or_else(|| {
                    AdapterError::InvalidConfig("a hashtag is required".to_string())
                })?;
                url::Url::parse(&format!("{instance}/api/v1/timelines/tag/{tag}"))
                    .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?
            }
            "trends" => url::Url::parse(&format!("{instance}/api/v1/trends/statuses"))
                .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?,
            _ => url::Url::parse(&format!("{instance}/api/v1/timelines/public"))
                .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?,
        };
        {
            let mut pairs = url.query_pairs_mut();
            if mode == "trends" {
                pairs.append_pair("limit", "20");
            } else {
                pairs.append_pair("limit", "40");
                pairs.append_pair("local", if local { "true" } else { "false" });
            }
        }

        let statuses = conditional_json::<Vec<Status>>(ctx, url.as_str())
            .await
            .map_err(|error| match error {
                AdapterError::Permanent(message) if message.contains("422") => {
                    AdapterError::Auth(
                        "this instance requires authentication for that timeline; use a hashtag feed or another instance"
                            .to_string(),
                    )
                }
                other => other,
            })?;
        let Some((statuses, response)) = statuses else {
            return Ok(FetchResult {
                next_cursor: None,
                not_modified: true,
                etag: ctx.etag.map(ToOwned::to_owned),
                last_modified: ctx.last_modified.map(ToOwned::to_owned),
                ..FetchResult::default()
            });
        };

        let host = url.host_str().unwrap_or("mastodon").to_string();
        let items = statuses
            .into_iter()
            .take(ctx.max_items)
            .filter(|status| status.reblog.is_none())
            .filter_map(|status| map_status(status, &host))
            .collect();

        Ok(FetchResult {
            items,
            next_cursor: None,
            etag: response.etag,
            last_modified: response.last_modified,
            not_modified: false,
            warnings: Vec::new(),
        })
    }

    fn default_interval_seconds(&self) -> u64 {
        900
    }

    fn min_interval_seconds(&self) -> u64 {
        300
    }
}

fn map_status(status: Status, host: &str) -> Option<NormalizedItem> {
    let text = html_to_text(&status.content);
    let title = if !status.spoiler_text.trim().is_empty() {
        status.spoiler_text.clone()
    } else {
        text.lines()
            .next()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .unwrap_or("(untitled post)")
            .chars()
            .take(160)
            .collect()
    };
    let url = status.url.clone().or(status.uri.clone())?;
    let published_at = status
        .created_at
        .as_deref()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|value| value.with_timezone(&Utc));
    let mut tags: Vec<String> = status.tags.into_iter().map(|tag| tag.name).collect();
    tags.push("mastodon".to_string());
    let media = status
        .media_attachments
        .into_iter()
        .filter_map(|attachment| {
            attachment
                .preview_url
                .as_ref()
                .or(attachment.url.as_ref())
                .map(|url| Media {
                    url: url.clone(),
                    kind: "image".to_string(),
                    alt: attachment.description,
                    width: None,
                    height: None,
                })
        })
        .collect();
    let content_html = if status.spoiler_text.trim().is_empty() {
        status.content
    } else {
        format!(
            "<p><strong>Content warning: {}</strong></p>{}",
            escape(&status.spoiler_text),
            status.content
        )
    };
    let author = status
        .account
        .display_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| status.account.acct.clone());

    Some(NormalizedItem {
        external_id: format!("{}@{host}", status.id),
        url: Some(url),
        title,
        author: Some(author),
        author_url: status.account.url,
        published_at,
        summary_html: None,
        content_html: Some(content_html),
        content_text: Some(text),
        language: status.language,
        tags,
        media,
        score: status.favourites_count.map(|value| value as f64),
        comments_count: status.replies_count,
        dedupe_url: None,
        raw_json: status
            .reblogs_count
            .map(|value| serde_json::json!({ "reblogs": value }).to_string()),
    })
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_a_status() {
        let status = Status {
            id: "123".to_string(),
            created_at: Some("2026-12-07T12:00:00Z".to_string()),
            content: "<p>Hello <strong>world</strong></p>".to_string(),
            url: Some("https://mastodon.social/@alice/123".to_string()),
            uri: None,
            account: Account {
                display_name: Some("Alice".to_string()),
                acct: "alice".to_string(),
                url: Some("https://mastodon.social/@alice".to_string()),
            },
            tags: vec![Tag {
                name: "rust".to_string(),
            }],
            media_attachments: vec![Attachment {
                url: Some("https://mastodon.social/media/1.jpg".to_string()),
                preview_url: Some("https://mastodon.social/media/1-small.jpg".to_string()),
                description: Some("A photo".to_string()),
            }],
            spoiler_text: String::new(),
            favourites_count: Some(5),
            reblogs_count: Some(2),
            replies_count: Some(1),
            language: Some("en".to_string()),
            reblog: None,
        };
        let item = map_status(status, "mastodon.social").expect("status");
        assert_eq!(item.title, "Hello world");
        assert_eq!(item.author.as_deref(), Some("Alice"));
        assert_eq!(item.media.len(), 1);
        assert!(item.tags.contains(&"rust".to_string()));
    }
}
