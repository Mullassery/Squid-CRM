# Roadmap

What Squid-CRM is meant to cover, in the order it is planned. An area appears in
the navigation when it works, not before. Gaps in what exists are in
[`known-limitations.md`](./known-limitations.md).

## Done: the sales workspace

Leads with conversion; pipelines with configurable stages, probabilities and
required fields; board, stage history and weighted forecast; timelines; tasks
and calendar; list views with nested filters; import and export; reports; data
quality and merging; PyOutreach messages on contacts.

## Next

| Phase | What | Notes |
| --- | --- | --- |
| 1. Automation | Workflow rules on record events and schedules: update a field, create a task, assign an owner, call a webhook. Run history, retries and limits against loops | Builds on the `core.jobs` queue |
| 2. Process | Approvals; allowed stage transitions, and checks beyond required fields; lead assignment rules (round robin, territory) with response deadlines | Assignment needs phase 1 |
| 3. Capture | Web forms with consent text and spam protection; lead scoring with visible reasons | Forms ask the consent authority, they do not become one |
| 4. Mail and calendar | Connected mailboxes and calendars (OAuth), sending from a record, meeting sync, templates | Today mail and meetings are logged by hand or arrive from PyOutreach |
| 5. Selling | Products, price books, quotes, sales orders; quotas and forecast categories | Invoicing and payment stay with accounting systems |
| 6. Administration | Invitations, several workspaces per user, field-level and record-level permissions, audit log, page layouts | Invitations come first |
| 7. Service | Cases with queues and response targets | |
| 8. Assistance and mobile | Summaries, drafting and search in natural language through a provider the deployment chooses; installable mobile client | Off unless configured |

## Stays elsewhere

| Area | Where |
| --- | --- |
| Journeys, cadences and campaign sending | PyOutreach. Squid-CRM rules act on CRM records only |
| Identity resolution, unified profiles and audience activation | PyCustomerHub, delivered by PyReverseETL |
| Consent decisions | The consent authority; Squid-CRM shows the state it is told |
| Influencer discovery and outreach | PyInfluencerIntel |

Projects exchange data through APIs, events and signed webhooks, never through
each other's databases.
