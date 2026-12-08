-- Optional source folders. Folders nest through parent_id; a source belongs to
-- at most one folder. Deleting a folder re-homes its children and sources one
-- level up instead of deleting them.
CREATE TABLE IF NOT EXISTS folders (
  id         TEXT PRIMARY KEY,
  name       TEXT NOT NULL,
  parent_id  TEXT REFERENCES folders(id) ON DELETE CASCADE,
  position   INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS folders_parent_idx ON folders (parent_id, position);

ALTER TABLE sources ADD COLUMN folder_id TEXT REFERENCES folders(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS sources_folder_idx ON sources (folder_id);
