import { randomUUID } from "node:crypto";
import { test as base, expect, type Page } from "@playwright/test";

export interface Api {
  get: (path: string) => Promise<any>; // eslint-disable-line @typescript-eslint/no-explicit-any
  send: (method: "POST" | "PATCH" | "PUT" | "DELETE", path: string, data?: unknown) => Promise<any>; // eslint-disable-line @typescript-eslint/no-explicit-any
  create: (object: string, values: Record<string, unknown>) => Promise<{ id: string; title: string }>;
}

/** A browser signed in to a new workspace, and its API for setup and checks. */
export const test = base.extend<{ page: Page; api: Api; errors: string[] }>({
  errors: async ({}, provide) => provide([]),
  page: async ({ page, baseURL, errors }, provide) => {
    page.on("pageerror", (error) => errors.push(String(error)));
    page.on("console", (message) => {
      // A refused request is logged by the browser; the tests check what the page says about it.
      if (message.type() === "error" && !message.text().startsWith("Failed to load resource")) errors.push(message.text());
    });
    const response = await page.request.post("/api/auth/signup", {
      headers: { origin: baseURL! },
      data: { email: `e2e-${randomUUID()}@example.com`, password: randomUUID(), workspaceName: "Browser tests" },
    });
    expect(response.status(), await response.text()).toBe(201);
    await provide(page);
    expect(errors, "errors in the browser console").toEqual([]);
  },
  api: async ({ page, baseURL }, provide) => {
    const call = async (method: string, path: string, data?: unknown) => {
      const response = await page.request.fetch(`/api${path}`, { method, data, headers: { origin: baseURL! } });
      expect(response.ok(), `${method} ${path}: ${response.status()} ${await response.text()}`).toBe(true);
      const text = await response.text();
      return text ? JSON.parse(text) : null;
    };
    await provide({
      get: (path) => call("GET", path),
      send: call,
      create: async (object, { stageId, ...values }) => {
        const record = await call("POST", `/rest/crm/records/${object}`, values);
        if (stageId) await call("POST", `/rest/crm/opportunities/${record.id}/move`, { stageId });
        return record;
      },
    });
  },
});

export { expect };
