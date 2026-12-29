-- Leads whose score changed and whose `lead.updated` webhook is still to be sent.
-- Scores change in bulk, so they are announced a batch at a time.
CREATE TABLE IF NOT EXISTS core.lead_score_changes (
    workspace_id UUID NOT NULL REFERENCES core.workspaces(id) ON DELETE CASCADE,
    record_id    UUID NOT NULL,
    changed_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, record_id)
);
