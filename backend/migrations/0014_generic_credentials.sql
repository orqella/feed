-- Generalize provider credentials into reusable connection kinds. A pipeline
-- auth step references a credential id; the credential decides how its secret
-- is injected into a request.
ALTER TABLE provider_credentials RENAME COLUMN provider TO kind;
ALTER TABLE provider_credentials ADD COLUMN inject TEXT NOT NULL DEFAULT 'bearer';
ALTER TABLE provider_credentials ADD COLUMN header_name TEXT;

UPDATE provider_credentials
SET inject = 'query', header_name = 'key'
WHERE kind = 'youtube';

UPDATE provider_credentials
SET inject = 'bearer', header_name = NULL
WHERE kind = 'twitch';

DROP INDEX IF EXISTS provider_credentials_provider_idx;
CREATE INDEX IF NOT EXISTS provider_credentials_kind_idx
  ON provider_credentials (kind, name);
