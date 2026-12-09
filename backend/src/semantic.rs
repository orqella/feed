use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use model2vec_rs::model::StaticModel;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tokio::sync::{Mutex, RwLock};

use crate::http_client::SafeClient;
use crate::repo;

pub const MODEL_ID: &str = "minishlab/potion-base-8M";
const MODEL_DIR: &str = "potion-base-8M";
const MODEL_REVISION: &str = "bf8b056651a2c21b8d2565580b8569da283cab23";
const BATCH_ITEMS: usize = 64;
const MAX_EMBEDDINGS: i64 = 5_000;
const MAX_TEXT_CHARS: usize = 2_400;

const MODEL_FILES: [(&str, usize, &str); 3] = [
    (
        "config.json",
        1 << 20,
        "2a6ac0e9aaa356a68a5688070db78fc3a464fefe85d2f06a1905ce3718687553",
    ),
    (
        "tokenizer.json",
        8 << 20,
        "e67e803f624fb4d67dea1c730d06e1067e1b14d830e2c2202569e3ef0f70bb50",
    ),
    (
        "model.safetensors",
        64 << 20,
        "f65d0f325faadc1e121c319e2faa41170d3fa07d8c89abd48ca5358d9a223de2",
    ),
];

#[derive(Debug, Clone, Serialize, Default)]
pub struct SemanticStatus {
    pub enabled: bool,
    pub ready: bool,
    pub model: &'static str,
    pub embedded_items: i64,
    pub pending_items: i64,
    pub clusters: i64,
    pub error: Option<String>,
}

pub struct SemanticService {
    pool: SqlitePool,
    model_dir: PathBuf,
    enabled: bool,
    model: RwLock<Option<Arc<StaticModel>>>,
    status: RwLock<SemanticStatus>,
    client: SafeClient,
    work: Mutex<()>,
    cluster_state: Mutex<ClusterState>,
}

#[derive(Debug, Clone)]
struct ClusterState {
    last_at: Option<Instant>,
    last_count: i64,
}

impl SemanticService {
    pub fn new(pool: SqlitePool, data_dir: PathBuf, enabled: bool) -> Self {
        let model_dir = data_dir.join("models").join(MODEL_DIR);
        Self {
            pool,
            model_dir,
            enabled,
            model: RwLock::new(None),
            status: RwLock::new(SemanticStatus {
                enabled,
                ready: false,
                model: MODEL_ID,
                ..SemanticStatus::default()
            }),
            client: SafeClient::new(format!(
                "Feed/{} (+https://orqella.io; Orqella module)",
                env!("CARGO_PKG_VERSION")
            )),
            work: Mutex::new(()),
            cluster_state: Mutex::new(ClusterState {
                last_at: None,
                last_count: 0,
            }),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub async fn status(&self) -> SemanticStatus {
        let mut status = self.status.read().await.clone();
        if let Ok((embedded, pending, clusters)) = repo::embedding_stats(&self.pool).await {
            status.embedded_items = embedded;
            status.pending_items = pending;
            status.clusters = clusters;
        }
        status
    }

    pub async fn run(self: Arc<Self>) {
        if !self.enabled {
            return;
        }
        loop {
            let delay = match self.refresh().await {
                Ok(true) => Duration::from_secs(20),
                Ok(false) => Duration::from_secs(300),
                Err(error) => {
                    tracing::warn!(%error, "semantic embedding pass failed");
                    self.set_error(error.to_string()).await;
                    Duration::from_secs(300)
                }
            };
            tokio::time::sleep(delay).await;
        }
    }

    async fn refresh(&self) -> Result<bool> {
        let _guard = self.work.lock().await;
        self.ensure_model().await?;
        let rows = repo::items_missing_embeddings(&self.pool, BATCH_ITEMS as i64).await?;
        let mut embedded = false;
        if !rows.is_empty() {
            let texts: Vec<String> = rows.iter().map(embedding_text).collect();
            let model = self
                .model
                .read()
                .await
                .clone()
                .context("semantic model is not loaded")?;
            let vectors = tokio::task::spawn_blocking(move || model.encode(&texts))
                .await
                .context("semantic encoding task failed")?;
            if vectors.len() != rows.len() {
                bail!("semantic model returned the wrong number of vectors");
            }
            let values: Vec<(String, Vec<f32>)> = rows
                .iter()
                .zip(vectors)
                .map(|(row, vector)| (row.id.clone(), vector))
                .collect();
            repo::upsert_embeddings(&self.pool, MODEL_ID, &values).await?;
            embedded = true;
        }

        let (embedded_count, pending_count, clusters) = repo::embedding_stats(&self.pool).await?;
        let mut status = self.status.write().await;
        status.ready = self.model.read().await.is_some();
        status.embedded_items = embedded_count;
        status.pending_items = pending_count;
        status.clusters = clusters;
        status.error = None;
        drop(status);

        if embedded && self.should_recluster(embedded_count).await {
            match repo::recent_embedding_vectors(&self.pool, MAX_EMBEDDINGS).await {
                Ok(rows) => {
                    let assignments = cluster_vectors(&rows);
                    if !assignments.is_empty() {
                        repo::set_embedding_clusters(&self.pool, &assignments).await?;
                        let (_, _, clusters) = repo::embedding_stats(&self.pool).await?;
                        self.status.write().await.clusters = clusters;
                    }
                    let mut state = self.cluster_state.lock().await;
                    state.last_at = Some(Instant::now());
                    state.last_count = embedded_count;
                }
                Err(error) => tracing::warn!(%error, "could not load vectors for clustering"),
            }
        }
        Ok(embedded)
    }

    async fn should_recluster(&self, embedded_count: i64) -> bool {
        let state = self.cluster_state.lock().await;
        let by_time = state
            .last_at
            .map(|at| at.elapsed() >= Duration::from_secs(600))
            .unwrap_or(true);
        let by_count = embedded_count.saturating_sub(state.last_count) >= 32;
        by_time || by_count
    }

    async fn set_error(&self, message: String) {
        let mut status = self.status.write().await;
        status.ready = false;
        status.error = Some(message);
    }

    async fn ensure_model(&self) -> Result<()> {
        if self.model.read().await.is_some() {
            return Ok(());
        }
        self.ensure_model_files().await?;
        let model_dir = self.model_dir.clone();
        let model = tokio::task::spawn_blocking(move || {
            StaticModel::from_pretrained(&model_dir, None, Some(true), None)
        })
        .await
        .context("semantic model load task failed")??;
        *self.model.write().await = Some(Arc::new(model));
        self.status.write().await.ready = true;
        tracing::info!(model = MODEL_ID, "semantic model loaded");
        Ok(())
    }

    async fn ensure_model_files(&self) -> Result<()> {
        tokio::fs::create_dir_all(&self.model_dir)
            .await
            .with_context(|| format!("could not create {}", self.model_dir.display()))?;
        for (name, max_bytes, expected) in MODEL_FILES {
            let path = self.model_dir.join(name);
            if let Ok(bytes) = tokio::fs::read(&path).await
                && !bytes.is_empty()
                && hex_digest(&bytes) == expected
            {
                continue;
            }
            let url = format!("https://huggingface.co/{MODEL_ID}/resolve/{MODEL_REVISION}/{name}");
            tracing::info!(%url, "downloading semantic model file");
            let response = self
                .client
                .get(&url, &[("Accept", "*/*")], max_bytes)
                .await
                .with_context(|| format!("could not download {name}"))?;
            if !response.is_success() {
                bail!(
                    "semantic model download for {name} returned HTTP {}",
                    response.status
                );
            }
            if hex_digest(&response.body) != expected {
                bail!("semantic model file {name} failed its checksum");
            }
            let temp = path.with_extension("tmp");
            tokio::fs::write(&temp, &response.body)
                .await
                .with_context(|| format!("could not write {}", temp.display()))?;
            tokio::fs::rename(&temp, &path)
                .await
                .with_context(|| format!("could not finalize {}", path.display()))?;
        }
        Ok(())
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn embedding_text(row: &repo::EmbeddingSourceRow) -> String {
    let mut text = row.title.trim().to_string();
    let body = if !row.content_text.trim().is_empty() {
        row.content_text.as_str()
    } else {
        row.summary_html.as_str()
    };
    if !body.trim().is_empty() {
        text.push_str(". ");
        text.push_str(&body.chars().take(MAX_TEXT_CHARS).collect::<String>());
    }
    if let Ok(tags) = serde_json::from_str::<Vec<String>>(&row.tags_json) {
        let tags: Vec<String> = tags
            .into_iter()
            .map(|tag| tag.trim().to_lowercase())
            .filter(|tag| !tag.is_empty())
            .take(12)
            .collect();
        if !tags.is_empty() {
            text.push_str(" Tags: ");
            text.push_str(&tags.join(", "));
        }
    }
    text
}

pub fn interest_vector(
    events: &[repo::SemanticInterestEvent],
    now: DateTime<Utc>,
) -> Option<Vec<f32>> {
    let mut total: Vec<f32> = Vec::new();
    for event in events {
        let weight = interest_weight(event);
        if weight == 0.0 {
            continue;
        }
        let decay = DateTime::parse_from_rfc3339(&event.created_at)
            .map(|created| {
                let days = now
                    .signed_duration_since(created.with_timezone(&Utc))
                    .num_seconds()
                    .max(0) as f64
                    / 86_400.0;
                0.5_f64.powf(days / 180.0)
            })
            .unwrap_or(1.0);
        let weight = weight * decay;
        if total.is_empty() {
            total = vec![0.0; event.vector.len()];
        }
        for (index, value) in event.vector.iter().enumerate() {
            if let Some(slot) = total.get_mut(index) {
                *slot += *value * weight as f32;
            }
        }
    }
    normalize(&mut total);
    if total.is_empty() { None } else { Some(total) }
}

fn interest_weight(event: &repo::SemanticInterestEvent) -> f64 {
    match event.kind.as_str() {
        "save" | "more_like" | "open_original" => 1.0,
        "unsave" => -0.5,
        "less_like" => -1.0,
        "dwell" if event.value >= 20_000.0 => 0.1,
        _ => 0.0,
    }
}

pub fn cosine(a: &[f32], b: &[f32]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0_f64;
    for (left, right) in a.iter().zip(b) {
        dot += *left as f64 * *right as f64;
    }
    dot.clamp(-1.0, 1.0)
}

fn normalize(vector: &mut [f32]) {
    let norm = vector
        .iter()
        .map(|value| (*value as f64) * (*value as f64))
        .sum::<f64>()
        .sqrt();
    if norm < 1e-9 {
        return;
    }
    for value in vector {
        *value = (*value as f64 / norm) as f32;
    }
}

pub fn cluster_vectors(rows: &[repo::EmbeddingVector]) -> Vec<(String, i64)> {
    if rows.is_empty() {
        return Vec::new();
    }
    if rows.len() < 4 {
        return rows.iter().map(|row| (row.item_id.clone(), 0)).collect();
    }
    let k = ((rows.len() as f64).sqrt() / 2.0).round().clamp(2.0, 24.0) as usize;
    let dim = rows[0].vector.len();
    if dim == 0 {
        return Vec::new();
    }

    let mut centroids: Vec<Vec<f32>> = Vec::with_capacity(k);
    centroids.push(rows[0].vector.clone());
    while centroids.len() < k {
        let mut best_index = 0;
        let mut best_distance = -1.0_f64;
        for (index, row) in rows.iter().enumerate() {
            let distance = centroids
                .iter()
                .map(|centroid| 1.0 - cosine(&row.vector, centroid))
                .fold(f64::INFINITY, f64::min);
            if distance > best_distance {
                best_distance = distance;
                best_index = index;
            }
        }
        centroids.push(rows[best_index].vector.clone());
    }

    let mut assignments = vec![0usize; rows.len()];
    for _ in 0..8 {
        for (index, row) in rows.iter().enumerate() {
            let mut best = 0;
            let mut best_distance = f64::INFINITY;
            for (cluster, centroid) in centroids.iter().enumerate() {
                let distance = 1.0 - cosine(&row.vector, centroid);
                if distance < best_distance {
                    best_distance = distance;
                    best = cluster;
                }
            }
            assignments[index] = best;
        }
        let mut sums = vec![vec![0.0_f32; dim]; centroids.len()];
        let mut counts = vec![0usize; centroids.len()];
        for (row, cluster) in rows.iter().zip(assignments.iter().copied()) {
            counts[cluster] += 1;
            for (slot, value) in sums[cluster].iter_mut().zip(&row.vector) {
                *slot += *value;
            }
        }
        for (cluster, sum) in sums.iter_mut().enumerate() {
            if counts[cluster] == 0 {
                continue;
            }
            for value in sum.iter_mut() {
                *value /= counts[cluster] as f32;
            }
            normalize(sum);
            centroids[cluster] = std::mem::take(sum);
        }
    }

    rows.iter()
        .zip(assignments)
        .map(|(row, cluster)| (row.item_id.clone(), cluster as i64))
        .collect()
}

pub fn vectors_to_map(rows: &[repo::EmbeddingVector]) -> HashMap<String, Vec<f32>> {
    rows.iter()
        .map(|row| (row.item_id.clone(), row.vector.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_and_normalization_are_stable() {
        let mut vector = vec![3.0, 4.0];
        normalize(&mut vector);
        assert!((vector[0] - 0.6).abs() < 1e-6);
        assert!((vector[1] - 0.8).abs() < 1e-6);
        assert!((cosine(&vector, &vector) - 1.0).abs() < 1e-9);
        assert!(cosine(&vector, &[0.8, -0.6]) < 0.5);
    }

    #[test]
    fn interest_vector_uses_explicit_actions_and_weak_dwell() {
        let now = Utc::now();
        let event = |kind: &str, vector: Vec<f32>, value: f64| repo::SemanticInterestEvent {
            vector,
            kind: kind.to_string(),
            value,
            created_at: now.to_rfc3339(),
        };
        let events = vec![
            event("save", vec![1.0, 0.0], 1.0),
            event("dwell", vec![0.0, 1.0], 60_000.0),
        ];
        let vector = interest_vector(&events, now).expect("interest vector");
        assert!(vector[0] > 0.9);
        assert!(vector[1] < 0.1);
    }

    #[test]
    fn loads_a_local_model_when_requested() {
        let Ok(dir) = std::env::var("FEED_TEST_MODEL_DIR") else {
            return;
        };
        let model = StaticModel::from_pretrained(dir, None, Some(true), None)
            .expect("local semantic model");
        let vectors = model.encode(&["Rust compiler release notes".to_string()]);
        assert_eq!(vectors.len(), 1);
        assert!(!vectors[0].is_empty());
        assert!(vectors[0].iter().any(|value| *value != 0.0));
    }

    #[test]
    fn clusters_assign_similar_vectors_together() {
        let rows = vec![
            repo::EmbeddingVector {
                item_id: "a".to_string(),
                vector: vec![1.0, 0.0],
            },
            repo::EmbeddingVector {
                item_id: "b".to_string(),
                vector: vec![0.99, 0.01],
            },
            repo::EmbeddingVector {
                item_id: "c".to_string(),
                vector: vec![0.0, 1.0],
            },
            repo::EmbeddingVector {
                item_id: "d".to_string(),
                vector: vec![0.01, 0.99],
            },
        ];
        let assignments: HashMap<_, _> = cluster_vectors(&rows).into_iter().collect();
        assert_eq!(assignments["a"], assignments["b"]);
        assert_eq!(assignments["c"], assignments["d"]);
        assert_ne!(assignments["a"], assignments["c"]);
    }
}
