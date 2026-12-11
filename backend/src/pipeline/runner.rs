use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::Duration;

use chrono::{Duration as ChronoDuration, NaiveDate, Utc};
use futures::stream::{self, StreamExt};
use rand::seq::SliceRandom;
use rand::{SeedableRng, rngs::StdRng};
use regex::Regex;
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
    filter, mapping, path,
    schema::{
        Auth, AuthInject, Compare, Direction, ExpandStep, Extract, FallbackStep, FallbackTrigger,
        FilterStep, HighWaterUpdate, HttpMethod, HttpStep, MapStep, Pagination, PaginationKind,
        ParseMode, Pipeline, ResolveStep, SampleStep, Step, TransformStep,
    },
    template::Template,
    transform,
};

#[derive(Debug, Clone, Serialize)]
pub struct TraceStep {
    pub id: String,
    #[serde(rename = "type")]
    pub step_type: &'static str,
    pub items: Option<usize>,
    pub not_modified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_preview: Option<Value>,
}

#[derive(Debug)]
pub struct TraceResult {
    pub steps: Vec<TraceStep>,
    pub result: FetchResult,
}

enum OutputValue {
    Json {
        value: Value,
        base_url: String,
        link: Option<String>,
    },
    Items(Vec<NormalizedItem>),
}

impl OutputValue {
    fn preview(&self) -> Value {
        match self {
            Self::Json { value, .. } => bounded_preview(value),
            Self::Items(items) => Value::Array(
                items
                    .iter()
                    .take(3)
                    .map(|item| {
                        json!({
                            "external_id": item.external_id,
                            "url": item.url,
                            "title": item.title,
                            "author": item.author,
                            "published_at": item.published_at,
                            "tags": item.tags,
                            "media_count": item.media.len(),
                        })
                    })
                    .collect(),
            ),
        }
    }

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

#[derive(Debug, Clone, Default)]
struct PageState {
    page: u64,
    date: Option<String>,
    cursor_value: Option<Value>,
    url_override: Option<String>,
}

struct ExpandTarget {
    index: usize,
    url: String,
    host: String,
}

type ExpandFetch = (usize, Result<Value, AdapterError>, usize);

struct PageOutcome {
    items: Vec<NormalizedItem>,
    not_modified: bool,
    high_water: Option<HighWaterStats>,
}

#[derive(Debug, Clone, Default)]
struct HighWaterStats {
    observed_max: Option<Value>,
    observed_min: Option<Value>,
    all_new: bool,
}

pub async fn run(
    ctx: &FetchContext<'_>,
    config: &Value,
    pipeline: &Pipeline,
) -> Result<TraceResult, AdapterError> {
    run_with_previews(ctx, config, pipeline, false).await
}

pub async fn run_with_previews(
    ctx: &FetchContext<'_>,
    config: &Value,
    pipeline: &Pipeline,
    include_outputs: bool,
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
        page_state: PageState::default(),
        high_water: None,
        include_outputs,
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
    page_state: PageState,
    high_water: Option<HighWaterStats>,
    include_outputs: bool,
}

impl Runner<'_> {
    async fn run(mut self) -> Result<TraceResult, AdapterError> {
        let base = self.active_pagination().clone();
        let mut state = self.initial_page_state(&base);
        let baseline = base.kind == PaginationKind::HighWater
            && state
                .cursor_value
                .as_ref()
                .map(is_zero_value)
                .unwrap_or(true);
        let mut items = Vec::new();
        let mut page_count = 0usize;
        let mut observed_max: Option<Value> = None;
        let mut observed_min: Option<Value> = None;
        let mut next_cursor = None;
        let mut next_backfill = None;

        loop {
            self.page_state = state.clone();
            let outcome = self.run_page().await?;
            if outcome.not_modified {
                if page_count == 0 {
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
                break;
            }
            items.extend(outcome.items);
            if let Some(stats) = &outcome.high_water {
                let compare = base.compare.unwrap_or(Compare::Auto);
                merge_max(&mut observed_max, stats.observed_max.as_ref(), compare);
                merge_min(&mut observed_min, stats.observed_min.as_ref(), compare);
            }
            let has_more = self.page_has_more(&base);
            if base.kind == PaginationKind::HighWater
                && self.ctx.mode == FetchMode::Scheduled
                && !baseline
                && has_more
                && page_count + 1 < base.max_pages.unwrap_or(10) as usize
                && outcome
                    .high_water
                    .as_ref()
                    .is_some_and(|stats| stats.all_new)
            {
                state.page += 1;
                page_count += 1;
                continue;
            }

            let (cursor, backfill) = self.finish_pagination(
                &base,
                &state,
                has_more,
                observed_max.as_ref(),
                observed_min.as_ref(),
            );
            next_cursor = cursor;
            next_backfill = backfill;
            break;
        }

        if self.ctx.mode == FetchMode::Backfill {
            // A backfill page must never clear or move the scheduled cursor.
            next_cursor = self.ctx.cursor.cloned();
        }
        let has_next = next_backfill.is_some();
        Ok(TraceResult {
            steps: self.trace,
            result: FetchResult {
                items,
                next_cursor,
                next_backfill,
                etag: if has_next { None } else { self.etag },
                last_modified: if has_next { None } else { self.last_modified },
                not_modified: false,
                warnings: self.warnings,
            },
        })
    }

    async fn run_page(&mut self) -> Result<PageOutcome, AdapterError> {
        self.outputs.clear();
        self.high_water = None;
        for step in &self.pipeline.steps {
            match self.execute(step).await? {
                StepOutcome::NotModified => {
                    self.trace.push(self.trace_step(step, None, true, None));
                    return Ok(PageOutcome {
                        items: Vec::new(),
                        not_modified: true,
                        high_water: None,
                    });
                }
                StepOutcome::Output(output) => {
                    self.trace.push(self.trace_step(
                        step,
                        output.item_count(),
                        false,
                        Some(&output),
                    ));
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
        Ok(PageOutcome {
            items,
            not_modified: false,
            high_water: self.high_water.take(),
        })
    }

    fn trace_step(
        &self,
        step: &Step,
        items: Option<usize>,
        not_modified: bool,
        output: Option<&OutputValue>,
    ) -> TraceStep {
        TraceStep {
            id: step.id().to_string(),
            step_type: step_type(step),
            items,
            not_modified,
            output_preview: output
                .filter(|_| self.include_outputs)
                .map(|output| output.preview()),
        }
    }

    fn active_pagination(&self) -> &Pagination {
        if self.ctx.mode == FetchMode::Backfill {
            &self.pipeline.backfill
        } else {
            &self.pipeline.pagination
        }
    }

    fn initial_page_state(&self, base: &Pagination) -> PageState {
        let scheduled = cursor_data(self.ctx.cursor);
        let backfill = cursor_data(self.ctx.backfill);
        let source =
            if base.kind == PaginationKind::HighWater || self.ctx.mode == FetchMode::Scheduled {
                &scheduled
            } else {
                &backfill
            };
        let page = if matches!(base.kind, PaginationKind::Page | PaginationKind::HighWater) {
            if self.ctx.mode == FetchMode::Backfill {
                backfill
                    .get("page")
                    .and_then(Value::as_u64)
                    .unwrap_or(base.start.unwrap_or(2))
            } else {
                1
            }
        } else {
            1
        };
        let date = if base.kind == PaginationKind::Date && self.ctx.mode == FetchMode::Backfill {
            let previous = backfill
                .get("date")
                .and_then(Value::as_str)
                .and_then(parse_date_only)
                .unwrap_or_else(|| Utc::now().date_naive());
            let step = base.step_days.unwrap_or(-1);
            let next = previous + ChronoDuration::days(step);
            let next = match base.min_date.as_deref().and_then(parse_date_only) {
                Some(min) if next < min => min,
                _ => next,
            };
            Some(next.format("%Y-%m-%d").to_string())
        } else {
            None
        };
        let cursor_value = if matches!(
            base.kind,
            PaginationKind::Cursor | PaginationKind::HighWater
        ) {
            let key = base.cursor_key.as_deref().unwrap_or("cursor");
            source
                .get(key)
                .filter(|value| !is_zero_value(value))
                .cloned()
        } else {
            None
        };
        let url_override = if matches!(
            base.kind,
            PaginationKind::NextUrl | PaginationKind::LinkHeader
        ) {
            source
                .get("url")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
        } else {
            None
        };
        PageState {
            page,
            date,
            cursor_value,
            url_override,
        }
    }

    fn page_has_more(&self, base: &Pagination) -> bool {
        let Some(from) = base.from.as_deref() else {
            return false;
        };
        let Some(path) = base.has_more.as_deref() else {
            return false;
        };
        self.output_json(from)
            .and_then(|value| path::resolve(value, path))
            .is_some_and(|value| match value {
                Value::Bool(value) => *value,
                Value::String(value) => !value.trim().is_empty(),
                Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
                Value::Array(values) => !values.is_empty(),
                Value::Object(values) => !values.is_empty(),
                Value::Null => false,
            })
    }

    fn finish_pagination(
        &self,
        base: &Pagination,
        state: &PageState,
        has_more: bool,
        observed_max: Option<&Value>,
        observed_min: Option<&Value>,
    ) -> (Option<Value>, Option<Value>) {
        let key = base.cursor_key.as_deref().unwrap_or("cursor");
        match base.kind {
            PaginationKind::None => (None, None),
            PaginationKind::NextUrl => {
                if self.ctx.mode == FetchMode::Backfill {
                    (None, next_url_value(self, base).map(wrap_cursor))
                } else {
                    (None, None)
                }
            }
            PaginationKind::LinkHeader => {
                if self.ctx.mode == FetchMode::Backfill {
                    (None, next_link_value(self, base).map(wrap_cursor))
                } else {
                    (None, None)
                }
            }
            PaginationKind::Page => {
                if self.ctx.mode == FetchMode::Backfill && has_more {
                    (None, Some(wrap_cursor(json!({ "page": state.page + 1 }))))
                } else {
                    (None, None)
                }
            }
            PaginationKind::Date => {
                let date = if self.ctx.mode == FetchMode::Backfill {
                    state.date.clone()
                } else {
                    self.derived_date(base)
                };
                if self.ctx.mode == FetchMode::Backfill
                    && state
                        .date
                        .as_deref()
                        .and_then(parse_date_only)
                        .zip(base.min_date.as_deref().and_then(parse_date_only))
                        .is_some_and(|(current, min)| current <= min)
                {
                    return (None, None);
                }
                (None, date.map(|date| wrap_cursor(json!({ key: date }))))
            }
            PaginationKind::Cursor => {
                if !has_more {
                    return (None, None);
                }
                let value = self
                    .output_json(base.from.as_deref().unwrap_or_default())
                    .and_then(|value| {
                        base.cursor
                            .as_deref()
                            .and_then(|path| path::resolve(value, path))
                            .and_then(mapping::value_string)
                    });
                let Some(value) = value else {
                    return (None, None);
                };
                let data = json!({ key: value });
                let cursor = Some(wrap_cursor(data.clone()));
                let backfill = (self.ctx.mode == FetchMode::Backfill).then(|| wrap_cursor(data));
                (cursor, backfill)
            }
            PaginationKind::HighWater => {
                if self.ctx.mode == FetchMode::Backfill {
                    let backfill = has_more.then(|| wrap_cursor(json!({ "page": state.page + 1 })));
                    (None, backfill)
                } else {
                    let direction = base.direction.unwrap_or(Direction::Asc);
                    let update = base.update.unwrap_or(match direction {
                        Direction::Asc => HighWaterUpdate::Max,
                        Direction::Desc => HighWaterUpdate::Min,
                    });
                    let compare = base.compare.unwrap_or(Compare::Auto);
                    let mut value = match update {
                        HighWaterUpdate::Max => observed_max.cloned(),
                        HighWaterUpdate::Min => observed_min.cloned(),
                        HighWaterUpdate::Keep => state.cursor_value.clone(),
                    };
                    match update {
                        HighWaterUpdate::Max => {
                            merge_max(&mut value, state.cursor_value.as_ref(), compare)
                        }
                        HighWaterUpdate::Min => {
                            merge_min(&mut value, state.cursor_value.as_ref(), compare)
                        }
                        HighWaterUpdate::Keep => {}
                    }
                    let cursor = value.map(|value| wrap_cursor(json!({ key: value })));
                    let backfill = (has_more && self.ctx.backfill.is_none())
                        .then(|| wrap_cursor(json!({ "page": state.page + 1 })));
                    (cursor, backfill)
                }
            }
        }
    }

    fn derived_date(&self, base: &Pagination) -> Option<String> {
        let path = base.cursor.as_deref()?;
        let date = self
            .page_array(base)
            .and_then(|items| {
                items
                    .first()
                    .and_then(|item| path::resolve(item, path))
                    .and_then(Value::as_str)
                    .and_then(parse_date_only)
            })
            .unwrap_or_else(|| Utc::now().date_naive() - ChronoDuration::days(1));
        Some(date.format("%Y-%m-%d").to_string())
    }

    fn page_array(&self, base: &Pagination) -> Option<Vec<Value>> {
        let from = base.from.as_deref()?;
        let value = self.output_json(from)?;
        let items_value = self
            .pipeline
            .steps
            .iter()
            .find_map(|step| match step {
                Step::Map(step) if step.from == from => Some(&step.mapping),
                _ => None,
            })
            .and_then(|mapping| mapping.items.as_deref())
            .and_then(|path| path::resolve(value, path))
            .unwrap_or(value);
        items_value.as_array().cloned()
    }

    fn output_json(&self, step_id: &str) -> Option<&Value> {
        match self.outputs.get(step_id) {
            Some(OutputValue::Json { value, .. }) => Some(value),
            _ => None,
        }
    }

    fn page_url_override(&self, step_id: &str) -> Option<&str> {
        let base = self.active_pagination();
        if base.from.as_deref() == Some(step_id) {
            self.page_state.url_override.as_deref()
        } else {
            None
        }
    }

    async fn execute(&mut self, step: &Step) -> Result<StepOutcome, AdapterError> {
        match step {
            Step::Http(step) => self.http(step).await,
            Step::Feed(step) => self.feed(step).await,
            Step::Expand(step) => self.expand(step).await,
            Step::Filter(step) => self.filter(step),
            Step::Map(step) => self.map(step),
            Step::Resolve(step) => self.resolve(step).await,
            Step::Transform(step) => self.transform(step),
            Step::Fallback(step) => self.fallback(step).await,
            Step::Sample(step) => self.sample(step),
        }
    }

    async fn resolve(&mut self, step: &ResolveStep) -> Result<StepOutcome, AdapterError> {
        let source = self.reference_value(&step.from).ok_or_else(|| {
            AdapterError::InvalidConfig(format!("resolve.from `{}` was not found", step.from))
        })?;
        let value = path::scalar_string(&source).ok_or_else(|| {
            AdapterError::InvalidConfig("resolve.from must resolve to a scalar".to_string())
        })?;
        let mut vars = self.vars();
        if let Value::Object(map) = &mut vars {
            map.insert("value".to_string(), Value::String(value.clone()));
        }
        let mut url = render_string(&step.fetch, &vars)?;
        checking_url(&url)?;
        let host = host_of(&url)?;
        let max_bytes = self.pipeline.limits.max_response_bytes;
        self.budget
            .begin_request()
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        self.requests += 1;
        self.wait_for_host(&host).await;

        let injection = self.auth_injection(step.auth.as_ref(), &vars).await?;
        if let Some((name, value)) = &injection.query {
            append_query_pair(&mut url, name, value)?;
        }
        let headers: Vec<(&str, &str)> = injection
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let response = self
            .ctx
            .client
            .get(&url, &headers, max_bytes)
            .await
            .map_err(AdapterError::from)?;
        self.budget
            .add_bytes(response.body.len())
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        if !response.is_success() {
            return Err(AdapterError::from(HttpError::Status {
                status: response.status,
                retry_after: response.retry_after,
            }));
        }

        let extracted = match &step.extract {
            Extract::Json { path: item_path } => {
                let value: Value = serde_json::from_slice(&response.body)
                    .map_err(|error| AdapterError::Parse(error.to_string()))?;
                path::resolve(&value, item_path).cloned().ok_or_else(|| {
                    AdapterError::Parse(format!("resolve.extract.path `{item_path}` was not found"))
                })?
            }
            Extract::Regex { pattern, group } => {
                let text = String::from_utf8_lossy(&response.body);
                let regex = Regex::new(pattern).map_err(|error| {
                    AdapterError::InvalidConfig(format!("invalid resolve regex: {error}"))
                })?;
                let group = group.unwrap_or(1);
                let mut matches = regex.captures_iter(&text);
                let first = matches
                    .next()
                    .ok_or_else(|| AdapterError::Parse("resolve regex had no match".to_string()))?;
                if !step.first && matches.next().is_some() {
                    return Err(AdapterError::Parse(
                        "resolve regex had multiple matches".to_string(),
                    ));
                }
                Value::String(
                    first
                        .get(group)
                        .map(|value| value.as_str())
                        .ok_or_else(|| {
                            AdapterError::Parse(format!(
                                "resolve regex capture group {group} was not found"
                            ))
                        })?
                        .to_string(),
                )
            }
            Extract::UrlPart { part } => {
                let parsed = Url::parse(&value).map_err(|error| {
                    AdapterError::Parse(format!("resolve URL is invalid: {error}"))
                })?;
                let part = match part.as_str() {
                    "host" => parsed.host_str().unwrap_or_default().to_string(),
                    "path" => parsed.path().to_string(),
                    "query" => parsed.query().unwrap_or_default().to_string(),
                    "fragment" => parsed.fragment().unwrap_or_default().to_string(),
                    _ => String::new(),
                };
                Value::String(part)
            }
        };
        let extracted = match step.transform.as_deref() {
            Some(name) => transform::apply(name, &extracted, &step.params)
                .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?,
            None => extracted,
        };
        Ok(StepOutcome::Output(OutputValue::Json {
            value: extracted,
            base_url: url,
            link: None,
        }))
    }

    fn reference_value(&self, from: &str) -> Option<Value> {
        let first = path::first_segment(from)?;
        if let Some(OutputValue::Json { value, .. }) = self.outputs.get(first) {
            let rest = from
                .strip_prefix(first)
                .unwrap_or_default()
                .trim_start_matches('.');
            return path::resolve(value, rest).cloned();
        }
        let vars = self.vars();
        path::resolve(&vars, from).cloned()
    }

    fn transform(&mut self, step: &TransformStep) -> Result<StepOutcome, AdapterError> {
        let value = self.reference_value(&step.from).ok_or_else(|| {
            AdapterError::InvalidConfig(format!("transform.from `{}` was not found", step.from))
        })?;
        let value = transform::apply(&step.transform, &value, &step.params)
            .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
        let base_url = self
            .outputs
            .get(path::first_segment(&step.from).unwrap_or_default())
            .and_then(|output| match output {
                OutputValue::Json { base_url, .. } => Some(base_url.clone()),
                OutputValue::Items(_) => None,
            })
            .unwrap_or_default();
        Ok(StepOutcome::Output(OutputValue::Json {
            value,
            base_url,
            link: None,
        }))
    }

    async fn fallback(&mut self, step: &FallbackStep) -> Result<StepOutcome, AdapterError> {
        let mut last_error = None;
        for branch in &step.branches {
            let Some(last) = branch.steps.last() else {
                continue;
            };
            let mut branch_error = None;
            for branch_step in &branch.steps {
                match Box::pin(self.execute(branch_step)).await {
                    Ok(StepOutcome::NotModified) => {
                        self.trace
                            .push(self.trace_step(branch_step, None, true, None));
                        return Ok(StepOutcome::NotModified);
                    }
                    Ok(StepOutcome::Output(output)) => {
                        self.trace.push(self.trace_step(
                            branch_step,
                            output.item_count(),
                            false,
                            Some(&output),
                        ));
                        self.outputs.insert(branch_step.id().to_string(), output);
                    }
                    Err(error) => {
                        branch_error = Some(error);
                        break;
                    }
                }
            }

            if let Some(error) = branch_error {
                if !fallback_triggers(&step.on, Some(&error), false) {
                    return Err(error);
                }
                self.warnings
                    .push(format!("fallback branch failed: {error}"));
                last_error = Some(error);
                continue;
            }

            let output = self.outputs.remove(last.id());
            match output {
                Some(output) if output.item_count() == Some(0) => {
                    if fallback_triggers(&step.on, None, true) {
                        self.warnings
                            .push("fallback branch returned no items".to_string());
                        continue;
                    }
                    return Ok(StepOutcome::Output(output));
                }
                Some(output) => return Ok(StepOutcome::Output(output)),
                None => {
                    let error = AdapterError::InvalidConfig(
                        "fallback branch produced no output".to_string(),
                    );
                    if !fallback_triggers(&step.on, Some(&error), false) {
                        return Err(error);
                    }
                    self.warnings
                        .push(format!("fallback branch failed: {error}"));
                    last_error = Some(error);
                }
            }
        }

        if let Some(error) = last_error {
            return Err(error);
        }
        Ok(StepOutcome::Output(OutputValue::Items(Vec::new())))
    }

    async fn expand(&mut self, step: &ExpandStep) -> Result<StepOutcome, AdapterError> {
        let Some(OutputValue::Json {
            value, base_url, ..
        }) = self.outputs.get(&step.from)
        else {
            return Err(AdapterError::InvalidConfig(format!(
                "expand.from must reference a JSON step; `{}` is missing",
                step.from
            )));
        };
        let base_url = base_url.clone();
        let items = value.as_array().ok_or_else(|| {
            AdapterError::Parse("expand.from did not point at a JSON array".to_string())
        })?;
        let cap = step
            .max_items
            .unwrap_or(self.pipeline.limits.max_fanout)
            .min(self.pipeline.limits.max_fanout);
        let selected: Vec<Value> = items.iter().take(cap).cloned().collect();
        let base_vars = self.vars();
        let mut outcomes = Vec::new();
        let mut targets = Vec::new();

        for (index, item) in selected.iter().enumerate() {
            let mut vars = base_vars.clone();
            if let Value::Object(map) = &mut vars {
                map.insert("item".to_string(), item.clone());
            }
            let rendered = render_string(&step.url, &vars).and_then(|url| {
                checking_url(&url)?;
                let host = host_of(&url)?;
                Ok((url, host))
            });
            match rendered {
                Ok((url, host)) => targets.push(ExpandTarget { index, url, host }),
                Err(error) => outcomes.push((index, Err(error))),
            }
        }

        if !targets.is_empty() {
            for _ in &targets {
                self.budget
                    .begin_request()
                    .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
            }
            self.requests += targets.len();
            let client = self.ctx.client;
            let limiter = self.ctx.limiter;
            let max_bytes = self.pipeline.limits.max_response_bytes;
            let remaining = self.budget.remaining_duration();
            let fetched = fetch_expand_targets(
                targets,
                step.concurrency,
                remaining,
                move |target| async move {
                    if let Some(limiter) = limiter {
                        limiter.wait(&target.host, Duration::from_millis(750)).await;
                    }
                    let response = client.get(&target.url, &[], max_bytes).await;
                    let (result, bytes) = match response {
                        Ok(response) => {
                            let bytes = response.body.len();
                            let result = if response.is_success() {
                                serde_json::from_slice::<Value>(&response.body)
                                    .map_err(|error| AdapterError::Parse(error.to_string()))
                            } else {
                                Err(AdapterError::from(HttpError::Status {
                                    status: response.status,
                                    retry_after: response.retry_after,
                                }))
                            };
                            (result, bytes)
                        }
                        Err(error) => (Err(AdapterError::from(error)), 0),
                    };
                    (target.index, result, bytes)
                },
            )
            .await?;
            for (index, result, bytes) in fetched {
                if bytes > 0 {
                    self.budget
                        .add_bytes(bytes)
                        .map_err(|error| AdapterError::InvalidConfig(error.to_string()))?;
                }
                outcomes.push((index, result));
            }
        }

        let (values, warnings) = merge_expand_outcomes(selected.len(), outcomes, step.skip_nulls)?;
        self.warnings.extend(warnings);
        Ok(StepOutcome::Output(OutputValue::Json {
            value: Value::Array(values),
            base_url,
            link: None,
        }))
    }

    fn sample(&mut self, step: &SampleStep) -> Result<StepOutcome, AdapterError> {
        use std::collections::HashSet;

        let mut rng = step
            .seed
            .map(StdRng::seed_from_u64)
            .unwrap_or_else(StdRng::from_os_rng);
        let mut selected = Vec::new();
        let mut seen = HashSet::new();
        for from in &step.from {
            let Some(OutputValue::Items(items)) = self.outputs.get(from) else {
                continue;
            };
            let mut items = items.clone();
            items.shuffle(&mut rng);
            for item in items.into_iter().take(step.samples) {
                if seen.insert(item.external_id.clone()) {
                    selected.push(item);
                }
            }
        }
        selected.truncate(
            self.pipeline
                .limits
                .max_items
                .min(self.ctx.max_items.max(1)),
        );
        Ok(StepOutcome::Output(OutputValue::Items(selected)))
    }

    fn filter(&mut self, step: &FilterStep) -> Result<StepOutcome, AdapterError> {
        let Some(OutputValue::Json {
            value,
            base_url,
            link,
        }) = self.outputs.get(&step.from)
        else {
            return Err(AdapterError::InvalidConfig(
                "filter.from must reference a JSON step".to_string(),
            ));
        };
        let items = match step.path.as_deref() {
            Some(path) => path::resolve(value, path).ok_or_else(|| {
                AdapterError::Parse(format!("filter.path `{path}` was not found"))
            })?,
            None => value,
        };
        let items = items.as_array().ok_or_else(|| {
            AdapterError::Parse("filter.from did not point at a JSON array".to_string())
        })?;
        let filtered = filter::filter(items, &step.conditions, step.mode);
        Ok(StepOutcome::Output(OutputValue::Json {
            value: Value::Array(filtered),
            base_url: base_url.clone(),
            link: link.clone(),
        }))
    }

    async fn http(&mut self, step: &HttpStep) -> Result<StepOutcome, AdapterError> {
        let vars = self.vars();
        let mut url = render_string(&step.url, &vars)?;
        if let Some(cursor_url) = self.page_url_override(&step.id) {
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
            link: response.link,
        }))
    }

    async fn feed(&mut self, step: &super::schema::FeedStep) -> Result<StepOutcome, AdapterError> {
        let vars = self.vars();
        let mut url = render_string(&step.url, &vars)?;
        if let Some(cursor_url) = self.page_url_override(&step.id) {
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
        let mut items = result.items;
        for item in &mut items {
            for tag in &step.static_tags {
                let tag = tag.trim();
                if !tag.is_empty()
                    && !item
                        .tags
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(tag))
                {
                    item.tags.push(tag.to_string());
                }
            }
            if item.language.is_none() {
                item.language = step.default_language.clone();
            }
        }
        Ok(StepOutcome::Output(OutputValue::Items(items)))
    }

    fn map(&mut self, step: &MapStep) -> Result<StepOutcome, AdapterError> {
        let Some(OutputValue::Json {
            value, base_url, ..
        }) = self.outputs.get(&step.from)
        else {
            return Err(AdapterError::InvalidConfig(
                "map.from must reference a JSON step".to_string(),
            ));
        };
        let value = value.clone();
        let base_url = base_url.clone();
        let items_value = match step.mapping.items.as_deref() {
            Some(path) => path::resolve(&value, path).ok_or_else(|| {
                AdapterError::Parse(format!("mapping.items path `{path}` was not found"))
            })?,
            None => &value,
        };
        let items = items_value
            .as_array()
            .map(Vec::as_slice)
            .or_else(|| {
                (step.mapping.items.is_none() && items_value.is_object())
                    .then(|| std::slice::from_ref(&*items_value))
            })
            .ok_or_else(|| {
                AdapterError::Parse("mapping.items did not point at a JSON array".to_string())
            })?;

        let active = self.active_pagination().clone();
        let filtered = if active.kind == PaginationKind::HighWater
            && active.from.as_deref() == Some(step.from.as_str())
        {
            let path = active.path.as_deref().unwrap_or_default();
            let direction = active.direction.unwrap_or(Direction::Asc);
            let compare = active.compare.unwrap_or(Compare::Auto);
            let cursor = self.page_state.cursor_value.as_ref();
            let mut filtered = Vec::new();
            let mut observed_max = None;
            let mut observed_min = None;
            let mut all_new = true;
            for item in items {
                let value = path::resolve(item, path);
                if let Some(value) = value {
                    merge_max(&mut observed_max, Some(value), compare);
                    merge_min(&mut observed_min, Some(value), compare);
                }
                let keep = match (cursor, value) {
                    (Some(cursor), Some(value)) => {
                        passes_high_water(value, cursor, direction, compare)
                    }
                    (None, _) => true,
                    _ => false,
                };
                if cursor.is_some() && !keep {
                    all_new = false;
                }
                if keep {
                    filtered.push(item.clone());
                }
            }
            self.high_water = Some(HighWaterStats {
                observed_max,
                observed_min,
                all_new,
            });
            filtered
        } else {
            items.to_vec()
        };

        let (mapped, skipped) =
            mapping::map_items(&filtered, &step.mapping, &base_url, self.ctx.max_items);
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
        vars.insert("cursor".to_string(), cursor_data(self.ctx.cursor));
        vars.insert("backfill".to_string(), cursor_data(self.ctx.backfill));
        let mut steps = Map::new();
        for (id, output) in &self.outputs {
            if let OutputValue::Json { value, .. } = output {
                steps.insert(id.clone(), value.clone());
            }
        }
        vars.insert("steps".to_string(), Value::Object(steps));
        vars.insert(
            "cursor_value".to_string(),
            self.page_state.cursor_value.clone().unwrap_or(Value::Null),
        );
        vars.insert(
            "date".to_string(),
            json!(self.page_state.date.clone().unwrap_or_default()),
        );
        vars.insert("page".to_string(), json!(self.page_state.page));
        vars.insert("limit".to_string(), json!(self.ctx.max_items));
        vars.insert("now".to_string(), json!(Utc::now().to_rfc3339()));
        vars.insert(
            "today".to_string(),
            json!(Utc::now().date_naive().format("%Y-%m-%d").to_string()),
        );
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
        if credential.trim().is_empty()
            && let Some(provider) = auth.provider.as_deref()
        {
            credential = self
                .ctx
                .auth
                .first_credential_id(provider)
                .await
                .map_err(|error| AdapterError::Auth(error.to_string()))?
                .unwrap_or_default();
        }
        if credential.trim().is_empty() {
            return Err(AdapterError::Auth(
                "authentication requires a saved connection".to_string(),
            ));
        }
        let material = self
            .ctx
            .auth
            .credential_auth(credential.trim())
            .await
            .map_err(|error| AdapterError::Auth(error.to_string()))?;
        let inject = auth.inject.unwrap_or(match material.inject.as_str() {
            "header" => AuthInject::Header,
            "query" => AuthInject::Query,
            _ => AuthInject::Bearer,
        });
        let name = auth.name.clone().or(material.name.clone());
        let mut headers = material.extra_headers;
        match inject {
            AuthInject::Bearer => {
                headers.push((
                    "Authorization".to_string(),
                    format!("Bearer {}", material.value),
                ));
                Ok(AuthInjection {
                    headers,
                    query: None,
                })
            }
            AuthInject::Header => {
                let name = name.ok_or_else(|| {
                    AdapterError::InvalidConfig(
                        "auth.name is required for header injection".to_string(),
                    )
                })?;
                headers.push((name, material.value));
                Ok(AuthInjection {
                    headers,
                    query: None,
                })
            }
            AuthInject::Query => Ok(AuthInjection {
                headers,
                query: Some((
                    name.unwrap_or_else(|| "access_token".to_string()),
                    material.value,
                )),
            }),
        }
    }
}

async fn fetch_expand_targets<F, Fut>(
    targets: Vec<ExpandTarget>,
    concurrency: usize,
    timeout: Duration,
    fetch: F,
) -> Result<Vec<ExpandFetch>, AdapterError>
where
    F: Fn(ExpandTarget) -> Fut,
    Fut: std::future::Future<Output = ExpandFetch>,
{
    let concurrency = concurrency.max(1).min(targets.len().max(1));
    let work = stream::iter(targets)
        .map(fetch)
        .buffer_unordered(concurrency)
        .collect::<Vec<_>>();
    tokio::time::timeout(timeout, work)
        .await
        .map_err(|_| AdapterError::InvalidConfig("pipeline exceeded its time budget".to_string()))
}

fn merge_expand_outcomes(
    len: usize,
    outcomes: Vec<(usize, Result<Value, AdapterError>)>,
    skip_nulls: bool,
) -> Result<(Vec<Value>, Vec<String>), AdapterError> {
    let mut slots: Vec<Option<Result<Value, AdapterError>>> = (0..len).map(|_| None).collect();
    for (index, outcome) in outcomes {
        if let Some(slot) = slots.get_mut(index) {
            *slot = Some(outcome);
        }
    }

    let mut values = Vec::new();
    let mut warnings = Vec::new();
    let mut successes = 0usize;
    let mut failures = 0usize;
    let mut first_error = None;
    for slot in slots {
        match slot {
            Some(Ok(value)) => {
                successes += 1;
                if !(skip_nulls && value.is_null()) {
                    values.push(value);
                }
            }
            Some(Err(error)) => {
                failures += 1;
                warnings.push(error.to_string());
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
            None => {}
        }
    }
    if successes == 0
        && failures > 0
        && let Some(error) = first_error
    {
        return Err(error);
    }
    Ok((values, warnings))
}

fn fallback_triggers(
    triggers: &[FallbackTrigger],
    error: Option<&AdapterError>,
    empty: bool,
) -> bool {
    if empty {
        return triggers.contains(&FallbackTrigger::Empty);
    }
    let Some(error) = error else {
        return false;
    };
    match error {
        AdapterError::Parse(_) => {
            triggers.contains(&FallbackTrigger::ParseError)
                || triggers.contains(&FallbackTrigger::AnyError)
        }
        AdapterError::RateLimited { .. } => triggers.contains(&FallbackTrigger::AnyError),
        AdapterError::InvalidConfig(_) => triggers.contains(&FallbackTrigger::AnyError),
        _ => {
            triggers.contains(&FallbackTrigger::HttpError)
                || triggers.contains(&FallbackTrigger::AnyError)
        }
    }
}

fn next_url_value(runner: &Runner<'_>, base: &Pagination) -> Option<Value> {
    let from = base.from.as_deref()?;
    let path = base.path.as_deref()?;
    let OutputValue::Json {
        value, base_url, ..
    } = runner.outputs.get(from)?
    else {
        return None;
    };
    let raw = path::resolve(value, path).and_then(mapping::value_string)?;
    let url = mapping::absolute_url(&raw, base_url)?;
    Some(json!({ "url": url }))
}

fn next_link_value(runner: &Runner<'_>, base: &Pagination) -> Option<Value> {
    let from = base.from.as_deref()?;
    let OutputValue::Json {
        link: Some(link),
        base_url,
        ..
    } = runner.outputs.get(from)?
    else {
        return None;
    };
    let raw = next_link(link)?;
    let url = mapping::absolute_url(&raw, base_url)?;
    Some(json!({ "url": url }))
}

fn next_link(header: &str) -> Option<String> {
    for part in header.split(',') {
        let lower = part.to_ascii_lowercase();
        if !(lower.contains("rel=\"next\"") || lower.contains("rel=next")) {
            continue;
        }
        let start = part.find('<')?;
        let end = part.find('>')?;
        if end > start + 1 {
            return Some(part[start + 1..end].to_string());
        }
    }
    None
}

fn cursor_data(value: Option<&Value>) -> Value {
    let mut data = Map::new();
    data.insert("cursor".to_string(), Value::String(String::new()));
    data.insert("date".to_string(), Value::String(String::new()));
    data.insert("url".to_string(), Value::String(String::new()));
    data.insert("last_id".to_string(), Value::Null);
    let value = match value {
        Some(Value::Object(map)) if map.get("v").and_then(Value::as_u64) == Some(1) => {
            map.get("data").cloned().unwrap_or_else(|| json!({}))
        }
        Some(value) => value.clone(),
        None => Value::Null,
    };
    if let Value::Object(map) = value {
        for (key, value) in map {
            data.insert(key, value);
        }
    }
    Value::Object(data)
}

fn wrap_cursor(data: Value) -> Value {
    json!({ "v": 1, "data": data })
}

fn parse_date_only(raw: &str) -> Option<NaiveDate> {
    let raw = raw.trim();
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .ok()
        .or_else(|| {
            chrono::DateTime::parse_from_rfc3339(raw)
                .ok()
                .map(|value| value.date_naive())
        })
        .or_else(|| {
            chrono::DateTime::parse_from_rfc2822(raw)
                .ok()
                .map(|value| value.date_naive())
        })
}

fn is_zero_value(value: &Value) -> bool {
    value.is_null()
        || value.as_i64() == Some(0)
        || value.as_u64() == Some(0)
        || value.as_str().is_some_and(str::is_empty)
}

fn merge_max(slot: &mut Option<Value>, value: Option<&Value>, compare: Compare) {
    if let Some(value) = value
        && slot
            .as_ref()
            .is_none_or(|current| compare_values(value, current, compare) != Some(Ordering::Less))
    {
        *slot = Some(value.clone());
    }
}

fn merge_min(slot: &mut Option<Value>, value: Option<&Value>, compare: Compare) {
    if let Some(value) = value
        && slot.as_ref().is_none_or(|current| {
            compare_values(value, current, compare) != Some(Ordering::Greater)
        })
    {
        *slot = Some(value.clone());
    }
}

fn passes_high_water(
    value: &Value,
    cursor: &Value,
    direction: Direction,
    compare: Compare,
) -> bool {
    match direction {
        Direction::Asc => compare_values(value, cursor, compare) == Some(Ordering::Greater),
        Direction::Desc => compare_values(value, cursor, compare) == Some(Ordering::Less),
    }
}

fn compare_values(left: &Value, right: &Value, compare: Compare) -> Option<Ordering> {
    match compare {
        Compare::Number => left.as_f64()?.partial_cmp(&right.as_f64()?),
        Compare::String => Some(left.as_str()?.cmp(right.as_str()?)),
        Compare::Date => parse_date_value(left)?.partial_cmp(&parse_date_value(right)?),
        Compare::Auto => {
            if let (Some(left), Some(right)) = (left.as_f64(), right.as_f64()) {
                return left.partial_cmp(&right);
            }
            if let (Some(left), Some(right)) = (left.as_str(), right.as_str()) {
                return Some(left.cmp(right));
            }
            if let (Some(left), Some(right)) = (parse_date_value(left), parse_date_value(right)) {
                return left.partial_cmp(&right);
            }
            None
        }
    }
}

fn parse_date_value(value: &Value) -> Option<chrono::DateTime<Utc>> {
    if let Some(seconds) = value.as_i64() {
        return chrono::DateTime::from_timestamp(seconds, 0);
    }
    let raw = value.as_str()?.trim();
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|value| value.with_timezone(&Utc))
        .or_else(|| {
            NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .ok()
                .and_then(|date| date.and_hms_opt(0, 0, 0))
                .map(|value| value.and_utc())
        })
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
        Value::String(raw) => {
            let rendered = render_string(raw, vars)?;
            Ok((!rendered.trim().is_empty()).then_some(rendered))
        }
        Value::Number(value) => Ok(Some(value.to_string())),
        Value::Bool(value) => Ok(Some(value.to_string())),
        Value::Array(_) | Value::Object(_) => Err(AdapterError::InvalidConfig(
            "query values must be scalar or arrays of scalars".to_string(),
        )),
    }
}

const PREVIEW_BYTES: usize = 16 * 1024;
const PREVIEW_DEPTH: usize = 4;

fn bounded_preview(value: &Value) -> Value {
    bounded_preview_depth(value, 0)
}

fn bounded_preview_depth(value: &Value, depth: usize) -> Value {
    let serialized = serde_json::to_string(value).unwrap_or_default();
    if serialized.len() <= PREVIEW_BYTES {
        return value.clone();
    }
    if depth >= PREVIEW_DEPTH {
        return json!("…");
    }
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .take(8)
                .map(|item| bounded_preview_depth(item, depth + 1))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .take(24)
                .map(|(key, value)| (key.clone(), bounded_preview_depth(value, depth + 1)))
                .collect(),
        ),
        Value::String(text) => {
            let mut truncated: String = text.chars().take(4096).collect();
            truncated.push('…');
            Value::String(truncated)
        }
        other => other.clone(),
    }
}

fn step_type(step: &Step) -> &'static str {
    match step {
        Step::Http(_) => "http",
        Step::Feed(_) => "feed",
        Step::Expand(_) => "expand",
        Step::Resolve(_) => "resolve",
        Step::Transform(_) => "transform",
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

    #[tokio::test]
    async fn expand_fetch_respects_concurrency_and_merges_in_input_order() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let targets: Vec<ExpandTarget> = (0..5)
            .map(|index| ExpandTarget {
                index,
                url: format!("https://example.com/{index}"),
                host: "example.com".to_string(),
            })
            .collect();
        let fetched = fetch_expand_targets(targets, 2, Duration::from_secs(5), {
            let active = active.clone();
            let peak = peak.clone();
            move |target| {
                let active = active.clone();
                let peak = peak.clone();
                async move {
                    let running = active.fetch_add(1, AtomicOrdering::SeqCst) + 1;
                    peak.fetch_max(running, AtomicOrdering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    active.fetch_sub(1, AtomicOrdering::SeqCst);
                    (target.index, Ok(json!(target.index)), 0)
                }
            }
        })
        .await
        .expect("expand");
        assert!(peak.load(AtomicOrdering::SeqCst) <= 2);
        let fetched = fetched
            .into_iter()
            .map(|(index, result, _)| (index, result))
            .collect();
        let (values, warnings) = merge_expand_outcomes(5, fetched, true).expect("merge");
        assert!(warnings.is_empty());
        assert_eq!(
            values,
            vec![json!(0), json!(1), json!(2), json!(3), json!(4)]
        );
    }

    #[test]
    fn fallback_triggers_classify_errors() {
        let steam = [
            FallbackTrigger::HttpError,
            FallbackTrigger::ParseError,
            FallbackTrigger::Empty,
        ];
        assert!(fallback_triggers(
            &steam,
            Some(&AdapterError::Transient("network".to_string())),
            false
        ));
        assert!(fallback_triggers(
            &steam,
            Some(&AdapterError::Parse("bad json".to_string())),
            false
        ));
        assert!(!fallback_triggers(
            &steam,
            Some(&AdapterError::RateLimited {
                message: "HTTP 429".to_string(),
                retry_after: None,
            }),
            false
        ));
        assert!(fallback_triggers(&steam, None, true));
        assert!(!fallback_triggers(
            &[FallbackTrigger::AnyError],
            None,
            false
        ));
    }

    #[test]
    fn expand_merge_handles_partial_failures_nulls_and_all_failures() {
        let (values, warnings) = merge_expand_outcomes(
            3,
            vec![
                (0, Ok(json!({ "id": 1 }))),
                (1, Err(AdapterError::Transient("boom".to_string()))),
                (2, Ok(json!(null))),
            ],
            true,
        )
        .expect("partial");
        assert_eq!(values, vec![json!({ "id": 1 })]);
        assert_eq!(warnings.len(), 1);

        let (values, warnings) =
            merge_expand_outcomes(2, vec![(0, Ok(json!(null))), (1, Ok(json!("ok")))], false)
                .expect("nulls kept");
        assert_eq!(values, vec![json!(null), json!("ok")]);
        assert!(warnings.is_empty());

        let all_failed = merge_expand_outcomes(
            2,
            vec![
                (0, Err(AdapterError::Permanent("gone".to_string()))),
                (1, Err(AdapterError::Parse("bad".to_string()))),
            ],
            true,
        );
        assert!(all_failed.is_err());
    }

    #[tokio::test]
    async fn sample_step_dedupes_across_sources_and_is_seeded() {
        use crate::auth::AuthManager;
        use crate::http_client::SafeClient;
        use sqlx::sqlite::SqlitePoolOptions;

        fn item(id: &str) -> NormalizedItem {
            NormalizedItem {
                external_id: id.to_string(),
                url: Some(format!("https://example.com/{id}")),
                dedupe_url: None,
                title: id.to_string(),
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
            }
        }

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("sqlite");
        let auth = AuthManager::new(pool);
        let client = SafeClient::new("test");
        let config = json!({});
        let pipeline = Pipeline::default();
        let ctx = FetchContext {
            client: &client,
            auth: auth.as_ref(),
            limiter: None,
            config: &config,
            cursor: None,
            backfill: None,
            mode: FetchMode::Scheduled,
            etag: None,
            last_modified: None,
            max_items: 10,
        };
        let step = SampleStep {
            id: "items".to_string(),
            samples: 2,
            from: vec!["a".to_string(), "b".to_string()],
            seed: Some(7),
        };
        let run = || {
            let mut runner = Runner {
                ctx: &ctx,
                config: &config,
                pipeline: &pipeline,
                outputs: HashMap::new(),
                warnings: Vec::new(),
                budget: Budget::new(&pipeline.limits),
                requests: 0,
                etag: None,
                last_modified: None,
                trace: Vec::new(),
                page_state: PageState::default(),
                high_water: None,
                include_outputs: false,
            };
            runner.outputs.insert(
                "a".to_string(),
                OutputValue::Items(vec![item("x"), item("y"), item("z")]),
            );
            runner.outputs.insert(
                "b".to_string(),
                OutputValue::Items(vec![item("x"), item("w")]),
            );
            runner
        };
        let first = run().sample(&step).expect("sample");
        let second = run().sample(&step).expect("sample");
        let ids = |output: StepOutcome| match output {
            StepOutcome::Output(OutputValue::Items(items)) => items
                .into_iter()
                .map(|item| item.external_id)
                .collect::<Vec<_>>(),
            _ => panic!("items"),
        };
        let first = ids(first);
        let second = ids(second);
        assert_eq!(first, second);
        let mut unique = first.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), first.len());
        assert!(first.len() <= 4);
    }

    #[tokio::test]
    async fn expand_fetch_times_out() {
        let targets = vec![ExpandTarget {
            index: 0,
            url: "https://example.com/0".to_string(),
            host: "example.com".to_string(),
        }];
        let result =
            fetch_expand_targets(targets, 1, Duration::from_millis(1), |target| async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                (target.index, Ok(json!(1)), 0)
            })
            .await;
        assert!(result.is_err());
    }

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
    fn parses_link_headers_and_versions_cursors() {
        assert_eq!(
            next_link(
                "<https://example.com/page/2>; rel=\"next\", <https://example.com/page/1>; rel=\"prev\""
            ),
            Some("https://example.com/page/2".to_string())
        );
        assert_eq!(
            next_link("<https://example.com/page/1>; rel=\"prev\""),
            None
        );

        let wrapped = wrap_cursor(json!({ "page": 2 }));
        assert_eq!(wrapped["v"], 1);
        let data = cursor_data(Some(&wrapped));
        assert_eq!(data["page"], 2);
        assert_eq!(data["cursor"], "");
        let empty = cursor_data(None);
        assert_eq!(empty["cursor"], "");
        assert!(empty["last_id"].is_null());
    }

    #[tokio::test]
    async fn pagination_state_handles_pages_dates_and_high_water() {
        use crate::auth::AuthManager;
        use crate::http_client::SafeClient;
        use sqlx::sqlite::SqlitePoolOptions;

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("sqlite");
        let auth = AuthManager::new(pool);
        let client = SafeClient::new("test");
        let config = json!({});
        let cursor = json!({ "v": 1, "data": { "last_id": 42 } });
        let backfill = json!({ "v": 1, "data": { "page": 2 } });
        let pagination = Pagination {
            kind: PaginationKind::HighWater,
            from: Some("page".to_string()),
            param: Some("page".to_string()),
            path: Some("id".to_string()),
            cursor_key: Some("last_id".to_string()),
            direction: Some(Direction::Asc),
            compare: Some(Compare::Number),
            update: Some(HighWaterUpdate::Max),
            has_more: Some("data.Page.pageInfo.hasNextPage".to_string()),
            max_pages: Some(10),
            ..Pagination::default()
        };
        let date_pagination = Pagination {
            kind: PaginationKind::Date,
            from: Some("page".to_string()),
            param: Some("date".to_string()),
            cursor: Some("paper.submittedOnDailyAt".to_string()),
            cursor_key: Some("date".to_string()),
            step_days: Some(-1),
            ..Pagination::default()
        };
        let pipeline = Pipeline {
            steps: vec![Step::Http(HttpStep {
                id: "page".to_string(),
                method: HttpMethod::Get,
                url: "https://example.com".to_string(),
                query: json!({}),
                body: None,
                auth: None,
                parse: ParseMode::Json,
                max_bytes: None,
            })],
            pagination: pagination.clone(),
            backfill: pagination.clone(),
            ..Pipeline::default()
        };
        let ctx = FetchContext {
            client: &client,
            auth: auth.as_ref(),
            limiter: None,
            config: &config,
            cursor: Some(&cursor),
            backfill: Some(&backfill),
            mode: FetchMode::Backfill,
            etag: None,
            last_modified: None,
            max_items: 10,
        };
        let mut runner = Runner {
            ctx: &ctx,
            config: &config,
            pipeline: &pipeline,
            outputs: HashMap::new(),
            warnings: Vec::new(),
            budget: Budget::new(&pipeline.limits),
            requests: 0,
            etag: None,
            last_modified: None,
            trace: Vec::new(),
            page_state: PageState::default(),
            high_water: None,
            include_outputs: false,
        };
        let state = runner.initial_page_state(&pipeline.backfill);
        assert_eq!(state.page, 2);
        assert_eq!(state.cursor_value, Some(json!(42)));

        let backfill_date = json!({ "v": 1, "data": { "date": "2026-12-10" } });
        let date_ctx = FetchContext {
            client: &client,
            auth: auth.as_ref(),
            limiter: None,
            config: &config,
            cursor: None,
            backfill: Some(&backfill_date),
            mode: FetchMode::Backfill,
            etag: None,
            last_modified: None,
            max_items: 10,
        };
        let date_runner = Runner {
            ctx: &date_ctx,
            config: &config,
            pipeline: &pipeline,
            outputs: HashMap::new(),
            warnings: Vec::new(),
            budget: Budget::new(&pipeline.limits),
            requests: 0,
            etag: None,
            last_modified: None,
            trace: Vec::new(),
            page_state: PageState::default(),
            high_water: None,
            include_outputs: false,
        };
        let date_state = date_runner.initial_page_state(&date_pagination);
        assert_eq!(date_state.date.as_deref(), Some("2026-12-09"));

        let min_date_pagination = Pagination {
            min_date: Some("2026-12-09".to_string()),
            ..date_pagination.clone()
        };
        let clamped_state = date_runner.initial_page_state(&min_date_pagination);
        assert_eq!(clamped_state.date.as_deref(), Some("2026-12-09"));
        let (_, next_date) =
            date_runner.finish_pagination(&min_date_pagination, &clamped_state, false, None, None);
        assert_eq!(next_date, None);
        let above_min = PageState {
            date: Some("2026-12-10".to_string()),
            ..PageState::default()
        };
        let (_, next_date) =
            date_runner.finish_pagination(&min_date_pagination, &above_min, false, None, None);
        assert_eq!(
            next_date,
            Some(json!({ "v": 1, "data": { "date": "2026-12-10" } }))
        );

        let scheduled_ctx = FetchContext {
            client: &client,
            auth: auth.as_ref(),
            limiter: None,
            config: &config,
            cursor: Some(&cursor),
            backfill: None,
            mode: FetchMode::Scheduled,
            etag: None,
            last_modified: None,
            max_items: 10,
        };
        let mut scheduled_runner = Runner {
            ctx: &scheduled_ctx,
            config: &config,
            pipeline: &pipeline,
            outputs: HashMap::new(),
            warnings: Vec::new(),
            budget: Budget::new(&pipeline.limits),
            requests: 0,
            etag: None,
            last_modified: None,
            trace: Vec::new(),
            page_state: PageState::default(),
            high_water: None,
            include_outputs: false,
        };
        scheduled_runner.outputs.insert(
            "page".to_string(),
            OutputValue::Json {
                value: json!({ "data": { "Page": { "pageInfo": { "hasNextPage": true } } } }),
                base_url: "https://example.com".to_string(),
                link: None,
            },
        );
        assert!(scheduled_runner.page_has_more(&pagination));
        let (cursor, backfill) = scheduled_runner.finish_pagination(
            &pagination,
            &date_state,
            true,
            Some(&json!(50)),
            Some(&json!(10)),
        );
        assert_eq!(cursor, Some(json!({ "v": 1, "data": { "last_id": 50 } })));
        assert_eq!(backfill, Some(json!({ "v": 1, "data": { "page": 2 } })));

        let scheduled_state = scheduled_runner.initial_page_state(&pagination);
        assert_eq!(scheduled_state.cursor_value, Some(json!(42)));
        let (cursor, backfill) = scheduled_runner.finish_pagination(
            &pagination,
            &scheduled_state,
            true,
            Some(&json!(30)),
            Some(&json!(10)),
        );
        assert_eq!(cursor, Some(json!({ "v": 1, "data": { "last_id": 42 } })));
        assert_eq!(backfill, Some(json!({ "v": 1, "data": { "page": 2 } })));

        let (cursor, _) =
            scheduled_runner.finish_pagination(&pagination, &scheduled_state, true, None, None);
        assert_eq!(cursor, Some(json!({ "v": 1, "data": { "last_id": 42 } })));

        let existing_backfill = json!({ "v": 1, "data": { "page": 9 } });
        let scheduled_cursor = json!({ "v": 1, "data": { "last_id": 42 } });
        let scheduled_with_backfill_ctx = FetchContext {
            client: &client,
            auth: auth.as_ref(),
            limiter: None,
            config: &config,
            cursor: Some(&scheduled_cursor),
            backfill: Some(&existing_backfill),
            mode: FetchMode::Scheduled,
            etag: None,
            last_modified: None,
            max_items: 10,
        };
        let scheduled_with_backfill_runner = Runner {
            ctx: &scheduled_with_backfill_ctx,
            config: &config,
            pipeline: &pipeline,
            outputs: HashMap::new(),
            warnings: Vec::new(),
            budget: Budget::new(&pipeline.limits),
            requests: 0,
            etag: None,
            last_modified: None,
            trace: Vec::new(),
            page_state: PageState::default(),
            high_water: None,
            include_outputs: false,
        };
        let (_, backfill) = scheduled_with_backfill_runner.finish_pagination(
            &pagination,
            &scheduled_state,
            true,
            Some(&json!(50)),
            None,
        );
        assert_eq!(backfill, None);

        let page_base = Pagination {
            kind: PaginationKind::Page,
            from: Some("page".to_string()),
            param: Some("page".to_string()),
            ..Pagination::default()
        };
        let page_state = PageState {
            page: 3,
            ..PageState::default()
        };
        let (_, next_page) = runner.finish_pagination(&page_base, &page_state, true, None, None);
        assert_eq!(next_page, Some(json!({ "v": 1, "data": { "page": 4 } })));

        let cursor_base = Pagination {
            kind: PaginationKind::Cursor,
            from: Some("page".to_string()),
            cursor: Some("next".to_string()),
            cursor_key: Some("cursor".to_string()),
            ..Pagination::default()
        };
        scheduled_runner.outputs.insert(
            "page".to_string(),
            OutputValue::Json {
                value: json!({ "next": "abc" }),
                base_url: "https://example.com".to_string(),
                link: None,
            },
        );
        let (next_cursor, _) =
            scheduled_runner.finish_pagination(&cursor_base, &page_state, true, None, None);
        assert_eq!(
            next_cursor,
            Some(json!({ "v": 1, "data": { "cursor": "abc" } }))
        );

        let link_base = Pagination {
            kind: PaginationKind::LinkHeader,
            from: Some("page".to_string()),
            ..Pagination::default()
        };
        runner.outputs.insert(
            "page".to_string(),
            OutputValue::Json {
                value: json!({}),
                base_url: "https://example.com/start".to_string(),
                link: Some("<https://example.com/page/2>; rel=\"next\"".to_string()),
            },
        );
        let (_, next_link) = runner.finish_pagination(&link_base, &page_state, true, None, None);
        assert_eq!(
            next_link,
            Some(json!({ "v": 1, "data": { "url": "https://example.com/page/2" } }))
        );
    }

    #[test]
    fn trace_previews_are_bounded_and_do_not_include_request_metadata() {
        let huge = json!({
            "items": (0..500)
                .map(|index| json!({
                    "id": index,
                    "title": "x".repeat(400),
                    "nested": { "value": "y".repeat(400) }
                }))
                .collect::<Vec<_>>(),
            "headers": { "authorization": "secret" }
        });
        let preview = bounded_preview(&huge);
        let serialized = serde_json::to_string(&preview).expect("preview");
        assert!(serialized.len() <= 16 * 1024 + 1024);
        assert_eq!(preview["items"].as_array().map(Vec::len), Some(8));
        // The preview is output data, never the request context.
        assert!(!serialized.contains("credential_id"));
        assert!(!serialized.contains("X-Orqella-Module-Token"));
    }

    #[test]
    fn compares_high_water_values_and_dates() {
        assert_eq!(
            compare_values(&json!(10), &json!(9), Compare::Number),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_values(&json!("2026-12-10"), &json!("2026-12-09"), Compare::Date),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_values(&json!("b"), &json!("a"), Compare::Auto),
            Some(Ordering::Greater)
        );
        assert!(is_zero_value(&json!(0)));
        assert!(!is_zero_value(&json!(1)));
        assert_eq!(
            parse_date_only("2026-12-10"),
            NaiveDate::from_ymd_opt(2026, 12, 10)
        );
    }
}
