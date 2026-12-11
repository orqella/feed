use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::{Adapter, AdapterError, FetchContext, FetchResult, ValidatedConfig, require_text};
use crate::{
    auth::{AuthError, ProviderToken, TWITCH_PROVIDER},
    model::{Media, NormalizedItem},
};

pub struct TwitchAdapter;

fn auth_error(error: AuthError) -> AdapterError {
    match error {
        AuthError::NotFound | AuthError::ProviderMismatch | AuthError::Invalid(_) => {
            AdapterError::Auth(error.to_string())
        }
        AuthError::Refresh(_) => AdapterError::Transient(error.to_string()),
    }
}

fn thumbnail_url(value: &str) -> Option<String> {
    let url = value
        .replace("%{width}", "640")
        .replace("%{height}", "360")
        .replace("{width}", "640")
        .replace("{height}", "360");
    url::Url::parse(&url).ok().map(|_| url)
}

fn published(value: Option<&str>) -> Option<DateTime<Utc>> {
    value
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|value| value.with_timezone(&Utc))
}

fn media(value: &Value) -> Vec<Media> {
    value
        .get("thumbnail_url")
        .and_then(Value::as_str)
        .and_then(thumbnail_url)
        .map(|url| {
            vec![Media {
                url,
                preview_url: None,
                kind: "image".to_string(),
                alt: None,
                width: Some(640),
                height: Some(360),
            }]
        })
        .unwrap_or_default()
}

fn live_item(stream: &Value) -> Option<NormalizedItem> {
    let id = stream.get("id")?.as_str()?;
    let login = stream
        .get("user_login")
        .and_then(Value::as_str)
        .unwrap_or("twitch");
    let title = stream
        .get("title")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("Live on Twitch");
    let game = stream
        .get("game_name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let viewers = stream
        .get("viewer_count")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let mut tags = vec!["twitch".to_string(), "live".to_string()];
    if !game.is_empty() {
        tags.push(game.to_string());
    }
    Some(NormalizedItem {
        external_id: format!("live:{id}"),
        url: Some(format!("https://www.twitch.tv/{login}")),
        dedupe_url: None,
        title: title.to_string(),
        author: stream
            .get("user_name")
            .and_then(Value::as_str)
            .map(str::to_string),
        author_url: Some(format!("https://www.twitch.tv/{login}")),
        published_at: published(stream.get("started_at").and_then(Value::as_str)),
        summary_html: None,
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: Some(if game.is_empty() {
            format!("Live on Twitch · {viewers} viewers")
        } else {
            format!("Live on Twitch · {game} · {viewers} viewers")
        }),
        language: stream
            .get("language")
            .and_then(Value::as_str)
            .map(str::to_string),
        tags,
        media: media(stream),
        score: Some(viewers as f64),
        comments_count: None,
        raw_json: Some(stream.to_string()),
    })
}

fn vod_item(vod: &Value) -> Option<NormalizedItem> {
    let id = vod.get("id")?.as_str()?;
    let url = vod.get("url")?.as_str()?;
    let title = vod
        .get("title")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("Twitch VOD");
    let kind = vod.get("type").and_then(Value::as_str).unwrap_or("archive");
    let mut tags = vec!["twitch".to_string(), "vod".to_string()];
    if kind == "highlight" {
        tags.push("highlight".to_string());
    }
    let description = vod
        .get("description")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty());
    Some(NormalizedItem {
        external_id: format!("vod:{id}"),
        url: Some(url.to_string()),
        dedupe_url: Some(url.to_string()),
        title: title.to_string(),
        author: vod
            .get("user_name")
            .and_then(Value::as_str)
            .map(str::to_string),
        author_url: vod
            .get("user_login")
            .and_then(Value::as_str)
            .map(|login| format!("https://www.twitch.tv/{login}")),
        published_at: published(vod.get("created_at").and_then(Value::as_str)),
        summary_html: None,
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: description.map(str::to_string),
        language: vod
            .get("language")
            .and_then(Value::as_str)
            .map(str::to_string),
        tags,
        media: media(vod),
        score: vod
            .get("view_count")
            .and_then(Value::as_f64)
            .filter(|value| *value > 0.0),
        comments_count: None,
        raw_json: Some(vod.to_string()),
    })
}

async fn helix(
    ctx: &FetchContext<'_>,
    token: &ProviderToken,
    path: &str,
) -> Result<Value, AdapterError> {
    let authorization = format!("Bearer {}", token.access_token);
    let (value, _) = ctx
        .client
        .get_json::<Value>(
            &format!("https://api.twitch.tv/helix/{path}"),
            &[
                ("Authorization", authorization.as_str()),
                ("Client-Id", token.client_id.as_str()),
            ],
        )
        .await?;
    Ok(value)
}

#[async_trait]
impl Adapter for TwitchAdapter {
    fn kind(&self) -> &'static str {
        "twitch"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let credential_id = require_text(config, "credential_id")?;
        let channel = require_text(config, "channel")?
            .trim_start_matches('@')
            .trim()
            .to_lowercase();
        if channel.is_empty() {
            return Err(AdapterError::InvalidConfig(
                "a Twitch channel login is required".to_string(),
            ));
        }
        if !channel
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            return Err(AdapterError::InvalidConfig(
                "Twitch channel logins contain letters, numbers, and underscores".to_string(),
            ));
        }
        let content = config
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("both")
            .to_string();
        if !matches!(content.as_str(), "both" | "live" | "vods") {
            return Err(AdapterError::InvalidConfig(
                "Twitch content must be both, live, or vods".to_string(),
            ));
        }
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("credential_id".to_string(), Value::String(credential_id));
            object.insert("channel".to_string(), Value::String(channel.clone()));
            object.insert("content".to_string(), Value::String(content));
        }
        Ok(ValidatedConfig {
            config: normalized,
            host: "api.twitch.tv".to_string(),
            name: Some(format!("Twitch · {channel}")),
            labels: vec!["video".to_string(), "twitch".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let credential_id = require_text(ctx.config, "credential_id")?;
        let channel = require_text(ctx.config, "channel")?;
        let content = ctx
            .config
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("both");
        let token = ctx
            .auth
            .token(TWITCH_PROVIDER, &credential_id)
            .await
            .map_err(auth_error)?;

        let users = helix(
            ctx,
            &token,
            &format!(
                "users?login={}",
                url::form_urlencoded::byte_serialize(channel.as_bytes()).collect::<String>()
            ),
        )
        .await?;
        let user = users
            .get("data")
            .and_then(Value::as_array)
            .and_then(|rows| rows.first())
            .ok_or_else(|| AdapterError::Permanent("Twitch channel not found".to_string()))?;
        let user_id = user
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::Parse("Twitch user had no id".to_string()))?;
        let login = user
            .get("login")
            .and_then(Value::as_str)
            .unwrap_or(channel.as_str());

        let mut items = Vec::new();
        if matches!(content, "both" | "live") {
            let live = helix(
                ctx,
                &token,
                &format!(
                    "streams?user_login={}&first=1",
                    url::form_urlencoded::byte_serialize(login.as_bytes()).collect::<String>()
                ),
            )
            .await?;
            if let Some(stream) = live
                .get("data")
                .and_then(Value::as_array)
                .and_then(|rows| rows.first())
                && let Some(item) = live_item(stream)
            {
                items.push(item);
            }
        }
        if matches!(content, "both" | "vods") {
            let limit = ctx.max_items.clamp(1, 100);
            for kind in ["archive", "highlight"] {
                let videos = helix(
                    ctx,
                    &token,
                    &format!("videos?user_id={user_id}&first={limit}&type={kind}"),
                )
                .await?;
                for vod in videos
                    .get("data")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(item) = vod_item(vod) {
                        items.push(item);
                    }
                }
            }
        }
        items.truncate(ctx.max_items);
        Ok(FetchResult {
            items,
            ..FetchResult::default()
        })
    }

    fn default_interval_seconds(&self) -> u64 {
        1800
    }

    fn min_interval_seconds(&self) -> u64 {
        900
    }

    fn credential_provider(&self) -> Option<&'static str> {
        Some(TWITCH_PROVIDER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_twitch_config() {
        let adapter = TwitchAdapter;
        let validated = adapter
            .validate(&json!({
                "credential_id": "cred-1",
                "channel": "@Some_Channel",
                "content": "both"
            }))
            .unwrap();
        assert_eq!(validated.config["channel"], "some_channel");
        assert_eq!(validated.config["content"], "both");
        assert!(
            adapter
                .validate(&json!({"credential_id": "x", "channel": "bad name"}))
                .is_err()
        );
    }
}

#[cfg(test)]
mod pipeline_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pipeline_mapping_matches_twitch_live_and_vod() {
        use crate::pipeline::schema::Step;

        let live = json!({
            "id": "stream-1",
            "user_login": "example",
            "user_name": "Example",
            "title": "Live now",
            "game_name": "Rust",
            "viewer_count": 42,
            "started_at": "2026-12-10T12:00:00Z",
            "language": "en",
            "thumbnail_url": "https://static-cdn.jtvnw.net/live-{width}x{height}.jpg"
        });
        let old_live = live_item(&live).expect("old live");
        let template = crate::pipeline::templates::template("twitch").expect("template");
        let pipeline = (template.build)(&json!({
            "channel": "example",
            "content": "live"
        }))
        .expect("live pipeline");
        let Step::Map(map) = &pipeline.steps[2] else {
            panic!("live map");
        };
        let new_live =
            crate::pipeline::mapping::map_item(&live, &map.mapping, "https://api.twitch.tv")
                .expect("new live");
        assert_eq!(new_live.external_id, old_live.external_id);
        assert_eq!(new_live.title, old_live.title);
        assert_eq!(new_live.url, old_live.url);
        assert_eq!(new_live.author, old_live.author);
        assert_eq!(new_live.author_url, old_live.author_url);
        assert_eq!(new_live.published_at, old_live.published_at);
        assert_eq!(new_live.score, old_live.score);
        assert_eq!(new_live.language, old_live.language);
        assert_eq!(new_live.media.len(), old_live.media.len());
        assert!(!new_live.media.is_empty());

        let vod = json!({
            "id": "vod-1",
            "url": "https://www.twitch.tv/videos/vod-1",
            "title": "A VOD",
            "type": "archive",
            "user_login": "example",
            "user_name": "Example",
            "created_at": "2026-12-09T12:00:00Z",
            "view_count": 12,
            "language": "en",
            "description": "Recorded stream",
            "thumbnail_url": "https://static-cdn.jtvnw.net/vod-{width}x{height}.jpg"
        });
        let old_vod = vod_item(&vod).expect("old vod");
        let pipeline = (template.build)(&json!({
            "channel": "example",
            "content": "vods"
        }))
        .expect("vod pipeline");
        let Step::Map(map) = &pipeline.steps[2] else {
            panic!("vod map");
        };
        let new_vod =
            crate::pipeline::mapping::map_item(&vod, &map.mapping, "https://api.twitch.tv")
                .expect("new vod");
        assert_eq!(new_vod.external_id, old_vod.external_id);
        assert_eq!(new_vod.title, old_vod.title);
        assert_eq!(new_vod.url, old_vod.url);
        assert_eq!(new_vod.dedupe_url, old_vod.dedupe_url);
        assert_eq!(new_vod.author, old_vod.author);
        assert_eq!(new_vod.published_at, old_vod.published_at);
        assert_eq!(new_vod.content_text, old_vod.content_text);
        assert_eq!(new_vod.score, old_vod.score);
        assert_eq!(new_vod.language, old_vod.language);
        assert_eq!(new_vod.media.len(), old_vod.media.len());
        assert!(!new_vod.media.is_empty());
    }
}
