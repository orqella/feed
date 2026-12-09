use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// The subset of module settings that affects sidecar startup. Source and
/// channel settings live in SQLite so they can change without a restart.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ModuleConfig {
    pub default_refresh_minutes: u64,
    pub retention_days: u64,
    pub db_size_limit_mb: u64,
    pub recommendations: bool,
    pub semantic_embeddings: bool,
    pub load_remote_images: bool,
    pub show_thumbnails: bool,
    pub auto_read_seconds: u64,
    pub log_level: String,
}

impl Default for ModuleConfig {
    fn default() -> Self {
        Self {
            default_refresh_minutes: 15,
            retention_days: 90,
            db_size_limit_mb: 4096,
            recommendations: true,
            semantic_embeddings: false,
            load_remote_images: false,
            show_thumbnails: true,
            auto_read_seconds: 5,
            log_level: "info".to_string(),
        }
    }
}

impl ModuleConfig {
    pub fn refresh_seconds(&self) -> u64 {
        self.default_refresh_minutes.clamp(5, 240) * 60
    }

    pub fn retention_days(&self) -> u64 {
        self.retention_days.clamp(7, 365)
    }

    pub fn db_size_limit_bytes(&self) -> u64 {
        self.db_size_limit_mb.clamp(0, 102_400) * 1024 * 1024
    }

    pub fn log_filter(&self) -> String {
        match self.log_level.as_str() {
            "error" | "warn" | "info" | "debug" => self.log_level.clone(),
            _ => "info".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub port: u16,
    pub token: String,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub module_config: ModuleConfig,
    pub node: Option<String>,
}

impl Settings {
    pub fn from_env() -> Result<Self> {
        let port = env::var("ORQELLA_MODULE_PORT")
            .context("ORQELLA_MODULE_PORT is not set")?
            .parse::<u16>()
            .context("ORQELLA_MODULE_PORT is not a valid port")?;

        let token = env::var("ORQELLA_MODULE_TOKEN").context("ORQELLA_MODULE_TOKEN is not set")?;
        if token.len() < 16 {
            bail!("ORQELLA_MODULE_TOKEN is unexpectedly short");
        }

        let module_config = match env::var("ORQELLA_MODULE_CONFIG") {
            Ok(raw) if !raw.trim().is_empty() => serde_json::from_str::<ModuleConfig>(&raw)
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, "ignoring invalid ORQELLA_MODULE_CONFIG");
                    ModuleConfig::default()
                }),
            _ => ModuleConfig::default(),
        };

        let data_dir = match env::var("FEED_DATA_DIR") {
            Ok(path) if !path.trim().is_empty() => PathBuf::from(path),
            _ => env::current_dir()
                .context("could not determine the working directory")?
                .join("data"),
        };

        std::fs::create_dir_all(&data_dir)
            .with_context(|| format!("could not create data directory {}", data_dir.display()))?;

        let db_path = data_dir.join("feed.db");
        let node = env::var("ORQELLA_NODE")
            .ok()
            .filter(|value| !value.is_empty());

        Ok(Self {
            port,
            token,
            data_dir,
            db_path,
            module_config,
            node,
        })
    }

    pub fn data_dir_display(&self) -> String {
        display_path(&self.data_dir)
    }
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
