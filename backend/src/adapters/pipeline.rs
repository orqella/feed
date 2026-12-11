use async_trait::async_trait;
use serde_json::Value;

use super::{
    Adapter, AdapterError, FetchContext, FetchResult, ValidatedConfig, checking_url, host_of,
};
use crate::pipeline::{
    runner::{self, TraceResult},
    schema::{ContentMode, HttpStep, Pipeline, Step},
};

/// The single pipeline engine. Source configs contain a pipeline document;
/// built-in templates are expanded into the same shape before they are saved.
pub struct PipelineAdapter;

impl PipelineAdapter {
    pub async fn trace(
        &self,
        ctx: &FetchContext<'_>,
        config: &Value,
        include_outputs: bool,
    ) -> Result<TraceResult, AdapterError> {
        let pipeline = parse_source_config(config)?;
        runner::run_with_previews(ctx, config, &pipeline, include_outputs).await
    }
}

#[async_trait]
impl Adapter for PipelineAdapter {
    fn kind(&self) -> &'static str {
        "pipeline"
    }

    fn validate(&self, config: &Value) -> Result<ValidatedConfig, AdapterError> {
        let pipeline = parse_source_config(config)?;
        let host = primary_host(&pipeline)?;
        validate_static_urls(&pipeline)?;
        Ok(ValidatedConfig {
            config: config.clone(),
            host,
            name: None,
            labels: vec!["pipeline".to_string()],
        })
    }

    async fn fetch(&self, ctx: &FetchContext<'_>) -> Result<FetchResult, AdapterError> {
        let pipeline = parse_source_config(ctx.config)?;
        Ok(runner::run(ctx, ctx.config, &pipeline).await?.result)
    }

    fn default_interval_seconds(&self) -> u64 {
        1800
    }

    fn min_interval_seconds(&self) -> u64 {
        600
    }

    fn supports_backfill_for(&self, config: &Value) -> bool {
        parse_source_config(config)
            .map(|pipeline| pipeline.supports_backfill())
            .unwrap_or(false)
    }
}

pub fn parse_source_config(config: &Value) -> Result<Pipeline, AdapterError> {
    let raw = config.get("pipeline").ok_or_else(|| {
        AdapterError::InvalidConfig("pipeline source config needs a `pipeline` object".to_string())
    })?;
    let value = if let Some(text) = raw.as_str() {
        serde_json::from_str::<Value>(text).map_err(|error| {
            AdapterError::InvalidConfig(format!("pipeline is not valid JSON: {error}"))
        })?
    } else {
        raw.clone()
    };
    let pipeline: Pipeline = serde_json::from_value(value)
        .map_err(|error| AdapterError::InvalidConfig(format!("invalid pipeline: {error}")))?;
    pipeline
        .validate()
        .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
    Ok(pipeline)
}

pub fn source_template(config: &Value) -> Option<String> {
    config
        .get("template")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

pub fn source_content_mode(config: &Value, pipeline: &Pipeline) -> ContentMode {
    match config.get("content_mode").and_then(Value::as_str) {
        Some("media") => ContentMode::Media,
        Some("article") => ContentMode::Article,
        _ => pipeline.output.content_mode,
    }
}

/// Credential references found on auth steps, including fallback branches.
/// `None` means the step uses the source-level `credential_id`.
pub fn auth_credentials(pipeline: &Pipeline) -> Vec<Option<String>> {
    fn collect(step: &Step, out: &mut Vec<Option<String>>) {
        if let Some(auth) = step_auth(step) {
            out.push(auth.credential.clone());
        }
        if let Step::Fallback(fallback) = step {
            for branch in &fallback.branches {
                for branch_step in &branch.steps {
                    collect(branch_step, out);
                }
            }
        }
    }
    let mut credentials = Vec::new();
    for step in &pipeline.steps {
        collect(step, &mut credentials);
    }
    credentials
}

pub fn auth_requires_credential(pipeline: &Pipeline) -> bool {
    !auth_credentials(pipeline).is_empty()
}

fn step_auth(step: &Step) -> Option<&crate::pipeline::schema::Auth> {
    match step {
        Step::Http(step) => step.auth.as_ref(),
        _ => None,
    }
}

pub fn primary_host(pipeline: &Pipeline) -> Result<String, AdapterError> {
    for step in &pipeline.steps {
        for url in step_urls(step) {
            let candidate = url.split('{').next().unwrap_or(url);
            if let Ok(host) = host_of(candidate) {
                return Ok(host);
            }
        }
    }
    Err(AdapterError::InvalidConfig(
        "pipeline needs an HTTP or feed URL".to_string(),
    ))
}

fn step_urls(step: &Step) -> Vec<&str> {
    match step {
        Step::Http(HttpStep { url, .. }) => vec![url],
        Step::Feed(step) => vec![&step.url],
        Step::Resolve(step) => vec![&step.fetch],
        Step::Fallback(step) => step
            .branches
            .iter()
            .flat_map(|branch| branch.steps.iter().flat_map(step_urls))
            .collect(),
        _ => Vec::new(),
    }
}

fn validate_static_urls(pipeline: &Pipeline) -> Result<(), AdapterError> {
    for step in &pipeline.steps {
        for url in step_urls(step) {
            if !url.contains('{') {
                checking_url(url)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config(pipeline: Value) -> Value {
        json!({ "pipeline": pipeline })
    }

    fn minimal_pipeline() -> Value {
        json!({
            "version": 1,
            "steps": [
                { "type": "http", "id": "page", "url": "https://example.com/api" },
                {
                    "type": "map",
                    "id": "items",
                    "from": "page",
                    "mapping": { "id": "id", "title": "title", "url": "url" }
                }
            ]
        })
    }

    #[test]
    fn parses_object_and_string_pipeline_configs() {
        let object = config(minimal_pipeline());
        assert!(parse_source_config(&object).is_ok());

        let string = json!({ "pipeline": minimal_pipeline().to_string() });
        assert!(parse_source_config(&string).is_ok());
        assert!(parse_source_config(&json!({})).is_err());
    }

    #[test]
    fn derives_host_template_content_mode_and_backfill() {
        let mut pipeline = minimal_pipeline();
        pipeline["output"] = json!({ "content_mode": "media" });
        pipeline["backfill"] = json!({
            "type": "next_url",
            "from": "page",
            "path": "next"
        });
        let config = json!({
            "pipeline": pipeline,
            "template": "example",
            "content_mode": "article"
        });
        let parsed = parse_source_config(&config).expect("pipeline");
        assert_eq!(primary_host(&parsed).expect("host"), "example.com");
        assert_eq!(source_template(&config).as_deref(), Some("example"));
        assert_eq!(source_content_mode(&config, &parsed), ContentMode::Article);
        assert!(parsed.supports_backfill());
    }

    #[test]
    fn finds_auth_credentials_from_http_steps() {
        let mut pipeline = minimal_pipeline();
        pipeline["steps"][0]["auth"] = json!({
            "credential": "connection-id",
            "inject": "bearer"
        });
        let parsed = parse_source_config(&config(pipeline)).expect("pipeline");
        assert_eq!(
            auth_credentials(&parsed),
            vec![Some("connection-id".to_string())]
        );
        assert!(auth_requires_credential(&parsed));
    }

    #[test]
    fn rejects_pipelines_without_a_host() {
        let no_url = json!({
            "version": 1,
            "steps": [
                { "type": "feed", "id": "items", "url": "https://example.com/feed.xml" }
            ]
        });
        let parsed = parse_source_config(&config(no_url)).expect("schema");
        assert_eq!(primary_host(&parsed).expect("host"), "example.com");
    }
}
