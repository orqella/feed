use async_trait::async_trait;
use serde_json::{Value, json};

use super::{
    Adapter, AdapterError, FetchContext, FetchResult, ValidatedConfig, optional_text, require_text,
    rss::RssAdapter,
};

pub struct GitHubAdapter;

#[async_trait]
impl Adapter for GitHubAdapter {
    fn kind(&self) -> &'static str {
        "github"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let repo = require_text(config, "repo")?;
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
            .unwrap_or("releases")
            .to_string();
        if !matches!(feed.as_str(), "releases" | "tags" | "commits") {
            return Err(AdapterError::InvalidConfig(
                "unknown github feed".to_string(),
            ));
        }
        let branch = optional_text(config, "branch").unwrap_or_else(|| "main".to_string());
        if !branch
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        {
            return Err(AdapterError::InvalidConfig(
                "github branch contains unsupported characters".to_string(),
            ));
        }
        let mut normalized = config.clone();
        if let Value::Object(ref mut object) = normalized {
            object.insert("repo".to_string(), Value::String(repo.clone()));
            object.insert("feed".to_string(), Value::String(feed));
            object.insert("branch".to_string(), Value::String(branch));
        }
        Ok(ValidatedConfig {
            config: normalized,
            host: "github.com".to_string(),
            name: Some(format!("GitHub · {repo}")),
            labels: vec!["code".to_string(), "github".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let repo = require_text(ctx.config, "repo")?;
        let feed = ctx
            .config
            .get("feed")
            .and_then(Value::as_str)
            .unwrap_or("releases");
        let branch = ctx
            .config
            .get("branch")
            .and_then(Value::as_str)
            .unwrap_or("main");
        let url = match feed {
            "tags" => format!("https://github.com/{repo}/tags.atom"),
            "commits" => format!("https://github.com/{repo}/commits/{branch}.atom"),
            _ => format!("https://github.com/{repo}/releases.atom"),
        };
        let rss_config = json!({ "url": url });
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
            max_items: ctx.max_items,
        };
        let mut result = RssAdapter.fetch(&rss_ctx).await?;
        result.items.truncate(ctx.max_items);
        for item in &mut result.items {
            item.tags.push(feed.to_string());
            item.tags.push("github".to_string());
            item.tags.push(repo.clone());
        }
        Ok(result)
    }

    fn default_interval_seconds(&self) -> u64 {
        3600
    }

    fn min_interval_seconds(&self) -> u64 {
        900
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_repository_and_feed() {
        let adapter = GitHubAdapter;
        let validated = adapter
            .validate(&json!({"repo": "rust-lang/rust", "feed": "releases"}))
            .expect("valid");
        assert_eq!(validated.host, "github.com");
        assert_eq!(validated.config["branch"], "main");
        assert!(adapter.validate(&json!({"repo": "not a repo"})).is_err());
    }
}
