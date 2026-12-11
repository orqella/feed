use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use super::{
    Adapter, AdapterError, FetchContext, FetchMode, FetchResult, ValidatedConfig, conditional_json,
    normalize_instance, optional_bool, optional_text,
};
use crate::model::{Media, NormalizedItem};

const SORTS: &[&str] = &["Hot", "New", "TopDay", "TopWeek", "Active"];

pub struct LemmyAdapter;

#[derive(Debug, Deserialize)]
struct Response {
    #[serde(default)]
    posts: Vec<PostView>,
}

#[derive(Debug, Deserialize)]
struct PostView {
    post: Post,
    creator: Creator,
    community: Community,
    counts: Counts,
    #[serde(default)]
    image_details: Option<ImageDetails>,
}

#[derive(Debug, Deserialize)]
struct Post {
    id: i64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published: Option<String>,
    #[serde(default)]
    nsfw: bool,
    #[serde(default)]
    deleted: bool,
    #[serde(default)]
    removed: bool,
    #[serde(default)]
    thumbnail_url: Option<String>,
    #[serde(default)]
    alt_text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Creator {
    #[serde(default)]
    name: String,
    #[serde(default)]
    actor_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Community {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct Counts {
    #[serde(default)]
    score: i64,
    #[serde(default)]
    comments: i64,
}

#[derive(Debug, Deserialize)]
struct ImageDetails {
    #[serde(default)]
    link: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
}

#[async_trait]
impl Adapter for LemmyAdapter {
    fn kind(&self) -> &'static str {
        "lemmy"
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
            .unwrap_or_else(|| "lemmy".to_string());
        let community = optional_text(config, "community");
        if let Some(community) = community.as_deref()
            && !community
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.'))
        {
            return Err(AdapterError::InvalidConfig(
                "lemmy community contains unsupported characters".to_string(),
            ));
        }
        let sort = config
            .get("sort")
            .and_then(Value::as_str)
            .unwrap_or("Hot")
            .to_string();
        if !SORTS.contains(&sort.as_str()) {
            return Err(AdapterError::InvalidConfig(
                "unknown lemmy sort".to_string(),
            ));
        }
        let include_nsfw = optional_bool(config, "include_nsfw", false);
        let name = match community.as_deref() {
            Some(community) => format!("Lemmy · {community}@{host}"),
            None => format!("Lemmy · {host}"),
        };
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("instance".to_string(), Value::String(instance));
            object.insert("sort".to_string(), Value::String(sort));
            object.insert("include_nsfw".to_string(), Value::Bool(include_nsfw));
            if let Some(community) = community {
                object.insert("community".to_string(), Value::String(community));
            }
        }
        Ok(ValidatedConfig {
            config: normalized,
            host,
            name: Some(name),
            labels: vec!["social".to_string(), "fediverse".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let instance = ctx
            .config
            .get("instance")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::InvalidConfig("instance is required".to_string()))?;
        let community = optional_text(ctx.config, "community");
        let sort = ctx
            .config
            .get("sort")
            .and_then(Value::as_str)
            .unwrap_or("Hot");
        let include_nsfw = optional_bool(ctx.config, "include_nsfw", false);
        let mut page = 1u64;
        if ctx.mode == FetchMode::Backfill {
            page = ctx
                .backfill
                .and_then(|cursor| cursor.get("page"))
                .and_then(Value::as_u64)
                .map(|previous| previous.saturating_add(1))
                .unwrap_or(2);
        }
        let mut url = url::Url::parse(&format!("{instance}/api/v3/post/list"))
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("type_", "All")
                .append_pair("sort", sort)
                .append_pair("limit", "50")
                .append_pair("page", &page.to_string());
            if include_nsfw {
                pairs.append_pair("show_nsfw", "true");
            }
            if let Some(community) = community {
                pairs.append_pair("community_name", &community);
            }
        }

        let response = conditional_json::<Response>(ctx, url.as_str())
            .await
            .map_err(|error| match error {
                AdapterError::Permanent(message) if message.contains("404") => {
                    AdapterError::InvalidConfig(
                        "this instance does not expose the Lemmy API v3 at /api/v3/post/list; check the instance URL"
                            .to_string(),
                    )
                }
                other => other,
            })?;
        let Some((payload, response)) = response else {
            return Ok(FetchResult {
                next_cursor: None,
                not_modified: true,
                etag: ctx.etag.map(ToOwned::to_owned),
                last_modified: ctx.last_modified.map(ToOwned::to_owned),
                ..FetchResult::default()
            });
        };

        let items = payload
            .posts
            .into_iter()
            .take(ctx.max_items)
            .filter(|view| !view.post.deleted && !view.post.removed)
            .filter(|view| include_nsfw || !view.post.nsfw)
            .filter_map(|view| map_post(view, instance))
            .collect();

        Ok(FetchResult {
            items,
            next_backfill: Some(serde_json::json!({ "page": page })),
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

fn map_post(view: PostView, instance: &str) -> Option<NormalizedItem> {
    let post = view.post;
    let title = if post.name.trim().is_empty() {
        "(untitled post)".to_string()
    } else {
        post.name.clone()
    };
    let url = post
        .url
        .clone()
        .or_else(|| Some(format!("{instance}/post/{}", post.id)));
    let published_at = post
        .published
        .as_deref()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|value| value.with_timezone(&Utc));
    let mut tags = vec!["lemmy".to_string()];
    if !view.community.name.is_empty() {
        tags.push(view.community.name.clone());
    }
    let mut media = Vec::new();
    if let Some(thumbnail) = post.thumbnail_url.as_deref() {
        media.push(Media {
            url: thumbnail.to_string(),
            preview_url: None,
            kind: "image".to_string(),
            alt: post.alt_text.clone(),
            width: None,
            height: None,
        });
    }
    if let Some(image) = view.image_details.as_ref()
        && let Some(link) = image.link.as_deref()
    {
        media.push(Media {
            url: link.to_string(),
            preview_url: None,
            kind: "image".to_string(),
            alt: post.alt_text.clone(),
            width: image.width,
            height: image.height,
        });
    }
    Some(NormalizedItem {
        external_id: format!("{}@{instance}", post.id),
        url,
        title,
        author: non_empty(&view.creator.name),
        author_url: view.creator.actor_id,
        published_at,
        summary_html: None,
        content_warning: None,
        sensitive_media: post.nsfw,
        content_html: None,
        content_text: post.body,
        language: None,
        tags,
        media,
        score: Some(view.counts.score as f64),
        comments_count: Some(view.counts.comments),
        dedupe_url: None,
        raw_json: None,
    })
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
    fn parses_a_minimal_payload() {
        let payload = serde_json::json!({
            "posts": [{
                "post": { "id": 1, "name": "Minimal" },
                "creator": { "name": "alice" },
                "community": { "name": "technology" },
                "counts": { "score": 0, "comments": 0 }
            }]
        });
        let response: Response = serde_json::from_value(payload).expect("minimal response");
        assert_eq!(response.posts.len(), 1);
        assert_eq!(response.posts[0].post.name, "Minimal");
    }

    #[test]
    fn maps_a_post() {
        let view = PostView {
            post: Post {
                id: 1,
                name: "A post".to_string(),
                url: Some("https://example.com/story".to_string()),
                body: Some("**hello**".to_string()),
                published: Some("2026-12-07T12:00:00Z".to_string()),
                nsfw: false,
                deleted: false,
                removed: false,
                thumbnail_url: Some("https://example.com/a.jpg".to_string()),
                alt_text: Some("alt".to_string()),
            },
            creator: Creator {
                name: "alice".to_string(),
                actor_id: Some("https://lemmy.world/u/alice".to_string()),
            },
            community: Community {
                name: "technology".to_string(),
            },
            counts: Counts {
                score: 12,
                comments: 4,
            },
            image_details: None,
        };
        let item = map_post(view, "https://lemmy.world").expect("post");
        assert_eq!(item.title, "A post");
        assert_eq!(item.author.as_deref(), Some("alice"));
        assert!(item.tags.contains(&"technology".to_string()));
        assert_eq!(item.media.len(), 1);
        assert_eq!(item.score, Some(12.0));
    }
}

#[cfg(test)]
mod pipeline_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pipeline_mapping_matches_lemmy_post() {
        use crate::pipeline::schema::Step;

        let value = json!({
            "post": {
                "id": 1,
                "name": "A post",
                "url": "https://example.com/story",
                "body": "**hello**",
                "published": "2026-12-07T12:00:00Z",
                "nsfw": false,
                "deleted": false,
                "removed": false,
                "thumbnail_url": "https://example.com/a.jpg",
                "alt_text": "alt"
            },
            "creator": {
                "name": "alice",
                "actor_id": "https://lemmy.world/u/alice"
            },
            "community": { "name": "technology" },
            "counts": { "score": 12, "comments": 4 }
        });
        let old = map_post(
            serde_json::from_value(value.clone()).expect("post"),
            "https://lemmy.world",
        )
        .expect("old maps");
        let template = crate::pipeline::templates::template("lemmy").expect("template");
        let pipeline = (template.build)(&json!({
            "instance": "https://lemmy.world",
            "sort": "Hot"
        }))
        .expect("pipeline");
        let Step::Filter(filter) = &pipeline.steps[1] else {
            panic!("lemmy filter");
        };
        let Step::Map(map) = &pipeline.steps[2] else {
            panic!("lemmy map");
        };
        let filtered = crate::pipeline::filter::filter(&[value], &filter.conditions, filter.mode);
        let new = crate::pipeline::mapping::map_item(
            filtered.first().expect("filtered"),
            &map.mapping,
            "https://lemmy.world",
        )
        .expect("new maps");
        assert!(old.external_id.ends_with("@https://lemmy.world"));
        assert_eq!(new.external_id, "1@lemmy.world");
        assert_eq!(new.title, old.title);
        assert_eq!(new.url, old.url);
        assert_eq!(new.author, old.author);
        assert_eq!(new.author_url, old.author_url);
        assert_eq!(new.published_at, old.published_at);
        assert_eq!(new.content_text, old.content_text);
        assert_eq!(new.score, old.score);
        assert_eq!(new.comments_count, old.comments_count);
        assert_eq!(new.sensitive_media, old.sensitive_media);
        assert_eq!(new.media.len(), old.media.len());
        assert_eq!(new.media[0].url, old.media[0].url);
        for tag in &old.tags {
            assert!(new.tags.contains(tag));
        }
    }
}
