use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{SecondsFormat, Utc};
use serde::Serialize;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};

use crate::adapters::{
    Adapter,
    pipeline::{PipelineAdapter, parse_source_config, source_content_mode, source_template},
};

use super::{migration::from_legacy, schema::ContentMode};

#[derive(Debug, Clone)]
struct LegacySource {
    id: String,
    kind: String,
    name: String,
    config_json: String,
}

#[derive(Debug, Clone, Serialize)]
struct MigrationRow {
    id: String,
    name: String,
    from_kind: String,
    template: Option<String>,
    content_mode: &'static str,
}

#[derive(Debug, Clone, Default, Serialize)]
struct Counts {
    sources: i64,
    items: i64,
    item_state: i64,
    channels: i64,
    channel_sources: i64,
    folders: i64,
    interactions: i64,
    provider_credentials: i64,
    provider_tokens: i64,
    embeddings: i64,
    media_cache: i64,
}

pub async fn run_cli(args: &[String]) -> Result<()> {
    let mut db_path = None;
    let mut backup_path = None;
    let mut dry_run = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--db" => {
                index += 1;
                db_path = args.get(index).map(PathBuf::from);
            }
            "--backup" => {
                index += 1;
                backup_path = args.get(index).map(PathBuf::from);
            }
            "--dry-run" => dry_run = true,
            other => bail!("unknown migrate argument `{other}`"),
        }
        index += 1;
    }
    let db_path = db_path.context("migrate needs --db <path>")?;
    if !db_path.exists() {
        bail!("database does not exist: {}", db_path.display());
    }

    if !dry_run {
        let backup = backup_path.unwrap_or_else(|| {
            db_path.with_extension(format!(
                "pre-pipeline-{}.bak",
                Utc::now().format("%Y%m%d-%H%M%S")
            ))
        });
        backup_database(&db_path, &backup).await?;
        println!("backup: {}", backup.display());
    }

    let pool = crate::db::connect(&db_path).await?;
    let before = counts(&pool).await?;
    let sources = legacy_sources(&pool).await?;
    let mut rows = Vec::new();
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    let mut already_pipeline = 0usize;

    for source in &sources {
        if source.kind == "pipeline" {
            already_pipeline += 1;
            continue;
        }
        let config: serde_json::Value = serde_json::from_str(&source.config_json)
            .with_context(|| format!("source {} has invalid config JSON", source.id))?;
        let migrated = from_legacy(&source.kind, &config).ok_or_else(|| {
            anyhow::anyhow!(
                "source {} ({}) has unsupported kind `{}`; migration aborted",
                source.id,
                source.name,
                source.kind
            )
        })?;
        let pipeline = parse_source_config(&migrated).map_err(|error| {
            anyhow::anyhow!(
                "source {} ({}) failed pipeline parse: {error}",
                source.id,
                source.name
            )
        })?;
        PipelineAdapter.validate(&migrated).map_err(|error| {
            anyhow::anyhow!(
                "source {} ({}) failed pipeline validation: {error}",
                source.id,
                source.name
            )
        })?;
        let content_mode = match source_content_mode(&migrated, &pipeline) {
            ContentMode::Media => "media",
            ContentMode::Article => "article",
        };
        let template = source_template(&migrated);
        *by_kind.entry(source.kind.clone()).or_default() += 1;
        rows.push((source, migrated, template, content_mode));
    }

    println!(
        "database: {} ({} sources, {} already pipeline)",
        db_path.display(),
        sources.len(),
        already_pipeline
    );
    for (kind, count) in &by_kind {
        println!("  {kind}: {count}");
    }
    if rows.is_empty() {
        println!("nothing to migrate");
        pool.close().await;
        return Ok(());
    }

    let report: Vec<MigrationRow> = rows
        .iter()
        .map(|(source, _, template, content_mode)| MigrationRow {
            id: source.id.clone(),
            name: source.name.clone(),
            from_kind: source.kind.clone(),
            template: template.clone(),
            content_mode,
        })
        .collect();
    for row in &report {
        println!(
            "  {}  {}  {} -> {} ({})",
            row.id,
            row.from_kind,
            row.name,
            row.template.as_deref().unwrap_or("custom"),
            row.content_mode
        );
    }

    if dry_run {
        println!(
            "dry run: {} sources would migrate; database unchanged",
            rows.len()
        );
        pool.close().await;
        return Ok(());
    }

    let mut tx = pool.begin().await.context("could not start transaction")?;
    let now = Utc::now();
    for (index, (source, config, template, content_mode)) in rows.iter().enumerate() {
        let next_fetch_at = (now + chrono::Duration::seconds((index % 60) as i64))
            .to_rfc3339_opts(SecondsFormat::Millis, true);
        sqlx::query(
            "UPDATE sources
             SET kind = 'pipeline', config_json = ?, template = ?, content_mode = ?,
                 cursor_json = NULL, backfill_cursor_json = NULL,
                 etag = NULL, last_modified = NULL,
                 last_error = NULL, last_error_kind = NULL, consecutive_failures = 0,
                 next_fetch_at = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(config.to_string())
        .bind(template)
        .bind(content_mode)
        .bind(next_fetch_at)
        .bind(now.to_rfc3339_opts(SecondsFormat::Millis, true))
        .bind(&source.id)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("could not migrate source {}", source.id))?;
    }
    tx.commit().await.context("could not commit migration")?;

    let after = counts(&pool).await?;
    let expected = Counts {
        sources: before.sources,
        ..before.clone()
    };
    if after.sources != expected.sources
        || after.items != expected.items
        || after.item_state != expected.item_state
        || after.channels != expected.channels
        || after.channel_sources != expected.channel_sources
        || after.folders != expected.folders
        || after.interactions != expected.interactions
        || after.provider_credentials != expected.provider_credentials
        || after.provider_tokens != expected.provider_tokens
        || after.embeddings != expected.embeddings
        || after.media_cache != expected.media_cache
    {
        bail!(
            "post-migration counts changed: before {:?}, after {:?}",
            before,
            after
        );
    }

    println!(
        "migrated {} sources; counts preserved: {:?}",
        rows.len(),
        after
    );
    pool.close().await;
    Ok(())
}

async fn legacy_sources(pool: &SqlitePool) -> Result<Vec<LegacySource>> {
    let rows =
        sqlx::query("SELECT id, kind, name, config_json FROM sources ORDER BY created_at, id")
            .fetch_all(pool)
            .await
            .context("could not read sources")?;
    Ok(rows
        .into_iter()
        .map(|row| LegacySource {
            id: row.get("id"),
            kind: row.get("kind"),
            name: row.get("name"),
            config_json: row.get("config_json"),
        })
        .collect())
}

async fn counts(pool: &SqlitePool) -> Result<Counts> {
    let mut counts = Counts::default();
    for (field, table) in [
        ("sources", "sources"),
        ("items", "items"),
        ("item_state", "item_state"),
        ("channels", "channels"),
        ("channel_sources", "channel_sources"),
        ("folders", "folders"),
        ("interactions", "interactions"),
        ("provider_credentials", "provider_credentials"),
        ("provider_tokens", "provider_tokens"),
        ("embeddings", "embeddings"),
        ("media_cache", "media_cache"),
    ] {
        let value: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                .fetch_one(pool)
                .await
                .with_context(|| format!("could not count {table}"))?;
        match field {
            "sources" => counts.sources = value,
            "items" => counts.items = value,
            "item_state" => counts.item_state = value,
            "channels" => counts.channels = value,
            "channel_sources" => counts.channel_sources = value,
            "folders" => counts.folders = value,
            "interactions" => counts.interactions = value,
            "provider_credentials" => counts.provider_credentials = value,
            "provider_tokens" => counts.provider_tokens = value,
            "embeddings" => counts.embeddings = value,
            "media_cache" => counts.media_cache = value,
            _ => {}
        }
    }
    Ok(counts)
}

async fn backup_database(db_path: &Path, backup_path: &Path) -> Result<()> {
    if backup_path.exists() {
        bail!(
            "backup destination already exists: {}",
            backup_path.display()
        );
    }
    if let Some(parent) = backup_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let options = SqliteConnectOptions::new()
        .filename(db_path)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_secs(30));
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .with_context(|| format!("could not open {}", db_path.display()))?;
    let escaped = backup_path.to_string_lossy().replace('\'', "''");
    sqlx::query(sqlx::AssertSqlSafe(format!("VACUUM INTO '{escaped}'")))
        .execute(&pool)
        .await
        .with_context(|| format!("could not back up to {}", backup_path.display()))?;
    pool.close().await;
    Ok(())
}
