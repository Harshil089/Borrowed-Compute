-- PART 5: the confirmation ladder and the report fields travel with the finding.
-- Postgres flavour.

ALTER TABLE findings ADD COLUMN IF NOT EXISTS rung              TEXT NOT NULL DEFAULT 'confirm';
ALTER TABLE findings ADD COLUMN IF NOT EXISTS endpoint_template TEXT NOT NULL DEFAULT '';
ALTER TABLE findings ADD COLUMN IF NOT EXISTS run_id            TEXT NOT NULL DEFAULT '';
ALTER TABLE findings ADD COLUMN IF NOT EXISTS poc_json          TEXT;
ALTER TABLE findings ADD COLUMN IF NOT EXISTS composed_of_json  TEXT NOT NULL DEFAULT '[]';