use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::stream::{self, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Adapter, AdapterError, FetchContext, FetchResult, ValidatedConfig, optional_text};
use crate::model::NormalizedItem;

const FIREBASE: &str = "https://hacker-news.firebaseio.com/v0";
const ALGOLIA: &str = "https://hn.algolia.com/api/v1";

pub struct HackerNewsAdapter;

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
struct AlgoliaResponse {
    #[serde(default)]
    hits: Vec<AlgoliaHit>,
}

#[derive(Debug, Deserialize)]
struct AlgoliaHit {
    #[serde(rename = "objectID")]
    object_id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    created_at_i: Option<i64>,
    #[serde(default)]
    points: Option<i64>,
    #[serde(default)]
    num_comments: Option<i64>,
    #[serde(default)]
    story_text: Option<String>,
    #[serde(default)]
    _tags: Vec<String>,
}

impl HackerNewsAdapter {
    fn list_endpoint(list: &str) -> Option<&'static str> {
        match list {
            "top" => Some("topstories"),
            "new" => Some("newstories"),
            "best" => Some("beststories"),
            "ask" => Some("askstories"),
            "show" => Some("showstories"),
            "jobs" => Some("jobstories"),
            _ => None,
        }
    }

    async fn fetch_algolia(
        &self,
        ctx: &FetchContext<'_>,
        query: &str,
    ) -> Result<FetchResult, AdapterError> {
        let mut url = url::Url::parse(&format!("{ALGOLIA}/search"))
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("query", query)
            .append_pair("tags", "story")
            .append_pair("hitsPerPage", &ctx.max_items.to_string());
        let (response, http) = ctx
            .client
            .get_json::<AlgoliaResponse>(url.as_str(), &[])
            .await?;

        let items = response
            .hits
            .into_iter()
            .filter_map(map_algolia_hit)
            .collect();

        Ok(FetchResult {
            items,
            next_backfill: None,
            next_cursor: None,
            etag: http.etag,
            last_modified: http.last_modified,
            not_modified: false,
            warnings: Vec::new(),
        })
    }

    async fn fetch_list(
        &self,
        ctx: &FetchContext<'_>,
        list: &str,
    ) -> Result<FetchResult, AdapterError> {
        let endpoint = Self::list_endpoint(list).ok_or_else(|| {
            AdapterError::InvalidConfig(format!(
                "unknown Hacker News list `{list}`; use top, new, best, ask, show, or jobs"
            ))
        })?;
        let url = format!("{FIREBASE}/{endpoint}.json");
        let (ids, http) = ctx.client.get_json::<Vec<i64>>(&url, &[]).await?;

        let ids: Vec<i64> = ids.into_iter().take(ctx.max_items).collect();
        let mut warnings = Vec::new();
        let results = stream::iter(ids)
            .map(|id| async move {
                let item_url = format!("{FIREBASE}/item/{id}.json");
                ctx.client
                    .get_json::<HnItem>(&item_url, &[])
                    .await
                    .map(|(item, _)| item)
            })
            .buffer_unordered(4)
            .collect::<Vec<_>>()
            .await;

        let mut items = Vec::new();
        for result in results {
            match result {
                Ok(item) => {
                    if let Some(item) = map_item(item, list) {
                        items.push(item);
                    }
                }
                Err(error) => warnings.push(error.to_string()),
            }
        }

        Ok(FetchResult {
            items,
            next_backfill: None,
            next_cursor: None,
            etag: http.etag,
            last_modified: http.last_modified,
            not_modified: false,
            warnings,
        })
    }
}

fn map_algolia_hit(hit: AlgoliaHit) -> Option<NormalizedItem> {
    let title = hit.title?;
    let published_at = hit
        .created_at_i
        .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0));
    let mut tags = vec!["hn".to_string(), "search".to_string()];
    for tag in hit._tags {
        if !tag.starts_with("story_") && tag != "story" && !tag.starts_with("author_") {
            tags.push(tag);
        }
    }
    Some(NormalizedItem {
        external_id: hit.object_id.clone(),
        url: hit.url.clone().or_else(|| {
            Some(format!(
                "https://news.ycombinator.com/item?id={}",
                hit.object_id
            ))
        }),
        title,
        author: hit.author,
        author_url: None,
        published_at,
        summary_html: hit.story_text,
        content_warning: None,
        sensitive_media: false,
        content_html: None,
        content_text: None,
        language: Some("en".to_string()),
        tags,
        media: Vec::new(),
        score: hit.points.map(|value| value as f64),
        comments_count: hit.num_comments,
        dedupe_url: None,
        raw_json: None,
    })
}

fn map_item(item: HnItem, list: &str) -> Option<NormalizedItem> {
    if item.deleted || item.dead {
        return None;
    }
    if let Some(kind) = item.kind.as_deref()
        && !matches!(kind, "story" | "job" | "poll")
    {
        return None;
    }
    let title = item.title?;
    let author_url = item
        .by
        .as_ref()
        .map(|author| format!("https://news.ycombinator.com/user?id={author}"));
    let published_at = item
        .time
        .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0));
    let url = item
        .url
        .clone()
        .or_else(|| Some(format!("https://news.ycombinator.com/item?id={}", item.id)));

    Some(NormalizedItem {
        external_id: item.id.to_string(),
        url,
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
        tags: vec!["hn".to_string(), list.to_string()],
        media: Vec::new(),
        score: item.score.map(|value| value as f64),
        comments_count: item.descendants,
        dedupe_url: None,
        raw_json: serde_json::to_string(&json!({
            "id": item.id,
            "score": item.score,
            "descendants": item.descendants,
        }))
        .ok(),
    })
}

#[async_trait]
impl Adapter for HackerNewsAdapter {
    fn kind(&self) -> &'static str {
        "hackernews"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let query = optional_text(config, "query");
        let list = config
            .get("list")
            .and_then(Value::as_str)
            .unwrap_or("top")
            .to_string();
        if query.is_none() && Self::list_endpoint(&list).is_none() {
            return Err(AdapterError::InvalidConfig(format!(
                "unknown Hacker News list `{list}`"
            )));
        }
        let host = if query.is_some() {
            "hn.algolia.com".to_string()
        } else {
            "hacker-news.firebaseio.com".to_string()
        };
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("list".to_string(), Value::String(list.clone()));
            if let Some(query) = query {
                object.insert("query".to_string(), Value::String(query));
            }
        }
        let name = match normalized.get("query").and_then(Value::as_str) {
            Some(query) => format!("HN · {query}"),
            None => format!("HN · {list}"),
        };
        Ok(ValidatedConfig {
            config: normalized,
            host,
            name: Some(name),
            labels: vec!["news".to_string(), "tech".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        if let Some(query) = ctx
            .config
            .get("query")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            return self.fetch_algolia(ctx, query.trim()).await;
        }
        let list = ctx
            .config
            .get("list")
            .and_then(Value::as_str)
            .unwrap_or("top");
        self.fetch_list(ctx, list).await
    }

    fn default_interval_seconds(&self) -> u64 {
        300
    }

    fn min_interval_seconds(&self) -> u64 {
        120
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_a_story_item() {
        let item = HnItem {
            id: 42,
            deleted: false,
            dead: false,
            by: Some("alice".to_string()),
            time: Some(1_700_000_000),
            text: Some("<p>Hello</p>".to_string()),
            url: Some("https://example.com/story".to_string()),
            score: Some(12),
            title: Some("A story".to_string()),
            descendants: Some(3),
            kind: Some("story".to_string()),
        };
        let mapped = map_item(item, "top").expect("story maps");
        assert_eq!(mapped.external_id, "42");
        assert_eq!(mapped.title, "A story");
        assert_eq!(mapped.url.as_deref(), Some("https://example.com/story"));
        assert_eq!(mapped.score, Some(12.0));
        assert_eq!(mapped.comments_count, Some(3));
        assert!(mapped.tags.contains(&"top".to_string()));
    }

    #[test]
    fn skips_deleted_and_comment_items() {
        let deleted = HnItem {
            id: 1,
            deleted: true,
            dead: false,
            by: None,
            time: None,
            text: None,
            url: None,
            score: None,
            title: Some("gone".to_string()),
            descendants: None,
            kind: Some("story".to_string()),
        };
        assert!(map_item(deleted, "top").is_none());

        let comment = HnItem {
            id: 2,
            deleted: false,
            dead: false,
            by: None,
            time: None,
            text: None,
            url: None,
            score: None,
            title: Some("comment".to_string()),
            descendants: None,
            kind: Some("comment".to_string()),
        };
        assert!(map_item(comment, "top").is_none());
    }

    fn pipeline_steps(
        params: Value,
    ) -> (
        crate::pipeline::schema::FilterStep,
        crate::pipeline::mapping::Mapping,
    ) {
        use crate::pipeline::schema::Step;
        let template = crate::pipeline::templates::template("hackernews").expect("template");
        let pipeline = (template.build)(&params).expect("pipeline");
        let filter = pipeline
            .steps
            .iter()
            .find_map(|step| match step {
                Step::Filter(step) => Some(step.clone()),
                _ => None,
            })
            .expect("filter");
        let mapping = pipeline
            .steps
            .iter()
            .find_map(|step| match step {
                Step::Map(step) => Some(step.mapping.clone()),
                _ => None,
            })
            .expect("map");
        (filter, mapping)
    }

    fn pipeline_items(params: Value, value: Value, base_url: &str) -> Vec<NormalizedItem> {
        let (filter, mapping) = pipeline_steps(params);
        let filtered = crate::pipeline::filter::filter(&[value], &filter.conditions, filter.mode);
        crate::pipeline::mapping::map_items(&filtered, &mapping, base_url, 10).0
    }

    #[test]
    fn pipeline_list_mapping_matches_hackernews_item() {
        let value = json!({
            "by": "alice",
            "descendants": 3,
            "id": 42,
            "score": 12,
            "text": "<p>Hello</p>",
            "time": 1_700_000_000,
            "title": "A story",
            "type": "story"
        });
        let old = map_item(
            serde_json::from_value(value.clone()).expect("old item"),
            "top",
        )
        .expect("old maps");
        let new = pipeline_items(
            json!({ "list": "top" }),
            value,
            "https://hacker-news.firebaseio.com",
        )
        .remove(0);
        assert_eq!(new.external_id, old.external_id);
        assert_eq!(new.title, old.title);
        assert_eq!(new.url, old.url);
        assert_eq!(
            new.url.as_deref(),
            Some("https://news.ycombinator.com/item?id=42")
        );
        assert_eq!(new.author, old.author);
        assert_eq!(new.author_url, old.author_url);
        assert_eq!(new.published_at, old.published_at);
        assert_eq!(new.summary_html, old.summary_html);
        assert_eq!(new.score, old.score);
        assert_eq!(new.comments_count, old.comments_count);
        assert_eq!(new.language, old.language);
        assert!(new.tags.contains(&"hn".to_string()));
        assert!(new.tags.contains(&"top".to_string()));
    }

    #[test]
    fn pipeline_search_mapping_matches_algolia_hit() {
        let value = json!({
            "objectID": "42",
            "title": "A story",
            "url": null,
            "author": "alice",
            "created_at_i": 1_700_000_000,
            "points": 12,
            "num_comments": 3,
            "story_text": "<p>Hello</p>",
            "_tags": ["story", "author_alice", "show_hn"]
        });
        let old =
            map_algolia_hit(serde_json::from_value(value.clone()).expect("hit")).expect("old maps");
        let new =
            pipeline_items(json!({ "query": "rust" }), value, "https://hn.algolia.com").remove(0);
        assert_eq!(new.external_id, old.external_id);
        assert_eq!(new.title, old.title);
        assert_eq!(new.url, old.url);
        assert_eq!(
            new.url.as_deref(),
            Some("https://news.ycombinator.com/item?id=42")
        );
        assert_eq!(new.author, old.author);
        assert_eq!(new.published_at, old.published_at);
        assert_eq!(new.summary_html, old.summary_html);
        assert_eq!(new.score, old.score);
        assert_eq!(new.comments_count, old.comments_count);
        assert_eq!(new.language, old.language);
        assert!(new.tags.contains(&"hn".to_string()));
        assert!(new.tags.contains(&"search".to_string()));
    }
}
