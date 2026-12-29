# CRM workspace API

The routes under `/rest/crm` serve the web client's lists, boards, timelines and
reports. They take the same credentials as the rest of `/rest` (session cookie
or API key), stay within the caller's workspace and check the same role
capabilities. `/rest/{object}` and `/graphql` are unchanged.

`{object}` is `person`, `company`, `opportunity`, `lead`, `task`, `note` or the
singular name of a custom object. Keys are camelCase. Errors use the envelope in
[`api.md`](./api.md#error-handling).

## Records

| Route | |
| --- | --- |
| `GET config` | `{leads, memberId, assist, can}`: what the caller may do, and which AI provider is set up |
| `GET fields/{object}` | Every field with its kind, options and whether it can be edited. Drives lists, filters, forms and CSV |
| `POST records/{object}` | Create from `{key: value}` |
| `GET, PATCH records/{object}/{id}` | Read (with labels of related records), update |
| `DELETE records/{object}/{id}` | Archive; `?permanent=true` deletes an archived record |
| `POST records/{object}/{id}/restore` | Restore |
| `POST bulk/{object}` | `{action: update\|archive\|restore\|delete, ids, values}`, up to 200 ids. Returns `{done, errors}` |

A money value is `{amountMicros, currencyCode}`. Amounts in different currencies
are never added up: totals are lists, one entry per currency.

## Lists

`POST query/{object}`:

```json
{
  "filter": {"op": "and", "conditions": [
    {"field": "lifecycleStage", "operator": "in", "value": ["CUSTOMER"]},
    {"op": "or", "conditions": [
      {"field": "company.industry", "operator": "eq", "value": "Software"},
      {"field": "lastActivityAt", "operator": "notInLastDays", "value": 30}
    ]}
  ]},
  "sort": [{"field": "lastActivityAt", "descending": true}],
  "groupBy": "companyId",
  "columns": ["email", "companyId", "openDealCount"],
  "search": "ada", "archived": false, "limit": 50, "offset": 0,
  "timeZone": "Europe/Berlin"
}
```

Returns `{records, total, groups, labels}`. Groups nest. `company.*` and
`pointOfContact.*` reach through a relation; `people.*`, `opportunities.*` and
`tasks.*` match records that have at least one such related record.

| Kind | Operators |
| --- | --- |
| text, select | `eq` `neq` `in` `notIn`; `contains` `notContains` `startsWith` |
| relation | `eq` `neq` `in` `notIn`; `me` stands for the caller |
| boolean | `eq` |
| number, money | `eq` `neq` `gt` `gte` `lt` `lte` |
| date | `on` `before` `after` `inLastDays` `notInLastDays` `inNextDays` `period` |
| all | `isEmpty` `isNotEmpty` |

`POST export/{object}` takes the same body and returns CSV, custom fields
included. `POST import/{object}` takes `{csv, mapping, matchBy, dryRun}`:
`mapping` maps column names to field keys, `matchBy` (`id`, `email`, `name`)
updates existing records, `dryRun` only reports. Related records are found by id
or exact name; a row naming one that does not exist is reported and skipped. The
request body limit of 2 MiB applies.

`GET, POST views/{object}` and `PATCH, DELETE saved-views/{id}` keep a list
definition under a name, for the caller or (with the right role) everyone.

## Timeline and relations

| Route | |
| --- | --- |
| `GET activities`, `GET records/{object}/{id}/timeline` | `kinds` (comma-separated), `source`, `from`, `to`, `ascending`, `limit`, `cursor`. Returns `{items, nextCursor}` |
| `POST activities`, `PATCH, DELETE activities/{id}` | Log a `CALL`, `MEETING`, `EMAIL`, `MESSAGE` or `EVENT` on one or more records |
| `GET records/{object}/{id}/associations` | Related records of every kind |
| `POST associations`, `DELETE associations/{id}` | Relate two records: `{from: {object, id}, to: {object, id}}` |

Record changes are written by database triggers, so changes through REST,
GraphQL, imports and integrations all appear, with who or what made them.

## Pipelines

| Route | |
| --- | --- |
| `GET, POST pipelines`, `PATCH, DELETE pipelines/{id}` | Pipelines; one is the default |
| `POST pipelines/{id}/stages`, `PATCH, DELETE stages/{id}` | `name`, `kind` (`OPEN`, `WON`, `LOST`), `probability`, `requiredFields`, `position`. `?moveTo=` says where a deleted stage's deals go |
| `GET pipelines/{id}/board` | Stages with totals and cards; `ownerId`, `search`, `limit` per stage |
| `POST opportunities/{id}/move` | `{stageId, beforeId, fields}` |
| `GET opportunities/{id}/history` | Every stage change and the time spent before it |

A move into a stage whose required fields are empty answers 409 with
`code: "MISSING_FIELDS"` and `missingFields: [{key, label}]`. Send them in
`fields` with the same move. The older `stage` field of `/rest/opportunities`
still works and is kept in step; it does not ask for required fields.

## Leads

`GET leads/{id}/matches` lists people and companies the lead may already be.
`POST leads/{id}/convert` takes
`{personId?, companyId?, withoutCompany?, opportunity?: {name, amount, closeDate, stageId}}`
and creates what is not given, in one transaction. Notes, tasks and the timeline
carry over. A converted lead is read-only (409). Workspaces that already had a
custom object called `lead` keep it, and `config.leads` is `false` there.

## Automation

For roles with the permission flag `WORKFLOWS`.

| Route | |
| --- | --- |
| `GET, POST automations`, `GET, PUT, DELETE automations/{id}` | Rules, in the order they run |
| `POST automations/order` | `{ids}` |
| `GET automations/runs` | `ruleId`, `state` (`pending`, `running`, `succeeded`, `failed`), `limit` |

```json
{
  "name": "Share web leads", "object": "lead",
  "trigger": {"type": "created"},
  "filter": {"field": "leadSource", "operator": "contains", "value": "Web"},
  "actions": [
    {"type": "assign", "members": ["<member id>"], "strategy": "roundRobin", "respondWithinMinutes": 30},
    {"type": "createTask", "title": "Call {record}", "dueInDays": 1}
  ],
  "enabled": true, "stopAfter": false
}
```

| Trigger | |
| --- | --- |
| `created` | |
| `updated` | `fields`; empty means any |
| `stageChanged` | Opportunities; `stageId` |
| `activityLogged` | `kinds` |
| `responseOverdue` | Leads nobody answered in time |
| `schedule` | `every` (`hour`, `day`), `at`, `timeZone`, `repeatAfterDays` |

| Action | |
| --- | --- |
| `updateFields` | `values` |
| `assign` | `members`, `strategy` (`roundRobin`, `leastLoaded`), `reassign`, `respondWithinMinutes` (leads) |
| `createTask` | `title`, `body`, `dueInDays`, `priority`, `assigneeId` |
| `moveStage` | `stageId` |
| `sendWebhook` | `webhookId`. Sends `automation.triggered` with the record |

Rules start within seconds of the change. A failed action is tried again, up to
four times. A rule does not react to its own changes, and a chain of rules ends
after five. Restricted people and leads are skipped.

## Lead scores

`GET, PUT lead-scoring` with `{rules: [{name, points, filter}]}` (flag
`WORKFLOWS`). A lead's score is the sum of the rules it matches, from 0 to 100,
and is brought up to date with each change and every hour. `GET leads/{id}/score`
gives the reasons.

## Web forms

`GET, POST forms` and `PUT, DELETE forms/{id}` (flag `WORKFLOWS`). Visitors use
`/f/{id}` in the web client, or your own page through two public routes:

| Route | |
| --- | --- |
| `GET /public/forms/{id}` | Title, fields, consent text, and a `token` for one submission, valid from 2 seconds to 12 hours |
| `POST /public/forms/{id}` | `{token, answers, consent, pageUrl}`. The reply is the same whether or not the person was known |

An answer with a known email address is added to that lead without changing it.
Consent to marketing cannot be made a condition. `GET consents/{object}/{id}`
lists what a lead or person agreed to, with the wording. This is evidence, not
a decision whether somebody may be contacted.

## Calls from Voxora-Studio

`POST ingest/voxora/calls`, with an API key whose role may update records. One
call, an array, or `{"records": [...]}`:

```json
{"callId": "call_1", "personId": "<id>", "status": "completed", "disposition": "answered",
 "startedAt": "2026-12-28T10:00:00+00:00", "endedAt": "2026-12-28T10:01:35+00:00",
 "durationMs": 95000, "direction": "outbound", "campaignId": "cmp_1", "simulated": false}
```

Give `personId` or `leadId`. The reply counts `applied`, `updated` (sent before),
`unmatched` (no such record; nothing is kept) and `ignored` (practice calls). A
call that was not answered is on the timeline but does not meet a lead's
deadline. Other keys, such as a transcript, are not stored.

## Calls and messages from other providers

`GET, POST channels`, `PUT, DELETE channels/{id}` and `POST channels/{id}/token`
(flag `API_KEYS_AND_WEBHOOKS`). `mapping` says where the provider's report has
each value: `externalId`, `from`, `to`, `direction`, `startedAt`, `duration`,
`status`, `body`, `agentEmail`, `recordingUrl`.

The provider posts JSON or form data to `/hooks/channels/{id}` with the token in
`X-Squid-Token`, as the password of basic authentication, or in `?token=`.
Reports with the same `externalId` update one entry.

## Assistance

Only if the server has an AI provider (`SQUID_CRM_AI_*` in `.env.example`).

| Route | |
| --- | --- |
| `POST assist/record/{object}/{id}` | `{summary, nextStep, suggestions}`. 409 for restricted people |
| `POST assist/filter/{object}` | `{text}` gives `{filter, total, unclear}` |

Nothing is stored or changed. What is sent is listed in
[`threat-model.md`](./threat-model.md#8-new-ways-in-and-out).

## Insight

| Route | |
| --- | --- |
| `GET dashboard` | `mine`, `timeZone` |
| `GET reports/{name}` | `funnel`, `revenue`, `forecast`, `owners`, `stages`, `leads`, `activities`; `from`, `to`, `pipelineId`, `ownerId`, `timeZone` |
| `GET data-quality` | Checks with a count and the filter that lists the records |
| `GET duplicates/{person\|company}`, `POST …/dismiss`, `POST …/merge` | `{ids: [a, b]}`; `{keep, merge: [id]}` |
| `GET, PUT preferences/{key}` | `{value}` per member: dashboard layout, favourites and the like |

Figures are counted from the records on each request.

## Events from PyOutreach

`POST ingest/pyoutreach/messages` and `POST ingest/pyoutreach/people`: see
[`pyoutreach-activity.md`](./pyoutreach-activity.md).

## Webhooks

| Name in the webhook | You get |
| --- | --- |
| `<object>.created`, `.updated`, `.restored` | The record. Objects: `person`, `company`, `opportunity`, `task`, `note`, `lead` |
| `<object>.soft_deleted`, `.deleted` | Its id: archived, or gone for good |
| `lead.converted` | The lead, with the ids of the person, company and deal it became |
| `form.submitted` | What a web form asked and what was answered |
| `activity.created` | A call, meeting or message that was logged through the API or by a phone or message provider |
| `activity.reported` | `activity.created` for what PyOutreach and Voxora-Studio report |
| `automation.triggered` | What a rule sends |
| `*` | All of the above, except `lead.*`, `activity.*`, `form.submitted` and `automation.triggered`: name those |

- **Avoid loops.** PyOutreach's messages and Voxora-Studio's calls are kept apart
  under `activity.reported`, because a journey that starts on `activity.created`
  would hear about its own mail and start again. Use the name for a receiver
  that only records them, such as PyCustomerHub. It receives events of the
  type `activity.created`, whose `source` is `PYOUTREACH` or `VOXORA`.
- **Once.** An activity is announced when it is first stored for somebody, not
  for later reports about it, such as an opened email. `status` is what was known
  then, for example `no_answer`.
- **No text.** What providers, PyOutreach and Voxora-Studio report comes with
  `body` empty. An activity logged through the API carries its `body`.
- **Scores.** `lead.updated` also follows when only the score changed, a few seconds
  later and at most 100 leads every two seconds. `score` is null after an
  objection. A lead is sent once with its latest score, however often it changed
  in between.

## Members and invitations

For administrators:

| Call | What it does |
| --- | --- |
| `GET /rest/crm/invitations` | Open invitations |
| `POST /rest/crm/invitations` `{email, roleId}` | Invites, and returns `link` once. Inviting the same address again replaces the link |
| `DELETE /rest/crm/invitations/{id}` | Withdraws one |
| `DELETE /rest/crm/members/{id}` | Removes a member and signs them out |

Without a session: `POST /auth/invitations/lookup` `{token}` says what an
invitation is for, and `POST /auth/invitations/accept` `{token, password}` joins.
An address that already has an account gives its current password. An account
belongs to one workspace at a time.
