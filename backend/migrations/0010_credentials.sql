-- Provider credentials for authenticated sources. Secrets are stored locally in
-- feed.db in plaintext, like credentials embedded in custom source URLs; the
-- UI warns about this. Tokens are cached separately and can be refreshed.
CREATE TABLE IF NOT EXISTS provider_credentials (
  id          TEXT PRIMARY KEY,
  provider    TEXT NOT NULL,
  name        TEXT NOT NULL,
  secret_json TEXT NOT NULL,
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS provider_credentials_provider_idx
  ON provider_credentials (provider, name);

CREATE TABLE IF NOT EXISTS provider_tokens (
  credential_id TEXT PRIMARY KEY REFERENCES provider_credentials(id) ON DELETE CASCADE,
  token_json    TEXT NOT NULL,
  expires_at    TEXT,
  updated_at    TEXT NOT NULL
);
