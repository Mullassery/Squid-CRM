-- Leads: enquiries that are not qualified yet, kept apart from people.
-- Converting one creates or links a person, a company and optionally an
-- opportunity; the lead stays, marked CONVERTED, as the record of where they
-- came from. Not applied to a workspace that already has a custom object named
-- `lead` (see `Db::apply_workspace_crm`).

CREATE TABLE {{schema}}.lead (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at      TIMESTAMPTZ,
    name_first      TEXT NOT NULL DEFAULT '',
    name_last       TEXT NOT NULL DEFAULT '',
    primary_email   TEXT NOT NULL DEFAULT '',
    phone           TEXT,
    job_title       TEXT,
    company_name    TEXT,
    website         TEXT,
    industry        TEXT,
    country         TEXT,
    lead_source     TEXT,
    status          TEXT NOT NULL DEFAULT 'NEW'
                    CHECK (status IN ('NEW', 'CONTACTED', 'QUALIFIED', 'UNQUALIFIED', 'CONVERTED')),
    description     TEXT,
    owner_id        UUID,
    converted_at             TIMESTAMPTZ,
    converted_person_id      UUID REFERENCES {{schema}}.person(id) ON DELETE SET NULL,
    converted_company_id     UUID REFERENCES {{schema}}.company(id) ON DELETE SET NULL,
    converted_opportunity_id UUID REFERENCES {{schema}}.opportunity(id) ON DELETE SET NULL,
    position        DOUBLE PRECISION NOT NULL DEFAULT 0,
    created_by      JSONB NOT NULL,
    updated_by      JSONB NOT NULL,
    search_vector   TEXT,
    CHECK ((status = 'CONVERTED') = (converted_at IS NOT NULL))
);
CREATE INDEX "crm$lead_created_idx" ON {{schema}}.lead (created_at);
CREATE INDEX "crm$lead_email_idx" ON {{schema}}.lead (lower(primary_email));
CREATE INDEX "crm$lead_person_idx" ON {{schema}}.lead (converted_person_id);

CREATE TRIGGER "crm$activity_log" AFTER INSERT OR UPDATE OR DELETE ON {{schema}}.lead
    FOR EACH ROW EXECUTE FUNCTION core.log_record_activity();
CREATE TRIGGER "crm$stamp_actor" BEFORE INSERT OR UPDATE ON {{schema}}.lead
    FOR EACH ROW EXECUTE FUNCTION core.stamp_actor();
