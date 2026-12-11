use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Adapter, AdapterError, FetchContext, FetchMode, FetchResult, ValidatedConfig, require_text,
    rss::RssAdapter,
};
use crate::auth::YOUTUBE_PROVIDER;
use crate::model::{Media, NormalizedItem};

const PLAYLIST_ITEMS: &str = "https://www.googleapis.com/youtube/v3/playlistItems";

pub struct YouTubeAdapter;

#[derive(Debug, Deserialize)]
struct PlaylistResponse {
    #[serde(default)]
    items: Vec<PlaylistItem>,
    #[serde(default, rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PlaylistItem {
    snippet: PlaylistSnippet,
    #[serde(default, rename = "contentDetails")]
    content_details: Option<PlaylistContentDetails>,
}

#[derive(Debug, Deserialize)]
struct PlaylistSnippet {
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "publishedAt")]
    published_at: Option<String>,
    #[serde(default, rename = "channelTitle")]
    channel_title: Option<String>,
    #[serde(default, rename = "videoOwnerChannelTitle")]
    video_owner_channel_title: Option<String>,
    #[serde(default)]
    thumbnails: Value,
    #[serde(default, rename = "resourceId")]
    resource_id: Option<ResourceId>,
}

#[derive(Debug, Deserialize)]
struct ResourceId {
    #[serde(rename = "videoId")]
    video_id: String,
}

#[derive(Debug, Deserialize)]
struct PlaylistContentDetails {
    #[serde(default, rename = "videoPublishedAt")]
    video_published_at: Option<String>,
}

#[async_trait]
impl Adapter for YouTubeAdapter {
    fn kind(&self) -> &'static str {
        "youtube"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let channel = require_text(config, "channel")?;
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("channel".to_string(), Value::String(channel.clone()));
        }
        Ok(ValidatedConfig {
            config: normalized,
            host: "www.youtube.com".to_string(),
            name: Some(format!("YouTube · {channel}")),
            labels: vec!["video".to_string(), "youtube".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let channel = require_text(ctx.config, "channel")?;
        let credential_id = ctx
            .config
            .get("credential_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .or(ctx
                .auth
                .first_credential_id(YOUTUBE_PROVIDER)
                .await
                .map_err(|error| AdapterError::Auth(error.to_string()))?);
        let channel_id = resolve_channel_id(ctx, &channel).await?;
        if let Some(credential_id) = credential_id {
            let token = ctx
                .auth
                .token(YOUTUBE_PROVIDER, &credential_id)
                .await
                .map_err(|error| AdapterError::Auth(error.to_string()))?;
            return fetch_api(ctx, &channel_id, &token.access_token).await;
        }
        if ctx.mode == FetchMode::Backfill {
            return Ok(FetchResult {
                next_cursor: Some(json!({ "channel_id": channel_id })),
                warnings: vec![
                    "Add a YouTube connection to fetch older videos; the public channel feed only exposes the latest 15."
                        .to_string(),
                ],
                ..FetchResult::default()
            });
        }
        fetch_rss(ctx, channel_id).await
    }

    fn default_interval_seconds(&self) -> u64 {
        3600
    }

    fn min_interval_seconds(&self) -> u64 {
        900
    }

    fn supports_backfill(&self) -> bool {
        true
    }
}

async fn fetch_rss(
    ctx: &FetchContext<'_>,
    channel_id: String,
) -> Result<FetchResult, AdapterError> {
    let url = format!("https://www.youtube.com/feeds/videos.xml?channel_id={channel_id}");
    let rss_config = json!({ "url": url });
    let rss_ctx = FetchContext {
        client: ctx.client,
        auth: ctx.auth,
        limiter: ctx.limiter,
        config: &rss_config,
        cursor: None,
        backfill: None,
        oldest_external_id: None,
        mode: FetchMode::Scheduled,
        etag: ctx.etag,
        last_modified: ctx.last_modified,
        max_items: ctx.max_items,
    };
    let mut result = RssAdapter.fetch(&rss_ctx).await?;
    result.items.truncate(ctx.max_items);
    for item in &mut result.items {
        item.tags.push("youtube".to_string());
    }
    result.next_cursor = Some(json!({ "channel_id": channel_id }));
    Ok(result)
}

async fn fetch_api(
    ctx: &FetchContext<'_>,
    channel_id: &str,
    api_key: &str,
) -> Result<FetchResult, AdapterError> {
    let playlist_id = uploads_playlist_id(channel_id)?;
    let page_token = ctx
        .backfill
        .and_then(|value| value.get("page_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let mut url = url::Url::parse(PLAYLIST_ITEMS)
        .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("part", "snippet,contentDetails")
            .append_pair("playlistId", &playlist_id)
            .append_pair("maxResults", &ctx.max_items.clamp(1, 50).to_string())
            .append_pair("key", api_key);
        if let Some(token) = page_token {
            query.append_pair("pageToken", token);
        }
    }
    let response = ctx.client.get(url.as_str(), &[], 5 * 1024 * 1024).await?;
    if !response.is_success() {
        let value: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
        let message = value
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("YouTube API request failed")
            .to_string();
        let reason = value
            .pointer("/error/errors/0/reason")
            .and_then(Value::as_str)
            .unwrap_or("");
        if reason.contains("quota") || response.status == 429 {
            return Err(AdapterError::RateLimited {
                message,
                retry_after: response.retry_after.clone(),
            });
        }
        if matches!(response.status, 400 | 401 | 403) {
            return Err(AdapterError::Auth(message));
        }
        return Err(AdapterError::Transient(message));
    }
    let (response, http) = (
        serde_json::from_slice::<PlaylistResponse>(&response.body)
            .map_err(|error| AdapterError::Parse(error.to_string()))?,
        response,
    );
    let PlaylistResponse {
        items: raw_items,
        next_page_token,
    } = response;
    let items = raw_items
        .into_iter()
        .filter_map(|item| map_api_item(item, channel_id))
        .take(ctx.max_items)
        .collect();
    let next_backfill = if ctx.mode == FetchMode::Backfill || ctx.backfill.is_none() {
        next_page_token.map(|token| json!({ "page_token": token }))
    } else {
        None
    };
    Ok(FetchResult {
        items,
        next_cursor: Some(json!({ "channel_id": channel_id })),
        next_backfill,
        etag: http.etag,
        last_modified: http.last_modified,
        not_modified: false,
        warnings: Vec::new(),
    })
}

fn uploads_playlist_id(channel_id: &str) -> Result<String, AdapterError> {
    if let Some(rest) = channel_id.strip_prefix("UC") {
        return Ok(format!("UU{rest}"));
    }
    if let Some(rest) = channel_id.strip_prefix("UU") {
        return Ok(format!("UU{rest}"));
    }
    Err(AdapterError::InvalidConfig(
        "YouTube channel id must start with UC".to_string(),
    ))
}

fn map_api_item(item: PlaylistItem, channel_id: &str) -> Option<NormalizedItem> {
    let video_id = item
        .snippet
        .resource_id
        .as_ref()
        .map(|resource| resource.video_id.trim().to_string())
        .filter(|value| !value.is_empty())?;
    let title = item.snippet.title.trim().to_string();
    if matches!(title.as_str(), "Deleted video" | "Private video") {
        return None;
    }
    let title = if title.is_empty() {
        "(untitled)".to_string()
    } else {
        title
    };
    let description = item
        .snippet
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    let published_at = item
        .content_details
        .as_ref()
        .and_then(|details| details.video_published_at.as_deref())
        .or(item.snippet.published_at.as_deref())
        .and_then(parse_time);
    let author = item
        .snippet
        .video_owner_channel_title
        .or(item.snippet.channel_title);
    let media = thumbnail(&item.snippet.thumbnails).into_iter().collect();
    Some(NormalizedItem {
        external_id: format!("yt:video:{video_id}"),
        url: Some(format!("https://www.youtube.com/watch?v={video_id}")),
        dedupe_url: None,
        title,
        author,
        author_url: Some(format!("https://www.youtube.com/channel/{channel_id}")),
        published_at,
        summary_html: None,
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: description,
        language: None,
        tags: vec!["video".to_string(), "youtube".to_string()],
        media,
        score: None,
        comments_count: None,
        raw_json: Some(
            json!({
                "provider": "youtube-data-api",
                "channel_id": channel_id,
                "video_id": video_id,
            })
            .to_string(),
        ),
    })
}

fn thumbnail(thumbnails: &Value) -> Option<Media> {
    let pick = |key: &str| {
        thumbnails
            .get(key)
            .and_then(|value| value.get("url"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
    };
    let url = pick("maxres")
        .or_else(|| pick("standard"))
        .or_else(|| pick("high"))
        .or_else(|| pick("medium"))
        .or_else(|| pick("default"))?;
    let preview = pick("high")
        .or_else(|| pick("medium"))
        .filter(|preview| *preview != url);
    Some(Media {
        url: url.to_string(),
        preview_url: preview.map(ToOwned::to_owned),
        kind: "image".to_string(),
        alt: None,
        width: None,
        height: None,
    })
}

fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.with_timezone(&Utc))
}

async fn resolve_channel_id(ctx: &FetchContext<'_>, channel: &str) -> Result<String, AdapterError> {
    if let Some(cached) = ctx
        .cursor
        .and_then(|cursor| cursor.get("channel_id"))
        .and_then(Value::as_str)
        .filter(|value| is_channel_id(value))
    {
        return Ok(cached.to_string());
    }
    let channel = channel.trim();
    if is_channel_id(channel) {
        return Ok(channel.to_string());
    }

    if let Ok(url) = url::Url::parse(channel)
        && let Some(path) = url.path_segments()
    {
        let parts: Vec<&str> = path.collect();
        if let Some(index) = parts.iter().position(|part| *part == "channel")
            && let Some(id) = parts.get(index + 1)
            && is_channel_id(id)
        {
            return Ok((*id).to_string());
        }
    }

    let page = if channel.starts_with("http://") || channel.starts_with("https://") {
        channel.to_string()
    } else if let Some(handle) = channel.strip_prefix('@') {
        format!("https://www.youtube.com/@{handle}")
    } else {
        format!("https://www.youtube.com/@{channel}")
    };

    // Channel pages are often 2–4 MB of app shell. Read a bounded prefix;
    // the channel id markers appear well before the end of the document.
    let response = ctx.client.get_capped(&page, &[], 6 * 1024 * 1024).await?;
    if !response.is_success() {
        return Err(AdapterError::from(crate::http_client::HttpError::Status {
            status: response.status,
            retry_after: response.retry_after,
        }));
    }
    let html = String::from_utf8_lossy(&response.body);
    extract_channel_id(&html).ok_or_else(|| {
        AdapterError::InvalidConfig(
            "could not resolve the YouTube channel id; paste the UC... channel URL".to_string(),
        )
    })
}

fn is_channel_id(value: &str) -> bool {
    value.len() == 24
        && value.starts_with("UC")
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn extract_channel_id(html: &str) -> Option<String> {
    for marker in ["\"channelId\":\"", "\"externalId\":\"", "channel/"] {
        if let Some(position) = html.find(marker) {
            let rest = &html[position + marker.len()..];
            let candidate: String = rest.chars().take(24).collect();
            if is_channel_id(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_channel_ids() {
        assert!(is_channel_id("UCsBjURrPoezykLs9EqgamOA"));
        assert_eq!(
            extract_channel_id(r#"{"channelId":"UCsBjURrPoezykLs9EqgamOA"}"#),
            Some("UCsBjURrPoezykLs9EqgamOA".to_string())
        );
        assert_eq!(
            extract_channel_id(r#"https://www.youtube.com/channel/UCsBjURrPoezykLs9EqgamOA"#),
            Some("UCsBjURrPoezykLs9EqgamOA".to_string())
        );
    }

    #[test]
    fn derives_uploads_playlists() {
        assert_eq!(
            uploads_playlist_id("UCsBjURrPoezykLs9EqgamOA").unwrap(),
            "UUsBjURrPoezykLs9EqgamOA"
        );
        assert_eq!(
            uploads_playlist_id("UUsBjURrPoezykLs9EqgamOA").unwrap(),
            "UUsBjURrPoezykLs9EqgamOA"
        );
        assert!(uploads_playlist_id("nope").is_err());
    }

    #[test]
    fn maps_api_videos_with_rss_compatible_ids() {
        let item: PlaylistItem = serde_json::from_value(json!({
            "snippet": {
                "title": "A video",
                "description": "Description",
                "publishedAt": "2026-12-10T12:00:00Z",
                "channelTitle": "Channel",
                "thumbnails": {
                    "high": { "url": "https://i.ytimg.com/vi/abc/hqdefault.jpg" }
                },
                "resourceId": { "videoId": "abc123" }
            },
            "contentDetails": {
                "videoPublishedAt": "2026-12-10T12:00:00Z"
            }
        }))
        .expect("playlist item");
        let mapped = map_api_item(item, "UCsBjURrPoezykLs9EqgamOA").expect("mapped");
        assert_eq!(mapped.external_id, "yt:video:abc123");
        assert_eq!(
            mapped.url.as_deref(),
            Some("https://www.youtube.com/watch?v=abc123")
        );
        assert_eq!(mapped.media.len(), 1);
        assert!(mapped.tags.contains(&"youtube".to_string()));
    }
}

#[cfg(test)]
mod pipeline_tests {
    use super::*;

    #[test]
    fn pipeline_mapping_matches_youtube_video() {
        use crate::pipeline::schema::Step;

        let value = serde_json::json!({
            "snippet": {
                "title": "A video",
                "description": "Description",
                "publishedAt": "2026-12-10T12:00:00Z",
                "channelTitle": "Channel",
                "videoOwnerChannelTitle": "Channel",
                "thumbnails": {
                    "high": { "url": "https://i.ytimg.com/vi/abc/hqdefault.jpg" }
                },
                "resourceId": { "videoId": "abc123" }
            },
            "contentDetails": {
                "videoPublishedAt": "2026-12-10T12:00:00Z"
            }
        });
        let old = map_api_item(
            serde_json::from_value(value.clone()).expect("item"),
            "UCsBjURrPoezykLs9EqgamOA",
        )
        .expect("old maps");
        let template = crate::pipeline::templates::template("youtube").expect("template");
        let pipeline = (template.build)(&serde_json::json!({
            "channel": "UCsBjURrPoezykLs9EqgamOA"
        }))
        .expect("pipeline");
        let Step::Fallback(fallback) = &pipeline.steps[0] else {
            panic!("youtube fallback");
        };
        let Step::Map(map) = fallback.branches[0].steps.last().expect("map") else {
            panic!("youtube map");
        };
        let new =
            crate::pipeline::mapping::map_item(&value, &map.mapping, "https://www.googleapis.com")
                .expect("new maps");
        assert_eq!(new.external_id, old.external_id);
        assert_eq!(new.title, old.title);
        assert_eq!(new.url, old.url);
        assert_eq!(new.author, old.author);
        assert_eq!(new.published_at, old.published_at);
        assert_eq!(new.content_text, old.content_text);
        assert_eq!(new.media.len(), old.media.len());
        assert_eq!(new.media[0].url, old.media[0].url);
        for tag in &old.tags {
            assert!(new.tags.contains(tag));
        }
    }
}
