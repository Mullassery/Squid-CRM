# Roadmap

What Squid-CRM is meant to cover, in the order it is planned. An area appears in
the navigation when it works, not before. Gaps in what exists are in
[`known-limitations.md`](./known-limitations.md).

## Done: the sales workspace

Leads with conversion; pipelines with configurable stages, probabilities and
required fields; board, stage history and weighted forecast; timelines; tasks
and calendar; list views with nested filters; import and export; reports; data
quality and merging; PyOutreach messages on contacts.

## Done: automation and lead handling

Rules on record events and schedules with run history, retries and loop limits;
assignment in turn or by load with response deadlines; web forms with consent
wording and spam protection; lead scores with visible reasons; calls and messages
reported by a provider; optional summaries and filters through a provider the
deployment chooses; an installable web client. What this needs in PyCustomerHub,
PyReverseETL, PyOutreach and Voxora-Studio is in [`downstream-plan.md`](./downstream-plan.md),
and how it compares in [`crm-benchmark.md`](./crm-benchmark.md).

## Next

| Phase | What | Notes |
| --- | --- | --- |
| 1. Downstream | Leads, scores and form consent in PyCustomerHub, PyReverseETL, PyOutreach and Voxora-Studio | [`downstream-plan.md`](./downstream-plan.md) |
| 2. Administration | Record-level and field-level permissions with teams, audit log, several workspaces per user, page layouts | Invitations are done |
| 3. Process | Approvals; allowed stage transitions, and checks beyond required fields; territories | |
| 4. Mail and calendar | Connected mailboxes and calendars (OAuth), sending from a record, meeting sync, templates | Today mail and meetings are logged by hand or arrive from PyOutreach |
| 5. Selling | Products, price books, quotes, sales orders; quotas and forecast categories | Invoicing and payment stay with accounting systems |
| 6. Service | Cases with queues and response targets | |
| 7. Assistance and mobile | Drafting text; use without a connection | Off unless configured |

## Stays elsewhere

| Area | Where |
| --- | --- |
| Journeys, cadences and campaign sending | PyOutreach. Squid-CRM rules act on CRM records only |
| Making calls, call campaigns and voice agents | Voxora-Studio; Squid-CRM shows the calls |
| Identity resolution, unified profiles and audience activation | PyCustomerHub, delivered by PyReverseETL |
| Consent decisions | The consent authority; Squid-CRM shows the state it is told |
| Influencer discovery and outreach | PyInfluencerIntel |

Projects exchange data through APIs, events and signed webhooks, never through
each other's databases.
