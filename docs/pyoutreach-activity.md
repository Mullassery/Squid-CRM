# PyOutreach messages in Squid-CRM

PyOutreach owns journeys and sending. Squid-CRM shows what it sent and how
people reacted: on the contact's timeline, under **Emails & messages**, and as
fields to filter by (`emailsSent`, `emailsOpened`, `lastEmailedAt`,
`lastEngagedAt`, `unsubscribed`).

```
PyOutreach ──analytics_events──▶ PyReverseETL ──webhook──▶ Squid-CRM timeline
PyCustomerHub ──profile ↔ person──▶ PyReverseETL ──webhook──▶ Squid-CRM
```

No project reads another's database except PyReverseETL, whose job that is, and
it reads a view made for it. Squid-CRM sends nothing on to other systems when
these events arrive, so there is no loop.

## 1. The messages

In the PyOutreach database, a view with one row per message event. Replace the
tenant id and the role.

```sql
CREATE VIEW squid_crm_messages AS
SELECT e.event_id AS id, e.event_id, e.event_name,
       to_char(e.occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS occurred_at,
       e.customer_id, e.message_id::text AS message_id, e.channel,
       e.journey_id::text AS journey_id, j.name AS journey_name,
       e.properties->>'template' AS template, e.properties->>'url' AS url
  FROM analytics_events e
  LEFT JOIN journeys j ON j.tenant_id = e.tenant_id AND j.id = e.journey_id
 WHERE e.tenant_id = '<tenant id>' AND e.origin = 'pyoutreach'
   AND e.event_name LIKE 'message.%'
   AND e.customer_id IS NOT NULL AND e.message_id IS NOT NULL;
GRANT SELECT ON squid_crm_messages TO reader;
```

Create an API key in Squid-CRM (Settings → API keys) whose role may update
records, then:

```bash
pyreverseetl create-workflow outreach_messages "PyOutreach messages" postgres squid_crm_messages \
  --source-config '{"host": "db", "port": 5432, "database": "pyoutreach", "username": "reader", "password": "..."}'
pyreverseetl create-activation messages_to_crm outreach_messages webhook \
  --dest-config '{"url": "https://crm.example/rest/crm/ingest/pyoutreach/messages", "auth": {"type": "bearer", "token": "<API key>"}}'
pyreverseetl execute messages_to_crm --idempotency-store messages.db --dlq-store messages-dlq.db
```

Run `execute` on a schedule.

## 2. Which person a customer is

PyOutreach calls people by `customer_id`:

- **People come straight from Squid-CRM** (PyOutreach's Squid-CRM source): it is
  the person's id here. Nothing else to do.
- **People come through PyCustomerHub**: it is a Hub profile id. The Hub knows
  the person's id from Squid-CRM's own webhooks; this view hands it back. In the
  Hub database:

```sql
CREATE VIEW squid_crm_people AS
SELECT id::text AS id, id::text AS profile_id,
       mixins->'core/identity@1.0'->>'crm_id' AS crm_id
  FROM profiles
 WHERE tenant_id = '<tenant id>' AND mixins->'core/identity@1.0' ? 'crm_id';
GRANT SELECT ON squid_crm_people TO reader;
```

```bash
pyreverseetl create-workflow hub_people "Hub profiles of CRM people" postgres squid_crm_people \
  --source-config '{"host": "db", "port": 5432, "database": "pch", "username": "reader", "password": "..."}'
pyreverseetl create-activation people_to_crm hub_people webhook \
  --dest-config '{"url": "https://crm.example/rest/crm/ingest/pyoutreach/people", "auth": {"type": "bearer", "token": "<API key>"}}'
pyreverseetl execute people_to_crm --idempotency-store people.db --dlq-store people-dlq.db
```

## What Squid-CRM does with a row

Both addresses take one JSON object or an array of them, and answer with counts:
`applied`, `duplicates`, `unmatched`, `ignored`.

- One timeline entry per message. Its events may arrive in any order and more
  than once.
- A message for an unknown person is kept without one and linked as soon as the
  Hub's answer arrives.
- Events that are not `message.*` are ignored.
- `unsubscribed` is shown, not enforced: consent and suppression stay with the
  system that sends.
- Erasure and access requests cover these entries like the rest of a person's
  timeline.

Message bodies and subjects are not in PyOutreach's events; the timeline names
the template and journey.
