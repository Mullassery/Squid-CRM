-- Automation rules, lead scoring, web forms and channel connections.
--
-- Record changes reach rules through an outbox: the timeline triggers of
-- 0018_crm_workspace.sql call `core.emit_automation` in the transaction that
-- makes the change, so every write path counts and nothing is lost if the
-- server stops. `crm::automation` turns events into runs and carries them out.
--
-- Applied before 0018, whose trigger functions call into this file.
-- These tables hold ids and settings, never copies of records.

CREATE TABLE IF NOT EXISTS core.automation_rules (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    object_name  TEXT NOT NULL,
    trigger      JSONB NOT NULL,
    filter       JSONB,
    actions      JSONB NOT NULL,
    enabled      BOOLEAN NOT NULL DEFAULT true,
    -- Later rules are not tried for the same event once this one applies.
    stop_after   BOOLEAN NOT NULL DEFAULT false,
    position     INTEGER NOT NULL DEFAULT 0,
    next_run_at  TIMESTAMPTZ,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS automation_rules_object_idx
    ON core.automation_rules (workspace_id, object_name, position) WHERE enabled;
CREATE INDEX IF NOT EXISTS automation_rules_due_idx
    ON core.automation_rules (next_run_at) WHERE enabled AND next_run_at IS NOT NULL;

CREATE TABLE IF NOT EXISTS core.automation_events (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    object_name  TEXT NOT NULL,
    record_id    UUID NOT NULL,
    event        TEXT NOT NULL CHECK (event IN ('created', 'updated', 'activity')),
    -- Changed columns, or the kind of the logged activity.
    changed      TEXT[] NOT NULL DEFAULT '{}',
    -- Rules that led to this change, oldest first.
    chain        UUID[] NOT NULL DEFAULT '{}',
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS core.automation_runs (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    seq          BIGINT GENERATED ALWAYS AS IDENTITY,
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    rule_id      UUID NOT NULL REFERENCES core.automation_rules(id) ON DELETE CASCADE,
    object_name  TEXT NOT NULL,
    record_id    UUID NOT NULL,
    event        TEXT NOT NULL,
    chain        UUID[] NOT NULL DEFAULT '{}',
    state        TEXT NOT NULL DEFAULT 'pending'
                 CHECK (state IN ('pending', 'running', 'succeeded', 'failed', 'skipped')),
    -- What each finished action did. A retry goes on after the last of them.
    results      JSONB NOT NULL DEFAULT '[]'::jsonb,
    attempts     INTEGER NOT NULL DEFAULT 0,
    run_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_error   TEXT,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS automation_runs_due_idx
    ON core.automation_runs (run_at, seq) WHERE state IN ('pending', 'running');
CREATE INDEX IF NOT EXISTS automation_runs_rule_idx
    ON core.automation_runs (rule_id, record_id, created_at DESC);
CREATE INDEX IF NOT EXISTS automation_runs_workspace_idx
    ON core.automation_runs (workspace_id, seq DESC);

-- When an "assign" rule last gave each member a record, for taking turns.
CREATE TABLE IF NOT EXISTS core.automation_rotation (
    rule_id          UUID NOT NULL REFERENCES core.automation_rules(id) ON DELETE CASCADE,
    member_id        UUID NOT NULL REFERENCES core.workspace_members(id) ON DELETE CASCADE,
    last_assigned_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (rule_id, member_id)
);

CREATE TABLE IF NOT EXISTS core.lead_score_rules (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    points       INTEGER NOT NULL CHECK (points BETWEEN -100 AND 100),
    filter       JSONB NOT NULL,
    position     INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS lead_score_rules_workspace_idx
    ON core.lead_score_rules (workspace_id, position);

CREATE TABLE IF NOT EXISTS core.lead_forms (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id     UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    name             TEXT NOT NULL,
    title            TEXT NOT NULL,
    intro            TEXT,
    fields           JSONB NOT NULL,
    consent_text     TEXT,
    consent_required BOOLEAN NOT NULL DEFAULT false,
    consent_purposes TEXT[] NOT NULL DEFAULT '{}',
    privacy_url      TEXT,
    success_message  TEXT NOT NULL,
    lead_source      TEXT,
    enabled          BOOLEAN NOT NULL DEFAULT true,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS lead_forms_workspace_idx ON core.lead_forms (workspace_id);

-- Phone and messaging providers that report calls and messages here.
CREATE TABLE IF NOT EXISTS core.channel_connections (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id    UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    kind            TEXT NOT NULL CHECK (kind IN ('CALL', 'MESSAGE')),
    mapping         JSONB NOT NULL,
    create_leads    BOOLEAN NOT NULL DEFAULT false,
    token_hash      TEXT NOT NULL,
    enabled         BOOLEAN NOT NULL DEFAULT true,
    received        BIGINT NOT NULL DEFAULT 0,
    unmatched       BIGINT NOT NULL DEFAULT 0,
    last_event_at   TIMESTAMPTZ,
    last_error      TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS channel_connections_workspace_idx
    ON core.channel_connections (workspace_id);

-- Queue an event if a rule, or lead scoring, could use it.
CREATE OR REPLACE FUNCTION core.emit_automation(
    p_schema text, p_object text, p_id uuid, p_event text, p_changed text[]) RETURNS void
LANGUAGE plpgsql AS $fn$
DECLARE
    v_workspace uuid := replace(p_schema, 'workspace_', '')::uuid;
BEGIN
    INSERT INTO core.automation_events (workspace_id, object_name, record_id, event, changed, chain)
    SELECT v_workspace, p_object, p_id, p_event, p_changed,
           COALESCE(NULLIF(current_setting('squid.automation', true), '')::uuid[], '{}')
     WHERE EXISTS (SELECT 1 FROM core.automation_rules r
                    WHERE r.workspace_id = v_workspace AND r.object_name = p_object AND r.enabled)
        OR (p_object = 'lead'
            AND EXISTS (SELECT 1 FROM core.lead_score_rules s WHERE s.workspace_id = v_workspace));
END
$fn$;

-- A logged call, meeting, email or message, on each record it is about. Only
-- when it is logged: merging and converting records relink old entries.
CREATE OR REPLACE FUNCTION core.on_activity_target() RETURNS trigger
LANGUAGE plpgsql AS $fn$
DECLARE
    v_kind text;
BEGIN
    EXECUTE format('SELECT kind FROM %I."crm$activity" WHERE id = $1 AND created_at = now()', TG_TABLE_SCHEMA)
        INTO v_kind USING NEW.activity_id;
    IF v_kind IN ('CALL', 'MEETING', 'EMAIL', 'MESSAGE', 'EVENT') THEN
        PERFORM core.emit_automation(TG_TABLE_SCHEMA, NEW.object_name, NEW.record_id, 'activity', ARRAY[v_kind]);
    END IF;
    RETURN NEW;
END
$fn$;

-- The first time somebody contacted a lead: a call, meeting, email or message
-- that did not come from the lead. A call nobody answered, where the sender
-- says so, is not contact.
CREATE OR REPLACE FUNCTION core.on_lead_contacted() RETURNS trigger
LANGUAGE plpgsql AS $fn$
BEGIN
    EXECUTE format(
        'UPDATE %1$I.lead l SET first_response_at = LEAST(a.occurred_at, now())
           FROM %1$I."crm$activity" a
          WHERE a.id = $1 AND l.id = $2 AND l.first_response_at IS NULL
            AND a.kind IN (''CALL'', ''MEETING'', ''EMAIL'', ''MESSAGE'')
            AND a.properties->>''answered'' IS DISTINCT FROM ''false''
            AND a.properties->>''direction'' IS DISTINCT FROM ''inbound''', TG_TABLE_SCHEMA)
        USING NEW.activity_id, NEW.record_id;
    RETURN NEW;
END
$fn$;

-- Moving a lead on from NEW counts as a response too.
CREATE OR REPLACE FUNCTION core.on_lead_status() RETURNS trigger
LANGUAGE plpgsql AS $fn$
BEGIN
    IF OLD.status = 'NEW' AND NEW.status <> 'NEW' AND NEW.first_response_at IS NULL THEN
        NEW.first_response_at := now();
    END IF;
    RETURN NEW;
END
$fn$;
