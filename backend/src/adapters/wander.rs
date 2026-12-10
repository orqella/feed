use std::collections::HashSet;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rand::seq::{IndexedRandom, SliceRandom};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Adapter, AdapterError, FetchContext, FetchResult, ValidatedConfig, optional_text, optional_u64,
    rss,
};
use crate::http_client::{HttpError, HttpResponse};
use crate::model::{Media, NormalizedItem};

const DECKS: &[&str] = &["blogs", "curiosities", "tech", "oldweb"];
const DEFAULT_DECKS: &[&str] = &["blogs", "curiosities", "tech"];
const INDIEBLOG_FEED: &str = "https://indieblog.page/dailyfeed";
const WIKI_RANDOM: &str = "https://{language}.wikipedia.org/api/rest_v1/page/random/summary";
const HN_TOP: &str = "https://hacker-news.firebaseio.com/v0/topstories.json";
const HN_ITEM: &str = "https://hacker-news.firebaseio.com/v0/item/{id}.json";
const WIBY_JSON: &str = "https://wiby.me/json/";
const WIBY_QUERIES: &[&str] = &[
    "astronomy",
    "beekeeping",
    "bicycles",
    "calligraphy",
    "caves",
    "chess",
    "clouds",
    "fossils",
    "gardens",
    "geology",
    "lighthouses",
    "mushrooms",
    "origami",
    "poetry",
    "radio",
    "railways",
    "sailing",
    "typewriters",
    "weather",
    "woodworking",
];

pub struct WanderAdapter;

#[derive(Default)]
struct DeckBatch {
    items: Vec<NormalizedItem>,
    warnings: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct WibyResult {
    #[serde(rename = "URL")]
    url: String,
    #[serde(rename = "Title", default)]
    title: Option<String>,
    #[serde(rename = "Snippet", default)]
    snippet: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HnItem {
    id: i64,
    #[serde(default)]
    deleted: bool,
    #[serde(default)]
    dead: bool,
    #[serde(default)]
    by: Option<String>,
    #[serde(default)]
    time: Option<i64>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    score: Option<i64>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    descendants: Option<i64>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WikiSummary {
    #[serde(default)]
    title: String,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    pageid: Option<i64>,
    #[serde(default)]
    extract: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    content_urls: Option<WikiContentUrls>,
    #[serde(default)]
    thumbnail: Option<WikiImage>,
    #[serde(default)]
    originalimage: Option<WikiImage>,
}

#[derive(Debug, Default, Deserialize)]
struct WikiContentUrls {
    #[serde(default)]
    desktop: Option<WikiPage>,
}

#[derive(Debug, Default, Deserialize)]
struct WikiPage {
    #[serde(default)]
    page: String,
}

#[derive(Debug, Default, Clone, Deserialize)]
struct WikiImage {
    #[serde(default)]
    source: String,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
}

impl WanderAdapter {
    async fn fetch_blogs(ctx: &FetchContext<'_>, samples: u64) -> Result<DeckBatch, AdapterError> {
        let mut url = url::Url::parse(INDIEBLOG_FEED)
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        let requested = samples.saturating_add(1).clamp(1, 10);
        url.query_pairs_mut()
            .append_pair("num", &requested.to_string());
        let response = ctx.client.get(url.as_str(), &[], 8 * 1024 * 1024).await?;
        if !response.is_success() {
            return Err(status_error(&response));
        }
        let feed = feed_rs::parser::parse(&response.body[..])
            .map_err(|error| AdapterError::Parse(error.to_string()))?;
        let mut batch = DeckBatch::default();
        if feed.title.is_none() {
            batch.warnings.push("blogs: feed has no title".to_string());
        }
        for entry in feed.entries.into_iter().take(samples as usize) {
            let Some(item) = rss::map_entry(entry, url.as_str()) else {
                batch
                    .warnings
                    .push("blogs: an entry could not be mapped".to_string());
                continue;
            };
            batch.items.push(tagged(
                item,
                "blogs",
                "indieblog",
                json!({ "deck": "blogs", "provider": "indieblog.page" }),
            ));
        }
        Ok(batch)
    }

    async fn fetch_curiosities(
        ctx: &FetchContext<'_>,
        samples: u64,
        language: &str,
    ) -> Result<DeckBatch, AdapterError> {
        let url = WIKI_RANDOM.replace("{language}", language);
        let mut batch = DeckBatch::default();
        let mut seen = HashSet::new();
        for _ in 0..samples {
            match ctx.client.get_json::<WikiSummary>(&url, &[]).await {
                Ok((summary, _)) => {
                    if let Some(item) = map_wikipedia(summary, language) {
                        if seen.insert(item.external_id.clone()) {
                            batch.items.push(item);
                        }
                    } else {
                        batch
                            .warnings
                            .push("curiosities: skipped an empty random article".to_string());
                    }
                }
                Err(error) => batch.warnings.push(format!("curiosities: {error}")),
            }
        }
        Ok(batch)
    }

    async fn fetch_tech(ctx: &FetchContext<'_>, samples: u64) -> Result<DeckBatch, AdapterError> {
        let (mut ids, _) = ctx.client.get_json::<Vec<i64>>(HN_TOP, &[]).await?;
        if ids.is_empty() {
            return Ok(DeckBatch {
                items: Vec::new(),
                warnings: vec!["tech: Hacker News returned no stories".to_string()],
            });
        }
        ids.shuffle(&mut rand::rng());
        let mut batch = DeckBatch::default();
        let mut seen = HashSet::new();
        let limit = samples.max(1) as usize;
        let max_attempts = (limit * 4).max(4);
        for id in ids.into_iter().take(max_attempts) {
            if batch.items.len() >= limit {
                break;
            }
            let url = HN_ITEM.replace("{id}", &id.to_string());
            match ctx.client.get_json::<HnItem>(&url, &[]).await {
                Ok((item, _)) => {
                    if let Some(item) = map_hn(item)
                        && seen.insert(item.external_id.clone())
                    {
                        batch.items.push(item);
                    }
                }
                Err(error) => batch.warnings.push(format!("tech: {error}")),
            }
        }
        Ok(batch)
    }

    async fn fetch_oldweb(ctx: &FetchContext<'_>, samples: u64) -> Result<DeckBatch, AdapterError> {
        let mut batch = DeckBatch::default();
        let mut seen = HashSet::new();
        let limit = samples.max(1) as usize;
        let max_attempts = (limit * 4).max(4);
        for _ in 0..max_attempts {
            if batch.items.len() >= limit {
                break;
            }
            let Some(query) = WIBY_QUERIES.choose(&mut rand::rng()).copied() else {
                continue;
            };
            let mut url = url::Url::parse(WIBY_JSON)
                .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
            url.query_pairs_mut().append_pair("q", query);
            match ctx
                .client
                .get_json::<Vec<WibyResult>>(url.as_str(), &[])
                .await
            {
                Ok((results, _)) => {
                    let Some(result) = results.choose(&mut rand::rng()) else {
                        batch
                            .warnings
                            .push(format!("oldweb: no results for `{query}`"));
                        continue;
                    };
                    if let Some(item) = map_wiby(result, query)
                        && seen.insert(item.external_id.clone())
                    {
                        batch.items.push(item);
                    }
                }
                Err(error) => batch.warnings.push(format!("oldweb: {error}")),
            }
        }
        Ok(batch)
    }
}

#[async_trait]
impl Adapter for WanderAdapter {
    fn kind(&self) -> &'static str {
        "wander"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let decks = parse_decks(config.get("decks"))?;
        let samples = optional_u64(config, "samples", 2);
        if !(1..=10).contains(&samples) {
            return Err(AdapterError::InvalidConfig(
                "samples must be between 1 and 10 per deck".to_string(),
            ));
        }
        let language = optional_text(config, "language")
            .unwrap_or_else(|| "en".to_string())
            .to_ascii_lowercase();
        if language.is_empty()
            || language.len() > 12
            || !language
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        {
            return Err(AdapterError::InvalidConfig(
                "language must be a short Wikipedia language code such as en or de".to_string(),
            ));
        }
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert(
                "decks".to_string(),
                Value::Array(decks.iter().cloned().map(Value::String).collect()),
            );
            object.insert("samples".to_string(), Value::Number(samples.into()));
            object.insert("language".to_string(), Value::String(language));
        }
        Ok(ValidatedConfig {
            config: normalized,
            host: "wander.local".to_string(),
            name: Some("Wander".to_string()),
            labels: vec!["wander".to_string(), "discovery".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let decks = parse_decks(ctx.config.get("decks"))?;
        let samples = optional_u64(ctx.config, "samples", 2).clamp(1, 10);
        let language = optional_text(ctx.config, "language").unwrap_or_else(|| "en".to_string());
        let mut items = Vec::new();
        let mut warnings = Vec::new();
        let mut succeeded = 0usize;
        for deck in decks {
            let result = match deck.as_str() {
                "blogs" => Self::fetch_blogs(ctx, samples).await,
                "curiosities" => Self::fetch_curiosities(ctx, samples, &language).await,
                "tech" => Self::fetch_tech(ctx, samples).await,
                "oldweb" => Self::fetch_oldweb(ctx, samples).await,
                _ => continue,
            };
            match result {
                Ok(batch) => {
                    succeeded += 1;
                    items.extend(batch.items);
                    warnings.extend(batch.warnings);
                }
                Err(error) => warnings.push(format!("{deck}: {error}")),
            }
        }
        if succeeded == 0 {
            return Err(AdapterError::Transient(format!(
                "all wander decks failed: {}",
                warnings.join("; ")
            )));
        }
        let mut seen = HashSet::new();
        items.retain(|item| seen.insert(item.external_id.clone()));
        items.truncate(ctx.max_items.max(1));
        Ok(FetchResult {
            items,
            warnings,
            ..FetchResult::default()
        })
    }

    fn default_interval_seconds(&self) -> u64 {
        6 * 60 * 60
    }

    fn min_interval_seconds(&self) -> u64 {
        30 * 60
    }
}

fn parse_decks(value: Option<&Value>) -> Result<Vec<String>, AdapterError> {
    let mut raw = Vec::new();
    match value {
        None => raw.extend(DEFAULT_DECKS.iter().map(|deck| (*deck).to_string())),
        Some(Value::Array(values)) => {
            for value in values {
                let deck = value.as_str().ok_or_else(|| {
                    AdapterError::InvalidConfig("wander decks must be strings".to_string())
                })?;
                raw.push(deck.to_string());
            }
        }
        Some(Value::String(value)) => {
            raw.extend(value.split(',').map(|deck| deck.trim().to_string()));
        }
        Some(_) => {
            return Err(AdapterError::InvalidConfig(
                "wander decks must be an array or comma-separated string".to_string(),
            ));
        }
    }
    let mut seen = HashSet::new();
    let mut decks = Vec::new();
    for raw_deck in raw {
        let deck = raw_deck.trim().to_ascii_lowercase();
        if deck.is_empty() {
            continue;
        }
        if !DECKS.contains(&deck.as_str()) {
            return Err(AdapterError::InvalidConfig(format!(
                "unknown wander deck `{deck}`; use {}",
                DECKS.join(", ")
            )));
        }
        if seen.insert(deck.clone()) {
            decks.push(deck);
        }
    }
    if decks.is_empty() {
        return Err(AdapterError::InvalidConfig(
            "select at least one wander deck".to_string(),
        ));
    }
    Ok(decks)
}

fn status_error(response: &HttpResponse) -> AdapterError {
    AdapterError::from(HttpError::Status {
        status: response.status,
        retry_after: response.retry_after.clone(),
    })
}

fn tagged(mut item: NormalizedItem, deck: &str, provider: &str, raw: Value) -> NormalizedItem {
    item.external_id = format!("wander-{deck}:{}", item.external_id);
    item.tags.retain(|tag| tag != "rss");
    item.tags.push("wander".to_string());
    item.tags.push(format!("wander-{deck}"));
    item.tags.push(provider.to_string());
    item.raw_json = Some(raw.to_string());
    item
}

fn map_wikipedia(summary: WikiSummary, language: &str) -> Option<NormalizedItem> {
    if summary.kind.as_deref() == Some("disambiguation") {
        return None;
    }
    let title = summary.title.trim().to_string();
    if title.is_empty() {
        return None;
    }
    let page_url = summary
        .content_urls
        .as_ref()
        .and_then(|urls| urls.desktop.as_ref())
        .map(|desktop| desktop.page.trim().to_string())
        .filter(|url| !url.is_empty())?;
    let body = if !summary.extract.trim().is_empty() {
        summary.extract.trim().to_string()
    } else {
        summary
            .description
            .clone()
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    if body.is_empty() {
        return None;
    }
    let mut media = Vec::new();
    if let Some(image) = summary
        .originalimage
        .clone()
        .or_else(|| summary.thumbnail.clone())
        && !image.source.trim().is_empty()
    {
        media.push(Media {
            url: image.source,
            preview_url: summary
                .thumbnail
                .as_ref()
                .map(|thumb| thumb.source.clone())
                .filter(|source| !source.is_empty()),
            kind: "image".to_string(),
            alt: Some(title.clone()),
            width: image.width,
            height: image.height,
        });
    }
    let external_id = summary
        .pageid
        .map(|pageid| format!("wander-curiosities:wikipedia:{language}:{pageid}"))
        .unwrap_or_else(|| format!("wander-curiosities:{page_url}"));
    Some(NormalizedItem {
        external_id,
        url: Some(page_url),
        dedupe_url: None,
        title,
        author: Some("Wikipedia".to_string()),
        author_url: Some(format!("https://{language}.wikipedia.org")),
        published_at: None,
        summary_html: Some(format!("<p>{}</p>", escape_html(&body))),
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: Some(body),
        language: Some(language.to_string()),
        tags: vec![
            "wikipedia".to_string(),
            "wander".to_string(),
            "wander-curiosities".to_string(),
        ],
        media,
        score: None,
        comments_count: None,
        raw_json: Some(
            json!({
                "deck": "curiosities",
                "provider": "wikipedia",
                "language": language,
            })
            .to_string(),
        ),
    })
}

fn map_hn(item: HnItem) -> Option<NormalizedItem> {
    if item.deleted || item.dead {
        return None;
    }
    if let Some(kind) = item.kind.as_deref()
        && !matches!(kind, "story" | "job" | "poll")
    {
        return None;
    }
    let title = item.title?;
    let url = item
        .url
        .clone()
        .or_else(|| Some(format!("https://news.ycombinator.com/item?id={}", item.id)));
    let author_url = item
        .by
        .as_ref()
        .map(|author| format!("https://news.ycombinator.com/user?id={author}"));
    let published_at = item
        .time
        .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0));
    Some(NormalizedItem {
        external_id: format!("wander-tech:hn:{}", item.id),
        url,
        dedupe_url: None,
        title,
        author: item.by,
        author_url,
        published_at,
        summary_html: item.text,
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: None,
        language: Some("en".to_string()),
        tags: vec![
            "hn".to_string(),
            "wander".to_string(),
            "wander-tech".to_string(),
        ],
        media: Vec::new(),
        score: item.score.map(|score| score as f64),
        comments_count: item.descendants,
        raw_json: Some(
            json!({
                "deck": "tech",
                "provider": "hackernews",
                "id": item.id,
            })
            .to_string(),
        ),
    })
}

fn map_wiby(result: &WibyResult, query: &str) -> Option<NormalizedItem> {
    let url = result.url.trim().to_string();
    if url.is_empty() {
        return None;
    }
    let host = url::Url::parse(&url)
        .ok()
        .and_then(|url| url.host_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "wiby.me".to_string());
    let title = result
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or(&host)
        .to_string();
    let snippet = result
        .snippet
        .as_deref()
        .map(str::trim)
        .filter(|snippet| !snippet.is_empty())
        .map(|snippet| format!("<p>{}</p>", escape_html(snippet)));
    Some(NormalizedItem {
        external_id: format!("wander-oldweb:{url}"),
        url: Some(url),
        dedupe_url: None,
        title,
        author: Some("Wiby".to_string()),
        author_url: Some("https://wiby.me".to_string()),
        published_at: None,
        summary_html: snippet,
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: None,
        language: Some("en".to_string()),
        tags: vec![
            "wiby".to_string(),
            "wander".to_string(),
            "wander-oldweb".to_string(),
        ],
        media: Vec::new(),
        score: None,
        comments_count: None,
        raw_json: Some(
            json!({
                "deck": "oldweb",
                "provider": "wiby",
                "query": query,
            })
            .to_string(),
        ),
    })
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_deck_lists() {
        assert_eq!(
            parse_decks(None).expect("default decks"),
            vec!["blogs", "curiosities", "tech"]
        );
        assert_eq!(
            parse_decks(Some(&json!("blogs, tech,blogs"))).expect("string decks"),
            vec!["blogs", "tech"]
        );
        assert_eq!(
            parse_decks(Some(&json!(["oldweb", "curiosities"]))).expect("array decks"),
            vec!["oldweb", "curiosities"]
        );
        assert!(parse_decks(Some(&json!("blogs,nope"))).is_err());
        assert!(parse_decks(Some(&json!([]))).is_err());
    }

    #[test]
    fn validates_and_normalizes_config() {
        let validated = WanderAdapter
            .validate(&json!({
                "decks": ["blogs", "tech"],
                "samples": 3,
                "language": "en"
            }))
            .expect("valid wander config");
        assert_eq!(validated.name.as_deref(), Some("Wander"));
        assert_eq!(validated.config["decks"], json!(["blogs", "tech"]));
        assert_eq!(validated.config["samples"], 3);
        assert!(validated.labels.contains(&"wander".to_string()));
        assert!(
            WanderAdapter
                .validate(&json!({ "decks": ["blogs"], "samples": 0 }))
                .is_err()
        );
        assert!(
            WanderAdapter
                .validate(&json!({ "decks": ["blogs"], "language": "en/us" }))
                .is_err()
        );
    }

    #[test]
    fn maps_a_wiby_result() {
        let item = map_wiby(
            &WibyResult {
                url: "https://example.com/garden".to_string(),
                title: Some("A garden".to_string()),
                snippet: Some("<script>bad</script> flowers".to_string()),
            },
            "gardens",
        )
        .expect("wiby item");
        assert_eq!(item.title, "A garden");
        assert_eq!(item.external_id, "wander-oldweb:https://example.com/garden");
        assert!(item.tags.contains(&"wander-oldweb".to_string()));
        assert!(!item.summary_html.unwrap_or_default().contains("<script>"));
    }

    #[test]
    fn maps_a_wikipedia_summary() {
        let summary: WikiSummary = serde_json::from_value(json!({
            "type": "standard",
            "title": "Garden",
            "pageid": 123,
            "extract": "A garden is a planned space.",
            "description": "Planned space for plants",
            "content_urls": { "desktop": { "page": "https://en.wikipedia.org/wiki/Garden" } },
            "thumbnail": {
                "source": "https://upload.wikimedia.org/garden.jpg",
                "width": 100,
                "height": 80
            }
        }))
        .expect("wiki summary");
        let item = map_wikipedia(summary, "en").expect("wiki item");
        assert_eq!(item.title, "Garden");
        assert_eq!(
            item.url.as_deref(),
            Some("https://en.wikipedia.org/wiki/Garden")
        );
        assert_eq!(item.external_id, "wander-curiosities:wikipedia:en:123");
        assert!(item.tags.contains(&"wander-curiosities".to_string()));
        assert_eq!(item.media.len(), 1);
    }

    #[test]
    fn escapes_wikipedia_text() {
        assert_eq!(escape_html("a & b < c"), "a &amp; b &lt; c");
    }
}
