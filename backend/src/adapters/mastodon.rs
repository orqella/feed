use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use super::{
    Adapter, AdapterError, FetchContext, FetchMode, FetchResult, ValidatedConfig, conditional_json,
    normalize_instance, optional_bool, optional_text,
};
use crate::{
    http_client::HttpError,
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
    sensitive: bool,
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
struct AccountLookup {
    id: String,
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
        if !matches!(mode.as_str(), "tag" | "public" | "trends" | "author") {
            return Err(AdapterError::InvalidConfig(
                "mastodon mode must be tag, public, trends, or author".to_string(),
            ));
        }
        let tag = optional_text(config, "tag");
        if mode == "tag" && tag.is_none() {
            return Err(AdapterError::InvalidConfig(
                "a hashtag is required for a Mastodon tag feed".to_string(),
            ));
        }
        let author =
            optional_text(config, "author").map(|value| normalize_author(&instance, &value));
        if mode == "author" && author.is_none() {
            return Err(AdapterError::InvalidConfig(
                "an account is required for a Mastodon author feed".to_string(),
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
        let name = match (mode.as_str(), tag.as_deref(), author.as_deref()) {
            ("tag", Some(tag), _) => format!("Mastodon · #{tag} @ {host}"),
            ("author", _, Some(author)) => format!("Mastodon · @{author} @ {host}"),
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
            if let Some(author) = author {
                object.insert("author".to_string(), Value::String(author));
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
        let author = optional_text(ctx.config, "author");

        let author_id = if mode == "author" {
            let author = author
                .ok_or_else(|| AdapterError::InvalidConfig("an account is required".to_string()))?;
            let acct = normalize_author(instance, &author);
            let encoded = url::form_urlencoded::byte_serialize(acct.as_bytes()).collect::<String>();
            let lookup_url = format!("{instance}/api/v1/accounts/lookup?acct={encoded}");
            let (lookup, _) = ctx
                .client
                .get_json::<AccountLookup>(&lookup_url, &[])
                .await
                .map_err(|error| match error {
                    HttpError::Status { status: 404, .. } => {
                        AdapterError::InvalidConfig("Mastodon account not found".to_string())
                    }
                    HttpError::Status {
                        status: 401 | 403, ..
                    } => AdapterError::Auth(
                        "this Mastodon instance requires authentication to look up accounts"
                            .to_string(),
                    ),
                    other => AdapterError::from(other),
                })?;
            Some(lookup.id)
        } else {
            None
        };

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
            "author" => {
                let id = author_id.ok_or_else(|| {
                    AdapterError::InvalidConfig("Mastodon account was not resolved".to_string())
                })?;
                url::Url::parse(&format!("{instance}/api/v1/accounts/{id}/statuses"))
                    .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?
            }
            _ => url::Url::parse(&format!("{instance}/api/v1/timelines/public"))
                .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?,
        };
        {
            let mut pairs = url.query_pairs_mut();
            if mode == "trends" {
                pairs.append_pair("limit", "20");
            } else {
                pairs.append_pair("limit", "40");
                if mode != "author" {
                    pairs.append_pair("local", if local { "true" } else { "false" });
                } else {
                    pairs.append_pair("exclude_replies", "true");
                    pairs.append_pair("exclude_reblogs", "true");
                }
            }
            if ctx.mode == FetchMode::Backfill {
                let max_id = ctx
                    .backfill
                    .and_then(|cursor| cursor.get("max_id"))
                    .and_then(Value::as_str)
                    .or_else(|| {
                        ctx.oldest_external_id
                            .and_then(|value| value.split_once('@').map(|(id, _)| id))
                    });
                let Some(max_id) = max_id else {
                    return Ok(FetchResult {
                        warnings: vec![
                            "This source has no stored posts yet; refresh it before fetching older posts."
                                .to_string(),
                        ],
                        ..FetchResult::default()
                    });
                };
                pairs.append_pair("max_id", max_id);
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
                AdapterError::Permanent(message) if message.contains("404") => {
                    AdapterError::InvalidConfig(
                        "this instance does not expose the Mastodon timelines API; check the instance URL"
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

        let oldest = statuses.last().map(|status| status.id.clone());
        let host = url.host_str().unwrap_or("mastodon").to_string();
        let items = statuses
            .into_iter()
            .take(ctx.max_items)
            .filter(|status| status.reblog.is_none())
            .filter_map(|status| map_status(status, &host))
            .collect();

        Ok(FetchResult {
            items,
            next_backfill: oldest.map(|id| serde_json::json!({ "max_id": id })),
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

    fn supports_backfill(&self) -> bool {
        true
    }
}

fn normalize_author(instance: &str, raw: &str) -> String {
    let raw = raw.trim();
    let instance_host = url::Url::parse(instance)
        .ok()
        .and_then(|url| url.host_str().map(|host| host.to_ascii_lowercase()));
    if let Ok(url) = url::Url::parse(raw)
        && let Some(host) = url.host_str()
        && let Some(user) = url
            .path_segments()
            .and_then(|mut segments| segments.rfind(|part| !part.is_empty()))
    {
        let user = user.trim_start_matches('@');
        if !user.is_empty() {
            if instance_host.as_deref() == Some(&host.to_ascii_lowercase()) {
                return user.to_string();
            }
            return format!("{user}@{host}");
        }
    }
    if let Some((host, user)) = raw.split_once("/@") {
        let user = user.trim_matches('/');
        if !user.is_empty() {
            return format!("{user}@{host}");
        }
    }
    raw.trim_start_matches('@').to_string()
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
                    preview_url: None,
                    kind: "image".to_string(),
                    alt: attachment.description,
                    width: None,
                    height: None,
                })
        })
        .collect();
    let content_warning = if !status.spoiler_text.trim().is_empty() {
        Some(status.spoiler_text.clone())
    } else {
        None
    };
    let sensitive_media = status.sensitive;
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
        content_warning,
        sensitive_media,
        content_html: Some(status.content),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_minimal_status_and_content_warning() {
        let payload = serde_json::json!([{
            "id": "1",
            "content": "<p>Body</p>",
            "url": "https://example.social/@alice/1",
            "account": { "acct": "alice" },
            "spoiler_text": "Spoilers"
        }]);
        let statuses: Vec<Status> = serde_json::from_value(payload).expect("minimal statuses");
        let item =
            map_status(statuses.into_iter().next().unwrap(), "example.social").expect("status");
        assert_eq!(item.content_warning.as_deref(), Some("Spoilers"));
        assert_eq!(item.content_html.as_deref(), Some("<p>Body</p>"));
    }

    #[test]
    fn normalizes_author_handles_and_urls() {
        assert_eq!(
            normalize_author("https://mastodon.social", "@louistrations"),
            "louistrations"
        );
        assert_eq!(
            normalize_author("https://mastodon.social", "louistrations"),
            "louistrations"
        );
        assert_eq!(
            normalize_author(
                "https://mastodon.social",
                "https://mastodon.social/@louistrations"
            ),
            "louistrations"
        );
        assert_eq!(
            normalize_author("https://mastodon.social", "mastodon.social/@louistrations"),
            "louistrations@mastodon.social"
        );
        assert_eq!(
            normalize_author("https://mastodon.social", "louistrations@example.social"),
            "louistrations@example.social"
        );
    }

    #[test]
    fn validates_author_mode() {
        let adapter = MastodonAdapter;
        let validated = adapter
            .validate(&serde_json::json!({
                "instance": "https://mastodon.social",
                "mode": "author",
                "author": "@louistrations"
            }))
            .expect("author config");
        assert_eq!(validated.config["author"], "louistrations");
        assert_eq!(
            validated.name.as_deref(),
            Some("Mastodon · @louistrations @ mastodon.social")
        );
        assert!(
            adapter
                .validate(&serde_json::json!({
                    "instance": "https://mastodon.social",
                    "mode": "author"
                }))
                .is_err()
        );
    }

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
            sensitive: false,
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

#[cfg(test)]
mod pipeline_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pipeline_mapping_matches_mastodon_status() {
        use crate::pipeline::schema::Step;

        let value = json!({
            "id": "117764999349143497",
            "created_at": "2026-12-11T01:08:04.015Z",
            "content": "<p>Hello #rust</p>",
            "url": "https://mastodon.social/@alice/117764999349143497",
            "uri": "https://mastodon.social/users/alice/statuses/117764999349143497",
            "account": {
                "display_name": "Alice",
                "acct": "alice",
                "url": "https://mastodon.social/@alice"
            },
            "tags": [{ "name": "rust" }],
            "media_attachments": [{
                "url": "https://files.example/a.jpg",
                "preview_url": "https://files.example/a-small.jpg",
                "description": "image"
            }],
            "spoiler_text": "",
            "sensitive": false,
            "favourites_count": 12,
            "reblogs_count": 3,
            "replies_count": 4,
            "language": "en",
            "reblog": null
        });
        let old = map_status(
            serde_json::from_value(value.clone()).expect("status"),
            "mastodon.social",
        )
        .expect("old maps");
        let template = crate::pipeline::templates::template("mastodon").expect("template");
        let pipeline = (template.build)(&json!({
            "instance": "https://mastodon.social",
            "mode": "tag",
            "tag": "rust"
        }))
        .expect("pipeline");
        let Step::Filter(filter) = &pipeline.steps[1] else {
            panic!("mastodon filter");
        };
        let Step::Map(map) = pipeline.steps.last().expect("map") else {
            panic!("mastodon map");
        };
        let filtered = crate::pipeline::filter::filter(&[value], &filter.conditions, filter.mode);
        let new = crate::pipeline::mapping::map_item(
            filtered.first().expect("filtered"),
            &map.mapping,
            "https://mastodon.social",
        )
        .expect("new maps");
        assert_eq!(new.external_id, old.external_id);
        assert_eq!(new.url, old.url);
        assert_eq!(new.author, old.author);
        assert_eq!(new.author_url, old.author_url);
        assert_eq!(new.published_at, old.published_at);
        assert_eq!(new.content_html, old.content_html);
        assert_eq!(new.content_warning, old.content_warning);
        assert_eq!(new.sensitive_media, old.sensitive_media);
        assert_eq!(new.language, old.language);
        assert_eq!(new.score, old.score);
        assert_eq!(new.comments_count, old.comments_count);
        assert_eq!(new.media.len(), old.media.len());
        assert_eq!(new.media[0].url, old.media[0].url);
    }
}
