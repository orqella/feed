use chrono::NaiveDate;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    PipelineError,
    filter::{self, Condition, FilterMode},
    mapping::Mapping,
    path,
    template::Template,
};

pub const SCHEMA_VERSION: u32 = 1;

const MAX_STEPS: usize = 64;
const MAX_REQUESTS: usize = 512;
const MAX_ITEMS: usize = 10_000;
const MAX_FANOUT: usize = 500;
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;
const MAX_DURATION_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pipeline {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub pagination: Pagination,
    #[serde(default)]
    pub backfill: Pagination,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub output: Output,
}

impl Default for Pipeline {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            steps: Vec::new(),
            pagination: Pagination::default(),
            backfill: Pagination::default(),
            limits: Limits::default(),
            output: Output::default(),
        }
    }
}

impl Pipeline {
    pub fn validate(&self) -> Result<(), PipelineError> {
        if self.version != SCHEMA_VERSION {
            return Err(PipelineError::Invalid(format!(
                "unsupported pipeline version {}; expected {SCHEMA_VERSION}",
                self.version
            )));
        }
        if self.steps.is_empty() {
            return Err(PipelineError::Invalid(
                "pipeline needs at least one step".to_string(),
            ));
        }
        self.limits.validate()?;
        if self.steps.len() > self.limits.max_steps {
            return Err(PipelineError::Invalid(format!(
                "pipeline has {} steps; limit is {}",
                self.steps.len(),
                self.limits.max_steps
            )));
        }

        let mut seen = Vec::new();
        let mut expand_lineage = Vec::new();
        for step in &self.steps {
            let id = step.id();
            validate_step_id(id)?;
            if seen.iter().any(|existing| existing == id) {
                return Err(PipelineError::Invalid(format!("duplicate step id `{id}`")));
            }
            if let Step::Expand(expand) = step
                && expand_lineage
                    .iter()
                    .any(|existing| existing == &expand.from)
            {
                return Err(PipelineError::Invalid(
                    "nested expand steps are not supported".to_string(),
                ));
            }
            step.validate(&seen)?;
            if matches!(step, Step::Expand(_))
                || step_primary_from(step)
                    .is_some_and(|from| expand_lineage.iter().any(|existing| existing == from))
            {
                expand_lineage.push(id.to_string());
            }
            seen.push(id.to_string());
        }
        if !self.final_step_is_valid() {
            return Err(PipelineError::Invalid(
                "pipeline must end in map, feed, fallback, or sample".to_string(),
            ));
        }

        self.pagination.validate(&seen)?;
        self.backfill.validate(&seen)?;
        Ok(())
    }

    pub fn supports_backfill(&self) -> bool {
        self.backfill.kind != PaginationKind::None
    }

    pub fn final_step_is_valid(&self) -> bool {
        matches!(
            self.steps.last(),
            Some(Step::Map(_) | Step::Feed(_) | Step::Fallback(_) | Step::Sample(_))
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // schema values are small and short-lived
pub enum Step {
    Http(HttpStep),
    Feed(FeedStep),
    Expand(ExpandStep),
    Resolve(ResolveStep),
    Transform(TransformStep),
    Filter(FilterStep),
    Map(MapStep),
    Fallback(FallbackStep),
    Sample(SampleStep),
}

impl Step {
    pub fn id(&self) -> &str {
        match self {
            Step::Http(step) => &step.id,
            Step::Feed(step) => &step.id,
            Step::Expand(step) => &step.id,
            Step::Resolve(step) => &step.id,
            Step::Transform(step) => &step.id,
            Step::Filter(step) => &step.id,
            Step::Map(step) => &step.id,
            Step::Fallback(step) => &step.id,
            Step::Sample(step) => &step.id,
        }
    }

    fn validate(&self, seen: &[String]) -> Result<(), PipelineError> {
        match self {
            Step::Http(step) => step.validate(),
            Step::Feed(step) => step.validate(),
            Step::Expand(step) => step.validate(seen),
            Step::Resolve(step) => step.validate(seen),
            Step::Transform(step) => step.validate(seen),
            Step::Filter(step) => step.validate(seen),
            Step::Map(step) => step.validate(seen),
            Step::Fallback(step) => step.validate(seen),
            Step::Sample(step) => step.validate(seen),
        }
    }
}

fn step_primary_from(step: &Step) -> Option<&str> {
    match step {
        Step::Expand(step) => Some(&step.from),
        Step::Resolve(step) => Some(&step.from),
        Step::Transform(step) => Some(&step.from),
        Step::Filter(step) => Some(&step.from),
        Step::Map(step) => Some(&step.from),
        Step::Http(_) | Step::Feed(_) | Step::Fallback(_) | Step::Sample(_) => None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpStep {
    pub id: String,
    #[serde(default)]
    pub method: HttpMethod,
    pub url: String,
    #[serde(default)]
    pub query: Value,
    #[serde(default)]
    pub body: Option<Value>,
    #[serde(default)]
    pub auth: Option<Auth>,
    #[serde(default)]
    pub parse: ParseMode,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

impl HttpStep {
    fn validate(&self) -> Result<(), PipelineError> {
        require_text("http.url", &self.url)?;
        validate_templates(&Value::String(self.url.clone()))?;
        validate_templates(&self.query)?;
        if let Some(body) = &self.body {
            validate_templates(body)?;
        }
        if let Some(auth) = &self.auth {
            auth.validate()?;
        }
        if self.max_bytes.is_some_and(|bytes| bytes == 0) {
            return Err(PipelineError::Invalid(
                "http.max_bytes must be positive".to_string(),
            ));
        }
        if self.method == HttpMethod::Post && self.body.is_none() {
            return Err(PipelineError::Invalid("http POST needs a body".to_string()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedStep {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub static_tags: Vec<String>,
    #[serde(default)]
    pub default_language: Option<String>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

impl FeedStep {
    fn validate(&self) -> Result<(), PipelineError> {
        require_text("feed.url", &self.url)?;
        validate_templates(&Value::String(self.url.clone()))?;
        if self.max_bytes.is_some_and(|bytes| bytes == 0) {
            return Err(PipelineError::Invalid(
                "feed.max_bytes must be positive".to_string(),
            ));
        }
        if self.static_tags.len() > 20 {
            return Err(PipelineError::Invalid(
                "feed.static_tags may contain at most 20 tags".to_string(),
            ));
        }
        if self.static_tags.iter().any(|tag| tag.trim().is_empty()) {
            return Err(PipelineError::Invalid(
                "feed.static_tags must not contain empty tags".to_string(),
            ));
        }
        if let Some(language) = self.default_language.as_deref() {
            require_text("feed.default_language", language)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpandStep {
    pub id: String,
    pub from: String,
    pub url: String,
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    #[serde(default)]
    pub max_items: Option<usize>,
    #[serde(default = "default_true")]
    pub skip_nulls: bool,
}

impl ExpandStep {
    fn validate(&self, seen: &[String]) -> Result<(), PipelineError> {
        validate_reference("expand.from", &self.from, seen)?;
        require_text("expand.url", &self.url)?;
        validate_templates(&Value::String(self.url.clone()))?;
        if self.concurrency == 0 || self.concurrency > 16 {
            return Err(PipelineError::Invalid(
                "expand.concurrency must be between 1 and 16".to_string(),
            ));
        }
        if self.max_items.is_some_and(|items| items == 0) {
            return Err(PipelineError::Invalid(
                "expand.max_items must be positive".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveStep {
    pub id: String,
    pub from: String,
    pub fetch: String,
    pub extract: Extract,
    #[serde(default)]
    pub auth: Option<Auth>,
    #[serde(default)]
    pub parse: ParseMode,
    #[serde(default)]
    pub transform: Option<String>,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub first: bool,
}

impl ResolveStep {
    fn validate(&self, seen: &[String]) -> Result<(), PipelineError> {
        validate_reference("resolve.from", &self.from, seen)?;
        require_text("resolve.fetch", &self.fetch)?;
        validate_templates(&Value::String(self.fetch.clone()))?;
        if let Some(auth) = &self.auth {
            auth.validate()?;
        }
        if let Some(transform) = &self.transform {
            require_text("resolve.transform", transform)?;
            if !super::transform::is_known(transform) {
                return Err(PipelineError::Invalid(format!(
                    "unknown resolve transform `{transform}`"
                )));
            }
        }
        self.extract.validate()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Extract {
    Json {
        path: String,
    },
    Regex {
        pattern: String,
        #[serde(default)]
        group: Option<usize>,
    },
    UrlPart {
        part: String,
    },
}

impl Extract {
    fn validate(&self) -> Result<(), PipelineError> {
        match self {
            Extract::Json { path } => require_text("resolve.extract.path", path),
            Extract::Regex { pattern, group } => {
                require_text("resolve.extract.pattern", pattern)?;
                Regex::new(pattern).map_err(|error| {
                    PipelineError::Invalid(format!("invalid resolve regex: {error}"))
                })?;
                if group.is_some_and(|group| group > 9) {
                    return Err(PipelineError::Invalid(
                        "resolve.extract.group must be 0..=9".to_string(),
                    ));
                }
                Ok(())
            }
            Extract::UrlPart { part } => {
                if !matches!(part.as_str(), "host" | "path" | "query" | "fragment") {
                    return Err(PipelineError::Invalid(
                        "resolve.extract.part must be host, path, query, or fragment".to_string(),
                    ));
                }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransformStep {
    pub id: String,
    pub from: String,
    pub transform: String,
    #[serde(default)]
    pub params: Value,
}

impl TransformStep {
    fn validate(&self, seen: &[String]) -> Result<(), PipelineError> {
        validate_reference("transform.from", &self.from, seen)?;
        require_text("transform.transform", &self.transform)?;
        if !super::transform::is_known(&self.transform) {
            return Err(PipelineError::Invalid(format!(
                "unknown transform `{}`",
                self.transform
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterStep {
    pub id: String,
    pub from: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(rename = "where")]
    pub conditions: Vec<Condition>,
    #[serde(default)]
    pub mode: FilterMode,
}

impl FilterStep {
    fn validate(&self, seen: &[String]) -> Result<(), PipelineError> {
        validate_reference("filter.from", &self.from, seen)?;
        if let Some(path) = self.path.as_deref() {
            require_text("filter.path", path)?;
        }
        filter::validate_conditions(&self.conditions, self.mode)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapStep {
    pub id: String,
    pub from: String,
    pub mapping: Mapping,
}

impl MapStep {
    fn validate(&self, seen: &[String]) -> Result<(), PipelineError> {
        validate_reference("map.from", &self.from, seen)?;
        for template in [
            &self.mapping.title_template,
            &self.mapping.url_template,
            &self.mapping.url_fallback_template,
            &self.mapping.author_url_template,
            &self.mapping.dedupe_url_template,
            &self.mapping.id_template,
        ]
        .into_iter()
        .flatten()
        {
            Template::parse(template).map_err(|error| {
                PipelineError::Template(format!("mapping template `{template}`: {error}"))
            })?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FallbackStep {
    pub id: String,
    #[serde(default)]
    pub branches: Vec<Branch>,
    #[serde(default = "default_fallback_triggers")]
    pub on: Vec<FallbackTrigger>,
}

impl FallbackStep {
    fn validate(&self, seen: &[String]) -> Result<(), PipelineError> {
        if self.branches.is_empty() {
            return Err(PipelineError::Invalid(
                "fallback needs at least one branch".to_string(),
            ));
        }
        if self.on.is_empty() {
            return Err(PipelineError::Invalid(
                "fallback needs at least one trigger".to_string(),
            ));
        }
        for branch in &self.branches {
            if branch.steps.is_empty() {
                return Err(PipelineError::Invalid(
                    "fallback branch needs at least one step".to_string(),
                ));
            }
            if !matches!(
                branch.steps.last(),
                Some(Step::Map(_) | Step::Feed(_) | Step::Fallback(_) | Step::Sample(_))
            ) {
                return Err(PipelineError::Invalid(
                    "fallback branch must end in map, feed, fallback, or sample".to_string(),
                ));
            }
            let mut branch_seen = seen.to_vec();
            for step in &branch.steps {
                let id = step.id();
                validate_step_id(id)?;
                if branch_seen.iter().any(|existing| existing == id) {
                    return Err(PipelineError::Invalid(format!(
                        "duplicate step id `{id}` in fallback branch"
                    )));
                }
                step.validate(&branch_seen)?;
                branch_seen.push(id.to_string());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Branch {
    #[serde(default)]
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SampleStep {
    pub id: String,
    #[serde(default = "default_samples")]
    pub samples: usize,
    #[serde(default)]
    pub from: Vec<String>,
    #[serde(default)]
    pub seed: Option<u64>,
}

impl SampleStep {
    fn validate(&self, seen: &[String]) -> Result<(), PipelineError> {
        if self.samples == 0 || self.samples > 50 {
            return Err(PipelineError::Invalid(
                "sample.samples must be between 1 and 50".to_string(),
            ));
        }
        if self.from.is_empty() {
            return Err(PipelineError::Invalid(
                "sample.from must name at least one step".to_string(),
            ));
        }
        for from in &self.from {
            validate_reference("sample.from", from, seen)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Auth {
    /// Credential id, or a template that resolves to one. Empty uses the
    /// source-level `credential_id`.
    #[serde(default)]
    pub credential: Option<String>,
    /// Optional override. Empty uses the connection's saved injection rule.
    #[serde(default)]
    pub inject: Option<AuthInject>,
    /// Optional header or query name override.
    #[serde(default)]
    pub name: Option<String>,
    /// Legacy provider hint from the pre-generic pipeline format. New
    /// pipelines leave this unset and reference a credential id instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

impl Auth {
    fn validate(&self) -> Result<(), PipelineError> {
        if let Some(credential) = self.credential.as_deref() {
            require_text("auth.credential", credential)?;
        }
        if let Some(name) = self.name.as_deref() {
            require_text("auth.name", name)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthInject {
    #[default]
    Bearer,
    Header,
    Query,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpMethod {
    #[default]
    #[serde(alias = "GET")]
    Get,
    #[serde(alias = "POST")]
    Post,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseMode {
    #[default]
    Json,
    Text,
    Html,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackTrigger {
    #[default]
    HttpError,
    ParseError,
    Empty,
    AnyError,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentMode {
    #[default]
    Article,
    Media,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Output {
    #[serde(default)]
    pub content_mode: ContentMode,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            content_mode: ContentMode::Article,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    pub max_steps: usize,
    pub max_requests: usize,
    pub max_items: usize,
    pub max_fanout: usize,
    pub max_response_bytes: usize,
    pub max_total_bytes: usize,
    pub max_duration_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_steps: 12,
            max_requests: 80,
            max_items: 200,
            max_fanout: 40,
            max_response_bytes: 10 * 1024 * 1024,
            max_total_bytes: 32 * 1024 * 1024,
            max_duration_ms: 90_000,
        }
    }
}

impl Limits {
    pub fn validate(&self) -> Result<(), PipelineError> {
        validate_limit("max_steps", self.max_steps, MAX_STEPS)?;
        validate_limit("max_requests", self.max_requests, MAX_REQUESTS)?;
        validate_limit("max_items", self.max_items, MAX_ITEMS)?;
        validate_limit("max_fanout", self.max_fanout, MAX_FANOUT)?;
        validate_limit(
            "max_response_bytes",
            self.max_response_bytes,
            MAX_RESPONSE_BYTES,
        )?;
        validate_limit("max_total_bytes", self.max_total_bytes, MAX_TOTAL_BYTES)?;
        if self.max_duration_ms == 0 || self.max_duration_ms > MAX_DURATION_MS {
            return Err(PipelineError::Invalid(format!(
                "limits.max_duration_ms must be between 1 and {MAX_DURATION_MS}"
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pagination {
    #[serde(default, rename = "type")]
    pub kind: PaginationKind,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub param: Option<String>,
    #[serde(default)]
    pub has_more: Option<String>,
    #[serde(default)]
    pub start: Option<u64>,
    #[serde(default)]
    pub max_pages: Option<u64>,
    #[serde(default)]
    pub cursor_key: Option<String>,
    #[serde(default)]
    pub step_days: Option<i64>,
    #[serde(default)]
    pub min_date: Option<String>,
    #[serde(default)]
    pub direction: Option<Direction>,
    #[serde(default)]
    pub compare: Option<Compare>,
    #[serde(default)]
    pub update: Option<HighWaterUpdate>,
    #[serde(default)]
    pub rel: Option<String>,
}

impl Default for Pagination {
    fn default() -> Self {
        Self {
            kind: PaginationKind::None,
            from: None,
            path: None,
            cursor: None,
            param: None,
            has_more: None,
            start: None,
            max_pages: None,
            cursor_key: None,
            step_days: None,
            min_date: None,
            direction: None,
            compare: None,
            update: None,
            rel: None,
        }
    }
}

impl Pagination {
    fn validate(&self, seen: &[String]) -> Result<(), PipelineError> {
        if self.kind == PaginationKind::None {
            return Ok(());
        }
        validate_reference("pagination.from", self.from.as_deref().unwrap_or(""), seen)?;
        match self.kind {
            PaginationKind::None => {}
            PaginationKind::NextUrl => {
                require_optional_text("pagination.path", self.path.as_deref())?;
            }
            PaginationKind::Cursor => {
                require_optional_text("pagination.cursor", self.cursor.as_deref())?;
                require_optional_text("pagination.param", self.param.as_deref())?;
            }
            PaginationKind::Page => {
                require_optional_text("pagination.param", self.param.as_deref())?;
            }
            PaginationKind::Date => {
                require_optional_text("pagination.param", self.param.as_deref())?;
                require_optional_text("pagination.cursor_key", self.cursor_key.as_deref())?;
                if self.step_days == Some(0) {
                    return Err(PipelineError::Invalid(
                        "pagination.step_days must not be zero".to_string(),
                    ));
                }
                if let Some(min_date) = &self.min_date
                    && NaiveDate::parse_from_str(min_date, "%Y-%m-%d").is_err()
                {
                    return Err(PipelineError::Invalid(
                        "pagination.min_date must use YYYY-MM-DD".to_string(),
                    ));
                }
            }
            PaginationKind::LinkHeader => {}
            PaginationKind::HighWater => {
                require_optional_text("pagination.path", self.path.as_deref())?;
                require_optional_text("pagination.cursor_key", self.cursor_key.as_deref())?;
                require_optional_text("pagination.param", self.param.as_deref())?;
            }
        }
        if self.max_pages == Some(0) {
            return Err(PipelineError::Invalid(
                "pagination.max_pages must be positive".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaginationKind {
    #[default]
    None,
    NextUrl,
    Cursor,
    Page,
    Date,
    LinkHeader,
    HighWater,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compare {
    Auto,
    Number,
    String,
    Date,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HighWaterUpdate {
    Max,
    Min,
    Keep,
}

fn default_version() -> u32 {
    SCHEMA_VERSION
}

fn default_concurrency() -> usize {
    4
}

fn default_true() -> bool {
    true
}

fn default_samples() -> usize {
    2
}

fn default_fallback_triggers() -> Vec<FallbackTrigger> {
    vec![FallbackTrigger::HttpError, FallbackTrigger::Empty]
}

fn validate_templates(value: &Value) -> Result<(), PipelineError> {
    match value {
        Value::String(raw) => {
            Template::parse(raw).map_err(|error| {
                PipelineError::Template(format!("invalid template `{raw}`: {error}"))
            })?;
            Ok(())
        }
        Value::Array(items) => {
            for item in items {
                validate_templates(item)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            for value in map.values() {
                validate_templates(value)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn require_text(name: &str, value: &str) -> Result<(), PipelineError> {
    if value.trim().is_empty() {
        return Err(PipelineError::Invalid(format!("{name} must not be empty")));
    }
    Ok(())
}

fn require_optional_text(name: &str, value: Option<&str>) -> Result<(), PipelineError> {
    match value {
        Some(value) => require_text(name, value),
        None => Err(PipelineError::Invalid(format!("{name} is required"))),
    }
}

fn validate_step_id(id: &str) -> Result<(), PipelineError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
    {
        return Err(PipelineError::Invalid(format!(
            "step id `{id}` must be 1-64 lowercase letters, digits, `_`, or `-`"
        )));
    }
    Ok(())
}

fn validate_reference(name: &str, from: &str, seen: &[String]) -> Result<(), PipelineError> {
    require_text(name, from)?;
    let Some(first) = path::first_segment(from) else {
        return Err(PipelineError::Invalid(format!(
            "{name} must be a dotted reference"
        )));
    };
    if matches!(
        first,
        "config" | "cursor" | "backfill" | "params" | "steps" | "now" | "today"
    ) {
        return Ok(());
    }
    if seen.iter().any(|step| step == first) {
        return Ok(());
    }
    Err(PipelineError::Invalid(format!(
        "{name} references unknown or forward step `{first}`"
    )))
}

fn validate_limit(name: &str, value: usize, maximum: usize) -> Result<(), PipelineError> {
    if value == 0 || value > maximum {
        return Err(PipelineError::Invalid(format!(
            "limits.{name} must be between 1 and {maximum}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn http(id: &str) -> Step {
        Step::Http(HttpStep {
            id: id.to_string(),
            method: HttpMethod::Get,
            url: "https://example.com/data".to_string(),
            query: json!({}),
            body: None,
            auth: None,
            parse: ParseMode::Json,
            max_bytes: None,
        })
    }

    fn map(id: &str, from: &str) -> Step {
        Step::Map(MapStep {
            id: id.to_string(),
            from: from.to_string(),
            mapping: Mapping::default(),
        })
    }

    #[test]
    fn validates_a_minimal_pipeline() {
        let pipeline = Pipeline {
            steps: vec![http("page"), map("items", "page")],
            ..Pipeline::default()
        };
        pipeline.validate().expect("pipeline");
        assert!(pipeline.final_step_is_valid());
    }

    #[test]
    fn rejects_nested_expand_steps() {
        let expand = |id: &str, from: &str| {
            Step::Expand(ExpandStep {
                id: id.to_string(),
                from: from.to_string(),
                url: "https://example.com/item/{item}".to_string(),
                concurrency: 1,
                max_items: Some(2),
                skip_nulls: true,
            })
        };
        let direct = Pipeline {
            steps: vec![
                http("ids"),
                expand("a", "ids"),
                expand("b", "a"),
                map("items", "b"),
            ],
            ..Pipeline::default()
        };
        assert!(direct.validate().is_err());

        let indirect = Pipeline {
            steps: vec![
                http("ids"),
                expand("a", "ids"),
                Step::Filter(FilterStep {
                    id: "filtered".to_string(),
                    from: "a".to_string(),
                    path: None,
                    conditions: vec![Condition {
                        path: "type".to_string(),
                        op: filter::Operator::Exists,
                        value: Value::Null,
                        case_insensitive: false,
                    }],
                    mode: FilterMode::All,
                }),
                expand("b", "filtered"),
                map("items", "b"),
            ],
            ..Pipeline::default()
        };
        assert!(indirect.validate().is_err());
    }

    #[test]
    fn rejects_duplicate_and_forward_references() {
        let duplicate = Pipeline {
            steps: vec![http("page"), map("page", "page")],
            ..Pipeline::default()
        };
        assert!(duplicate.validate().is_err());

        let forward = Pipeline {
            steps: vec![map("items", "page"), http("page")],
            ..Pipeline::default()
        };
        assert!(forward.validate().is_err());
    }

    #[test]
    fn rejects_unknown_versions_and_bad_limits() {
        let bad_version = Pipeline {
            version: 2,
            ..Pipeline::default()
        };
        assert!(bad_version.validate().is_err());

        let bad_limits = Pipeline {
            steps: vec![http("page"), map("items", "page")],
            limits: Limits {
                max_steps: 1,
                ..Limits::default()
            },
            ..Pipeline::default()
        };
        assert!(bad_limits.validate().is_err());
    }

    #[test]
    fn deserializes_a_pipeline_document() {
        let raw = json!({
            "version": 1,
            "steps": [
                { "type": "http", "id": "page", "url": "https://example.com/api" },
                {
                    "type": "filter",
                    "id": "filtered",
                    "from": "page",
                    "where": [
                        { "path": "kind", "op": "in", "value": ["story", "job"] }
                    ]
                },
                {
                    "type": "map",
                    "id": "items",
                    "from": "filtered",
                    "mapping": { "id": "id", "title": "title", "url": "url" }
                }
            ],
            "pagination": {
                "type": "next_url",
                "from": "page",
                "path": "next"
            },
            "backfill": {
                "type": "date",
                "from": "page",
                "param": "date",
                "cursor_key": "date",
                "step_days": -1
            }
        });
        let pipeline: Pipeline = serde_json::from_value(raw).expect("deserialize");
        pipeline.validate().expect("validate");
        assert_eq!(pipeline.pagination.kind, PaginationKind::NextUrl);
        assert_eq!(pipeline.backfill.kind, PaginationKind::Date);
        assert!(pipeline.supports_backfill());
    }

    #[test]
    fn accepts_uppercase_http_methods() {
        let raw = json!({
            "version": 1,
            "steps": [
                { "type": "http", "id": "page", "method": "POST", "url": "https://example.com/api", "body": {} },
                { "type": "map", "id": "items", "from": "page", "mapping": {} }
            ]
        });
        let pipeline: Pipeline = serde_json::from_value(raw).expect("pipeline");
        assert!(matches!(
            pipeline.steps.first(),
            Some(Step::Http(HttpStep {
                method: HttpMethod::Post,
                ..
            }))
        ));
    }

    #[test]
    fn rejects_unmatched_template_braces() {
        let raw = json!({
            "version": 1,
            "steps": [
                {
                    "type": "http",
                    "id": "page",
                    "method": "POST",
                    "url": "https://example.com/api",
                    "body": { "query": "query { Page { id } }" }
                },
                { "type": "map", "id": "items", "from": "page", "mapping": {} }
            ]
        });
        let pipeline: Pipeline = serde_json::from_value(raw).expect("pipeline");
        assert!(pipeline.validate().is_err());
    }

    #[test]
    fn rejects_unknown_steps() {
        let raw = json!({
            "version": 1,
            "steps": [{ "type": "telepathy", "id": "items" }]
        });
        assert!(serde_json::from_value::<Pipeline>(raw).is_err());
    }

    #[test]
    fn validates_pagination_and_backfill() {
        let mut pipeline = Pipeline {
            steps: vec![
                Step::Filter(FilterStep {
                    id: "filtered".to_string(),
                    from: "page".to_string(),
                    path: None,
                    conditions: vec![Condition {
                        path: "id".to_string(),
                        op: filter::Operator::Exists,
                        value: Value::Null,
                        case_insensitive: false,
                    }],
                    mode: FilterMode::All,
                }),
                map("items", "filtered"),
            ],
            ..Pipeline::default()
        };
        pipeline.pagination = Pagination {
            kind: PaginationKind::Page,
            from: Some("page".to_string()),
            param: Some("page".to_string()),
            ..Pagination::default()
        };
        pipeline.backfill = Pagination {
            kind: PaginationKind::Page,
            from: Some("page".to_string()),
            param: Some("page".to_string()),
            start: Some(2),
            ..Pagination::default()
        };
        // `page` is not a step in this test, so pagination validation fails.
        assert!(pipeline.validate().is_err());
        pipeline.steps.insert(0, http("page"));
        pipeline.validate().expect("pipeline");
        assert!(pipeline.supports_backfill());

        pipeline.pagination = Pagination {
            kind: PaginationKind::Date,
            from: Some("page".to_string()),
            param: Some("date".to_string()),
            cursor_key: Some("date".to_string()),
            min_date: Some("12/31/2026".to_string()),
            ..Pagination::default()
        };
        assert!(pipeline.validate().is_err());
    }
}
