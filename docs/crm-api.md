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
| `GET config` | `{leads, memberId, can}`: what the caller may do |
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

`lead.created`, `lead.updated`, `lead.deleted`, `activity.created`,
`activity.updated` and `activity.deleted` go only to webhooks that name them. A
webhook on `*` keeps receiving exactly the events it did before, because
consumers such as PyCustomerHub reject types they do not know.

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
