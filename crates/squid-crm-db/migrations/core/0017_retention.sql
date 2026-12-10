-- Retention plans applied (squid-crm-server retention). Counts only: no person
-- ids, emails or content.
CREATE TABLE IF NOT EXISTS core.retention_runs (
    id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    target        TEXT NOT NULL,
    action        TEXT NOT NULL,
    rule_id       TEXT,
    cutoff        TIMESTAMPTZ NOT NULL,
    rows_affected BIGINT NOT NULL,
    at            TIMESTAMPTZ NOT NULL DEFAULT now()
);
