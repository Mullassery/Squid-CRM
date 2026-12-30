# Changelog

All notable changes to this project are documented here. The format is based
on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- WhatsApp conversations on the contact's timeline: messages sent, read, answered
  and failed, when the person wrote, and who on the team replied
  (`docs/pyoutreach-activity.md`).
- A task when PyOutreach asks sales to follow up on a conversation.
- `/api/v1/crm/`: contacts, companies, leads, opportunities, activities and the
  rest with one answer format and a limit per caller
  (`API_RATE_LIMIT_PER_MINUTE`, 1200). The older addresses are unchanged.
- Webhooks for people, companies, leads and opportunities also carry the fields
  of `event.v1`, the format all four products share (`schemas/shared`).
- Errors, logs and traces over OpenTelemetry, for Datadog or any other tool that
  takes OTLP. Off until `OTEL_EXPORTER_OTLP_ENDPOINT` is set
  (`docs/OBSERVABILITY.md`).
- Fields to filter by: `whatsappSent`, `whatsappEngaged`, `whatsappFailed`,
  `lastWhatsappAt`, `lastWhatsappReplyAt`, `whatsappUnsubscribed` and
  `emailUnsubscribed`.

### Fixed

- Saving a person no longer drops the country calling code kept beside their
  phone number. It becomes part of the number.

## [0.5.0] - 2026-12-29

**Before you upgrade**

- **Webhooks to private or local addresses are refused now**, also when a public
  name points to one. If Voxora-Studio, PyOutreach or another receiver runs on
  your own network, name its host in `HTTP_JOB_ALLOWED_HOSTS`, or its deliveries
  fail.
- API keys, webhooks and indexes need an administrator now. Review the API keys
  you have (see Security).
- Web forms are public and have no CAPTCHA: limit requests by address at your
  proxy.

### Added

- Leads: an object of their own, with matching against existing records and
  conversion into a person, a company and a deal.
- Pipelines: several, with configurable stages, probabilities and fields a stage
  requires; a board with drag and drop; stage history; weighted forecast.
- A timeline on every record: notes, calls, meetings, emails, tasks, record
  changes and who made them.
- PyOutreach messages, opens, clicks and unsubscribes on the contact's timeline
  and as filters (`docs/pyoutreach-activity.md`).
- Lists with nested filters across relations, saved personal and shared views,
  grouping, column choice, inline and bulk edits, and CSV with custom fields.
- Home with widgets each member arranges, tasks, calendar, reports, data quality
  with duplicate merging, and a page for audiences.
- `/rest/crm` (`docs/crm-api.md`), also in `/openapi.json`.
- Webhook events `lead.*` and `activity.*`, sent only to hooks that name them.
- Automation rules on record events and schedules: set fields, assign, create a
  task, move a stage, send to a webhook. With run history, retries and limits
  against loops.
- Lead assignment in turn or by load, with a deadline for the first answer.
- Lead scores from rules, with their reasons on the lead.
- Web forms (`/f/{id}`) that create leads and keep the consent wording.
- Calls from Voxora-Studio on the timeline of a person or lead
  (`/rest/crm/ingest/voxora/calls`).
- Calls and messages reported by any other phone or messaging provider.
- Optional AI summaries and filters from plain words (`SQUID_CRM_AI_*`). Off by
  default; nothing is sent about restricted people.
- The web client can be installed on phones and desktops.
- Retention targets `stale_leads` and `reported_calls_and_messages`.
- Webhook events `form.submitted` and `automation.triggered`, sent only to hooks
  that are named.
- Dark theme, a phone layout, and browser tests (`npm run test:e2e`).

- Invitations: an administrator makes a one-time link (7 days) for an address and
  a role. Members can be removed, which signs them out at once.

### Fixed

- Data-subject requests skipped leads in part: restrictions, objections and
  corrections did not reach them, a restriction was lost on conversion and on
  merging, and a restored backup could bring an erased lead back.

### Security

- GraphQL ignored the caller's role on bulk people operations
  (`createPeople`, `updatePeople`, `deletePeople`, `destroyPeople`,
  `restorePeople`), on bulk task and note targets, `destroyTaskTarget`,
  `destroyNoteTarget`, `search`, `task`, `note` and reading targets: any
  member could read, change or permanently delete those records.
- Any member could create an API key with the Admin role, or a new token for an
  administrator's key, and so become one. API keys, webhooks (whose signing
  secrets were readable) and indexes now need an administrator. **Review
  existing API keys, and rotate webhook secrets if members are not trusted
  with them.**
- Administrators could make themselves owner. Owners are now made and changed by
  owners only, and a workspace always keeps one.
- Deleting a role in use turned its holders into Members, which could allow them
  more. It is refused now.
- HTTP jobs and webhooks could reach the server's own network through a name
  that resolves to a private address, and jobs through a redirect too. Resolved
  addresses are checked now, and redirects are not followed.
- Uploaded files opened in the browser, so an SVG could run script as Squid-CRM.
  Only PNG, JPEG, GIF, WebP and AVIF images open now; the rest is downloaded.
- Failed sign-ins were counted by email alone, so anyone could lock a person out,
  and the answer showed which emails have an account. They are counted by address
  and email, for GraphQL sign-in too. Behind a proxy all callers share its
  address, so there the limit still works by email.

### Changed

- YAML files are read and written by a maintained library. Configuration exports
  and schedules from earlier releases keep their meaning.
- `createApiKey` with an unknown `roleId` fails; it used to create a key with the
  caller's own role.
- `/rest/opportunities`, its CSV import and GraphQL ask for the fields a stage
  requires when they set `stage`, as `/rest/crm` does (409).

### Fixed

- A webhook whose last attempt could not connect stayed pending for ever. It is
  recorded as failed, and can be replayed.
- A job whose worker died stayed running for ever. It is taken up again after ten
  minutes, or fails if it has no attempts left.
- Signing up while a server starts no longer fails with a 500: creating a
  workspace could deadlock with the core migrations (seen on PostgreSQL 16.16).
- Web client: someone whose session was revoked or had expired got an empty page
  they could not leave. They get the sign-in page now, and if the server cannot
  be reached, a message and a retry.
- Python client 0.4.1: the README's `create_person` example works. The client's
  code is the same as in 0.4.0.

### Changed

- The web client's navigation, lists and record pages are new. `/rest/{object}`
  and `/graphql` are unchanged.
- Data-subject requests and retention cover leads and timelines.
- GraphQL `mergePeople` needs the update and archive capabilities (a dry run
  needs read), and announces the changed people to webhooks.

## [0.4.0] - 2026-12-14

### Security

- Web client: Next.js 16.5.1 (from 16.4.3), and patched `cross-spawn` and
  `minimatch`. The old Next.js made `next build` stop with a security error.
- Server: `rustix` 1.1.6, and `serde` 1.0.230 in place of a yanked release.


### Changed

- The project is referred to by its repository name, Squid-CRM, throughout.
  The Rust crates are renamed `squid-*` → `squid-crm-*` (`squid-crm-api`,
  `squid-crm-auth`, `squid-crm-core`, `squid-crm-db`, `squid-crm-server`) and
  the server binary is now **`squid-crm-server`** (was `squid-server`); the
  Dockerfile and docker-compose file use the new name. Update any service
  definitions that start `squid-server` directly.
- The remaining Squid names now say Squid-CRM. The old ones keep working:

  | Was | Now | Old name |
  |---|---|---|
  | `SQUID_BACKUP_KEY`, `SQUID_DSR_SECRET` | `SQUID_CRM_BACKUP_KEY`, `SQUID_CRM_DSR_SECRET` | read when the new one is unset |
  | `squid-session` cookie | `squid-crm-session` | accepted; cleared on sign-out |
  | `x-squid-*` webhook headers | `x-squid-crm-*` | both are sent |
  | `squid_person_id` DSR identifier | `squid_crm_person_id` | accepted |
  | `squid-config.v1`, `squid-schedule.v1` | `squid-crm-config.v1`, `squid-crm-schedule.v1` | accepted |
  | `squid-<time>.mbk` backups | `squid-crm-<time>.mbk` | listed, restored and pruned |
  | `SquidClient`, `SquidError` (Python) | `SquidCrmClient`, `SquidCrmError` | work, with a `DeprecationWarning` |

- `deploy/squid-schedule.example.yaml` is `deploy/squid-crm-schedule.example.yaml`
  and docker-compose mounts it and `privacy/` under `/etc/squid-crm`. A customised
  schedule that names `/etc/squid/...` paths needs them updated.
- `backup`, `restore` and `privacy-check` report `"system": "squid-crm"`.
- Kept, because changing them would detach or orphan existing data: the
  docker-compose volumes (`squid-db`, `squid-backups`), the default database name
  (`squid`), the erasure tombstone prefix, and the event names PyCustomerHub
  stores (`squid.person`, source `squid-webhook`).

### Fixed

- docker-compose uses the `squid-db` volume again. The crate rename had pointed
  it at a new, empty `squid-crm-db` volume.
- docker-compose passes the DSR secret to the server; `/api/dsr/tasks` could not
  be enabled there before.
- The OpenAPI document named a session cookie the server never used.
