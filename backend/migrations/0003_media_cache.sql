-- Thumbnail/media cache. Images are fetched by the sidecar through the
-- SSRF-safe client and served to the module page through the daemon's
-- module-scoped media capability, so the browser never contacts image hosts.
CREATE TABLE IF NOT EXISTS media_cache (
  url_hash     TEXT PRIMARY KEY,
  url          TEXT NOT NULL,
  content_type TEXT NOT NULL,
  bytes        BLOB NOT NULL,
  size_bytes   INTEGER NOT NULL,
  fetched_at   TEXT NOT NULL,
  last_used_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS media_cache_last_used_idx
  ON media_cache (last_used_at);
