use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use super::{
    Adapter, AdapterError, FetchContext, FetchMode, FetchResult, ValidatedConfig, conditional_json,
    optional_text, require_text,
};
use crate::model::{Media, NormalizedItem};

const API: &str = "https://public.api.bsky.app/xrpc";
const FILTERS: &[&str] = &[
    "posts_no_replies",
    "posts_with_replies",
    "posts_and_author_threads",
    "posts_with_media",
];

pub struct BlueskyAdapter;

#[derive(Debug, Deserialize)]
struct FeedResponse {
    #[serde(default)]
    feed: Vec<FeedItem>,
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FeedItem {
    post: PostView,
}

#[derive(Debug, Deserialize)]
struct PostView {
    uri: String,
    author: Author,
    record: Record,
    #[serde(default, rename = "likeCount")]
    like_count: Option<i64>,
    #[serde(default, rename = "replyCount")]
    reply_count: Option<i64>,
    #[serde(default)]
    embed: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct Author {
    handle: String,
    #[serde(default, rename = "displayName")]
    display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Record {
    #[serde(default)]
    text: String,
    #[serde(default, rename = "createdAt")]
    created_at: Option<String>,
    #[serde(default)]
    langs: Vec<String>,
}

#[async_trait]
impl Adapter for BlueskyAdapter {
    fn kind(&self) -> &'static str {
        "bluesky"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let mode = config
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("feed")
            .to_string();
        if !matches!(mode.as_str(), "feed" | "author") {
            return Err(AdapterError::InvalidConfig(
                "bluesky mode must be feed or author".to_string(),
            ));
        }
        let filter = config
            .get("filter")
            .and_then(Value::as_str)
            .unwrap_or("posts_no_replies")
            .to_string();
        if !FILTERS.contains(&filter.as_str()) {
            return Err(AdapterError::InvalidConfig(
                "unknown bluesky author filter".to_string(),
            ));
        }

        let feed_uri = optional_text(config, "feed_uri");
        let actor = optional_text(config, "actor");
        let (name, feed_uri, actor) = if mode == "feed" {
            let feed_uri = feed_uri.ok_or_else(|| {
                AdapterError::InvalidConfig("feed_uri is required for a Bluesky feed".to_string())
            })?;
            if !feed_uri.starts_with("at://") || !feed_uri.contains("/app.bsky.feed.generator/") {
                return Err(AdapterError::InvalidConfig(
                    "feed_uri must be an at:// app.bsky.feed.generator URI".to_string(),
                ));
            }
            let name = feed_uri
                .rsplit('/')
                .next()
                .unwrap_or("custom feed")
                .to_string();
            (format!("Bluesky · {name}"), Some(feed_uri), None)
        } else {
            let actor = actor.ok_or_else(|| {
                AdapterError::InvalidConfig(
                    "actor is required for a Bluesky author feed".to_string(),
                )
            })?;
            if actor.chars().any(char::is_whitespace) {
                return Err(AdapterError::InvalidConfig(
                    "actor must be a handle or DID".to_string(),
                ));
            }
            (format!("Bluesky · {actor}"), None, Some(actor))
        };

        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("mode".to_string(), Value::String(mode));
            object.insert("filter".to_string(), Value::String(filter));
            if let Some(feed_uri) = feed_uri.as_ref() {
                object.insert("feed_uri".to_string(), Value::String(feed_uri.clone()));
            }
            if let Some(actor) = actor.as_ref() {
                object.insert("actor".to_string(), Value::String(actor.clone()));
            }
        }
        Ok(ValidatedConfig {
            config: normalized,
            host: "public.api.bsky.app".to_string(),
            name: Some(name),
            labels: vec!["social".to_string(), "bluesky".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let mode = ctx
            .config
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("feed");
        let mut url = if mode == "author" {
            let actor = require_text(ctx.config, "actor")?;
            let mut url = url::Url::parse(&format!("{API}/app.bsky.feed.getAuthorFeed"))
                .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
            url.query_pairs_mut()
                .append_pair("actor", &actor)
                .append_pair("limit", "50")
                .append_pair(
                    "filter",
                    ctx.config
                        .get("filter")
                        .and_then(Value::as_str)
                        .unwrap_or("posts_no_replies"),
                );
            url
        } else {
            let feed_uri = require_text(ctx.config, "feed_uri")?;
            let mut url = url::Url::parse(&format!("{API}/app.bsky.feed.getFeed"))
                .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
            url.query_pairs_mut()
                .append_pair("feed", &feed_uri)
                .append_pair("limit", "50");
            url
        };

        let mut warnings = Vec::new();
        if ctx.mode == FetchMode::Backfill
            && let Some(cursor) = ctx
                .backfill
                .and_then(|value| value.get("cursor"))
                .and_then(Value::as_str)
        {
            url.query_pairs_mut().append_pair("cursor", cursor);
        }

        let Some((mut payload, mut response)) =
            conditional_json::<FeedResponse>(ctx, url.as_str()).await?
        else {
            return Ok(FetchResult {
                next_cursor: None,
                not_modified: true,
                etag: ctx.etag.map(ToOwned::to_owned),
                last_modified: ctx.last_modified.map(ToOwned::to_owned),
                ..FetchResult::default()
            });
        };

        if ctx.mode == FetchMode::Backfill
            && ctx
                .backfill
                .and_then(|value| value.get("cursor"))
                .and_then(Value::as_str)
                .is_none()
        {
            if let Some(seed) = payload.cursor.clone() {
                url.query_pairs_mut().append_pair("cursor", &seed);
                let second_ctx = FetchContext {
                    client: ctx.client,
                    auth: ctx.auth,
                    limiter: ctx.limiter,
                    config: ctx.config,
                    cursor: None,
                    backfill: None,
                    oldest_external_id: None,
                    mode: FetchMode::Scheduled,
                    etag: None,
                    last_modified: None,
                    max_items: ctx.max_items,
                };
                match conditional_json::<FeedResponse>(&second_ctx, url.as_str()).await? {
                    Some((older, older_response)) => {
                        payload = older;
                        response = older_response;
                    }
                    None => warnings.push(
                        "Could not fetch older Bluesky posts right now; try again.".to_string(),
                    ),
                }
            } else {
                warnings.push(
                    "Bluesky returned no backfill cursor; refresh the source first.".to_string(),
                );
            }
        }

        let next_backfill = payload
            .cursor
            .as_ref()
            .map(|cursor| serde_json::json!({ "cursor": cursor }));
        let items = payload
            .feed
            .into_iter()
            .take(ctx.max_items)
            .filter_map(|entry| map_post(entry.post, mode))
            .collect();
        Ok(FetchResult {
            items,
            next_backfill,
            next_cursor: None,
            etag: response.etag,
            last_modified: response.last_modified,
            not_modified: false,
            warnings,
        })
    }

    fn default_interval_seconds(&self) -> u64 {
        600
    }

    fn min_interval_seconds(&self) -> u64 {
        300
    }

    fn supports_backfill(&self) -> bool {
        true
    }
}

fn map_post(post: PostView, mode: &str) -> Option<NormalizedItem> {
    let rkey = post.uri.rsplit('/').next().unwrap_or("post");
    let text = post.record.text;
    let title = text
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| line.chars().take(160).collect::<String>())
        .unwrap_or_else(|| "(untitled post)".to_string());
    let author = post
        .author
        .display_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| post.author.handle.clone());
    let published_at = post
        .record
        .created_at
        .as_deref()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|value| value.with_timezone(&Utc));
    let mut tags = hashtags(&text);
    tags.push("bluesky".to_string());
    if mode == "author" {
        tags.push("author".to_string());
    }
    let mut media = Vec::new();
    if let Some(embed) = post.embed.as_ref() {
        extract_media(embed, &mut media);
    }

    Some(NormalizedItem {
        external_id: post.uri.clone(),
        url: Some(format!(
            "https://bsky.app/profile/{}/post/{}",
            post.author.handle, rkey
        )),
        title,
        author: Some(author),
        author_url: Some(format!("https://bsky.app/profile/{}", post.author.handle)),
        published_at,
        summary_html: None,
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: Some(text),
        language: post.record.langs.first().cloned(),
        tags,
        media,
        score: post.like_count.map(|value| value as f64),
        comments_count: post.reply_count,
        dedupe_url: None,
        raw_json: serde_json::to_string(&post.uri).ok(),
    })
}

fn hashtags(text: &str) -> Vec<String> {
    text.split_whitespace()
        .filter_map(|word| {
            let clean =
                word.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '_' && ch != '#');
            clean.strip_prefix('#').filter(|tag| !tag.is_empty())
        })
        .map(ToOwned::to_owned)
        .collect()
}

fn extract_media(embed: &Value, media: &mut Vec<Media>) {
    if let Some(images) = embed.get("images").and_then(Value::as_array) {
        for image in images {
            if let Some(url) = image
                .get("thumb")
                .or_else(|| image.get("fullsize"))
                .and_then(Value::as_str)
            {
                media.push(Media {
                    url: url.to_string(),
                    preview_url: None,
                    kind: "image".to_string(),
                    alt: image
                        .get("alt")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    width: image
                        .pointer("/aspectRatio/width")
                        .and_then(Value::as_u64)
                        .map(|value| value as u32),
                    height: image
                        .pointer("/aspectRatio/height")
                        .and_then(Value::as_u64)
                        .map(|value| value as u32),
                });
            }
        }
    }
    if let Some(external) = embed.get("external")
        && let Some(url) = external.get("thumb").and_then(Value::as_str)
    {
        media.push(Media {
            url: url.to_string(),
            preview_url: None,
            kind: "image".to_string(),
            alt: external
                .get("title")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            width: None,
            height: None,
        });
    }
    if let Some(video) = embed.get("video")
        && let Some(url) = video.get("thumbnail").and_then(Value::as_str)
    {
        media.push(Media {
            url: url.to_string(),
            preview_url: None,
            kind: "image".to_string(),
            alt: video
                .get("alt")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            width: None,
            height: None,
        });
    }
    if let Some(inner) = embed.get("media") {
        extract_media(inner, media);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pipeline_mapping_matches_bluesky_post() {
        use crate::pipeline::schema::Step;

        let value = json!({
            "post": {
                "uri": "at://did:plc:abc/app.bsky.feed.post/3n4",
                "author": { "handle": "alice.bsky.social", "displayName": "Alice" },
                "record": {
                    "text": "Hello #rust\nhttps://example.com",
                    "createdAt": "2026-12-07T12:00:00Z",
                    "langs": ["en"]
                },
                "likeCount": 12,
                "replyCount": 4,
                "embed": {
                    "images": [{ "thumb": "https://cdn.example.com/a.jpg", "alt": "image", "aspectRatio": { "width": 100, "height": 50 } }]
                }
            }
        });
        let old = map_post(
            serde_json::from_value(value["post"].clone()).expect("post"),
            "author",
        )
        .expect("old maps");
        let template = crate::pipeline::templates::template("bluesky").expect("template");
        let pipeline = (template.build)(&json!({
            "mode": "author",
            "actor": "alice.bsky.social",
            "filter": "posts_no_replies"
        }))
        .expect("pipeline");
        let Step::Map(map) = &pipeline.steps[1] else {
            panic!("bluesky map");
        };
        let wrapper = json!({ "post": value["post"].clone() });
        let new = crate::pipeline::mapping::map_item(
            &wrapper,
            &map.mapping,
            "https://public.api.bsky.app",
        )
        .expect("item");
        assert_eq!(new.external_id, old.external_id);
        assert!(new.title.starts_with(&old.title));
        assert_eq!(
            new.url.as_deref(),
            Some("https://bsky.app/profile/alice.bsky.social")
        );
        assert!(
            old.url
                .as_deref()
                .is_some_and(|url| url.starts_with("https://bsky.app/profile/alice.bsky.social"))
        );
        assert_eq!(new.author, old.author);
        assert_eq!(new.published_at, old.published_at);
        assert_eq!(new.content_text, old.content_text);
        assert_eq!(new.language, old.language);
        assert_eq!(new.score, old.score);
        assert_eq!(new.comments_count, old.comments_count);
        assert_eq!(new.media.len(), old.media.len());
        assert_eq!(new.media[0].url, old.media[0].url);
    }

    #[test]
    fn maps_a_post_and_media() {
        let post = PostView {
            uri: "at://did:plc:abc/app.bsky.feed.post/3n4".to_string(),
            author: Author {
                handle: "alice.bsky.social".to_string(),
                display_name: Some("Alice".to_string()),
            },
            record: Record {
                text: "Hello #rust\nhttps://example.com".to_string(),
                created_at: Some("2026-12-07T12:00:00Z".to_string()),
                langs: vec!["en".to_string()],
            },
            like_count: Some(12),
            reply_count: Some(4),
            embed: Some(serde_json::json!({
                "images": [{"thumb": "https://cdn.example.com/a.jpg", "alt": "image", "aspectRatio": {"width": 100, "height": 50}}]
            })),
        };
        let item = map_post(post, "feed").expect("post");
        assert_eq!(item.title, "Hello #rust");
        assert_eq!(item.author.as_deref(), Some("Alice"));
        assert_eq!(item.media.len(), 1);
        assert!(item.tags.contains(&"rust".to_string()));
        assert_eq!(item.score, Some(12.0));
    }
}
