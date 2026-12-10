use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Serialize;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};

pub async fn connect(db_path: &Path) -> Result<SqlitePool> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
    }

    let options = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(30));

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .with_context(|| format!("could not open {}", db_path.display()))?;

    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .context("could not run database migrations")?;

    ensure_search(&pool).await;

    Ok(pool)
}

/// FTS5 is part of the SQLite bundled build, but keep startup resilient: if a
/// platform build lacks it, record the fact and let the query layer fall back.
async fn ensure_search(pool: &SqlitePool) {
    let result = sqlx::query(
        "CREATE VIRTUAL TABLE IF NOT EXISTS items_fts USING fts5(
            item_id UNINDEXED,
            title,
            body,
            tokenize = 'unicode61 remove_diacritics 2'
        )",
    )
    .execute(pool)
    .await;

    let (value, message) = match result {
        Ok(_) => ("1", "SQLite FTS5 available"),
        Err(error) => {
            tracing::debug!(%error, "FTS5 probe failed");
            ("0", "SQLite FTS5 unavailable; search will fall back")
        }
    };

    if value == "0" {
        tracing::warn!("{message}");
    } else {
        tracing::debug!("{message}");
    }

    let _ = sqlx::query(
        "INSERT INTO meta (key, value) VALUES ('fts5', ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(value)
    .execute(pool)
    .await;
}

pub async fn backup(pool: &SqlitePool, path: &Path) -> Result<u64> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
    }
    if path.exists() {
        anyhow::bail!("backup destination already exists: {}", path.display());
    }
    let escaped = path.to_string_lossy().replace('\'', "''");
    sqlx::query(sqlx::AssertSqlSafe(format!("VACUUM INTO '{escaped}'")))
        .execute(pool)
        .await
        .with_context(|| format!("could not create backup {}", path.display()))?;
    let bytes = std::fs::metadata(path)?.len();
    Ok(bytes)
}

pub async fn ping(pool: &SqlitePool) -> Result<()> {
    sqlx::query_scalar::<_, i64>("SELECT 1")
        .fetch_one(pool)
        .await
        .context("database ping failed")?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusSnapshot {
    pub sources: i64,
    pub source_errors: i64,
    pub items: i64,
    pub unread: i64,
    pub saved: i64,
    pub saved_bytes: u64,
    pub schema_version: i64,
    pub fts5: bool,
    pub db_bytes: u64,
    pub wal_bytes: u64,
    pub last_success_at: Option<String>,
    pub last_prune_at: Option<String>,
}

pub async fn snapshot(
    pool: &SqlitePool,
    db_path: &Path,
    include_hidden_sources: bool,
) -> Result<StatusSnapshot> {
    let sources = scalar(pool, "SELECT COUNT(*) FROM sources").await?;
    let source_errors = scalar(
        pool,
        "SELECT COUNT(*) FROM sources WHERE last_error IS NOT NULL",
    )
    .await?;
    let hidden = if include_hidden_sources {
        ""
    } else {
        " AND src.hidden = 0"
    };
    let items_sql = format!(
        "SELECT COUNT(DISTINCT COALESCE(i.dedupe_key, i.id)) FROM items i
         JOIN sources src ON src.id = i.source_id
         WHERE 1 = 1{hidden}"
    );
    let unread_sql = format!(
        "SELECT COUNT(DISTINCT COALESCE(i.dedupe_key, i.id)) FROM items i
         JOIN sources src ON src.id = i.source_id
         JOIN item_state s ON s.item_id = i.id
         WHERE s.read_at IS NULL AND s.hidden_at IS NULL{hidden}"
    );
    let saved_sql = format!(
        "SELECT COUNT(DISTINCT COALESCE(i.dedupe_key, i.id)) FROM items i
         JOIN sources src ON src.id = i.source_id
         JOIN item_state s ON s.item_id = i.id
         WHERE s.saved_at IS NOT NULL{hidden}"
    );
    let items = scalar(pool, &items_sql).await?;
    let unread = scalar(pool, &unread_sql).await?;
    let saved = scalar(pool, &saved_sql).await?;
    let saved_bytes = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(SUM(
             length(COALESCE(i.title, '')) + length(COALESCE(i.summary_html, '')) +
             length(COALESCE(i.content_html, '')) + length(COALESCE(i.content_text, '')) +
             length(COALESCE(i.raw_json, '')) + length(COALESCE(i.media_json, '')) +
             length(COALESCE(i.tags_json, ''))
         ), 0)
         FROM items i JOIN item_state s ON s.item_id = i.id
         WHERE s.saved_at IS NOT NULL",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(0) as u64;

    let schema_version =
        sqlx::query_scalar::<_, i64>("SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations")
            .fetch_one(pool)
            .await
            .unwrap_or(0);

    let fts5 = meta_value(pool, "fts5")
        .await
        .map(|value| value.as_deref() == Some("1"))
        .unwrap_or(false);

    let last_success_at =
        sqlx::query_scalar::<_, Option<String>>("SELECT MAX(last_success_at) FROM sources")
            .fetch_one(pool)
            .await
            .unwrap_or(None);

    let last_prune_at = meta_value(pool, "last_prune_at").await.ok().flatten();

    let (db_bytes, wal_bytes) = file_sizes(db_path);

    Ok(StatusSnapshot {
        sources,
        source_errors,
        items,
        unread,
        saved,
        saved_bytes,
        schema_version,
        fts5,
        db_bytes,
        wal_bytes,
        last_success_at,
        last_prune_at,
    })
}

async fn scalar(pool: &SqlitePool, sql: &str) -> Result<i64> {
    Ok(sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await?)
}

pub async fn fts_enabled(pool: &SqlitePool) -> bool {
    meta_value(pool, "fts5").await.ok().flatten().as_deref() == Some("1")
}

pub async fn meta_value(pool: &SqlitePool, key: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar::<_, Option<String>>("SELECT value FROM meta WHERE key = ?")
            .bind(key)
            .fetch_optional(pool)
            .await?
            .flatten(),
    )
}

pub(crate) fn file_sizes(db_path: &Path) -> (u64, u64) {
    let db = file_len(db_path);
    let wal = file_len(&PathBuf::from(format!("{}-wal", db_path.display())));
    (db, wal)
}

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Row;

    #[tokio::test]
    async fn migrations_add_pipeline_source_metadata() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("migrations");

        let rows = sqlx::query("PRAGMA table_info(sources)")
            .fetch_all(&pool)
            .await
            .expect("table info");
        let mut found = std::collections::HashMap::new();
        for row in rows {
            let name: String = row.get("name");
            let default: Option<String> = row.try_get("dflt_value").ok();
            found.insert(name, default);
        }
        assert!(found.contains_key("template"));
        assert_eq!(
            found.get("content_mode").and_then(|value| value.as_deref()),
            Some("'article'")
        );
    }
}
