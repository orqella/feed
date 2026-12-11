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
            ContentMode, ExpandStep, FeedStep, FilterStep, HttpMethod, HttpStep, Limits, MapStep,
            Output, Pagination, PaginationKind, ParseMode, Pipeline, Step,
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

fn hf_mapping(value: Value) -> Result<Mapping, PipelineError> {
    Mapping::from_value(&value).map_err(|error| PipelineError::Invalid(error.to_string()))
}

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
}
