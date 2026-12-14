use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A source row as stored. The config and cursor are JSON documents whose
/// shape is owned by the adapter named by `kind`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SourceRow {
    pub id: String,
    pub kind: String,
    pub template: Option<String>,
    pub content_mode: String,
    pub name: String,
    pub config_json: String,
    pub labels_json: String,
    pub enabled: i64,
    pub hidden: i64,
    pub folder_id: Option<String>,
    pub interval_seconds: i64,
    pub retention_days: Option<i64>,
    pub next_fetch_at: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub cursor_json: Option<String>,
    pub backfill_cursor_json: Option<String>,
    pub last_fetch_at: Option<String>,
    pub last_success_at: Option<String>,
    pub last_error: Option<String>,
    pub last_error_kind: Option<String>,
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

    pub fn backfill_cursor(&self) -> Option<Value> {
        self.backfill_cursor_json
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
    /// A content warning/spoiler label that should gate the body in the reader.
    pub content_warning: Option<String>,
    /// Source-known sensitive/NSFW media. The UI blurs the thumbnail without
    /// adding a textual warning.
    pub sensitive_media: bool,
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
    /// The full or larger image used in the reader.
    pub url: String,
    /// Optional smaller preview used for list thumbnails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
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
    pub content_warning: Option<String>,
    pub sensitive_media: bool,
    pub has_reader_content: bool,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counts: Option<Counts>,
    pub generated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceView {
    pub id: String,
    pub kind: String,
    pub template: Option<String>,
    pub content_mode: String,
    pub supports_backfill: bool,
    pub name: String,
    pub config: Value,
    pub labels: Vec<String>,
    pub enabled: bool,
    pub hidden: bool,
    pub folder_id: Option<String>,
    pub interval_seconds: i64,
    pub retention_days: Option<i64>,
    pub next_fetch_at: Option<String>,
    pub last_fetch_at: Option<String>,
    pub last_success_at: Option<String>,
    pub last_error: Option<String>,
    pub last_error_kind: Option<String>,
    pub needs_attention: bool,
    pub consecutive_failures: i64,
    pub item_count: i64,
    pub unread_count: i64,
    pub created_at: String,
}

/// A channel is a saved view over the item store. `filter` contains the
/// content rules; source membership lives in `channel_sources`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelFilter {
    #[serde(default)]
    pub labels: Vec<String>,
    /// Source folder ids. A channel matches sources in any selected folder or
    /// one of its descendants.
    #[serde(default)]
    pub folder_ids: Vec<String>,
    /// True when the channel was saved with an explicit source selection.
    /// This lets an emptied source list mean "no items" instead of "all
    /// enabled sources" after the selected sources are deleted.
    #[serde(default)]
    pub explicit_sources: bool,
    #[serde(default)]
    pub include_tags: Vec<String>,
    #[serde(default)]
    pub exclude_tags: Vec<String>,
    #[serde(default)]
    pub include_keywords: Vec<String>,
    #[serde(default)]
    pub exclude_keywords: Vec<String>,
    #[serde(default)]
    pub include_authors: Vec<String>,
    #[serde(default)]
    pub exclude_authors: Vec<String>,
    #[serde(default)]
    pub include_domains: Vec<String>,
    #[serde(default)]
    pub exclude_domains: Vec<String>,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub media_only: bool,
    #[serde(default)]
    pub max_age_hours: Option<u64>,
}

impl ChannelFilter {
    /// Trim, de-duplicate, and bound the free-form lists. Invalid domains and
    /// absurd max-age values are rejected so the query stays cheap and safe.
    pub fn sanitize(mut self) -> Result<Self, String> {
        self.labels = clean_channel_list(self.labels, 24, 80, false);
        self.folder_ids = clean_channel_list(self.folder_ids, 24, 80, false);
        self.include_tags = clean_channel_list(self.include_tags, 24, 80, false);
        self.exclude_tags = clean_channel_list(self.exclude_tags, 24, 80, false);
        self.include_keywords = clean_channel_list(self.include_keywords, 16, 80, false);
        self.exclude_keywords = clean_channel_list(self.exclude_keywords, 16, 80, false);
        self.include_authors = clean_channel_list(self.include_authors, 24, 120, false);
        self.exclude_authors = clean_channel_list(self.exclude_authors, 24, 120, false);
        self.languages = clean_channel_list(self.languages, 12, 16, true);
        self.include_domains = clean_domains(self.include_domains)?;
        self.exclude_domains = clean_domains(self.exclude_domains)?;
        if let Some(hours) = self.max_age_hours
            && !(1..=24 * 365).contains(&hours)
        {
            return Err("max age must be between 1 and 8760 hours".to_string());
        }
        Ok(self)
    }
}

/// A named filter preset within a channel. Item rules are ANDed with the
/// channel's base filter; source-label of the channel's base labels. It cannot
/// change source membership.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelViewFilter {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub source_labels: Vec<String>,
    #[serde(default)]
    pub exclude_source_labels: Vec<String>,
    /// Source folder ids required by this view. Like the base channel folder
    /// rule, selecting a folder includes its descendants.
    #[serde(default)]
    pub folder_ids: Vec<String>,
    #[serde(default)]
    pub include_tags: Vec<String>,
    #[serde(default)]
    pub exclude_tags: Vec<String>,
    #[serde(default)]
    pub include_keywords: Vec<String>,
    #[serde(default)]
    pub exclude_keywords: Vec<String>,
    #[serde(default)]
    pub include_authors: Vec<String>,
    #[serde(default)]
    pub exclude_authors: Vec<String>,
    #[serde(default)]
    pub include_domains: Vec<String>,
    #[serde(default)]
    pub exclude_domains: Vec<String>,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub media_only: bool,
    #[serde(default)]
    pub max_age_hours: Option<u64>,
}

impl ChannelViewFilter {
    pub fn sanitize(mut self) -> Result<Self, String> {
        self.name = self.name.trim().chars().take(40).collect();
        if self.name.is_empty() {
            return Err("view filter name is required".to_string());
        }
        self.source_labels = clean_channel_list(self.source_labels, 12, 80, true);
        self.exclude_source_labels = clean_channel_list(self.exclude_source_labels, 12, 80, true);
        self.folder_ids = clean_channel_list(self.folder_ids, 24, 80, false);
        self.include_tags = clean_channel_list(self.include_tags, 24, 80, false);
        self.exclude_tags = clean_channel_list(self.exclude_tags, 24, 80, false);
        self.include_keywords = clean_channel_list(self.include_keywords, 16, 80, false);
        self.exclude_keywords = clean_channel_list(self.exclude_keywords, 16, 80, false);
        self.include_authors = clean_channel_list(self.include_authors, 24, 120, false);
        self.exclude_authors = clean_channel_list(self.exclude_authors, 24, 120, false);
        self.include_domains = clean_domains(self.include_domains)?;
        self.exclude_domains = clean_domains(self.exclude_domains)?;
        self.languages = clean_channel_list(self.languages, 12, 16, true);
        if let Some(hours) = self.max_age_hours
            && !(1..=24 * 365).contains(&hours)
        {
            return Err("view filter max age must be between 1 and 8760 hours".to_string());
        }
        Ok(self)
    }

    /// Add this preset's item-level rules to a channel filter. Source-label
    /// and source-folder constraints are applied separately so they remain
    /// ANDed with the base channel rules rather than joining an OR list.
    pub fn merge_into(&self, base: &mut ChannelFilter) {
        base.include_tags.extend(self.include_tags.iter().cloned());
        base.exclude_tags.extend(self.exclude_tags.iter().cloned());
        base.include_keywords
            .extend(self.include_keywords.iter().cloned());
        base.exclude_keywords
            .extend(self.exclude_keywords.iter().cloned());
        base.include_authors
            .extend(self.include_authors.iter().cloned());
        base.exclude_authors
            .extend(self.exclude_authors.iter().cloned());
        base.include_domains
            .extend(self.include_domains.iter().cloned());
        base.exclude_domains
            .extend(self.exclude_domains.iter().cloned());
        base.languages.extend(self.languages.iter().cloned());
        base.media_only |= self.media_only;
        base.max_age_hours = match (base.max_age_hours, self.max_age_hours) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (left, right) => left.or(right),
        };
    }
}

fn clean_channel_list(
    values: Vec<String>,
    max_items: usize,
    max_len: usize,
    lowercase: bool,
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let value = value.chars().take(max_len).collect::<String>();
        let key = value.to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        out.push(if lowercase {
            value.to_lowercase()
        } else {
            value
        });
        if out.len() >= max_items {
            break;
        }
    }
    out
}

fn clean_domains(values: Vec<String>) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        let mut domain = value.trim().trim_end_matches('/').to_lowercase();
        for prefix in ["https://", "http://"] {
            if let Some(rest) = domain.strip_prefix(prefix) {
                domain = rest.to_string();
                break;
            }
        }
        if let Some(rest) = domain.strip_prefix("www.") {
            domain = rest.to_string();
        }
        if domain.is_empty()
            || domain.starts_with('.')
            || domain.ends_with('.')
            || !domain
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-'))
        {
            return Err(format!("`{value}` is not a valid domain"));
        }
        if seen.insert(domain.clone()) {
            out.push(domain);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ChannelRow {
    pub id: String,
    pub name: String,
    pub filter_json: String,
    pub sort: String,
    pub position: i64,
    pub enabled: i64,
    pub hidden: i64,
    pub views_json: String,
    pub created_at: String,
    pub updated_at: String,
}

impl ChannelRow {
    pub fn filter(&self) -> ChannelFilter {
        serde_json::from_str(&self.filter_json).unwrap_or_default()
    }

    pub fn enabled(&self) -> bool {
        self.enabled != 0
    }

    pub fn hidden(&self) -> bool {
        self.hidden != 0
    }

    pub fn views(&self) -> Vec<ChannelViewFilter> {
        serde_json::from_str(&self.views_json).unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct FolderRow {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub position: i64,
    pub hidden: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl FolderRow {
    pub fn hidden(&self) -> bool {
        self.hidden != 0
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ChannelView {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    pub filter: Option<ChannelFilter>,
    pub sort: String,
    pub position: i64,
    pub enabled: bool,
    pub hidden: bool,
    pub views: Vec<ChannelViewFilter>,
    pub source_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_count: Option<i64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}
