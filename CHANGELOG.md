# Changelog

All notable changes to this project are documented here. The format is based
on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Changed

- The project is referred to by its repository name, Squid-CRM, throughout.
  The Rust crates are renamed `squid-*` → `squid-crm-*` (`squid-crm-api`,
  `squid-crm-auth`, `squid-crm-core`, `squid-crm-db`, `squid-crm-server`) and
  the server binary is now **`squid-crm-server`** (was `squid-server`); the
  Dockerfile and docker-compose file use the new name. Update any service
  definitions that start `squid-server` directly.
- Unchanged for compatibility: the `SQUID_*` environment variables, HTTP
  header and cookie names, database columns, and the Python SDK's
  `SquidClient` / `SquidError` classes.
