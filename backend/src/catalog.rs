use serde::Serialize;
use serde_json::Value;

use crate::pipeline::templates;

/// UI-compatible source schema derived entirely from pipeline templates.
/// The old hand-maintained source-kind catalog has been removed.
#[derive(Debug, Clone, Serialize)]
pub struct SourceKindMeta {
    pub kind: &'static str,
    pub family: &'static str,
    pub connector: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub auth: &'static str,
    pub available: bool,
    pub supports_backfill: bool,
    pub phase: u8,
    pub default_interval_seconds: u64,
    pub min_interval_seconds: u64,
    pub docs: &'static str,
    pub fields: Vec<SourceField>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceField {
    pub key: &'static str,
    pub label: &'static str,
    #[serde(rename = "type")]
    pub field_type: &'static str,
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<FieldOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FieldOption {
    pub value: &'static str,
    pub label: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourcePreset {
    pub label: &'static str,
    pub name: &'static str,
    pub config: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourcePresetGroup {
    pub kind: &'static str,
    pub presets: Vec<SourcePreset>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceExample {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub kind: &'static str,
    pub name: &'static str,
    pub labels: Vec<&'static str>,
    pub config: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_seconds: Option<u64>,
}

pub fn source_kinds() -> Vec<SourceKindMeta> {
    templates::templates()
        .into_iter()
        .map(|template| SourceKindMeta {
            kind: template.id,
            family: template.family,
            connector: "pipeline",
            label: template.label,
            description: template.description,
            auth: "none",
            available: true,
            supports_backfill: template.supports_backfill,
            phase: 1,
            default_interval_seconds: template.default_interval_seconds,
            min_interval_seconds: template.min_interval_seconds,
            docs: "",
            fields: template.fields,
        })
        .collect()
}

pub fn presets() -> Vec<SourcePresetGroup> {
    Vec::new()
}

pub fn examples() -> Vec<SourceExample> {
    Vec::new()
}

pub fn source_supports_backfill(kind: &str, config: &Value) -> bool {
    if kind == "pipeline" {
        return templates::pipeline_from_config(config)
            .is_some_and(|pipeline| pipeline.supports_backfill());
    }
    templates::template(kind).is_some_and(|template| template.supports_backfill)
}
