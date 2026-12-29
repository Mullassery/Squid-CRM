-- Lead score, response deadline and web form submissions. Applied only where
-- `lead` is the built-in table of 0010_lead.sql.

ALTER TABLE {{schema}}.lead
    -- 0 to 100, NULL without scoring rules. `score_reasons` says what counted.
    ADD COLUMN IF NOT EXISTS score INTEGER,
    ADD COLUMN IF NOT EXISTS score_reasons JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN IF NOT EXISTS assigned_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS respond_by TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS first_response_at TIMESTAMPTZ,
    -- Set when the deadline passed; a new deadline clears it, the count stays.
    ADD COLUMN IF NOT EXISTS response_missed_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS response_misses INTEGER NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS "crm$lead_respond_idx" ON {{schema}}.lead (respond_by)
    WHERE first_response_at IS NULL AND response_missed_at IS NULL;
CREATE INDEX IF NOT EXISTS "crm$lead_owner_idx" ON {{schema}}.lead (owner_id);

CREATE OR REPLACE TRIGGER "crm$first_response" BEFORE UPDATE OF status ON {{schema}}.lead
    FOR EACH ROW EXECUTE FUNCTION core.on_lead_status();
CREATE OR REPLACE TRIGGER "crm$first_response" AFTER INSERT ON {{schema}}."crm$activity_target"
    FOR EACH ROW WHEN (NEW.is_subject AND NEW.object_name = 'lead')
    EXECUTE FUNCTION core.on_lead_contacted();

-- What a visitor agreed to when they sent a form. Goes with the lead.
CREATE TABLE IF NOT EXISTS {{schema}}."crm$form_submission" (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    form_id      UUID NOT NULL,
    lead_id      UUID NOT NULL REFERENCES {{schema}}.lead(id) ON DELETE CASCADE,
    consent      BOOLEAN NOT NULL,
    -- The words and purposes at that time; the form may have changed since.
    consent_text TEXT,
    consent_purposes TEXT[] NOT NULL DEFAULT '{}',
    privacy_url  TEXT,
    page_url     TEXT,
    -- Hash of the one-time token the form was sent with.
    token_hash   TEXT NOT NULL UNIQUE,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS "crm$form_submission_lead_idx" ON {{schema}}."crm$form_submission" (lead_id);
CREATE INDEX IF NOT EXISTS "crm$form_submission_form_idx"
    ON {{schema}}."crm$form_submission" (form_id, created_at);
CREATE INDEX IF NOT EXISTS "crm$lead_phone_idx" ON {{schema}}.lead
    (right(regexp_replace(COALESCE(phone, ''), '[^0-9]', '', 'g'), 10));
