-- Local static text embeddings for semantic ranking and related items.
-- Vectors are little-endian f32 values normalized to unit length.
CREATE TABLE IF NOT EXISTS embeddings (
  item_id    TEXT PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
  model      TEXT NOT NULL,
  dim        INTEGER NOT NULL,
  vector     BLOB NOT NULL,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS embedding_clusters (
  item_id    TEXT PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
  cluster_id INTEGER NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS embedding_clusters_cluster_idx
  ON embedding_clusters (cluster_id);
