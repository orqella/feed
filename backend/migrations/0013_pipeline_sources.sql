ALTER TABLE sources ADD COLUMN template TEXT;
ALTER TABLE sources ADD COLUMN content_mode TEXT NOT NULL DEFAULT 'article';
