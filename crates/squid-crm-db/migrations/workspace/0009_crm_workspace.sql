-- Record timeline, associations, configurable pipelines and the extra CRM
-- properties used by the web client. Applied when a workspace is created and,
-- for existing workspaces, by `Db::migrate_workspaces` at server start.

CREATE TABLE IF NOT EXISTS {{schema}}."crm$activity" (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    kind        TEXT NOT NULL,
    title       TEXT,
    body        TEXT,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ends_at     TIMESTAMPTZ,
    source      TEXT NOT NULL,
    external_id TEXT,
    actor       JSONB NOT NULL,
    properties  JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at  TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS "crm$activity_occurred_idx" ON {{schema}}."crm$activity" (occurred_at DESC, id DESC);
CREATE UNIQUE INDEX IF NOT EXISTS "crm$activity_external_key"
    ON {{schema}}."crm$activity" (source, external_id) WHERE external_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS {{schema}}."crm$activity_target" (
    activity_id UUID NOT NULL REFERENCES {{schema}}."crm$activity"(id) ON DELETE CASCADE,
    object_name TEXT NOT NULL,
    record_id   UUID NOT NULL,
    -- The record the event happened to, as opposed to records it also shows on.
    is_subject  BOOLEAN NOT NULL DEFAULT false,
    PRIMARY KEY (activity_id, object_name, record_id)
);
CREATE INDEX IF NOT EXISTS "crm$activity_target_record_idx"
    ON {{schema}}."crm$activity_target" (object_name, record_id);

CREATE TABLE IF NOT EXISTS {{schema}}."crm$association" (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    from_object TEXT NOT NULL,
    from_id     UUID NOT NULL,
    to_object   TEXT NOT NULL,
    to_id       UUID NOT NULL,
    label       TEXT NOT NULL DEFAULT '',
    actor       JSONB NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK ((from_object, from_id) IS DISTINCT FROM (to_object, to_id))
);
CREATE UNIQUE INDEX IF NOT EXISTS "crm$association_key"
    ON {{schema}}."crm$association" (from_object, from_id, to_object, to_id, label);
CREATE INDEX IF NOT EXISTS "crm$association_to_idx" ON {{schema}}."crm$association" (to_object, to_id);

-- Which person another system's customer id stands for, as that system says
-- (PyCustomerHub profile ids). Squid-CRM resolves no identities itself.
CREATE TABLE IF NOT EXISTS {{schema}}."crm$external_person" (
    system      TEXT NOT NULL,
    external_id TEXT NOT NULL,
    person_id   UUID NOT NULL REFERENCES {{schema}}.person(id) ON DELETE CASCADE,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (system, external_id)
);
CREATE INDEX IF NOT EXISTS "crm$external_person_idx" ON {{schema}}."crm$external_person" (person_id);
CREATE INDEX IF NOT EXISTS "crm$activity_customer_idx"
    ON {{schema}}."crm$activity" ((properties->>'customerId')) WHERE source = 'PYOUTREACH';

CREATE TABLE IF NOT EXISTS {{schema}}."crm$pipeline" (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name       TEXT NOT NULL,
    position   INTEGER NOT NULL DEFAULT 0,
    is_default BOOLEAN NOT NULL DEFAULT false,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS "crm$pipeline_default_key"
    ON {{schema}}."crm$pipeline" (is_default) WHERE is_default;

CREATE TABLE IF NOT EXISTS {{schema}}."crm$pipeline_stage" (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    pipeline_id     UUID NOT NULL REFERENCES {{schema}}."crm$pipeline"(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    position        INTEGER NOT NULL DEFAULT 0,
    probability     INTEGER NOT NULL DEFAULT 0 CHECK (probability BETWEEN 0 AND 100),
    kind            TEXT NOT NULL DEFAULT 'OPEN' CHECK (kind IN ('OPEN', 'WON', 'LOST')),
    -- Value written to the API's `opportunity.stage`; NULL leaves it unchanged.
    legacy_stage    TEXT CHECK (legacy_stage IN ('NEW', 'SCREENING', 'MEETING', 'PROPOSAL', 'CUSTOMER')),
    required_fields TEXT[] NOT NULL DEFAULT '{}',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK ((kind = 'WON') = (legacy_stage IS NOT DISTINCT FROM 'CUSTOMER'))
);
CREATE INDEX IF NOT EXISTS "crm$pipeline_stage_pipeline_idx"
    ON {{schema}}."crm$pipeline_stage" (pipeline_id, position);

WITH seeded AS (
    INSERT INTO {{schema}}."crm$pipeline" (name, is_default)
    SELECT 'Sales pipeline', true
     WHERE NOT EXISTS (SELECT 1 FROM {{schema}}."crm$pipeline")
    RETURNING id
)
INSERT INTO {{schema}}."crm$pipeline_stage" (pipeline_id, name, position, probability, kind, legacy_stage)
SELECT seeded.id, s.* FROM seeded, (VALUES
    ('New',       0, 10,  'OPEN', 'NEW'),
    ('Screening', 1, 20,  'OPEN', 'SCREENING'),
    ('Meeting',   2, 40,  'OPEN', 'MEETING'),
    ('Proposal',  3, 70,  'OPEN', 'PROPOSAL'),
    ('Won',       4, 100, 'WON',  'CUSTOMER'),
    ('Lost',      5, 0,   'LOST', NULL)
) AS s(name, position, probability, kind, legacy_stage);

ALTER TABLE {{schema}}.opportunity
    ADD COLUMN IF NOT EXISTS pipeline_id UUID REFERENCES {{schema}}."crm$pipeline"(id),
    ADD COLUMN IF NOT EXISTS pipeline_stage_id UUID REFERENCES {{schema}}."crm$pipeline_stage"(id),
    ADD COLUMN IF NOT EXISTS stage_entered_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS closed_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS lost_reason TEXT;
CREATE INDEX IF NOT EXISTS "crm$opportunity_stage_idx"
    ON {{schema}}.opportunity (pipeline_stage_id, position) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS "crm$opportunity_contact_idx" ON {{schema}}.opportunity (point_of_contact_id);

ALTER TABLE {{schema}}.person
    ADD COLUMN IF NOT EXISTS lead_source TEXT,
    ADD COLUMN IF NOT EXISTS lifecycle_stage TEXT;
CREATE INDEX IF NOT EXISTS "crm$person_company_idx" ON {{schema}}.person (company_id);
ALTER TABLE {{schema}}.company ADD COLUMN IF NOT EXISTS industry TEXT;
ALTER TABLE {{schema}}.task ADD COLUMN IF NOT EXISTS priority TEXT;

CREATE TABLE IF NOT EXISTS {{schema}}."crm$stage_history" (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    opportunity_id      UUID NOT NULL REFERENCES {{schema}}.opportunity(id) ON DELETE CASCADE,
    pipeline_id         UUID NOT NULL,
    from_stage_id       UUID,
    to_stage_id         UUID NOT NULL,
    from_name           TEXT,
    to_name             TEXT,
    amount              JSONB,
    seconds_in_previous BIGINT,
    actor               JSONB NOT NULL,
    changed_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS "crm$stage_history_opportunity_idx"
    ON {{schema}}."crm$stage_history" (opportunity_id, changed_at);

-- Opportunities from before pipelines: place them by their `stage`. When they
-- entered it is unknown, so `stage_entered_at` and `closed_at` stay NULL.
UPDATE {{schema}}.opportunity o
   SET pipeline_id = s.pipeline_id, pipeline_stage_id = s.id
  FROM {{schema}}."crm$pipeline_stage" s
  JOIN {{schema}}."crm$pipeline" p ON p.id = s.pipeline_id AND p.is_default
 WHERE o.pipeline_stage_id IS NULL AND s.legacy_stage = o.stage;

CREATE OR REPLACE TRIGGER "crm$stage_sync" BEFORE INSERT OR UPDATE ON {{schema}}.opportunity
    FOR EACH ROW EXECUTE FUNCTION core.sync_opportunity_stage();
CREATE OR REPLACE TRIGGER "crm$stage_log" AFTER INSERT OR UPDATE ON {{schema}}.opportunity
    FOR EACH ROW EXECUTE FUNCTION core.log_opportunity_stage();
CREATE OR REPLACE TRIGGER "crm$activity_log" AFTER INSERT OR UPDATE OR DELETE ON {{schema}}.person
    FOR EACH ROW EXECUTE FUNCTION core.log_record_activity();
CREATE OR REPLACE TRIGGER "crm$activity_log" AFTER INSERT OR UPDATE OR DELETE ON {{schema}}.company
    FOR EACH ROW EXECUTE FUNCTION core.log_record_activity();
CREATE OR REPLACE TRIGGER "crm$activity_log" AFTER INSERT OR UPDATE OR DELETE ON {{schema}}.opportunity
    FOR EACH ROW EXECUTE FUNCTION core.log_record_activity();
CREATE OR REPLACE TRIGGER "crm$activity_log" AFTER UPDATE OR DELETE ON {{schema}}.task
    FOR EACH ROW EXECUTE FUNCTION core.log_task_activity();

CREATE OR REPLACE TRIGGER "crm$stamp_actor" BEFORE INSERT OR UPDATE ON {{schema}}.person
    FOR EACH ROW EXECUTE FUNCTION core.stamp_actor();
CREATE OR REPLACE TRIGGER "crm$stamp_actor" BEFORE INSERT OR UPDATE ON {{schema}}.company
    FOR EACH ROW EXECUTE FUNCTION core.stamp_actor();
CREATE OR REPLACE TRIGGER "crm$stamp_actor" BEFORE INSERT OR UPDATE ON {{schema}}.opportunity
    FOR EACH ROW EXECUTE FUNCTION core.stamp_actor();
CREATE OR REPLACE TRIGGER "crm$stamp_actor" BEFORE INSERT OR UPDATE ON {{schema}}.task
    FOR EACH ROW EXECUTE FUNCTION core.stamp_actor();
CREATE OR REPLACE TRIGGER "crm$stamp_actor" BEFORE INSERT OR UPDATE ON {{schema}}.note
    FOR EACH ROW EXECUTE FUNCTION core.stamp_actor();

-- Custom objects created before this migration.
DO $do$
DECLARE
    v_table text;
BEGIN
    FOR v_table IN
        SELECT o.name_singular FROM core.object_metadata o
          JOIN information_schema.tables t
            ON t.table_schema = '{{schema}}' AND t.table_name = o.name_singular
         WHERE NOT o.is_system
           AND '{{schema}}' = 'workspace_' || replace(o.workspace_id::text, '-', '')
    LOOP
        EXECUTE format(
            'CREATE OR REPLACE TRIGGER "crm$activity_log" AFTER INSERT OR UPDATE OR DELETE ON %I.%I
                 FOR EACH ROW EXECUTE FUNCTION core.log_record_activity()', '{{schema}}', v_table);
    END LOOP;
END
$do$;
