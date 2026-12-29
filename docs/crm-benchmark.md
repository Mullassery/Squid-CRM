# Benchmark against a commercial AI-led CRM

Squid-CRM was compared with a closed-source, hosted sales CRM that sells itself
on AI agents and fast lead handling. The product is not named here. Its side
comes from its public website, integration list and reviews in December 2026,
not from using it; Squid-CRM's side comes from the code. This compares features.
It measures no speed, and says nothing on how well the other product works.

**Yes**: works and is tested here. **Part**: a smaller version. **No**: not here.

## Capturing and handling leads

| Capability | Commercial CRM | Squid-CRM before | Squid-CRM now |
| --- | --- | --- | --- |
| Web forms that create leads | Yes | No | **Yes**, with consent wording kept per answer |
| Leads from calls and messages | Yes, by named integrations | No | **Part**: any provider that sends a webhook; presets for Twilio only |
| Leads from ad platforms | Yes | No | **No**: through the API or PyReverseETL |
| Assignment as leads arrive | Yes | No | **Yes**: in turn, or to whoever has least |
| Deadline for the first answer, and reassignment | Yes | No | **Yes** |
| Lead scoring | Yes, by AI | No | **Yes**, by rules, with the reasons shown |

## Process and automation

| Capability | Commercial CRM | Squid-CRM before | Squid-CRM now |
| --- | --- | --- | --- |
| Rules on record events and schedules | Yes | No | **Yes**, with run history, retries and loop limits |
| Pipelines, required fields, forecast | Yes | Yes | Yes |
| Custom objects and fields | Yes | Yes | Yes |
| Approvals, allowed stage transitions | Yes | No | **No** |
| Role hierarchy, records hidden by owner | Yes | No | **No** |

## Conversations and AI

| Capability | Commercial CRM | Squid-CRM before | Squid-CRM now |
| --- | --- | --- | --- |
| Calls and messages on the timeline | Yes | Messages; calls by hand | **Yes**: messages from PyOutreach, calls from Voxora-Studio (after 0.7.0), others by webhook |
| Summary of a record and next step | Yes | No | **Yes**, off unless configured; your provider or your own model |
| Lists from plain words | Yes | No | **Yes**, as a filter you can check and change |
| Agents that write to customers or change records alone | Yes | No | **No**: suggestions only |
| Voice agents | Yes | Voxora-Studio | Voxora-Studio; tested in simulation, not on real calls |
| WhatsApp, SMS and email campaigns | Yes | PyOutreach | PyOutreach |
| Connected mailbox and calendar | Yes | No | **No** |

## Reach

| Capability | Commercial CRM | Squid-CRM before | Squid-CRM now |
| --- | --- | --- | --- |
| Mobile | Native iOS and Android | Phone layout | **Part**: installable web app; needs a connection |
| Field sales: routes, territories, location | Yes | No | **No** |
| Access for outside AI assistants (MCP) | Yes | No | **No** |
| Ready-made integrations | About 100 | Webhooks, API | Webhooks, API |

## Where Squid-CRM is stronger

- Runs on your own server, with open source code.
- Finds, corrects, restricts, exports and erases a person's data on request, and
  keeps erased people out of imports, forms and restored backups.
- Retention by policy; restricted people are left out of scores, rules, exports
  and AI.
- Signed webhooks with a delivery log and replay.
- Duplicate detection and merging, and checks on data quality.

## What was left out, and why

| Not built | Reason |
| --- | --- |
| Sending messages and cadences | PyOutreach's job; two senders would break its frequency caps and consent checks |
| Voice agents and transcription | Voxora-Studio's job |
| Location tracking of staff | Heavily regulated in many countries; build it only for a real need |
| Records hidden by owner, approvals, mailboxes | Wanted, and large. Planned in [`ROADMAP.md`](./ROADMAP.md) |
