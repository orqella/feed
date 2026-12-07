use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A source row as stored. The config and cursor are JSON documents whose
/// shape is owned by the adapter named by `kind`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SourceRow {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub config_json: String,
    pub labels_json: String,
    pub enabled: i64,
    pub interval_seconds: i64,
    pub next_fetch_at: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub cursor_json: Option<String>,
    pub last_fetch_at: Option<String>,
    pub last_success_at: Option<String>,
    pub last_error: Option<String>,
    pub consecutive_failures: i64,
    pub created_at: String,
}

impl SourceRow {
    pub fn config(&self) -> Value {
        serde_json::from_str(&self.config_json).unwrap_or(Value::Null)
    }

    pub fn cursor(&self) -> Option<Value> {
        self.cursor_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
    }

    pub fn labels(&self) -> Vec<String> {
        serde_json::from_str(&self.labels_json).unwrap_or_default()
    }

    pub fn enabled(&self) -> bool {
        self.enabled != 0
    }
}

#[derive(Debug, Clone)]
pub struct NormalizedItem {
    pub external_id: String,
    pub url: Option<String>,
    /// Optional canonical URL used only for cross-source grouping. The item
    /// still keeps `url` as its display/open target.
    pub dedupe_url: Option<String>,
    pub title: String,
    pub author: Option<String>,
    pub author_url: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub summary_html: Option<String>,
    pub content_html: Option<String>,
    pub content_text: Option<String>,
    pub language: Option<String>,
    pub tags: Vec<String>,
    pub media: Vec<Media>,
    pub score: Option<f64>,
    pub comments_count: Option<i64>,
    pub raw_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Media {
    pub url: String,
    #[serde(default = "default_media_kind")]
    pub kind: String,
    pub alt: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

fn default_media_kind() -> String {
    "image".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ItemStateView {
    pub read: bool,
    pub saved: bool,
    pub hidden: bool,
    pub seen_count: i64,
    pub dwell_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemSummary {
    pub id: String,
    pub source_id: String,
    pub source_kind: String,
    pub source_name: String,
    pub title: String,
    pub url: Option<String>,
    pub author: Option<String>,
    pub published_at: Option<String>,
    pub fetched_at: String,
    pub snippet: String,
    pub thumbnail: Option<String>,
    pub tags: Vec<String>,
    pub score: Option<f64>,
    pub comments: Option<i64>,
    pub state: ItemStateView,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemDetail {
    #[serde(flatten)]
    pub summary: ItemSummary,
    pub content_html: Option<String>,
    pub content_text: Option<String>,
    pub media: Vec<Media>,
    pub also_on: Vec<AlsoOn>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AlsoOn {
    pub id: String,
    pub source_name: String,
    pub title: String,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Counts {
    pub unread: i64,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemListResponse {
    pub items: Vec<ItemSummary>,
    pub next_cursor: Option<String>,
    pub counts: Counts,
    pub generated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceView {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub config: Value,
    pub labels: Vec<String>,
    pub enabled: bool,
    pub interval_seconds: i64,
    pub next_fetch_at: Option<String>,
    pub last_fetch_at: Option<String>,
    pub last_success_at: Option<String>,
    pub last_error: Option<String>,
    pub consecutive_failures: i64,
    pub item_count: i64,
    pub unread_count: i64,
    pub created_at: String,
}
