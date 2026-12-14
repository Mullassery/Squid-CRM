# Changelog

All notable changes to this project are documented here. The format is based
on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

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
