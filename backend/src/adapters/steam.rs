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

const LANGUAGE_ALL: &str = "all";
const LANGUAGE_ENGLISH: &str = "en";

#[derive(Debug, Deserialize)]
struct Response {
    appnews: AppNews,
}

#[derive(Debug, Deserialize)]
struct AppNews {
    #[serde(default)]
    newsitems: Vec<NewsItem>,
}

#[derive(Debug, Clone, Deserialize)]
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
        let language =
            optional_text(config, "language").unwrap_or_else(|| LANGUAGE_ALL.to_string());
        let language = language.to_ascii_lowercase();
        if !matches!(language.as_str(), LANGUAGE_ALL | LANGUAGE_ENGLISH) {
            return Err(AdapterError::InvalidConfig(
                "Steam language must be `all` or `en`".to_string(),
            ));
        }
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("app_id".to_string(), Value::Number(app_id.into()));
            object.insert("language".to_string(), Value::String(language));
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
        let language =
            optional_text(ctx.config, "language").unwrap_or_else(|| LANGUAGE_ALL.to_string());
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
            .filter_map(|news| map_news(news, app_id, &language))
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
        limiter: ctx.limiter,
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
        // The fallback URL explicitly requests Steam's English feed.
        item.language.get_or_insert_with(|| "en".to_string());
    }
    // Do not mix RSS cache validators with the Steam Web API's validators.
    result.etag = None;
    result.last_modified = None;
    result.warnings.push(format!(
        "Steam Web API failed ({api_error}); used the public RSS feed."
    ));
    Ok(result)
}

fn is_english(title: &str, contents: &str) -> bool {
    // Steam contents often contain HTML tags and links. Strip markup first;
    // otherwise Latin tag names and URLs can dominate language detection.
    let text = format!("{title}\n{}", crate::normalize::html_to_text(contents));
    whatlang::detect(&text)
        .filter(|info| info.is_reliable())
        .is_some_and(|info| info.lang() == whatlang::Lang::Eng)
}

fn map_news(news: NewsItem, app_id: u64, language_filter: &str) -> Option<NormalizedItem> {
    if news.title.trim().is_empty() {
        return None;
    }
    let english = is_english(&news.title, &news.contents);
    if language_filter == LANGUAGE_ENGLISH && !english {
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
        language: english.then(|| "en".to_string()),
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
            LANGUAGE_ALL,
        )
        .expect("news");
        assert_eq!(item.external_id, "1");
        assert_eq!(item.title, "Update");
        assert!(item.tags.contains(&"steam_updates".to_string()));
    }

    #[test]
    fn filters_steam_news_by_detected_language() {
        let english = NewsItem {
            gid: "en".to_string(),
            title: "Sea of Sorrow arrives December 11".to_string(),
            url: None,
            contents:
                "The expansion brings a new region, new bosses, and a free update for all players."
                    .to_string(),
            author: None,
            date: None,
            feedname: Some("steam_community_announcements".to_string()),
            feedlabel: None,
        };
        let russian = NewsItem {
            gid: "ru".to_string(),
            title: "Дополнение Sea of Sorrow выходит в декабре".to_string(),
            url: None,
            contents: "<strong>Valve</strong> <a href=\"https://store.steampowered.com/steamawards\">объявила</a> победителей Премии Steam 2025 года. Главным сюрпризом стало то, что награду «Игра года» получила Hollow Knight: Silksong.".to_string(),
            author: None,
            date: None,
            feedname: Some("Gamemag.ru".to_string()),
            feedlabel: None,
        };

        let mapped = map_news(english.clone(), 1030300, LANGUAGE_ENGLISH).expect("English news");
        assert_eq!(mapped.language.as_deref(), Some("en"));
        assert!(map_news(russian.clone(), 1030300, LANGUAGE_ENGLISH).is_none());
        assert_eq!(
            map_news(russian, 1030300, LANGUAGE_ALL)
                .expect("all languages")
                .language,
            None
        );
    }

    #[test]
    fn pipeline_mapping_matches_steam_news() {
        use crate::pipeline::schema::Step;

        let value = json!({
            "gid": "1",
            "title": "Update",
            "url": "https://store.steampowered.com/news/1/",
            "contents": "The expansion brings a new region and a free update for all players.",
            "author": "Valve",
            "date": 1_700_000_000,
            "feedname": "steam_updates",
            "feedlabel": "Product Update"
        });
        let old = map_news(
            serde_json::from_value(value.clone()).expect("old news"),
            440,
            LANGUAGE_ENGLISH,
        )
        .expect("old maps");

        let template = crate::pipeline::templates::template("steam").expect("template");
        let pipeline =
            (template.build)(&json!({"app_id": 440, "language": "en"})).expect("pipeline");
        let Step::Fallback(fallback) = &pipeline.steps[0] else {
            panic!("steam fallback");
        };
        let Step::Filter(filter) = &fallback.branches[0].steps[1] else {
            panic!("steam filter");
        };
        let Step::Map(map) = &fallback.branches[0].steps[2] else {
            panic!("steam map");
        };
        let payload = json!({ "appnews": { "newsitems": [value] } });
        let items = crate::pipeline::path::resolve(&payload, "appnews.newsitems")
            .and_then(serde_json::Value::as_array)
            .expect("items");
        let filtered = crate::pipeline::filter::filter(items, &filter.conditions, filter.mode);
        let new = crate::pipeline::mapping::map_items(
            &filtered,
            &map.mapping,
            "https://api.steampowered.com",
            10,
        )
        .0
        .remove(0);

        assert_eq!(new.external_id, old.external_id);
        assert_eq!(new.title, old.title);
        assert_eq!(new.url, old.url);
        assert_eq!(new.author, old.author);
        assert_eq!(new.published_at, old.published_at);
        assert_eq!(new.content_text, old.content_text);
        assert_eq!(new.language, old.language);
        assert_eq!(new.sensitive_media, old.sensitive_media);
        for tag in &old.tags {
            assert!(new.tags.contains(tag), "missing tag {tag}");
        }
    }

    #[test]
    fn pipeline_language_filter_matches_steam() {
        use crate::pipeline::schema::Step;

        let russian = json!({
            "gid": "ru",
            "title": "Дополнение Sea of Sorrow выходит в декабре",
            "contents": "<strong>Valve</strong> <a href=\"https://store.steampowered.com/steamawards\">объявила</a> победителей Премии Steam 2025 года. Главным сюрпризом стало то, что награду «Игра года» получила Hollow Knight: Silksong.",
            "feedname": "Gamemag.ru"
        });
        assert!(
            map_news(
                serde_json::from_value(russian.clone()).expect("news"),
                1030300,
                LANGUAGE_ENGLISH
            )
            .is_none()
        );

        let template = crate::pipeline::templates::template("steam").expect("template");
        let pipeline =
            (template.build)(&json!({"app_id": 1030300, "language": "en"})).expect("pipeline");
        let Step::Fallback(fallback) = &pipeline.steps[0] else {
            panic!("steam fallback");
        };
        let Step::Map(map) = &fallback.branches[0].steps[2] else {
            panic!("steam map");
        };
        let mapped = crate::pipeline::mapping::map_items(
            &[russian],
            &map.mapping,
            "https://api.steampowered.com",
            10,
        )
        .0;
        assert!(mapped.is_empty());
    }
}
