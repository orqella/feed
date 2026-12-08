-- A hidden folder leaves the source rail by default but keeps its members and
-- children. The visibility toggle reveals it; item visibility is unaffected
-- because folders are organizational.
ALTER TABLE folders ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
