use serde::Serialize;
use serde_json::{Value, json};
use url::Url;

use crate::{
    catalog::{FieldOption, SourceField},
    pipeline::{
        PipelineError,
        filter::{Condition, FilterMode, Operator},
        mapping::Mapping,
        schema::{
            Compare, ContentMode, Direction, ExpandStep, FeedStep, FilterStep, HighWaterUpdate,
            HttpMethod, HttpStep, Limits, MapStep, Output, Pagination, PaginationKind, ParseMode,
            Pipeline, Step,
        },
    },
};

/// A built-in pipeline example. Templates are editing metadata and starting
/// points only; the pipeline document is the source of truth.
pub struct PipelineTemplate {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub family: &'static str,
    pub content_mode: ContentMode,
    pub default_interval_seconds: u64,
    pub min_interval_seconds: u64,
    pub supports_backfill: bool,
    pub fields: Vec<SourceField>,
    pub build: fn(&Value) -> Result<Pipeline, PipelineError>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PipelineTemplateMeta {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub family: &'static str,
    pub content_mode: ContentMode,
    pub default_interval_seconds: u64,
    pub min_interval_seconds: u64,
    pub supports_backfill: bool,
    pub fields: Vec<SourceField>,
}

pub fn template_meta() -> Vec<PipelineTemplateMeta> {
    templates()
        .into_iter()
        .map(|template| PipelineTemplateMeta {
            id: template.id,
            label: template.label,
            description: template.description,
            family: template.family,
            content_mode: template.content_mode,
            default_interval_seconds: template.default_interval_seconds,
            min_interval_seconds: template.min_interval_seconds,
            supports_backfill: template.supports_backfill,
            fields: template.fields,
        })
        .collect()
}

pub fn templates() -> Vec<PipelineTemplate> {
    vec![
        PipelineTemplate {
            id: "json",
            label: "JSON API",
            description: "Map a public JSON endpoint into feed items.",
            family: "Web APIs",
            content_mode: ContentMode::Article,
            default_interval_seconds: 1800,
            min_interval_seconds: 600,
            supports_backfill: false,
            fields: vec![
                text_field("url", "API URL", true, "https://example.com/api/items"),
                json_field(
                    "mapping",
                    "Field mapping",
                    "Optional JSON mapping: items, id, title, url, published, author, summary, content, tags, media.",
                ),
            ],
            build: build_json,
        },
        PipelineTemplate {
            id: "rss",
            label: "RSS / Atom / JSON Feed",
            description: "Read any public feed URL.",
            family: "Feeds",
            content_mode: ContentMode::Article,
            default_interval_seconds: 1800,
            min_interval_seconds: 600,
            supports_backfill: false,
            fields: vec![text_field(
                "url",
                "Feed URL",
                true,
                "https://example.com/feed.xml",
            )],
            build: build_rss,
        },
        PipelineTemplate {
            id: "huggingface",
            label: "Hugging Face",
            description: "Trending models, datasets, spaces, or daily papers.",
            family: "Research",
            content_mode: ContentMode::Article,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            supports_backfill: true,
            fields: vec![
                select_field(
                    "mode",
                    "Mode",
                    "models",
                    &[
                        ("models", "Trending models"),
                        ("datasets", "Trending datasets"),
                        ("spaces", "Trending spaces"),
                        ("daily_papers", "Daily papers"),
                    ],
                ),
                text_field("query", "Search query", false, "agents"),
                number_field("limit", "Limit", 50),
            ],
            build: build_huggingface,
        },
        PipelineTemplate {
            id: "anilist",
            label: "AniList",
            description: "New anime entries with high-water and backfill paging.",
            family: "Anime",
            content_mode: ContentMode::Article,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            supports_backfill: true,
            fields: vec![
                checks_field(
                    "formats",
                    "Formats",
                    &[
                        ("TV", "TV"),
                        ("TV_SHORT", "TV short"),
                        ("MOVIE", "Movie"),
                        ("OVA", "OVA"),
                        ("ONA", "ONA"),
                        ("SPECIAL", "Special"),
                        ("MUSIC", "Music video"),
                    ],
                    &["TV", "TV_SHORT", "MOVIE", "OVA", "ONA", "SPECIAL"],
                ),
                select_field(
                    "country",
                    "Country",
                    "any",
                    &[("any", "Any country"), ("JP", "Japan only")],
                ),
                boolean_field("include_adult", "Include mature entries", false),
            ],
            build: build_anilist,
        },
        PipelineTemplate {
            id: "hackernews",
            label: "Hacker News",
            description: "Top, new, best, Ask, Show, Jobs, or an Algolia search.",
            family: "News",
            content_mode: ContentMode::Article,
            default_interval_seconds: 300,
            min_interval_seconds: 120,
            supports_backfill: false,
            fields: vec![
                select_field(
                    "list",
                    "List",
                    "top",
                    &[
                        ("top", "Top"),
                        ("new", "New"),
                        ("best", "Best"),
                        ("ask", "Ask HN"),
                        ("show", "Show HN"),
                        ("jobs", "Jobs"),
                    ],
                ),
                text_field("query", "Search query", false, "rust compiler"),
            ],
            build: build_hackernews,
        },
    ]
}

pub fn template(id: &str) -> Option<PipelineTemplate> {
    templates().into_iter().find(|template| template.id == id)
}

fn build_json(params: &Value) -> Result<Pipeline, PipelineError> {
    let url = required_text(params, "url")?;
    let mapping = match params.get("mapping") {
        Some(value) => {
            Mapping::from_value(value).map_err(|error| PipelineError::Invalid(error.to_string()))?
        }
        None => Mapping::default(),
    };
    let pagination = mapping
        .next_url
        .as_ref()
        .map(|next_url| Pagination {
            kind: PaginationKind::NextUrl,
            from: Some("page".to_string()),
            path: Some(next_url.clone()),
            ..Pagination::default()
        })
        .unwrap_or_default();
    let pipeline = Pipeline {
        steps: vec![
            Step::Http(HttpStep {
                id: "page".to_string(),
                method: HttpMethod::Get,
                url,
                query: json!({}),
                body: None,
                auth: None,
                parse: ParseMode::Json,
                max_bytes: None,
            }),
            Step::Map(MapStep {
                id: "items".to_string(),
                from: "page".to_string(),
                mapping,
            }),
        ],
        pagination,
        output: Output {
            content_mode: ContentMode::Article,
        },
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn build_rss(params: &Value) -> Result<Pipeline, PipelineError> {
    let url = required_text(params, "url")?;
    let pipeline = Pipeline {
        steps: vec![Step::Feed(FeedStep {
            id: "items".to_string(),
            url,
            max_bytes: None,
        })],
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn build_hackernews(params: &Value) -> Result<Pipeline, PipelineError> {
    let query = params
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());

    if let Some(query) = query {
        let mut url = Url::parse("https://hn.algolia.com/api/v1/search")
            .map_err(|error| PipelineError::Invalid(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("tags", "story")
            .append_pair("query", query)
            .append_pair("hitsPerPage", "50");
        let mapping = hf_mapping(json!({
            "id": "objectID",
            "title": "title",
            "url": "url",
            "published": "created_at",
            "author": "author",
            "summary": "story_text",
            "score": "points",
            "comments": "num_comments",
            "static_tags": ["hn", "search"]
        }))?;
        let pipeline = Pipeline {
            steps: vec![
                Step::Http(HttpStep {
                    id: "page".to_string(),
                    method: HttpMethod::Get,
                    url: url.to_string(),
                    query: json!({}),
                    body: None,
                    auth: None,
                    parse: ParseMode::Json,
                    max_bytes: None,
                }),
                Step::Map(MapStep {
                    id: "items".to_string(),
                    from: "page".to_string(),
                    mapping,
                }),
            ],
            limits: Limits {
                max_items: 50,
                ..Limits::default()
            },
            ..Pipeline::default()
        };
        pipeline.validate()?;
        return Ok(pipeline);
    }

    let list = params.get("list").and_then(Value::as_str).unwrap_or("top");
    let endpoint = match list {
        "top" => "topstories",
        "new" => "newstories",
        "best" => "beststories",
        "ask" => "askstories",
        "show" => "showstories",
        "jobs" => "jobstories",
        _ => {
            return Err(PipelineError::Invalid(format!(
                "unknown Hacker News list `{list}`"
            )));
        }
    };
    let mapping = hf_mapping(json!({
        "id": "id",
        "title": "title",
        "url": "url",
        "published": "time",
        "author": "by",
        "score": "score",
        "comments": "descendants",
        "static_tags": ["hn", list]
    }))?;
    let pipeline = Pipeline {
        steps: vec![
            Step::Http(HttpStep {
                id: "ids".to_string(),
                method: HttpMethod::Get,
                url: format!("https://hacker-news.firebaseio.com/v0/{endpoint}.json"),
                query: json!({}),
                body: None,
                auth: None,
                parse: ParseMode::Json,
                max_bytes: None,
            }),
            Step::Expand(ExpandStep {
                id: "stories".to_string(),
                from: "ids".to_string(),
                url: "https://hacker-news.firebaseio.com/v0/item/{item}.json".to_string(),
                concurrency: 4,
                max_items: Some(40),
                skip_nulls: true,
            }),
            Step::Filter(FilterStep {
                id: "stories_filtered".to_string(),
                from: "stories".to_string(),
                conditions: vec![Condition {
                    path: "type".to_string(),
                    op: Operator::In,
                    value: json!(["story", "job", "poll"]),
                    case_insensitive: false,
                }],
                mode: FilterMode::All,
            }),
            Step::Map(MapStep {
                id: "items".to_string(),
                from: "stories_filtered".to_string(),
                mapping,
            }),
        ],
        limits: Limits {
            max_items: 40,
            max_fanout: 40,
            ..Limits::default()
        },
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn build_huggingface(params: &Value) -> Result<Pipeline, PipelineError> {
    let mode = params
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("models");
    if !matches!(mode, "models" | "datasets" | "spaces" | "daily_papers") {
        return Err(PipelineError::Invalid(format!(
            "unknown Hugging Face mode `{mode}`"
        )));
    }
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .clamp(1, 100);
    let query = params
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());

    if mode == "daily_papers" {
        let mapping = hf_mapping(json!({
            "id": "paper.id",
            "title": "paper.title",
            "url_template": "https://huggingface.co/papers/{paper.id}",
            "dedupe_url_template": "https://arxiv.org/abs/{paper.id}",
            "published": "publishedAt",
            "author": "paper.authors.0.name",
            "author_url": "paper.project_page",
            "content": "paper.summary",
            "content_format": "text",
            "tags": "paper.ai_keywords",
            "media": "thumbnail",
            "score": "paper.upvotes",
            "comments": "numComments",
            "static_tags": ["paper", "huggingface"]
        }))?;
        let pagination = Pagination {
            kind: PaginationKind::Date,
            from: Some("page".to_string()),
            param: Some("date".to_string()),
            cursor: Some("paper.submittedOnDailyAt".to_string()),
            cursor_key: Some("date".to_string()),
            step_days: Some(-1),
            ..Pagination::default()
        };
        let pipeline = Pipeline {
            steps: vec![
                Step::Http(HttpStep {
                    id: "page".to_string(),
                    method: HttpMethod::Get,
                    url: "https://huggingface.co/api/daily_papers".to_string(),
                    query: json!({ "limit": limit, "date": "{date}" }),
                    body: None,
                    auth: None,
                    parse: ParseMode::Json,
                    max_bytes: None,
                }),
                Step::Map(MapStep {
                    id: "items".to_string(),
                    from: "page".to_string(),
                    mapping,
                }),
            ],
            pagination: pagination.clone(),
            backfill: pagination,
            limits: Limits {
                max_items: limit as usize,
                ..Limits::default()
            },
            ..Pipeline::default()
        };
        pipeline.validate()?;
        return Ok(pipeline);
    }

    let path = match mode {
        "datasets" => "datasets",
        "spaces" => "spaces",
        _ => "models",
    };
    let mapping = hf_mapping(json!({
        "id": "id",
        "title": "id",
        "url_template": format!("https://huggingface.co/{path}/{{id}}"),
        "published": "createdAt",
        "author": "id",
        "tags": "tags",
        "score": "trendingScore",
        "static_tags": [path, "huggingface"]
    }))?;
    let mut query_params = json!({
        "sort": "trendingScore",
        "direction": "-1",
        "limit": limit,
    });
    if let Some(search) = query
        && let Value::Object(map) = &mut query_params
    {
        map.insert("search".to_string(), Value::String(search.to_string()));
    }
    let pipeline = Pipeline {
        steps: vec![
            Step::Http(HttpStep {
                id: "page".to_string(),
                method: HttpMethod::Get,
                url: format!("https://huggingface.co/api/{path}"),
                query: query_params,
                body: None,
                auth: None,
                parse: ParseMode::Json,
                max_bytes: None,
            }),
            Step::Map(MapStep {
                id: "items".to_string(),
                from: "page".to_string(),
                mapping,
            }),
        ],
        output: Output {
            content_mode: ContentMode::Article,
        },
        limits: Limits {
            max_items: limit as usize,
            ..Limits::default()
        },
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn build_anilist(params: &Value) -> Result<Pipeline, PipelineError> {
    let formats = parse_formats(params.get("formats"))?;
    let country = params
        .get("country")
        .and_then(Value::as_str)
        .unwrap_or("any")
        .to_ascii_lowercase();
    let country = match country.as_str() {
        "any" | "" => None,
        "jp" | "japan" => Some("JP"),
        other => {
            return Err(PipelineError::Invalid(format!(
                "unknown AniList country `{other}`"
            )));
        }
    };
    let include_adult = params
        .get("include_adult")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let query = if country.is_some() {
        ANILIST_QUERY_JAPAN
    } else {
        ANILIST_QUERY_ANY
    };
    let query = escape_template_braces(query);
    let mut variables = json!({
        "page": "{page}",
        "perPage": 50,
        "formats": formats,
        "adult": include_adult
    });
    if let Some(country) = country {
        variables["country"] = Value::String(country.to_string());
    }
    let mapping = hf_mapping(json!({
        "items": "data.Page.media",
        "id_template": "anilist:{id}",
        "title_fallbacks": ["title.english", "title.romaji", "title.native"],
        "url_template": "https://anilist.co/anime/{id}",
        "dedupe_url_template": "https://myanimelist.net/anime/{idMal}",
        "content": "description",
        "content_format": "html",
        "author": "studios.nodes.0.name",
        "media": "coverImage",
        "media_url": "extraLarge",
        "media_preview": "medium",
        "content_warning": "isAdult",
        "sensitive_media": "isAdult",
        "static_tags": ["anime", "anilist"]
    }))?;
    let scheduled = Pagination {
        kind: PaginationKind::HighWater,
        from: Some("page".to_string()),
        param: Some("page".to_string()),
        path: Some("id".to_string()),
        cursor_key: Some("last_id".to_string()),
        direction: Some(Direction::Asc),
        compare: Some(Compare::Number),
        update: Some(HighWaterUpdate::Max),
        has_more: Some("data.Page.pageInfo.hasNextPage".to_string()),
        max_pages: Some(10),
        ..Pagination::default()
    };
    let backfill = Pagination {
        start: Some(2),
        direction: Some(Direction::Desc),
        update: Some(HighWaterUpdate::Keep),
        ..scheduled.clone()
    };
    let pipeline = Pipeline {
        steps: vec![
            Step::Http(HttpStep {
                id: "page".to_string(),
                method: HttpMethod::Post,
                url: "https://graphql.anilist.co".to_string(),
                query: json!({}),
                body: Some(json!({ "query": query, "variables": variables })),
                auth: None,
                parse: ParseMode::Json,
                max_bytes: Some(5 * 1024 * 1024),
            }),
            Step::Map(MapStep {
                id: "items".to_string(),
                from: "page".to_string(),
                mapping,
            }),
        ],
        pagination: scheduled,
        backfill,
        limits: Limits {
            max_items: 50,
            ..Limits::default()
        },
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn hf_mapping(value: Value) -> Result<Mapping, PipelineError> {
    Mapping::from_value(&value).map_err(|error| PipelineError::Invalid(error.to_string()))
}

fn escape_template_braces(value: &str) -> String {
    value.replace('{', "{{").replace('}', "}}")
}

fn parse_formats(value: Option<&Value>) -> Result<Vec<String>, PipelineError> {
    let mut raw = Vec::new();
    match value {
        None => raw.extend(
            ["TV", "TV_SHORT", "MOVIE", "OVA", "ONA", "SPECIAL"]
                .iter()
                .map(|value| (*value).to_string()),
        ),
        Some(Value::Array(values)) => {
            for value in values {
                raw.push(
                    value
                        .as_str()
                        .ok_or_else(|| {
                            PipelineError::Invalid("AniList formats must be strings".to_string())
                        })?
                        .to_string(),
                );
            }
        }
        Some(Value::String(value)) => {
            raw.extend(value.split(',').map(|value| value.trim().to_string()));
        }
        Some(_) => {
            return Err(PipelineError::Invalid(
                "AniList formats must be an array or comma-separated string".to_string(),
            ));
        }
    }
    let mut formats = Vec::new();
    for raw in raw {
        let format = raw.trim().to_ascii_uppercase().replace('-', "_");
        if format.is_empty() {
            continue;
        }
        if !["TV", "TV_SHORT", "MOVIE", "OVA", "ONA", "SPECIAL", "MUSIC"].contains(&format.as_str())
        {
            return Err(PipelineError::Invalid(format!(
                "unknown AniList format `{format}`"
            )));
        }
        if !formats.contains(&format) {
            formats.push(format);
        }
    }
    if formats.is_empty() {
        return Err(PipelineError::Invalid(
            "select at least one AniList format".to_string(),
        ));
    }
    Ok(formats)
}

const ANILIST_QUERY_ANY: &str = r#"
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
      startDate { year month day }
      isAdult
      coverImage { extraLarge large medium }
      siteUrl
      studios { nodes { name isAnimationStudio } }
    }
  }
}
"#;

const ANILIST_QUERY_JAPAN: &str = r#"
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
      startDate { year month day }
      isAdult
      coverImage { extraLarge large medium }
      siteUrl
      studios { nodes { name isAnimationStudio } }
    }
  }
}
"#;

fn required_text(params: &Value, key: &str) -> Result<String, PipelineError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| PipelineError::Invalid(format!("template parameter `{key}` is required")))
}

fn text_field(
    key: &'static str,
    label: &'static str,
    required: bool,
    placeholder: &'static str,
) -> SourceField {
    SourceField {
        key,
        label,
        field_type: "text",
        required,
        default: None,
        options: Vec::new(),
        placeholder: Some(placeholder),
        help: None,
    }
}

fn select_field(
    key: &'static str,
    label: &'static str,
    default: &'static str,
    options: &[(&'static str, &'static str)],
) -> SourceField {
    SourceField {
        key,
        label,
        field_type: "select",
        required: true,
        default: Some(json!(default)),
        options: options
            .iter()
            .map(|(value, label)| FieldOption { value, label })
            .collect(),
        placeholder: None,
        help: None,
    }
}

fn json_field(key: &'static str, label: &'static str, help: &'static str) -> SourceField {
    SourceField {
        key,
        label,
        field_type: "json",
        required: false,
        default: None,
        options: Vec::new(),
        placeholder: Some("{ \"items\": \"data\", \"title\": \"title\" }"),
        help: Some(help),
    }
}

fn number_field(key: &'static str, label: &'static str, default: u64) -> SourceField {
    SourceField {
        key,
        label,
        field_type: "number",
        required: false,
        default: Some(json!(default)),
        options: Vec::new(),
        placeholder: None,
        help: None,
    }
}

fn boolean_field(key: &'static str, label: &'static str, default: bool) -> SourceField {
    SourceField {
        key,
        label,
        field_type: "boolean",
        required: false,
        default: Some(json!(default)),
        options: Vec::new(),
        placeholder: None,
        help: None,
    }
}

fn checks_field(
    key: &'static str,
    label: &'static str,
    options: &[(&'static str, &'static str)],
    defaults: &[&'static str],
) -> SourceField {
    SourceField {
        key,
        label,
        field_type: "checks",
        required: false,
        default: Some(json!(defaults)),
        options: options
            .iter()
            .map(|(value, label)| FieldOption { value, label })
            .collect(),
        placeholder: None,
        help: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_are_unique_and_build_valid_pipelines() {
        let templates = templates();
        let mut ids = std::collections::HashSet::new();
        for template in &templates {
            assert!(
                ids.insert(template.id),
                "duplicate template {}",
                template.id
            );
            assert!(!template.fields.is_empty());
            let params = match template.id {
                "json" => json!({ "url": "https://example.com/api" }),
                "rss" => json!({ "url": "https://example.com/feed.xml" }),
                "hackernews" => json!({ "list": "top" }),
                "huggingface" => json!({ "mode": "daily_papers" }),
                _ => json!({}),
            };
            let pipeline = (template.build)(&params).expect("template builds");
            pipeline.validate().expect("pipeline validates");
            assert_eq!(pipeline.output.content_mode, template.content_mode);
            assert_eq!(pipeline.supports_backfill(), template.supports_backfill);
        }
        assert!(ids.contains("json"));
        assert!(ids.contains("rss"));
        assert!(ids.contains("hackernews"));
    }

    #[test]
    fn json_template_maps_a_page() {
        let pipeline = build_json(&json!({
            "url": "https://example.com/api",
            "mapping": { "items": "data", "id": "id", "title": "title" }
        }))
        .expect("pipeline");
        assert_eq!(pipeline.steps.len(), 2);
        assert!(matches!(pipeline.steps[0], Step::Http(_)));
        assert!(matches!(pipeline.steps[1], Step::Map(_)));
    }

    #[test]
    fn hackernews_template_builds_hydration_and_search() {
        let list = build_hackernews(&json!({ "list": "top" })).expect("list pipeline");
        assert!(
            list.steps
                .iter()
                .any(|step| matches!(step, Step::Expand(_)))
        );

        let search = build_hackernews(&json!({ "query": "rust" })).expect("search pipeline");
        assert!(search.steps.iter().any(|step| match step {
            Step::Http(http) => http.url.contains("hn.algolia.com"),
            _ => false,
        }));
    }

    #[test]
    fn huggingface_daily_papers_use_date_backfill() {
        let pipeline =
            build_huggingface(&json!({ "mode": "daily_papers", "limit": 10 })).expect("pipeline");
        assert_eq!(pipeline.pagination.kind, PaginationKind::Date);
        assert_eq!(pipeline.backfill.kind, PaginationKind::Date);
        assert_eq!(
            pipeline.pagination.cursor.as_deref(),
            Some("paper.submittedOnDailyAt")
        );
        assert!(pipeline.supports_backfill());

        let models = build_huggingface(&json!({ "mode": "models" })).expect("models");
        assert_eq!(models.pagination.kind, PaginationKind::None);
        assert!(!models.supports_backfill());
    }

    #[test]
    fn anilist_uses_high_water_page_and_backfill() {
        let pipeline = build_anilist(&json!({
            "formats": ["TV", "MOVIE"],
            "country": "JP"
        }))
        .expect("pipeline");
        assert_eq!(pipeline.pagination.kind, PaginationKind::HighWater);
        assert_eq!(pipeline.pagination.direction, Some(Direction::Asc));
        assert_eq!(pipeline.pagination.update, Some(HighWaterUpdate::Max));
        assert_eq!(pipeline.backfill.direction, Some(Direction::Desc));
        assert_eq!(pipeline.backfill.update, Some(HighWaterUpdate::Keep));
        assert_eq!(
            pipeline.backfill.has_more.as_deref(),
            Some("data.Page.pageInfo.hasNextPage")
        );
        let http = pipeline
            .steps
            .iter()
            .find_map(|step| match step {
                Step::Http(http) => Some(http),
                _ => None,
            })
            .expect("http");
        assert_eq!(http.method, HttpMethod::Post);
        assert_eq!(http.url, "https://graphql.anilist.co");
        let query = http
            .body
            .as_ref()
            .and_then(|body| body.get("query"))
            .and_then(Value::as_str)
            .expect("query");
        let rendered = crate::pipeline::template::Template::parse(query)
            .expect("template")
            .render_json(&json!({ "page": 1 }))
            .expect("render");
        assert!(
            rendered
                .as_str()
                .is_some_and(|query| query.contains("query ($page"))
        );
    }
}
