use serde::Serialize;
use serde_json::{Value, json};
use url::Url;

use crate::pipeline::{
    PipelineError,
    filter::{Condition, FilterMode, Operator},
    mapping::Mapping,
    schema::{
        Auth, AuthInject, Branch, Compare, ContentMode, Direction, ExpandStep, Extract,
        FallbackStep, FallbackTrigger, FeedStep, FilterStep, HighWaterUpdate, HttpMethod, HttpStep,
        Limits, MapStep, Output, Pagination, PaginationKind, ParseMode, Pipeline, ResolveStep,
        SampleStep, Step, TransformStep,
    },
};

/// A field in a pipeline template. Template fields are example-editor metadata
/// only; the pipeline document is authoritative once a source is saved.
#[derive(Debug, Clone, Serialize)]
pub struct TemplateField {
    pub key: &'static str,
    pub label: &'static str,
    #[serde(rename = "type")]
    pub field_type: &'static str,
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<FieldOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FieldOption {
    pub value: &'static str,
    pub label: &'static str,
}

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
    pub fields: Vec<TemplateField>,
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
    pub fields: Vec<TemplateField>,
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
            id: "lobsters",
            label: "Lobsters",
            description: "Hottest, newest, or a tagged Lobsters feed.",
            family: "News",
            content_mode: ContentMode::Article,
            default_interval_seconds: 600,
            min_interval_seconds: 300,
            supports_backfill: false,
            fields: vec![
                select_field(
                    "feed",
                    "Feed",
                    "hottest",
                    &[("hottest", "Hottest"), ("newest", "Newest")],
                ),
                text_field("tag", "Tag", false, "programming"),
            ],
            build: build_lobsters,
        },
        PipelineTemplate {
            id: "github",
            label: "GitHub",
            description: "Releases, tags, or commits from a public repository.",
            family: "Code",
            content_mode: ContentMode::Article,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            supports_backfill: false,
            fields: vec![
                text_field("repo", "Repository", true, "rust-lang/rust"),
                select_field(
                    "feed",
                    "Feed",
                    "releases",
                    &[
                        ("releases", "Releases"),
                        ("tags", "Tags"),
                        ("commits", "Commits"),
                    ],
                ),
                text_field("branch", "Branch", false, "main"),
            ],
            build: build_github,
        },
        PipelineTemplate {
            id: "arxiv",
            label: "arXiv",
            description: "A category or search query from the arXiv API.",
            family: "Research",
            content_mode: ContentMode::Article,
            default_interval_seconds: 86400,
            min_interval_seconds: 3600,
            supports_backfill: false,
            fields: vec![
                text_field("query", "Query", true, "cat:cs.AI OR cat:cs.LG"),
                number_field("max_results", "Max results", 50),
            ],
            build: build_arxiv,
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
        PipelineTemplate {
            id: "steam",
            label: "Steam News",
            description: "News and announcements for one Steam app, with an RSS fallback.",
            family: "Games",
            content_mode: ContentMode::Article,
            default_interval_seconds: 1800,
            min_interval_seconds: 600,
            supports_backfill: false,
            fields: vec![
                number_field("app_id", "Steam App ID", 440),
                select_field(
                    "language",
                    "Language",
                    "all",
                    &[("all", "All languages"), ("en", "English only")],
                ),
                text_field(
                    "feeds",
                    "Feed filter",
                    false,
                    "steam_community_announcements",
                ),
            ],
            build: build_steam,
        },
        PipelineTemplate {
            id: "civitai",
            label: "Model gallery",
            description: "Trending models from a public model gallery, with an optional mirror.",
            family: "Media",
            content_mode: ContentMode::Media,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            supports_backfill: false,
            fields: vec![
                select_field(
                    "site",
                    "Site",
                    "civitai.com",
                    &[("civitai.com", "Primary"), ("civitai.red", "Mirror")],
                ),
                select_field(
                    "sort",
                    "Sort",
                    "Most Downloaded",
                    &[
                        ("Most Downloaded", "Most downloaded"),
                        ("Most Liked", "Most liked"),
                        ("Newest", "Newest"),
                        ("Most Discussed", "Most discussed"),
                        ("Most Collected", "Most collected"),
                    ],
                ),
                select_field(
                    "period",
                    "Period",
                    "Week",
                    &[
                        ("Day", "Day"),
                        ("Week", "Week"),
                        ("Month", "Month"),
                        ("Year", "Year"),
                        ("AllTime", "All time"),
                    ],
                ),
                text_field("types", "Types", false, "Checkpoint,LORA"),
                text_field("query", "Search", false, "anime"),
                text_field("tag", "Tag", false, "illustration"),
                boolean_field("nsfw", "Include sensitive media", false),
                number_field("limit", "Limit", 20),
            ],
            build: build_civitai,
        },
        PipelineTemplate {
            id: "youtube",
            label: "YouTube",
            description: "A channel's uploads, with an API path and a public-feed fallback.",
            family: "Video",
            content_mode: ContentMode::Media,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            supports_backfill: false,
            fields: vec![text_field("channel", "Channel", true, "UC... or @handle")],
            build: build_youtube,
        },
        PipelineTemplate {
            id: "twitch",
            label: "Twitch",
            description: "A channel's live streams or recent videos.",
            family: "Video",
            content_mode: ContentMode::Media,
            default_interval_seconds: 1800,
            min_interval_seconds: 900,
            supports_backfill: false,
            fields: vec![
                credential_field("credential_id", "Twitch connection"),
                text_field("channel", "Channel", true, "some_channel"),
                select_field(
                    "content",
                    "Content",
                    "live",
                    &[("live", "Live"), ("vods", "Videos"), ("both", "Both")],
                ),
            ],
            build: build_twitch,
        },
        PipelineTemplate {
            id: "bluesky",
            label: "Bluesky",
            description: "A custom feed or one author's posts.",
            family: "Social",
            content_mode: ContentMode::Article,
            default_interval_seconds: 600,
            min_interval_seconds: 300,
            supports_backfill: true,
            fields: vec![
                select_field(
                    "mode",
                    "Mode",
                    "feed",
                    &[("feed", "Custom feed"), ("author", "Author")],
                ),
                text_field(
                    "feed_uri",
                    "Feed URI",
                    false,
                    "at://did:plc:.../app.bsky.feed.generator/...",
                ),
                text_field("actor", "Actor", false, "alice.bsky.social"),
                select_field(
                    "filter",
                    "Author filter",
                    "posts_no_replies",
                    &[
                        ("posts_no_replies", "Posts, no replies"),
                        ("posts_with_replies", "Posts and replies"),
                        ("posts_and_author_threads", "Author threads"),
                        ("posts_with_media", "Posts with media"),
                    ],
                ),
            ],
            build: build_bluesky,
        },
        PipelineTemplate {
            id: "mastodon",
            label: "Mastodon",
            description: "A hashtag, public timeline, trends, or one account.",
            family: "Social",
            content_mode: ContentMode::Article,
            default_interval_seconds: 900,
            min_interval_seconds: 300,
            supports_backfill: false,
            fields: vec![
                text_field("instance", "Instance", true, "https://mastodon.social"),
                select_field(
                    "mode",
                    "Mode",
                    "tag",
                    &[
                        ("tag", "Hashtag"),
                        ("public", "Public timeline"),
                        ("trends", "Trends"),
                        ("author", "Account"),
                    ],
                ),
                text_field("tag", "Hashtag", false, "rust"),
                text_field("author", "Account", false, "@alice@example.social"),
                boolean_field("local", "Local only", true),
            ],
            build: build_mastodon,
        },
        PipelineTemplate {
            id: "lemmy",
            label: "Lemmy",
            description: "An instance or community listing.",
            family: "Social",
            content_mode: ContentMode::Article,
            default_interval_seconds: 900,
            min_interval_seconds: 300,
            supports_backfill: true,
            fields: vec![
                text_field("instance", "Instance", true, "https://lemmy.world"),
                text_field("community", "Community", false, "technology"),
                select_field(
                    "sort",
                    "Sort",
                    "Hot",
                    &[
                        ("Hot", "Hot"),
                        ("New", "New"),
                        ("TopDay", "Top day"),
                        ("TopWeek", "Top week"),
                        ("Active", "Active"),
                    ],
                ),
                boolean_field("include_nsfw", "Include sensitive posts", false),
            ],
            build: build_lemmy,
        },
        PipelineTemplate {
            id: "piefed",
            label: "PieFed",
            description: "A PieFed instance or community listing.",
            family: "Social",
            content_mode: ContentMode::Article,
            default_interval_seconds: 900,
            min_interval_seconds: 300,
            supports_backfill: true,
            fields: vec![
                text_field("instance", "Instance", true, "https://piefed.social"),
                text_field("community", "Community", false, "technology"),
                text_field("topic_id", "Topic ID", false, ""),
                text_field("feed_id", "Feed ID", false, ""),
                select_field(
                    "sort",
                    "Sort",
                    "Hot",
                    &[
                        ("Hot", "Hot"),
                        ("New", "New"),
                        ("TopDay", "Top day"),
                        ("TopWeek", "Top week"),
                        ("Active", "Active"),
                    ],
                ),
                boolean_field("include_nsfw", "Include sensitive posts", false),
            ],
            build: build_piefed,
        },
        PipelineTemplate {
            id: "wander",
            label: "Wander",
            description: "A small sampled mix of blogs, curiosities, tech, and old-web finds.",
            family: "Discovery",
            content_mode: ContentMode::Article,
            default_interval_seconds: 6 * 60 * 60,
            min_interval_seconds: 30 * 60,
            supports_backfill: false,
            fields: vec![
                checks_field(
                    "decks",
                    "Decks",
                    &[
                        ("blogs", "Blogs"),
                        ("curiosities", "Curiosities"),
                        ("tech", "Tech"),
                        ("oldweb", "Old web"),
                    ],
                    &["blogs", "curiosities", "tech"],
                ),
                number_field("samples", "Samples per deck", 2),
                text_field("language", "Wikipedia language", false, "en"),
            ],
            build: build_wander,
        },
    ]
}

pub fn template(id: &str) -> Option<PipelineTemplate> {
    templates().into_iter().find(|template| template.id == id)
}

/// Build a pipeline from a source config that either contains a pipeline
/// document or a template id plus params.
pub fn pipeline_from_config(config: &Value) -> Option<Pipeline> {
    if let Some(raw) = config.get("pipeline") {
        let value = if let Some(text) = raw.as_str() {
            serde_json::from_str::<Value>(text).ok()?
        } else {
            raw.clone()
        };
        if let Ok(pipeline) = serde_json::from_value::<Pipeline>(value) {
            return Some(pipeline);
        }
    }
    let id = config.get("template")?.as_str()?;
    let template = template(id)?;
    let params = config.get("params").unwrap_or(&Value::Null);
    (template.build)(params).ok()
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
            static_tags: Vec::new(),
            default_language: None,
            max_bytes: None,
        })],
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn build_lobsters(params: &Value) -> Result<Pipeline, PipelineError> {
    let feed = params
        .get("feed")
        .and_then(Value::as_str)
        .unwrap_or("hottest");
    if !matches!(feed, "hottest" | "newest") {
        return Err(PipelineError::Invalid(
            "Lobsters feed must be hottest or newest".to_string(),
        ));
    }
    let tag = params
        .get("tag")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(tag) = tag
        && !tag
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(PipelineError::Invalid(
            "Lobsters tag contains unsupported characters".to_string(),
        ));
    }
    let url = tag
        .map(|tag| format!("https://lobste.rs/t/{tag}.json"))
        .unwrap_or_else(|| format!("https://lobste.rs/{feed}.json"));
    let mapping = hf_mapping(json!({
        "id": "short_id",
        "title": "title",
        "url": "url",
        "url_fallback": "short_id_url",
        "published": "created_at",
        "author": "submitter_user",
        "author_url_template": "https://lobste.rs/~{submitter_user}",
        "summary": "description",
        "content": "description_plain",
        "content_format": "text",
        "tags": "tags",
        "default_language": "en",
        "score": "score",
        "comments": "comment_count"
    }))?;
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
        limits: Limits {
            max_items: 50,
            ..Limits::default()
        },
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn build_github(params: &Value) -> Result<Pipeline, PipelineError> {
    let repo = params
        .get("repo")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| PipelineError::Invalid("GitHub repo is required".to_string()))?;
    let parts: Vec<&str> = repo.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || !part
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        })
    {
        return Err(PipelineError::Invalid(
            "GitHub repository must be owner/name".to_string(),
        ));
    }
    let feed = params
        .get("feed")
        .and_then(Value::as_str)
        .unwrap_or("releases");
    if !matches!(feed, "releases" | "tags" | "commits") {
        return Err(PipelineError::Invalid("unknown GitHub feed".to_string()));
    }
    let branch = params
        .get("branch")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("main");
    if !branch
        .chars()
        .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(PipelineError::Invalid(
            "GitHub branch contains unsupported characters".to_string(),
        ));
    }
    let url = match feed {
        "tags" => format!("https://github.com/{repo}/tags.atom"),
        "commits" => format!("https://github.com/{repo}/commits/{branch}.atom"),
        _ => format!("https://github.com/{repo}/releases.atom"),
    };
    let pipeline = Pipeline {
        steps: vec![Step::Feed(FeedStep {
            id: "items".to_string(),
            url,
            static_tags: vec![feed.to_string(), "github".to_string(), repo.to_string()],
            default_language: None,
            max_bytes: None,
        })],
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn build_arxiv(params: &Value) -> Result<Pipeline, PipelineError> {
    let query = params
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| PipelineError::Invalid("arXiv query is required".to_string()))?;
    if query.chars().count() > 1000 {
        return Err(PipelineError::Invalid(
            "arXiv query is too long".to_string(),
        ));
    }
    let max_results = params
        .get("max_results")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .clamp(1, 200);
    let mut url = Url::parse("https://export.arxiv.org/api/query")
        .map_err(|error| PipelineError::Invalid(error.to_string()))?;
    url.query_pairs_mut()
        .append_pair("search_query", query)
        .append_pair("sortBy", "submittedDate")
        .append_pair("sortOrder", "descending")
        .append_pair("start", "0")
        .append_pair("max_results", &max_results.to_string());
    let pipeline = Pipeline {
        steps: vec![Step::Feed(FeedStep {
            id: "items".to_string(),
            url: url.to_string(),
            static_tags: vec!["arxiv".to_string()],
            default_language: None,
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
            "url_fallback_template": "https://news.ycombinator.com/item?id={objectID}",
            "published": "created_at_i",
            "author": "author",
            "summary": "story_text",
            "score": "points",
            "comments": "num_comments",
            "default_language": "en",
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
                Step::Filter(FilterStep {
                    id: "hits".to_string(),
                    from: "page".to_string(),
                    path: Some("hits".to_string()),
                    conditions: vec![Condition {
                        path: "title".to_string(),
                        op: Operator::NotEquals,
                        value: Value::Null,
                        case_insensitive: false,
                    }],
                    mode: FilterMode::All,
                }),
                Step::Map(MapStep {
                    id: "items".to_string(),
                    from: "hits".to_string(),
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
        "url_fallback_template": "https://news.ycombinator.com/item?id={id}",
        "published": "time",
        "author": "by",
        "author_url_template": "https://news.ycombinator.com/user?id={by}",
        "summary": "text",
        "score": "score",
        "comments": "descendants",
        "default_language": "en",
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
                path: None,
                conditions: vec![
                    Condition {
                        path: "type".to_string(),
                        op: Operator::In,
                        value: json!(["story", "job", "poll"]),
                        case_insensitive: false,
                    },
                    Condition {
                        path: "title".to_string(),
                        op: Operator::NotEquals,
                        value: Value::Null,
                        case_insensitive: false,
                    },
                ],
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

fn build_steam(params: &Value) -> Result<Pipeline, PipelineError> {
    let app_id = params
        .get("app_id")
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
        })
        .filter(|value| *value > 0)
        .ok_or_else(|| PipelineError::Invalid("Steam app_id must be positive".to_string()))?;
    let language = params
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or("all")
        .to_ascii_lowercase();
    if !matches!(language.as_str(), "all" | "en") {
        return Err(PipelineError::Invalid(
            "Steam language must be `all` or `en`".to_string(),
        ));
    }
    let feeds = params
        .get("feeds")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let mut query = json!({
        "appid": app_id,
        "count": 50,
        "maxlength": 2000,
        "format": "json",
    });
    if let (Some(feeds), Value::Object(map)) = (feeds, &mut query) {
        map.insert("feeds".to_string(), Value::String(feeds.to_string()));
    }
    let mapping = hf_mapping(json!({
        "id": "gid",
        "title": "title",
        "url": "url",
        "published": "date",
        "author": "author",
        "content": "contents",
        "content_format": "text",
        "tags_extra": ["feedname", "feedlabel"],
        "static_tags": ["steam", app_id.to_string()],
        "language_detect": {
            "paths": ["title", "contents"],
            "strip_html": true,
            "reliable_only": true,
            "allowed": if language == "en" { json!(["en"]) } else { json!([]) },
            "set": ["en"]
        }
    }))?;
    let api = Step::Http(HttpStep {
        id: "api".to_string(),
        method: HttpMethod::Get,
        url: "https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/".to_string(),
        query,
        body: None,
        auth: None,
        parse: ParseMode::Json,
        max_bytes: None,
    });
    let filter = Step::Filter(FilterStep {
        id: "news".to_string(),
        from: "api".to_string(),
        path: Some("appnews.newsitems".to_string()),
        conditions: vec![Condition {
            path: "title".to_string(),
            op: Operator::LengthGt,
            value: json!(0),
            case_insensitive: false,
        }],
        mode: FilterMode::All,
    });
    let map = Step::Map(MapStep {
        id: "api_items".to_string(),
        from: "news".to_string(),
        mapping,
    });
    let fallback = Step::Feed(FeedStep {
        id: "rss_items".to_string(),
        url: format!("https://store.steampowered.com/feeds/news/app/{app_id}/?cc=US&l=english"),
        static_tags: vec!["steam".to_string(), app_id.to_string()],
        default_language: Some("en".to_string()),
        max_bytes: None,
    });
    let pipeline = Pipeline {
        steps: vec![Step::Fallback(FallbackStep {
            id: "items".to_string(),
            branches: vec![
                Branch {
                    steps: vec![api, filter, map],
                },
                Branch {
                    steps: vec![fallback],
                },
            ],
            on: vec![
                FallbackTrigger::HttpError,
                FallbackTrigger::ParseError,
                FallbackTrigger::Empty,
            ],
        })],
        limits: Limits {
            max_items: 50,
            ..Limits::default()
        },
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn build_civitai(params: &Value) -> Result<Pipeline, PipelineError> {
    let site = params
        .get("site")
        .and_then(Value::as_str)
        .unwrap_or("civitai.com")
        .to_ascii_lowercase();
    if !matches!(site.as_str(), "civitai.com" | "civitai.red") {
        return Err(PipelineError::Invalid(
            "Civitai site must be civitai.com or civitai.red".to_string(),
        ));
    }
    let sort = params
        .get("sort")
        .and_then(Value::as_str)
        .unwrap_or("Most Downloaded");
    let period = params
        .get("period")
        .and_then(Value::as_str)
        .unwrap_or("Week");
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 100);
    let nsfw = params.get("nsfw").and_then(Value::as_bool).unwrap_or(false);
    let mut query = json!({
        "limit": limit,
        "sort": sort,
        "period": period,
        "nsfw": nsfw,
    });
    for key in ["query", "tag", "types"] {
        let value = params
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let (Some(value), Value::Object(map)) = (value, &mut query) {
            map.insert(key.to_string(), Value::String(value.to_string()));
        }
    }

    let media_filter = if nsfw {
        json!({
            "max_items": 4,
            "sensitive": true,
            "sensitive_where": [
                { "path": "nsfwLevel", "op": "gt", "value": 1 },
                { "path": "minor", "op": "equals", "value": true },
                { "path": "poi", "op": "equals", "value": true }
            ],
            "sensitive_mode": "any"
        })
    } else {
        json!({
            "max_items": 4,
            "where": [
                { "path": "nsfwLevel", "op": "lte", "value": 1 },
                { "path": "minor", "op": "not_equals", "value": true },
                { "path": "poi", "op": "not_equals", "value": true }
            ],
            "mode": "all"
        })
    };
    let mapping = hf_mapping(json!({
        "id": "id",
        "title": "name",
        "url_template": format!("https://{site}/models/{{id}}?modelVersionId={{modelVersions.0.id}}"),
        "published": "modelVersions.0.publishedAt",
        "author": "creator.username",
        "author_url_template": format!("https://{site}/user/{{creator.username}}"),
        "summary": "description",
        "tags": "tags",
        "tags_extra": ["type", "modelVersions.0.baseModel"],
        "static_tags": ["civitai"],
        "score_fallbacks": [
            "modelVersions.0.stats.downloadCount",
            "modelVersions.0.stats.thumbsUpCount",
            "stats.downloadCount",
            "stats.thumbsUpCount"
        ],
        "comments_fallbacks": [
            "modelVersions.0.stats.commentCount",
            "stats.commentCount"
        ],
        "media": "modelVersions.0.images",
        "media_url": "url",
        "media_width": "width",
        "media_height": "height",
        "media_filter": media_filter,
        "sensitive_media": "nsfw"
    }))?;
    let mut conditions = vec![Condition {
        path: "modelVersions.0.id".to_string(),
        op: Operator::Exists,
        value: Value::Null,
        case_insensitive: false,
    }];
    if !nsfw {
        conditions.push(Condition {
            path: "nsfw".to_string(),
            op: Operator::NotEquals,
            value: Value::Bool(true),
            case_insensitive: false,
        });
    }
    let pipeline = Pipeline {
        steps: vec![
            Step::Http(HttpStep {
                id: "page".to_string(),
                method: HttpMethod::Get,
                url: format!("https://{site}/api/v1/models"),
                query,
                body: None,
                auth: None,
                parse: ParseMode::Json,
                max_bytes: None,
            }),
            Step::Filter(FilterStep {
                id: "models".to_string(),
                from: "page".to_string(),
                path: Some("items".to_string()),
                conditions,
                mode: FilterMode::All,
            }),
            Step::Map(MapStep {
                id: "items".to_string(),
                from: "models".to_string(),
                mapping,
            }),
        ],
        limits: Limits {
            max_items: limit as usize,
            ..Limits::default()
        },
        output: Output {
            content_mode: ContentMode::Media,
        },
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn build_youtube(params: &Value) -> Result<Pipeline, PipelineError> {
    let channel = required_text(params, "channel")?;
    let channel = channel.trim();
    let static_id = youtube_channel_id(channel);
    let page_url = if channel.starts_with("http://") || channel.starts_with("https://") {
        channel.to_string()
    } else if channel.starts_with('@') {
        format!("https://www.youtube.com/{channel}")
    } else if channel.starts_with("UC") {
        format!("https://www.youtube.com/channel/{channel}")
    } else {
        format!("https://www.youtube.com/@{channel}")
    };
    let mapping = hf_mapping(json!({
        "items": "items",
        "id_template": "yt:video:{snippet.resourceId.videoId}",
        "title": "snippet.title",
        "url_template": "https://www.youtube.com/watch?v={snippet.resourceId.videoId}",
        "published": "contentDetails.videoPublishedAt",
        "author": "snippet.videoOwnerChannelTitle",
        "content": "snippet.description",
        "content_format": "text",
        "media": "snippet.thumbnails",
        "media_url": "high.url",
        "media_preview": "medium.url",
        "static_tags": ["video", "youtube"]
    }))?;
    let (mut api_steps, playlist_id, feed_url) = if let Some(channel_id) = static_id {
        (
            Vec::new(),
            format!("UU{}", &channel_id[2..]),
            format!("https://www.youtube.com/feeds/videos.xml?channel_id={channel_id}"),
        )
    } else {
        (
            vec![
                Step::Resolve(ResolveStep {
                    id: "channel".to_string(),
                    from: "config.params.channel".to_string(),
                    fetch: page_url,
                    extract: Extract::Regex {
                        pattern: "\"(?:channelId|externalId)\":\"(UC[A-Za-z0-9_-]{22})\""
                            .to_string(),
                        group: Some(1),
                    },
                    auth: None,
                    parse: ParseMode::Html,
                    transform: None,
                    params: Value::Null,
                    first: true,
                }),
                Step::Transform(TransformStep {
                    id: "uploads".to_string(),
                    from: "steps.channel".to_string(),
                    transform: "youtube_uploads_playlist".to_string(),
                    params: Value::Null,
                }),
            ],
            "{steps.uploads}".to_string(),
            "https://www.youtube.com/feeds/videos.xml?channel_id={steps.channel}".to_string(),
        )
    };
    api_steps.extend([
        Step::Http(HttpStep {
            id: "videos".to_string(),
            method: HttpMethod::Get,
            url: "https://www.googleapis.com/youtube/v3/playlistItems".to_string(),
            query: json!({
                "part": "snippet,contentDetails",
                "playlistId": playlist_id,
                "maxResults": 50
            }),
            body: None,
            auth: Some(Auth {
                provider: "youtube".to_string(),
                credential: None,
                inject: AuthInject::Query,
                name: Some("key".to_string()),
            }),
            parse: ParseMode::Json,
            max_bytes: None,
        }),
        Step::Map(MapStep {
            id: "api_items".to_string(),
            from: "videos".to_string(),
            mapping,
        }),
    ]);
    let pipeline = Pipeline {
        steps: vec![Step::Fallback(FallbackStep {
            id: "items".to_string(),
            branches: vec![
                Branch { steps: api_steps },
                Branch {
                    steps: vec![Step::Feed(FeedStep {
                        id: "feed_items".to_string(),
                        url: feed_url,
                        static_tags: vec!["youtube".to_string()],
                        default_language: None,
                        max_bytes: None,
                    })],
                },
            ],
            on: vec![
                FallbackTrigger::HttpError,
                FallbackTrigger::ParseError,
                FallbackTrigger::Empty,
            ],
        })],
        limits: Limits {
            max_items: 50,
            ..Limits::default()
        },
        output: Output {
            content_mode: ContentMode::Media,
        },
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn youtube_channel_id(channel: &str) -> Option<String> {
    let candidate = channel
        .split('/')
        .find(|part| part.len() == 24 && part.starts_with("UC"))
        .or_else(|| (channel.len() == 24 && channel.starts_with("UC")).then_some(channel))?;
    candidate
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        .then(|| candidate.to_string())
}

fn build_twitch(params: &Value) -> Result<Pipeline, PipelineError> {
    let channel = required_text(params, "channel")?
        .trim_start_matches('@')
        .trim()
        .to_ascii_lowercase();
    if channel.is_empty()
        || !channel
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return Err(PipelineError::Invalid(
            "Twitch channel logins contain letters, numbers, and underscores".to_string(),
        ));
    }
    let content = params
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("live");
    if !matches!(content, "live" | "vods" | "both") {
        return Err(PipelineError::Invalid(
            "Twitch content must be live, vods, or both".to_string(),
        ));
    }
    let resolve = Step::Resolve(ResolveStep {
        id: "user".to_string(),
        from: "config.params.channel".to_string(),
        fetch: format!(
            "https://api.twitch.tv/helix/users?login={}",
            url::form_urlencoded::byte_serialize(channel.as_bytes()).collect::<String>()
        ),
        extract: Extract::Json {
            path: "data.0.id".to_string(),
        },
        auth: Some(Auth {
            provider: "twitch".to_string(),
            credential: None,
            inject: AuthInject::Bearer,
            name: None,
        }),
        parse: ParseMode::Json,
        transform: None,
        params: Value::Null,
        first: true,
    });
    let live_mapping = hf_mapping(json!({
        "items": "data",
        "id_template": "live:{id}",
        "title": "title",
        "url_template": "https://www.twitch.tv/{user_login}",
        "published": "started_at",
        "author": "user_name",
        "author_url_template": "https://www.twitch.tv/{user_login}",
        "content": "game_name",
        "content_format": "text",
        "tags": "game_name",
        "media": "thumbnail_url",
        "score": "viewer_count",
        "language": "language",
        "static_tags": ["twitch", "live"]
    }))?;
    let vod_mapping = hf_mapping(json!({
        "items": "data",
        "id_template": "vod:{id}",
        "title": "title",
        "url": "url",
        "dedupe_url": "url",
        "published": "created_at",
        "author": "user_name",
        "author_url_template": "https://www.twitch.tv/{user_login}",
        "content": "description",
        "content_format": "text",
        "tags_extra": ["type"],
        "media": "thumbnail_url",
        "score": "view_count",
        "language": "language",
        "static_tags": ["twitch", "vod"]
    }))?;
    let live = Branch {
        steps: vec![
            Step::Http(HttpStep {
                id: "live".to_string(),
                method: HttpMethod::Get,
                url: "https://api.twitch.tv/helix/streams".to_string(),
                query: json!({ "user_login": channel, "first": 1 }),
                body: None,
                auth: Some(Auth {
                    provider: "twitch".to_string(),
                    credential: None,
                    inject: AuthInject::Bearer,
                    name: None,
                }),
                parse: ParseMode::Json,
                max_bytes: None,
            }),
            Step::Map(MapStep {
                id: "live_items".to_string(),
                from: "live".to_string(),
                mapping: live_mapping.clone(),
            }),
        ],
    };
    let vods = Branch {
        steps: vec![
            Step::Http(HttpStep {
                id: "videos".to_string(),
                method: HttpMethod::Get,
                url: "https://api.twitch.tv/helix/videos".to_string(),
                query: json!({ "user_id": "{steps.user}", "first": 50, "type": "archive" }),
                body: None,
                auth: Some(Auth {
                    provider: "twitch".to_string(),
                    credential: None,
                    inject: AuthInject::Bearer,
                    name: None,
                }),
                parse: ParseMode::Json,
                max_bytes: None,
            }),
            Step::Map(MapStep {
                id: "vod_items".to_string(),
                from: "videos".to_string(),
                mapping: vod_mapping.clone(),
            }),
        ],
    };
    let steps = match content {
        "live" => vec![
            resolve,
            Step::Http(HttpStep {
                id: "live".to_string(),
                method: HttpMethod::Get,
                url: "https://api.twitch.tv/helix/streams".to_string(),
                query: json!({ "user_login": channel, "first": 1 }),
                body: None,
                auth: Some(Auth {
                    provider: "twitch".to_string(),
                    credential: None,
                    inject: AuthInject::Bearer,
                    name: None,
                }),
                parse: ParseMode::Json,
                max_bytes: None,
            }),
            Step::Map(MapStep {
                id: "items".to_string(),
                from: "live".to_string(),
                mapping: live_mapping,
            }),
        ],
        "vods" => vec![
            resolve,
            Step::Http(HttpStep {
                id: "videos".to_string(),
                method: HttpMethod::Get,
                url: "https://api.twitch.tv/helix/videos".to_string(),
                query: json!({ "user_id": "{steps.user}", "first": 50, "type": "archive" }),
                body: None,
                auth: Some(Auth {
                    provider: "twitch".to_string(),
                    credential: None,
                    inject: AuthInject::Bearer,
                    name: None,
                }),
                parse: ParseMode::Json,
                max_bytes: None,
            }),
            Step::Map(MapStep {
                id: "items".to_string(),
                from: "videos".to_string(),
                mapping: vod_mapping,
            }),
        ],
        _ => vec![
            resolve,
            Step::Fallback(FallbackStep {
                id: "items".to_string(),
                branches: vec![live, vods],
                on: vec![
                    FallbackTrigger::HttpError,
                    FallbackTrigger::ParseError,
                    FallbackTrigger::Empty,
                ],
            }),
        ],
    };
    let pipeline = Pipeline {
        steps,
        limits: Limits {
            max_items: 50,
            ..Limits::default()
        },
        output: Output {
            content_mode: ContentMode::Media,
        },
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn social_instance(params: &Value) -> Result<(String, String), PipelineError> {
    let raw = required_text(params, "instance")?;
    let raw = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw
    } else {
        format!("https://{raw}")
    };
    let url = Url::parse(&raw)
        .map_err(|error| PipelineError::Invalid(format!("invalid instance URL: {error}")))?;
    let host = url
        .host_str()
        .ok_or_else(|| PipelineError::Invalid("instance URL has no host".to_string()))?
        .to_string();
    Ok((url.to_string().trim_end_matches('/').to_string(), host))
}

fn build_bluesky(params: &Value) -> Result<Pipeline, PipelineError> {
    let mode = params.get("mode").and_then(Value::as_str).unwrap_or("feed");
    let filter = params
        .get("filter")
        .and_then(Value::as_str)
        .unwrap_or("posts_no_replies");
    if !matches!(
        filter,
        "posts_no_replies" | "posts_with_replies" | "posts_and_author_threads" | "posts_with_media"
    ) {
        return Err(PipelineError::Invalid(
            "unknown Bluesky author filter".to_string(),
        ));
    }
    let mut query = json!({ "limit": 50, "cursor": "{backfill.cursor}" });
    let endpoint = match mode {
        "feed" => {
            let feed = required_text(params, "feed_uri")?;
            if !feed.starts_with("at://") || !feed.contains("/app.bsky.feed.generator/") {
                return Err(PipelineError::Invalid(
                    "feed_uri must be an at:// feed generator URI".to_string(),
                ));
            }
            if let Value::Object(map) = &mut query {
                map.insert("feed".to_string(), Value::String(feed.to_string()));
            }
            "app.bsky.feed.getFeed"
        }
        "author" => {
            let actor = required_text(params, "actor")?;
            if let Value::Object(map) = &mut query {
                map.insert("actor".to_string(), Value::String(actor.to_string()));
                map.insert("filter".to_string(), Value::String(filter.to_string()));
            }
            "app.bsky.feed.getAuthorFeed"
        }
        _ => {
            return Err(PipelineError::Invalid(
                "Bluesky mode must be feed or author".to_string(),
            ));
        }
    };
    let mapping = hf_mapping(json!({
        "items": "feed",
        "id": "post.uri",
        "title": "post.record.text",
        "url_template": "https://bsky.app/profile/{post.author.handle}",
        "published": "post.record.createdAt",
        "author": "post.author.displayName",
        "author_fallbacks": ["post.author.handle"],
        "author_url_template": "https://bsky.app/profile/{post.author.handle}",
        "content": "post.record.text",
        "content_format": "text",
        "language": "post.record.langs.0",
        "media": "post.embed.images",
        "media_url": "thumb",
        "media_alt": "alt",
        "media_width": "aspectRatio.width",
        "media_height": "aspectRatio.height",
        "score": "post.likeCount",
        "comments": "post.replyCount",
        "static_tags": ["bluesky", mode]
    }))?;
    let pagination = Pagination {
        kind: PaginationKind::Cursor,
        from: Some("feed".to_string()),
        cursor: Some("cursor".to_string()),
        param: Some("cursor".to_string()),
        cursor_key: Some("cursor".to_string()),
        has_more: Some("cursor".to_string()),
        ..Pagination::default()
    };
    let pipeline = Pipeline {
        steps: vec![
            Step::Http(HttpStep {
                id: "feed".to_string(),
                method: HttpMethod::Get,
                url: format!("https://public.api.bsky.app/xrpc/{endpoint}"),
                query,
                body: None,
                auth: None,
                parse: ParseMode::Json,
                max_bytes: None,
            }),
            Step::Map(MapStep {
                id: "items".to_string(),
                from: "feed".to_string(),
                mapping,
            }),
        ],
        pagination: pagination.clone(),
        backfill: pagination,
        limits: Limits {
            max_items: 50,
            ..Limits::default()
        },
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn build_mastodon(params: &Value) -> Result<Pipeline, PipelineError> {
    let (instance, host) = social_instance(params)?;
    let mode = params.get("mode").and_then(Value::as_str).unwrap_or("tag");
    let local = params.get("local").and_then(Value::as_bool).unwrap_or(true);
    let mut steps = Vec::new();
    let (url, query) = match mode {
        "tag" => {
            let tag = required_text(params, "tag")?;
            if !tag.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
                return Err(PipelineError::Invalid(
                    "Mastodon hashtag contains unsupported characters".to_string(),
                ));
            }
            (
                format!("{instance}/api/v1/timelines/tag/{tag}"),
                json!({ "limit": 40, "local": local }),
            )
        }
        "public" => (
            format!("{instance}/api/v1/timelines/public"),
            json!({ "limit": 40, "local": local }),
        ),
        "trends" => (
            format!("{instance}/api/v1/trends/statuses"),
            json!({ "limit": 20 }),
        ),
        "author" => {
            let author = required_text(params, "author")?
                .trim_start_matches('@')
                .to_string();
            let lookup = format!(
                "{instance}/api/v1/accounts/lookup?acct={}",
                url::form_urlencoded::byte_serialize(author.as_bytes()).collect::<String>()
            );
            steps.push(Step::Resolve(ResolveStep {
                id: "account".to_string(),
                from: "config.params.author".to_string(),
                fetch: lookup,
                extract: Extract::Json {
                    path: "id".to_string(),
                },
                auth: None,
                parse: ParseMode::Json,
                transform: None,
                params: Value::Null,
                first: true,
            }));
            (
                format!("{instance}/api/v1/accounts/{{steps.account}}/statuses"),
                json!({ "limit": 40, "exclude_replies": true, "exclude_reblogs": true }),
            )
        }
        _ => {
            return Err(PipelineError::Invalid(
                "Mastodon mode must be tag, public, trends, or author".to_string(),
            ));
        }
    };
    steps.push(Step::Filter(FilterStep {
        id: "statuses".to_string(),
        from: if mode == "author" {
            "account".to_string()
        } else {
            "page".to_string()
        },
        path: None,
        conditions: vec![Condition {
            path: "reblog".to_string(),
            op: Operator::Equals,
            value: Value::Null,
            case_insensitive: false,
        }],
        mode: FilterMode::All,
    }));
    // Author mode fetches statuses after the account lookup; other modes
    // fetch the timeline first. Insert the HTTP step in the right position.
    let http_step = Step::Http(HttpStep {
        id: if mode == "author" {
            "statuses_raw".to_string()
        } else {
            "page".to_string()
        },
        method: HttpMethod::Get,
        url,
        query,
        body: None,
        auth: None,
        parse: ParseMode::Json,
        max_bytes: None,
    });
    if mode == "author" {
        steps.insert(1, http_step);
        steps[2] = Step::Filter(FilterStep {
            id: "statuses".to_string(),
            from: "statuses_raw".to_string(),
            path: None,
            conditions: vec![Condition {
                path: "reblog".to_string(),
                op: Operator::Equals,
                value: Value::Null,
                case_insensitive: false,
            }],
            mode: FilterMode::All,
        });
    } else {
        steps.insert(0, http_step);
    }
    let mapping = hf_mapping(json!({
        "id_template": format!("{{id}}@{host}"),
        "title": "spoiler_text",
        "title_fallbacks": ["content"],
        "url": "url",
        "url_fallback": "uri",
        "published": "created_at",
        "author": "account.display_name",
        "author_fallbacks": ["account.acct"],
        "author_url": "account.url",
        "content": "content",
        "content_format": "html",
        "content_warning": "spoiler_text",
        "sensitive_media": "sensitive",
        "language": "language",
        "media": "media_attachments",
        "media_url": "preview_url",
        "media_alt": "description",
        "score": "favourites_count",
        "comments": "replies_count",
        "static_tags": ["mastodon", mode]
    }))?;
    steps.push(Step::Map(MapStep {
        id: "items".to_string(),
        from: "statuses".to_string(),
        mapping,
    }));
    let pipeline = Pipeline {
        steps,
        limits: Limits {
            max_items: 40,
            ..Limits::default()
        },
        ..Pipeline::default()
    };
    pipeline.validate()?;
    Ok(pipeline)
}

fn build_lemmy(params: &Value) -> Result<Pipeline, PipelineError> {
    build_fediverse(params, "lemmy", "{instance}/api/v3/post/list")
}

fn build_piefed(params: &Value) -> Result<Pipeline, PipelineError> {
    build_fediverse(params, "piefed", "{instance}/api/alpha/post/list")
}

fn build_fediverse(params: &Value, kind: &str, endpoint: &str) -> Result<Pipeline, PipelineError> {
    let (instance, host) = social_instance(params)?;
    let sort = params.get("sort").and_then(Value::as_str).unwrap_or("Hot");
    if !matches!(sort, "Hot" | "New" | "TopDay" | "TopWeek" | "Active") {
        return Err(PipelineError::Invalid(format!("unknown {kind} sort")));
    }
    let include_nsfw = params
        .get("include_nsfw")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut query = json!({
        "type_": "All",
        "sort": sort,
        "limit": 50,
        "page": "{page}"
    });
    for key in ["community", "topic_id", "feed_id"] {
        if let Some(value) = params
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            && let Value::Object(map) = &mut query
        {
            let query_key = if key == "community" {
                "community_name".to_string()
            } else {
                key.to_string()
            };
            map.insert(query_key, Value::String(value.to_string()));
        }
    }
    let url = endpoint.replace("{instance}", &instance);
    let mut conditions = vec![
        Condition {
            path: "post.deleted".to_string(),
            op: Operator::NotEquals,
            value: Value::Bool(true),
            case_insensitive: false,
        },
        Condition {
            path: "post.removed".to_string(),
            op: Operator::NotEquals,
            value: Value::Bool(true),
            case_insensitive: false,
        },
    ];
    if !include_nsfw {
        conditions.push(Condition {
            path: "post.nsfw".to_string(),
            op: Operator::NotEquals,
            value: Value::Bool(true),
            case_insensitive: false,
        });
    }
    let mapping = if kind == "lemmy" {
        hf_mapping(json!({
            "id_template": format!("{{post.id}}@{host}"),
            "title": "post.name",
            "url": "post.url",
            "url_fallback_template": format!("{instance}/post/{{post.id}}"),
            "published": "post.published",
            "author": "creator.name",
            "author_url": "creator.actor_id",
            "content": "post.body",
            "content_format": "text",
            "tags_extra": ["community.name"],
            "media": "post.thumbnail_url",
            "score": "counts.score",
            "comments": "counts.comments",
            "sensitive_media": "post.nsfw",
            "static_tags": ["lemmy"]
        }))?
    } else {
        hf_mapping(json!({
            "id_template": format!("{{post.id}}@{host}"),
            "title": "post.title",
            "url": "post.url",
            "url_fallback": "post.ap_id",
            "url_fallback_template": format!("{instance}/post/{{post.id}}"),
            "published": "post.published",
            "author": "creator.user_name",
            "author_url": "creator.actor_id",
            "content": "post.body",
            "content_format": "text",
            "tags": "post.tags",
            "tags_separator": ",",
            "tags_extra": ["community.name"],
            "media": "post.thumbnail_url",
            "score": "counts.score",
            "comments": "counts.comments",
            "sensitive_media": "post.nsfw",
            "static_tags": ["piefed"]
        }))?
    };
    let scheduled = Pagination {
        kind: PaginationKind::Page,
        from: Some("page".to_string()),
        param: Some("page".to_string()),
        start: Some(1),
        has_more: Some("posts".to_string()),
        max_pages: Some(10),
        ..Pagination::default()
    };
    let backfill = Pagination {
        kind: PaginationKind::Page,
        from: Some("page".to_string()),
        param: Some("page".to_string()),
        start: Some(2),
        has_more: Some("posts".to_string()),
        max_pages: Some(10),
        ..Pagination::default()
    };
    let pipeline = Pipeline {
        steps: vec![
            Step::Http(HttpStep {
                id: "page".to_string(),
                method: HttpMethod::Get,
                url,
                query,
                body: None,
                auth: None,
                parse: ParseMode::Json,
                max_bytes: None,
            }),
            Step::Filter(FilterStep {
                id: "filtered".to_string(),
                from: "page".to_string(),
                path: Some("posts".to_string()),
                conditions,
                mode: FilterMode::All,
            }),
            Step::Map(MapStep {
                id: "items".to_string(),
                from: "filtered".to_string(),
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

fn build_wander(params: &Value) -> Result<Pipeline, PipelineError> {
    let mut decks: Vec<String> = match params.get("decks") {
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect(),
        Some(Value::String(value)) => value
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        _ => vec![
            "blogs".to_string(),
            "curiosities".to_string(),
            "tech".to_string(),
        ],
    };
    decks.retain(|deck| matches!(deck.as_str(), "blogs" | "curiosities" | "tech" | "oldweb"));
    if decks.is_empty() {
        return Err(PipelineError::Invalid(
            "Wander needs at least one deck".to_string(),
        ));
    }
    let samples = params
        .get("samples")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .clamp(1, 10);
    let language = params
        .get("language")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("en")
        .to_ascii_lowercase();

    let mut steps = Vec::new();
    let mut sources = Vec::new();
    for deck in &decks {
        match deck.as_str() {
            "blogs" => {
                steps.push(Step::Feed(FeedStep {
                    id: "blogs".to_string(),
                    url: format!("https://indieblog.page/dailyfeed?num={}", samples + 1),
                    static_tags: vec!["blogs".to_string(), "indieblog".to_string()],
                    default_language: None,
                    max_bytes: None,
                }));
                sources.push("blogs".to_string());
            }
            "curiosities" => {
                let mapping = hf_mapping(json!({
                    "id": "pageid",
                    "title": "title",
                    "url": "content_urls.desktop.page",
                    "summary": "extract",
                    "content": "extract",
                    "content_format": "text",
                    "media": "originalimage",
                    "media_url": "source",
                    "static_tags": ["curiosities", "wikipedia"]
                }))?;
                for index in 0..samples as usize {
                    let http_id = format!("wiki_{index}");
                    let map_id = format!("curiosities_{index}");
                    steps.push(Step::Http(HttpStep {
                        id: http_id.clone(),
                        method: HttpMethod::Get,
                        url: format!(
                            "https://{language}.wikipedia.org/api/rest_v1/page/random/summary"
                        ),
                        query: json!({}),
                        body: None,
                        auth: None,
                        parse: ParseMode::Json,
                        max_bytes: None,
                    }));
                    steps.push(Step::Map(MapStep {
                        id: map_id.clone(),
                        from: http_id,
                        mapping: mapping.clone(),
                    }));
                    sources.push(map_id);
                }
            }
            "tech" => {
                let mapping = hf_mapping(json!({
                    "id": "id",
                    "title": "title",
                    "url": "url",
                    "url_fallback_template": "https://news.ycombinator.com/item?id={id}",
                    "published": "time",
                    "author": "by",
                    "author_url_template": "https://news.ycombinator.com/user?id={by}",
                    "summary": "text",
                    "score": "score",
                    "comments": "descendants",
                    "default_language": "en",
                    "static_tags": ["tech", "hn", "wander"]
                }))?;
                steps.push(Step::Http(HttpStep {
                    id: "ids".to_string(),
                    method: HttpMethod::Get,
                    url: "https://hacker-news.firebaseio.com/v0/topstories.json".to_string(),
                    query: json!({}),
                    body: None,
                    auth: None,
                    parse: ParseMode::Json,
                    max_bytes: None,
                }));
                steps.push(Step::Expand(ExpandStep {
                    id: "stories".to_string(),
                    from: "ids".to_string(),
                    url: "https://hacker-news.firebaseio.com/v0/item/{item}.json".to_string(),
                    concurrency: 4,
                    max_items: Some(((samples * 4).max(8)) as usize),
                    skip_nulls: true,
                }));
                steps.push(Step::Filter(FilterStep {
                    id: "stories_filtered".to_string(),
                    from: "stories".to_string(),
                    path: None,
                    conditions: vec![
                        Condition {
                            path: "type".to_string(),
                            op: Operator::In,
                            value: json!(["story", "job", "poll"]),
                            case_insensitive: false,
                        },
                        Condition {
                            path: "title".to_string(),
                            op: Operator::NotEquals,
                            value: Value::Null,
                            case_insensitive: false,
                        },
                    ],
                    mode: FilterMode::All,
                }));
                steps.push(Step::Map(MapStep {
                    id: "tech".to_string(),
                    from: "stories_filtered".to_string(),
                    mapping,
                }));
                sources.push("tech".to_string());
            }
            "oldweb" => {
                let mapping = hf_mapping(json!({
                    "id": "URL",
                    "title": "Title",
                    "url": "URL",
                    "summary": "Snippet",
                    "content": "Snippet",
                    "content_format": "text",
                    "static_tags": ["oldweb", "wiby"]
                }))?;
                const QUERIES: &[&str] = &[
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
                ];
                for index in 0..samples as usize {
                    let http_id = format!("wiby_{index}");
                    let map_id = format!("oldweb_{index}");
                    steps.push(Step::Http(HttpStep {
                        id: http_id.clone(),
                        method: HttpMethod::Get,
                        url: "https://wiby.me/json/".to_string(),
                        query: json!({ "q": QUERIES[index % QUERIES.len()] }),
                        body: None,
                        auth: None,
                        parse: ParseMode::Json,
                        max_bytes: None,
                    }));
                    steps.push(Step::Map(MapStep {
                        id: map_id.clone(),
                        from: http_id,
                        mapping: mapping.clone(),
                    }));
                    sources.push(map_id);
                }
            }
            _ => {}
        }
    }
    steps.push(Step::Sample(SampleStep {
        id: "items".to_string(),
        samples: samples as usize,
        from: sources,
        seed: None,
    }));
    let pipeline = Pipeline {
        steps,
        limits: Limits {
            max_steps: 64,
            max_items: (samples as usize * decks.len()).min(40),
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

fn credential_field(key: &'static str, label: &'static str) -> TemplateField {
    TemplateField {
        key,
        label,
        field_type: "credential",
        required: true,
        default: None,
        options: Vec::new(),
        placeholder: None,
        help: Some("Add or manage provider credentials in Sources → Connections."),
    }
}

fn text_field(
    key: &'static str,
    label: &'static str,
    required: bool,
    placeholder: &'static str,
) -> TemplateField {
    TemplateField {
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
) -> TemplateField {
    TemplateField {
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

fn json_field(key: &'static str, label: &'static str, help: &'static str) -> TemplateField {
    TemplateField {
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

fn number_field(key: &'static str, label: &'static str, default: u64) -> TemplateField {
    TemplateField {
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

fn boolean_field(key: &'static str, label: &'static str, default: bool) -> TemplateField {
    TemplateField {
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
) -> TemplateField {
    TemplateField {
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
    use crate::adapters::Adapter;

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
                "lobsters" => json!({ "feed": "hottest" }),
                "github" => json!({ "repo": "rust-lang/rust" }),
                "arxiv" => json!({ "query": "cat:cs.CL" }),
                "steam" => json!({ "app_id": 440 }),
                "civitai" => json!({ "site": "civitai.com" }),
                "youtube" => json!({ "channel": "@example" }),
                "twitch" => json!({ "channel": "example", "content": "live" }),
                "bluesky" => {
                    json!({ "mode": "feed", "feed_uri": "at://did:plc:abc/app.bsky.feed.generator/whats-hot" })
                }
                "mastodon" => {
                    json!({ "instance": "https://mastodon.social", "mode": "tag", "tag": "rust" })
                }
                "lemmy" => json!({ "instance": "https://lemmy.world" }),
                "piefed" => json!({ "instance": "https://piefed.social" }),
                "wander" => json!({ "decks": ["blogs", "tech"], "samples": 1 }),
                "huggingface" => json!({ "mode": "daily_papers" }),
                _ => json!({}),
            };
            let pipeline = (template.build)(&params).expect("template builds");
            pipeline.validate().expect("pipeline validates");
            assert_eq!(pipeline.output.content_mode, template.content_mode);
            assert_eq!(pipeline.supports_backfill(), template.supports_backfill);
            let config = json!({ "pipeline": serde_json::to_value(&pipeline).expect("json") });
            crate::adapters::pipeline::PipelineAdapter
                .validate(&config)
                .expect("adapter validation");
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
    fn steam_and_civitai_templates_build() {
        build_steam(&json!({"app_id": 440, "language": "en"})).expect("steam");
        build_civitai(&json!({"site": "civitai.com", "limit": 10})).expect("civitai");
    }

    #[test]
    fn mastodon_author_uses_the_resolved_account_id() {
        let pipeline = build_mastodon(&json!({
            "instance": "https://mastodon.social",
            "mode": "author",
            "author": "louistrations"
        }))
        .expect("mastodon author");
        let http = pipeline
            .steps
            .iter()
            .find_map(|step| match step {
                Step::Http(http) if http.id == "statuses_raw" => Some(http),
                _ => None,
            })
            .expect("statuses request");
        assert!(http.url.contains("{steps.account}"));
        assert!(!http.url.contains(".value"));
    }

    #[test]
    fn youtube_dynamic_channel_accepts_both_page_keys() {
        let pipeline = build_youtube(&json!({ "channel": "https://www.youtube.com/@example" }))
            .expect("youtube");
        let Step::Fallback(fallback) = &pipeline.steps[0] else {
            panic!("youtube fallback");
        };
        let resolve = fallback.branches[0]
            .steps
            .iter()
            .find_map(|step| match step {
                Step::Resolve(resolve) if resolve.id == "channel" => Some(resolve),
                _ => None,
            })
            .expect("channel resolve");
        let Extract::Regex { pattern, .. } = &resolve.extract else {
            panic!("channel regex");
        };
        assert!(pattern.contains("channelId"));
        assert!(pattern.contains("externalId"));
    }

    #[test]
    fn social_templates_keep_instance_scheme() {
        for (id, params) in [
            ("lemmy", json!({"instance": "https://lemmy.world"})),
            ("piefed", json!({"instance": "https://piefed.social"})),
            (
                "mastodon",
                json!({"instance": "https://mastodon.social", "mode": "tag", "tag": "rust"}),
            ),
        ] {
            let template = template(id).expect("template");
            let pipeline = (template.build)(&params).expect("pipeline");
            for step in &pipeline.steps {
                if let Step::Http(http) = step {
                    assert!(
                        !http.url.contains("https://https://"),
                        "{id} has a doubled scheme: {}",
                        http.url
                    );
                }
            }
        }
    }

    #[test]
    fn wander_fetches_samples_per_deck() {
        let pipeline = build_wander(&json!({
            "decks": ["blogs", "curiosities", "tech", "oldweb"],
            "samples": 3,
            "language": "en"
        }))
        .expect("wander");
        let wiki = pipeline
            .steps
            .iter()
            .filter(|step| matches!(step, Step::Http(http) if http.id.starts_with("wiki_")))
            .count();
        let wiby = pipeline
            .steps
            .iter()
            .filter(|step| matches!(step, Step::Http(http) if http.id.starts_with("wiby_")))
            .count();
        assert_eq!(wiki, 3);
        assert_eq!(wiby, 3);
        let Step::Sample(sample) = pipeline.steps.last().expect("sample") else {
            panic!("wander sample");
        };
        assert_eq!(sample.from.len(), 8);
        assert_eq!(sample.samples, 3);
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
        assert!(search.steps.iter().any(|step| matches!(
            step,
            Step::Filter(FilterStep { path: Some(path), .. }) if path == "hits"
        )));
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
