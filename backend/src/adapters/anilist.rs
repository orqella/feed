use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Adapter, AdapterError, FetchContext, FetchMode, FetchResult, ValidatedConfig, optional_bool,
    optional_text,
};
use crate::model::{Media as ItemMedia, NormalizedItem};

const ANILIST_API: &str = "https://graphql.anilist.co";
const PER_PAGE: i64 = 50;
const FORMATS: &[&str] = &["TV", "TV_SHORT", "MOVIE", "OVA", "ONA", "SPECIAL", "MUSIC"];
const DEFAULT_FORMATS: &[&str] = &["TV", "TV_SHORT", "MOVIE", "OVA", "ONA", "SPECIAL"];

const QUERY_ANY: &str = r#"
query ($page: Int, $perPage: Int, $formats: [MediaFormat], $adult: Boolean) {
  Page(page: $page, perPage: $perPage) {
    pageInfo { hasNextPage }
    media(type: ANIME, sort: ID_DESC, format_in: $formats, isAdult: $adult) {
      id
      idMal
      title { romaji english native }
      description
      format
      status
      season
      seasonYear
      startDate { year month day }
      episodes
      duration
      countryOfOrigin
      isAdult
      averageScore
      popularity
      coverImage { extraLarge large medium }
      siteUrl
      studios { nodes { name isAnimationStudio } }
      externalLinks { site url type }
    }
  }
}
"#;

const QUERY_JAPAN: &str = r#"
query ($page: Int, $perPage: Int, $formats: [MediaFormat], $adult: Boolean, $country: CountryCode) {
  Page(page: $page, perPage: $perPage) {
    pageInfo { hasNextPage }
    media(type: ANIME, sort: ID_DESC, format_in: $formats, isAdult: $adult, countryOfOrigin: $country) {
      id
      idMal
      title { romaji english native }
      description
      format
      status
      season
      seasonYear
      startDate { year month day }
      episodes
      duration
      countryOfOrigin
      isAdult
      averageScore
      popularity
      coverImage { extraLarge large medium }
      siteUrl
      studios { nodes { name isAnimationStudio } }
      externalLinks { site url type }
    }
  }
}
"#;

pub struct AniListAdapter;

struct AniListConfig {
    formats: Vec<String>,
    include_adult: bool,
    country: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphqlResponse {
    #[serde(default)]
    data: Option<GraphqlData>,
    #[serde(default)]
    errors: Vec<GraphqlError>,
}

#[derive(Debug, Deserialize)]
struct GraphqlError {
    #[serde(default)]
    message: String,
}

#[derive(Debug, Deserialize)]
struct GraphqlData {
    #[serde(rename = "Page")]
    page: PageData,
}

#[derive(Debug, Deserialize)]
struct PageData {
    #[serde(rename = "pageInfo")]
    page_info: PageInfo,
    #[serde(default)]
    media: Vec<Media>,
}

#[derive(Debug, Deserialize)]
struct PageInfo {
    #[serde(default, rename = "hasNextPage")]
    has_next_page: bool,
}

#[derive(Debug, Deserialize)]
struct Media {
    id: i64,
    #[serde(default, rename = "idMal")]
    id_mal: Option<i64>,
    title: MediaTitle,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    season: Option<String>,
    #[serde(default, rename = "seasonYear")]
    season_year: Option<i32>,
    #[serde(default, rename = "startDate")]
    start_date: Option<FuzzyDate>,
    #[serde(default)]
    episodes: Option<i32>,
    #[serde(default)]
    duration: Option<i32>,
    #[serde(default, rename = "countryOfOrigin")]
    country_of_origin: Option<String>,
    #[serde(default, rename = "isAdult")]
    is_adult: bool,
    #[serde(default, rename = "averageScore")]
    average_score: Option<i32>,
    #[serde(default)]
    popularity: Option<i32>,
    #[serde(default, rename = "coverImage")]
    cover_image: Option<CoverImage>,
    #[serde(default, rename = "siteUrl")]
    site_url: Option<String>,
    #[serde(default)]
    studios: Option<Studios>,
    #[serde(default, rename = "externalLinks")]
    external_links: Vec<ExternalLink>,
}

#[derive(Debug, Default, Deserialize)]
struct MediaTitle {
    #[serde(default)]
    romaji: Option<String>,
    #[serde(default)]
    english: Option<String>,
    #[serde(default)]
    native: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct FuzzyDate {
    #[serde(default)]
    year: Option<i32>,
    #[serde(default)]
    month: Option<i32>,
    #[serde(default)]
    day: Option<i32>,
}

#[derive(Debug, Default, Deserialize)]
struct CoverImage {
    #[serde(default, rename = "extraLarge")]
    extra_large: Option<String>,
    #[serde(default)]
    large: Option<String>,
    #[serde(default)]
    medium: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Studios {
    #[serde(default)]
    nodes: Vec<Studio>,
}

#[derive(Debug, Deserialize)]
struct Studio {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "isAnimationStudio")]
    is_animation_studio: bool,
}

#[derive(Debug, Deserialize)]
struct ExternalLink {
    #[serde(default)]
    site: String,
    #[serde(default)]
    url: String,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

#[async_trait]
impl Adapter for AniListAdapter {
    fn kind(&self) -> &'static str {
        "anilist"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let parsed = parse_config(config)?;
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert(
                "formats".to_string(),
                Value::Array(parsed.formats.iter().cloned().map(Value::String).collect()),
            );
            object.insert(
                "include_adult".to_string(),
                Value::Bool(parsed.include_adult),
            );
            object.insert(
                "country".to_string(),
                Value::String(parsed.country.clone().unwrap_or_else(|| "any".to_string())),
            );
        }
        Ok(ValidatedConfig {
            config: normalized,
            host: "graphql.anilist.co".to_string(),
            name: Some("AniList · New anime".to_string()),
            labels: vec!["anilist".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let config = parse_config(ctx.config)?;
        match ctx.mode {
            FetchMode::Scheduled => fetch_scheduled(ctx, &config).await,
            FetchMode::Backfill => fetch_backfill(ctx, &config).await,
        }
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

async fn fetch_scheduled(
    ctx: &FetchContext<'_>,
    config: &AniListConfig,
) -> Result<FetchResult, AdapterError> {
    let last_id = cursor_last_id(ctx.cursor);
    let baseline = last_id == 0;
    let mut page = 1i64;
    let mut media = Vec::new();
    let mut last_has_next;
    loop {
        let data = fetch_page(ctx, config, page).await?;
        last_has_next = data.page_info.has_next_page;
        let page_media = data.media;
        if page_media.is_empty() {
            break;
        }
        let all_new = page_media.iter().all(|entry| entry.id > last_id);
        if baseline {
            media.extend(page_media);
        } else {
            media.extend(page_media.into_iter().filter(|entry| entry.id > last_id));
        }
        if baseline || !all_new || !last_has_next || page >= 10 {
            break;
        }
        page += 1;
    }
    let max_id = media.iter().map(|entry| entry.id).max().unwrap_or(last_id);
    let items = media
        .iter()
        .filter_map(|entry| map_media(entry, FetchMode::Scheduled))
        .take(ctx.max_items)
        .collect();
    let next_cursor = (max_id > 0).then(|| json!({ "last_id": max_id }));
    let next_backfill = if ctx.backfill.is_none() && last_has_next {
        Some(json!({ "page": page + 1 }))
    } else {
        None
    };
    Ok(FetchResult {
        items,
        next_cursor,
        next_backfill,
        ..FetchResult::default()
    })
}

async fn fetch_backfill(
    ctx: &FetchContext<'_>,
    config: &AniListConfig,
) -> Result<FetchResult, AdapterError> {
    let last_id = cursor_last_id(ctx.cursor);
    let page = backfill_page(ctx.backfill).unwrap_or(2);
    let data = fetch_page(ctx, config, page).await?;
    let media = data
        .media
        .into_iter()
        .filter(|entry| last_id == 0 || entry.id < last_id)
        .collect::<Vec<_>>();
    let mut items = media
        .iter()
        .filter_map(|entry| map_media(entry, FetchMode::Backfill))
        .collect::<Vec<_>>();
    items.sort_by_key(|item| std::cmp::Reverse(item.published_at));
    items.truncate(ctx.max_items);
    let next_cursor = (last_id > 0).then(|| json!({ "last_id": last_id }));
    let next_backfill = if data.page_info.has_next_page {
        Some(json!({ "page": page + 1 }))
    } else {
        None
    };
    Ok(FetchResult {
        items,
        next_cursor,
        next_backfill,
        ..FetchResult::default()
    })
}

async fn fetch_page(
    ctx: &FetchContext<'_>,
    config: &AniListConfig,
    page: i64,
) -> Result<PageData, AdapterError> {
    let query = if config.country.is_some() {
        QUERY_JAPAN
    } else {
        QUERY_ANY
    };
    let mut variables = json!({
        "page": page,
        "perPage": PER_PAGE,
        "formats": config.formats,
        "adult": config.include_adult,
    });
    if let Some(country) = config.country.as_deref() {
        variables["country"] = Value::String(country.to_string());
    }
    let response = ctx
        .client
        .post_json(
            ANILIST_API,
            &json!({ "query": query, "variables": variables }),
            5 * 1024 * 1024,
        )
        .await?;
    if response.status == 429 {
        return Err(AdapterError::RateLimited {
            message: "AniList rate limit reached".to_string(),
            retry_after: response.retry_after.clone(),
        });
    }
    if !response.is_success() {
        let message = graphql_error_message(&response.body)
            .unwrap_or_else(|| format!("AniList returned HTTP {}", response.status));
        return match response.status {
            401 | 403 => Err(AdapterError::Auth(message)),
            500..=599 => Err(AdapterError::Transient(message)),
            _ => Err(AdapterError::Permanent(message)),
        };
    }
    let parsed: GraphqlResponse = serde_json::from_slice(&response.body)
        .map_err(|error| AdapterError::Parse(error.to_string()))?;
    if !parsed.errors.is_empty() {
        return Err(AdapterError::Permanent(
            parsed
                .errors
                .into_iter()
                .map(|error| error.message)
                .filter(|message| !message.trim().is_empty())
                .collect::<Vec<_>>()
                .join("; "),
        ));
    }
    parsed
        .data
        .map(|data| data.page)
        .ok_or_else(|| AdapterError::Parse("AniList response had no data".to_string()))
}

fn graphql_error_message(body: &[u8]) -> Option<String> {
    let parsed: GraphqlResponse = serde_json::from_slice(body).ok()?;
    let message = parsed
        .errors
        .into_iter()
        .map(|error| error.message)
        .filter(|message| !message.trim().is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    (!message.is_empty()).then_some(message)
}

fn parse_config(config: &Value) -> Result<AniListConfig, AdapterError> {
    let formats = parse_formats(config.get("formats"))?;
    let include_adult = optional_bool(config, "include_adult", false);
    let country = optional_text(config, "country")
        .unwrap_or_else(|| "any".to_string())
        .to_ascii_lowercase();
    let country = match country.as_str() {
        "any" | "" => None,
        "jp" | "japan" => Some("JP".to_string()),
        other => {
            return Err(AdapterError::InvalidConfig(format!(
                "unknown AniList country `{other}`; use any or JP"
            )));
        }
    };
    Ok(AniListConfig {
        formats,
        include_adult,
        country,
    })
}

fn parse_formats(value: Option<&Value>) -> Result<Vec<String>, AdapterError> {
    let mut raw = Vec::new();
    match value {
        None => raw.extend(DEFAULT_FORMATS.iter().map(|format| (*format).to_string())),
        Some(Value::Array(values)) => {
            for value in values {
                let format = value.as_str().ok_or_else(|| {
                    AdapterError::InvalidConfig("AniList formats must be strings".to_string())
                })?;
                raw.push(format.to_string());
            }
        }
        Some(Value::String(value)) => {
            raw.extend(value.split(',').map(|format| format.trim().to_string()));
        }
        Some(_) => {
            return Err(AdapterError::InvalidConfig(
                "AniList formats must be an array or comma-separated string".to_string(),
            ));
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut formats = Vec::new();
    for raw_format in raw {
        let format = raw_format.trim().to_ascii_uppercase().replace('-', "_");
        if format.is_empty() {
            continue;
        }
        if !FORMATS.contains(&format.as_str()) {
            return Err(AdapterError::InvalidConfig(format!(
                "unknown AniList format `{format}`"
            )));
        }
        if seen.insert(format.clone()) {
            formats.push(format);
        }
    }
    if formats.is_empty() {
        return Err(AdapterError::InvalidConfig(
            "select at least one AniList format".to_string(),
        ));
    }
    Ok(formats)
}

fn cursor_last_id(cursor: Option<&Value>) -> i64 {
    cursor
        .and_then(|value| value.get("last_id"))
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0)
}

fn backfill_page(cursor: Option<&Value>) -> Option<i64> {
    cursor
        .and_then(|value| value.get("page"))
        .and_then(Value::as_i64)
        .filter(|page| *page > 0)
}

fn map_media(media: &Media, mode: FetchMode) -> Option<NormalizedItem> {
    if media.id <= 0 {
        return None;
    }
    let title = media
        .title
        .english
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            media
                .title
                .romaji
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .or_else(|| {
            media
                .title
                .native
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("AniList #{}", media.id));
    let url = media
        .site_url
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| format!("https://anilist.co/anime/{}", media.id));
    let mal_url = media
        .id_mal
        .map(|id| format!("https://myanimelist.net/anime/{id}"));
    let mut content_html = media
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_default()
        .to_string();
    if let Some(mal_url) = mal_url.as_deref() {
        if !content_html.is_empty() {
            content_html.push_str("<br><br>");
        }
        content_html.push_str(&format!(
            "<p><a href=\"{mal_url}\" target=\"_blank\" rel=\"noopener noreferrer\">MyAnimeList</a></p>"
        ));
    }
    let published_at = match mode {
        FetchMode::Scheduled => None,
        FetchMode::Backfill => media.start_date.as_ref().and_then(fuzzy_date_to_datetime),
    };
    let author = media.studios.as_ref().and_then(|studios| {
        studios
            .nodes
            .iter()
            .find(|studio| studio.is_animation_studio && !studio.name.trim().is_empty())
            .map(|studio| studio.name.trim().to_string())
    });
    let media_item = media.cover_image.as_ref().and_then(|cover| {
        let url = cover
            .extra_large
            .as_deref()
            .or(cover.large.as_deref())
            .or(cover.medium.as_deref())
            .filter(|value| !value.trim().is_empty())?;
        let preview = cover
            .medium
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map(ToOwned::to_owned);
        Some(ItemMedia {
            url: url.to_string(),
            preview_url: preview,
            kind: "image".to_string(),
            alt: Some(title.clone()),
            width: None,
            height: None,
        })
    });
    let mut tags = vec!["anime".to_string(), "anilist".to_string()];
    if let Some(format) = media.format.as_deref() {
        tags.push(format!("anilist-{}", slug(format)));
    }
    if let Some(status) = media.status.as_deref() {
        tags.push(format!("anilist-{}", status_slug(status)));
    }
    if media.is_adult {
        tags.push("anilist-mature".to_string());
    }
    Some(NormalizedItem {
        external_id: format!("anilist:{}", media.id),
        url: Some(url),
        dedupe_url: mal_url.clone(),
        title,
        author,
        author_url: None,
        published_at,
        summary_html: None,
        content_warning: media.is_adult.then(|| "Mature".to_string()),
        sensitive_media: media.is_adult,
        content_html: (!content_html.is_empty()).then_some(content_html),
        content_text: None,
        language: None,
        tags,
        media: media_item.into_iter().collect(),
        score: None,
        comments_count: None,
        raw_json: Some(
            json!({
                "provider": "anilist",
                "anilist_id": media.id,
                "mal_id": media.id_mal,
                "mal_url": mal_url,
                "format": media.format,
                "status": media.status,
                "season": media.season,
                "season_year": media.season_year,
                "episodes": media.episodes,
                "duration": media.duration,
                "country": media.country_of_origin,
                "average_score": media.average_score,
                "popularity": media.popularity,
                "external_links": media
                    .external_links
                    .iter()
                    .map(|link| json!({ "site": link.site, "url": link.url, "type": link.kind }))
                    .collect::<Vec<_>>(),
            })
            .to_string(),
        ),
    })
}

fn fuzzy_date_to_datetime(date: &FuzzyDate) -> Option<DateTime<Utc>> {
    let year = date.year?;
    let month = date.month.unwrap_or(1).clamp(1, 12) as u32;
    let day = date.day.unwrap_or(1).clamp(1, 28) as u32;
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0).single()
}

fn slug(value: &str) -> String {
    value.trim().to_ascii_lowercase().replace('_', "-")
}

fn status_slug(status: &str) -> String {
    match status.trim().to_ascii_uppercase().as_str() {
        "NOT_YET_RELEASED" => "upcoming".to_string(),
        "RELEASING" => "airing".to_string(),
        "FINISHED" => "finished".to_string(),
        "CANCELLED" => "cancelled".to_string(),
        "HIATUS" => "hiatus".to_string(),
        other => slug(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_formats_and_country() {
        let config = parse_config(&json!({
            "formats": ["tv", "TV_SHORT", "movie"],
            "include_adult": true,
            "country": "jp"
        }))
        .expect("config");
        assert_eq!(config.formats, vec!["TV", "TV_SHORT", "MOVIE"]);
        assert!(config.include_adult);
        assert_eq!(config.country.as_deref(), Some("JP"));
        assert!(parse_config(&json!({ "formats": ["TV", "nope"] })).is_err());
        assert!(parse_config(&json!({ "formats": [] })).is_err());
    }

    #[test]
    fn maps_media_with_a_mal_link() {
        let media: Media = serde_json::from_value(json!({
            "id": 220827,
            "idMal": 65680,
            "title": { "romaji": "Ogami Tsumiki to Kinichijou.", "english": null },
            "description": "A description.<br><br>Second paragraph.",
            "format": "TV",
            "status": "NOT_YET_RELEASED",
            "season": null,
            "seasonYear": null,
            "startDate": { "year": 2027, "month": 1, "day": 10 },
            "episodes": null,
            "duration": null,
            "countryOfOrigin": "JP",
            "isAdult": false,
            "averageScore": null,
            "popularity": 1408,
            "coverImage": {
                "extraLarge": "https://example.com/cover.jpg",
                "large": "https://example.com/cover-large.jpg",
                "medium": "https://example.com/cover-medium.jpg"
            },
            "siteUrl": "https://anilist.co/anime/220827",
            "studios": { "nodes": [{ "name": "A-1 Pictures", "isAnimationStudio": true }] },
            "externalLinks": []
        }))
        .expect("media");
        let item = map_media(&media, FetchMode::Backfill).expect("item");
        assert_eq!(item.external_id, "anilist:220827");
        assert_eq!(
            item.dedupe_url.as_deref(),
            Some("https://myanimelist.net/anime/65680")
        );
        assert!(
            item.content_html
                .as_deref()
                .unwrap_or("")
                .contains("MyAnimeList")
        );
        assert!(item.tags.contains(&"anilist-upcoming".to_string()));
        assert!(item.tags.contains(&"anilist-tv".to_string()));
        assert_eq!(item.author.as_deref(), Some("A-1 Pictures"));
        assert!(item.published_at.is_some());
    }

    #[test]
    fn scheduled_items_use_fetch_time_and_backfill_uses_start_date() {
        let media: Media = serde_json::from_value(json!({
            "id": 1,
            "idMal": null,
            "title": { "romaji": "Example" },
            "startDate": { "year": 2020, "month": 4, "day": 2 },
            "coverImage": null,
            "externalLinks": []
        }))
        .expect("media");
        assert!(
            map_media(&media, FetchMode::Scheduled)
                .unwrap()
                .published_at
                .is_none()
        );
        assert!(
            map_media(&media, FetchMode::Backfill)
                .unwrap()
                .published_at
                .is_some()
        );
    }

    #[test]
    fn pipeline_mapping_matches_anilist_core_fields() {
        let value = json!({
            "id": 220827,
            "idMal": 65680,
            "title": { "romaji": "Example", "english": null },
            "description": "A description.",
            "format": "TV",
            "status": "FINISHED",
            "startDate": { "year": 2020, "month": 4, "day": 2 },
            "isAdult": false,
            "coverImage": {
                "extraLarge": "https://example.com/cover.jpg",
                "medium": "https://example.com/cover-medium.jpg"
            },
            "siteUrl": "https://anilist.co/anime/220827",
            "studios": { "nodes": [{ "name": "A-1 Pictures", "isAnimationStudio": true }] },
            "externalLinks": []
        });
        let old_media: Media = serde_json::from_value(value.clone()).expect("old media");
        let old = map_media(&old_media, FetchMode::Scheduled).expect("old mapping");
        let template = crate::pipeline::templates::template("anilist").expect("template");
        let pipeline = (template.build)(&json!({})).expect("pipeline");
        let mapping = pipeline
            .steps
            .iter()
            .find_map(|step| match step {
                crate::pipeline::schema::Step::Map(step) => Some(&step.mapping),
                _ => None,
            })
            .expect("map step");
        let (items, _) = crate::pipeline::mapping::map_items(
            &[value],
            mapping,
            "https://graphql.anilist.co",
            10,
        );
        let new = items.first().expect("pipeline item");
        assert_eq!(new.external_id, old.external_id);
        assert_eq!(new.title, old.title);
        assert_eq!(new.url, old.url);
        assert_eq!(new.dedupe_url, old.dedupe_url);
        assert_eq!(new.author, old.author);
        assert_eq!(new.sensitive_media, old.sensitive_media);
        assert_eq!(new.media.len(), old.media.len());
        assert_eq!(new.media[0].url, old.media[0].url);
        assert_eq!(new.media[0].preview_url, old.media[0].preview_url);
    }
}
