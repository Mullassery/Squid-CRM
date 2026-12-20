# Ecosystem Integration

## A. Repository role and boundaries

`Squid-CRM` is the self-hosted CRM and customer-record system of the Mullassery
MarTech/CDP ecosystem. It owns:

- Customer/company/opportunity/task/note records and custom objects.
- Tenant-scoped REST and GraphQL APIs.
- API-key authentication, workspace members and role capabilities.
- Webhook configuration and outbound record events.
- CSV export/import for the core objects.
- Signed local file upload/download.
- A dependency-free Python client (`python/`, distribution `squid-crm`).

It does **not** own tagging, consent adjudication, segmentation/clustering,
reverse ETL orchestration, event streaming, scraping or crawling. Those remain
with PyTagManager, PyTagShield, ClusterAudienceKit, PyReverseETL, PyCustomerHub,
QuillSift and MudFish respectively.

No sibling repository was modified. No sibling API is assumed beyond the
documented interfaces reproduced here.

## B. Integration matrix

Statuses: **VERIFIED** (executable evidence in this repository), **PARTIAL**
(interface exists, contract/security gap remains), **MISSING**, **BLOCKED**
(counterpart contract unavailable), **NOT APPLICABLE**.

| Counterpart | Direction | Interface used here | Status | Evidence / gap |
| --- | --- | --- | --- | --- |
| PyReverseETL | inbound activation writes | REST `/rest/...`, GraphQL, custom-object REST | CODE-SIDE RESOLVED, LIVE PENDING | REST/GraphQL CRUD, API keys and `Idempotency-Key` replay are tested. PyReverseETL now sends native person/company payloads with stable idempotency keys; live-account verification remains. |
| ClusterAudienceKit | inbound audience/custom-object sync | Custom-object REST `/rest/{object}` | PARTIAL | Custom-object tables, relation fields, generic CRUD and batch upsert are tested. ClusterAudienceKit now defines `audienceSegments` / `audienceSegmentMemberships` schemas and a write plan; Squid-CRM metadata acceptance/live test remain. |
| PyTagShield | inbound validated events/records | REST/GraphQL, custom objects | CODE-SIDE RESOLVED, LIVE PENDING | Runnable PyTagShield server and event-only `pytagshield.consent.v1` contract are implemented. Squid-CRM remains a record store, not a consent authority; live verification remains. |
| PyTagManager | inbound findings storage | Custom-object REST | PARTIAL | Versioned `tagManagerFinding` schema and write plan are defined on the PyTagManager side. Squid-CRM acceptance and live write test remain. |
| PyCustomerHub | outbound record events | Webhooks + Python adapter | CODE-SIDE RESOLVED, LIVE PENDING | Envelope v1, HMAC signatures, retries and replay are tested. PyCustomerHub now has signed `/v1/squid-crm` ingestion, schema registration and edge auth; live cross-service verification remains. |
| PyOutreach | inbound message events | `/rest/crm/ingest/pyoutreach/*`, posted by PyReverseETL | CODE-SIDE RESOLVED, LIVE PENDING | Intake is tested for order, repeats and late identity; the SQL views were run against both projects' table definitions. The whole chain has not run live. See `docs/pyoutreach-activity.md`. |
| QuillSift | none | none | NOT APPLICABLE | No direct data contract; scraping output would arrive through another ecosystem service. |
| MudFish | none | none | NOT APPLICABLE | No direct data contract; crawling output would arrive through another ecosystem service. |
| Any counterpart | Python integration | `python/` `squid_crm` client | VERIFIED | 0.3.0 installed from PyPI; import/version and twelve client/adapter tests cover idempotency, correlation and retry headers. REST/GraphQL contract tests live in the Rust suite. |

## C. Implemented changes

- Standardized outbound webhook envelope:
  - `id`, `type`, `event` (legacy alias), `schemaVersion`, `workspaceId`,
    `occurredAt`, `data`.
- Added `x-squid-crm-event`, `x-squid-crm-event-id`, `x-squid-crm-schema-version`,
  `x-squid-crm-workspace-id`, `x-squid-crm-signature` (`sha256=<hex>`), and a versioned
  user agent.
- Removed the plaintext `x-webhook-secret` header to avoid leaking stored
  secrets over the wire. Consumers must verify the HMAC signature.
- Added workspace-scoped `Idempotency-Key` replay with body-hash conflict
  detection, response replay headers and retry-after-failure semantics.
- Added `x-correlation-id` propagation/echo, bounded webhook retries with
  backoff and `Retry-After`, a durable `core.webhook_deliveries` log, admin
  delivery listing and manual replay.
- Added `examples/webhook_receiver.py` as a runnable HMAC-verifying receiver.
- Added the Python client package under `python/`, including `Idempotency-Key`,
  `X-Correlation-Id`, `Retry-After` and safe-retry support, and published
  `squid-crm` 0.3.0 to PyPI.
- Added replay-safe REST POSTs via `Idempotency-Key` with request-body hashing,
  conflict detection and stored responses; added `X-Correlation-Id` propagation.
- Python client retries use the same idempotency key and correlation ID.
- Added a dependency-free Python adapter mapping Squid-CRM envelope v1 to the
  documented PyCustomerHub top-level field names, with explicit validation.
- Added a reverse-ETL person payload adapter with an explicit field allowlist
  and a runnable activation example.
- Added CSV export/import and role/data/file permission enforcement in earlier
  increments; see `docs/internal/TODO.md`, `docs/decision-log.md` and `docs/api.md`.

## D. Contract and version assumptions

- REST list envelope: `{data, totalCount, pageInfo}`.
- REST create/update envelopes use `data.create<Object>` /
  `data.update<Object>`; delete returns `data.delete<Object>.id`.
- Data API auth: API key or session cookie; user access tokens are rejected.
- Webhook schema version: `1.0` (the envelope documented above).
- Webhook signature: HMAC-SHA256 over the exact raw JSON body using the
  configured webhook secret.
- File URLs: HMAC-signed, expiring, with `UPLOAD_FILE`/`DOWNLOAD_FILE` checks at
  issuance.
- Mutating requests may send `Idempotency-Key` (1-255 printable ASCII bytes).
  Keys are scoped to a workspace, the request body is hashed, a completed
  response is replayed with `Idempotency-Replayed: true`, and a reused key with
  a different body returns `409 Conflict`. Keys expire; there is no
  cross-workspace sharing. This applies to custom-object routes
  (`/rest/{customObject}`) too: their fallback handler is registered before the
  middleware layers, so idempotency, CSRF, body-size limits, CORS, tracing and
  correlation IDs wrap them exactly as they wrap the built-in objects
  (regression test `custom_object_upsert_honours_idempotency_key`).
- Upsert matches on record `id` only. A field marked `isUnique` in metadata is
  not used as a match key, so a counterpart that wants replay-safe upserts must
  send a stable `id` or an `Idempotency-Key`.

## E. Test commands and actual results

```bash
cargo fmt --all -- --check
CARGO_INCREMENTAL=0 cargo clippy --workspace --all-targets -- -D warnings
TEST_DATABASE_URL=postgres://$USER@127.0.0.1:5432/squid_crm_test \
  CARGO_INCREMENTAL=0 cargo test --workspace
TEST_DATABASE_URL=postgres://$USER@127.0.0.1:5432/squid_crm_test \
  ./scripts/smoke.sh
PYTHONPATH=python/src python3 -m unittest discover -s python/tests
```

Last verified result (2026-10-23):

- `cargo fmt --check`: passed.
- clippy with `-D warnings`: passed.
- tests: **87 passing** (22 API unit, 54 integration, 4 security, 5 auth, 2 DB).
- `cargo audit`: passed with a documented ignore for `RUSTSEC-2023-0071`;
  `rsa` is locked only by SQLx's optional MySQL driver and is not compiled or
  linked by this PostgreSQL-only build.
- `cargo deny check`: passed (advisories, licenses, bans, sources).
- `scripts/smoke.sh`: passed signup, API-key auth, REST create/update/list,
  metadata/frontend contract, unauthenticated 403 and API-key revocation.
- Webhook envelope/signature behavior is covered by
  `webhook_delivery_posts_record_events` with a live local HTTP receiver.
- Idempotent replay, conflict, tenant scoping and failed-request retry are
  covered by integration tests.
- Python package import check from PyPI: `squid_crm.__version__ == "0.3.0"`.
- Python client/adapter tests: 12 passing (`python3 -m unittest discover -s python/tests`).

Runnable reverse-ETL example:

```bash
SQUID_CRM_BASE_URL=http://127.0.0.1:3000 SQUID_CRM_API_KEY=... \
python3 examples/reverse_etl_person_sync.py <<'JSON'
{"email": "ada@example.com", "first_name": "Ada", "last_name": "Lovelace"}
JSON
```

Runnable webhook example:

```bash
SQUID_CRM_WEBHOOK_SECRET='the-webhook-secret' \
  python3 examples/webhook_receiver.py
# register a webhook at http://127.0.0.1:8099/hook for person.created
# then create a person through /rest/people or GraphQL createPerson
```

## F. Security, privacy and tenant isolation

- All workspace-scoped queries use a validated schema name derived from the
  workspace UUID; cross-workspace access tests exist.
- API keys are hashed at rest; data API rejects user access tokens.
- File URLs are HMAC-signed and expiring; plaintext file URLs are rejected.
- Webhook secrets are no longer transmitted in headers; consumers verify HMAC.
- Role capabilities and `VIEWS`/file flags are enforced; billing/SSO data is
  licence-excluded.
- Squid-CRM stores CRM PII by design. It does not decide consent; PyTagShield or
  another consent authority must gate what is sent to Squid-CRM or emitted onward.
- Webhook payloads can contain CRM PII. Consumers must apply their own
  destination-specific minimization and retention policy.
- Known gap: no field-level PII masking in webhook payloads and no consent
  metadata on event envelopes.

## G. Remaining gaps and blockers

- **No counterpart contracts verified live.** Sibling repositories and their
  OpenAPI/GraphQL schemas are not present in this workspace. The PyCustomerHub
  adapter encodes only the top-level fields documented in the audit and remains
  unverified until PyCustomerHub confirms its nested schema.
- **Idempotency**: header-bearing mutating requests are replay-safe, but
  counterparts must still be taught to send stable keys, and expired-key
  cleanup/retention is not automated.
- **Webhook delivery durability**: bounded in-process retries, a durable
  `core.webhook_deliveries` log, admin listing/replay and a background retry
  worker exist; ordering guarantees and a long-term retention policy remain
  open.
- **Event schema governance**: envelope v1 exists, but no shared schema registry
  or compatibility tests with PyCustomerHub.
- **Consent/PII**: Squid-CRM does not emit consent decisions or field-level
  minimization metadata.
- **Custom-object GraphQL**: generic JSON CRUD exists over GraphQL and REST;
  metadata-generated typed GraphQL schemas are not implemented.
- **S3 storage**: optional path-style S3-compatible storage now works alongside
  the PostgreSQL fallback; live-provider verification is environment-specific.
- **Jobs/cron/workflows/integrations**: the durable job queue supports
  maintenance, webhook replay and generic `http.request` jobs; workflow
  definitions, managed connectors and SSRF allowlisting are still missing.

Required counterpart decisions:

- PyCustomerHub/PyReverseETL should confirm envelope v1 and signature
  verification, or provide their canonical event schema.
- Reverse-ETL/audience consumers should define idempotency keys and retry
  semantics.
- PyTagShield should define whether consent decisions are attached to records,
  events, or both.

### What the workspace release needs from the other projects

Squid-CRM works with them as they are. These changes would carry its new data
further; none is made here.

| Project | Change | Until then |
| --- | --- | --- |
| PyCustomerHub | `squid_crm_source.rs` accepts `lead` and `activity` events | They are sent only to webhooks that name them |
| PyCustomerHub | Tie `opportunity` events to the contact's profile (the event carries `pointOfContactId`) | Deals stay on a profile of their own and cannot be used in an audience of people |
| PyOutreach | `src/squid.rs` passes on new person and opportunity fields (lifecycle stage, lead source, pipeline, stage name) | Journeys fed directly from Squid-CRM cannot branch on them |
| PyReverseETL | Allow `leadSource`, `lifecycleStage` and `industry` in the `squid-crm` destination | Use the webhook destination with `/rest/crm/records` |

## H. Compatibility and next steps

1. Agree idempotency-key generation and retry semantics with reverse-ETL and
   audience consumers; add scheduled expiry cleanup.
2. Harden the background retry worker with cross-instance claiming and ordering
   guarantees; keep envelope v1 and the existing manual replay stable.
3. Publish a JSON Schema for webhook envelope v1 and contract-test it against
   PyCustomerHub when its schema is available.
4. Add batch/upsert endpoints for reverse-ETL and audience sync.
5. Add consent/PII metadata only after PyTagShield defines the contract.
6. Consider generated GraphQL for custom objects separately; do not claim it
   until the static schema is replaced or augmented safely.
