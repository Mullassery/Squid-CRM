# Web Client

The Squid-CRM web client lives in `apps/web`. It is a Next.js (App Router)
application written in strict TypeScript and served independently from the Rust
API.

## Quick start

```bash
cd apps/web
npm install
npm run dev
```

Open <http://localhost:3001>. The browser calls the Next.js app at `/api/*`,
which proxies to the Rust server at `BACKEND_URL` (default
`http://localhost:3000`).

```bash
# .env.local
BACKEND_URL=http://localhost:3000
```

## Authentication

- Sign in and sign up call `POST /auth/signin` and `POST /auth/signup` through
  the proxy.
- The server sets an HttpOnly `squid-crm-session` cookie on the web origin.
- `src/proxy.ts` redirects unauthenticated visitors to `/signin` and signed-in
  visitors away from `/signin` and `/signup`.
- `useSession` loads `GET /rest/me` and exposes the user, workspace and role.
- Sign out calls `POST /auth/signout` and clears the cookie.

User access tokens are not stored in the browser. Sessions are cookie-based.

## Routes

| Route | Purpose |
| --- | --- |
| `/dashboard` | Home: widgets each member can rearrange |
| `/pipelines` | Board: drag deals, or move them with the list on each card |
| `/forecast`, `/reports` | Expected revenue; funnel, won revenue, time in stage, leads, owners, activity |
| `/tasks`, `/calendar`, `/activities` | Task queues; meetings, deadlines and close dates; workspace timeline |
| `/communications` | Logged emails and PyOutreach messages, by message or contact |
| `/audiences` | Audiences, their members and snapshots |
| `/data-quality` | Checks and duplicate merging |
| `/search` | Search across all objects |
| `/objects/[object]` | List: filters, views, columns, grouping, inline and bulk edits, CSV |
| `/objects/[object]/new` | Create a standard record |
| `/objects/[object]/[id]` | Record: properties, timeline, related records and tasks; lead conversion, deal stages |
| `/objects/[object]/[id]/edit` | Form with every field of a standard record |
| `/custom/[object]` | List, as above |
| `/custom/[object]/new` | Create a custom-object record |
| `/custom/[object]/[id]` | Record, as above |
| `/custom/[object]/[id]/edit` | Form with every field of a custom record |
| `/files` | Upload files through signed URLs |
| `/settings` | Workspace overview and connection |
| `/settings/members` | Members and role assignment |
| `/settings/roles` | Custom roles, capabilities and permission flags |
| `/settings/api-keys` | API-key creation, token generation and revocation |
| `/settings/webhooks` | Webhook CRUD and delivery replay |
| `/settings/pipelines` | Pipelines, stages, probabilities and required fields |
| `/settings/automations`, `/settings/lead-scoring` | Rules and their runs; scoring rules |
| `/settings/forms`, `/settings/channels` | Web forms; phone and messaging providers |
| `/f/[id]` | A web form as visitors see it, without signing in |
| `/settings/metadata` | Objects, fields and indexes |
| `/settings/views` | Saved views and field visibility |
| `/settings/data` | Custom-object overview |
| `/settings/jobs` | Durable job queue |
| `/settings/console` | GraphQL console for advanced operations |
| `/settings/profile` | Account, session and client configuration |

Standard objects are leads, people, companies, opportunities, tasks and notes.
Task and note targets keep their plain tables. Custom objects appear automatically in the sidebar.

## Data layer

| File | Responsibility |
| --- | --- |
| `src/lib/api.ts` | REST client, error envelope parsing, CSV import/export, signed uploads |
| `src/lib/crm.ts` | Types and client for [`/rest/crm`](./crm-api.md), formatting of money, dates and values |
| `src/hooks/useCrm.tsx` | What the member may do, favourites, recent records, messages to the user, field catalogues |
| `src/lib/graphql.ts` | GraphQL client, queries, mutations and fragments |
| `src/lib/types.ts` | API and domain types |
| `src/lib/resources.ts` | Standard-object field definitions, form serialization and payload builders |
| `src/lib/record-values.ts` | Reads flattened form keys from nested API records |
| `src/hooks/useSession.tsx` | Session context and auth actions |
| `src/hooks/useAsyncData.ts` | Loading/error/reload state for API calls |
| `src/hooks/useLookups.tsx` | Cached relation labels for people, companies, opportunities, tasks, notes and members |

Lists, records, boards and reports use `/rest/crm`; the full forms use
`/rest/{object}`; search uses GraphQL, and settings the `/metadata` GraphQL
endpoint. Lists, forms, filters and CSV mapping are built from the field
catalogue, so a new custom field needs no change here.

## Components

- `app-shell.tsx`, `command-search.tsx`, `notifications.tsx`: navigation, search
  (⌘K or Ctrl+K), quick create, what is due.
- `records-view.tsx`, `filter-builder.tsx`, `import-dialog.tsx`: lists.
- `record-workspace.tsx`, `record-panels.tsx`, `timeline.tsx`,
  `convert-dialog.tsx`, `stage-dialog.tsx`: the record page.
- `lead-panels.tsx`, `assist.tsx`: score, deadline and consent; AI summary and
  filter, shown only if the server has a provider.
- `fields.tsx`, `record-dialog.tsx`: show and edit a value of any kind.
- `charts.tsx`: bar charts with a table view.
- `ui.tsx`: buttons, badges, dialogs, drawers, alerts and empty states. Dialogs
  keep the focus and return it.
- `record-table.tsx`, `record-form.tsx`, `custom-record-form.tsx`, `legacy/`: the
  full forms and link tables.

## Design

Styles live in `src/app/globals.css`; there is no CSS framework. Colours are
variables with a light and a dark set. `data-theme` on `<html>` picks one: a
small script sets it before the first paint from the member's choice (kept in
`localStorage`) or the system. Use the variables, never a literal colour, or the
dark theme breaks.

Below 840 px the navigation is a drawer and the calendar a list of days; below
1180 px the record page shows one column at a time.

## Checks

```bash
cd apps/web
npm run typecheck
npm run lint
npm run build
# or all three
npm run check
```

Browser tests (Playwright) drive the built application against a real server and
database. Each test signs up its own workspace.

```bash
cargo build -p squid-crm-server          # in the repository root
npx playwright install chromium          # once
E2E_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/squid_crm_test \
  npm run test:e2e                       # after npm run build
```

## Configuration reference

| Variable | Default | Purpose |
| --- | --- | --- |
| `BACKEND_URL` | `http://localhost:3000` | Server-side proxy target |
| `NEXT_PUBLIC_API_BASE_URL` | `/api` | Browser API prefix |
| `PORT` | `3001` | `npm run dev` / `npm start` port |

## Known gaps

- Invitations are links an administrator passes on; the server sends no mail.
- File listing is not exposed by the API; the files page shows uploads from the
  current session.
- There is no workspace switcher: the API resolves a user to one workspace.
- Mail and calendars of other providers are not connected; meetings and emails
  are logged by hand or arrive from PyOutreach.
- Advanced view filter/sort/group mutations and some metadata edges are exposed
  through the GraphQL console rather than dedicated forms.
