use serde_json::{Value, json};

use crate::{
    adapters::{AdapterError, FetchResult},
    catalog::{SourceExample, SourceKindMeta, source_kinds},
};

/// A recipe is a source definition: what a user sees in the catalog and what
/// parameters they configure. The connector is the engine that performs the
/// request. Recipes may transform their fields into a connector config, but
/// they never perform network I/O themselves.
pub struct Recipe {
    pub meta: SourceKindMeta,
    pub build: Option<RecipeBuildFn>,
}

/// Builds a connector config from a recipe's user fields.
pub type RecipeBuildFn = fn(&Value) -> Result<RecipeBuild, AdapterError>;

/// The connector-specific configuration produced from a recipe's user fields.
/// RecipeAdapter applies the post-processing steps after the connector returns.
pub struct RecipeBuild {
    pub config: Value,
    pub host: String,
    pub name: Option<String>,
    pub labels: Vec<String>,
    pub static_tags: Vec<String>,
    pub postprocess: Option<fn(&mut FetchResult)>,
}

pub fn recipes() -> Vec<Recipe> {
    source_kinds()
        .into_iter()
        .map(|meta| {
            let build: Option<RecipeBuildFn> = match meta.kind {
                "lobsters" => Some(build_lobsters),
                "github" => Some(build_github),
                "arxiv" => Some(build_arxiv),
                _ => None,
            };
            Recipe { meta, build }
        })
        .collect()
}

/// Curated starting points for the add-source dialog. Each example is a valid
/// source config for its recipe, so selecting one is the same as filling the
/// form by hand.
pub fn examples() -> Vec<SourceExample> {
    let lobsters = build_lobsters(&json!({ "feed": "hottest" })).expect("lobsters example");
    vec![
        SourceExample {
            id: "hackernews",
            label: "Hacker News",
            description: "Top stories from the Hacker News API.",
            kind: "hackernews",
            name: "Hacker News · Top",
            labels: vec!["news", "tech"],
            config: json!({ "list": "top" }),
            interval_seconds: Some(300),
        },
        SourceExample {
            id: "lobsters",
            label: "Lobsters",
            description: "Hottest links from lobste.rs, with the JSON mapping filled in.",
            kind: "json",
            name: "Lobsters · Hottest",
            labels: vec!["news", "tech"],
            config: lobsters.config,
            interval_seconds: Some(600),
        },
        SourceExample {
            id: "github",
            label: "GitHub releases",
            description: "Release notes from a public repository.",
            kind: "github",
            name: "GitHub · rust-lang/rust",
            labels: vec!["code", "github"],
            config: json!({ "repo": "rust-lang/rust", "feed": "releases" }),
            interval_seconds: Some(3_600),
        },
        SourceExample {
            id: "arxiv",
            label: "arXiv papers",
            description: "Latest computation and language papers.",
            kind: "arxiv",
            name: "arXiv · cs.CL",
            labels: vec!["research", "papers", "arxiv"],
            config: json!({ "query": "cat:cs.CL", "max_results": 50 }),
            interval_seconds: Some(86_400),
        },
        SourceExample {
            id: "bluesky",
            label: "Bluesky author",
            description: "Posts from one public Bluesky account.",
            kind: "bluesky",
            name: "Bluesky · @bsky.app",
            labels: vec!["social"],
            config: json!({
                "mode": "author",
                "actor": "bsky.app",
                "filter": "posts_no_replies"
            }),
            interval_seconds: Some(600),
        },
        SourceExample {
            id: "mastodon",
            label: "Mastodon hashtag",
            description: "A hashtag feed from a Mastodon instance.",
            kind: "mastodon",
            name: "Mastodon · #rust",
            labels: vec!["social"],
            config: json!({
                "instance": "mastodon.social",
                "mode": "tag",
                "tag": "rust",
                "local": true
            }),
            interval_seconds: Some(900),
        },
        SourceExample {
            id: "lemmy",
            label: "Lemmy community",
            description: "One community from a Lemmy instance.",
            kind: "lemmy",
            name: "Lemmy · technology",
            labels: vec!["social"],
            config: json!({
                "instance": "lemmy.world",
                "community": "technology",
                "sort": "Hot"
            }),
            interval_seconds: Some(900),
        },
        SourceExample {
            id: "piefed",
            label: "PieFed community",
            description: "One community from a PieFed instance.",
            kind: "piefed",
            name: "PieFed · technology",
            labels: vec!["social"],
            config: json!({
                "instance": "piefed.social",
                "community": "technology",
                "sort": "Hot"
            }),
            interval_seconds: Some(900),
        },
        SourceExample {
            id: "steam",
            label: "Steam news",
            description: "Announcements for one Steam app.",
            kind: "steam",
            name: "Steam · Team Fortress 2",
            labels: vec!["games"],
            config: json!({ "app_id": 440 }),
            interval_seconds: Some(1_800),
        },
        SourceExample {
            id: "huggingface",
            label: "Hugging Face papers",
            description: "Daily papers from Hugging Face.",
            kind: "huggingface",
            name: "Hugging Face · Daily Papers",
            labels: vec!["research", "papers"],
            config: json!({ "mode": "daily_papers", "limit": 50 }),
            interval_seconds: Some(3_600),
        },
        SourceExample {
            id: "youtube",
            label: "YouTube channel",
            description: "Public uploads from one channel.",
            kind: "youtube",
            name: "YouTube · Fireship",
            labels: vec!["video"],
            config: json!({ "channel": "https://www.youtube.com/@Fireship" }),
            interval_seconds: Some(3_600),
        },
        SourceExample {
            id: "anilist",
            label: "AniList new anime",
            description: "New anime entries from AniList.",
            kind: "anilist",
            name: "AniList · New anime",
            labels: vec!["anime"],
            config: json!({
                "formats": ["TV", "TV_SHORT", "MOVIE", "OVA", "ONA", "SPECIAL"],
                "country": "any"
            }),
            interval_seconds: Some(3_600),
        },
        SourceExample {
            id: "wander",
            label: "Wander",
            description: "Random discovery across the indie web.",
            kind: "wander",
            name: "Wander",
            labels: vec!["discovery"],
            config: json!({
                "decks": ["blogs", "curiosities", "tech", "oldweb"],
                "samples": 2,
                "language": "en"
            }),
            interval_seconds: Some(6 * 60 * 60),
        },
    ]
}

fn build_lobsters(config: &Value) -> Result<RecipeBuild, AdapterError> {
    let feed = config
        .get("feed")
        .and_then(Value::as_str)
        .unwrap_or("hottest");
    if !matches!(feed, "hottest" | "newest") {
        return Err(AdapterError::InvalidConfig(
            "lobsters feed must be hottest or newest".to_string(),
        ));
    }
    let tag = config
        .get("tag")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(tag) = tag
        && !tag
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(AdapterError::InvalidConfig(
            "lobsters tag contains unsupported characters".to_string(),
        ));
    }
    let url = tag
        .map(|tag| format!("https://lobste.rs/t/{tag}.json"))
        .unwrap_or_else(|| format!("https://lobste.rs/{feed}.json"));
    let mapping = json!({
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
    });
    Ok(RecipeBuild {
        config: json!({ "url": url, "mapping": mapping }),
        host: "lobste.rs".to_string(),
        name: Some(match tag {
            Some(tag) => format!("Lobsters · {tag}"),
            None => format!("Lobsters · {feed}"),
        }),
        labels: vec!["news".to_string(), "tech".to_string()],
        static_tags: Vec::new(),
        postprocess: None,
    })
}

fn build_github(config: &Value) -> Result<RecipeBuild, AdapterError> {
    let repo = config
        .get("repo")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AdapterError::InvalidConfig("repo is required".to_string()))?;
    let parts: Vec<&str> = repo.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || !part
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        })
    {
        return Err(AdapterError::InvalidConfig(
            "repository must be owner/name".to_string(),
        ));
    }
    let feed = config
        .get("feed")
        .and_then(Value::as_str)
        .unwrap_or("releases");
    if !matches!(feed, "releases" | "tags" | "commits") {
        return Err(AdapterError::InvalidConfig(
            "unknown github feed".to_string(),
        ));
    }
    let branch = config
        .get("branch")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("main");
    if !branch
        .chars()
        .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(AdapterError::InvalidConfig(
            "github branch contains unsupported characters".to_string(),
        ));
    }
    let url = match feed {
        "tags" => format!("https://github.com/{repo}/tags.atom"),
        "commits" => format!("https://github.com/{repo}/commits/{branch}.atom"),
        _ => format!("https://github.com/{repo}/releases.atom"),
    };
    Ok(RecipeBuild {
        config: json!({ "url": url }),
        host: "github.com".to_string(),
        name: Some(format!("GitHub · {repo}")),
        labels: vec!["code".to_string(), "github".to_string()],
        static_tags: vec![feed.to_string(), "github".to_string(), repo.to_string()],
        postprocess: None,
    })
}

fn build_arxiv(config: &Value) -> Result<RecipeBuild, AdapterError> {
    let query = config
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AdapterError::InvalidConfig("query is required".to_string()))?;
    if query.chars().count() > 1000 {
        return Err(AdapterError::InvalidConfig(
            "arXiv query is too long".to_string(),
        ));
    }
    let max_results = config
        .get("max_results")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .clamp(1, 200);
    let mut url = url::Url::parse("https://export.arxiv.org/api/query")
        .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
    url.query_pairs_mut()
        .append_pair("search_query", query)
        .append_pair("sortBy", "submittedDate")
        .append_pair("sortOrder", "descending")
        .append_pair("start", "0")
        .append_pair("max_results", &max_results.to_string());
    Ok(RecipeBuild {
        config: json!({ "url": url.as_str() }),
        host: "export.arxiv.org".to_string(),
        name: Some(format!(
            "arXiv · {}",
            query.chars().take(48).collect::<String>()
        )),
        labels: vec![
            "research".to_string(),
            "papers".to_string(),
            "arxiv".to_string(),
        ],
        static_tags: vec!["arxiv".to_string()],
        postprocess: Some(arxiv_postprocess),
    })
}

fn arxiv_postprocess(result: &mut FetchResult) {
    for item in &mut result.items {
        if !item.tags.iter().any(|tag| tag == "arxiv") {
            item.tags.push("arxiv".to_string());
        }
        if let Some(id) = item
            .url
            .as_deref()
            .and_then(arxiv_id)
            .or_else(|| arxiv_id(&item.external_id))
        {
            item.dedupe_url = Some(format!("https://arxiv.org/abs/{id}"));
        }
    }
}

fn arxiv_id(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let candidate = raw
        .strip_prefix("https://arxiv.org/abs/")
        .or_else(|| raw.strip_prefix("http://arxiv.org/abs/"))
        .unwrap_or(raw);
    if candidate.is_empty()
        || candidate.starts_with('/')
        || candidate.ends_with('/')
        || candidate.contains(char::is_whitespace)
    {
        return None;
    }
    let base = candidate
        .rsplit_once('v')
        .filter(|(base, version)| {
            !base.is_empty() && !version.is_empty() && version.chars().all(|ch| ch.is_ascii_digit())
        })
        .map(|(base, _)| base)
        .unwrap_or(candidate);
    if base
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '/'))
    {
        Some(base.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn examples_are_valid_and_unique() {
        let registry = crate::adapters::AdapterRegistry::built_in();
        let mut seen = HashSet::new();
        for example in examples() {
            assert!(seen.insert(example.id), "duplicate example {}", example.id);
            let adapter = registry
                .get(example.kind)
                .unwrap_or_else(|| panic!("{} has no adapter", example.kind));
            adapter
                .validate(&example.config)
                .unwrap_or_else(|error| panic!("{} is invalid: {error}", example.id));
        }
    }

    #[test]
    fn builds_lobsters_as_a_json_recipe() {
        let built = build_lobsters(&json!({ "feed": "newest", "tag": "rust" })).expect("recipe");
        assert_eq!(built.host, "lobste.rs");
        assert_eq!(built.config["url"], "https://lobste.rs/t/rust.json");
        assert_eq!(built.config["mapping"]["id"], "short_id");
        assert_eq!(built.config["mapping"]["url_fallback"], "short_id_url");
        assert_eq!(built.config["mapping"]["default_language"], "en");
        assert_eq!(built.name.as_deref(), Some("Lobsters · rust"));
    }

    #[test]
    fn builds_github_and_arxiv_as_feed_recipes() {
        let github =
            build_github(&json!({ "repo": "rust-lang/rust", "feed": "releases" })).expect("github");
        assert_eq!(github.host, "github.com");
        assert_eq!(
            github.config["url"],
            "https://github.com/rust-lang/rust/releases.atom"
        );
        assert!(github.static_tags.contains(&"github".to_string()));
        assert!(github.static_tags.contains(&"rust-lang/rust".to_string()));

        let arxiv =
            build_arxiv(&json!({ "query": "cat:cs.AI", "max_results": 10 })).expect("arxiv");
        assert_eq!(arxiv.host, "export.arxiv.org");
        assert!(
            arxiv.config["url"]
                .as_str()
                .unwrap()
                .contains("max_results=10")
        );
        assert!(arxiv.static_tags.contains(&"arxiv".to_string()));
    }

    #[test]
    fn arxiv_postprocess_adds_a_base_dedupe_url() {
        let mut result = FetchResult::default();
        result.items.push(crate::model::NormalizedItem {
            external_id: "http://arxiv.org/abs/2612.04896v2".to_string(),
            url: Some("https://arxiv.org/abs/2612.04896v2".to_string()),
            dedupe_url: None,
            title: "Paper".to_string(),
            author: None,
            author_url: None,
            published_at: None,
            summary_html: None,
            content_warning: None,
            sensitive_media: false,
            content_html: None,
            content_text: None,
            language: None,
            tags: Vec::new(),
            media: Vec::new(),
            score: None,
            comments_count: None,
            raw_json: None,
        });
        arxiv_postprocess(&mut result);
        assert_eq!(
            result.items[0].dedupe_url.as_deref(),
            Some("https://arxiv.org/abs/2612.04896")
        );
    }
}
