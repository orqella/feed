use async_trait::async_trait;
use serde_json::{Value, json};

use super::{
    Adapter, AdapterError, FetchContext, FetchResult, ValidatedConfig, require_text,
    rss::RssAdapter,
};

pub struct YouTubeAdapter;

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
        let channel_id = resolve_channel_id(ctx, &channel).await?;
        let url = format!("https://www.youtube.com/feeds/videos.xml?channel_id={channel_id}");
        let rss_config = json!({ "url": url });
        let rss_ctx = FetchContext {
            client: ctx.client,
            auth: ctx.auth,
            config: &rss_config,
            cursor: None,
            backfill: None,
            oldest_external_id: None,
            mode: crate::adapters::FetchMode::Scheduled,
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

    fn default_interval_seconds(&self) -> u64 {
        3600
    }

    fn min_interval_seconds(&self) -> u64 {
        900
    }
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

    if let Ok(url) = url::Url::parse(channel) {
        if let Some(path) = url.path_segments() {
            let parts: Vec<&str> = path.collect();
            if let Some(index) = parts.iter().position(|part| *part == "channel")
                && let Some(id) = parts.get(index + 1)
                && is_channel_id(id)
            {
                return Ok((*id).to_string());
            }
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
}
