use std::collections::{HashMap, HashSet};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};
use uuid::Uuid;

use crate::{
    model::{
        AlsoOn, ChannelFilter, ChannelRow, Counts, FolderRow, ItemDetail, ItemListResponse,
        ItemStateView, ItemSummary, Media, SourceRow, SourceView,
    },
    normalize::{
        self, collapse_whitespace_preserving_paragraphs, html_to_text, now_rfc3339, snippet,
    },
};

const SOURCE_COLUMNS: &str = "id, kind, template, content_mode, name, config_json, labels_json, \
    enabled, hidden, folder_id, interval_seconds, retention_days, next_fetch_at, etag, \
    last_modified, cursor_json, backfill_cursor_json, last_fetch_at, last_success_at, last_error, \
    last_error_kind, consecutive_failures, created_at";

/// Mirrors the UI rule for deciding whether an item needs a reader pane.
/// YouTube and Twitch media is only a poster frame, so it does not count.
const HAS_READER_CONTENT_SQL: &str = "CASE WHEN trim(COALESCE(i.content_html, '')) <> '' \
    OR trim(COALESCE(i.content_text, '')) <> '' \
    OR trim(COALESCE(i.content_warning, '')) <> '' \
    OR i.sensitive_media <> 0 \
    OR (json_array_length(i.media_json) > 0 AND s.kind NOT IN ('youtube', 'twitch')) \
    THEN 1 ELSE 0 END";

pub fn new_id() -> String {
    Uuid::now_v7().to_string()
}

const BUMP_CONTENT_GENERATION: &str =
    "INSERT INTO meta (key, value) VALUES ('content_generation', '1')
     ON CONFLICT(key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT)";

async fn bump_content_generation_tx(tx: &mut sqlx::Transaction<'_, Sqlite>) -> sqlx::Result<()> {
    sqlx::query(BUMP_CONTENT_GENERATION)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn auto_refresh_enabled(pool: &SqlitePool) -> sqlx::Result<bool> {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM meta WHERE key = 'auto_refresh_enabled'")
            .fetch_optional(pool)
            .await?;
    Ok(value.as_deref() != Some("0"))
}

pub async fn set_auto_refresh(pool: &SqlitePool, enabled: bool) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO meta (key, value) VALUES ('auto_refresh_enabled', ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(if enabled { "1" } else { "0" })
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn content_generation(pool: &SqlitePool) -> sqlx::Result<i64> {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM meta WHERE key = 'content_generation'")
            .fetch_optional(pool)
            .await?;
    Ok(value.and_then(|value| value.parse().ok()).unwrap_or(0))
}

const BUMP_RANK_GENERATION: &str = "INSERT INTO meta (key, value) VALUES ('rank_generation', '1')
     ON CONFLICT(key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT)";

/// Separate from `content_generation` so impressions update ranking without
/// throwing away cached unread/saved counts.
pub async fn rank_generation(pool: &SqlitePool) -> sqlx::Result<i64> {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM meta WHERE key = 'rank_generation'")
            .fetch_optional(pool)
            .await?;
    Ok(value.and_then(|value| value.parse().ok()).unwrap_or(0))
}

pub async fn list_sources(pool: &SqlitePool) -> sqlx::Result<Vec<SourceRow>> {
    let sql = format!("SELECT {SOURCE_COLUMNS} FROM sources ORDER BY lower(name), created_at");
    sqlx::query_as::<_, SourceRow>(sqlx::AssertSqlSafe(sql))
        .fetch_all(pool)
        .await
}

pub async fn get_source(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<SourceRow>> {
    let sql = format!("SELECT {SOURCE_COLUMNS} FROM sources WHERE id = ?");
    sqlx::query_as::<_, SourceRow>(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn source_views(pool: &SqlitePool) -> sqlx::Result<Vec<SourceView>> {
    let sources = list_sources(pool).await?;
    let counts = source_counts(pool).await?;
    Ok(sources
        .into_iter()
        .map(|source| {
            let id = source.id.clone();
            make_source_view(source, counts.get(&id).copied().unwrap_or((0, 0)))
        })
        .collect())
}

pub async fn source_view(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<SourceView>> {
    let Some(source) = get_source(pool, id).await? else {
        return Ok(None);
    };
    let counts = source_counts(pool).await?;
    Ok(Some(make_source_view(
        source,
        counts.get(id).copied().unwrap_or((0, 0)),
    )))
}

async fn source_counts(pool: &SqlitePool) -> sqlx::Result<HashMap<String, (i64, i64)>> {
    let rows = sqlx::query(
        "SELECT s.id,
                COUNT(i.id) AS item_count,
                COALESCE(SUM(CASE WHEN i.id IS NOT NULL AND st.read_at IS NULL AND st.hidden_at IS NULL THEN 1 ELSE 0 END), 0) AS unread_count
         FROM sources s
         LEFT JOIN items i ON i.source_id = s.id
         LEFT JOIN item_state st ON st.item_id = i.id
         GROUP BY s.id",
    )
    .fetch_all(pool)
    .await?;

    let mut counts = HashMap::new();
    for row in rows {
        let id: String = row.try_get("id")?;
        let item_count: i64 = row.try_get("item_count")?;
        let unread_count: i64 = row.try_get("unread_count")?;
        counts.insert(id, (item_count, unread_count));
    }
    Ok(counts)
}

fn source_needs_attention(
    last_error: Option<&str>,
    last_error_kind: Option<&str>,
    consecutive_failures: i64,
) -> bool {
    if last_error.is_none() {
        return false;
    }
    matches!(last_error_kind, Some("auth" | "invalid_config")) || consecutive_failures >= 2
}

fn make_source_view(source: SourceRow, counts: (i64, i64)) -> SourceView {
    let config = source.config();
    let labels = source.labels();
    let enabled = source.enabled();
    let needs_attention = source_needs_attention(
        source.last_error.as_deref(),
        source.last_error_kind.as_deref(),
        source.consecutive_failures,
    );
    SourceView {
        id: source.id,
        kind: source.kind.clone(),
        template: source.template,
        content_mode: source.content_mode,
        supports_backfill: crate::pipeline::templates::pipeline_from_config(&config)
            .is_some_and(|pipeline| pipeline.supports_backfill()),
        name: source.name,
        config,
        labels,
        enabled,
        hidden: source.hidden != 0,
        folder_id: source.folder_id,
        interval_seconds: source.interval_seconds,
        retention_days: source.retention_days,
        next_fetch_at: source.next_fetch_at,
        last_fetch_at: source.last_fetch_at,
        last_success_at: source.last_success_at,
        last_error: source.last_error,
        last_error_kind: source.last_error_kind,
        needs_attention,
        consecutive_failures: source.consecutive_failures,
        item_count: counts.0,
        unread_count: counts.1,
        created_at: source.created_at,
    }
}

pub const SOURCE_RETENTION_MAX_DAYS: i64 = 3650;

pub struct NewSource {
    pub kind: String,
    pub name: String,
    pub config: Value,
    pub labels: Vec<String>,
    pub enabled: bool,
    pub hidden: bool,
    pub folder_id: Option<String>,
    pub interval_seconds: i64,
    pub retention_days: Option<i64>,
}

pub async fn create_source(pool: &SqlitePool, source: NewSource) -> sqlx::Result<SourceRow> {
    let now = now_rfc3339();
    let id = new_id();
    let (template, content_mode) = crate::pipeline::source_metadata(&source.config);
    let config_json = serde_json::to_string(&source.config).unwrap_or_else(|_| "{}".to_string());
    let labels_json = serde_json::to_string(&source.labels).unwrap_or_else(|_| "[]".to_string());
    sqlx::query(
        "INSERT INTO sources
         (id, kind, template, content_mode, name, config_json, labels_json, enabled, hidden,
          folder_id, interval_seconds, retention_days, next_fetch_at, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&source.kind)
    .bind(template)
    .bind(content_mode)
    .bind(&source.name)
    .bind(config_json)
    .bind(labels_json)
    .bind(if source.enabled { 1i64 } else { 0i64 })
    .bind(if source.hidden { 1i64 } else { 0i64 })
    .bind(&source.folder_id)
    .bind(source.interval_seconds)
    .bind(source.retention_days)
    .bind(&now)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    get_source(pool, &id).await?.ok_or(sqlx::Error::RowNotFound)
}

/// Insert an imported batch atomically so a bad entry cannot leave a partial
/// import behind.
pub async fn create_sources(pool: &SqlitePool, sources: Vec<NewSource>) -> sqlx::Result<usize> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut created = 0usize;
    for source in sources {
        let id = new_id();
        let (template, content_mode) = crate::pipeline::source_metadata(&source.config);
        let config_json =
            serde_json::to_string(&source.config).unwrap_or_else(|_| "{}".to_string());
        let labels_json =
            serde_json::to_string(&source.labels).unwrap_or_else(|_| "[]".to_string());
        sqlx::query(
            "INSERT INTO sources
             (id, kind, template, content_mode, name, config_json, labels_json, enabled, hidden,
              interval_seconds, retention_days, next_fetch_at, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&source.kind)
        .bind(template)
        .bind(content_mode)
        .bind(&source.name)
        .bind(config_json)
        .bind(labels_json)
        .bind(if source.enabled { 1i64 } else { 0i64 })
        .bind(if source.hidden { 1i64 } else { 0i64 })
        .bind(source.interval_seconds)
        .bind(source.retention_days)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        created += 1;
    }
    if created > 0 {
        bump_content_generation_tx(&mut tx).await?;
    }
    tx.commit().await?;
    Ok(created)
}

pub struct SourceUpdate {
    pub name: String,
    pub config: Value,
    pub labels: Vec<String>,
    pub enabled: bool,
    pub hidden: bool,
    pub folder_id: Option<String>,
    pub interval_seconds: i64,
    pub retention_days: Option<i64>,
    pub reset_fetch_state: bool,
}

pub async fn update_source(
    pool: &SqlitePool,
    id: &str,
    update: SourceUpdate,
) -> sqlx::Result<Option<SourceRow>> {
    let now = now_rfc3339();
    let (template, content_mode) = crate::pipeline::source_metadata(&update.config);
    let config_json = serde_json::to_string(&update.config).unwrap_or_else(|_| "{}".to_string());
    let labels_json = serde_json::to_string(&update.labels).unwrap_or_else(|_| "[]".to_string());
    let result = if update.reset_fetch_state {
        sqlx::query(
            "UPDATE sources SET name = ?, template = ?, content_mode = ?, config_json = ?,
             labels_json = ?, enabled = ?, hidden = ?, folder_id = ?, interval_seconds = ?,
             retention_days = ?, next_fetch_at = ?, etag = NULL, last_modified = NULL,
             cursor_json = NULL, backfill_cursor_json = NULL, last_error = NULL,
             last_error_kind = NULL, consecutive_failures = 0, updated_at = ? WHERE id = ?",
        )
        .bind(&update.name)
        .bind(template)
        .bind(content_mode)
        .bind(config_json)
        .bind(labels_json)
        .bind(if update.enabled { 1i64 } else { 0i64 })
        .bind(if update.hidden { 1i64 } else { 0i64 })
        .bind(&update.folder_id)
        .bind(update.interval_seconds)
        .bind(update.retention_days)
        .bind(&now)
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?
    } else {
        sqlx::query(
            "UPDATE sources SET name = ?, template = ?, content_mode = ?, config_json = ?,
             labels_json = ?, enabled = ?, hidden = ?, folder_id = ?, interval_seconds = ?,
             retention_days = ?, updated_at = ? WHERE id = ?",
        )
        .bind(&update.name)
        .bind(template)
        .bind(content_mode)
        .bind(config_json)
        .bind(labels_json)
        .bind(if update.enabled { 1i64 } else { 0i64 })
        .bind(if update.hidden { 1i64 } else { 0i64 })
        .bind(&update.folder_id)
        .bind(update.interval_seconds)
        .bind(update.retention_days)
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?
    };

    if result.rows_affected() == 0 {
        return Ok(None);
    }
    sqlx::query(BUMP_CONTENT_GENERATION).execute(pool).await?;
    get_source(pool, id).await
}

const FOLDER_COLUMNS: &str = "id, name, parent_id, position, hidden, created_at, updated_at";

pub async fn list_folders(pool: &SqlitePool) -> sqlx::Result<Vec<FolderRow>> {
    let sql =
        format!("SELECT {FOLDER_COLUMNS} FROM folders ORDER BY position, lower(name), created_at");
    sqlx::query_as::<_, FolderRow>(sqlx::AssertSqlSafe(sql))
        .fetch_all(pool)
        .await
}

pub async fn get_folder(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<FolderRow>> {
    let sql = format!("SELECT {FOLDER_COLUMNS} FROM folders WHERE id = ?");
    sqlx::query_as::<_, FolderRow>(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_folder(
    pool: &SqlitePool,
    name: &str,
    parent_id: Option<&str>,
) -> sqlx::Result<Option<FolderRow>> {
    let sql = format!(
        "SELECT {FOLDER_COLUMNS} FROM folders
         WHERE lower(name) = lower(?) AND parent_id IS ?
         LIMIT 1"
    );
    sqlx::query_as::<_, FolderRow>(sqlx::AssertSqlSafe(sql))
        .bind(name)
        .bind(parent_id)
        .fetch_optional(pool)
        .await
}

pub async fn create_folder(
    pool: &SqlitePool,
    name: &str,
    parent_id: Option<&str>,
    hidden: bool,
) -> sqlx::Result<FolderRow> {
    let now = now_rfc3339();
    let id = new_id();
    let position: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM folders WHERE parent_id IS ?",
    )
    .bind(parent_id)
    .fetch_one(pool)
    .await?;
    sqlx::query(
        "INSERT INTO folders
         (id, name, parent_id, position, hidden, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(name)
    .bind(parent_id)
    .bind(position)
    .bind(if hidden { 1i64 } else { 0i64 })
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;
    get_folder(pool, &id).await?.ok_or(sqlx::Error::RowNotFound)
}

pub async fn update_folder(
    pool: &SqlitePool,
    id: &str,
    name: &str,
    parent_id: Option<&str>,
    hidden: bool,
) -> sqlx::Result<Option<FolderRow>> {
    let result = sqlx::query(
        "UPDATE folders SET name = ?, parent_id = ?, hidden = ?, updated_at = ? WHERE id = ?",
    )
    .bind(name)
    .bind(parent_id)
    .bind(if hidden { 1i64 } else { 0i64 })
    .bind(now_rfc3339())
    .bind(id)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        return Ok(None);
    }
    get_folder(pool, id).await
}

/// Delete one folder. Child folders always move up one level. By default its
/// sources also move up; `delete_sources` removes every source in the folder
/// subtree (and therefore their items and saved state) before re-homing
/// child folders.
pub async fn delete_folder(
    pool: &SqlitePool,
    id: &str,
    delete_sources: bool,
) -> sqlx::Result<bool> {
    let Some(folder) = get_folder(pool, id).await? else {
        return Ok(false);
    };
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if delete_sources {
        let deleted = sqlx::query(
            "WITH RECURSIVE subtree(id) AS (
               SELECT id FROM folders WHERE id = ?
               UNION ALL
               SELECT f.id FROM folders f JOIN subtree s ON f.parent_id = s.id
             )
             DELETE FROM sources WHERE folder_id IN (SELECT id FROM subtree)",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if deleted > 0 {
            bump_content_generation_tx(&mut tx).await?;
        }
    } else {
        sqlx::query("UPDATE sources SET folder_id = ?, updated_at = ? WHERE folder_id = ?")
            .bind(&folder.parent_id)
            .bind(&now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE folders SET parent_id = ?, updated_at = ? WHERE parent_id = ?")
        .bind(&folder.parent_id)
        .bind(&now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let result = sqlx::query("DELETE FROM folders WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(result.rows_affected() > 0)
}

/// True when `folder_id` is `ancestor_id` or lives below it.
pub async fn folder_is_within(
    pool: &SqlitePool,
    folder_id: &str,
    ancestor_id: &str,
) -> sqlx::Result<bool> {
    let mut current = Some(folder_id.to_string());
    let mut seen = HashSet::new();
    while let Some(id) = current {
        if id == ancestor_id {
            return Ok(true);
        }
        if !seen.insert(id.clone()) {
            break;
        }
        current =
            sqlx::query_scalar::<_, Option<String>>("SELECT parent_id FROM folders WHERE id = ?")
                .bind(&id)
                .fetch_optional(pool)
                .await?
                .flatten();
    }
    Ok(false)
}

pub async fn delete_source(pool: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let deleted = {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let result = sqlx::query("DELETE FROM sources WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if result.rows_affected() > 0 {
            bump_content_generation_tx(&mut tx).await?;
        }
        tx.commit().await?;
        result.rows_affected() > 0
    };
    Ok(deleted)
}

const CHANNEL_COLUMNS: &str =
    "id, name, filter_json, sort, position, enabled, hidden, views_json, created_at, updated_at";

pub async fn list_channels(pool: &SqlitePool) -> sqlx::Result<Vec<ChannelRow>> {
    let sql = format!(
        "SELECT {CHANNEL_COLUMNS} FROM channels ORDER BY position, lower(name), created_at"
    );
    sqlx::query_as::<_, ChannelRow>(sqlx::AssertSqlSafe(sql))
        .fetch_all(pool)
        .await
}

pub async fn get_channel(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<ChannelRow>> {
    let sql = format!("SELECT {CHANNEL_COLUMNS} FROM channels WHERE id = ?");
    sqlx::query_as::<_, ChannelRow>(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn channel_source_ids(pool: &SqlitePool, id: &str) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar::<_, String>(
        "SELECT source_id FROM channel_sources WHERE channel_id = ? ORDER BY source_id",
    )
    .bind(id)
    .fetch_all(pool)
    .await
}

pub struct NewChannel {
    pub name: String,
    pub filter: ChannelFilter,
    pub sort: String,
    pub position: Option<i64>,
    pub enabled: bool,
    pub hidden: bool,
    pub views: Vec<crate::model::ChannelViewFilter>,
    pub source_ids: Vec<String>,
}

pub struct ChannelUpdate {
    pub name: String,
    pub filter: ChannelFilter,
    pub sort: String,
    pub position: i64,
    pub enabled: bool,
    pub hidden: bool,
    pub views: Vec<crate::model::ChannelViewFilter>,
    pub source_ids: Vec<String>,
}

async fn replace_channel_sources(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    channel_id: &str,
    source_ids: &[String],
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM channel_sources WHERE channel_id = ?")
        .bind(channel_id)
        .execute(&mut **tx)
        .await?;
    for source_id in source_ids {
        sqlx::query("INSERT OR IGNORE INTO channel_sources (channel_id, source_id) VALUES (?, ?)")
            .bind(channel_id)
            .bind(source_id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

pub async fn create_channel(pool: &SqlitePool, channel: NewChannel) -> sqlx::Result<ChannelRow> {
    let now = now_rfc3339();
    let id = new_id();
    let filter_json = serde_json::to_string(&channel.filter).unwrap_or_else(|_| "{}".to_string());
    let views_json = serde_json::to_string(&channel.views).unwrap_or_else(|_| "[]".to_string());
    let position = match channel.position {
        Some(position) => position,
        None => {
            sqlx::query_scalar::<_, i64>("SELECT COALESCE(MAX(position), 0) + 1 FROM channels")
                .fetch_one(pool)
                .await?
        }
    };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "INSERT INTO channels
         (id, name, filter_json, sort, position, enabled, hidden, views_json, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&channel.name)
    .bind(filter_json)
    .bind(&channel.sort)
    .bind(position)
    .bind(if channel.enabled { 1i64 } else { 0i64 })
    .bind(if channel.hidden { 1i64 } else { 0i64 })
    .bind(views_json)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    replace_channel_sources(&mut tx, &id, &channel.source_ids).await?;
    tx.commit().await?;
    get_channel(pool, &id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn update_channel(
    pool: &SqlitePool,
    id: &str,
    channel: ChannelUpdate,
) -> sqlx::Result<Option<ChannelRow>> {
    let now = now_rfc3339();
    let filter_json = serde_json::to_string(&channel.filter).unwrap_or_else(|_| "{}".to_string());
    let views_json = serde_json::to_string(&channel.views).unwrap_or_else(|_| "[]".to_string());
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let result = sqlx::query(
        "UPDATE channels SET name = ?, filter_json = ?, sort = ?, position = ?, enabled = ?,
         hidden = ?, views_json = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&channel.name)
    .bind(filter_json)
    .bind(&channel.sort)
    .bind(channel.position)
    .bind(if channel.enabled { 1i64 } else { 0i64 })
    .bind(if channel.hidden { 1i64 } else { 0i64 })
    .bind(views_json)
    .bind(&now)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(None);
    }
    replace_channel_sources(&mut tx, id, &channel.source_ids).await?;
    tx.commit().await?;
    get_channel(pool, id).await
}

pub async fn delete_channel(pool: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM channels WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn reorder_channels(pool: &SqlitePool, ids: &[String]) -> sqlx::Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for (position, id) in ids.iter().enumerate() {
        sqlx::query("UPDATE channels SET position = ?, updated_at = ? WHERE id = ?")
            .bind(position as i64)
            .bind(now_rfc3339())
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Seed "All" as an ordinary channel the first time this store sees it.
/// The meta marker means deleting it stays deleted on later restarts.
pub async fn backfill_all_channel(pool: &SqlitePool) -> sqlx::Result<bool> {
    let seeded: Option<String> =
        sqlx::query_scalar("SELECT value FROM meta WHERE key = 'all_channel_seeded'")
            .fetch_optional(pool)
            .await?;
    if seeded.is_some() {
        return Ok(false);
    }
    let existing: Option<String> =
        sqlx::query_scalar("SELECT id FROM channels WHERE lower(name) = 'all' LIMIT 1")
            .fetch_optional(pool)
            .await?;
    let mut created = false;
    if existing.is_none() {
        create_channel(
            pool,
            NewChannel {
                name: "All".to_string(),
                filter: ChannelFilter::default(),
                sort: "new".to_string(),
                position: Some(-1),
                enabled: true,
                hidden: false,
                views: Vec::new(),
                source_ids: Vec::new(),
            },
        )
        .await?;
        created = true;
    }
    sqlx::query(
        "INSERT INTO meta (key, value) VALUES ('all_channel_seeded', '1')
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .execute(pool)
    .await?;
    Ok(created)
}

/// Older channels were saved before `explicit_sources` existed. If they still
/// have source membership, record that so deleting all their sources does not
/// silently turn them into "all sources".
pub async fn backfill_channel_explicit_sources(pool: &SqlitePool) -> sqlx::Result<usize> {
    let mut updated = 0usize;
    for row in list_channels(pool).await? {
        let source_ids = channel_source_ids(pool, &row.id).await?;
        if source_ids.is_empty() {
            continue;
        }
        let mut filter = row.filter();
        if filter.explicit_sources {
            continue;
        }
        filter.explicit_sources = true;
        let filter_json = serde_json::to_string(&filter).unwrap_or_else(|_| "{}".to_string());
        sqlx::query("UPDATE channels SET filter_json = ?, updated_at = ? WHERE id = ?")
            .bind(filter_json)
            .bind(now_rfc3339())
            .bind(&row.id)
            .execute(pool)
            .await?;
        updated += 1;
    }
    Ok(updated)
}

pub async fn due_sources(pool: &SqlitePool, limit: i64) -> sqlx::Result<Vec<SourceRow>> {
    let now = now_rfc3339();
    let sql = format!(
        "SELECT {SOURCE_COLUMNS} FROM sources
         WHERE enabled = 1 AND (next_fetch_at IS NULL OR next_fetch_at <= ?)
         ORDER BY COALESCE(next_fetch_at, created_at), created_at
         LIMIT ?"
    );
    sqlx::query_as::<_, SourceRow>(sqlx::AssertSqlSafe(sql))
        .bind(now)
        .bind(limit)
        .fetch_all(pool)
        .await
}

pub struct FetchSuccess<'a> {
    pub next_fetch_at: &'a str,
    pub etag: Option<&'a str>,
    pub last_modified: Option<&'a str>,
    pub cursor_json: Option<&'a str>,
    pub backfill_cursor_json: Option<&'a str>,
}

pub async fn mark_fetch_success(
    pool: &SqlitePool,
    id: &str,
    success: FetchSuccess<'_>,
) -> sqlx::Result<()> {
    let now = now_rfc3339();
    sqlx::query(
        "UPDATE sources SET next_fetch_at = ?, etag = COALESCE(?, etag),
         last_modified = COALESCE(?, last_modified),
         cursor_json = COALESCE(?, cursor_json),
         backfill_cursor_json = COALESCE(?, backfill_cursor_json),
         last_fetch_at = ?, last_success_at = ?, last_error = NULL, last_error_kind = NULL,
         consecutive_failures = 0, updated_at = ? WHERE id = ?",
    )
    .bind(success.next_fetch_at)
    .bind(success.etag)
    .bind(success.last_modified)
    .bind(success.cursor_json)
    .bind(success.backfill_cursor_json)
    .bind(&now)
    .bind(&now)
    .bind(&now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn mark_fetch_not_modified(
    pool: &SqlitePool,
    id: &str,
    next_fetch_at: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
    backfill_cursor_json: Option<&str>,
) -> sqlx::Result<()> {
    let now = now_rfc3339();
    sqlx::query(
        "UPDATE sources SET next_fetch_at = ?, etag = COALESCE(?, etag),
         last_modified = COALESCE(?, last_modified),
         backfill_cursor_json = COALESCE(?, backfill_cursor_json),
         last_fetch_at = ?, last_success_at = ?, last_error = NULL, last_error_kind = NULL,
         consecutive_failures = 0, updated_at = ? WHERE id = ?",
    )
    .bind(next_fetch_at)
    .bind(etag)
    .bind(last_modified)
    .bind(backfill_cursor_json)
    .bind(&now)
    .bind(&now)
    .bind(&now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn mark_fetch_failure(
    pool: &SqlitePool,
    id: &str,
    next_fetch_at: &str,
    error: &str,
    error_kind: &str,
) -> sqlx::Result<()> {
    let now = now_rfc3339();
    sqlx::query(
        "UPDATE sources SET next_fetch_at = ?, last_fetch_at = ?, last_error = ?,
         last_error_kind = ?, consecutive_failures = consecutive_failures + 1, updated_at = ?
         WHERE id = ?",
    )
    .bind(next_fetch_at)
    .bind(&now)
    .bind(truncate(error, 2000))
    .bind(error_kind)
    .bind(&now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn start_fetch_run(pool: &SqlitePool, source_id: &str) -> sqlx::Result<i64> {
    let now = now_rfc3339();
    let result = sqlx::query(
        "INSERT INTO fetch_runs (source_id, started_at, status) VALUES (?, ?, 'running')",
    )
    .bind(source_id)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

pub struct FetchRunFinish<'a> {
    pub status: &'a str,
    pub http_status: Option<i64>,
    pub items_seen: i64,
    pub items_new: i64,
    pub error: Option<&'a str>,
    pub duration_ms: i64,
}

pub async fn finish_fetch_run(
    pool: &SqlitePool,
    run_id: i64,
    finish: FetchRunFinish<'_>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE fetch_runs SET finished_at = ?, status = ?, http_status = ?, items_seen = ?,
         items_new = ?, error = ?, duration_ms = ? WHERE id = ?",
    )
    .bind(now_rfc3339())
    .bind(finish.status)
    .bind(finish.http_status)
    .bind(finish.items_seen)
    .bind(finish.items_new)
    .bind(finish.error.map(|value| truncate(value, 2000)))
    .bind(finish.duration_ms)
    .bind(run_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub struct UpsertOutcome {
    pub seen: usize,
    pub new: usize,
    pub new_ids: Vec<String>,
}

pub async fn upsert_items(
    pool: &SqlitePool,
    source_id: &str,
    items: &[crate::normalize::PreparedItem],
    fts_enabled: bool,
) -> sqlx::Result<UpsertOutcome> {
    // `BEGIN IMMEDIATE` takes the write lock before the first read. A
    // deferred transaction that reads and then writes can fail with
    // SQLITE_BUSY without waiting when several refreshes land together.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let fetched_at = now_rfc3339();
    let mut seen_external = HashSet::new();
    let mut new_count = 0usize;
    let mut seen_count = 0usize;
    let mut new_ids = Vec::new();

    for prepared in items {
        if !seen_external.insert(prepared.item.external_id.clone()) {
            continue;
        }
        seen_count += 1;
        let item = &prepared.item;
        let tags_json = serde_json::to_string(&item.tags).unwrap_or_else(|_| "[]".to_string());
        let media_json = serde_json::to_string(&item.media).unwrap_or_else(|_| "[]".to_string());
        let published_at = item
            .published_at
            .map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));

        let existing: Option<String> =
            sqlx::query_scalar("SELECT id FROM items WHERE source_id = ? AND external_id = ?")
                .bind(source_id)
                .bind(&item.external_id)
                .fetch_optional(&mut *tx)
                .await?;

        let item_id = match existing {
            Some(id) => {
                sqlx::query(
                    "UPDATE items SET url = ?, canonical_url = ?, dedupe_key = ?, title = ?,
                     author = ?, author_url = ?, published_at = ?, summary_html = ?,
                     content_warning = ?, sensitive_media = ?, content_html = ?, content_text = ?,
                     language = ?, tags_json = ?, media_json = ?, score = ?, comments_count = ?,
                     raw_json = ?, updated_at = ?
                     WHERE id = ?",
                )
                .bind(&item.url)
                .bind(&prepared.canonical_url)
                .bind(&prepared.dedupe_key)
                .bind(&item.title)
                .bind(&item.author)
                .bind(&item.author_url)
                .bind(&published_at)
                .bind(&item.summary_html)
                .bind(&item.content_warning)
                .bind(item.sensitive_media)
                .bind(&item.content_html)
                .bind(&item.content_text)
                .bind(&item.language)
                .bind(tags_json)
                .bind(media_json)
                .bind(item.score)
                .bind(item.comments_count)
                .bind(&item.raw_json)
                .bind(&fetched_at)
                .bind(&id)
                .execute(&mut *tx)
                .await?;
                id
            }
            None => {
                let id = new_id();
                sqlx::query(
                    "INSERT INTO items
                     (id, source_id, external_id, url, canonical_url, dedupe_key, title, author,
                      author_url, published_at, fetched_at, summary_html, content_warning,
                      sensitive_media, content_html, content_text, language, tags_json, media_json,
                      score, comments_count, raw_json, created_at, updated_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(&id)
                .bind(source_id)
                .bind(&item.external_id)
                .bind(&item.url)
                .bind(&prepared.canonical_url)
                .bind(&prepared.dedupe_key)
                .bind(&item.title)
                .bind(&item.author)
                .bind(&item.author_url)
                .bind(&published_at)
                .bind(&fetched_at)
                .bind(&item.summary_html)
                .bind(&item.content_warning)
                .bind(item.sensitive_media)
                .bind(&item.content_html)
                .bind(&item.content_text)
                .bind(&item.language)
                .bind(tags_json)
                .bind(media_json)
                .bind(item.score)
                .bind(item.comments_count)
                .bind(&item.raw_json)
                .bind(&fetched_at)
                .bind(&fetched_at)
                .execute(&mut *tx)
                .await?;
                new_count += 1;
                new_ids.push(id.clone());
                id
            }
        };

        sqlx::query(
            "INSERT INTO item_state (item_id, updated_at) VALUES (?, ?)
             ON CONFLICT(item_id) DO NOTHING",
        )
        .bind(&item_id)
        .bind(&fetched_at)
        .execute(&mut *tx)
        .await?;

        if fts_enabled {
            sqlx::query("DELETE FROM items_fts WHERE item_id = ?")
                .bind(&item_id)
                .execute(&mut *tx)
                .await?;
            let body = item.content_text.clone().unwrap_or_default();
            sqlx::query("INSERT INTO items_fts (item_id, title, body) VALUES (?, ?, ?)")
                .bind(&item_id)
                .bind(&item.title)
                .bind(body)
                .execute(&mut *tx)
                .await?;
        }
    }

    bump_content_generation_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(UpsertOutcome {
        seen: seen_count,
        new: new_count,
        new_ids,
    })
}

#[derive(Debug, Clone, Default)]
pub struct ItemQuery {
    /// The page can use the channel rail's totals instead of counting twice.
    pub omit_counts: bool,
    pub channel: String,
    pub source: Option<String>,
    /// Optional explicit item ids, used to return a just-fetched batch without
    /// re-paging the whole channel.
    pub ids: Vec<String>,
    pub state: String,
    pub q: Option<String>,
    pub sort: String,
    pub cursor: Option<String>,
    pub limit: i64,
    /// Content filters for a user channel. `None` is the built-in all/new view.
    pub filter: Option<ChannelFilter>,
    /// Source membership; empty means every enabled source.
    pub channel_sources: Vec<String>,
    /// Optional source labels required by a channel view filter. This is
    /// ANDed with the base channel filter instead of joining its OR list.
    pub view_source_labels: Vec<String>,
    pub view_exclude_source_labels: Vec<String>,
    /// Optional source folder ids required by a channel view filter. Also
    /// ANDed with the base channel filter, including descendant folders.
    pub view_folder_ids: Vec<String>,
    /// Include items from sources marked hidden. Used by the UI's
    /// "Show hidden sources" override.
    pub include_hidden_sources: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct CursorData {
    sort: String,
    time: Option<String>,
    id: String,
    score: Option<f64>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CandidateRow {
    pub id: String,
    pub source_id: String,
    pub source_kind: String,
    pub source_name: String,
    pub title: String,
    pub url: Option<String>,
    pub canonical_url: Option<String>,
    pub author: Option<String>,
    pub published_at: Option<String>,
    pub fetched_at: String,
    pub language: Option<String>,
    pub snippet: String,
    pub tags_json: String,
    pub media_json: String,
    pub score: Option<f64>,
    pub comments_count: Option<i64>,
    pub content_warning: Option<String>,
    pub sensitive_media: i64,
    pub has_reader_content: i64,
    pub read_at: Option<String>,
    pub saved_at: Option<String>,
    pub hidden_at: Option<String>,
    pub seen_count: i64,
    pub dwell_ms: i64,
    pub dedupe_key: Option<String>,
    pub cluster_id: Option<i64>,
}

impl CandidateRow {
    pub fn tags(&self) -> Vec<String> {
        serde_json::from_str(&self.tags_json).unwrap_or_default()
    }

    pub fn domain(&self) -> Option<String> {
        self.canonical_url
            .as_deref()
            .or(self.url.as_deref())
            .and_then(|value| url::Url::parse(value).ok())
            .and_then(|url| url.host_str().map(|host| host.to_ascii_lowercase()))
    }

    pub fn to_summary(&self) -> ItemSummary {
        ItemSummary {
            id: self.id.clone(),
            source_id: self.source_id.clone(),
            source_kind: self.source_kind.clone(),
            source_name: self.source_name.clone(),
            title: self.title.clone(),
            url: self.url.clone(),
            author: self.author.clone(),
            published_at: self.published_at.clone(),
            fetched_at: self.fetched_at.clone(),
            snippet: snippet(&self.snippet, 320),
            thumbnail: thumbnail_from_media(&self.media_json),
            tags: self.tags(),
            score: self.score,
            comments: self.comments_count,
            content_warning: self.content_warning.clone(),
            sensitive_media: self.sensitive_media != 0,
            has_reader_content: self.has_reader_content != 0,
            state: ItemStateView {
                read: self.read_at.is_some(),
                saved: self.saved_at.is_some(),
                hidden: self.hidden_at.is_some(),
                seen_count: self.seen_count,
                dwell_ms: self.dwell_ms,
            },
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AffinityEvent {
    pub source_id: String,
    pub kind: String,
    pub author: Option<String>,
    pub canonical_url: Option<String>,
    pub tags_json: String,
    pub interaction_kind: String,
    pub value: f64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct InterestWeightRow {
    pub feature: String,
    pub weight: f64,
    pub updated_at: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ItemFeatureRow {
    pub source_id: String,
    pub kind: String,
    pub author: Option<String>,
    pub canonical_url: Option<String>,
    pub tags_json: String,
    pub language: Option<String>,
    pub media_json: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EmbeddingSourceRow {
    pub id: String,
    pub title: String,
    pub content_text: String,
    pub summary_html: String,
    pub tags_json: String,
}

#[derive(Debug, Clone)]
pub struct EmbeddingVector {
    pub item_id: String,
    pub vector: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct SemanticInterestEvent {
    pub vector: Vec<f32>,
    pub kind: String,
    pub value: f64,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct RelatedCandidate {
    pub item_id: String,
    pub vector: Vec<f32>,
    pub dedupe_key: Option<String>,
}

pub async fn items_missing_embeddings(
    pool: &SqlitePool,
    limit: i64,
) -> sqlx::Result<Vec<EmbeddingSourceRow>> {
    sqlx::query_as::<_, EmbeddingSourceRow>(
        "SELECT i.id, i.title, COALESCE(i.content_text, '') AS content_text,
                COALESCE(i.summary_html, '') AS summary_html, i.tags_json
         FROM items i
         LEFT JOIN embeddings e ON e.item_id = i.id
         WHERE e.item_id IS NULL
         ORDER BY COALESCE(i.published_at, i.fetched_at) DESC, i.id DESC
         LIMIT ?",
    )
    .bind(limit.clamp(1, 512))
    .fetch_all(pool)
    .await
}

pub async fn upsert_embeddings(
    pool: &SqlitePool,
    model: &str,
    values: &[(String, Vec<f32>)],
) -> sqlx::Result<()> {
    if values.is_empty() {
        return Ok(());
    }
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for (item_id, vector) in values {
        let mut bytes = Vec::with_capacity(vector.len() * 4);
        for value in vector {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        sqlx::query(
            "INSERT INTO embeddings (item_id, model, dim, vector, created_at)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(item_id) DO UPDATE SET
               model = excluded.model, dim = excluded.dim, vector = excluded.vector,
               created_at = excluded.created_at",
        )
        .bind(item_id)
        .bind(model)
        .bind(vector.len() as i64)
        .bind(bytes)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn embedding_stats(pool: &SqlitePool) -> sqlx::Result<(i64, i64, i64)> {
    let row = sqlx::query(
        "SELECT
           (SELECT COUNT(*) FROM embeddings) AS embedded,
           (SELECT COUNT(*) FROM items i LEFT JOIN embeddings e ON e.item_id = i.id
             WHERE e.item_id IS NULL) AS pending,
           (SELECT COUNT(DISTINCT cluster_id) FROM embedding_clusters) AS clusters",
    )
    .fetch_one(pool)
    .await?;
    Ok((row.try_get(0)?, row.try_get(1)?, row.try_get(2)?))
}

fn decode_embedding(bytes: &[u8], dim: i64) -> Vec<f32> {
    if dim <= 0 {
        return Vec::new();
    }
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .take(dim as usize)
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect()
}

pub async fn recent_embedding_vectors(
    pool: &SqlitePool,
    limit: i64,
) -> sqlx::Result<Vec<EmbeddingVector>> {
    // Keep items first in SQLite's join order. Scanning embeddings first
    // sorts every vector in the library before LIMIT can take effect.
    let rows = sqlx::query(
        "SELECT e.item_id, e.vector, e.dim
         FROM items i
         CROSS JOIN embeddings e ON e.item_id = i.id
         ORDER BY COALESCE(i.published_at, i.fetched_at) DESC, i.id DESC
         LIMIT ?",
    )
    .bind(limit.clamp(1, 20_000))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let item_id: String = row.try_get("item_id").ok()?;
            let bytes: Vec<u8> = row.try_get("vector").ok()?;
            let dim: i64 = row.try_get("dim").ok()?;
            Some(EmbeddingVector {
                item_id,
                vector: decode_embedding(&bytes, dim),
            })
        })
        .collect())
}

pub async fn semantic_interest_events(
    pool: &SqlitePool,
    limit: i64,
) -> sqlx::Result<Vec<SemanticInterestEvent>> {
    let rows = sqlx::query(
        "SELECT it.kind, it.value, it.created_at, e.vector, e.dim
         FROM interactions it
         JOIN embeddings e ON e.item_id = it.item_id
         WHERE (it.kind IN ('save', 'unsave', 'more_like', 'less_like', 'open_original')
                OR (it.kind = 'dwell' AND it.value >= 20000))
         ORDER BY it.created_at DESC
         LIMIT ?",
    )
    .bind(limit.clamp(1, 20_000))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let bytes: Vec<u8> = row.try_get("vector").ok()?;
            let dim: i64 = row.try_get("dim").ok()?;
            Some(SemanticInterestEvent {
                vector: decode_embedding(&bytes, dim),
                kind: row.try_get("kind").ok()?,
                value: row.try_get("value").ok()?,
                created_at: row.try_get("created_at").ok()?,
            })
        })
        .collect())
}

pub async fn set_embedding_clusters(
    pool: &SqlitePool,
    assignments: &[(String, i64)],
) -> sqlx::Result<()> {
    if assignments.is_empty() {
        return Ok(());
    }
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for (item_id, cluster_id) in assignments {
        sqlx::query(
            "INSERT INTO embedding_clusters (item_id, cluster_id, updated_at)
             VALUES (?, ?, ?)
             ON CONFLICT(item_id) DO UPDATE SET
               cluster_id = excluded.cluster_id, updated_at = excluded.updated_at",
        )
        .bind(item_id)
        .bind(cluster_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn item_embedding(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<Vec<f32>>> {
    let row = sqlx::query("SELECT vector, dim FROM embeddings WHERE item_id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.and_then(|row| {
        let bytes: Vec<u8> = row.try_get("vector").ok()?;
        let dim: i64 = row.try_get("dim").ok()?;
        Some(decode_embedding(&bytes, dim))
    }))
}

pub async fn related_candidates(
    pool: &SqlitePool,
    exclude_id: &str,
    limit: i64,
) -> sqlx::Result<Vec<RelatedCandidate>> {
    let rows = sqlx::query(
        "SELECT e.item_id, e.vector, e.dim, i.dedupe_key
         FROM embeddings e
         JOIN items i ON i.id = e.item_id
         JOIN sources s ON s.id = i.source_id
         LEFT JOIN item_state st ON st.item_id = i.id
         WHERE e.item_id <> ?
           AND s.hidden = 0
           AND (st.hidden_at IS NULL OR st.hidden_at = '')
         ORDER BY COALESCE(i.published_at, i.fetched_at) DESC, i.id DESC
         LIMIT ?",
    )
    .bind(exclude_id)
    .bind(limit.clamp(1, 20_000))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let bytes: Vec<u8> = row.try_get("vector").ok()?;
            let dim: i64 = row.try_get("dim").ok()?;
            Some(RelatedCandidate {
                item_id: row.try_get("item_id").ok()?,
                vector: decode_embedding(&bytes, dim),
                dedupe_key: row.try_get("dedupe_key").ok()?,
            })
        })
        .collect())
}

pub async fn item_summary_by_id(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<ItemSummary>> {
    let sql = format!(
        "SELECT i.id, i.source_id, COALESCE(s.template, s.kind) AS source_kind, s.name AS source_name, i.title,
                i.url, i.author, i.published_at, i.fetched_at,
                substr(COALESCE(i.content_text, ''), 1, 320) AS snippet, i.tags_json,
                i.media_json, i.score, i.comments_count, i.content_warning, i.sensitive_media,
                {HAS_READER_CONTENT_SQL} AS has_reader_content,
                st.read_at, st.saved_at, st.hidden_at, COALESCE(st.seen_count, 0) AS seen_count,
                COALESCE(st.dwell_ms, 0) AS dwell_ms, i.dedupe_key
         FROM items i
         JOIN sources s ON s.id = i.source_id
         LEFT JOIN item_state st ON st.item_id = i.id
         WHERE i.id = ?"
    );
    let row = sqlx::query_as::<_, ItemSummaryRow>(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(ItemSummaryRow::into_summary))
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EvalInteractionRow {
    pub item_id: String,
    pub source_id: String,
    pub kind: String,
    pub author: Option<String>,
    pub canonical_url: Option<String>,
    pub tags_json: String,
    pub language: Option<String>,
    pub media_json: String,
    pub published_at: Option<String>,
    pub fetched_at: String,
    pub score: Option<f64>,
    pub comments_count: Option<i64>,
    pub interaction_kind: String,
    pub value: f64,
    pub created_at: String,
}

#[derive(Debug, sqlx::FromRow)]
struct ItemSummaryRow {
    id: String,
    source_id: String,
    source_kind: String,
    source_name: String,
    title: String,
    url: Option<String>,
    author: Option<String>,
    published_at: Option<String>,
    fetched_at: String,
    snippet: String,
    tags_json: String,
    media_json: String,
    score: Option<f64>,
    comments_count: Option<i64>,
    content_warning: Option<String>,
    sensitive_media: i64,
    has_reader_content: i64,
    read_at: Option<String>,
    saved_at: Option<String>,
    hidden_at: Option<String>,
    seen_count: i64,
    dwell_ms: i64,
    dedupe_key: Option<String>,
}

impl ItemSummaryRow {
    fn into_summary(self) -> ItemSummary {
        ItemSummary {
            id: self.id,
            source_id: self.source_id,
            source_kind: self.source_kind,
            source_name: self.source_name,
            title: self.title,
            url: self.url,
            author: self.author,
            published_at: self.published_at,
            fetched_at: self.fetched_at,
            snippet: snippet(&self.snippet, 320),
            thumbnail: thumbnail_from_media(&self.media_json),
            tags: serde_json::from_str(&self.tags_json).unwrap_or_default(),
            score: self.score,
            comments: self.comments_count,
            content_warning: self.content_warning.clone(),
            sensitive_media: self.sensitive_media != 0,
            has_reader_content: self.has_reader_content != 0,
            state: ItemStateView {
                read: self.read_at.is_some(),
                saved: self.saved_at.is_some(),
                hidden: self.hidden_at.is_some(),
                seen_count: self.seen_count,
                dwell_ms: self.dwell_ms,
            },
        }
    }
}

pub async fn list_items(
    pool: &SqlitePool,
    query: &ItemQuery,
    fts_enabled: bool,
) -> sqlx::Result<ItemListResponse> {
    let limit = query.limit.clamp(1, 100);
    let effective_sort = effective_sort(query);
    let cursor = query
        .cursor
        .as_deref()
        .and_then(|raw| URL_SAFE_NO_PAD.decode(raw).ok())
        .and_then(|bytes| serde_json::from_slice::<CursorData>(&bytes).ok());

    let sql = format!(
        "SELECT i.id, i.source_id, COALESCE(s.template, s.kind) AS source_kind, s.name AS source_name, i.title,
                i.url, i.author, i.published_at, i.fetched_at,
                substr(COALESCE(i.content_text, ''), 1, 320) AS snippet, i.tags_json,
                i.media_json, i.score, i.comments_count, i.content_warning, i.sensitive_media,
                {HAS_READER_CONTENT_SQL} AS has_reader_content,
                st.read_at,
                st.saved_at, st.hidden_at, COALESCE(st.seen_count, 0) AS seen_count,
                COALESCE(st.dwell_ms, 0) AS dwell_ms, i.dedupe_key
         FROM items i
         JOIN sources s ON s.id = i.source_id
         LEFT JOIN item_state st ON st.item_id = i.id
         WHERE 1 = 1"
    );
    let mut builder = QueryBuilder::<Sqlite>::new(sql);
    apply_filters(
        &mut builder,
        query,
        effective_sort,
        fts_enabled,
        cursor.as_ref(),
    );

    match effective_sort {
        "top" => {
            builder.push(
                " ORDER BY COALESCE(i.score, 0) DESC, COALESCE(i.published_at, i.fetched_at) DESC, i.id DESC",
            );
        }
        "saved" => {
            builder.push(" ORDER BY COALESCE(st.saved_at, i.fetched_at) DESC, i.id DESC");
        }
        _ => {
            builder.push(" ORDER BY COALESCE(i.published_at, i.fetched_at) DESC, i.id DESC");
        }
    }
    // Over-fetch a little so cross-source duplicates can be grouped without
    // making the page short. The detail endpoint exposes the other sources.
    let fetch_limit = (limit * 3).min(200);
    builder.push(" LIMIT ");
    builder.push_bind(fetch_limit);

    let rows = builder
        .build_query_as::<ItemSummaryRow>()
        .fetch_all(pool)
        .await?;
    let fetched = rows.len();
    let mut seen = HashSet::new();
    let mut rows: Vec<ItemSummaryRow> = rows
        .into_iter()
        .filter(|row| {
            let key = row.dedupe_key.clone().unwrap_or_else(|| row.id.clone());
            seen.insert(key)
        })
        .collect();

    let has_more = rows.len() as i64 > limit || fetched as i64 == fetch_limit;
    if rows.len() as i64 > limit {
        rows.truncate(limit as usize);
    }
    let next_cursor = if has_more {
        rows.last()
            .and_then(|row| encode_cursor(effective_sort, row))
    } else {
        None
    };
    let items: Vec<ItemSummary> = rows.into_iter().map(ItemSummaryRow::into_summary).collect();

    let counts = if query.omit_counts {
        None
    } else {
        Some(item_counts(pool, query, fts_enabled).await?)
    };

    Ok(ItemListResponse {
        items,
        next_cursor,
        counts,
        generated_at: now_rfc3339(),
    })
}

pub async fn candidate_rows(
    pool: &SqlitePool,
    query: &ItemQuery,
    fts_enabled: bool,
    limit: i64,
) -> sqlx::Result<Vec<CandidateRow>> {
    let sql = format!(
        "SELECT i.id, i.source_id, COALESCE(s.template, s.kind) AS source_kind, s.name AS source_name, i.title,
                i.url, i.canonical_url, i.author, i.published_at, i.fetched_at, i.language,
                substr(COALESCE(i.content_text, ''), 1, 320) AS snippet, i.tags_json,
                i.media_json, i.score, i.comments_count, i.content_warning, i.sensitive_media,
                {HAS_READER_CONTENT_SQL} AS has_reader_content,
                st.read_at,
                st.saved_at, st.hidden_at, COALESCE(st.seen_count, 0) AS seen_count,
                COALESCE(st.dwell_ms, 0) AS dwell_ms, i.dedupe_key, ec.cluster_id
         FROM items i
         JOIN sources s ON s.id = i.source_id
         LEFT JOIN item_state st ON st.item_id = i.id
         LEFT JOIN embedding_clusters ec ON ec.item_id = i.id
         WHERE 1 = 1"
    );
    let mut builder = QueryBuilder::<Sqlite>::new(sql);
    apply_filters(&mut builder, query, "new", fts_enabled, None);
    builder.push(" ORDER BY COALESCE(i.published_at, i.fetched_at) DESC, i.id DESC LIMIT ");
    builder.push_bind(limit.clamp(1, 5_000));
    builder
        .build_query_as::<CandidateRow>()
        .fetch_all(pool)
        .await
}

pub async fn affinity_events(pool: &SqlitePool) -> sqlx::Result<Vec<AffinityEvent>> {
    sqlx::query_as::<_, AffinityEvent>(
        "SELECT i.source_id, s.kind, i.author, i.canonical_url, i.tags_json,
                it.kind AS interaction_kind, it.value
         FROM interactions it
         JOIN items i ON i.id = it.item_id
         JOIN sources s ON s.id = i.source_id
         WHERE it.kind IN ('save', 'unsave', 'more_like', 'less_like',
                           'open', 'open_original', 'dwell')
         ORDER BY it.created_at DESC
         LIMIT 20000",
    )
    .fetch_all(pool)
    .await
}

pub async fn interest_weights(pool: &SqlitePool) -> sqlx::Result<Vec<InterestWeightRow>> {
    sqlx::query_as::<_, InterestWeightRow>(
        "SELECT feature, weight, updated_at FROM interest_weights ORDER BY feature",
    )
    .fetch_all(pool)
    .await
}

pub async fn interest_weights_for(
    pool: &SqlitePool,
    features: &[String],
) -> sqlx::Result<Vec<InterestWeightRow>> {
    if features.is_empty() {
        return sqlx::query_as::<_, InterestWeightRow>(
            "SELECT feature, weight, updated_at FROM interest_weights WHERE feature = 'bias'",
        )
        .fetch_all(pool)
        .await;
    }
    let placeholders = std::iter::repeat_n("?", features.len())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT feature, weight, updated_at FROM interest_weights
         WHERE feature = 'bias' OR feature IN ({placeholders})"
    );
    let mut query = sqlx::query_as::<_, InterestWeightRow>(sqlx::AssertSqlSafe(sql));
    for feature in features {
        query = query.bind(feature);
    }
    query.fetch_all(pool).await
}

pub async fn interaction_count(pool: &SqlitePool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM interactions")
        .fetch_one(pool)
        .await
}

pub async fn learned_event_count(pool: &SqlitePool) -> sqlx::Result<i64> {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM meta WHERE key = 'rank_learned_events'")
            .fetch_optional(pool)
            .await?;
    Ok(value.and_then(|value| value.parse().ok()).unwrap_or(0))
}

pub async fn item_feature_row(
    pool: &SqlitePool,
    item_id: &str,
) -> sqlx::Result<Option<ItemFeatureRow>> {
    sqlx::query_as::<_, ItemFeatureRow>(
        "SELECT i.source_id, s.kind, i.author, i.canonical_url, i.tags_json, i.language,
                i.media_json
         FROM items i JOIN sources s ON s.id = i.source_id
         WHERE i.id = ?",
    )
    .bind(item_id)
    .fetch_optional(pool)
    .await
}

pub async fn item_dedupe_key(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<String>> {
    let row: Option<Option<String>> =
        sqlx::query_scalar("SELECT dedupe_key FROM items WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(row.flatten())
}

pub async fn recent_opposite_feature_row(
    pool: &SqlitePool,
    positive: bool,
    exclude_id: &str,
) -> sqlx::Result<Option<ItemFeatureRow>> {
    let sql = if positive {
        "SELECT i.source_id, s.kind, i.author, i.canonical_url, i.tags_json, i.language,
                i.media_json
         FROM interactions it
         JOIN items i ON i.id = it.item_id
         JOIN sources s ON s.id = i.source_id
         WHERE it.kind IN ('save', 'more_like', 'open_original') AND it.item_id <> ?
         ORDER BY it.created_at DESC LIMIT 1"
    } else {
        "SELECT i.source_id, s.kind, i.author, i.canonical_url, i.tags_json, i.language,
                i.media_json
         FROM interactions it
         JOIN items i ON i.id = it.item_id
         JOIN sources s ON s.id = i.source_id
         WHERE it.kind IN ('unsave', 'less_like') AND it.item_id <> ?
         ORDER BY it.created_at DESC LIMIT 1"
    };
    sqlx::query_as::<_, ItemFeatureRow>(sql)
        .bind(exclude_id)
        .fetch_optional(pool)
        .await
}

pub async fn save_interest_weights(
    pool: &SqlitePool,
    weights: &[(String, f64)],
    bias: f64,
) -> sqlx::Result<()> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for (feature, weight) in weights {
        sqlx::query(
            "INSERT INTO interest_weights (feature, weight, updated_at) VALUES (?, ?, ?)
             ON CONFLICT(feature) DO UPDATE SET weight = excluded.weight,
             updated_at = excluded.updated_at",
        )
        .bind(feature)
        .bind(weight)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "INSERT INTO interest_weights (feature, weight, updated_at) VALUES ('bias', ?, ?)
         ON CONFLICT(feature) DO UPDATE SET weight = excluded.weight,
         updated_at = excluded.updated_at",
    )
    .bind(bias)
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO meta (key, value) VALUES ('rank_learned_events', '1')
         ON CONFLICT(key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT)",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn reset_learning(pool: &SqlitePool) -> sqlx::Result<(i64, i64)> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let weights = sqlx::query("DELETE FROM interest_weights")
        .execute(&mut *tx)
        .await?
        .rows_affected() as i64;
    let interactions = sqlx::query("DELETE FROM interactions")
        .execute(&mut *tx)
        .await?
        .rows_affected() as i64;
    sqlx::query(
        "INSERT INTO meta (key, value) VALUES ('rank_learned_events', '0')
         ON CONFLICT(key) DO UPDATE SET value = '0'",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((weights, interactions))
}

pub async fn eval_interactions(pool: &SqlitePool) -> sqlx::Result<Vec<EvalInteractionRow>> {
    sqlx::query_as::<_, EvalInteractionRow>(
        "SELECT i.id AS item_id, i.source_id, s.kind, i.author, i.canonical_url,
                i.tags_json, i.language, i.media_json, i.published_at, i.fetched_at,
                i.score, i.comments_count, it.kind AS interaction_kind, it.value,
                it.created_at
         FROM interactions it
         JOIN items i ON i.id = it.item_id
         JOIN sources s ON s.id = i.source_id
         WHERE it.kind IN ('save', 'unsave', 'more_like', 'less_like',
                           'open', 'open_original', 'dwell')
         ORDER BY it.created_at, it.id",
    )
    .fetch_all(pool)
    .await
}

fn like_pattern(value: &str) -> String {
    let escaped = value
        .to_lowercase()
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

fn push_string_values(builder: &mut QueryBuilder<Sqlite>, values: &[String], lowercase: bool) {
    builder.push("(");
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            builder.push(", ");
        }
        builder.push_bind(if lowercase {
            value.to_lowercase()
        } else {
            value.clone()
        });
    }
    builder.push(")");
}

fn domain_patterns(domain: &str) -> Vec<String> {
    let mut names = vec![domain.to_string()];
    if !domain.starts_with("www.") {
        names.push(format!("www.{domain}"));
    }
    let mut patterns = Vec::new();
    for name in names {
        for scheme in ["http", "https"] {
            patterns.push(format!("{scheme}://{name}"));
            patterns.push(format!("{scheme}://{name}/%"));
        }
    }
    patterns
}

fn push_folder_subtree_filter(
    builder: &mut QueryBuilder<Sqlite>,
    column: &str,
    folder_ids: &[String],
) {
    let folder_ids = serde_json::to_string(folder_ids).unwrap_or_else(|_| "[]".into());
    builder.push(" AND ");
    builder.push(column);
    builder.push(
        " IN (
           WITH RECURSIVE selected_folder(id) AS (
             SELECT value FROM json_each(",
    );
    builder.push_bind(folder_ids);
    builder.push(
        ")
             UNION
             SELECT f.id FROM folders f
             JOIN selected_folder parent ON f.parent_id = parent.id
           )
           SELECT id FROM selected_folder
         )",
    );
}

fn apply_channel_filter(builder: &mut QueryBuilder<Sqlite>, filter: &ChannelFilter) {
    if !filter.labels.is_empty() {
        builder.push(
            " AND EXISTS (SELECT 1 FROM json_each(s.labels_json)
             WHERE lower(json_each.value) IN ",
        );
        push_string_values(builder, &filter.labels, true);
        builder.push(")");
    }
    if !filter.folder_ids.is_empty() {
        push_folder_subtree_filter(builder, "s.folder_id", &filter.folder_ids);
    }
    if !filter.include_tags.is_empty() {
        builder.push(
            " AND EXISTS (SELECT 1 FROM json_each(i.tags_json)
             WHERE lower(json_each.value) IN ",
        );
        push_string_values(builder, &filter.include_tags, true);
        builder.push(")");
    }
    if !filter.exclude_tags.is_empty() {
        builder.push(
            " AND NOT EXISTS (SELECT 1 FROM json_each(i.tags_json)
             WHERE lower(json_each.value) IN ",
        );
        push_string_values(builder, &filter.exclude_tags, true);
        builder.push(")");
    }

    if !filter.include_keywords.is_empty() {
        builder.push(" AND (");
        for (index, keyword) in filter.include_keywords.iter().enumerate() {
            if index > 0 {
                builder.push(" OR ");
            }
            let needle = like_pattern(keyword);
            builder.push("lower(i.title) LIKE ");
            builder.push_bind(needle.clone());
            builder.push(" ESCAPE '\\' OR lower(COALESCE(i.content_text, '')) LIKE ");
            builder.push_bind(needle);
            builder.push(" ESCAPE '\\'");
        }
        builder.push(")");
    }
    for keyword in &filter.exclude_keywords {
        let needle = like_pattern(keyword);
        builder.push(" AND lower(i.title) NOT LIKE ");
        builder.push_bind(needle.clone());
        builder.push(" ESCAPE '\\' AND lower(COALESCE(i.content_text, '')) NOT LIKE ");
        builder.push_bind(needle);
        builder.push(" ESCAPE '\\'");
    }

    if !filter.include_authors.is_empty() {
        builder.push(" AND lower(i.author) IN ");
        push_string_values(builder, &filter.include_authors, true);
    }
    if !filter.exclude_authors.is_empty() {
        builder.push(" AND (i.author IS NULL OR lower(i.author) NOT IN ");
        push_string_values(builder, &filter.exclude_authors, true);
        builder.push(")");
    }

    if !filter.include_domains.is_empty() {
        builder.push(" AND (");
        let mut first = true;
        for domain in &filter.include_domains {
            for pattern in domain_patterns(domain) {
                if !first {
                    builder.push(" OR ");
                }
                first = false;
                builder.push("lower(i.canonical_url) LIKE ");
                builder.push_bind(pattern);
            }
        }
        builder.push(")");
    }
    if !filter.exclude_domains.is_empty() {
        builder.push(" AND (i.canonical_url IS NULL OR NOT (");
        let mut first = true;
        for domain in &filter.exclude_domains {
            for pattern in domain_patterns(domain) {
                if !first {
                    builder.push(" OR ");
                }
                first = false;
                builder.push("lower(i.canonical_url) LIKE ");
                builder.push_bind(pattern);
            }
        }
        builder.push("))");
    }

    if !filter.languages.is_empty() {
        builder.push(" AND lower(i.language) IN ");
        push_string_values(builder, &filter.languages, true);
    }
    if filter.media_only {
        builder.push(" AND json_array_length(i.media_json) > 0");
    }
    if let Some(hours) = filter.max_age_hours {
        let cutoff = (Utc::now() - chrono::Duration::hours(hours as i64))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        builder.push(" AND COALESCE(i.published_at, i.fetched_at) >= ");
        builder.push_bind(cutoff);
    }
}

fn effective_sort(query: &ItemQuery) -> &'static str {
    if query.channel == "saved" {
        return "saved";
    }
    match query.sort.as_str() {
        "top" => "top",
        _ => "new",
    }
}

fn apply_filters(
    builder: &mut QueryBuilder<Sqlite>,
    query: &ItemQuery,
    effective_sort: &str,
    fts_enabled: bool,
    cursor: Option<&CursorData>,
) {
    if query.channel == "saved" {
        builder.push(" AND st.saved_at IS NOT NULL");
    } else {
        builder.push(" AND s.enabled = 1");
    }
    if !query.include_hidden_sources {
        builder.push(" AND s.hidden = 0");
    }
    if !query.view_source_labels.is_empty() {
        builder.push(
            " AND EXISTS (SELECT 1 FROM json_each(s.labels_json)
             WHERE lower(json_each.value) IN ",
        );
        push_string_values(builder, &query.view_source_labels, true);
        builder.push(")");
    }
    if !query.view_exclude_source_labels.is_empty() {
        builder.push(
            " AND NOT EXISTS (SELECT 1 FROM json_each(s.labels_json)
             WHERE lower(json_each.value) IN ",
        );
        push_string_values(builder, &query.view_exclude_source_labels, true);
        builder.push(")");
    }
    if !query.view_folder_ids.is_empty() {
        push_folder_subtree_filter(builder, "s.folder_id", &query.view_folder_ids);
    }
    builder.push(" AND st.hidden_at IS NULL");

    match query.state.as_str() {
        "saved" => {
            builder.push(" AND st.saved_at IS NOT NULL");
        }
        "all" => {}
        _ => {
            builder.push(" AND st.read_at IS NULL");
        }
    }

    if let Some(source) = query.source.as_deref() {
        builder.push(" AND i.source_id = ");
        builder.push_bind(source.to_string());
    }
    if !query.ids.is_empty() {
        builder.push(" AND i.id IN ");
        push_string_values(builder, &query.ids, false);
    }

    if !query.channel_sources.is_empty() {
        builder.push(" AND i.source_id IN ");
        push_string_values(builder, &query.channel_sources, false);
    } else if query
        .filter
        .as_ref()
        .is_some_and(|filter| filter.explicit_sources)
    {
        builder.push(" AND 0");
    }

    if let Some(filter) = query.filter.as_ref() {
        apply_channel_filter(builder, filter);
    }

    if let Some(search) = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if fts_enabled {
            builder.push(" AND i.id IN (SELECT item_id FROM items_fts WHERE items_fts MATCH ");
            builder.push_bind(fts_query(search));
            builder.push(")");
        } else {
            let needle = like_pattern(search);
            builder.push(" AND (lower(i.title) LIKE ");
            builder.push_bind(needle.clone());
            builder.push(" ESCAPE '\\' OR lower(COALESCE(i.content_text, '')) LIKE ");
            builder.push_bind(needle);
            builder.push(" ESCAPE '\\')");
        }
    }

    if let Some(cursor) = cursor {
        match effective_sort {
            "top" => {
                builder.push(" AND (COALESCE(i.score, 0) < ");
                builder.push_bind(cursor.score.unwrap_or(0.0));
                builder.push(" OR (COALESCE(i.score, 0) = ");
                builder.push_bind(cursor.score.unwrap_or(0.0));
                builder.push(" AND (COALESCE(i.published_at, i.fetched_at) < ");
                builder.push_bind(cursor.time.clone().unwrap_or_default());
                builder.push(" OR (COALESCE(i.published_at, i.fetched_at) = ");
                builder.push_bind(cursor.time.clone().unwrap_or_default());
                builder.push(" AND i.id < ");
                builder.push_bind(cursor.id.clone());
                builder.push("))))");
            }
            "saved" => {
                builder.push(" AND (COALESCE(st.saved_at, i.fetched_at) < ");
                builder.push_bind(cursor.time.clone().unwrap_or_default());
                builder.push(" OR (COALESCE(st.saved_at, i.fetched_at) = ");
                builder.push_bind(cursor.time.clone().unwrap_or_default());
                builder.push(" AND i.id < ");
                builder.push_bind(cursor.id.clone());
                builder.push("))");
            }
            _ => {
                builder.push(" AND (COALESCE(i.published_at, i.fetched_at) < ");
                builder.push_bind(cursor.time.clone().unwrap_or_default());
                builder.push(" OR (COALESCE(i.published_at, i.fetched_at) = ");
                builder.push_bind(cursor.time.clone().unwrap_or_default());
                builder.push(" AND i.id < ");
                builder.push_bind(cursor.id.clone());
                builder.push("))");
            }
        }
    }
}

pub async fn item_counts(
    pool: &SqlitePool,
    query: &ItemQuery,
    fts_enabled: bool,
) -> sqlx::Result<Counts> {
    let mut adjusted = query.clone();
    adjusted.state = "all".to_string();
    let effective_sort = effective_sort(query);
    // Count both in one pass. A group is unread if any visible copy is unread.
    let mut builder = QueryBuilder::<Sqlite>::new(
        "SELECT COUNT(DISTINCT COALESCE(i.dedupe_key, i.id)),
                COUNT(DISTINCT COALESCE(i.dedupe_key, i.id)) FILTER (WHERE st.read_at IS NULL)
         FROM items i
         JOIN sources s ON s.id = i.source_id
         LEFT JOIN item_state st ON st.item_id = i.id
         WHERE 1 = 1",
    );
    apply_filters(&mut builder, &adjusted, effective_sort, fts_enabled, None);
    let (total, unread) = builder.build_query_as().fetch_one(pool).await?;
    Ok(Counts { unread, total })
}

fn encode_cursor(sort: &str, row: &ItemSummaryRow) -> Option<String> {
    let time = if sort == "saved" {
        row.saved_at
            .clone()
            .or_else(|| Some(row.fetched_at.clone()))
    } else {
        row.published_at
            .clone()
            .or_else(|| Some(row.fetched_at.clone()))
    };
    let cursor = CursorData {
        sort: sort.to_string(),
        time,
        id: row.id.clone(),
        score: if sort == "top" { row.score } else { None },
    };
    URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&cursor).ok()?)
        .into()
}

fn item_has_reader_content(
    source_kind: &str,
    content_html: Option<&str>,
    content_text: Option<&str>,
    content_warning: Option<&str>,
    sensitive_media: bool,
    media_json: &str,
) -> bool {
    let has_text = [content_html, content_text]
        .into_iter()
        .flatten()
        .any(|value| !value.trim().is_empty());
    let has_warning = content_warning.is_some_and(|value| !value.trim().is_empty());
    if has_text || has_warning || sensitive_media {
        return true;
    }
    !stored_media(media_json).is_empty() && !matches!(source_kind, "youtube" | "twitch")
}

fn stored_media(media_json: &str) -> Vec<Media> {
    serde_json::from_str::<Vec<Media>>(media_json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|mut entry| {
            if !normalize::is_public_media_url(&entry.url) {
                return None;
            }
            entry.preview_url = entry
                .preview_url
                .filter(|value| normalize::is_public_media_url(value) && value != &entry.url);
            Some(entry)
        })
        .collect()
}

fn thumbnail_from_media(media_json: &str) -> Option<String> {
    stored_media(media_json)
        .into_iter()
        .find(|entry| entry.kind == "image")
        .map(|entry| entry.preview_url.unwrap_or(entry.url))
}

fn fts_query(raw: &str) -> String {
    raw.split_whitespace()
        .filter(|term| !term.is_empty())
        .map(|term| format!("\"{}\"*", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ")
}

#[derive(Debug, sqlx::FromRow)]
struct ItemDetailRow {
    id: String,
    source_id: String,
    source_kind: String,
    source_name: String,
    title: String,
    url: Option<String>,
    author: Option<String>,
    published_at: Option<String>,
    fetched_at: String,
    snippet: String,
    tags_json: String,
    score: Option<f64>,
    comments_count: Option<i64>,
    read_at: Option<String>,
    saved_at: Option<String>,
    hidden_at: Option<String>,
    seen_count: i64,
    dwell_ms: i64,
    content_html: Option<String>,
    content_text: Option<String>,
    content_warning: Option<String>,
    sensitive_media: i64,
    media_json: String,
    dedupe_key: Option<String>,
}

pub async fn get_item(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<ItemDetail>> {
    let row = sqlx::query_as::<_, ItemDetailRow>(
        "SELECT i.id, i.source_id, COALESCE(s.template, s.kind) AS source_kind, s.name AS source_name, i.title,
                i.url, i.author, i.published_at, i.fetched_at,
                substr(COALESCE(i.content_text, ''), 1, 320) AS snippet, i.tags_json, i.score,
                i.comments_count, st.read_at, st.saved_at, st.hidden_at,
                COALESCE(st.seen_count, 0) AS seen_count, COALESCE(st.dwell_ms, 0) AS dwell_ms,
                i.content_html, i.content_text, i.content_warning, i.sensitive_media, i.media_json,
                i.dedupe_key
         FROM items i
         JOIN sources s ON s.id = i.source_id
         LEFT JOIN item_state st ON st.item_id = i.id
         WHERE i.id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };

    let has_reader_content = item_has_reader_content(
        &row.source_kind,
        row.content_html.as_deref(),
        row.content_text.as_deref(),
        row.content_warning.as_deref(),
        row.sensitive_media != 0,
        &row.media_json,
    );

    let summary = ItemSummary {
        id: row.id.clone(),
        source_id: row.source_id.clone(),
        source_kind: row.source_kind,
        source_name: row.source_name,
        title: row.title,
        url: row.url,
        author: row.author,
        published_at: row.published_at,
        fetched_at: row.fetched_at,
        snippet: snippet(&row.snippet, 320),
        thumbnail: thumbnail_from_media(&row.media_json),
        tags: serde_json::from_str(&row.tags_json).unwrap_or_default(),
        score: row.score,
        comments: row.comments_count,
        content_warning: row.content_warning.clone(),
        sensitive_media: row.sensitive_media != 0,
        has_reader_content,
        state: ItemStateView {
            read: row.read_at.is_some(),
            saved: row.saved_at.is_some(),
            hidden: row.hidden_at.is_some(),
            seen_count: row.seen_count,
            dwell_ms: row.dwell_ms,
        },
    };

    let also_on = if let Some(key) = row.dedupe_key.as_deref() {
        sqlx::query(
            "SELECT i.id, s.name AS source_name, i.title, i.url
             FROM items i JOIN sources s ON s.id = i.source_id
             WHERE i.dedupe_key = ? AND i.id <> ? LIMIT 10",
        )
        .bind(key)
        .bind(id)
        .fetch_all(pool)
        .await?
        .into_iter()
        .filter_map(|item| {
            Some(AlsoOn {
                id: item.try_get("id").ok()?,
                source_name: item.try_get("source_name").ok()?,
                title: item.try_get("title").ok()?,
                url: item.try_get("url").ok()?,
            })
        })
        .collect()
    } else {
        Vec::new()
    };

    let media = stored_media(&row.media_json);

    Ok(Some(ItemDetail {
        summary,
        content_html: row.content_html,
        content_text: row.content_text,
        media,
        also_on,
    }))
}

#[derive(Debug, Clone, Default)]
pub struct StatePatch {
    pub read: Option<bool>,
    pub saved: Option<bool>,
    pub hidden: Option<bool>,
}

pub async fn set_item_state(
    pool: &SqlitePool,
    item_id: &str,
    patch: StatePatch,
) -> sqlx::Result<Option<ItemStateView>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM items WHERE id = ?")
        .bind(item_id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        tx.rollback().await?;
        return Ok(None);
    }

    let current = sqlx::query(
        "SELECT read_at, saved_at, hidden_at, seen_count, dwell_ms FROM item_state WHERE item_id = ?",
    )
    .bind(item_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (read_at, saved_at, hidden_at, seen_count, dwell_ms) = match current {
        Some(row) => (
            row.try_get::<Option<String>, _>("read_at")?,
            row.try_get::<Option<String>, _>("saved_at")?,
            row.try_get::<Option<String>, _>("hidden_at")?,
            row.try_get::<i64, _>("seen_count")?,
            row.try_get::<i64, _>("dwell_ms")?,
        ),
        None => (None, None, None, 0, 0),
    };
    let now = now_rfc3339();
    let read_at = match patch.read {
        Some(true) => Some(now.clone()),
        Some(false) => None,
        None => read_at,
    };
    let saved_at = match patch.saved {
        Some(true) => Some(now.clone()),
        Some(false) => None,
        None => saved_at,
    };
    let hidden_at = match patch.hidden {
        Some(true) => Some(now.clone()),
        Some(false) => None,
        None => hidden_at,
    };

    sqlx::query(
        "INSERT INTO item_state
         (item_id, read_at, saved_at, hidden_at, seen_count, dwell_ms, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(item_id) DO UPDATE SET read_at = excluded.read_at,
         saved_at = excluded.saved_at, hidden_at = excluded.hidden_at, updated_at = excluded.updated_at",
    )
    .bind(item_id)
    .bind(&read_at)
    .bind(&saved_at)
    .bind(&hidden_at)
    .bind(seen_count)
    .bind(dwell_ms)
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    bump_content_generation_tx(&mut tx).await?;
    tx.commit().await?;

    Ok(Some(ItemStateView {
        read: read_at.is_some(),
        saved: saved_at.is_some(),
        hidden: hidden_at.is_some(),
        seen_count,
        dwell_ms,
    }))
}

pub async fn record_interaction(
    pool: &SqlitePool,
    item_id: &str,
    kind: &str,
    value: f64,
    surface: Option<&str>,
) -> sqlx::Result<bool> {
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM items WHERE id = ?")
        .bind(item_id)
        .fetch_optional(pool)
        .await?;
    if exists.is_none() {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO interactions (item_id, kind, value, surface, created_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(item_id)
    .bind(kind)
    .bind(value)
    .bind(surface)
    .bind(now_rfc3339())
    .execute(pool)
    .await?;

    if kind == "dwell" {
        let delta = value.max(0.0).round() as i64;
        sqlx::query(
            "UPDATE item_state SET dwell_ms = dwell_ms + ?, updated_at = ? WHERE item_id = ?",
        )
        .bind(delta)
        .bind(now_rfc3339())
        .bind(item_id)
        .execute(pool)
        .await?;
    }
    Ok(true)
}

pub async fn record_impressions(
    pool: &SqlitePool,
    ids: &[String],
    _surface: Option<&str>,
) -> sqlx::Result<()> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for id in ids.iter().take(100) {
        sqlx::query(
            "INSERT INTO item_state (item_id, seen_count, last_shown_at, updated_at)
             SELECT id, 1, ?, ? FROM items WHERE id = ?
             ON CONFLICT(item_id) DO UPDATE SET seen_count = seen_count + 1,
             last_shown_at = excluded.last_shown_at, updated_at = excluded.updated_at",
        )
        .bind(&now)
        .bind(&now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    if !ids.is_empty() {
        sqlx::query(BUMP_RANK_GENERATION).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

const MEDIA_CACHE_MAX_BYTES: i64 = 256 * 1024 * 1024;
const MEDIA_CACHE_MAX_ROWS: i64 = 5_000;

pub async fn get_cached_media(
    pool: &SqlitePool,
    url_hash: &str,
) -> sqlx::Result<Option<(String, Vec<u8>)>> {
    let row = sqlx::query("SELECT content_type, bytes FROM media_cache WHERE url_hash = ?")
        .bind(url_hash)
        .fetch_optional(pool)
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let content_type: String = row.try_get("content_type")?;
    let bytes: Vec<u8> = row.try_get("bytes")?;
    let _ = sqlx::query("UPDATE media_cache SET last_used_at = ? WHERE url_hash = ?")
        .bind(now_rfc3339())
        .bind(url_hash)
        .execute(pool)
        .await;
    Ok(Some((content_type, bytes)))
}

pub async fn store_cached_media(
    pool: &SqlitePool,
    url_hash: &str,
    url: &str,
    content_type: &str,
    bytes: &[u8],
) -> sqlx::Result<()> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "INSERT INTO media_cache
         (url_hash, url, content_type, bytes, size_bytes, fetched_at, last_used_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(url_hash) DO UPDATE SET content_type = excluded.content_type,
         bytes = excluded.bytes, size_bytes = excluded.size_bytes,
         fetched_at = excluded.fetched_at, last_used_at = excluded.last_used_at",
    )
    .bind(url_hash)
    .bind(url)
    .bind(content_type)
    .bind(bytes)
    .bind(bytes.len() as i64)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let mut total: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(size_bytes), 0) FROM media_cache")
        .fetch_one(&mut *tx)
        .await?;
    let mut rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM media_cache")
        .fetch_one(&mut *tx)
        .await?;
    while total > MEDIA_CACHE_MAX_BYTES || rows > MEDIA_CACHE_MAX_ROWS {
        let deleted = sqlx::query(
            "DELETE FROM media_cache WHERE url_hash IN
             (SELECT url_hash FROM media_cache ORDER BY last_used_at, url_hash LIMIT 20)",
        )
        .execute(&mut *tx)
        .await?
        .rows_affected() as i64;
        if deleted == 0 {
            break;
        }
        total = sqlx::query_scalar("SELECT COALESCE(SUM(size_bytes), 0) FROM media_cache")
            .fetch_one(&mut *tx)
            .await?;
        rows = sqlx::query_scalar("SELECT COUNT(*) FROM media_cache")
            .fetch_one(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn list_hidden_items(pool: &SqlitePool, limit: i64) -> sqlx::Result<Vec<ItemSummary>> {
    let sql = format!(
        "SELECT i.id, i.source_id, COALESCE(s.template, s.kind) AS source_kind, s.name AS source_name, i.title,
                i.url, i.author, i.published_at, i.fetched_at,
                substr(COALESCE(i.content_text, ''), 1, 320) AS snippet, i.tags_json,
                i.media_json, i.score, i.comments_count, i.content_warning, i.sensitive_media,
                {HAS_READER_CONTENT_SQL} AS has_reader_content,
                st.read_at,
                st.saved_at, st.hidden_at, COALESCE(st.seen_count, 0) AS seen_count,
                COALESCE(st.dwell_ms, 0) AS dwell_ms, i.dedupe_key
         FROM items i
         JOIN sources s ON s.id = i.source_id
         JOIN item_state st ON st.item_id = i.id
         WHERE st.hidden_at IS NOT NULL AND s.hidden = 0
         ORDER BY st.hidden_at DESC, i.id DESC
         LIMIT ?"
    );
    let rows = sqlx::query_as::<_, ItemSummaryRow>(sqlx::AssertSqlSafe(sql))
        .bind(limit.clamp(1, 200))
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(ItemSummaryRow::into_summary).collect())
}

pub async fn mark_items_read(
    pool: &SqlitePool,
    query: &ItemQuery,
    fts_enabled: bool,
) -> sqlx::Result<usize> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut builder = QueryBuilder::<Sqlite>::new("UPDATE item_state SET read_at = ");
    builder.push_bind(&now);
    builder.push(", updated_at = ");
    builder.push_bind(&now);
    builder.push(
        " WHERE item_id IN (SELECT i.id FROM items i
         JOIN sources s ON s.id = i.source_id
         LEFT JOIN item_state st ON st.item_id = i.id
         WHERE 1 = 1",
    );
    apply_filters(
        &mut builder,
        query,
        effective_sort(query),
        fts_enabled,
        None,
    );
    builder.push(")");
    let result = builder.build().execute(&mut *tx).await?;
    if result.rows_affected() > 0 {
        bump_content_generation_tx(&mut tx).await?;
    }
    tx.commit().await?;
    Ok(result.rows_affected() as usize)
}

pub async fn prune_media_cache(pool: &SqlitePool) -> sqlx::Result<usize> {
    let cutoff = (Utc::now() - chrono::Duration::days(90))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let removed = sqlx::query("DELETE FROM media_cache WHERE last_used_at < ?")
        .bind(cutoff)
        .execute(&mut *tx)
        .await?
        .rows_affected() as usize;
    tx.commit().await?;
    Ok(removed)
}

pub async fn prune(
    pool: &SqlitePool,
    retention_days: u64,
    fts_enabled: bool,
) -> sqlx::Result<usize> {
    let cutoff = (Utc::now() - chrono::Duration::days(retention_days as i64))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let fetched_grace_cutoff = (Utc::now() - chrono::Duration::days(1))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let raw_cutoff = (Utc::now() - chrono::Duration::days(7))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let removed = sqlx::query(
        "DELETE FROM items
         WHERE id IN (
           SELECT i.id FROM items i
           JOIN sources s ON s.id = i.source_id
           LEFT JOIN item_state st ON st.item_id = i.id
           WHERE st.saved_at IS NULL
             AND i.fetched_at < ?
             AND COALESCE(i.published_at, i.fetched_at) <
                 CASE
                   WHEN s.retention_days IS NULL THEN ?
                   ELSE strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-' || s.retention_days || ' days')
                 END
         )",
    )
    .bind(&fetched_grace_cutoff)
    .bind(&cutoff)
    .execute(&mut *tx)
    .await?
    .rows_affected() as usize;
    if removed > 0 {
        bump_content_generation_tx(&mut tx).await?;
    }
    if fts_enabled {
        sqlx::query("DELETE FROM items_fts WHERE item_id NOT IN (SELECT id FROM items)")
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE items SET raw_json = NULL WHERE fetched_at < ? AND raw_json IS NOT NULL")
        .bind(&raw_cutoff)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM fetch_runs WHERE started_at < ?")
        .bind(
            (Utc::now() - chrono::Duration::days(30))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        )
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO meta (key, value) VALUES ('last_prune_at', ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(now_rfc3339())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let _ = sqlx::query("PRAGMA optimize").execute(pool).await;
    Ok(removed)
}

const ITEM_PAYLOAD_BYTES: &str = "length(COALESCE(i.title, '')) + length(COALESCE(i.summary_html, '')) + \
    length(COALESCE(i.content_html, '')) + length(COALESCE(i.content_text, '')) + \
    length(COALESCE(i.raw_json, '')) + length(COALESCE(i.media_json, '')) + \
    length(COALESCE(i.tags_json, ''))";

#[derive(Debug, Clone, Serialize)]
pub struct SizePruneOutcome {
    pub deleted: usize,
    pub media_cleared: usize,
    pub db_bytes: u64,
    pub wal_bytes: u64,
    pub limit_bytes: u64,
    pub over_limit: bool,
    pub saved_items: i64,
    pub saved_bytes: u64,
}

async fn saved_payload(pool: &SqlitePool) -> sqlx::Result<(i64, u64)> {
    let sql = format!(
        "SELECT COUNT(*), COALESCE(SUM({ITEM_PAYLOAD_BYTES}), 0)
         FROM items i JOIN item_state st ON st.item_id = i.id
         WHERE st.saved_at IS NOT NULL"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await?;
    let count: i64 = row.try_get(0)?;
    let bytes: i64 = row.try_get(1)?;
    Ok((count, bytes.max(0) as u64))
}

async fn unsaved_payload(pool: &SqlitePool) -> sqlx::Result<(i64, u64)> {
    let sql = format!(
        "SELECT COUNT(*), COALESCE(SUM({ITEM_PAYLOAD_BYTES}), 0)
         FROM items i LEFT JOIN item_state st ON st.item_id = i.id
         WHERE st.saved_at IS NULL"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await?;
    let count: i64 = row.try_get(0)?;
    let bytes: i64 = row.try_get(1)?;
    Ok((count, bytes.max(0) as u64))
}

async fn delete_oldest_unsaved(
    pool: &SqlitePool,
    limit: i64,
    fts_enabled: bool,
) -> sqlx::Result<usize> {
    if limit <= 0 {
        return Ok(0);
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let removed = sqlx::query(
        "DELETE FROM items
         WHERE id IN (
           SELECT i.id FROM items i
           LEFT JOIN item_state st ON st.item_id = i.id
           WHERE st.saved_at IS NULL
           ORDER BY COALESCE(i.published_at, i.fetched_at) ASC, i.id ASC
           LIMIT ?
         )",
    )
    .bind(limit)
    .execute(&mut *tx)
    .await?
    .rows_affected() as usize;
    if removed > 0 {
        bump_content_generation_tx(&mut tx).await?;
        if fts_enabled {
            sqlx::query("DELETE FROM items_fts WHERE item_id NOT IN (SELECT id FROM items)")
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(removed)
}

async fn clear_media_cache(pool: &SqlitePool) -> sqlx::Result<usize> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let removed = sqlx::query("DELETE FROM media_cache")
        .execute(&mut *tx)
        .await?
        .rows_affected() as usize;
    tx.commit().await?;
    Ok(removed)
}

async fn compact_database(pool: &SqlitePool) -> sqlx::Result<()> {
    let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(pool)
        .await;
    sqlx::query("VACUUM").execute(pool).await?;
    let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(pool)
        .await;
    Ok(())
}

/// Enforce the configured physical database size. Media cache is disposable
/// and cleared first; then the oldest unsaved items are removed in bounded
/// batches. Saved items are never deleted.
pub async fn enforce_db_size_limit(
    pool: &SqlitePool,
    db_path: &std::path::Path,
    limit_bytes: u64,
    fts_enabled: bool,
) -> sqlx::Result<SizePruneOutcome> {
    let (saved_items, saved_bytes) = saved_payload(pool).await?;
    if limit_bytes == 0 {
        let (db_bytes, wal_bytes) = crate::db::file_sizes(db_path);
        return Ok(SizePruneOutcome {
            deleted: 0,
            media_cleared: 0,
            db_bytes,
            wal_bytes,
            limit_bytes,
            over_limit: false,
            saved_items,
            saved_bytes,
        });
    }

    let mut deleted = 0usize;
    let mut media_cleared = 0usize;
    let mut cache_cleared = false;
    for _ in 0..6 {
        let (db_bytes, wal_bytes) = crate::db::file_sizes(db_path);
        let total = db_bytes.saturating_add(wal_bytes);
        if total <= limit_bytes {
            break;
        }

        if !cache_cleared {
            cache_cleared = true;
            media_cleared = clear_media_cache(pool).await?;
            if media_cleared > 0 {
                if compact_database(pool).await.is_err() {
                    break;
                }
                continue;
            }
        }

        let (count, payload) = unsaved_payload(pool).await?;
        if count == 0 {
            break;
        }
        let over = total.saturating_sub(limit_bytes);
        let average = if count == 0 {
            0
        } else {
            payload / count as u64
        };
        // Indexes, FTS, and page overhead make the file larger than the text
        // payload. Budget three times the measured payload, with a floor.
        let effective = average.saturating_mul(3).max(8192);
        // Do not let one oversized feed run delete an unbounded number of
        // rows in a single maintenance pass.
        let needed = over.div_ceil(effective).clamp(1, 5000).min(count as u64) as i64;
        let removed = delete_oldest_unsaved(pool, needed, fts_enabled).await?;
        if removed == 0 {
            break;
        }
        deleted += removed;
        if compact_database(pool).await.is_err() {
            break;
        }
    }

    let (db_bytes, wal_bytes) = crate::db::file_sizes(db_path);
    let over_limit = limit_bytes > 0 && db_bytes.saturating_add(wal_bytes) > limit_bytes;
    if deleted > 0 || media_cleared > 0 {
        let _ = sqlx::query(
            "INSERT INTO meta (key, value) VALUES ('last_size_prune_at', ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(now_rfc3339())
        .execute(pool)
        .await;
    }
    Ok(SizePruneOutcome {
        deleted,
        media_cleared,
        db_bytes,
        wal_bytes,
        limit_bytes,
        over_limit,
        saved_items,
        saved_bytes,
    })
}

fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

/// Add a thumbnail for existing rows that have an image in their stored HTML
/// but no media entry yet. Explicit adapter media is never overwritten.
/// Older Civitai/Lemmy/PieFed/Mastodon versions put machine NSFW flags into
/// `content_warning`. Move those to the separate sensitive-media flag so the
/// UI blurs the thumbnail without showing warning text.
pub async fn backfill_sensitive_media(pool: &SqlitePool) -> sqlx::Result<usize> {
    let result = sqlx::query(
        "UPDATE items SET sensitive_media = 1, content_warning = NULL
         WHERE content_warning IN ('NSFW model', 'NSFW media', 'NSFW', 'Sensitive media')",
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected() as usize)
}

pub async fn backfill_item_media(pool: &SqlitePool) -> sqlx::Result<usize> {
    let rows = sqlx::query(
        "SELECT id, content_html, summary_html FROM items
         WHERE media_json IS NULL OR media_json = '[]'",
    )
    .fetch_all(pool)
    .await?;
    let mut updated = 0usize;
    let now = now_rfc3339();
    for row in rows {
        let id: String = row.try_get("id")?;
        let content_html: Option<String> = row.try_get("content_html")?;
        let summary_html: Option<String> = row.try_get("summary_html")?;
        let Some(url) = content_html
            .as_deref()
            .and_then(normalize::first_image_url)
            .or_else(|| summary_html.as_deref().and_then(normalize::first_image_url))
        else {
            continue;
        };
        if !normalize::is_public_media_url(&url) {
            continue;
        }
        let media = vec![Media {
            url,
            preview_url: None,
            kind: "image".to_string(),
            alt: None,
            width: None,
            height: None,
        }];
        let media_json = serde_json::to_string(&media).unwrap_or_else(|_| "[]".to_string());
        sqlx::query("UPDATE items SET media_json = ?, updated_at = ? WHERE id = ?")
            .bind(media_json)
            .bind(&now)
            .bind(&id)
            .execute(pool)
            .await?;
        updated += 1;
    }
    Ok(updated)
}

/// Upgrade existing rows that predate server-side Markdown rendering. Summary
/// HTML is preferred when present; otherwise the stored text is rendered as
/// Markdown. The plain text is refreshed so list snippets and search no longer
/// expose `**` or `[links][1]`.
pub async fn backfill_content_html(pool: &SqlitePool) -> sqlx::Result<usize> {
    let rows = sqlx::query(
        "SELECT id, url, summary_html, content_text FROM items WHERE content_html IS NULL",
    )
    .fetch_all(pool)
    .await?;
    let mut updated = 0usize;
    let now = now_rfc3339();
    for row in rows {
        let id: String = row.try_get("id")?;
        let url: Option<String> = row.try_get("url")?;
        let summary: Option<String> = row.try_get("summary_html")?;
        let text: Option<String> = row.try_get("content_text")?;
        let html = if let Some(summary) = summary.filter(|summary| summary.contains('<')) {
            summary
        } else if let Some(text) = text {
            normalize::markdown_to_html(&text, url.as_deref())
        } else {
            continue;
        };
        let plain = normalize::truncate(
            collapse_whitespace_preserving_paragraphs(&html_to_text(&html)),
            200_000,
        );
        sqlx::query(
            "UPDATE items SET content_html = ?, content_text = ?, updated_at = ? WHERE id = ?",
        )
        .bind(html)
        .bind(plain)
        .bind(&now)
        .bind(&id)
        .execute(pool)
        .await?;
        updated += 1;
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NormalizedItem;
    use crate::normalize;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    async fn test_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("migrations");
        pool
    }

    fn prepared(external_id: &str, url: &str) -> crate::normalize::PreparedItem {
        normalize::prepare(
            NormalizedItem {
                external_id: external_id.to_string(),
                url: Some(url.to_string()),
                title: "Shared story".to_string(),
                author: Some("alice".to_string()),
                author_url: None,
                published_at: None,
                summary_html: Some("<p>Hello</p>".to_string()),
                content_warning: None,
                sensitive_media: false,
                content_html: None,
                content_text: Some("Hello".to_string()),
                language: Some("en".to_string()),
                tags: vec!["rust".to_string()],
                media: Vec::new(),
                score: Some(4.0),
                comments_count: Some(2),
                dedupe_url: None,
                raw_json: None,
            },
            "rss",
        )
    }

    #[tokio::test]
    async fn groups_cross_source_duplicates_and_persists_state() {
        let pool = test_pool().await;
        let first = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "First".to_string(),
                config: serde_json::json!({"url": "https://example.com/one"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        let second = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Second".to_string(),
                config: serde_json::json!({"url": "https://example.com/two"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();

        upsert_items(
            &pool,
            &first.id,
            &[prepared("one", "https://example.com/shared?utm_source=one")],
            false,
        )
        .await
        .unwrap();
        upsert_items(
            &pool,
            &second.id,
            &[prepared("two", "https://example.com/shared?utm_source=two")],
            false,
        )
        .await
        .unwrap();

        let query = ItemQuery {
            channel: "all".to_string(),
            state: "all".to_string(),
            sort: "new".to_string(),
            limit: 30,
            ..ItemQuery::default()
        };
        let page = list_items(&pool, &query, false).await.unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.counts.unwrap().total, 1);

        let detail = get_item(&pool, &page.items[0].id)
            .await
            .unwrap()
            .expect("detail");
        assert_eq!(detail.also_on.len(), 1);

        let state = set_item_state(
            &pool,
            &page.items[0].id,
            StatePatch {
                read: Some(true),
                saved: Some(true),
                hidden: None,
            },
        )
        .await
        .unwrap()
        .expect("state");
        assert!(state.read);
        assert!(state.saved);
        let counts = item_counts(&pool, &query, false).await.unwrap();
        assert_eq!((counts.total, counts.unread), (1, 1));

        let saved_query = ItemQuery {
            channel: "saved".to_string(),
            state: "all".to_string(),
            sort: "new".to_string(),
            limit: 30,
            ..ItemQuery::default()
        };
        let saved = list_items(&pool, &saved_query, false).await.unwrap();
        assert_eq!(saved.items.len(), 1);
        assert_eq!(saved.counts.unwrap().unread, 0);

        let generation = content_generation(&pool).await.unwrap();
        let rank_before = rank_generation(&pool).await.unwrap();
        record_impressions(&pool, &[page.items[0].id.clone()], Some("list"))
            .await
            .unwrap();
        assert!(rank_generation(&pool).await.unwrap() > rank_before);
        assert_eq!(content_generation(&pool).await.unwrap(), generation);
        let detail = get_item(&pool, &page.items[0].id)
            .await
            .unwrap()
            .expect("detail after impression");
        assert_eq!(detail.summary.state.seen_count, 1);
    }
    fn channel_item(
        external_id: &str,
        url: &str,
        title: &str,
        tags: &[&str],
        language: &str,
        media: Vec<Media>,
    ) -> crate::normalize::PreparedItem {
        normalize::prepare(
            NormalizedItem {
                external_id: external_id.to_string(),
                url: Some(url.to_string()),
                title: title.to_string(),
                author: Some("alice".to_string()),
                author_url: None,
                published_at: None,
                summary_html: None,
                content_warning: None,
                sensitive_media: false,
                content_html: None,
                content_text: Some(title.to_string()),
                language: Some(language.to_string()),
                tags: tags.iter().map(|tag| tag.to_string()).collect(),
                media,
                score: None,
                comments_count: None,
                dedupe_url: None,
                raw_json: None,
            },
            "rss",
        )
    }

    #[tokio::test]
    async fn seeds_a_normal_all_channel_once() {
        let pool = test_pool().await;
        assert!(backfill_all_channel(&pool).await.unwrap());
        let channels = list_channels(&pool).await.unwrap();
        let all = channels
            .iter()
            .find(|channel| channel.name == "All")
            .expect("seeded All channel");
        assert!(!all.filter().explicit_sources);
        assert_eq!(
            channels
                .iter()
                .filter(|channel| channel.name == "All")
                .count(),
            1
        );
        assert!(!backfill_all_channel(&pool).await.unwrap());
        assert!(delete_channel(&pool, &all.id).await.unwrap());
        assert!(!backfill_all_channel(&pool).await.unwrap());
        assert!(
            list_channels(&pool)
                .await
                .unwrap()
                .iter()
                .all(|channel| channel.name != "All")
        );
    }

    #[tokio::test]
    async fn channels_filter_items_and_round_trip() {
        let pool = test_pool().await;
        let alpha = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Alpha".to_string(),
                config: serde_json::json!({"url": "https://alpha.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        let beta = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Beta".to_string(),
                config: serde_json::json!({"url": "https://beta.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();

        upsert_items(
            &pool,
            &alpha.id,
            &[
                channel_item(
                    "rust",
                    "https://rust-lang.org/blog/compiler",
                    "Rust compiler news",
                    &["rust", "compiler"],
                    "en",
                    Vec::new(),
                ),
                channel_item(
                    "crypto",
                    "https://example.com/giveaway",
                    "Crypto giveaway",
                    &["crypto"],
                    "en",
                    Vec::new(),
                ),
            ],
            false,
        )
        .await
        .unwrap();
        upsert_items(
            &pool,
            &beta.id,
            &[
                channel_item(
                    "model",
                    "https://huggingface.co/blog/model",
                    "Model release",
                    &["ai", "model"],
                    "en",
                    vec![Media {
                        url: "https://huggingface.co/model.png".to_string(),
                        preview_url: None,
                        kind: "image".to_string(),
                        alt: None,
                        width: None,
                        height: None,
                    }],
                ),
                channel_item(
                    "german",
                    "https://example.de/nachricht",
                    "Deutsche Nachricht",
                    &["news"],
                    "de",
                    Vec::new(),
                ),
            ],
            false,
        )
        .await
        .unwrap();

        let filtered = |filter: ChannelFilter, sources: Vec<String>| {
            let pool = pool.clone();
            async move {
                let query = ItemQuery {
                    channel: "all".to_string(),
                    state: "all".to_string(),
                    sort: "new".to_string(),
                    limit: 30,
                    filter: Some(filter.sanitize().expect("filter")),
                    channel_sources: sources,
                    ..ItemQuery::default()
                };
                list_items(&pool, &query, false).await.unwrap()
            }
        };

        let by_tag = filtered(
            ChannelFilter {
                include_tags: vec!["rust".to_string()],
                ..ChannelFilter::default()
            },
            Vec::new(),
        )
        .await;
        assert_eq!(by_tag.items.len(), 1);
        assert_eq!(by_tag.items[0].title, "Rust compiler news");

        let by_keyword = filtered(
            ChannelFilter {
                include_keywords: vec!["compiler".to_string()],
                ..ChannelFilter::default()
            },
            Vec::new(),
        )
        .await;
        assert_eq!(by_keyword.items.len(), 1);

        let by_keywords = filtered(
            ChannelFilter {
                include_keywords: vec!["compiler".to_string(), "model".to_string()],
                ..ChannelFilter::default()
            },
            Vec::new(),
        )
        .await;
        assert_eq!(by_keywords.items.len(), 2);

        let by_domain = filtered(
            ChannelFilter {
                include_domains: vec!["huggingface.co".to_string()],
                ..ChannelFilter::default()
            },
            Vec::new(),
        )
        .await;
        assert_eq!(by_domain.items.len(), 1);
        assert_eq!(by_domain.items[0].title, "Model release");

        let by_language = filtered(
            ChannelFilter {
                languages: vec!["de".to_string()],
                ..ChannelFilter::default()
            },
            Vec::new(),
        )
        .await;
        assert_eq!(by_language.items.len(), 1);

        let media_only = filtered(
            ChannelFilter {
                media_only: true,
                ..ChannelFilter::default()
            },
            Vec::new(),
        )
        .await;
        assert_eq!(media_only.items.len(), 1);

        let excluded = filtered(
            ChannelFilter {
                exclude_tags: vec!["crypto".to_string()],
                ..ChannelFilter::default()
            },
            Vec::new(),
        )
        .await;
        assert_eq!(excluded.items.len(), 3);

        let by_source = filtered(ChannelFilter::default(), vec![alpha.id.clone()]).await;
        assert_eq!(by_source.items.len(), 2);

        let channel = create_channel(
            &pool,
            NewChannel {
                name: "Rust".to_string(),
                filter: ChannelFilter {
                    include_tags: vec!["rust".to_string()],
                    ..ChannelFilter::default()
                },
                sort: "top".to_string(),
                position: None,
                enabled: true,
                hidden: true,
                views: Vec::new(),
                source_ids: vec![alpha.id.clone()],
            },
        )
        .await
        .unwrap();
        assert_eq!(channel.name, "Rust");
        assert!(channel.hidden());
        assert_eq!(
            channel_source_ids(&pool, &channel.id).await.unwrap(),
            vec![alpha.id.clone()]
        );

        let updated = update_channel(
            &pool,
            &channel.id,
            ChannelUpdate {
                name: "Rust and AI".to_string(),
                filter: ChannelFilter::default(),
                sort: "new".to_string(),
                position: channel.position,
                enabled: true,
                hidden: false,
                views: Vec::new(),
                source_ids: vec![alpha.id.clone(), beta.id.clone()],
            },
        )
        .await
        .unwrap()
        .expect("updated");
        assert_eq!(updated.name, "Rust and AI");
        assert!(!updated.hidden());
        assert_eq!(
            channel_source_ids(&pool, &channel.id).await.unwrap().len(),
            2
        );

        let listed = list_channels(&pool).await.unwrap();
        assert_eq!(listed.len(), 1);
        reorder_channels(&pool, std::slice::from_ref(&channel.id))
            .await
            .unwrap();
        assert!(delete_channel(&pool, &channel.id).await.unwrap());
        assert!(list_channels(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn folders_nest_and_delete_moves_children_up() {
        let pool = test_pool().await;
        let root = create_folder(&pool, "Video", None, true).await.unwrap();
        assert!(root.hidden());
        let shown = update_folder(&pool, &root.id, "Video", None, false)
            .await
            .unwrap()
            .unwrap();
        assert!(!shown.hidden());
        let child = create_folder(&pool, "YouTube", Some(&root.id), false)
            .await
            .unwrap();
        let grandchild = create_folder(&pool, "Channels", Some(&child.id), false)
            .await
            .unwrap();
        assert!(
            folder_is_within(&pool, &grandchild.id, &root.id)
                .await
                .unwrap()
        );
        assert!(
            !folder_is_within(&pool, &root.id, &grandchild.id)
                .await
                .unwrap()
        );

        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Channel".to_string(),
                config: serde_json::json!({"url": "https://example.com/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: Some(child.id.clone()),
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        assert_eq!(source.folder_id.as_deref(), Some(child.id.as_str()));

        assert!(delete_folder(&pool, &child.id, false).await.unwrap());
        let source = get_source(&pool, &source.id).await.unwrap().unwrap();
        assert_eq!(source.folder_id.as_deref(), Some(root.id.as_str()));
        let moved = get_folder(&pool, &grandchild.id).await.unwrap().unwrap();
        assert_eq!(moved.parent_id.as_deref(), Some(root.id.as_str()));

        assert!(delete_folder(&pool, &root.id, false).await.unwrap());
        let source = get_source(&pool, &source.id).await.unwrap().unwrap();
        assert!(source.folder_id.is_none());
        let moved = get_folder(&pool, &grandchild.id).await.unwrap().unwrap();
        assert!(moved.parent_id.is_none());
    }

    #[tokio::test]
    async fn channel_view_filters_add_source_labels_and_item_rules() {
        let pool = test_pool().await;
        let creator = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Creator".to_string(),
                config: serde_json::json!({"url": "https://creator.example/feed"}),
                labels: vec!["vtuber".to_string(), "vtuber-creator".to_string()],
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        let clips = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Clips".to_string(),
                config: serde_json::json!({"url": "https://clips.example/feed"}),
                labels: vec!["vtuber".to_string(), "vtuber-clips".to_string()],
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        upsert_items(
            &pool,
            &creator.id,
            &[channel_item(
                "debut",
                "https://creator.example/debut",
                "New VTuber debut stream",
                &[],
                "en",
                Vec::new(),
            )],
            false,
        )
        .await
        .unwrap();
        upsert_items(
            &pool,
            &clips.id,
            &[channel_item(
                "clip",
                "https://clips.example/clip",
                "Funny clip compilation",
                &[],
                "en",
                Vec::new(),
            )],
            false,
        )
        .await
        .unwrap();

        let view = crate::model::ChannelViewFilter {
            id: "clips".to_string(),
            name: "Clips".to_string(),
            source_labels: vec!["vtuber-clips".to_string()],
            ..crate::model::ChannelViewFilter::default()
        };
        let mut base = ChannelFilter {
            labels: vec!["vtuber".to_string()],
            ..ChannelFilter::default()
        };
        view.merge_into(&mut base);
        let query = ItemQuery {
            channel: "all".to_string(),
            state: "all".to_string(),
            sort: "new".to_string(),
            limit: 10,
            filter: Some(base),
            view_source_labels: view.source_labels,
            ..ItemQuery::default()
        };
        let page = list_items(&pool, &query, false).await.unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].title, "Funny clip compilation");

        let mut keyword_view = crate::model::ChannelViewFilter {
            id: "debuts".to_string(),
            name: "Debuts".to_string(),
            include_keywords: vec!["debut".to_string()],
            ..crate::model::ChannelViewFilter::default()
        };
        keyword_view = keyword_view.sanitize().unwrap();
        let mut base = ChannelFilter {
            labels: vec!["vtuber-creator".to_string()],
            ..ChannelFilter::default()
        };
        keyword_view.merge_into(&mut base);
        let query = ItemQuery {
            channel: "all".to_string(),
            state: "all".to_string(),
            sort: "new".to_string(),
            limit: 10,
            filter: Some(base),
            view_source_labels: keyword_view.source_labels,
            ..ItemQuery::default()
        };
        let page = list_items(&pool, &query, false).await.unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].title, "New VTuber debut stream");
    }

    #[tokio::test]
    async fn channel_folder_filter_includes_subfolders() {
        let pool = test_pool().await;
        let root = create_folder(&pool, "Root", None, false).await.unwrap();
        let child = create_folder(&pool, "Child", Some(&root.id), false)
            .await
            .unwrap();
        let outside = create_folder(&pool, "Outside", None, false).await.unwrap();
        let source = |name: &str, folder_id: Option<String>, url: &str| {
            let name = name.to_string();
            let url = url.to_string();
            let pool = pool.clone();
            async move {
                create_source(
                    &pool,
                    NewSource {
                        retention_days: None,
                        kind: "rss".to_string(),
                        name,
                        config: serde_json::json!({ "url": url }),
                        labels: Vec::new(),
                        enabled: true,
                        hidden: false,
                        folder_id,
                        interval_seconds: 1800,
                    },
                )
                .await
                .unwrap()
            }
        };
        let in_root = source(
            "In root",
            Some(root.id.clone()),
            "https://root.example/feed",
        )
        .await;
        let in_child = source(
            "In child",
            Some(child.id.clone()),
            "https://child.example/feed",
        )
        .await;
        let in_outside = source(
            "In outside",
            Some(outside.id.clone()),
            "https://outside.example/feed",
        )
        .await;
        for (src, id, title) in [
            (&in_root, "root", "Root item"),
            (&in_child, "child", "Child item"),
            (&in_outside, "outside", "Outside item"),
        ] {
            upsert_items(
                &pool,
                &src.id,
                &[channel_item(
                    id,
                    &format!("https://example.com/{id}"),
                    title,
                    &[],
                    "en",
                    Vec::new(),
                )],
                false,
            )
            .await
            .unwrap();
        }

        let query = |folder_ids: Vec<String>| {
            let pool = pool.clone();
            async move {
                let query = ItemQuery {
                    channel: "all".to_string(),
                    state: "all".to_string(),
                    sort: "new".to_string(),
                    limit: 10,
                    filter: Some(ChannelFilter {
                        folder_ids,
                        ..ChannelFilter::default()
                    }),
                    ..ItemQuery::default()
                };
                list_items(&pool, &query, false).await.unwrap()
            }
        };
        let mut titles = query(vec![root.id.clone()])
            .await
            .items
            .into_iter()
            .map(|item| item.title)
            .collect::<Vec<_>>();
        titles.sort();
        assert_eq!(titles, vec!["Child item", "Root item"]);

        let titles = query(vec![child.id.clone()])
            .await
            .items
            .into_iter()
            .map(|item| item.title)
            .collect::<Vec<_>>();
        assert_eq!(titles, vec!["Child item"]);

        let page = query(vec![root.id.clone(), outside.id]).await;
        assert_eq!(page.items.len(), 3);

        let page = list_items(
            &pool,
            &ItemQuery {
                channel: "all".to_string(),
                state: "all".to_string(),
                sort: "new".to_string(),
                limit: 10,
                filter: Some(ChannelFilter {
                    folder_ids: vec![root.id],
                    ..ChannelFilter::default()
                }),
                view_folder_ids: vec![child.id],
                ..ItemQuery::default()
            },
            false,
        )
        .await
        .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].title, "Child item");
    }

    #[tokio::test]
    async fn deleting_a_folder_tree_can_remove_sources_but_keeps_child_folders() {
        let pool = test_pool().await;
        let root = create_folder(&pool, "Root", None, false).await.unwrap();
        let child = create_folder(&pool, "Child", Some(&root.id), false)
            .await
            .unwrap();
        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Doomed".to_string(),
                config: serde_json::json!({"url": "https://doomed.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: Some(child.id.clone()),
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        assert!(delete_folder(&pool, &root.id, true).await.unwrap());
        assert!(get_source(&pool, &source.id).await.unwrap().is_none());
        let moved = get_folder(&pool, &child.id).await.unwrap().unwrap();
        assert!(moved.parent_id.is_none());
        assert!(get_folder(&pool, &root.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn content_warnings_and_attention_survive_round_trip() {
        let pool = test_pool().await;
        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Warned".to_string(),
                config: serde_json::json!({"url": "https://example.com/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        let mut item = channel_item(
            "warned",
            "https://example.com/warned",
            "Spoiler",
            &["news"],
            "en",
            Vec::new(),
        );
        item.item.content_warning = Some("Spoilers ahead".to_string());
        item.item.sensitive_media = true;
        upsert_items(&pool, &source.id, &[item], false)
            .await
            .unwrap();
        let page = list_items(
            &pool,
            &ItemQuery {
                channel: "all".to_string(),
                state: "all".to_string(),
                sort: "new".to_string(),
                limit: 10,
                ..ItemQuery::default()
            },
            false,
        )
        .await
        .unwrap();
        let detail = get_item(&pool, &page.items[0].id)
            .await
            .unwrap()
            .expect("detail");
        assert_eq!(
            detail.summary.content_warning.as_deref(),
            Some("Spoilers ahead")
        );
        assert!(page.items[0].sensitive_media);
        assert!(detail.summary.sensitive_media);

        mark_fetch_failure(
            &pool,
            &source.id,
            "2099-01-01T00:00:00.000Z",
            "authentication required",
            "auth",
        )
        .await
        .unwrap();
        let view = source_view(&pool, &source.id)
            .await
            .unwrap()
            .expect("source view");
        assert_eq!(view.last_error_kind.as_deref(), Some("auth"));
        assert!(view.needs_attention);
    }
    #[tokio::test]
    async fn deleting_all_channel_sources_does_not_show_everything() {
        let pool = test_pool().await;
        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Only".to_string(),
                config: serde_json::json!({"url": "https://only.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        upsert_items(
            &pool,
            &source.id,
            &[channel_item(
                "one",
                "https://only.example/post",
                "Only post",
                &["rust"],
                "en",
                Vec::new(),
            )],
            false,
        )
        .await
        .unwrap();
        let channel = create_channel(
            &pool,
            NewChannel {
                name: "Only channel".to_string(),
                filter: ChannelFilter {
                    explicit_sources: true,
                    ..ChannelFilter::default()
                },
                sort: "new".to_string(),
                position: None,
                enabled: true,
                hidden: false,
                views: Vec::new(),
                source_ids: vec![source.id.clone()],
            },
        )
        .await
        .unwrap();
        assert!(delete_source(&pool, &source.id).await.unwrap());
        assert!(
            channel_source_ids(&pool, &channel.id)
                .await
                .unwrap()
                .is_empty()
        );
        let query = ItemQuery {
            channel: "all".to_string(),
            state: "all".to_string(),
            sort: "new".to_string(),
            limit: 10,
            filter: Some(channel.filter()),
            channel_sources: Vec::new(),
            ..ItemQuery::default()
        };
        let page = list_items(&pool, &query, false).await.unwrap();
        assert_eq!(page.items.len(), 0);
    }
    #[tokio::test]
    async fn content_generation_changes_on_item_and_state_writes() {
        let pool = test_pool().await;
        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Generation".to_string(),
                config: serde_json::json!({"url": "https://generation.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        let before = content_generation(&pool).await.unwrap();
        upsert_items(
            &pool,
            &source.id,
            &[channel_item(
                "one",
                "https://generation.example/post",
                "Generation post",
                &["rust"],
                "en",
                Vec::new(),
            )],
            false,
        )
        .await
        .unwrap();
        let after_item = content_generation(&pool).await.unwrap();
        assert!(after_item > before);
        let page = list_items(
            &pool,
            &ItemQuery {
                channel: "all".to_string(),
                state: "all".to_string(),
                sort: "new".to_string(),
                limit: 10,
                ..ItemQuery::default()
            },
            false,
        )
        .await
        .unwrap();
        set_item_state(
            &pool,
            &page.items[0].id,
            StatePatch {
                read: Some(true),
                ..StatePatch::default()
            },
        )
        .await
        .unwrap();
        assert!(content_generation(&pool).await.unwrap() > after_item);
    }
    #[tokio::test]
    async fn domain_filters_respect_host_boundaries() {
        let pool = test_pool().await;
        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Domains".to_string(),
                config: serde_json::json!({"url": "https://domains.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        upsert_items(
            &pool,
            &source.id,
            &[
                channel_item(
                    "root",
                    "https://example.com/a",
                    "Root",
                    &["rust"],
                    "en",
                    Vec::new(),
                ),
                channel_item(
                    "www",
                    "https://www.example.com/b",
                    "WWW",
                    &["rust"],
                    "en",
                    Vec::new(),
                ),
                channel_item(
                    "evil",
                    "https://example.com.evil.net/c",
                    "Evil",
                    &["rust"],
                    "en",
                    Vec::new(),
                ),
            ],
            false,
        )
        .await
        .unwrap();
        let query = |filter: ChannelFilter| {
            let pool = pool.clone();
            async move {
                list_items(
                    &pool,
                    &ItemQuery {
                        channel: "all".to_string(),
                        state: "all".to_string(),
                        sort: "new".to_string(),
                        limit: 10,
                        filter: Some(filter.sanitize().unwrap()),
                        ..ItemQuery::default()
                    },
                    false,
                )
                .await
                .unwrap()
            }
        };
        let included = query(ChannelFilter {
            include_domains: vec!["example.com".to_string()],
            ..ChannelFilter::default()
        })
        .await;
        assert_eq!(included.items.len(), 2);
        let excluded = query(ChannelFilter {
            exclude_domains: vec!["example.com".to_string()],
            ..ChannelFilter::default()
        })
        .await;
        assert_eq!(excluded.items.len(), 1);
        assert_eq!(excluded.items[0].title, "Evil");
    }

    #[tokio::test]
    async fn hiding_a_source_hides_all_of_its_items() {
        let pool = test_pool().await;
        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Hidden source".to_string(),
                config: serde_json::json!({"url": "https://hidden.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        upsert_items(
            &pool,
            &source.id,
            &[channel_item(
                "hidden-source-item",
                "https://hidden.example/item",
                "Hidden source item",
                &[],
                "en",
                Vec::new(),
            )],
            false,
        )
        .await
        .unwrap();
        let query = ItemQuery {
            channel: "all".to_string(),
            state: "all".to_string(),
            sort: "new".to_string(),
            limit: 10,
            ..ItemQuery::default()
        };
        assert_eq!(
            list_items(&pool, &query, false).await.unwrap().items.len(),
            1
        );
        update_source(
            &pool,
            &source.id,
            SourceUpdate {
                retention_days: None,
                name: source.name.clone(),
                config: source.config(),
                labels: source.labels(),
                enabled: true,
                hidden: true,
                folder_id: None,
                interval_seconds: source.interval_seconds,
                reset_fetch_state: false,
            },
        )
        .await
        .unwrap()
        .expect("hidden source");
        assert!(
            list_items(&pool, &query, false)
                .await
                .unwrap()
                .items
                .is_empty()
        );
        let mut include_hidden = query.clone();
        include_hidden.include_hidden_sources = true;
        assert_eq!(
            list_items(&pool, &include_hidden, false)
                .await
                .unwrap()
                .items
                .len(),
            1
        );
        assert!(
            source_view(&pool, &source.id)
                .await
                .unwrap()
                .unwrap()
                .hidden
        );
        assert!(list_hidden_items(&pool, 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn legacy_nsfw_warnings_become_sensitive_media() {
        let pool = test_pool().await;
        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Legacy".to_string(),
                config: serde_json::json!({"url": "https://legacy.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        let mut item = channel_item(
            "legacy",
            "https://legacy.example/item",
            "Legacy item",
            &[],
            "en",
            Vec::new(),
        );
        item.item.content_warning = Some("NSFW model".to_string());
        upsert_items(&pool, &source.id, &[item], false)
            .await
            .unwrap();
        assert_eq!(backfill_sensitive_media(&pool).await.unwrap(), 1);
        let page = list_items(
            &pool,
            &ItemQuery {
                channel: "all".to_string(),
                state: "all".to_string(),
                sort: "new".to_string(),
                limit: 10,
                ..ItemQuery::default()
            },
            false,
        )
        .await
        .unwrap();
        assert!(page.items[0].sensitive_media);
        assert_eq!(page.items[0].content_warning, None);
    }

    #[tokio::test]
    async fn marks_filtered_items_read_and_lists_hidden_items() {
        let pool = test_pool().await;
        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Bulk".to_string(),
                config: serde_json::json!({"url": "https://bulk.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        upsert_items(
            &pool,
            &source.id,
            &[
                channel_item(
                    "one",
                    "https://bulk.example/one",
                    "One",
                    &["rust"],
                    "en",
                    Vec::new(),
                ),
                channel_item(
                    "two",
                    "https://bulk.example/two",
                    "Two",
                    &["rust"],
                    "en",
                    Vec::new(),
                ),
            ],
            false,
        )
        .await
        .unwrap();
        let query = ItemQuery {
            channel: "all".to_string(),
            state: "unread".to_string(),
            sort: "new".to_string(),
            limit: 10,
            ..ItemQuery::default()
        };
        assert_eq!(mark_items_read(&pool, &query, false).await.unwrap(), 2);
        let page = list_items(&pool, &query, false).await.unwrap();
        assert!(page.items.is_empty());

        let all = list_items(
            &pool,
            &ItemQuery {
                state: "all".to_string(),
                ..query
            },
            false,
        )
        .await
        .unwrap();
        set_item_state(
            &pool,
            &all.items[0].id,
            StatePatch {
                hidden: Some(true),
                ..StatePatch::default()
            },
        )
        .await
        .unwrap();
        let hidden = list_hidden_items(&pool, 10).await.unwrap();
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden[0].id, all.items[0].id);
    }

    #[tokio::test]
    async fn list_uses_media_preview_and_detail_uses_full_image() {
        let pool = test_pool().await;
        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Preview".to_string(),
                config: serde_json::json!({"url": "https://preview.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        upsert_items(
            &pool,
            &source.id,
            &[channel_item(
                "preview",
                "https://preview.example/item",
                "Preview item",
                &[],
                "en",
                vec![Media {
                    url: "https://cdn.example/full.jpg".to_string(),
                    preview_url: Some("https://cdn.example/thumb.jpg".to_string()),
                    kind: "image".to_string(),
                    alt: None,
                    width: None,
                    height: None,
                }],
            )],
            false,
        )
        .await
        .unwrap();
        let page = list_items(
            &pool,
            &ItemQuery {
                channel: "all".to_string(),
                state: "all".to_string(),
                sort: "new".to_string(),
                limit: 10,
                ..ItemQuery::default()
            },
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            page.items[0].thumbnail.as_deref(),
            Some("https://cdn.example/thumb.jpg")
        );
        let detail = get_item(&pool, &page.items[0].id)
            .await
            .unwrap()
            .expect("detail");
        assert_eq!(detail.media[0].url, "https://cdn.example/full.jpg");
        assert_eq!(
            detail.media[0].preview_url.as_deref(),
            Some("https://cdn.example/thumb.jpg")
        );
    }

    #[tokio::test]
    async fn auto_refresh_defaults_on_and_round_trips() {
        let pool = test_pool().await;
        assert!(auto_refresh_enabled(&pool).await.unwrap());
        set_auto_refresh(&pool, false).await.unwrap();
        assert!(!auto_refresh_enabled(&pool).await.unwrap());
        set_auto_refresh(&pool, true).await.unwrap();
        assert!(auto_refresh_enabled(&pool).await.unwrap());
    }

    #[tokio::test]
    async fn retention_prune_never_deletes_saved_items() {
        let pool = test_pool().await;
        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Retention".to_string(),
                config: serde_json::json!({"url": "https://retention.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        let old = Utc::now() - chrono::Duration::days(100);
        let mut saved = channel_item(
            "saved-old",
            "https://retention.example/saved",
            "Saved old item",
            &[],
            "en",
            Vec::new(),
        );
        saved.item.published_at = Some(old);
        let mut dropped = channel_item(
            "dropped-old",
            "https://retention.example/dropped",
            "Dropped old item",
            &[],
            "en",
            Vec::new(),
        );
        dropped.item.published_at = Some(old);
        upsert_items(&pool, &source.id, &[saved, dropped], false)
            .await
            .unwrap();
        sqlx::query("UPDATE items SET fetched_at = ? WHERE source_id = ? AND external_id = ?")
            .bind(old.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            .bind(&source.id)
            .bind("dropped-old")
            .execute(&pool)
            .await
            .unwrap();
        let page = list_items(
            &pool,
            &ItemQuery {
                channel: "all".to_string(),
                state: "all".to_string(),
                sort: "new".to_string(),
                limit: 10,
                ..ItemQuery::default()
            },
            false,
        )
        .await
        .unwrap();
        let saved_id = page
            .items
            .iter()
            .find(|item| item.title == "Saved old item")
            .unwrap()
            .id
            .clone();
        set_item_state(
            &pool,
            &saved_id,
            StatePatch {
                read: None,
                saved: Some(true),
                hidden: None,
            },
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(prune(&pool, 7, false).await.unwrap(), 1);
        let remaining = list_items(
            &pool,
            &ItemQuery {
                channel: "all".to_string(),
                state: "all".to_string(),
                sort: "new".to_string(),
                limit: 10,
                ..ItemQuery::default()
            },
            false,
        )
        .await
        .unwrap();
        assert_eq!(remaining.items.len(), 1);
        assert_eq!(remaining.items[0].id, saved_id);
        assert!(remaining.items[0].state.saved);
    }

    #[tokio::test]
    async fn retention_prune_uses_per_source_overrides() {
        let pool = test_pool().await;
        let make_source = |name: &str, path: &str, retention_days| {
            let pool = pool.clone();
            let name = name.to_string();
            let path = path.to_string();
            async move {
                create_source(
                    &pool,
                    NewSource {
                        kind: "rss".to_string(),
                        name,
                        config: serde_json::json!({ "url": path }),
                        labels: Vec::new(),
                        enabled: true,
                        hidden: false,
                        folder_id: None,
                        interval_seconds: 1800,
                        retention_days,
                    },
                )
                .await
                .unwrap()
            }
        };
        let short = make_source(
            "Short retention",
            "https://retention.example/short",
            Some(2),
        )
        .await;
        let default = make_source(
            "Default retention",
            "https://retention.example/default",
            None,
        )
        .await;
        let long = make_source(
            "Long retention",
            "https://retention.example/long",
            Some(1000),
        )
        .await;

        let old = Utc::now() - chrono::Duration::days(10);
        for (source, external_id, title, path) in [
            (
                &short,
                "short-old",
                "Short old item",
                "https://retention.example/short-old",
            ),
            (
                &default,
                "default-old",
                "Default old item",
                "https://retention.example/default-old",
            ),
            (
                &long,
                "long-old",
                "Long old item",
                "https://retention.example/long-old",
            ),
        ] {
            let mut item = channel_item(external_id, path, title, &[], "en", Vec::new());
            item.item.published_at = Some(old);
            upsert_items(&pool, &source.id, &[item], false)
                .await
                .unwrap();
            sqlx::query("UPDATE items SET fetched_at = ? WHERE source_id = ? AND external_id = ?")
                .bind(old.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
                .bind(&source.id)
                .bind(external_id)
                .execute(&pool)
                .await
                .unwrap();
        }

        assert_eq!(prune(&pool, 30, false).await.unwrap(), 1);
        let page = list_items(
            &pool,
            &ItemQuery {
                channel: "all".to_string(),
                state: "all".to_string(),
                sort: "new".to_string(),
                limit: 10,
                ..ItemQuery::default()
            },
            false,
        )
        .await
        .unwrap();
        let titles: Vec<&str> = page.items.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles.len(), 2);
        assert!(titles.contains(&"Default old item"));
        assert!(titles.contains(&"Long old item"));
    }

    #[tokio::test]
    async fn retention_prune_keeps_old_but_freshly_fetched_items_for_a_day() {
        let pool = test_pool().await;
        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Retention grace".to_string(),
                config: serde_json::json!({"url": "https://retention.example/grace"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        let old = Utc::now() - chrono::Duration::days(100);
        let mut fresh = channel_item(
            "fresh-old",
            "https://retention.example/fresh-old",
            "Freshly fetched old item",
            &[],
            "en",
            Vec::new(),
        );
        fresh.item.published_at = Some(old);
        let mut stale = channel_item(
            "stale-old",
            "https://retention.example/stale-old",
            "Stale old item",
            &[],
            "en",
            Vec::new(),
        );
        stale.item.published_at = Some(old);
        upsert_items(&pool, &source.id, &[fresh, stale], false)
            .await
            .unwrap();
        sqlx::query("UPDATE items SET fetched_at = ? WHERE source_id = ? AND external_id = ?")
            .bind(old.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            .bind(&source.id)
            .bind("stale-old")
            .execute(&pool)
            .await
            .unwrap();

        assert_eq!(prune(&pool, 7, false).await.unwrap(), 1);
        let remaining = list_items(
            &pool,
            &ItemQuery {
                channel: "all".to_string(),
                state: "all".to_string(),
                sort: "new".to_string(),
                limit: 10,
                ..ItemQuery::default()
            },
            false,
        )
        .await
        .unwrap();
        assert_eq!(remaining.items.len(), 1);
        assert_eq!(remaining.items[0].title, "Freshly fetched old item");
    }

    #[tokio::test]
    async fn size_limit_keeps_saved_items_and_reports_remaining_overage() {
        let directory = std::env::temp_dir().join(format!("feed-size-{}", new_id()));
        std::fs::create_dir_all(&directory).unwrap();
        let db_path = directory.join("feed.db");
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&db_path)
                    .create_if_missing(true),
            )
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();

        let source = create_source(
            &pool,
            NewSource {
                retention_days: None,
                kind: "rss".to_string(),
                name: "Size".to_string(),
                config: serde_json::json!({"url": "https://size.example/feed"}),
                labels: Vec::new(),
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        let mut items = Vec::new();
        for index in 0..4 {
            let mut item = channel_item(
                &format!("size-{index}"),
                &format!("https://size.example/{index}"),
                &format!("Item {index}"),
                &[],
                "en",
                Vec::new(),
            );
            item.item.content_text = Some("x".repeat(100_000));
            item.item.content_html = Some(format!("<p>{}</p>", "y".repeat(100_000)));
            item.item.raw_json = Some("z".repeat(100_000));
            items.push(item);
        }
        upsert_items(&pool, &source.id, &items, false)
            .await
            .unwrap();
        let page = list_items(
            &pool,
            &ItemQuery {
                channel: "all".to_string(),
                state: "all".to_string(),
                sort: "new".to_string(),
                limit: 10,
                ..ItemQuery::default()
            },
            false,
        )
        .await
        .unwrap();
        assert_eq!(page.items.len(), 4);
        let saved_id = page.items.last().unwrap().id.clone();
        set_item_state(
            &pool,
            &saved_id,
            StatePatch {
                read: None,
                saved: Some(true),
                hidden: None,
            },
        )
        .await
        .unwrap()
        .expect("saved item");

        let outcome = enforce_db_size_limit(&pool, &db_path, 1, false)
            .await
            .unwrap();
        assert!(outcome.deleted >= 3);
        assert!(outcome.saved_items >= 1);
        assert!(outcome.saved_bytes > 0);
        assert!(outcome.over_limit);
        let remaining = list_items(
            &pool,
            &ItemQuery {
                channel: "all".to_string(),
                state: "all".to_string(),
                sort: "new".to_string(),
                limit: 10,
                ..ItemQuery::default()
            },
            false,
        )
        .await
        .unwrap();
        assert_eq!(remaining.items.len(), 1);
        assert_eq!(remaining.items[0].id, saved_id);
        assert!(remaining.items[0].state.saved);

        pool.close().await;
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[tokio::test]
    async fn media_cache_round_trips_and_prunes_old_entries() {
        let pool = test_pool().await;
        store_cached_media(
            &pool,
            "hash-one",
            "https://example.com/one.png",
            "image/png",
            b"png-bytes",
        )
        .await
        .unwrap();
        let cached = get_cached_media(&pool, "hash-one").await.unwrap();
        assert_eq!(
            cached,
            Some(("image/png".to_string(), b"png-bytes".to_vec()))
        );
        sqlx::query("UPDATE media_cache SET last_used_at = '2000-01-01T00:00:00.000Z'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(prune_media_cache(&pool).await.unwrap(), 1);
        assert!(get_cached_media(&pool, "hash-one").await.unwrap().is_none());
    }

    #[test]
    fn reader_content_requires_text_media_or_a_warning() {
        let media = r#"[{"url":"https://example.com/one.jpg","kind":"image","alt":null,"width":null,"height":null}]"#;
        assert!(!item_has_reader_content(
            "hackernews",
            None,
            None,
            None,
            false,
            "[]"
        ));
        assert!(!item_has_reader_content(
            "youtube", None, None, None, false, media
        ));
        assert!(item_has_reader_content(
            "bluesky", None, None, None, false, media
        ));
        assert!(item_has_reader_content(
            "rss",
            None,
            Some("body"),
            None,
            false,
            "[]"
        ));
        assert!(item_has_reader_content(
            "rss",
            Some("<p>body</p>"),
            None,
            None,
            false,
            "[]"
        ));
        assert!(item_has_reader_content(
            "rss",
            None,
            None,
            Some("Spoilers"),
            false,
            "[]"
        ));
        assert!(item_has_reader_content("rss", None, None, None, true, "[]"));
    }
}
