-- Audiences: named, persisted person filters backed by the SAME FilterExpr
-- AST the REST query engine compiles (see squid-crm-core::FilterExpr and
-- squid-crm-db::compile_filter). Membership is never stored; it is always
-- re-materialized through compile_filter so segments can never diverge from
-- the query engine. Exports are versioned snapshots (audience_version) for
-- offline/portable hand-off (e.g. Voxora campaign import).

CREATE TABLE IF NOT EXISTS core.audiences (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id   UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    description    TEXT,
    filter_expr    JSONB NOT NULL,
    -- bumped on every definition update; exports record the version they
    -- materialized so provenance can be matched in downstream systems.
    version        BIGINT NOT NULL DEFAULT 1,
    created_by     UUID,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at     TIMESTAMPTZ
);

CREATE UNIQUE INDEX IF NOT EXISTS audiences_workspace_name_key
    ON core.audiences (workspace_id, name)
    WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS audiences_workspace_idx
    ON core.audiences (workspace_id)
    WHERE deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS core.audience_exports (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    audience_id      UUID NOT NULL REFERENCES core.audiences(id) ON DELETE CASCADE,
    audience_version BIGINT NOT NULL,
    format           TEXT NOT NULL,
    row_count        INTEGER NOT NULL,
    content          TEXT NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- People left out because a data-subject request restricted their
-- processing (Art. 18) or they objected (Art. 21). A count only, no ids.
ALTER TABLE core.audience_exports
    ADD COLUMN IF NOT EXISTS restricted_excluded INTEGER NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS audience_exports_audience_idx
    ON core.audience_exports (audience_id);
