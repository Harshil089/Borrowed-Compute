-- Harbor spine: the job queue and the findings ledger. SQLite flavour; the postgres
-- directory carries the equivalent with BIGINT/JSONB where it matters.

CREATE TABLE IF NOT EXISTS jobs (
    id            TEXT PRIMARY KEY,
    kind          TEXT NOT NULL,
    category      TEXT NOT NULL,
    asset_scheme  TEXT NOT NULL,
    asset_host    TEXT NOT NULL,
    asset_port    INTEGER NOT NULL,
    asset_fp      TEXT NOT NULL,
    params_hex    TEXT NOT NULL,
    oracle_json   TEXT NOT NULL,
    budget_reqs   INTEGER NOT NULL,
    budget_bytes  INTEGER NOT NULL,
    budget_wall_ms INTEGER NOT NULL,
    blast         TEXT NOT NULL,
    era_from      INTEGER NOT NULL,
    era_to        INTEGER NOT NULL,
    attempts      INTEGER NOT NULL DEFAULT 0,
    dedupe_key    TEXT NOT NULL UNIQUE,
    parent        TEXT,
    status        TEXT NOT NULL DEFAULT 'queued',
    result        TEXT
);

CREATE INDEX IF NOT EXISTS idx_jobs_status ON jobs (status);
CREATE INDEX IF NOT EXISTS idx_jobs_dedupe ON jobs (dedupe_key);

CREATE TABLE IF NOT EXISTS findings (
    id              TEXT PRIMARY KEY,
    category        TEXT NOT NULL,
    asset_fp        TEXT NOT NULL,
    confirmations   TEXT NOT NULL,
    baseline        TEXT NOT NULL,
    control         TEXT NOT NULL,
    created_at      TEXT NOT NULL
);
