-- Feed core store. Timestamps are RFC 3339 UTC text so the file stays readable
-- and sorts lexicographically. IDs are UUID v7 text (assigned by the app).

CREATE TABLE IF NOT EXISTS meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

INSERT OR IGNORE INTO meta (key, value)
VALUES ('installation_id', lower(hex(randomblob(16))));

INSERT OR IGNORE INTO meta (key, value)
VALUES ('created_at', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'));

CREATE TABLE IF NOT EXISTS sources (
  id                    TEXT PRIMARY KEY,
  kind                  TEXT NOT NULL,
  name                  TEXT NOT NULL,
  config_json           TEXT NOT NULL,
  labels_json           TEXT NOT NULL DEFAULT '[]',
  enabled               INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
  interval_seconds      INTEGER NOT NULL CHECK (interval_seconds > 0),
  next_fetch_at         TEXT,
  etag                  TEXT,
  last_modified         TEXT,
  cursor_json           TEXT,
  last_fetch_at         TEXT,
  last_success_at       TEXT,
  last_error            TEXT,
  consecutive_failures  INTEGER NOT NULL DEFAULT 0,
  created_at            TEXT NOT NULL,
  updated_at            TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS sources_due_idx
  ON sources (enabled, next_fetch_at);

CREATE TABLE IF NOT EXISTS items (
  id             TEXT PRIMARY KEY,
  source_id      TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
  external_id    TEXT NOT NULL,
  url            TEXT,
  canonical_url  TEXT,
  dedupe_key     TEXT,
  title          TEXT NOT NULL,
  author         TEXT,
  author_url     TEXT,
  published_at   TEXT,
  fetched_at     TEXT NOT NULL,
  summary_html   TEXT,
  content_html   TEXT,
  content_text   TEXT,
  language       TEXT,
  tags_json      TEXT NOT NULL DEFAULT '[]',
  media_json     TEXT NOT NULL DEFAULT '[]',
  score          REAL,
  comments_count INTEGER,
  raw_json       TEXT,
  created_at     TEXT NOT NULL,
  updated_at     TEXT NOT NULL,
  UNIQUE (source_id, external_id)
);

CREATE INDEX IF NOT EXISTS items_published_idx ON items (published_at DESC);
CREATE INDEX IF NOT EXISTS items_source_idx    ON items (source_id, published_at DESC);
CREATE INDEX IF NOT EXISTS items_canonical_idx ON items (canonical_url);
CREATE INDEX IF NOT EXISTS items_dedupe_idx    ON items (dedupe_key);

CREATE TABLE IF NOT EXISTS item_state (
  item_id       TEXT PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
  read_at       TEXT,
  saved_at      TEXT,
  hidden_at     TEXT,
  seen_count    INTEGER NOT NULL DEFAULT 0,
  last_shown_at TEXT,
  dwell_ms      INTEGER NOT NULL DEFAULT 0,
  updated_at    TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS item_state_unread_idx
  ON item_state (read_at, saved_at, hidden_at);

CREATE TABLE IF NOT EXISTS channels (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  filter_json TEXT NOT NULL,
  sort        TEXT NOT NULL DEFAULT 'recommended',
  position    INTEGER NOT NULL DEFAULT 0,
  enabled     INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS channel_sources (
  channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
  source_id  TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
  PRIMARY KEY (channel_id, source_id)
);

CREATE TABLE IF NOT EXISTS interactions (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  item_id    TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  kind       TEXT NOT NULL,
  value      REAL NOT NULL DEFAULT 1,
  surface    TEXT,
  created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS interactions_item_idx ON interactions (item_id, created_at);
CREATE INDEX IF NOT EXISTS interactions_created_idx ON interactions (created_at);

CREATE TABLE IF NOT EXISTS interest_weights (
  feature    TEXT PRIMARY KEY,
  weight     REAL NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS embeddings (
  item_id    TEXT PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
  model      TEXT NOT NULL,
  dim        INTEGER NOT NULL,
  vector     BLOB NOT NULL,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS fetch_runs (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  source_id   TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
  started_at  TEXT NOT NULL,
  finished_at TEXT,
  status      TEXT NOT NULL,
  http_status INTEGER,
  items_seen  INTEGER NOT NULL DEFAULT 0,
  items_new   INTEGER NOT NULL DEFAULT 0,
  error       TEXT,
  duration_ms INTEGER
);

CREATE INDEX IF NOT EXISTS fetch_runs_source_idx ON fetch_runs (source_id, started_at DESC);
