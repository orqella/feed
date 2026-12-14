-- Match the actual feed order, including undated items and timestamp ties.
-- Both ranked candidates and recent embedding lookups can stop at the limit.
CREATE INDEX IF NOT EXISTS items_recent_idx
  ON items (COALESCE(published_at, fetched_at) DESC, id DESC);
