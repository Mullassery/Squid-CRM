import { defineConfig } from "@playwright/test";

const API = 3910;
const WEB = 3911;
const origin = `http://localhost:${WEB}`;

/**
 * The tests drive the built application against a real server and database:
 * `cargo build -p squid-crm-server && npm run build && npm run test:e2e`.
 * E2E_DATABASE_URL names an existing PostgreSQL database; every test signs up
 * its own workspace in it.
 */
export default defineConfig({
  testDir: "e2e",
  timeout: 45_000,
  expect: { timeout: 10_000 },
  workers: 3,
  fullyParallel: true,
  forbidOnly: Boolean(process.env.CI),
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }]] : "list",
  use: { baseURL: origin, trace: "retain-on-failure", timezoneId: "Europe/Berlin", locale: "en-GB", viewport: { width: 1440, height: 900 } },
  webServer: [
    {
      command: "../../target/debug/squid-crm-server",
      url: `http://127.0.0.1:${API}/healthz`,
      env: {
        DATABASE_URL: process.env.E2E_DATABASE_URL ?? "postgres://postgres:postgres@127.0.0.1:5432/squid_crm_test",
        APP_SECRET: "browser-test-secret-at-least-32-characters",
        BIND_ADDR: `127.0.0.1:${API}`,
        FRONTEND_URL: origin,
        RUST_LOG: "warn",
      },
    },
    { command: `npx next start -p ${WEB}`, url: `${origin}/signin`, env: { BACKEND_URL: `http://127.0.0.1:${API}` } },
  ],
});
