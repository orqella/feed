use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::Value;

use super::{
    Adapter, AdapterError, FetchContext, FetchMode, FetchResult, ValidatedConfig, conditional_json,
    optional_text, optional_u64,
};
use crate::model::{Media, NormalizedItem};

pub struct HuggingFaceAdapter;

#[derive(Debug, Deserialize)]
struct HfItem {
    id: String,
    #[serde(default)]
    likes: i64,
    #[serde(default)]
    downloads: i64,
    #[serde(default, rename = "trendingScore")]
    trending_score: f64,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default, rename = "pipeline_tag")]
    pipeline_tag: Option<String>,
    #[serde(default, rename = "library_name")]
    library_name: Option<String>,
    #[serde(default, rename = "createdAt")]
    created_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DailyPaperItem {
    paper: DailyPaper,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default, rename = "publishedAt")]
    published_at: Option<String>,
    #[serde(default, rename = "numComments")]
    num_comments: Option<i64>,
    #[serde(default, rename = "submittedBy")]
    submitted_by: Option<SubmittedBy>,
}

#[derive(Debug, Deserialize)]
struct DailyPaper {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    authors: Vec<PaperAuthor>,
    #[serde(default)]
    upvotes: i64,
    #[serde(default, rename = "publishedAt")]
    published_at: Option<String>,
    #[serde(default, rename = "submittedOnDailyAt")]
    submitted_on_daily_at: Option<String>,
    #[serde(default)]
    ai_keywords: Vec<String>,
    #[serde(default)]
    project_page: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PaperAuthor {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct SubmittedBy {
    #[serde(default)]
    name: String,
}

#[async_trait]
impl Adapter for HuggingFaceAdapter {
    fn kind(&self) -> &'static str {
        "huggingface"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let mode = config
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("models")
            .to_string();
        if !matches!(
            mode.as_str(),
            "models" | "datasets" | "spaces" | "daily_papers"
        ) {
            return Err(AdapterError::InvalidConfig(
                "huggingface mode must be models, datasets, spaces, or daily_papers".to_string(),
            ));
        }
        let query = optional_text(config, "query");
        let limit = optional_u64(config, "limit", 50).clamp(1, 100);
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("mode".to_string(), Value::String(mode.clone()));
            object.insert("limit".to_string(), Value::Number(limit.into()));
            if let Some(query) = query.as_ref() {
                object.insert("query".to_string(), Value::String(query.clone()));
            }
        }
        let label = match mode.as_str() {
            "daily_papers" => "Daily papers",
            "datasets" => "Trending datasets",
            "spaces" => "Trending spaces",
            _ => "Trending models",
        };
        Ok(ValidatedConfig {
            config: normalized,
            host: "huggingface.co".to_string(),
            name: Some(format!("Hugging Face · {label}")),
            labels: vec![
                "ai".to_string(),
                "research".to_string(),
                "huggingface".to_string(),
            ],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let mode = ctx
            .config
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("models");
        let query = optional_text(ctx.config, "query");
        let limit = optional_u64(ctx.config, "limit", 50).clamp(1, 100);
        if ctx.mode == FetchMode::Backfill && mode != "daily_papers" {
            return Ok(FetchResult {
                warnings: vec![
                    "Fetching older pages is only available for Hugging Face daily papers."
                        .to_string(),
                ],
                ..FetchResult::default()
            });
        }

        if mode == "daily_papers" {
            // The public endpoint ignores page/offset; it pages backwards by
            // calendar day. Scheduled polls ask for the latest day, while a
            // backfill asks for the day before the last fetched one.
            let today = Utc::now().date_naive();
            let requested_date = if ctx.mode == FetchMode::Backfill {
                let previous = ctx
                    .backfill
                    .and_then(|cursor| cursor.get("date"))
                    .and_then(Value::as_str)
                    .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
                    .unwrap_or(today);
                Some(previous - chrono::Duration::days(1))
            } else {
                None
            };
            let mut url = url::Url::parse("https://huggingface.co/api/daily_papers")
                .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("limit", &limit.to_string());
                if let Some(date) = requested_date {
                    pairs.append_pair("date", &date.format("%Y-%m-%d").to_string());
                }
            }
            let Some((payload, response)) =
                conditional_json::<Vec<DailyPaperItem>>(ctx, url.as_str()).await?
            else {
                return Ok(FetchResult {
                    next_cursor: None,
                    not_modified: true,
                    etag: ctx.etag.map(ToOwned::to_owned),
                    last_modified: ctx.last_modified.map(ToOwned::to_owned),
                    ..FetchResult::default()
                });
            };
            let items_date = requested_date
                .or_else(|| {
                    payload.iter().find_map(|item| {
                        item.paper
                            .submitted_on_daily_at
                            .as_deref()
                            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
                            .map(|value| value.date_naive())
                    })
                })
                .unwrap_or(today - chrono::Duration::days(1));
            let date_text = items_date.format("%Y-%m-%d").to_string();
            let items: Vec<_> = payload
                .into_iter()
                .take(ctx.max_items)
                .filter_map(map_paper)
                .collect();
            let warnings = if ctx.mode == FetchMode::Backfill && items.is_empty() {
                vec![format!("No Hugging Face daily papers on {date_text}.")]
            } else {
                Vec::new()
            };
            return Ok(FetchResult {
                items,
                next_backfill: Some(serde_json::json!({ "date": date_text })),
                next_cursor: None,
                etag: response.etag,
                last_modified: response.last_modified,
                not_modified: false,
                warnings,
            });
        }

        let path = match mode {
            "datasets" => "datasets",
            "spaces" => "spaces",
            _ => "models",
        };
        let mut url = url::Url::parse(&format!("https://huggingface.co/api/{path}"))
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("sort", "trendingScore")
                .append_pair("direction", "-1")
                .append_pair("limit", &limit.to_string());
            if let Some(query) = query {
                pairs.append_pair("search", &query);
            }
        }
        let Some((payload, response)) = conditional_json::<Vec<HfItem>>(ctx, url.as_str()).await?
        else {
            return Ok(FetchResult {
                next_cursor: None,
                not_modified: true,
                etag: ctx.etag.map(ToOwned::to_owned),
                last_modified: ctx.last_modified.map(ToOwned::to_owned),
                ..FetchResult::default()
            });
        };
        let items = payload
            .into_iter()
            .take(ctx.max_items)
            .filter_map(|item| map_hf_item(item, path))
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
        3600
    }

    fn min_interval_seconds(&self) -> u64 {
        900
    }

    fn supports_backfill(&self) -> bool {
        true
    }
}

fn map_hf_item(item: HfItem, path: &str) -> Option<NormalizedItem> {
    let author = item.id.split('/').next().map(ToOwned::to_owned);
    let mut tags = item.tags.clone();
    tags.push(path.to_string());
    tags.push("huggingface".to_string());
    let mut details = vec![
        format!("{} likes", item.likes),
        format!("{} downloads", item.downloads),
    ];
    if let Some(pipeline) = item.pipeline_tag.as_deref() {
        details.push(pipeline.to_string());
    }
    if let Some(library) = item.library_name.as_deref() {
        details.push(library.to_string());
    }
    let published_at = item
        .created_at
        .as_deref()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|value| value.with_timezone(&Utc));
    Some(NormalizedItem {
        external_id: item.id.clone(),
        url: Some(format!("https://huggingface.co/{path}/{}", item.id)),
        title: item.id,
        author,
        author_url: None,
        published_at,
        summary_html: None,
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: Some(details.join(" · ")),
        language: None,
        tags,
        media: Vec::new(),
        score: Some(item.trending_score.max(item.likes as f64)),
        comments_count: None,
        dedupe_url: None,
        raw_json: None,
    })
}

fn map_paper(item: DailyPaperItem) -> Option<NormalizedItem> {
    let paper = item.paper;
    if paper.title.trim().is_empty() {
        return None;
    }
    let author = paper
        .authors
        .first()
        .map(|author| author.name.trim().to_string())
        .filter(|name| !name.is_empty());
    let published_at = item
        .published_at
        .as_deref()
        .or(paper.published_at.as_deref())
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|value| value.with_timezone(&Utc));
    let mut tags = paper.ai_keywords.clone();
    tags.push("paper".to_string());
    tags.push("huggingface".to_string());
    let media = item
        .thumbnail
        .map(|url| Media {
            url,
            preview_url: None,
            kind: "image".to_string(),
            alt: Some(paper.title.clone()),
            width: None,
            height: None,
        })
        .into_iter()
        .collect();
    Some(NormalizedItem {
        external_id: paper.id.clone(),
        url: Some(format!("https://huggingface.co/papers/{}", paper.id)),
        // Daily papers are arXiv papers with an HF discussion page. Group
        // them with the same paper fetched through the arXiv adapter.
        dedupe_url: Some(format!(
            "https://arxiv.org/abs/{}",
            base_arxiv_id(&paper.id)
        )),
        title: paper.title,
        author: author.or_else(|| {
            item.submitted_by
                .as_ref()
                .map(|author| author.name.clone())
                .filter(|name| !name.is_empty())
        }),
        author_url: paper.project_page,
        published_at,
        summary_html: None,
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: Some(paper.summary),
        language: None,
        tags,
        media,
        score: Some(paper.upvotes as f64),
        comments_count: item.num_comments,
        raw_json: None,
    })
}

/// arXiv ids in HF daily papers have no version suffix, but be defensive in
/// case a `v2` appears. Dedupe on the base id so a later revision still groups.
fn base_arxiv_id(id: &str) -> String {
    let trimmed = id.trim();
    if let Some((base, version)) = trimmed.rsplit_once('v')
        && !base.is_empty()
        && !version.is_empty()
        && version.chars().all(|ch| ch.is_ascii_digit())
    {
        return base.to_string();
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_minimal_daily_paper_payload() {
        let payload = serde_json::json!([{
            "paper": { "id": "2601.00001", "title": "Minimal" }
        }]);
        let items: Vec<DailyPaperItem> = serde_json::from_value(payload).expect("minimal papers");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].paper.title, "Minimal");
    }

    #[test]
    fn maps_a_model() {
        let item = HfItem {
            id: "org/model".to_string(),
            likes: 10,
            downloads: 100,
            trending_score: 50.0,
            tags: vec!["text-generation".to_string()],
            pipeline_tag: Some("text-generation".to_string()),
            library_name: Some("transformers".to_string()),
            created_at: Some("2026-12-01T00:00:00Z".to_string()),
        };
        let mapped = map_hf_item(item, "models").expect("model");
        assert_eq!(mapped.title, "org/model");
        assert_eq!(mapped.author.as_deref(), Some("org"));
        assert_eq!(mapped.score, Some(50.0));
        assert!(mapped.tags.contains(&"huggingface".to_string()));
    }

    #[test]
    fn maps_a_daily_paper() {
        let item = DailyPaperItem {
            paper: DailyPaper {
                id: "2601.00001".to_string(),
                title: "A paper".to_string(),
                summary: "Abstract".to_string(),
                authors: vec![PaperAuthor {
                    name: "Alice".to_string(),
                }],
                upvotes: 5,
                published_at: Some("2026-12-01T00:00:00Z".to_string()),
                submitted_on_daily_at: Some("2026-12-07T00:00:00Z".to_string()),
                ai_keywords: vec!["agents".to_string()],
                project_page: None,
            },
            thumbnail: Some("https://example.com/thumb.png".to_string()),
            published_at: None,
            num_comments: Some(2),
            submitted_by: None,
        };
        let mapped = map_paper(item).expect("paper");
        assert_eq!(mapped.title, "A paper");
        assert_eq!(mapped.author.as_deref(), Some("Alice"));
        assert_eq!(mapped.media.len(), 1);
        assert_eq!(mapped.comments_count, Some(2));
        assert_eq!(
            mapped.dedupe_url.as_deref(),
            Some("https://arxiv.org/abs/2601.00001")
        );
    }

    #[test]
    fn pipeline_mapping_matches_daily_paper_core_fields() {
        let value = serde_json::json!({
            "paper": {
                "id": "2601.00001",
                "title": "A paper",
                "summary": "Abstract",
                "authors": [{ "name": "Alice" }],
                "upvotes": 5,
                "publishedAt": "2026-12-01T00:00:00Z",
                "submittedOnDailyAt": "2026-12-07T00:00:00Z",
                "ai_keywords": ["agents"]
            },
            "thumbnail": "https://example.com/thumb.png",
            "publishedAt": "2026-12-01T00:00:00Z",
            "numComments": 2
        });
        let old_item: DailyPaperItem = serde_json::from_value(value.clone()).expect("old item");
        let old = map_paper(old_item).expect("old mapping");
        let template = crate::pipeline::templates::template("huggingface").expect("template");
        let pipeline =
            (template.build)(&serde_json::json!({ "mode": "daily_papers" })).expect("pipeline");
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
            "https://huggingface.co/api/daily_papers",
            10,
        );
        let new = items.first().expect("pipeline item");
        assert_eq!(new.external_id, old.external_id);
        assert_eq!(new.title, old.title);
        assert_eq!(new.url, old.url);
        assert_eq!(new.author, old.author);
        assert_eq!(new.published_at, old.published_at);
        assert_eq!(new.dedupe_url, old.dedupe_url);
        assert_eq!(new.comments_count, old.comments_count);
        assert_eq!(new.content_text, old.content_text);
        assert_eq!(new.media.len(), old.media.len());
    }
}
