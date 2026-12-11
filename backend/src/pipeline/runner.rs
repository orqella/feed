use std::collections::HashMap;
use std::time::Duration;

use chrono::Utc;
use serde::Serialize;
use serde_json::{Map, Value, json};
use url::Url;

use crate::{
    adapters::{
        Adapter, AdapterError, FetchContext, FetchMode, FetchResult, checking_url, host_of,
        rss::RssAdapter,
    },
    http_client::HttpError,
    model::NormalizedItem,
};

use super::{
    PipelineError,
    budget::Budget,
    mapping, path,
    schema::{
        Auth, AuthInject, HttpMethod, HttpStep, MapStep, PaginationKind, ParseMode, Pipeline, Step,
    },
    template::Template,
};

#[derive(Debug, Clone, Serialize)]
pub struct TraceStep {
    pub id: String,
    #[serde(rename = "type")]
    pub step_type: &'static str,
    pub items: Option<usize>,
    pub not_modified: bool,
}

#[derive(Debug)]
pub struct TraceResult {
    pub steps: Vec<TraceStep>,
    pub result: FetchResult,
}

enum OutputValue {
    Json { value: Value, base_url: String },
    Items(Vec<NormalizedItem>),
}

impl OutputValue {
    fn item_count(&self) -> Option<usize> {
        match self {
            Self::Json { value, .. } => value.as_array().map(Vec::len),
            Self::Items(items) => Some(items.len()),
        }
    }
}

enum StepOutcome {
    Output(OutputValue),
    NotModified,
}

pub async fn run(
    ctx: &FetchContext<'_>,
    config: &Value,
    pipeline: &Pipeline,
) -> Result<TraceResult, AdapterError> {
    pipeline
        .validate()
        .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
    Runner {
        ctx,
        config,
        pipeline,
        outputs: HashMap::new(),
        warnings: Vec::new(),
        budget: Budget::new(&pipeline.limits),
        requests: 0,
        etag: None,
        last_modified: None,
        trace: Vec::new(),
    }
    .run()
    .await
}

struct Runner<'a> {
    ctx: &'a FetchContext<'a>,
    config: &'a Value,
    pipeline: &'a Pipeline,
    outputs: HashMap<String, OutputValue>,
    warnings: Vec<String>,
    budget: Budget,
    requests: usize,
    etag: Option<String>,
    last_modified: Option<String>,
    trace: Vec<TraceStep>,
}

impl Runner<'_> {
    async fn run(mut self) -> Result<TraceResult, AdapterError> {
        for step in &self.pipeline.steps {
            match self.execute(step).await? {
                StepOutcome::NotModified => {
                    self.trace.push(TraceStep {
                        id: step.id().to_string(),
                        step_type: step_type(step),
                        items: None,
                        not_modified: true,
                    });
                    return Ok(TraceResult {
                        steps: self.trace,
                        result: FetchResult {
                            not_modified: true,
                            etag: self.etag,
                            last_modified: self.last_modified,
                            ..FetchResult::default()
                        },
                    });
                }
                StepOutcome::Output(output) => {
                    self.trace.push(TraceStep {
                        id: step.id().to_string(),
                        step_type: step_type(step),
                        items: output.item_count(),
                        not_modified: false,
                    });
                    self.outputs.insert(step.id().to_string(), output);
                }
            }
        }

        let final_id = self
            .pipeline
            .steps
            .last()
            .map(|step| step.id().to_string())
            .ok_or_else(|| AdapterError::InvalidConfig("pipeline has no steps".to_string()))?;
        let items = match self.outputs.remove(&final_id) {
            Some(OutputValue::Items(items)) => items,
            Some(OutputValue::Json { .. }) => {
                return Err(AdapterError::InvalidConfig(
                    "pipeline final step did not produce normalized items".to_string(),
                ));
            }
            None => Vec::new(),
        };

        let next_backfill = next_backfill(self.pipeline, self.ctx.mode, &self.outputs);
        let has_next = next_backfill.is_some();
        Ok(TraceResult {
            steps: self.trace,
            result: FetchResult {
                items,
                next_cursor: None,
                next_backfill,
                etag: if has_next { None } else { self.etag },
                last_modified: if has_next { None } else { self.last_modified },
                not_modified: false,
                warnings: self.warnings,
            },
        })
    }

    async fn execute(&mut self, step: &Step) -> Result<StepOutcome, AdapterError> {
        match step {
            Step::Http(step) => self.http(step).await,
            Step::Feed(step) => self.feed(step).await,
            Step::Map(step) => self.map(step),
            Step::Expand(_)
            | Step::Resolve(_)
            | Step::Filter(_)
            | Step::Fallback(_)
            | Step::Sample(_) => Err(AdapterError::InvalidConfig(
                "this step type is not available in the phase 2 runner".to_string(),
            )),
        }
    }

    async fn http(&mut self, step: &HttpStep) -> Result<StepOutcome, AdapterError> {
        let vars = self.vars();
        let mut url = render_string(&step.url, &vars)?;
        if self.should_use_backfill_url(&step.id)
            && let Some(cursor_url) = self
                .ctx
                .backfill
                .and_then(|value| value.get("url"))
                .and_then(Value::as_str)
        {
            url = cursor_url.to_string();
        }
        append_query(&mut url, &step.query, &vars)?;
        checking_url(&url)?;
        let host = host_of(&url)?;
        let max_bytes = step
            .max_bytes
            .unwrap_or(self.pipeline.limits.max_response_bytes);
        let first_request = self.requests == 0;
        self.budget
            .begin_request()
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        self.requests += 1;
        self.wait_for_host(&host).await;

        let injection = self.auth_injection(step.auth.as_ref(), &vars).await?;
        if let Some((name, value)) = &injection.query {
            append_query_pair(&mut url, name, value)?;
        }
        let mut headers = injection.headers;
        if first_request && self.ctx.mode == FetchMode::Scheduled {
            if let Some(etag) = self.ctx.etag {
                headers.push(("If-None-Match".to_string(), etag.to_string()));
            }
            if let Some(last_modified) = self.ctx.last_modified {
                headers.push(("If-Modified-Since".to_string(), last_modified.to_string()));
            }
        }
        let header_refs: Vec<(&str, &str)> = headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();

        let response = match step.method {
            HttpMethod::Get => self.ctx.client.get(&url, &header_refs, max_bytes).await,
            HttpMethod::Post => {
                let body = render_json(step.body.as_ref().unwrap_or(&Value::Null), &vars)?;
                self.ctx
                    .client
                    .post_json_with_headers(&url, &body, &header_refs, max_bytes)
                    .await
            }
        }
        .map_err(AdapterError::from)?;

        self.budget
            .add_bytes(response.body.len())
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        if response.is_not_modified() {
            self.remember_cache_headers(
                first_request && self.ctx.mode == FetchMode::Scheduled,
                &response,
            );
            return Ok(StepOutcome::NotModified);
        }
        if !response.is_success() {
            return Err(AdapterError::from(HttpError::Status {
                status: response.status,
                retry_after: response.retry_after,
            }));
        }
        self.remember_cache_headers(
            first_request && self.ctx.mode == FetchMode::Scheduled,
            &response,
        );
        let value = match step.parse {
            ParseMode::Json => serde_json::from_slice(&response.body)
                .map_err(|error| AdapterError::Parse(error.to_string()))?,
            ParseMode::Text | ParseMode::Html => {
                Value::String(String::from_utf8_lossy(&response.body).into_owned())
            }
        };
        Ok(StepOutcome::Output(OutputValue::Json {
            value,
            base_url: url,
        }))
    }

    async fn feed(&mut self, step: &super::schema::FeedStep) -> Result<StepOutcome, AdapterError> {
        let vars = self.vars();
        let mut url = render_string(&step.url, &vars)?;
        if self.should_use_backfill_url(&step.id)
            && let Some(cursor_url) = self
                .ctx
                .backfill
                .and_then(|value| value.get("url"))
                .and_then(Value::as_str)
        {
            url = cursor_url.to_string();
        }
        checking_url(&url)?;
        let host = host_of(&url)?;
        let first_request = self.requests == 0;
        self.budget
            .begin_request()
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        self.requests += 1;
        self.wait_for_host(&host).await;

        let rss_config = json!({ "url": url });
        let rss_ctx = FetchContext {
            client: self.ctx.client,
            auth: self.ctx.auth,
            limiter: self.ctx.limiter,
            config: &rss_config,
            cursor: None,
            backfill: None,
            oldest_external_id: None,
            mode: FetchMode::Scheduled,
            etag: if first_request && self.ctx.mode == FetchMode::Scheduled {
                self.ctx.etag
            } else {
                None
            },
            last_modified: if first_request && self.ctx.mode == FetchMode::Scheduled {
                self.ctx.last_modified
            } else {
                None
            },
            max_items: self.ctx.max_items,
        };
        let mut result = RssAdapter.fetch(&rss_ctx).await?;
        if result.not_modified {
            self.etag = result.etag;
            self.last_modified = result.last_modified;
            return Ok(StepOutcome::NotModified);
        }
        if first_request && self.ctx.mode == FetchMode::Scheduled {
            self.etag = result.etag.take();
            self.last_modified = result.last_modified.take();
        }
        self.warnings.extend(result.warnings);
        Ok(StepOutcome::Output(OutputValue::Items(result.items)))
    }

    fn map(&mut self, step: &MapStep) -> Result<StepOutcome, AdapterError> {
        let Some(output) = self.outputs.get(&step.from) else {
            return Err(AdapterError::InvalidConfig(format!(
                "map.from references missing step `{}`",
                step.from
            )));
        };
        let OutputValue::Json { value, base_url } = output else {
            return Err(AdapterError::InvalidConfig(
                "map.from must reference a JSON step".to_string(),
            ));
        };
        let items_value = match step.mapping.items.as_deref() {
            Some(path) => path::resolve(value, path).ok_or_else(|| {
                AdapterError::Parse(format!("mapping.items path `{path}` was not found"))
            })?,
            None => value,
        };
        let items = items_value.as_array().ok_or_else(|| {
            AdapterError::Parse("mapping.items did not point at a JSON array".to_string())
        })?;
        let (mapped, skipped) =
            mapping::map_items(items, &step.mapping, base_url, self.ctx.max_items);
        if skipped > 0 {
            self.warnings.push(format!(
                "{skipped} item(s) skipped because they had no id or URL"
            ));
        }
        Ok(StepOutcome::Output(OutputValue::Items(mapped)))
    }

    fn vars(&self) -> Value {
        let mut vars = Map::new();
        vars.insert("config".to_string(), self.config.clone());
        vars.insert(
            "cursor".to_string(),
            self.ctx.cursor.cloned().unwrap_or_else(|| json!({})),
        );
        vars.insert(
            "backfill".to_string(),
            self.ctx.backfill.cloned().unwrap_or_else(|| json!({})),
        );
        vars.insert("page".to_string(), json!(1));
        vars.insert("limit".to_string(), json!(self.ctx.max_items));
        vars.insert("now".to_string(), json!(Utc::now().to_rfc3339()));
        vars.insert(
            "today".to_string(),
            json!(Utc::now().date_naive().to_string()),
        );
        for (id, output) in &self.outputs {
            if let OutputValue::Json { value, .. } = output {
                vars.insert(id.clone(), value.clone());
            }
        }
        Value::Object(vars)
    }

    fn should_use_backfill_url(&self, step_id: &str) -> bool {
        self.pipeline.pagination.kind == PaginationKind::NextUrl
            && self.ctx.mode == FetchMode::Backfill
            && self.pipeline.pagination.from.as_deref() == Some(step_id)
    }

    async fn wait_for_host(&self, host: &str) {
        if let Some(limiter) = self.ctx.limiter {
            limiter.wait(host, Duration::from_millis(750)).await;
        }
    }

    fn remember_cache_headers(
        &mut self,
        first_request: bool,
        response: &crate::http_client::HttpResponse,
    ) {
        if first_request {
            self.etag = response.etag.clone();
            self.last_modified = response.last_modified.clone();
        }
    }

    async fn auth_injection(
        &self,
        auth: Option<&Auth>,
        vars: &Value,
    ) -> Result<AuthInjection, AdapterError> {
        let Some(auth) = auth else {
            return Ok(AuthInjection::default());
        };
        let mut credential = match auth.credential.as_deref() {
            Some(template) => render_string(template, vars)?,
            None => self
                .ctx
                .config
                .get("credential_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        };
        if credential.trim().is_empty() {
            credential = self
                .ctx
                .auth
                .first_credential_id(&auth.provider)
                .await
                .map_err(|error| AdapterError::Auth(error.to_string()))?
                .ok_or_else(|| {
                    AdapterError::Auth(format!(
                        "no credential is configured for `{}`",
                        auth.provider
                    ))
                })?;
        }
        let token = self
            .ctx
            .auth
            .token(&auth.provider, credential.trim())
            .await
            .map_err(|error| AdapterError::Auth(error.to_string()))?;
        match auth.inject {
            AuthInject::Bearer => Ok(AuthInjection {
                headers: vec![(
                    "Authorization".to_string(),
                    format!("Bearer {}", token.access_token),
                )],
                query: None,
            }),
            AuthInject::Header => {
                let name = auth.name.clone().ok_or_else(|| {
                    AdapterError::InvalidConfig(
                        "auth.name is required for header injection".to_string(),
                    )
                })?;
                Ok(AuthInjection {
                    headers: vec![(name, token.access_token)],
                    query: None,
                })
            }
            AuthInject::Query => Ok(AuthInjection {
                headers: Vec::new(),
                query: Some((
                    auth.name
                        .clone()
                        .unwrap_or_else(|| "access_token".to_string()),
                    token.access_token,
                )),
            }),
        }
    }
}

fn next_backfill(
    pipeline: &Pipeline,
    mode: FetchMode,
    outputs: &HashMap<String, OutputValue>,
) -> Option<Value> {
    if mode != FetchMode::Backfill || pipeline.pagination.kind != PaginationKind::NextUrl {
        return None;
    }
    let from = pipeline.pagination.from.as_deref()?;
    let path = pipeline.pagination.path.as_deref()?;
    let OutputValue::Json { value, base_url } = outputs.get(from)? else {
        return None;
    };
    let raw = path::resolve(value, path).and_then(mapping::value_string)?;
    let url = mapping::absolute_url(&raw, base_url)?;
    Some(json!({ "url": url }))
}

#[derive(Default)]
struct AuthInjection {
    headers: Vec<(String, String)>,
    query: Option<(String, String)>,
}

fn render_string(template: &str, vars: &Value) -> Result<String, AdapterError> {
    Template::parse(template)
        .and_then(|template| template.render_string(vars))
        .map_err(|error: PipelineError| AdapterError::InvalidConfig(error.to_string()))
}

fn render_json(value: &Value, vars: &Value) -> Result<Value, AdapterError> {
    match value {
        Value::String(raw) => Template::parse(raw)
            .and_then(|template| template.render_json(vars))
            .map_err(|error: PipelineError| AdapterError::InvalidConfig(error.to_string())),
        Value::Array(items) => items
            .iter()
            .map(|item| render_json(item, vars))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| Ok((key.clone(), render_json(value, vars)?)))
            .collect::<Result<Map<String, Value>, AdapterError>>()
            .map(Value::Object),
        other => Ok(other.clone()),
    }
}

fn append_query(url: &mut String, query: &Value, vars: &Value) -> Result<(), AdapterError> {
    let Value::Object(query) = query else {
        return Ok(());
    };
    if query.is_empty() {
        return Ok(());
    }
    let mut parsed = Url::parse(url)
        .map_err(|error| AdapterError::InvalidConfig(format!("invalid URL: {error}")))?;
    {
        let mut pairs = parsed.query_pairs_mut();
        for (key, value) in query {
            match value {
                Value::Array(items) => {
                    for item in items {
                        if let Some(value) = query_value(item, vars)? {
                            pairs.append_pair(key, &value);
                        }
                    }
                }
                _ => {
                    if let Some(value) = query_value(value, vars)? {
                        pairs.append_pair(key, &value);
                    }
                }
            }
        }
    }
    *url = parsed.to_string();
    Ok(())
}

fn append_query_pair(url: &mut String, key: &str, value: &str) -> Result<(), AdapterError> {
    let mut parsed = Url::parse(url)
        .map_err(|error| AdapterError::InvalidConfig(format!("invalid URL: {error}")))?;
    parsed.query_pairs_mut().append_pair(key, value);
    *url = parsed.to_string();
    Ok(())
}

fn query_value(value: &Value, vars: &Value) -> Result<Option<String>, AdapterError> {
    match value {
        Value::Null => Ok(None),
        Value::String(raw) => Ok(Some(render_string(raw, vars)?)),
        Value::Number(value) => Ok(Some(value.to_string())),
        Value::Bool(value) => Ok(Some(value.to_string())),
        Value::Array(_) | Value::Object(_) => Err(AdapterError::InvalidConfig(
            "query values must be scalar or arrays of scalars".to_string(),
        )),
    }
}

fn step_type(step: &Step) -> &'static str {
    match step {
        Step::Http(_) => "http",
        Step::Feed(_) => "feed",
        Step::Expand(_) => "expand",
        Step::Resolve(_) => "resolve",
        Step::Filter(_) => "filter",
        Step::Map(_) => "map",
        Step::Fallback(_) => "fallback",
        Step::Sample(_) => "sample",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_typed_and_nested_json_templates() {
        let vars = json!({
            "config": { "params": { "count": 3, "name": "Ada", "flag": true } }
        });
        let rendered = render_json(
            &json!({
                "count": "{config.params.count}",
                "label": "user {config.params.name}",
                "nested": ["{config.params.flag}", 7]
            }),
            &vars,
        )
        .expect("render");
        assert_eq!(rendered["count"], json!(3));
        assert_eq!(rendered["label"], json!("user Ada"));
        assert_eq!(rendered["nested"], json!([true, 7]));
    }

    #[test]
    fn appends_query_arrays_and_encodes_values() {
        let vars = json!({ "config": { "params": { "q": "a b" } } });
        let mut url = "https://example.com/api".to_string();
        append_query(
            &mut url,
            &json!({ "tag": ["rust", "news"], "q": "{config.params.q}" }),
            &vars,
        )
        .expect("query");
        let parsed = Url::parse(&url).expect("url");
        let pairs: Vec<(String, String)> = parsed.query_pairs().into_owned().collect();
        assert!(pairs.contains(&("tag".to_string(), "rust".to_string())));
        assert!(pairs.contains(&("tag".to_string(), "news".to_string())));
        assert!(pairs.contains(&("q".to_string(), "a b".to_string())));
    }

    #[test]
    fn rejects_nested_query_values() {
        let mut url = "https://example.com/api".to_string();
        assert!(append_query(&mut url, &json!({ "x": [["nested"]] }), &json!({})).is_err());
    }

    #[test]
    fn computes_a_next_url_backfill_cursor() {
        let pipeline = Pipeline {
            pagination: super::super::schema::Pagination {
                kind: PaginationKind::NextUrl,
                from: Some("page".to_string()),
                path: Some("next".to_string()),
                ..Default::default()
            },
            ..Pipeline::default()
        };
        let mut outputs = HashMap::new();
        outputs.insert(
            "page".to_string(),
            OutputValue::Json {
                value: json!({ "next": "/page/2" }),
                base_url: "https://example.com/api".to_string(),
            },
        );
        assert_eq!(
            next_backfill(&pipeline, FetchMode::Backfill, &outputs),
            Some(json!({ "url": "https://example.com/page/2" }))
        );
        assert_eq!(
            next_backfill(&pipeline, FetchMode::Scheduled, &outputs),
            None
        );

        outputs.insert(
            "page".to_string(),
            OutputValue::Json {
                value: json!({}),
                base_url: "https://example.com/api".to_string(),
            },
        );
        assert_eq!(
            next_backfill(&pipeline, FetchMode::Backfill, &outputs),
            None
        );
    }
}
