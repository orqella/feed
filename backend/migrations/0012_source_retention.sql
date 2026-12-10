-- Optional per-source age-based retention override. NULL uses the module-wide
-- retention default. Values are days and are bounded to keep a typo from
-- becoming an accidental permanent or one-minute retention policy.
ALTER TABLE sources ADD COLUMN retention_days INTEGER
  CHECK (retention_days IS NULL OR (retention_days BETWEEN 1 AND 3650));
