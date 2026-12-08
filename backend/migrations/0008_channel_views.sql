-- Named filter presets inside one channel. Each preset can add source-label
-- constraints and item-level rules; the channel's base filter and membership
-- remain in force.
ALTER TABLE channels ADD COLUMN views_json TEXT NOT NULL DEFAULT '[]';
