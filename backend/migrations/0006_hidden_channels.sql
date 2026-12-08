-- A hidden channel leaves the sidebar by default but keeps its filters,
-- source membership, and position. A channel is a saved view rather than an
-- item container, so its items remain available in All and other channels.
ALTER TABLE channels ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
