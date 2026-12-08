use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Adapter, AdapterError, FetchContext, FetchMode, FetchResult, ValidatedConfig, conditional_json,
    optional_text, rss::RssAdapter,
};
use crate::model::NormalizedItem;

pub struct SteamAdapter;

#[derive(Debug, Deserialize)]
struct Response {
    appnews: AppNews,
}

#[derive(Debug, Deserialize)]
struct AppNews {
    #[serde(default)]
    newsitems: Vec<NewsItem>,
}

#[derive(Debug, Deserialize)]
struct NewsItem {
    gid: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    contents: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    date: Option<i64>,
    #[serde(default)]
    feedname: Option<String>,
    #[serde(default)]
    feedlabel: Option<String>,
}

#[async_trait]
impl Adapter for SteamAdapter {
    fn kind(&self) -> &'static str {
        "steam"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let app_id = config
            .get("app_id")
            .and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok()))
            .ok_or_else(|| AdapterError::InvalidConfig("app_id is required".to_string()))?;
        if app_id == 0 {
            return Err(AdapterError::InvalidConfig(
                "app_id must be a positive number".to_string(),
            ));
        }
        let feeds = optional_text(config, "feeds");
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("app_id".to_string(), Value::Number(app_id.into()));
            if let Some(feeds) = feeds {
                object.insert("feeds".to_string(), Value::String(feeds));
            }
        }
        Ok(ValidatedConfig {
            config: normalized,
            host: "api.steampowered.com".to_string(),
            name: Some(format!("Steam · app {app_id}")),
            labels: vec!["gaming".to_string(), "steam".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let app_id = ctx
            .config
            .get("app_id")
            .and_then(Value::as_u64)
            .ok_or_else(|| AdapterError::InvalidConfig("app_id is required".to_string()))?;
        let feeds = optional_text(ctx.config, "feeds");
        let mut url = url::Url::parse("https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/")
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("appid", &app_id.to_string())
                .append_pair("count", "50")
                .append_pair("maxlength", "2000")
                .append_pair("format", "json");
            if let Some(feeds) = feeds {
                pairs.append_pair("feeds", &feeds);
            }
        }

        let api_result = conditional_json::<Response>(ctx, url.as_str()).await;
        let (payload, response) = match api_result {
            Ok(Some(value)) => value,
            Ok(None) => {
                return Ok(FetchResult {
                    next_cursor: None,
                    not_modified: true,
                    etag: ctx.etag.map(ToOwned::to_owned),
                    last_modified: ctx.last_modified.map(ToOwned::to_owned),
                    ..FetchResult::default()
                });
            }
            Err(error) if steam_fallback_allowed(&error) => {
                return steam_rss_fallback(ctx, app_id, &error).await;
            }
            Err(error) => return Err(error),
        };

        let items = payload
            .appnews
            .newsitems
            .into_iter()
            .take(ctx.max_items)
            .filter_map(|news| map_news(news, app_id))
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
        1800
    }

    fn min_interval_seconds(&self) -> u64 {
        600
    }
}

fn steam_fallback_allowed(error: &AdapterError) -> bool {
    !matches!(
        error,
        AdapterError::InvalidConfig(_) | AdapterError::RateLimited { .. }
    )
}

async fn steam_rss_fallback(
    ctx: &FetchContext<'_>,
    app_id: u64,
    api_error: &AdapterError,
) -> Result<FetchResult, AdapterError> {
    let url = format!("https://store.steampowered.com/feeds/news/app/{app_id}/?cc=US&l=english");
    let config = json!({ "url": url });
    let fallback_ctx = FetchContext {
        client: ctx.client,
        auth: ctx.auth,
        config: &config,
        cursor: None,
        backfill: None,
        oldest_external_id: None,
        mode: FetchMode::Scheduled,
        etag: None,
        last_modified: None,
        max_items: ctx.max_items,
    };
    let mut result = RssAdapter.fetch(&fallback_ctx).await?;
    result.items.truncate(ctx.max_items);
    for item in &mut result.items {
        if !item.tags.iter().any(|tag| tag == "steam") {
            item.tags.push("steam".to_string());
        }
        item.tags.push(app_id.to_string());
    }
    // Do not mix RSS cache validators with the Steam Web API's validators.
    result.etag = None;
    result.last_modified = None;
    result.warnings.push(format!(
        "Steam Web API failed ({api_error}); used the public RSS feed."
    ));
    Ok(result)
}

fn map_news(news: NewsItem, app_id: u64) -> Option<NormalizedItem> {
    if news.title.trim().is_empty() {
        return None;
    }
    let published_at = news
        .date
        .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0));
    let mut tags = vec!["steam".to_string(), app_id.to_string()];
    if let Some(feed) = news.feedname.as_deref() {
        tags.push(feed.to_string());
    }
    if let Some(label) = news.feedlabel.as_deref() {
        tags.push(label.to_string());
    }
    // The news API does not expose a reliable image URL. Do not guess from
    // the article URL; the reader can show the source's own page instead.
    let media = Vec::new();
    Some(NormalizedItem {
        external_id: news.gid,
        url: news.url,
        title: news.title,
        author: news.author,
        author_url: None,
        published_at,
        summary_html: None,
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: Some(news.contents),
        language: None,
        tags,
        media,
        score: None,
        comments_count: None,
        dedupe_url: None,
        raw_json: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_minimal_payload() {
        let payload = serde_json::json!({
            "appnews": { "newsitems": [{ "gid": "1", "title": "Minimal" }] }
        });
        let response: Response = serde_json::from_value(payload).expect("minimal response");
        assert_eq!(response.appnews.newsitems.len(), 1);
        assert_eq!(response.appnews.newsitems[0].title, "Minimal");
    }

    #[test]
    fn maps_a_news_item() {
        let item = map_news(
            NewsItem {
                gid: "1".to_string(),
                title: "Update".to_string(),
                url: Some("https://store.steampowered.com/news/1/".to_string()),
                contents: "Fixed things".to_string(),
                author: Some("Valve".to_string()),
                date: Some(1_700_000_000),
                feedname: Some("steam_updates".to_string()),
                feedlabel: Some("Product Update".to_string()),
            },
            440,
        )
        .expect("news");
        assert_eq!(item.external_id, "1");
        assert_eq!(item.title, "Update");
        assert!(item.tags.contains(&"steam_updates".to_string()));
    }
}
