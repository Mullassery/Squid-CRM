-- Data-subject requests (PyDSR dsr-task.v1).
--
-- erased_subjects: hashes of erased people's emails and phone numbers.
-- create_person / update_person refuse any person carrying one, so an
-- erased person is not re-created by an import, an API client or a sync.
CREATE TABLE IF NOT EXISTS core.erased_subjects (
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    kind         TEXT NOT NULL,
    value_hash   TEXT NOT NULL,
    request_id   TEXT NOT NULL,
    erased_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, kind, value_hash)
);

-- Art. 18 restriction ('all') and Art. 21 objection ('direct_marketing').
-- Squid-CRM::Db::restricted_person_ids lists them for anything that activates people.
CREATE TABLE IF NOT EXISTS core.processing_restrictions (
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    person_id    UUID NOT NULL,
    scope        TEXT NOT NULL,
    request_id   TEXT NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, person_id, scope)
);

-- What was done for each task: ids and codes only, no personal data.
CREATE TABLE IF NOT EXISTS core.dsr_task_log (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    request_id   TEXT NOT NULL,
    task_id      TEXT NOT NULL,
    request_type TEXT NOT NULL,
    outcome      TEXT NOT NULL,
    detail       TEXT,
    people       INT NOT NULL DEFAULT 0,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
