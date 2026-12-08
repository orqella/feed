use async_trait::async_trait;
use serde_json::{Value, json};

use super::{
    Adapter, AdapterError, FetchContext, FetchResult, ValidatedConfig, optional_u64, require_text,
    rss::RssAdapter,
};

pub struct ArxivAdapter;

#[async_trait]
impl Adapter for ArxivAdapter {
    fn kind(&self) -> &'static str {
        "arxiv"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let query = require_text(config, "query")?;
        if query.chars().count() > 1000 {
            return Err(AdapterError::InvalidConfig(
                "arXiv query is too long".to_string(),
            ));
        }
        let max_results = optional_u64(config, "max_results", 50).clamp(1, 200);
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("query".to_string(), Value::String(query.clone()));
            object.insert("max_results".to_string(), Value::Number(max_results.into()));
        }
        Ok(ValidatedConfig {
            config: normalized,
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
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let query = require_text(ctx.config, "query")?;
        let max_results = optional_u64(ctx.config, "max_results", 50).clamp(1, 200);
        let mut url = url::Url::parse("https://export.arxiv.org/api/query")
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("search_query", &query)
            .append_pair("sortBy", "submittedDate")
            .append_pair("sortOrder", "descending")
            .append_pair("start", "0")
            .append_pair("max_results", &max_results.to_string());

        let rss_config = json!({ "url": url.as_str() });
        let rss_ctx = FetchContext {
            client: ctx.client,
            auth: ctx.auth,
            config: &rss_config,
            cursor: None,
            backfill: None,
            oldest_external_id: None,
            mode: crate::adapters::FetchMode::Scheduled,
            etag: ctx.etag,
            last_modified: ctx.last_modified,
            max_items: max_results as usize,
        };
        let mut result = RssAdapter.fetch(&rss_ctx).await?;
        result.items.truncate(ctx.max_items);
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
        Ok(result)
    }

    fn default_interval_seconds(&self) -> u64 {
        86_400
    }

    fn min_interval_seconds(&self) -> u64 {
        3600
    }
}

/// Pull the base arXiv id out of an abs URL or a bare id, dropping a version
/// suffix so v1/v2 revisions group together across arXiv and HF.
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

    #[test]
    fn validates_a_query() {
        let adapter = ArxivAdapter;
        let validated = adapter
            .validate(&json!({"query": "cat:cs.AI", "max_results": 10}))
            .expect("valid");
        assert_eq!(validated.host, "export.arxiv.org");
        assert_eq!(validated.config["max_results"], 10);
    }

    #[test]
    fn extracts_base_arxiv_ids() {
        assert_eq!(
            arxiv_id("https://arxiv.org/abs/2612.04896v2"),
            Some("2612.04896".to_string())
        );
        assert_eq!(
            arxiv_id("http://arxiv.org/abs/cs/0601001v1"),
            Some("cs/0601001".to_string())
        );
        assert_eq!(arxiv_id("2612.04896"), Some("2612.04896".to_string()));
        assert_eq!(arxiv_id("not an id"), None);
    }
}
