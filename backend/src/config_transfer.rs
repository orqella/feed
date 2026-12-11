use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    adapters::AdapterRegistry,
    model::{ChannelFilter, ChannelRow, FolderRow, SourceRow},
    repo,
};

pub const CONFIG_FORMAT: &str = "orqella-feed-config";
pub const CONFIG_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedConfigFile {
    #[serde(default = "default_format")]
    pub format: String,
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub exported_at: Option<String>,
    #[serde(default)]
    pub sources: Vec<ConfigSource>,
    #[serde(default)]
    pub channels: Vec<ConfigChannel>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigSource {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub name: String,
    pub kind: String,
    pub config: Value,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub interval_seconds: Option<u64>,
    #[serde(default)]
    pub retention_days: Option<u64>,
    #[serde(default)]
    pub folder: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigChannel {
    #[serde(default)]
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub filter: ChannelFilter,
    #[serde(default)]
    pub folder_paths: Vec<Vec<String>>,
    #[serde(default)]
    pub view_folder_paths: Vec<Vec<Vec<String>>>,
    #[serde(default = "default_sort")]
    pub sort: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub all_sources: bool,
    #[serde(default)]
    pub source_keys: Vec<String>,
    #[serde(default)]
    pub views: Vec<crate::model::ChannelViewFilter>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourcePreview {
    pub key: String,
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub hidden: bool,
    pub folder: Vec<String>,
    pub duplicate: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChannelPreview {
    pub key: String,
    pub name: String,
    pub sort: String,
    pub enabled: bool,
    pub hidden: bool,
    pub all_sources: bool,
    pub source_keys: Vec<String>,
    pub views: usize,
    pub duplicate_name: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InspectResult {
    pub content: String,
    pub sources: Vec<SourcePreview>,
    pub channels: Vec<ChannelPreview>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportResult {
    pub imported_sources: usize,
    pub imported_channels: usize,
    pub skipped_sources: usize,
    pub skipped_channels: usize,
    pub errors: Vec<String>,
}

fn default_format() -> String {
    CONFIG_FORMAT.to_string()
}

fn default_version() -> u32 {
    CONFIG_VERSION
}

fn default_sort() -> String {
    "new".to_string()
}

fn default_true() -> bool {
    true
}

fn normalize_sort(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "recommended" => "recommended".to_string(),
        "top" => "top".to_string(),
        _ => "new".to_string(),
    }
}

fn trim_name(value: &str, max: usize) -> String {
    value.trim().chars().take(max).collect()
}

fn clean_labels(labels: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for label in labels {
        let label = trim_name(&label, 80);
        if label.is_empty() {
            continue;
        }
        let key = label.to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        out.push(label);
        if out.len() >= 24 {
            break;
        }
    }
    out
}

pub fn parse(content: &str) -> Result<FeedConfigFile> {
    let value: Value = serde_json::from_str(content).context("not valid JSON")?;
    let mut file = match value {
        Value::Array(entries) => FeedConfigFile {
            format: CONFIG_FORMAT.to_string(),
            version: CONFIG_VERSION,
            exported_at: None,
            sources: entries
                .into_iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    serde_json::from_value::<ConfigSource>(entry)
                        .ok()
                        .map(|mut source| {
                            if source.key.trim().is_empty() {
                                source.key = format!("source-{}", index + 1);
                            }
                            source
                        })
                })
                .collect(),
            channels: Vec::new(),
        },
        Value::Object(mut object) => {
            if object.contains_key("sources") {
                object.insert(
                    "format".to_string(),
                    Value::String(CONFIG_FORMAT.to_string()),
                );
                serde_json::from_value::<FeedConfigFile>(Value::Object(object))
                    .context("JSON does not match the Feed config format")?
            } else {
                bail!("JSON config needs a sources array");
            }
        }
        _ => bail!("JSON config must be an object or an array of sources"),
    };
    if file.version > CONFIG_VERSION {
        bail!(
            "this config was written by a newer Feed version (format {})",
            file.version
        );
    }
    if file.sources.is_empty() && file.channels.is_empty() {
        bail!("this config file has no sources or channels");
    }
    let mut keys = HashSet::new();
    for (index, source) in file.sources.iter_mut().enumerate() {
        if source.key.trim().is_empty() {
            source.key = format!("source-{}", index + 1);
        }
        if !keys.insert(source.key.clone()) {
            source.key = format!("source-{}", index + 1);
            keys.insert(source.key.clone());
        }
        source.name = trim_name(&source.name, 120);
        source.labels = clean_labels(std::mem::take(&mut source.labels));
    }
    let mut channel_keys = HashSet::new();
    for (index, channel) in file.channels.iter_mut().enumerate() {
        if channel.key.trim().is_empty() {
            channel.key = format!("channel-{}", index + 1);
        }
        if !channel_keys.insert(channel.key.clone()) {
            channel.key = format!("channel-{}", index + 1);
            channel_keys.insert(channel.key.clone());
        }
        channel.name = trim_name(&channel.name, 80);
    }
    Ok(file)
}

fn folder_paths(folders: &[FolderRow]) -> HashMap<String, Vec<String>> {
    let by_id: HashMap<&str, &FolderRow> = folders
        .iter()
        .map(|folder| (folder.id.as_str(), folder))
        .collect();
    let mut out = HashMap::new();
    for folder in folders {
        let mut path = Vec::new();
        let mut current = Some(folder);
        let mut seen = HashSet::new();
        while let Some(entry) = current {
            if !seen.insert(entry.id.as_str()) {
                break;
            }
            path.insert(0, entry.name.clone());
            current = entry
                .parent_id
                .as_deref()
                .and_then(|parent| by_id.get(parent).copied());
        }
        out.insert(folder.id.clone(), path);
    }
    out
}

pub async fn build_export(
    pool: &sqlx::SqlitePool,
    source_ids: &[String],
    channel_ids: &[String],
) -> Result<FeedConfigFile> {
    let all_sources = repo::list_sources(pool).await?;
    let all_channels = repo::list_channels(pool).await?;
    let folders = repo::list_folders(pool).await?;
    let paths = folder_paths(&folders);
    let by_source: HashMap<&str, &SourceRow> = all_sources
        .iter()
        .map(|source| (source.id.as_str(), source))
        .collect();
    let by_channel: HashMap<&str, &ChannelRow> = all_channels
        .iter()
        .map(|channel| (channel.id.as_str(), channel))
        .collect();

    let mut selected_sources: HashSet<String> = source_ids
        .iter()
        .filter(|id| by_source.contains_key(id.as_str()))
        .cloned()
        .collect();
    let mut selected_channels = Vec::new();
    for id in channel_ids {
        let Some(channel) = by_channel.get(id.as_str()).copied() else {
            continue;
        };
        if !channel.filter().explicit_sources {
            selected_channels.push(channel);
            continue;
        }
        let source_ids = repo::channel_source_ids(pool, &channel.id).await?;
        if source_ids.is_empty() {
            selected_channels.push(channel);
            continue;
        }
        selected_sources.extend(source_ids);
        selected_channels.push(channel);
    }

    let mut ordered_sources = selected_sources
        .into_iter()
        .filter_map(|id| by_source.get(id.as_str()).copied())
        .collect::<Vec<_>>();
    ordered_sources.sort_by(|left, right| left.name.cmp(&right.name));

    let mut source_key_map = HashMap::new();
    let mut export_sources = Vec::new();
    for (index, source) in ordered_sources.iter().enumerate() {
        let key = format!("source-{}", index + 1);
        source_key_map.insert(source.id.clone(), key.clone());
        export_sources.push(ConfigSource {
            key,
            name: source.name.clone(),
            kind: source.kind.clone(),
            config: source.config(),
            labels: source.labels(),
            enabled: source.enabled(),
            hidden: source.hidden != 0,
            interval_seconds: Some(source.interval_seconds as u64),
            retention_days: source.retention_days.map(|days| days as u64),
            folder: source
                .folder_id
                .as_deref()
                .and_then(|id| paths.get(id).cloned())
                .unwrap_or_default(),
        });
    }

    selected_channels.sort_by(|left, right| left.name.cmp(&right.name));
    let mut export_channels = Vec::new();
    for (index, channel) in selected_channels.iter().enumerate() {
        let mut filter = channel.filter();
        let folder_paths = filter
            .folder_ids
            .iter()
            .filter_map(|id| paths.get(id).cloned())
            .collect::<Vec<_>>();
        filter.folder_ids.clear();
        let all_sources = !filter.explicit_sources;
        let source_ids = repo::channel_source_ids(pool, &channel.id).await?;
        let source_keys = if all_sources {
            Vec::new()
        } else {
            source_ids
                .iter()
                .filter_map(|id| source_key_map.get(id).cloned())
                .collect()
        };
        let mut views = channel.views();
        let mut view_folder_paths = Vec::new();
        for view in &mut views {
            let folder_paths_for_view = view
                .folder_ids
                .iter()
                .filter_map(|id| paths.get(id).cloned())
                .collect::<Vec<_>>();
            view_folder_paths.push(folder_paths_for_view);
            view.folder_ids.clear();
        }
        export_channels.push(ConfigChannel {
            key: format!("channel-{}", index + 1),
            name: channel.name.clone(),
            filter,
            folder_paths,
            view_folder_paths,
            sort: channel.sort.clone(),
            enabled: channel.enabled(),
            hidden: channel.hidden(),
            all_sources,
            source_keys,
            views,
        });
    }

    Ok(FeedConfigFile {
        format: CONFIG_FORMAT.to_string(),
        version: CONFIG_VERSION,
        exported_at: Some(crate::normalize::now_rfc3339()),
        sources: export_sources,
        channels: export_channels,
    })
}

fn source_duplicate_key(kind: &str, config: &Value) -> String {
    format!(
        "{}:{}",
        kind,
        serde_json::to_string(config).unwrap_or_default()
    )
}

async fn existing_source_keys(pool: &sqlx::SqlitePool) -> Result<HashSet<String>> {
    Ok(repo::list_sources(pool)
        .await?
        .into_iter()
        .map(|source| source_duplicate_key(&source.kind, &source.config()))
        .collect())
}

async fn channel_names(pool: &sqlx::SqlitePool) -> Result<HashSet<String>> {
    Ok(repo::list_channels(pool)
        .await?
        .into_iter()
        .map(|channel| channel.name.to_lowercase())
        .collect())
}

fn unique_channel_name(name: &str, existing: &mut HashSet<String>) -> String {
    let base = trim_name(name, 80);
    if !existing.contains(&base.to_lowercase()) {
        existing.insert(base.to_lowercase());
        return base;
    }
    for index in 1..=1000 {
        let candidate = if index == 1 {
            format!("{base} (imported)")
        } else {
            format!("{base} (imported {index})")
        };
        if !existing.contains(&candidate.to_lowercase()) {
            existing.insert(candidate.to_lowercase());
            return candidate;
        }
    }
    base
}

fn normalize_config(kind: &str, config: &Value) -> Result<Value, String> {
    if kind != "pipeline" {
        return Err(format!(
            "unknown source kind `{kind}`; import a pipeline config instead"
        ));
    }
    if config.get("pipeline").is_some() {
        return Ok(config.clone());
    }
    let template_id = config
        .get("template")
        .and_then(Value::as_str)
        .ok_or_else(|| "pipeline config needs a pipeline or template".to_string())?;
    let template = crate::pipeline::templates::template(template_id)
        .ok_or_else(|| format!("unknown pipeline template `{template_id}`"))?;
    let params = config.get("params").cloned().unwrap_or(Value::Null);
    let pipeline =
        (template.build)(&params).map_err(|error| format!("invalid pipeline template: {error}"))?;
    Ok(serde_json::json!({
        "pipeline": pipeline,
        "template": template_id,
        "params": params,
        "credential_id": config.get("credential_id").cloned(),
    }))
}

fn validate_source(
    registry: &AdapterRegistry,
    source: &ConfigSource,
) -> Result<(String, Value, u64, Option<i64>), String> {
    let config = normalize_config(&source.kind, &source.config)?;
    let adapter = registry
        .get("pipeline")
        .ok_or_else(|| "pipeline adapter missing".to_string())?;
    let validated = adapter
        .validate(&config)
        .map_err(|error| format!("{}: {error}", source.name))?;
    let name = if source.name.trim().is_empty() {
        validated
            .name
            .clone()
            .unwrap_or_else(|| "Pipeline source".to_string())
    } else {
        trim_name(&source.name, 120)
    };
    let template_id = validated
        .config
        .get("template")
        .and_then(Value::as_str)
        .and_then(crate::pipeline::templates::template);
    let interval = source
        .interval_seconds
        .unwrap_or_else(|| {
            template_id
                .as_ref()
                .map(|template| template.default_interval_seconds)
                .unwrap_or_else(|| adapter.default_interval_seconds())
        })
        .clamp(
            template_id
                .as_ref()
                .map(|template| template.min_interval_seconds)
                .unwrap_or_else(|| adapter.min_interval_seconds()),
            7 * 24 * 60 * 60,
        );
    let retention_days = match source.retention_days {
        None => None,
        Some(days) if (1..=repo::SOURCE_RETENTION_MAX_DAYS as u64).contains(&days) => {
            Some(days as i64)
        }
        Some(_) => {
            return Err(format!(
                "{}: retention must be between 1 and {} days",
                source.name,
                repo::SOURCE_RETENTION_MAX_DAYS
            ));
        }
    };
    Ok((name, validated.config, interval, retention_days))
}

async fn credential_error(
    pool: &sqlx::SqlitePool,
    _registry: &AdapterRegistry,
    kind: &str,
    config: &Value,
) -> Option<String> {
    if kind != "pipeline" {
        return None;
    }
    let pipeline = crate::adapters::pipeline::parse_source_config(config).ok()?;
    let credentials = crate::adapters::pipeline::auth_credentials(&pipeline);
    if credentials.is_empty() {
        return None;
    }
    let source_credential = config
        .get("credential_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    for credential in credentials {
        let id = credential
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or(source_credential);
        let Some(id) = id else {
            return Some(
                "this pipeline needs a connection; choose one or name it on the auth step"
                    .to_string(),
            );
        };
        if id.contains('{') {
            continue;
        }
        match crate::auth::get_credential(pool, id).await {
            Ok(Some(_)) => {}
            Ok(None) => {
                return Some(format!(
                    "connection `{id}` is not configured on this install"
                ));
            }
            Err(error) => return Some(error.to_string()),
        }
    }
    None
}

fn channel_filter(channel: &ConfigChannel) -> Result<(ChannelFilter, bool), String> {
    let mut filter = channel.filter.clone().sanitize()?;
    let all_sources =
        channel.all_sources || (channel.source_keys.is_empty() && !filter.explicit_sources);
    if all_sources {
        filter.explicit_sources = false;
    }
    Ok((filter, all_sources))
}

pub async fn inspect(
    pool: &sqlx::SqlitePool,
    registry: &AdapterRegistry,
    content: &str,
) -> Result<InspectResult> {
    let file = parse(content)?;
    let existing = existing_source_keys(pool).await?;
    let names = channel_names(pool).await?;
    let file_keys: HashSet<&str> = file
        .sources
        .iter()
        .map(|source| source.key.as_str())
        .collect();
    let mut errors = Vec::new();
    let mut sources = Vec::new();
    for source in &file.sources {
        let preview = match validate_source(registry, source) {
            Ok((name, config, _, _)) => {
                let credential_error = credential_error(pool, registry, "pipeline", &config).await;
                if let Some(message) = &credential_error {
                    errors.push(message.clone());
                }
                SourcePreview {
                    key: source.key.clone(),
                    name,
                    kind: source.kind.clone(),
                    enabled: source.enabled,
                    hidden: source.hidden,
                    folder: source.folder.clone(),
                    duplicate: existing.contains(&source_duplicate_key(&source.kind, &config)),
                    error: credential_error,
                }
            }
            Err(error) => {
                errors.push(error.clone());
                SourcePreview {
                    key: source.key.clone(),
                    name: source.name.clone(),
                    kind: source.kind.clone(),
                    enabled: source.enabled,
                    hidden: source.hidden,
                    folder: source.folder.clone(),
                    duplicate: false,
                    error: Some(error),
                }
            }
        };
        sources.push(preview);
    }
    let valid_sources: HashSet<&str> = sources
        .iter()
        .filter(|source| source.error.is_none())
        .map(|source| source.key.as_str())
        .collect();
    let mut channels = Vec::new();
    for channel in &file.channels {
        let mut error = None;
        if channel.name.trim().is_empty() {
            error = Some("a channel name is required".to_string());
        }
        let all_sources = match channel_filter(channel) {
            Ok((_, all_sources)) => all_sources,
            Err(message) => {
                error = Some(message);
                true
            }
        };
        if !all_sources {
            for key in &channel.source_keys {
                if !file_keys.contains(key.as_str()) {
                    error = Some(format!("source key `{key}` is not in this file"));
                    break;
                }
                if !valid_sources.contains(key.as_str()) {
                    error = Some(format!("source key `{key}` failed validation"));
                    break;
                }
            }
        }
        if let Some(message) = &error {
            errors.push(message.clone());
        }
        channels.push(ChannelPreview {
            key: channel.key.clone(),
            name: channel.name.clone(),
            sort: normalize_sort(&channel.sort),
            enabled: channel.enabled,
            hidden: channel.hidden,
            all_sources,
            source_keys: channel.source_keys.clone(),
            views: channel.views.len(),
            duplicate_name: names.contains(&channel.name.to_lowercase()),
            error,
        });
    }
    Ok(InspectResult {
        content: content.to_string(),
        sources,
        channels,
        errors,
    })
}

async fn ensure_folder_path(pool: &sqlx::SqlitePool, path: &[String]) -> Result<String> {
    let mut parent: Option<String> = None;
    for raw in path {
        let name = trim_name(raw, 80);
        if name.is_empty() {
            continue;
        }
        let existing = repo::find_folder(pool, &name, parent.as_deref()).await?;
        let folder = match existing {
            Some(folder) => folder,
            None => repo::create_folder(pool, &name, parent.as_deref(), false).await?,
        };
        parent = Some(folder.id);
    }
    parent.context("empty folder path")
}

pub async fn import(
    pool: &sqlx::SqlitePool,
    registry: &AdapterRegistry,
    content: &str,
    source_selection: &[String],
    channel_selection: &[String],
) -> Result<ImportResult> {
    let file = parse(content)?;
    let selected_sources: HashSet<&str> = source_selection.iter().map(String::as_str).collect();
    let selected_channels: HashSet<&str> = channel_selection.iter().map(String::as_str).collect();
    let mut existing = existing_source_keys(pool).await?;
    let mut resolved: HashMap<String, String> = HashMap::new();
    let mut errors = Vec::new();
    let mut imported_sources = 0usize;
    let mut skipped_sources = 0usize;

    for source in &file.sources {
        let validated = match validate_source(registry, source) {
            Ok(value) => value,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };
        let (name, config, interval, retention_days) = validated;
        if let Some(error) = credential_error(pool, registry, "pipeline", &config).await {
            errors.push(error);
            continue;
        }
        let key = source_duplicate_key("pipeline", &config);
        if existing.contains(&key) {
            if selected_sources.contains(source.key.as_str()) {
                skipped_sources += 1;
            }
            // A channel may legitimately reference an already-present source
            // even when the user did not select it again.
            let all = repo::list_sources(pool).await?;
            if let Some(found) = all
                .into_iter()
                .find(|row| row.kind == "pipeline" && row.config() == config)
            {
                resolved.insert(source.key.clone(), found.id);
            }
            continue;
        }
        if !selected_sources.contains(source.key.as_str()) {
            continue;
        }
        let folder_id = if source.folder.is_empty() {
            None
        } else {
            match ensure_folder_path(pool, &source.folder).await {
                Ok(id) => Some(id),
                Err(error) => {
                    errors.push(format!("{}: could not create folder: {error}", source.name));
                    None
                }
            }
        };
        let created = repo::create_source(
            pool,
            repo::NewSource {
                kind: "pipeline".to_string(),
                name,
                config,
                labels: source.labels.clone(),
                enabled: source.enabled,
                hidden: source.hidden,
                folder_id,
                interval_seconds: interval as i64,
                retention_days,
            },
        )
        .await?;
        resolved.insert(source.key.clone(), created.id);
        existing.insert(key);
        imported_sources += 1;
    }

    let mut names = channel_names(pool).await?;
    let mut imported_channels = 0usize;
    let mut skipped_channels = 0usize;
    for channel in &file.channels {
        if !selected_channels.contains(channel.key.as_str()) {
            continue;
        }
        if channel.name.trim().is_empty() {
            errors.push("a selected channel has no name".to_string());
            skipped_channels += 1;
            continue;
        }
        let (mut filter, all_sources) = match channel_filter(channel) {
            Ok(value) => value,
            Err(error) => {
                errors.push(format!("{}: {error}", channel.name));
                skipped_channels += 1;
                continue;
            }
        };
        if !channel.folder_paths.is_empty() {
            let mut folder_ids = Vec::new();
            let mut folder_error = None;
            for path in &channel.folder_paths {
                if path.is_empty() {
                    continue;
                }
                match ensure_folder_path(pool, path).await {
                    Ok(id) => folder_ids.push(id),
                    Err(error) => {
                        folder_error = Some(format!(
                            "{}: could not create channel folder: {error}",
                            channel.name
                        ));
                        break;
                    }
                }
            }
            if let Some(error) = folder_error {
                errors.push(error);
                skipped_channels += 1;
                continue;
            }
            folder_ids.sort();
            folder_ids.dedup();
            filter.folder_ids = folder_ids;
        }
        let mut views = Vec::new();
        let mut view_ids = std::collections::HashSet::new();
        let mut view_error = None;
        for (index, view) in channel.views.iter().enumerate() {
            let mut view = match view.clone().sanitize() {
                Ok(view) => view,
                Err(error) => {
                    view_error = Some(error);
                    break;
                }
            };
            if let Some(folder_paths) = channel.view_folder_paths.get(index) {
                let mut folder_ids = Vec::new();
                let mut folder_error = None;
                for path in folder_paths {
                    if path.is_empty() {
                        continue;
                    }
                    match ensure_folder_path(pool, path).await {
                        Ok(id) => folder_ids.push(id),
                        Err(error) => {
                            folder_error = Some(format!(
                                "{}: could not create view folder: {error}",
                                channel.name
                            ));
                            break;
                        }
                    }
                }
                if let Some(error) = folder_error {
                    view_error = Some(error);
                    break;
                }
                folder_ids.sort();
                folder_ids.dedup();
                view.folder_ids = folder_ids;
            }
            if view.id.trim().is_empty() || !view_ids.insert(view.id.clone()) {
                view.id = repo::new_id();
                view_ids.insert(view.id.clone());
            }
            views.push(view);
        }
        if let Some(error) = view_error {
            errors.push(format!("{}: {error}", channel.name));
            skipped_channels += 1;
            continue;
        }
        views.truncate(12);
        let source_ids = if all_sources {
            Vec::new()
        } else {
            let mut ids = Vec::new();
            let mut missing = Vec::new();
            for key in &channel.source_keys {
                match resolved.get(key) {
                    Some(id) => ids.push(id.clone()),
                    None => missing.push(key.clone()),
                }
            }
            if !missing.is_empty() {
                errors.push(format!(
                    "{}: select the source(s) {} or add them first",
                    channel.name,
                    missing.join(", ")
                ));
                skipped_channels += 1;
                continue;
            }
            ids.sort();
            ids.dedup();
            ids
        };
        let created = repo::create_channel(
            pool,
            repo::NewChannel {
                name: unique_channel_name(&channel.name, &mut names),
                filter,
                sort: normalize_sort(&channel.sort),
                position: None,
                enabled: channel.enabled,
                hidden: channel.hidden,
                views,
                source_ids,
            },
        )
        .await?;
        let _ = created;
        imported_channels += 1;
    }

    Ok(ImportResult {
        imported_sources,
        imported_channels,
        skipped_sources,
        skipped_channels,
        errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    fn rss_config(url: &str) -> Value {
        let template = crate::pipeline::templates::template("rss").expect("rss template");
        let pipeline = (template.build)(&serde_json::json!({ "url": url })).expect("pipeline");
        serde_json::json!({
            "pipeline": pipeline,
            "template": "rss",
            "params": { "url": url }
        })
    }

    async fn test_pool() -> sqlx::SqlitePool {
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

    #[tokio::test]
    async fn export_inspect_and_import_channel_with_existing_source() {
        let pool = test_pool().await;
        let registry = AdapterRegistry::built_in();
        let folder = repo::create_folder(&pool, "Config", None, false)
            .await
            .unwrap();
        let source = repo::create_source(
            &pool,
            repo::NewSource {
                retention_days: Some(14),
                kind: "pipeline".to_string(),
                name: "Exported feed".to_string(),
                config: rss_config("https://example.com/feed"),
                labels: vec!["news".to_string()],
                enabled: true,
                hidden: false,
                folder_id: None,
                interval_seconds: 1800,
            },
        )
        .await
        .unwrap();
        let channel = repo::create_channel(
            &pool,
            repo::NewChannel {
                name: "Exported channel".to_string(),
                filter: ChannelFilter {
                    labels: vec!["systems".to_string()],
                    folder_ids: vec![folder.id.clone()],
                    explicit_sources: true,
                    include_tags: vec!["rust".to_string()],
                    exclude_tags: vec!["crypto".to_string()],
                    include_keywords: vec!["compiler".to_string()],
                    exclude_keywords: vec!["giveaway".to_string()],
                    include_authors: vec!["Alice".to_string()],
                    exclude_authors: vec!["Bob".to_string()],
                    include_domains: vec!["github.com".to_string()],
                    exclude_domains: vec!["example.com".to_string()],
                    languages: vec!["en".to_string()],
                    media_only: true,
                    max_age_hours: Some(48),
                },
                sort: "top".to_string(),
                position: None,
                enabled: true,
                hidden: false,
                views: vec![crate::model::ChannelViewFilter {
                    id: "clips".to_string(),
                    name: "Clips".to_string(),
                    source_labels: vec!["vtuber-clips".to_string()],
                    exclude_source_labels: vec!["news".to_string()],
                    folder_ids: vec![folder.id.clone()],
                    include_tags: vec!["clip".to_string()],
                    exclude_tags: vec!["nsfw".to_string()],
                    include_keywords: vec!["highlight".to_string()],
                    exclude_keywords: vec!["rerun".to_string()],
                    include_authors: vec!["Clipper".to_string()],
                    exclude_authors: vec!["Spam".to_string()],
                    include_domains: vec!["youtube.com".to_string()],
                    exclude_domains: vec!["example.com".to_string()],
                    languages: vec!["en".to_string()],
                    media_only: true,
                    max_age_hours: Some(24),
                }],
                source_ids: vec![source.id.clone()],
            },
        )
        .await
        .unwrap();

        let file = build_export(&pool, &[], std::slice::from_ref(&channel.id))
            .await
            .unwrap();
        assert_eq!(file.sources.len(), 1);
        assert_eq!(file.sources[0].retention_days, Some(14));
        assert_eq!(file.channels.len(), 1);
        assert_eq!(file.channels[0].source_keys.len(), 1);
        assert!(!file.channels[0].all_sources);
        assert_eq!(file.channels[0].views.len(), 1);
        assert_eq!(file.channels[0].views[0].name, "Clips");
        assert!(file.channels[0].views[0].folder_ids.is_empty());
        assert_eq!(
            file.channels[0].view_folder_paths,
            vec![vec![vec!["Config".to_string()]]]
        );
        assert!(file.channels[0].filter.folder_ids.is_empty());
        assert_eq!(
            file.channels[0].folder_paths,
            vec![vec!["Config".to_string()]]
        );

        let content = serde_json::to_string(&file).unwrap();
        let inspected = inspect(&pool, &registry, &content).await.unwrap();
        assert!(inspected.sources[0].duplicate);
        assert!(!inspected.channels[0].all_sources);
        assert_eq!(inspected.channels[0].views, 1);

        let result = import(
            &pool,
            &registry,
            &content,
            &[],
            std::slice::from_ref(&file.channels[0].key),
        )
        .await
        .unwrap();
        assert_eq!(result.imported_sources, 0);
        assert_eq!(result.imported_channels, 1);
        assert!(result.errors.is_empty());

        let channels = repo::list_channels(&pool).await.unwrap();
        assert_eq!(channels.len(), 2);
        let imported = channels
            .iter()
            .find(|entry| entry.name.contains("imported"))
            .expect("imported channel");
        assert_eq!(
            repo::channel_source_ids(&pool, &imported.id).await.unwrap(),
            vec![source.id]
        );
        let filter = imported.filter();
        assert_eq!(filter.labels, vec!["systems"]);
        assert_eq!(filter.folder_ids, vec![folder.id.clone()]);
        assert!(filter.explicit_sources);
        assert_eq!(filter.include_tags, vec!["rust"]);
        assert_eq!(filter.exclude_tags, vec!["crypto"]);
        assert_eq!(filter.include_keywords, vec!["compiler"]);
        assert_eq!(filter.exclude_keywords, vec!["giveaway"]);
        assert_eq!(filter.include_authors, vec!["Alice"]);
        assert_eq!(filter.exclude_authors, vec!["Bob"]);
        assert_eq!(filter.include_domains, vec!["github.com"]);
        assert_eq!(filter.exclude_domains, vec!["example.com"]);
        assert_eq!(filter.languages, vec!["en"]);
        assert!(filter.media_only);
        assert_eq!(filter.max_age_hours, Some(48));

        let views = imported.views();
        assert_eq!(views.len(), 1);
        let view = &views[0];
        assert_eq!(view.id, "clips");
        assert_eq!(view.name, "Clips");
        assert_eq!(view.source_labels, vec!["vtuber-clips"]);
        assert_eq!(view.exclude_source_labels, vec!["news"]);
        assert_eq!(view.folder_ids, vec![folder.id]);
        assert_eq!(view.include_tags, vec!["clip"]);
        assert_eq!(view.exclude_tags, vec!["nsfw"]);
        assert_eq!(view.include_keywords, vec!["highlight"]);
        assert_eq!(view.exclude_keywords, vec!["rerun"]);
        assert_eq!(view.include_authors, vec!["Clipper"]);
        assert_eq!(view.exclude_authors, vec!["Spam"]);
        assert_eq!(view.include_domains, vec!["youtube.com"]);
        assert_eq!(view.exclude_domains, vec!["example.com"]);
        assert_eq!(view.languages, vec!["en"]);
        assert!(view.media_only);
        assert_eq!(view.max_age_hours, Some(24));
    }

    #[tokio::test]
    async fn preserves_a_full_pipeline_config_through_export_and_import() {
        let pool = test_pool().await;
        let registry = AdapterRegistry::built_in();
        let folder = repo::create_folder(&pool, "AI", None, false).await.unwrap();
        let folder = repo::create_folder(&pool, "Research", Some(&folder.id), false)
            .await
            .unwrap();
        let pipeline = serde_json::json!({
            "version": 1,
            "steps": [
                {
                    "type": "http",
                    "id": "page",
                    "url": "https://example.com/api",
                    "query": { "q": "rust" }
                },
                {
                    "type": "map",
                    "id": "items",
                    "from": "page",
                    "mapping": {
                        "id": "id",
                        "title": "title",
                        "url": "url",
                        "media_filter": {
                            "max_items": 3,
                            "where": [
                                { "path": "type", "op": "equals", "value": "image" }
                            ]
                        },
                        "language_detect": {
                            "paths": ["title", "summary"],
                            "strip_html": true
                        },
                        "static_tags": ["round-trip"]
                    }
                }
            ],
            "pagination": {
                "type": "cursor",
                "from": "page",
                "cursor": "next",
                "param": "cursor"
            },
            "backfill": {
                "type": "date",
                "from": "page",
                "param": "date",
                "cursor_key": "date",
                "step_days": -1
            },
            "limits": { "max_items": 50 },
            "output": { "content_mode": "media" }
        });
        let config = serde_json::json!({
            "pipeline": pipeline,
            "template": null,
            "params": { "origin": "round-trip" }
        });
        let source = repo::create_source(
            &pool,
            repo::NewSource {
                kind: "pipeline".to_string(),
                name: "Full pipeline".to_string(),
                config: config.clone(),
                labels: vec!["ai".to_string(), "research".to_string()],
                enabled: true,
                hidden: true,
                folder_id: Some(folder.id.clone()),
                interval_seconds: 1234,
                retention_days: Some(21),
            },
        )
        .await
        .unwrap();

        let file = build_export(&pool, std::slice::from_ref(&source.id), &[])
            .await
            .unwrap();
        assert_eq!(file.sources.len(), 1);
        assert_eq!(file.sources[0].config, config);
        assert_eq!(file.sources[0].folder, vec!["AI", "Research"]);
        assert_eq!(file.sources[0].labels, vec!["ai", "research"]);
        assert_eq!(file.sources[0].interval_seconds, Some(1234));
        assert_eq!(file.sources[0].retention_days, Some(21));
        assert!(file.sources[0].hidden);

        let content = serde_json::to_string(&file).unwrap();
        let inspected = inspect(&pool, &registry, &content).await.unwrap();
        assert!(inspected.errors.is_empty(), "{:?}", inspected.errors);
        assert!(inspected.sources[0].duplicate);

        let destination = test_pool().await;
        let result = import(
            &destination,
            &registry,
            &content,
            &[file.sources[0].key.clone()],
            &[],
        )
        .await
        .unwrap();
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(result.imported_sources, 1);
        let imported = repo::list_sources(&destination).await.unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].config(), config);
        assert_eq!(imported[0].name, "Full pipeline");
        assert_eq!(imported[0].labels(), vec!["ai", "research"]);
        assert_eq!(imported[0].interval_seconds, 1234);
        assert_eq!(imported[0].retention_days, Some(21));
        assert_eq!(imported[0].hidden, 1);
        let folders = repo::list_folders(&destination).await.unwrap();
        let imported_folder = imported[0].folder_id.as_deref().expect("folder");
        let folder = folders
            .iter()
            .find(|entry| entry.id == imported_folder)
            .expect("research folder");
        assert_eq!(folder.name, "Research");
        assert!(
            folders
                .iter()
                .any(|entry| entry.id == folder.parent_id.clone().unwrap() && entry.name == "AI")
        );
    }

    #[tokio::test]
    async fn starter_example_config_validates() {
        let pool = test_pool().await;
        let registry = AdapterRegistry::built_in();
        let inspected = inspect(
            &pool,
            &registry,
            include_str!("../../examples/feed-config-starter.json"),
        )
        .await
        .unwrap();
        assert!(inspected.errors.is_empty(), "{:?}", inspected.errors);
        assert_eq!(inspected.sources.len(), 3);
        assert_eq!(inspected.channels.len(), 2);
    }

    #[tokio::test]
    async fn imports_source_retention_override() {
        let pool = test_pool().await;
        let registry = AdapterRegistry::built_in();
        let content = serde_json::json!({
            "format": CONFIG_FORMAT,
            "version": CONFIG_VERSION,
            "sources": [{
                "key": "source-1",
                "name": "Retained feed",
                "kind": "pipeline",
                "config": {
                    "template": "rss",
                    "params": { "url": "https://example.com/retained" }
                },
                "retention_days": 21
            }],
            "channels": []
        })
        .to_string();
        let result = import(&pool, &registry, &content, &["source-1".to_string()], &[])
            .await
            .unwrap();
        assert_eq!(result.imported_sources, 1);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let sources = repo::list_sources(&pool).await.unwrap();
        assert_eq!(sources[0].retention_days, Some(21));
    }

    #[test]
    fn parses_the_legacy_source_array() {
        let file =
            parse(r#"[{"kind":"rss","name":"Feed","config":{"url":"https://example.com/feed"}}]"#)
                .unwrap();
        assert_eq!(file.sources.len(), 1);
        assert_eq!(file.sources[0].key, "source-1");
        assert!(file.channels.is_empty());
    }
}
