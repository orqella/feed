-- Separate source-known sensitive media from a textual content warning.
-- Sensitive media blurs the thumbnail; a content warning gates the body.
ALTER TABLE items ADD COLUMN sensitive_media INTEGER NOT NULL DEFAULT 0;
