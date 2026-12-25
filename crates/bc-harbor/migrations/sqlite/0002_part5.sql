-- PART 5: the confirmation ladder and the report fields travel with the finding.
-- SQLite flavour; the postgres directory carries the equivalent.

ALTER TABLE findings ADD COLUMN rung              TEXT NOT NULL DEFAULT 'confirm';
ALTER TABLE findings ADD COLUMN endpoint_template TEXT NOT NULL DEFAULT '';
ALTER TABLE findings ADD COLUMN run_id            TEXT NOT NULL DEFAULT '';
ALTER TABLE findings ADD COLUMN poc_json          TEXT;
ALTER TABLE findings ADD COLUMN composed_of_json  TEXT NOT NULL DEFAULT '[]';