use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize)]
pub struct SourceKindMeta {
    pub kind: &'static str,
    pub family: &'static str,
    pub connector: &'static str,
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

#[derive(Debug, Clone, Serialize)]
pub struct SourceExample {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub kind: &'static str,
    pub name: &'static str,
    pub labels: Vec<&'static str>,
    pub config: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_seconds: Option<u64>,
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

fn credential(key: &'static str, label: &'static str) -> SourceField {
    SourceField {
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

fn checks(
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
            family: "News",
            connector: "hackernews",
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
            family: "News",
            connector: "http",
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
            family: "Feeds",
            connector: "feed",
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
            family: "Web APIs",
            connector: "http",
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
            family: "Social",
            connector: "atproto",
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
            family: "Social",
            connector: "mastodon",
            label: "Mastodon",
            description: "A hashtag, public timeline, trending statuses, or one author on a Mastodon instance.",
            auth: "none",
            available: true,
            supports_backfill: true,
            phase: 2,
            default_interval_seconds: 900,
            min_interval_seconds: 300,
            docs: "https://docs.joinmastodon.org/methods/accounts/#statuses",
            fields: vec![
                with_placeholder(text("instance", "Instance", true), "mastodon.social"),
                select(
                    "mode",
                    "Feed",
                    "tag",
                    &[
                        ("tag", "Hashtag"),
                        ("author", "Author"),
                        ("public", "Public timeline"),
                        ("trends", "Trending statuses"),
                    ],
                ),
                with_placeholder(text("tag", "Hashtag", false), "rust"),
                with_help(
                    with_placeholder(text("author", "Author", false), "@louistrations"),
                    "Account handle, user@instance, or profile URL. Replies and boosts are excluded.",
                ),
                boolean("local", "Local only", true),
            ],
        },
        SourceKindMeta {
            kind: "lemmy",
            family: "Social",
            connector: "lemmy",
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
                boolean("include_nsfw", "Include sensitive media", false),
            ],
        },
        SourceKindMeta {
            kind: "piefed",
            family: "Social",
            connector: "piefed",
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
                boolean("include_nsfw", "Include sensitive media", false),
            ],
        },
        SourceKindMeta {
            kind: "civitai",
            family: "Media",
            connector: "civitai",
            label: "Model gallery",
            description: "Trending models from a public model gallery, with an optional mirror.",
            auth: "none",
            available: true,
            supports_backfill: false,
            phase: 1,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            docs: "",
            fields: vec![
                select(
                    "site",
                    "Site",
                    "civitai.com",
                    &[("civitai.com", "Primary"), ("civitai.red", "Mirror")],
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
                boolean("nsfw", "Include sensitive media", false),
                number("limit", "Limit", 20),
            ],
        },
        SourceKindMeta {
            kind: "steam",
            family: "Games",
            connector: "steam",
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
                    select(
                        "language",
                        "Language",
                        "all",
                        &[("all", "All languages"), ("en", "English only")],
                    ),
                    "Steam's news API has no language parameter. Feed detects each item and keeps only English when selected.",
                ),
                with_help(
                    with_placeholder(
                        text("feeds", "Feed filter", false),
                        "steam_community_announcements",
                    ),
                    "Optional comma-separated feed names. Blank uses the default news mix; official announcements avoid third-party language noise.",
                ),
            ],
        },
        SourceKindMeta {
            kind: "arxiv",
            family: "Research",
            connector: "feed",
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
            family: "Research",
            connector: "huggingface",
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
            kind: "twitch",
            family: "Video",
            connector: "twitch",
            label: "Twitch channel",
            description: "Live streams and VODs from one Twitch channel. Requires a local Twitch app connection.",
            auth: "app",
            available: true,
            supports_backfill: false,
            phase: 3,
            default_interval_seconds: 1800,
            min_interval_seconds: 900,
            docs: "https://dev.twitch.tv/docs/api/reference/",
            fields: vec![
                credential("credential_id", "Twitch connection"),
                with_placeholder(text("channel", "Channel login", true), "some_channel"),
                select(
                    "content",
                    "Content",
                    "both",
                    &[
                        ("both", "Live and VODs"),
                        ("live", "Live only"),
                        ("vods", "VODs only"),
                    ],
                ),
            ],
        },
        SourceKindMeta {
            kind: "youtube",
            family: "Video",
            connector: "youtube",
            label: "YouTube channel",
            description: "A YouTube channel. The public feed exposes 15 videos; a YouTube connection unlocks upload history.",
            auth: "none",
            available: true,
            supports_backfill: true,
            phase: 3,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            docs: "https://developers.google.com/youtube/v3/docs/playlistItems/list",
            fields: vec![with_help(
                with_placeholder(
                    text("channel", "Channel URL, handle, or ID", true),
                    "https://www.youtube.com/@Fireship",
                ),
                "Resolved to a UC... channel id on the first fetch and cached. Add a YouTube API key in Sources → Connections for full upload history.",
            )],
        },
        SourceKindMeta {
            kind: "github",
            family: "Code",
            connector: "feed",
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
        SourceKindMeta {
            kind: "anilist",
            family: "Anime",
            connector: "anilist",
            label: "AniList",
            description: "New anime entries from AniList, with backfill through older additions.",
            auth: "none",
            available: true,
            supports_backfill: true,
            phase: 3,
            default_interval_seconds: 3600,
            min_interval_seconds: 900,
            docs: "https://docs.anilist.co/guide/graphql",
            fields: vec![
                with_help(
                    checks(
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
                    "Music videos are excluded by default. New entries are detected by AniList ID order.",
                ),
                select(
                    "country",
                    "Country",
                    "any",
                    &[("any", "Any country"), ("JP", "Japan only")],
                ),
                boolean("include_adult", "Include mature entries", false),
            ],
        },
        SourceKindMeta {
            kind: "pipeline",
            family: "Web APIs",
            connector: "pipeline",
            label: "Pipeline",
            description: "A declarative HTTP/feed pipeline with request, map, fallback, and pagination steps.",
            auth: "optional",
            available: true,
            supports_backfill: true,
            phase: 4,
            default_interval_seconds: 1800,
            min_interval_seconds: 600,
            docs: "https://github.com/orqella/feed/blob/main/docs/PIPELINE_PLAN.md",
            fields: vec![
                with_help(
                    json_field(
                        "pipeline",
                        "Pipeline JSON",
                        "The pipeline document. The backend validates steps, limits, pagination, and mapping before saving.",
                    ),
                    "Advanced surface. Use a template or example to start from a known pipeline.",
                ),
                with_placeholder(text("credential_id", "Credential ID", false), "optional"),
            ],
        },
        SourceKindMeta {
            kind: "wander",
            family: "Discovery",
            connector: "wander",
            label: "Wander",
            description: "Random discovery items from indie blogs, Wikipedia, Hacker News, and the old web.",
            auth: "none",
            available: true,
            supports_backfill: false,
            phase: 3,
            default_interval_seconds: 6 * 60 * 60,
            min_interval_seconds: 30 * 60,
            docs: "https://indieblog.page/rss",
            fields: vec![
                with_help(
                    checks(
                        "decks",
                        "Decks",
                        &[
                            ("blogs", "Indie blogs"),
                            ("curiosities", "Curiosities"),
                            ("tech", "Tech"),
                            ("oldweb", "Old web"),
                        ],
                        &["blogs", "curiosities", "tech"],
                    ),
                    "Each selected deck contributes its own random samples. Old web uses Wiby's public JSON search.",
                ),
                with_help(
                    number("samples", "Samples per deck", 2),
                    "How many random items to draw from each selected deck on every refresh (1–10).",
                ),
                with_help(
                    with_placeholder(text("language", "Wikipedia language", false), "en"),
                    "Used by the Curiosities deck. Defaults to en.",
                ),
            ],
        },
    ]
}

/// Whether the legacy source kind can fetch older pages. Pipeline sources use
/// their own declaration instead of this static catalog value.
pub fn kind_supports_backfill(kind: &str) -> bool {
    source_kinds()
        .into_iter()
        .find(|meta| meta.kind == kind)
        .map(|meta| meta.supports_backfill)
        .unwrap_or(false)
}

pub fn source_supports_backfill(kind: &str, config: &Value) -> bool {
    if kind != "pipeline" {
        return kind_supports_backfill(kind);
    }
    config
        .get("pipeline")
        .and_then(|value| {
            if let Some(text) = value.as_str() {
                serde_json::from_str::<Value>(text).ok()
            } else {
                Some(value.clone())
            }
        })
        .and_then(|value| serde_json::from_value::<crate::pipeline::schema::Pipeline>(value).ok())
        .map(|pipeline| pipeline.supports_backfill())
        .unwrap_or(false)
}

/// Small, editable starting points shown above the generic source form.
pub fn presets() -> Vec<SourcePresetGroup> {
    vec![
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
        SourcePresetGroup {
            kind: "anilist",
            presets: vec![SourcePreset {
                label: "New anime",
                name: "AniList · New anime",
                config: json!({
                    "formats": ["TV", "TV_SHORT", "MOVIE", "OVA", "ONA", "SPECIAL"],
                    "country": "any",
                    "include_adult": false
                }),
                interval_seconds: Some(3_600),
            }],
        },
        SourcePresetGroup {
            kind: "wander",
            presets: vec![
                SourcePreset {
                    label: "Mixed wander",
                    name: "Wander",
                    config: json!({
                        "decks": ["blogs", "curiosities", "tech", "oldweb"],
                        "samples": 2,
                        "language": "en"
                    }),
                    interval_seconds: Some(6 * 60 * 60),
                },
                SourcePreset {
                    label: "Indie web",
                    name: "Wander · Indie web",
                    config: json!({
                        "decks": ["blogs", "oldweb"],
                        "samples": 3,
                        "language": "en"
                    }),
                    interval_seconds: Some(6 * 60 * 60),
                },
                SourcePreset {
                    label: "Curiosities",
                    name: "Wander · Curiosities",
                    config: json!({
                        "decks": ["curiosities"],
                        "samples": 4,
                        "language": "en"
                    }),
                    interval_seconds: Some(6 * 60 * 60),
                },
                SourcePreset {
                    label: "Tech",
                    name: "Wander · Tech",
                    config: json!({
                        "decks": ["tech"],
                        "samples": 4,
                        "language": "en"
                    }),
                    interval_seconds: Some(6 * 60 * 60),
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
            assert!(!kind.family.is_empty(), "{} has no family", kind.kind);
            assert!(!kind.connector.is_empty(), "{} has no connector", kind.kind);
        }
        assert!(seen.contains("bluesky"));
        assert!(seen.contains("github"));
    }
}
