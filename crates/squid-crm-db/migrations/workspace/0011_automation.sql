-- Logged activities reach automation rules (see core/0020_automation.sql).

CREATE OR REPLACE TRIGGER "crm$automation" AFTER INSERT ON {{schema}}."crm$activity_target"
    FOR EACH ROW WHEN (NEW.is_subject) EXECUTE FUNCTION core.on_activity_target();

-- Finds who called or wrote by the last ten digits of their number.
CREATE INDEX IF NOT EXISTS "crm$person_phone_idx" ON {{schema}}.person
    (right(regexp_replace(COALESCE(phones->>'primaryPhoneNumber', ''), '[^0-9]', '', 'g'), 10));
