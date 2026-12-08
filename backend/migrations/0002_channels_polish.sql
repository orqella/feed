-- M2/M3 polish: content warnings, classified source errors, and optional
-- upstream backfill cursors.
ALTER TABLE items ADD COLUMN content_warning TEXT;
ALTER TABLE sources ADD COLUMN last_error_kind TEXT;
ALTER TABLE sources ADD COLUMN backfill_cursor_json TEXT;
