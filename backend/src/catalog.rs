use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize)]
pub struct SourceKindMeta {
    pub kind: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub auth: &'static str,
    pub available: bool,
    pub supports_backfill: bool,
    pub phase: u8,
    pub default_interval_seconds: u64,
    pub min_interval_seconds: u64,
    pub docs: &'static str,
    pub fields: Vec<SourceField>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceField {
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

#[derive(Debug, Clone, Serialize)]
pub struct SourcePreset {
    pub label: &'static str,
    pub name: &'static str,
    pub config: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourcePresetGroup {
    pub kind: &'static str,
    pub presets: Vec<SourcePreset>,
}

fn text(key: &'static str, label: &'static str, required: bool) -> SourceField {
    SourceField {
        key,
        label,
        field_type: "text",
        required,
        default: None,
        options: Vec::new(),
        placeholder: None,
        help: None,
    }
}

fn number(key: &'static str, label: &'static str, default: i64) -> SourceField {
    SourceField {
        key,
        label,
        field_type: "number",
        required: true,
        default: Some(json!(default)),
        options: Vec::new(),
        placeholder: None,
        help: None,
    }
}

fn boolean(key: &'static str, label: &'static str, default: bool) -> SourceField {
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

fn select(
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

fn with_placeholder(mut field: SourceField, placeholder: &'static str) -> SourceField {
    field.placeholder = Some(placeholder);
    field
}

fn with_help(mut field: SourceField, help: &'static str) -> SourceField {
    field.help = Some(help);
    field
}

fn json_field(key: &'static str, label: &'static str, help: &'static str) -> SourceField {
    with_help(
        SourceField {
            key,
            label,
            field_type: "json",
            required: false,
            default: None,
            options: Vec::new(),
            placeholder: Some("{ \"items\": \"data\", \"title\": \"title\" }"),
            help: None,
        },
        help,
    )
}

/// The catalog is the UI's source-form schema. It is also a compact statement
/// of what the ingestion layer intends to support. `available` flips to true
/// as each adapter lands.
pub fn source_kinds() -> Vec<SourceKindMeta> {
    vec![
        SourceKindMeta {
            kind: "hackernews",
            label: "Hacker News",
            description: "HN front page, new/best/Ask/Show/Jobs, or a search query.",
            auth: "none",
            available: true,
            supports_backfill: false,
            phase: 1,
            default_interval_seconds: 300,
            min_interval_seconds: 120,
            docs: "https://github.com/HackerNews/API",
            fields: vec![
                select(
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
                with_help(
                    with_placeholder(text("query", "Search query", false), "rust compiler"),
                    "Optional Algolia search query. When set, the search feed is used instead of the list.",
                ),
            ],
        },
        SourceKindMeta {
            kind: "lobsters",
            label: "Lobsters",
            description: "Hottest, newest, or a tagged Lobsters feed.",
            auth: "none",
            available: true,
            supports_backfill: false,
            phase: 1,
            default_interval_seconds: 600,
            min_interval_seconds: 300,
            docs: "https://lobste.rs/about",
            fields: vec![
                select(
                    "feed",
                    "Feed",
                    "hottest",
                    &[("hottest", "Hottest"), ("newest", "Newest")],
                ),
                with_placeholder(text("tag", "Tag", false), "programming"),
            ],
        },
        SourceKindMeta {
            kind: "rss",
            label: "RSS / Atom / JSON Feed",
            description: "Any public feed URL. The universal fallback.",
            auth: "none",
            available: true,
            supports_backfill: false,
            phase: 1,
            default_interval_seconds: 1800,
            min_interval_seconds: 600,
            docs: "https://www.rssboard.org/rss-specification",
            fields: vec![with_placeholder(
                text("url", "Feed URL", true),
                "https://example.com/feed.xml",
            )],
        },
        SourceKindMeta {
            kind: "json",
            label: "Custom JSON API",
            description: "Any public JSON endpoint with a configurable field mapping.",
            auth: "none",
            available: true,
            supports_backfill: true,
            phase: 1,
            default_interval_seconds: 1800,
            min_interval_seconds: 600,
            docs: "https://www.json.org/json-en.html",
            fields: vec![
                with_placeholder(
                    text("url", "API URL", true),
                    "https://example.com/api/items?limit=30",
                ),
                json_field(
                    "mapping",
                    "Field mapping",
                    "Optional JSON mapping: items, id, title, url, published, author, summary, content, content_format, tags, language, media, media_url, media_alt, score, comments, content_warning, next_url. Paths use dots (data.items, user.name) or JSON Pointer (/data/items).",
                ),
            ],
        },
        SourceKindMeta {
            kind: "bluesky",
            label: "Bluesky",
            description: "A public custom feed or one author's feed.",
            auth: "none",
            available: true,
            supports_backfill: true,
            phase: 2,
            default_interval_seconds: 600,
            min_interval_seconds: 300,
            docs: "https://docs.bsky.app/docs/api/app-bsky-feed-get-feed",
            fields: vec![
                select(
                    "mode",
                    "Mode",
                    "feed",
                    &[("feed", "Custom feed"), ("author", "Author")],
                ),
                with_help(
                    with_placeholder(
                        text("feed_uri", "Feed AT-URI", false),
                        "at://did:plc:.../app.bsky.feed.generator/whats-hot",
                    ),
                    "Required for custom feeds. Use any public feed generator URI.",
                ),
                with_placeholder(text("actor", "Author handle or DID", false), "bsky.app"),
                select(
                    "filter",
                    "Author posts",
                    "posts_no_replies",
                    &[
                        ("posts_no_replies", "Posts, no replies"),
                        ("posts_with_replies", "Posts and replies"),
                        ("posts_and_author_threads", "Posts and author threads"),
                    ],
                ),
            ],
        },
        SourceKindMeta {
            kind: "mastodon",
            label: "Mastodon",
            description: "A hashtag, public timeline, or trending statuses on one instance.",
            auth: "none",
            available: true,
            supports_backfill: true,
            phase: 2,
            default_interval_seconds: 900,
            min_interval_seconds: 300,
            docs: "https://docs.joinmastodon.org/methods/timelines/",
            fields: vec![
                with_placeholder(text("instance", "Instance", true), "mastodon.social"),
                select(
                    "mode",
                    "Feed",
                    "tag",
                    &[
                        ("tag", "Hashtag"),
                        ("public", "Public timeline"),
                        ("trends", "Trending statuses"),
                    ],
                ),
                with_placeholder(text("tag", "Hashtag", false), "rust"),
                boolean("local", "Local only", true),
            ],
        },
        SourceKindMeta {
            kind: "lemmy",
            label: "Lemmy",
            description: "One community on a Lemmy instance.",
            auth: "none",
            available: true,
            supports_backfill: true,
            phase: 2,
            default_interval_seconds: 900,
            min_interval_seconds: 300,
            docs: "https://join-lemmy.org/api/main",
            fields: vec![
                with_placeholder(text("instance", "Instance", true), "lemmy.world"),
                with_placeholder(text("community", "Community", true), "technology"),
                select(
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
                boolean("include_nsfw", "Include NSFW", false),
            ],
        },
        SourceKindMeta {
            kind: "piefed",
            label: "PieFed",
            description: "One community or topic on a PieFed instance.",
            auth: "none",
            available: true,
            supports_backfill: true,
            phase: 2,
            default_interval_seconds: 900,
            min_interval_seconds: 300,
            docs: "https://freamon.github.io/piefed-api/",
            fields: vec![
                with_placeholder(text("instance", "Instance", true), "piefed.social"),
                with_placeholder(text("community", "Community", false), "technology"),
                with_help(
                    text("topic_id", "Topic ID", false),
                    "Optional PieFed topic filter; use instead of a community.",
                ),
                with_help(
                    text("feed_id", "Feed ID", false),
                    "Optional PieFed feed filter; use instead of a community.",
                ),
                select(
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
                boolean("include_nsfw", "Include NSFW", false),
            ],
        },
        SourceKindMeta {
            kind: "civitai",
            label: "Civitai",
            description: "Trending models from Civitai, with an optional civitai.red mirror.",
            auth: "none",
            available: true,
            supports_backfill: false,
            phase: 1,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            docs: "https://developer.civitai.com/site/",
            fields: vec![
                select(
                    "site",
                    "Site",
                    "civitai.com",
                    &[
                        ("civitai.com", "civitai.com"),
                        ("civitai.red", "civitai.red"),
                    ],
                ),
                select(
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
                select(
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
                with_placeholder(text("types", "Types", false), "Checkpoint,LORA"),
                with_placeholder(text("query", "Search", false), "anime"),
                with_placeholder(text("tag", "Tag", false), "illustration"),
                boolean("nsfw", "Include NSFW", false),
                number("limit", "Limit", 20),
            ],
        },
        SourceKindMeta {
            kind: "steam",
            label: "Steam News",
            description: "News and announcements for one Steam app.",
            auth: "none",
            available: true,
            supports_backfill: false,
            phase: 3,
            default_interval_seconds: 1800,
            min_interval_seconds: 600,
            docs: "https://steamcommunity.com/dev",
            fields: vec![
                number("app_id", "Steam App ID", 440),
                with_help(
                    with_placeholder(
                        text("feeds", "Feed filter", false),
                        "steam_community_announcements",
                    ),
                    "Optional comma-separated feed names. Blank uses the default news mix.",
                ),
            ],
        },
        SourceKindMeta {
            kind: "arxiv",
            label: "arXiv",
            description: "A category or search query from the arXiv API.",
            auth: "none",
            available: true,
            supports_backfill: false,
            phase: 3,
            default_interval_seconds: 86400,
            min_interval_seconds: 3600,
            docs: "https://info.arxiv.org/help/api/index.html",
            fields: vec![
                with_help(
                    with_placeholder(text("query", "Query", true), "cat:cs.AI OR cat:cs.LG"),
                    "arXiv query syntax: cat:, au:, ti:, abs:, all:; AND/OR/ANDNOT; quoted phrases.",
                ),
                number("max_results", "Max results per run", 50),
            ],
        },
        SourceKindMeta {
            kind: "huggingface",
            label: "Hugging Face",
            description: "Trending models, datasets, spaces, or daily papers.",
            auth: "none",
            available: true,
            supports_backfill: true,
            phase: 3,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            docs: "https://huggingface.co/docs/hub/en/api",
            fields: vec![
                select(
                    "mode",
                    "Mode",
                    "models",
                    &[
                        ("models", "Models"),
                        ("datasets", "Datasets"),
                        ("spaces", "Spaces"),
                        ("daily_papers", "Daily papers"),
                    ],
                ),
                with_placeholder(text("query", "Search", false), "qwen"),
                number("limit", "Limit", 50),
            ],
        },
        SourceKindMeta {
            kind: "youtube",
            label: "YouTube channel",
            description: "The latest videos from one channel, via the public channel feed.",
            auth: "none",
            available: true,
            supports_backfill: false,
            phase: 3,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            docs: "https://www.youtube.com/feeds/videos.xml",
            fields: vec![with_help(
                with_placeholder(
                    text("channel", "Channel URL, handle, or ID", true),
                    "https://www.youtube.com/@Fireship",
                ),
                "Resolved to a UC... channel id on the first fetch and cached.",
            )],
        },
        SourceKindMeta {
            kind: "github",
            label: "GitHub",
            description: "Releases, tags, or commits from a public repository.",
            auth: "none",
            available: true,
            supports_backfill: false,
            phase: 3,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            docs: "https://docs.github.com/en/rest",
            fields: vec![
                with_placeholder(text("repo", "Repository", true), "rust-lang/rust"),
                select(
                    "feed",
                    "Feed",
                    "releases",
                    &[
                        ("releases", "Releases"),
                        ("tags", "Tags"),
                        ("commits", "Commits"),
                    ],
                ),
                with_placeholder(text("branch", "Branch", false), "main"),
            ],
        },
    ]
}

/// Small, editable starting points shown above the generic source form.
pub fn presets() -> Vec<SourcePresetGroup> {
    vec![
        SourcePresetGroup {
            kind: "json",
            presets: vec![
                SourcePreset {
                    label: "Danbooru general",
                    name: "Danbooru · General",
                    config: json!({
                        "url": "https://danbooru.donmai.us/posts.json?limit=40&tags=rating%3Ageneral",
                        "mapping": {
                            "id": "id",
                            "title_template": "Danbooru #{id}",
                            "url_template": "https://danbooru.donmai.us/posts/{id}",
                            "published": "created_at",
                            "media": "preview_file_url",
                            "media_width": "image_width",
                            "media_height": "image_height",
                            "tags": "tag_string",
                            "tags_separator": " ",
                            "score": "score"
                        }
                    }),
                    interval_seconds: Some(1_800),
                },
                SourcePreset {
                    label: "Konachan safe",
                    name: "Konachan · Safe",
                    config: json!({
                        "url": "https://konachan.net/post.json?limit=40&tags=rating%3Asafe",
                        "mapping": {
                            "id": "id",
                            "title_template": "Konachan #{id}",
                            "url_template": "https://konachan.net/post/show/{id}",
                            "published": "created_at",
                            "author": "author",
                            "media": "preview_url",
                            "media_width": "preview_width",
                            "media_height": "preview_height",
                            "tags": "tags",
                            "tags_separator": " ",
                            "score": "score"
                        }
                    }),
                    interval_seconds: Some(1_800),
                },
                SourcePreset {
                    label: "Sakugabooru safe",
                    name: "Sakugabooru · Safe",
                    config: json!({
                        "url": "https://www.sakugabooru.com/post.json?limit=40&tags=rating%3Asafe",
                        "mapping": {
                            "id": "id",
                            "title_template": "Sakugabooru #{id}",
                            "url_template": "https://www.sakugabooru.com/post/show/{id}",
                            "published": "created_at",
                            "author": "author",
                            "media": "preview_url",
                            "media_width": "preview_width",
                            "media_height": "preview_height",
                            "tags": "tags",
                            "tags_separator": " ",
                            "score": "score"
                        }
                    }),
                    interval_seconds: Some(1_800),
                },
                SourcePreset {
                    label: "Danbooru explicit",
                    name: "Danbooru · Explicit",
                    config: json!({
                        "url": "https://danbooru.donmai.us/posts.json?limit=40&tags=rating%3Aexplicit",
                        "mapping": {
                            "id": "id",
                            "title_template": "Danbooru #{id}",
                            "url_template": "https://danbooru.donmai.us/posts/{id}",
                            "published": "created_at",
                            "media": "preview_file_url",
                            "media_width": "image_width",
                            "media_height": "image_height",
                            "tags": "tag_string",
                            "tags_separator": " ",
                            "score": "score",
                            "sensitive_media": "rating",
                            "sensitive_media_values": ["questionable", "explicit", "sensitive"]
                        }
                    }),
                    interval_seconds: Some(1_800),
                },
                SourcePreset {
                    label: "Konachan explicit",
                    name: "Konachan · Explicit",
                    config: json!({
                        "url": "https://konachan.com/post.json?limit=40&tags=rating%3Aexplicit",
                        "mapping": {
                            "id": "id",
                            "title_template": "Konachan #{id}",
                            "url_template": "https://konachan.com/post/show/{id}",
                            "published": "created_at",
                            "author": "author",
                            "media": "preview_url",
                            "media_width": "preview_width",
                            "media_height": "preview_height",
                            "tags": "tags",
                            "tags_separator": " ",
                            "score": "score",
                            "sensitive_media": "rating",
                            "sensitive_media_values": ["questionable", "explicit", "sensitive"]
                        }
                    }),
                    interval_seconds: Some(1_800),
                },
                SourcePreset {
                    label: "Yande.re explicit",
                    name: "Yande.re · Explicit",
                    config: json!({
                        "url": "https://yande.re/post.json?limit=40&tags=rating%3Aexplicit",
                        "mapping": {
                            "id": "id",
                            "title_template": "Yande.re #{id}",
                            "url_template": "https://yande.re/post/show/{id}",
                            "published": "created_at",
                            "author": "author",
                            "media": "preview_url",
                            "media_width": "preview_width",
                            "media_height": "preview_height",
                            "tags": "tags",
                            "tags_separator": " ",
                            "score": "score",
                            "sensitive_media": "rating",
                            "sensitive_media_values": ["questionable", "explicit", "sensitive"]
                        }
                    }),
                    interval_seconds: Some(1_800),
                },
                SourcePreset {
                    label: "Xbooru explicit",
                    name: "Xbooru · Explicit",
                    config: json!({
                        "url": "https://xbooru.com/index.php?page=dapi&s=post&q=index&json=1&limit=40&tags=rating%3Aexplicit",
                        "mapping": {
                            "id": "id",
                            "title_template": "Xbooru #{id}",
                            "url_template": "https://xbooru.com/index.php?page=post&s=view&id={id}",
                            "published": "change",
                            "author": "owner",
                            "media": "preview_url",
                            "tags": "tags",
                            "tags_separator": " ",
                            "score": "score",
                            "comments": "comment_count",
                            "sensitive_media": "rating",
                            "sensitive_media_values": ["questionable", "explicit", "sensitive"]
                        }
                    }),
                    interval_seconds: Some(1_800),
                },
                SourcePreset {
                    label: "Safebooru newest",
                    name: "Safebooru · Newest",
                    config: json!({
                        "url": "https://safebooru.org/index.php?page=dapi&s=post&q=index&json=1&limit=40&tags=rating%3Asafe",
                        "mapping": {
                            "id": "id",
                            "title_template": "Safebooru #{id}",
                            "url_template": "https://safebooru.org/index.php?page=post&s=view&id={id}",
                            "published": "change",
                            "author": "owner",
                            "media": "preview_url",
                            "tags": "tags",
                            "tags_separator": " ",
                            "score": "score",
                            "comments": "comment_count"
                        }
                    }),
                    interval_seconds: Some(1_800),
                },
            ],
        },
        SourcePresetGroup {
            kind: "arxiv",
            presets: vec![
                SourcePreset {
                    label: "cs.AI",
                    name: "arXiv · cs.AI",
                    config: json!({ "query": "cat:cs.AI", "max_results": 50 }),
                    interval_seconds: Some(86_400),
                },
                SourcePreset {
                    label: "cs.CL",
                    name: "arXiv · cs.CL",
                    config: json!({ "query": "cat:cs.CL", "max_results": 50 }),
                    interval_seconds: Some(86_400),
                },
                SourcePreset {
                    label: "cs.LG",
                    name: "arXiv · cs.LG",
                    config: json!({ "query": "cat:cs.LG", "max_results": 50 }),
                    interval_seconds: Some(86_400),
                },
            ],
        },
        SourcePresetGroup {
            kind: "huggingface",
            presets: vec![
                SourcePreset {
                    label: "Daily papers",
                    name: "Hugging Face · Daily Papers",
                    config: json!({ "mode": "daily_papers", "limit": 50 }),
                    interval_seconds: Some(3_600),
                },
                SourcePreset {
                    label: "Trending models",
                    name: "Hugging Face · Trending Models",
                    config: json!({ "mode": "models", "limit": 50 }),
                    interval_seconds: Some(3_600),
                },
                SourcePreset {
                    label: "Trending datasets",
                    name: "Hugging Face · Trending Datasets",
                    config: json!({ "mode": "datasets", "limit": 50 }),
                    interval_seconds: Some(3_600),
                },
                SourcePreset {
                    label: "Trending spaces",
                    name: "Hugging Face · Trending Spaces",
                    config: json!({ "mode": "spaces", "limit": 50 }),
                    interval_seconds: Some(3_600),
                },
            ],
        },
        SourcePresetGroup {
            kind: "steam",
            presets: vec![
                SourcePreset {
                    label: "Team Fortress 2",
                    name: "Steam · Team Fortress 2",
                    config: json!({ "app_id": 440 }),
                    interval_seconds: Some(1_800),
                },
                SourcePreset {
                    label: "Dota 2",
                    name: "Steam · Dota 2",
                    config: json!({ "app_id": 570 }),
                    interval_seconds: Some(1_800),
                },
                SourcePreset {
                    label: "Counter-Strike 2",
                    name: "Steam · Counter-Strike 2",
                    config: json!({ "app_id": 730 }),
                    interval_seconds: Some(1_800),
                },
            ],
        },
        SourcePresetGroup {
            kind: "youtube",
            presets: vec![
                SourcePreset {
                    label: "Fireship",
                    name: "YouTube · Fireship",
                    config: json!({ "channel": "https://www.youtube.com/@Fireship" }),
                    interval_seconds: Some(3_600),
                },
                SourcePreset {
                    label: "Computerphile",
                    name: "YouTube · Computerphile",
                    config: json!({ "channel": "https://www.youtube.com/@Computerphile" }),
                    interval_seconds: Some(3_600),
                },
            ],
        },
        SourcePresetGroup {
            kind: "github",
            presets: vec![
                SourcePreset {
                    label: "rust-lang/rust",
                    name: "GitHub · rust-lang/rust",
                    config: json!({ "repo": "rust-lang/rust", "feed": "releases" }),
                    interval_seconds: Some(3_600),
                },
                SourcePreset {
                    label: "astral-sh/uv",
                    name: "GitHub · astral-sh/uv",
                    config: json!({ "repo": "astral-sh/uv", "feed": "releases" }),
                    interval_seconds: Some(3_600),
                },
                SourcePreset {
                    label: "oven-sh/bun",
                    name: "GitHub · oven-sh/bun",
                    config: json!({ "repo": "oven-sh/bun", "feed": "releases" }),
                    interval_seconds: Some(3_600),
                },
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_catalog_kind_is_available_and_unique() {
        let kinds = source_kinds();
        let mut seen = HashSet::new();
        for kind in &kinds {
            assert!(seen.insert(kind.kind), "duplicate kind {}", kind.kind);
            assert!(kind.available, "{} is still marked unavailable", kind.kind);
            assert!(!kind.fields.is_empty(), "{} has no fields", kind.kind);
        }
        assert!(seen.contains("bluesky"));
        assert!(seen.contains("github"));
    }
}
