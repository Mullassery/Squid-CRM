<div align="center">

# Squid-CRM

**A fast, self-hosted CRM with a Rust backend and a TypeScript web client.**

Axum · PostgreSQL · GraphQL · REST · multi-tenant · metadata-driven · Next.js

<!-- badges:start -->
[![PyPI Version](https://img.shields.io/pypi/v/squid-crm?logo=pypi&logoColor=white)](https://pypi.org/project/squid-crm/)
[![PyPI Downloads](https://img.shields.io/pypi/dm/squid-crm?label=downloads%2Fmonth&logo=pypi&logoColor=white)](https://pypistats.org/packages/squid-crm)
[![Python Versions](https://img.shields.io/badge/python-3.9%2B-blue?logo=python&logoColor=white)](https://pypi.org/project/squid-crm/)
[![License](https://img.shields.io/badge/license-AGPL--3.0-blue)](https://github.com/Mullassery/Squid-CRM/blob/main/LICENSE)

[![CI](https://github.com/Mullassery/Squid-CRM/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Mullassery/Squid-CRM/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org/)
[![Next.js](https://img.shields.io/badge/Next.js-16-black.svg)](https://nextjs.org/)
[![PostgreSQL](https://img.shields.io/badge/PostgreSQL-16-336791.svg)](https://www.postgresql.org/)
[![Status](https://img.shields.io/badge/status-beta-blue.svg)](#status-and-roadmap)

[![GitHub Stars](https://img.shields.io/github/stars/Mullassery/Squid-CRM?style=social)](https://github.com/Mullassery/Squid-CRM/stargazers)
[![GitHub Forks](https://img.shields.io/github/forks/Mullassery/Squid-CRM?style=social)](https://github.com/Mullassery/Squid-CRM/forks)
[![Last Commit](https://img.shields.io/github/last-commit/Mullassery/Squid-CRM)](https://github.com/Mullassery/Squid-CRM/commits/main)
[![Open Issues](https://img.shields.io/github/issues/Mullassery/Squid-CRM)](https://github.com/Mullassery/Squid-CRM/issues)
<!-- badges:end -->

[Quick start](#quick-start) · [Features](#features) · [Architecture](#architecture) · [API](#api) · [What is tested](#what-is-tested) · [Security](#security) · [Contributing](#contributing)

</div>

---

> **Status: beta.** Squid-CRM is a self-hosted CRM made of a Rust API server and
> a first-party Next.js frontend. Core CRM data paths, auth, tenancy, roles,
> custom objects, views, search, files and webhooks are implemented; coverage is
> tracked openly per route and per resolver.

## Why Squid-CRM

- **One static backend binary** — no Node runtime for the API; PostgreSQL is the
  only required service.
- **First-party web client** — `apps/web` is a typed Next.js app built for this
  API, not a vendored UI.
- **PostgreSQL-native tenancy** — one schema per workspace with a shared `core`
  schema for identity and metadata.
- **Metadata-driven** — objects, fields, views and roles are stored and edited at
  runtime.
- **Boring security defaults** — Argon2id passwords, short-lived JWTs, opaque
  rotating refresh tokens, hashed API keys, Origin checks and tenant isolation.

## Quick start

Prerequisites: Rust 1.85+, Node.js 20+, Docker (or PostgreSQL 16).

```bash
git clone ../Squid-CRM
cd Squid-CRM

docker compose up -d db
DATABASE_URL=postgres://postgres:postgres@localhost:5432/squid \
APP_SECRET=$(openssl rand -hex 32) \
cargo run -p squid-crm-server
```

In another terminal, start the web client:

```bash
cd apps/web
npm install
npm run dev
```

Open <http://localhost:3001>, create a workspace, and start adding records. The
web app serves the UI and proxies `/api/*` to the Rust server at
`BACKEND_URL` (default `http://localhost:3000`).

Or run the whole stack in containers:

```bash
cp .env.example .env            # set APP_SECRET to 32+ random characters
docker compose up --build
```

Then open:

- Web client: <http://localhost:3001>
- API health: <http://localhost:3000/healthz>

### Tests

```bash
# Rust unit tests
cargo test --workspace

# Rust integration tests need a real PostgreSQL database
docker compose up -d db
docker compose exec db createdb -U postgres squid_crm_test
TEST_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/squid_crm_test \
  cargo test --workspace

# Frontend type-check, lint and production build
cd apps/web
npm install
npm run check

# Browser tests (see docs/frontend.md)
npm run test:e2e
```

### Checks

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cd apps/web && npm run check
```

## Features

| Area | Implemented |
| --- | --- |
| **Auth** | Signup/signin/signout, Argon2id, HS256 access + login JWTs, opaque rotating refresh tokens, hashed session cookies, bearer auth, API-key lifecycle |
| **Sales** | Leads with conversion, configurable pipelines with a drag-and-drop board, stage history, weighted forecast, reports |
| **Lead handling** | Web forms with consent wording, rule-based scores with reasons, assignment in turn or by load, a deadline for the first answer |
| **Automation** | Rules on new and changed records, stage moves, activities and schedules; run history, retries and loop limits |
| **Calls and messages** | Calls from [Voxora-Studio](https://github.com/Mullassery/Voxora-Studio) and messages from PyOutreach, by person or lead; any other provider by webhook, matched by number |
| **AI assistance** | Optional: record summaries and filters from plain words, by the provider or local model you configure. Off by default |
| **Engagement** | Timeline on every record, tasks, calendar, logged calls, meetings and emails, PyOutreach messages with opens and clicks |
| **Data quality** | Checks, duplicate detection and merging, CSV import with a dry run |
| **Web client** | Home with movable widgets, global search, list views with nested filters, record pages, light and dark theme, phone layout, plus settings for members, roles, API keys, webhooks, data model, views and jobs |
| **Data API** | `/graphql` and `/rest` accept API keys or the `squid-crm-session` cookie |
| **Tenancy** | Schema per workspace, validated schema identifiers, membership re-check on every request |
| **Objects** | People, companies, opportunities, tasks, notes, task/note targets and workspace members with CRUD, batch, soft-delete/restore, merge and null-clearing updates |
| **Queries** | Cursor pagination, `order_by` / `orderBy` grammar, scalar and nested relation filters, relation ordering, `groupBy` with view-based paging |
| **Metadata** | Standard object/field metadata, custom objects and fields, indexes, views, view fields/filters/sorts/groups |
| **Custom objects** | Physical tables and scalar/relation columns created from metadata; generic REST and JSON GraphQL CRUD |
| **Roles** | Metadata-backed built-in and custom roles, member/API-key assignment, permission flags, capability enforcement on REST/GraphQL, admin guards |
| **Search** | PostgreSQL ranked full-text search across person, company, opportunity, task and note |
| **Files** | PostgreSQL-backed storage with optional path-style S3, HMAC-signed upload/download URLs, `UPLOAD_FILE` / `DOWNLOAD_FILE` checks |
| **Webhooks** | CRUD with admin guards, core-object REST/GraphQL event delivery, bounded retries, durable delivery log and replay |
| **Jobs** | Durable `core.jobs` queue with admin enqueue/run, maintenance, webhook replay and `http.request` primitives |
| **Ops** | `/healthz`, structured tracing, Dockerfile, Compose stack, Rust and frontend CI |

[`docs/crm-benchmark.md`](./docs/crm-benchmark.md) compares these features with a
commercial CRM. The API is documented in [`docs/api.md`](./docs/api.md). The web app is documented
in [`docs/frontend.md`](./docs/frontend.md).

## Web client

`apps/web` is a Next.js App Router application with strict TypeScript and no UI
framework dependency. The main surfaces are:

| Area | Routes |
| --- | --- |
| Home & search | `/dashboard`, `/search` |
| Sales | `/pipelines`, `/forecast`, `/objects/leads` |
| Engagement | `/activities`, `/tasks`, `/calendar`, `/communications` |
| Insight | `/reports`, `/data-quality`, `/audiences` |
| Standard records | `/objects/{leads,people,companies,opportunities,tasks,notes,taskTargets,noteTargets}` |
| Custom records | `/custom/[object]` |
| Files | `/files` |
| Settings | `/settings`, members, roles, API keys, webhooks, pipelines, automations, lead scoring, web forms, calls and messages, data model, views, custom objects, jobs, GraphQL console and profile |
| Public web forms | `/f/[id]` |

The browser talks to the Next.js server, which proxies `/api/*` to the Rust API
and keeps the HttpOnly `squid-crm-session` cookie same-origin. See
[`docs/frontend.md`](./docs/frontend.md) for architecture and conventions.

## Architecture

```mermaid
flowchart LR
    FE["apps/web · Next.js + TypeScript"] -->|"/api/* proxy · cookie / API key"| API
    subgraph Rust["squid-crm-server · Axum + Tokio"]
        API["/graphql · /rest · /auth<br/>/metadata · /healthz"]
        AUTH["squid-crm-auth"]
        CORE["squid-crm-core"]
        DB["squid-crm-db"]
        API --> AUTH
        API --> CORE
        API --> DB
    end
    DB -->|SQLx| PG[("PostgreSQL 16")]
    subgraph PG
        CORE_SCHEMA[("core schema<br/>users · workspaces · sessions<br/>api keys · metadata · files")]
        WS_A[("workspace_<id>")]
        WS_B[("workspace_<id>")]
    end
    DB --- CORE_SCHEMA
    DB --- WS_A
    DB --- WS_B
    API -. future .-> REDIS[("Redis<br/>jobs · shared limits")]
```

| Path | Responsibility |
| --- | --- |
| `crates/squid-crm-core` | Configuration, domain models, error contract |
| `crates/squid-crm-db` | Pool, migrations, tenant schemas, repositories |
| `crates/squid-crm-auth` | Passwords, JWTs, refresh tokens, sessions, API keys, `AuthContext` |
| `crates/squid-crm-api` | Axum router, REST, GraphQL, CORS and auth middleware |
| `crates/squid-crm-server` | The runnable binary |
| `apps/web` | Next.js web client, same-origin API proxy and typed API clients |
| `python/` | Optional Python client |
| `docs/` | API, architecture, ADRs and operations notes |

More detail: [`docs/architecture/overview.md`](./docs/architecture/overview.md)
and the ADRs in [`docs/adr/`](./docs/adr).

## API

- REST base: `/rest` for data, `/auth` for sessions, `/files` for uploads and
  downloads.
- GraphQL: `/graphql` for data and `/metadata` for metadata, roles, API keys,
  webhooks, views, files and admin jobs.
- Auth: signup/signin sets an HttpOnly `squid-crm-session` cookie. Data APIs also
  accept `Authorization: Bearer api_...` API keys. User access tokens are for
  `/metadata` only.
- Proxy: the web client forwards `/api/*` to `BACKEND_URL`, so browser requests
  and cookies stay same-origin.
- Discovery: `GET /openapi.json` returns an OpenAPI 3.1 document for the
  supported HTTP surface (generic request/response bodies).

See [`docs/api.md`](./docs/api.md) for request/response shapes and the full
operation list, and [`docs/crm-api.md`](./docs/crm-api.md) for the lists, timelines,
pipelines, leads, rules, forms and reports under `/rest/crm`.

## Audiences

An audience is a named person filter, stored as the same filter AST the REST
query engine compiles, so membership never disagrees with `/rest/people`.
Membership is not stored; it is evaluated each time.

| Route | What it does |
|---|---|
| `POST/GET /api/v1/audiences`, `GET/PATCH/DELETE /api/v1/audiences/{id}` | Create, list, read, update (a changed filter bumps `version`) and soft-delete audiences |
| `GET /api/v1/audiences/{id}/members` | Live preview, paginated; each person carries `processingRestricted` |
| `POST /api/v1/audiences/{id}/exports` | Snapshot as `json`, `jsonl` or `csv`, recorded with the audience `version` |
| `GET /api/v1/audiences/{id}/exports[/{exportId}]` | List snapshots, or fetch one (CSV as a download) |

People with a restriction or objection from a data-subject request
(`core.processing_restrictions`) are left out of every export. The snapshot
records how many in `restricted_excluded` (a count, no ids). The preview still
shows them, flagged, so an operator can see why an export is smaller.

Snapshots hold copies of personal data. Erasure deletes any snapshot that
contains the erased person; there is no automatic expiry for the rest yet.

## Data-subject requests

Squid-CRM carries out its part of GDPR data-subject requests sent by [PyDSR](https://github.com/Mullassery/PyDSR). PyDSR posts a signed `dsr-task.v1` to `POST /api/dsr/tasks?workspace_id=<uuid>`:

- **Signature:** the `X-DSR-Signature` header carries an HMAC under `SQUID_CRM_DSR_SECRET`. Signatures older than 5 minutes are rejected.
- **Authentication:** the route needs no API key, because it authenticates by signature. If `SQUID_CRM_DSR_SECRET` is unset, it answers 503.
- **Finding the subject:** people are matched by email (primary or additional, case-insensitive), phone number, or a `squid_crm_person_id` identifier. Soft-deleted people are included, because a soft delete still holds their data.

| Request | What Squid-CRM does |
|---|---|
| `access`, `portability` | Returns the subject's data as JSON: the person, leads, web form answers with the consent wording, their timeline, notes and tasks about them, opportunities where they are the point of contact, and restrictions. |
| `rectification` | Sets `name_first`, `name_last`, `primary_email`, `job_title` or `avatar_url`, on people and leads as far as they have the field. Any other key fails without changing anything. |
| `erasure` | Hard-deletes the subject's data in one transaction. Covers the person, notes and tasks about only them, links from notes and tasks about others, the point-of-contact reference, webhook deliveries, cached idempotent responses and audience export snapshots that mention them. Then records hashes of their emails and phone numbers in `core.erased_subjects`. |
| `restriction`, `objection` | Records an Art. 18 restriction (`all`) or an Art. 21 objection (`direct_marketing` by default) in `core.processing_restrictions`, for people and leads. They are left out of audience exports, lead scores, automation rules and AI summaries. Converting or merging keeps the restriction. |
| `automated_decision_review` | Returns the scores of the subject's leads and the rules behind them. |

After an erasure, creating or updating a person with an erased email or phone fails with 409 in REST (CONFLICT in GraphQL). This applies to imports too, so an import or sync cannot bring the person back.

Some data is outside the endpoint's reach:

- **Recordings:** a call recording is with the phone provider. Squid-CRM deletes only the link.
- **Uploaded files:** files such as avatars in object storage are not removed.
- **Backups:** they expire under their own retention settings.

Each task is recorded in `core.dsr_task_log` with ids, type, outcome and count only.

## Retention

How long Squid-CRM keeps data is the deployment's decision; Squid-CRM applies it.
[`privacy/retention-targets.yaml`](privacy/retention-targets.yaml) lists what
Squid-CRM can clean up. [PyPrivacyCore](https://github.com/Mullassery/PyPrivacyCore)
turns the deployment's retention policy into a plan with a cutoff for each target:

```bash
pyprivacycore retention-plan privacy/retention-targets.yaml --retention retention.yaml \
  | squid-crm-server retention            # add --dry-run to count without changing anything
```

| Target | Deleted at or before the cutoff |
|---|---|
| `audience_exports` | Export snapshots, by `created_at` |
| `webhook_deliveries` | Delivery log rows with their request bodies, by `created_at`. Pending deliveries are kept |
| `deleted_people` | People and leads soft-deleted before the cutoff, by `deleted_at`. Hard-deleted with the notes and tasks only about them, as erasure does, but no hashes are kept |

| `stale_leads` | Leads never converted, with nothing changed or logged since the cutoff |
| `reported_calls_and_messages` | Calls and messages reported by a provider, by when they took place |

- **Gaps.** A `REVIEW` item (no matching rule) changes nothing.
- **Evidence.** Each applied item is logged in `core.retention_runs` with target, action, rule, cutoff and row count.
- **Live records.** Of the records that are not soft-deleted, only stale leads and reported calls and messages are touched, and only with a rule for them. Run the command from cron or from `squid-crm-server schedule` (below).

## Operations: backups, config, checks and the scheduler

`squid-crm-server` runs these and exits; reports go to stdout with counts and
outcome codes only, and each run is logged in `core.ops_runs`.

| Command | What it does |
|---|---|
| `squid-crm-server backup --dir D [--keep-days N] [--unencrypted]` | `pg_dump` of every workspace (custom format), encrypted with AES-256-GCM using `SQUID_CRM_BACKUP_KEY` (32 bytes, base64), mode `0600`. Deletes backups older than `--keep-days`; the newest always stays. The password reaches `pg_dump` through the environment |
| `squid-crm-server restore FILE --yes` | `pg_restore --clean` in one transaction, migrations, then re-applies every erasure tombstone the replaced database held: people in the backup who match one are erased again |
| `squid-crm-server config-export [--workspace ID] [--out F]` | Roles and permission flags, views (fields, filters, sorts, groups), webhooks and audiences as YAML (`squid-crm-config.v1`), plus workspaces and object, field and index metadata for reference. Webhook secrets and other secret fields are `<redacted>`. No records |
| `squid-crm-server config-import F [--dry-run]` | Upserts roles, views, webhooks and audiences by `id` in one transaction. Workspaces and metadata are skipped: their schemas and columns are created only by the API. A `<redacted>` value keeps the stored one; `secret_env: NAME` reads it from the environment |
| `squid-crm-server privacy-check [--backup-dir D] [--plan P]` | GDPR data checks below; exits `1` if any fails |
| `squid-crm-server schedule F [--once \| --run NAME]` | Runs jobs from a `squid-crm-schedule.v1` file: forever, once for what is due (for cron), or one job now. `docker compose` runs it as the `scheduler` service |

**Many workspaces.** `pg_dump` takes a lock on every table in one
transaction, and each workspace has its own schema. With thousands of
workspaces, raise `max_locks_per_transaction` on the server (roughly the
number of tables divided by `max_connections`) or the dump fails with "out
of shared memory".

**Privacy check.** It measures this deployment's data; it does not make or
certify anything compliant.

| Check | Fails or warns when |
|---|---|
| `erased_people_absent` | A person's email or phone matches an erasure tombstone (fail) |
| `dsr_within_deadline` | A request has been `pending` for more than 30 days (fail) |
| `webhooks_use_https` | A webhook sends records over plain HTTP (warn) |
| `retention_applied` | Rows are past their retention cutoff (warn; needs a plan) |
| `backup_recent`, `backup_encrypted`, `backup_retention` | No backup in 36 hours, any unencrypted backup (fail), or backups older than the keep period (warn) |

**Scheduler.** Jobs are `backup`, `retention`, `config-export`,
`privacy-check` and `command` (another tool, e.g. `pyprivacycore breach
check`; its exit code is the outcome). See
[`deploy/squid-crm-schedule.example.yaml`](deploy/squid-crm-schedule.example.yaml).
`every` takes `s`, `m`, `h` or `d`; `at: "HH:MM"` (UTC) pins daily jobs.

## What is tested

**Well**: automated tests run the real code, including failures, against the real database or service it needs. **Partly**: only some paths are tested, or a local stand-in replaces the outside service. **No**: no automated test runs it. Try anything not marked **Well** with your own setup before you rely on it.

| Area | Tested | How | Not tested |
|---|---|---|---|
| Tenant isolation, roles and permissions | **Well** | Each right of a role, API keys, webhooks, invitations and crossing workspaces, over REST and GraphQL on real PostgreSQL | No outside security review or fuzzing |
| Sign-in, tokens, API keys | **Well** | Rotation, revocation and foreign origins on real PostgreSQL | OAuth and 2FA do not exist yet |
| Leads, deals, pipelines, timeline, reports, duplicates, CSV | **Well** | REST and GraphQL on real PostgreSQL; the main flows in a real browser | Large data sets: there is no load test |
| Automation rules, lead scores, response deadlines | **Well** | Every trigger, assignment, loops, failures and restricted people on real PostgreSQL; a rule built in a real browser | Several servers sharing the queue; large backlogs |
| Web forms | **Well** | Consent, repeat sending, bots, restricted and erased people; filled in in a real browser | Determined spammers: there is no CAPTCHA |
| PyOutreach's messages, answers and follow-ups; the versioned API | **Well** | Real PostgreSQL: late, repeated and unknown people, one task per conversation; events and answers checked against `schemas/shared`; the route to a WhatsApp campaign and back with all four real programs, in PyOutreach's tests | WhatsApp itself |
| Calls from Voxora-Studio | **Partly** | Its call format on real PostgreSQL; once by hand with Voxora-Studio's own server, without a real carrier | Real calls. Voxora-Studio 0.7.0 and older write a note instead |
| Calls and messages from other providers | **Partly** | Reports in Twilio's format, posted by the tests | A real provider account |
| AI summaries and filters | **Partly** | A local stand-in for the provider: what is sent, what is withheld, refusals and errors | A real model, and how good its answers are |
| Custom objects, fields, views, search | **Well** | Created, used and deleted through the API on real PostgreSQL | No known gap |
| Errors, logs and traces over OpenTelemetry | **Partly** | Sent to a local collector while running with the other three products, in PyOutreach's tests | Datadog itself |
| Webhooks | **Well** | Signing, retries and repeat delivery against a local receiver | No known gap |
| Data-subject requests, retention, restore after erasure | **Well** | Real PostgreSQL | With a running PyDSR; restoring a full backup |
| Web client | **Partly** | 28 browser tests in Chromium, with a phone-size layout check | Safari and Firefox |
| Backups and the scheduler | **Partly** | Unit tests: encryption, pruning and due times | Making and restoring a backup of a real database |
| File storage on S3 | **Partly** | A local stand-in for S3 | Real S3 or another provider |
| Python client and dlt/Airflow helpers | **Partly** | 16 tests with a local stand-in for the server | Against a running Squid-CRM |
| Invitation emails | **No** | No test | Squid-CRM sends no email: you pass the link on yourself |

Last checked: 2026-12-30.

## Security

| Control | Implementation |
| --- | --- |
| Passwords | Argon2id with a minimum length of 8 |
| Access tokens | HS256 JWT with `typ`, `sid` and `jti`; short TTL |
| Refresh tokens | Opaque, hashed at rest, rotated atomically, replay rejected |
| Sessions | Opaque 32-byte token, SHA-256 at rest, HttpOnly/SameSite=Lax cookie |
| API keys | `api_*` tokens, SHA-256 at rest, expiry and revocation checked per request |
| CSRF | Origin check on unsafe cookie-authenticated requests; bearer/API-key requests exempt |
| Tenancy | Workspace derived from the principal; schema name validated; membership re-checked |
| SQL | No user text interpolated into SQL; validated identifiers |
| Request size | 2 MiB body limit |
| Secrets | Environment only, never logged; `APP_SECRET` must be at least 32 characters |

Known gaps and the threat model are documented in [`SECURITY.md`](./SECURITY.md)
and [`docs/threat-model.md`](./docs/threat-model.md). Report vulnerabilities
privately through the repository's security advisory channel, not a public issue.

## Status and roadmap

Implemented through Phase 5 (core CRM slices, metadata writes, roles, custom
objects, search, files, webhooks and jobs) plus the first-party web client. Still
open:

- [ ] Metadata-generated GraphQL types/routes for custom objects
- [ ] Remaining REST/GraphQL routes and relation-filter/order coverage
- [ ] Approvals, allowed stage transitions and record-level permissions
- [ ] OAuth, 2FA, app tokens and shared rate limiting
- [ ] Live-provider verification for S3 storage
- [ ] Mailbox and calendar connections
- [ ] Threat model review, fuzz/property tests, benchmarks, SBOM and release docs

The plan is in [`docs/ROADMAP.md`](./docs/ROADMAP.md); the working checklist is
[`docs/internal/TODO.md`](./docs/internal/TODO.md). Sending errors, logs and
traces to Datadog or another tool: [`docs/OBSERVABILITY.md`](./docs/OBSERVABILITY.md).

## Contributing

Contributions are welcome, especially:

- Closing data, metadata and API coverage gaps
- Frontend features and accessibility improvements
- Integration tests against real PostgreSQL
- Security review of auth, tenancy and permission enforcement
- Performance work and benchmarks on realistic datasets

Read [`CONTRIBUTING.md`](./CONTRIBUTING.md) before opening a pull request. If
this direction is useful, **star the repo**.

## Privacy declaration

[`privacy/processing.yaml`](privacy/processing.yaml) declares what this software
does with personal data, in [PyPrivacyCore](https://github.com/Mullassery/PyPrivacyCore)
format: data categories, purposes, sources, destinations and the legal basis
the code enforces. Decisions that belong to whoever deploys it (controller,
assessments, processors, transfer mechanisms) are left as `TODO`. CI runs
`pyprivacycore validate privacy/` on every push. A deployment fills the
`TODO`s and runs `pyprivacycore validate --deployment`.
[PyDSR](https://github.com/Mullassery/PyDSR) reads the same file
(`pydsr new --registry`) to decide which systems a data-subject request must
reach.

## License

Squid-CRM is licensed under **AGPL-3.0**. See [`LICENSE`](./LICENSE) and
[`NOTICE`](./NOTICE) for the full attribution and modification notice. A legal
review remains a release gate.
