-- The default order of the company list, so that a page reads only its rows.
CREATE INDEX IF NOT EXISTS "crm$company_list_idx"
    ON {{schema}}.company (name, created_at, id) WHERE deleted_at IS NULL;
