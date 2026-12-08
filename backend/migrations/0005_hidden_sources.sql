-- A hidden source stays configured and can keep polling, but its items are
-- excluded from every channel, search, and count. This is separate from
-- enabled/paused and from per-item hidden state.
ALTER TABLE sources ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
