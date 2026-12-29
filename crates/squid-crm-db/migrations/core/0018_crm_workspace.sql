-- CRM workspace: shared trigger functions behind the record timeline and
-- pipelines, saved-view definitions, per-member preferences and dismissed
-- duplicate pairs.
--
-- Timeline events are written by triggers so that every write path (REST,
-- GraphQL, CSV import, merge, bulk) is recorded, not only the web client.
-- The API sets `squid.actor` on the connection (see `squid_crm_db::actor`);
-- without it an event is attributed to SYSTEM.
--
-- Per-workspace tables are named `crm$...`: custom objects create tables named
-- after the object, and their names cannot contain `$`.

CREATE TABLE IF NOT EXISTS core.workspace_migrations (
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    version      INTEGER NOT NULL,
    applied_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, version)
);

-- Nested AND/OR filter, columns, sorting and grouping of a saved view.
-- `visibility = 'UNLISTED'` with a definition is a personal view, owned by the
-- member in `created_by_user_workspace_id`.
ALTER TABLE core.views ADD COLUMN IF NOT EXISTS definition JSONB;

CREATE TABLE IF NOT EXISTS core.member_preferences (
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    user_id      UUID NOT NULL REFERENCES core.users(id) ON DELETE CASCADE,
    key          TEXT NOT NULL,
    value        JSONB NOT NULL,
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id, key)
);

-- Pairs a user marked as "not duplicates". Ids only, lowest first.
CREATE TABLE IF NOT EXISTS core.duplicate_dismissals (
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    object_name  TEXT NOT NULL,
    record_a     UUID NOT NULL,
    record_b     UUID NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, object_name, record_a, record_b),
    CHECK (record_a < record_b)
);

CREATE OR REPLACE FUNCTION core.current_actor() RETURNS jsonb
LANGUAGE sql STABLE AS $fn$
    SELECT COALESCE(
        NULLIF(current_setting('squid.actor', true), '')::jsonb,
        '{"type":"SYSTEM","id":null,"name":"System"}'::jsonb)
$fn$;

CREATE OR REPLACE FUNCTION core.actor_source(actor jsonb) RETURNS text
LANGUAGE sql IMMUTABLE AS $fn$
    SELECT CASE actor->>'type' WHEN 'USER' THEN 'APP' WHEN 'API_KEY' THEN 'API'
                              WHEN 'AUTOMATION' THEN 'AUTOMATION' ELSE 'SYSTEM' END
$fn$;

-- Removes a deleted record from timelines and associations. Events that were
-- only about that record go with it; events shared with others stay.
CREATE OR REPLACE FUNCTION core.forget_record(p_schema text, p_object text, p_id uuid) RETURNS void
LANGUAGE plpgsql AS $fn$
BEGIN
    EXECUTE format(
        'DELETE FROM %1$I."crm$activity" a
          WHERE EXISTS (SELECT 1 FROM %1$I."crm$activity_target" t
                         WHERE t.activity_id = a.id AND t.object_name = $1 AND t.record_id = $2)
            AND NOT EXISTS (SELECT 1 FROM %1$I."crm$activity_target" o
                         WHERE o.activity_id = a.id
                           AND (o.object_name, o.record_id) IS DISTINCT FROM ($1, $2))',
        p_schema) USING p_object, p_id;
    EXECUTE format(
        'DELETE FROM %I."crm$activity_target" WHERE object_name = $1 AND record_id = $2',
        p_schema) USING p_object, p_id;
    EXECUTE format(
        'DELETE FROM %I."crm$association"
          WHERE (from_object = $1 AND from_id = $2) OR (to_object = $1 AND to_id = $2)',
        p_schema) USING p_object, p_id;
END
$fn$;

CREATE OR REPLACE FUNCTION core.log_record_activity() RETURNS trigger
LANGUAGE plpgsql AS $fn$
DECLARE
    v_new    jsonb;
    v_old    jsonb;
    v_diff   jsonb := '{}'::jsonb;
    v_actor  jsonb := core.current_actor();
    v_redact boolean := COALESCE(current_setting('squid.redact', true), '') = 'on';
    v_kinds  text[] := '{}';
    v_props  jsonb[] := '{}';
    v_from   text;
    v_to     text;
    v_to_kind text;
    v_id     uuid;
    v_key    text;
    v_changed text[] := '{}';
    i        integer;
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM core.forget_record(TG_TABLE_SCHEMA, TG_TABLE_NAME, OLD.id);
        RETURN OLD;
    END IF;

    v_new := to_jsonb(NEW);
    IF TG_OP = 'INSERT' THEN
        v_kinds := ARRAY['RECORD_CREATED'];
        v_props := ARRAY['{}'::jsonb];
    ELSE
        v_old := to_jsonb(OLD);
        IF OLD.deleted_at IS NULL AND NEW.deleted_at IS NOT NULL THEN
            v_kinds := array_append(v_kinds, 'RECORD_ARCHIVED');
            v_props := array_append(v_props, '{}'::jsonb);
        ELSIF OLD.deleted_at IS NOT NULL AND NEW.deleted_at IS NULL THEN
            v_kinds := array_append(v_kinds, 'RECORD_RESTORED');
            v_props := array_append(v_props, '{}'::jsonb);
        END IF;

        IF TG_TABLE_NAME = 'opportunity'
           AND v_new->'pipeline_stage_id' IS DISTINCT FROM v_old->'pipeline_stage_id' THEN
            EXECUTE format('SELECT name FROM %I."crm$pipeline_stage" WHERE id = $1', TG_TABLE_SCHEMA)
                INTO v_from USING (v_old->>'pipeline_stage_id')::uuid;
            EXECUTE format('SELECT name, kind FROM %I."crm$pipeline_stage" WHERE id = $1', TG_TABLE_SCHEMA)
                INTO v_to, v_to_kind USING (v_new->>'pipeline_stage_id')::uuid;
            v_kinds := array_append(v_kinds, 'STAGE_CHANGED');
            v_props := array_append(v_props, jsonb_build_object('from', v_from, 'to', v_to, 'toKind', v_to_kind));
        END IF;

        FOR v_key IN
            SELECT k FROM jsonb_object_keys(v_new) AS k
             WHERE k <> ALL (ARRAY['id','created_at','updated_at','deleted_at','created_by','updated_by',
                                   'search_vector','position','stage_entered_at','closed_at','converted_at',
                                   'converted_person_id','converted_company_id','converted_opportunity_id',
                                   'score','score_reasons','assigned_at','respond_by','first_response_at',
                                   'response_missed_at','response_misses'])
               AND NOT (TG_TABLE_NAME = 'opportunity'
                        AND k = ANY (ARRAY['stage','pipeline_id','pipeline_stage_id']))
             ORDER BY k
        LOOP
            IF v_new->v_key IS DISTINCT FROM v_old->v_key THEN
                v_diff := v_diff || jsonb_build_object(v_key,
                    CASE WHEN v_redact THEN '{}'::jsonb
                         ELSE jsonb_build_object('from', v_old->v_key, 'to', v_new->v_key) END);
            END IF;
        END LOOP;
        IF v_diff <> '{}'::jsonb THEN
            v_kinds := array_append(v_kinds, 'RECORD_UPDATED');
            v_props := array_append(v_props, jsonb_build_object('changes', v_diff));
        END IF;

        -- Rules may also wait for what the timeline leaves out, like a score.
        SELECT COALESCE(array_agg(k ORDER BY k), '{}') INTO v_changed
          FROM jsonb_object_keys(v_new) AS k
         WHERE k <> ALL (ARRAY['created_at','updated_at','created_by','updated_by','search_vector',
                               'position','stage_entered_at'])
           AND v_new->k IS DISTINCT FROM v_old->k;
    END IF;

    IF NEW.deleted_at IS NULL THEN
        IF TG_OP = 'INSERT' THEN
            PERFORM core.emit_automation(TG_TABLE_SCHEMA, TG_TABLE_NAME, NEW.id, 'created', '{}');
        ELSIF OLD.deleted_at IS NULL AND v_changed <> '{}' THEN
            PERFORM core.emit_automation(TG_TABLE_SCHEMA, TG_TABLE_NAME, NEW.id, 'updated', v_changed);
        END IF;
    END IF;

    FOR i IN 1 .. COALESCE(array_length(v_kinds, 1), 0) LOOP
        EXECUTE format(
            'INSERT INTO %I."crm$activity" (kind, occurred_at, source, actor, properties)
             VALUES ($1, clock_timestamp(), $2, $3, $4) RETURNING id', TG_TABLE_SCHEMA)
            INTO v_id USING v_kinds[i], core.actor_source(v_actor), v_actor, v_props[i];
        EXECUTE format(
            'INSERT INTO %I."crm$activity_target" (activity_id, object_name, record_id, is_subject)
             VALUES ($1, $2, $3, true)', TG_TABLE_SCHEMA)
            USING v_id, TG_TABLE_NAME::text, NEW.id;
        -- Deals also show on the timeline of their company and contact.
        IF TG_TABLE_NAME = 'opportunity' AND v_kinds[i] IN ('RECORD_CREATED', 'STAGE_CHANGED') THEN
            EXECUTE format(
                'INSERT INTO %I."crm$activity_target" (activity_id, object_name, record_id)
                 SELECT $1, o, r FROM (VALUES (''company'', $2), (''person'', $3)) AS t(o, r)
                  WHERE r IS NOT NULL ON CONFLICT DO NOTHING', TG_TABLE_SCHEMA)
                USING v_id, (v_new->>'company_id')::uuid, (v_new->>'point_of_contact_id')::uuid;
        END IF;
    END LOOP;
    RETURN NEW;
END
$fn$;

-- Tasks are timeline items themselves; only completion is logged as an event,
-- on the task and on every record it is linked to.
CREATE OR REPLACE FUNCTION core.log_task_activity() RETURNS trigger
LANGUAGE plpgsql AS $fn$
DECLARE
    v_actor jsonb := core.current_actor();
    v_id    uuid;
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM core.forget_record(TG_TABLE_SCHEMA, 'task', OLD.id);
        RETURN OLD;
    END IF;
    IF NEW.status IS NOT DISTINCT FROM OLD.status
       OR ('DONE' IS DISTINCT FROM NEW.status AND 'DONE' IS DISTINCT FROM OLD.status) THEN
        RETURN NEW;
    END IF;
    EXECUTE format(
        'INSERT INTO %I."crm$activity" (kind, occurred_at, source, actor, properties)
         VALUES ($1, clock_timestamp(), $2, $3, jsonb_build_object(''taskId'', $4)) RETURNING id',
        TG_TABLE_SCHEMA)
        INTO v_id
        USING CASE WHEN NEW.status = 'DONE' THEN 'TASK_COMPLETED' ELSE 'TASK_REOPENED' END,
              core.actor_source(v_actor), v_actor, NEW.id;
    EXECUTE format(
        'INSERT INTO %1$I."crm$activity_target" (activity_id, object_name, record_id, is_subject)
         VALUES ($1, ''task'', $2, true)', TG_TABLE_SCHEMA) USING v_id, NEW.id;
    EXECUTE format(
        'INSERT INTO %1$I."crm$activity_target" (activity_id, object_name, record_id)
         SELECT $1, o, r FROM %1$I.task_target t
          CROSS JOIN LATERAL (VALUES (''company'', t.target_company_id), (''person'', t.target_person_id),
                                     (''opportunity'', t.target_opportunity_id)) AS v(o, r)
          WHERE t.task_id = $2 AND t.deleted_at IS NULL AND r IS NOT NULL
         ON CONFLICT DO NOTHING', TG_TABLE_SCHEMA) USING v_id, NEW.id;
    RETURN NEW;
END
$fn$;

-- Keeps the API's `stage` enum and the configurable pipeline stage in step,
-- whichever of the two a client writes.
CREATE OR REPLACE FUNCTION core.sync_opportunity_stage() RETURNS trigger
LANGUAGE plpgsql AS $fn$
DECLARE
    v_stage  record;
    v_pick   uuid;
    v_changed boolean;
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF NEW.pipeline_stage_id IS NULL THEN
            IF NEW.pipeline_id IS NULL THEN
                EXECUTE format('SELECT id FROM %I."crm$pipeline" WHERE is_default LIMIT 1', TG_TABLE_SCHEMA)
                    INTO NEW.pipeline_id;
            END IF;
            EXECUTE format(
                'SELECT id FROM %I."crm$pipeline_stage" WHERE pipeline_id = $1
                  ORDER BY (legacy_stage = $2) DESC NULLS LAST, position LIMIT 1', TG_TABLE_SCHEMA)
                INTO NEW.pipeline_stage_id USING NEW.pipeline_id, NEW.stage;
        END IF;
        v_changed := true;
    ELSE
        IF NEW.pipeline_stage_id IS NOT DISTINCT FROM OLD.pipeline_stage_id THEN
            IF NEW.pipeline_id IS DISTINCT FROM OLD.pipeline_id THEN
                EXECUTE format(
                    'SELECT id FROM %I."crm$pipeline_stage" WHERE pipeline_id = $1
                      ORDER BY (legacy_stage = $2) DESC NULLS LAST, position LIMIT 1', TG_TABLE_SCHEMA)
                    INTO NEW.pipeline_stage_id USING NEW.pipeline_id, NEW.stage;
            ELSIF NEW.stage IS DISTINCT FROM OLD.stage THEN
                EXECUTE format(
                    'SELECT id FROM %I."crm$pipeline_stage" WHERE pipeline_id = $1 AND legacy_stage = $2
                      ORDER BY position LIMIT 1', TG_TABLE_SCHEMA)
                    INTO v_pick USING NEW.pipeline_id, NEW.stage;
                NEW.pipeline_stage_id := COALESCE(v_pick, NEW.pipeline_stage_id);
            END IF;
        END IF;
        v_changed := NEW.pipeline_stage_id IS DISTINCT FROM OLD.pipeline_stage_id;
    END IF;

    IF v_changed AND NEW.pipeline_stage_id IS NOT NULL THEN
        EXECUTE format(
            'SELECT pipeline_id, legacy_stage, kind FROM %I."crm$pipeline_stage" WHERE id = $1', TG_TABLE_SCHEMA)
            INTO v_stage USING NEW.pipeline_stage_id;
        NEW.pipeline_id := v_stage.pipeline_id;
        -- CUSTOMER means "won" to API and webhook consumers (PyOutreach counts
        -- revenue from it), so only a WON stage may carry it.
        NEW.stage := CASE
            WHEN v_stage.kind = 'WON' THEN 'CUSTOMER'
            WHEN v_stage.legacy_stage IS NOT NULL THEN v_stage.legacy_stage
            WHEN NEW.stage = 'CUSTOMER' THEN 'PROPOSAL'
            ELSE NEW.stage END;
        NEW.stage_entered_at := now();
        NEW.closed_at := CASE WHEN v_stage.kind IN ('WON', 'LOST') THEN now() END;
    END IF;
    RETURN NEW;
END
$fn$;

CREATE OR REPLACE FUNCTION core.log_opportunity_stage() RETURNS trigger
LANGUAGE plpgsql AS $fn$
DECLARE
    v_from uuid;
    v_since timestamptz;
BEGIN
    IF TG_OP = 'UPDATE' THEN
        IF NEW.pipeline_stage_id IS NOT DISTINCT FROM OLD.pipeline_stage_id THEN
            RETURN NEW;
        END IF;
        v_from := OLD.pipeline_stage_id;
        v_since := OLD.stage_entered_at;
    END IF;
    IF NEW.pipeline_stage_id IS NULL THEN
        RETURN NEW;
    END IF;
    EXECUTE format(
        'INSERT INTO %1$I."crm$stage_history"
            (opportunity_id, pipeline_id, from_stage_id, to_stage_id, from_name, to_name, amount,
             seconds_in_previous, actor)
         VALUES ($1, $2, $3, $4,
                 (SELECT name FROM %1$I."crm$pipeline_stage" WHERE id = $3),
                 (SELECT name FROM %1$I."crm$pipeline_stage" WHERE id = $4),
                 $5, $6, $7)', TG_TABLE_SCHEMA)
        USING NEW.id, NEW.pipeline_id, v_from, NEW.pipeline_stage_id, NEW.amount,
              EXTRACT(EPOCH FROM now() - v_since)::bigint, core.current_actor();
    RETURN NEW;
END
$fn$;

-- Records written from a user session carry that member in `created_by` /
-- `updated_by`. API-key and system writes keep the values the API supplies.
CREATE OR REPLACE FUNCTION core.stamp_actor() RETURNS trigger
LANGUAGE plpgsql AS $fn$
DECLARE
    v_actor jsonb := core.current_actor();
    v_stamp jsonb;
BEGIN
    IF v_actor->>'type' = 'AUTOMATION' THEN
        v_stamp := jsonb_build_object('source', 'WORKFLOW', 'workspaceMemberId', NULL,
                                      'name', v_actor->>'name', 'context', '{}'::jsonb);
        IF TG_OP = 'INSERT' THEN
            NEW.created_by := v_stamp;
        END IF;
        NEW.updated_by := v_stamp;
        RETURN NEW;
    END IF;
    IF v_actor->>'type' <> 'USER' THEN
        RETURN NEW;
    END IF;
    -- Moving one card renumbers the others; that is not an edit of them.
    IF TG_OP = 'UPDATE' AND to_jsonb(NEW) - 'position' = to_jsonb(OLD) - 'position' THEN
        RETURN NEW;
    END IF;
    SELECT jsonb_build_object('source', 'MANUAL', 'workspaceMemberId', m.id, 'name', u.email,
                              'context', '{}'::jsonb)
      INTO v_stamp
      FROM core.workspace_members m JOIN core.users u ON u.id = m.user_id
     WHERE m.user_id = (v_actor->>'id')::uuid
       AND TG_TABLE_SCHEMA = 'workspace_' || replace(m.workspace_id::text, '-', '');
    IF v_stamp IS NOT NULL THEN
        IF TG_OP = 'INSERT' THEN
            NEW.created_by := v_stamp;
        END IF;
        NEW.updated_by := v_stamp;
    END IF;
    RETURN NEW;
END
$fn$;
