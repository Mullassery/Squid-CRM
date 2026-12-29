import { randomUUID } from "node:crypto";
import { expect, test } from "./fixtures";

test("dashboard widgets are rearranged, removed and kept", async ({ page }) => {
  await page.goto("/dashboard");
  const order = () => page.locator("[data-widget]").evaluateAll((all) => all.map((w) => (w as HTMLElement).dataset.widget));
  await expect(page.locator("[data-widget=pipeline]")).toBeVisible();
  expect((await order())[0]).toBe("pipeline");
  await page.getByRole("button", { name: "Customise" }).click();
  await page.locator("[data-widget=tasks]").dragTo(page.locator("[data-widget=pipeline]"));
  await expect.poll(async () => (await order())[0]).toBe("tasks");
  await page.getByRole("button", { name: "Remove Contacts" }).click();
  const saved = await order();
  await page.waitForLoadState("networkidle");
  await page.reload();
  await expect(page.locator("[data-widget=tasks]")).toBeVisible();
  expect(await order()).toEqual(saved);
});

test("a task is created, shows up as overdue and is completed", async ({ page, api }) => {
  const { memberId } = await api.get("/rest/crm/config");
  await api.create("task", { title: "Call back", assigneeId: memberId, dueAt: "2024-01-05T09:00:00Z" });
  await page.goto("/tasks");
  await expect(page.getByRole("region", { name: "Overdue" })).toContainText("Call back");
  await page.getByRole("button", { name: "Notifications: 1" }).click();
  await expect(page.getByRole("region", { name: "Notifications" })).toContainText("Call back");
  await page.keyboard.press("Escape");
  await page.getByRole("checkbox", { name: "Complete Call back" }).click();
  await expect(page.getByText("No open tasks")).toBeVisible();
  await expect(page.getByRole("button", { name: "Notifications: 0" })).toBeVisible();
});

test("a meeting is planned in the calendar", async ({ page, api }) => {
  await api.create("person", { firstName: "Katherine", lastName: "Johnson" });
  await page.goto("/calendar");
  await page.getByRole("button", { name: "Plan a meeting", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Record").fill("Katherine");
  await dialog.getByText("Katherine Johnson").first().click();
  await dialog.getByLabel(/^(Title|Subject)/).fill("Orbit review");
  await dialog.getByRole("button", { name: /^(Log|Save|Add)/ }).click();
  await expect(page.locator(".cal-entry.meeting")).toContainText("Orbit review");
});

test("duplicates are merged", async ({ page, api }) => {
  const { id: companyId } = await api.create("company", { name: "Langley" });
  await api.create("person", { firstName: "Dorothy", lastName: "Vaughan", companyId, email: "dorothy@example.com" });
  await api.create("person", { firstName: "Dorothy", lastName: "Vaughan", companyId, jobTitle: "Lead" });
  await page.goto("/data-quality");
  const section = page.getByRole("region", { name: "Possible duplicate people" });
  await section.getByRole("button", { name: "Merge" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Merge" }).click();
  await expect(section).toContainText("No duplicate people found");
  const left = await api.send("POST", "/rest/crm/query/person", { columns: ["email", "jobTitle"] });
  expect(left.records).toHaveLength(1);
  expect(left.records[0]).toMatchObject({ email: "dorothy@example.com", jobTitle: "Lead" });
});

test("messages reported by PyOutreach are tracked on the contact", async ({ page, api }) => {
  const person = await api.create("person", { firstName: "Mae", lastName: "Jemison", email: "mae@example.com" });
  const message = { message_id: randomUUID(), customer_id: person.id, channel: "email", template: "Spring news" };
  await api.send("POST", "/rest/crm/ingest/pyoutreach/messages", [
    { ...message, event_id: randomUUID(), event_name: "message.sent", occurred_at: "2026-05-01T09:00:00Z" },
    { ...message, event_id: randomUUID(), event_name: "message.opened", occurred_at: "2026-05-01T10:00:00Z" },
  ]);
  await page.goto("/communications");
  await expect(page.locator(".timeline")).toContainText("Spring news");
  await page.getByRole("tab", { name: "By contact" }).click();
  await page.getByRole("link", { name: "Mae Jemison" }).click();
  await expect(page).toHaveURL(new RegExp(person.id));
  await expect(page.locator(".timeline")).toContainText("Spring news");
  await expect(page.locator(".highlights")).toContainText("Campaign emails sent1");
});

test("an audience is defined and lists its members", async ({ page, api }) => {
  await api.create("person", { firstName: "Ann", lastName: "One", jobTitle: "Engineer" });
  await api.create("person", { firstName: "Bob", lastName: "Two", jobTitle: "Designer" });
  await page.goto("/audiences");
  await page.getByRole("button", { name: "New audience" }).first().click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name", { exact: true }).fill("Engineers");
  await dialog.getByLabel("Field").selectOption("JobTitle");
  await dialog.getByLabel("Value").fill("engineer");
  await dialog.getByRole("button", { name: "Create audience" }).click();
  await page.getByRole("button", { name: "Members" }).click();
  const drawer = page.getByRole("dialog");
  await expect(drawer).toContainText("1 member");
  await expect(drawer).toContainText("Ann One");
  await drawer.getByRole("button", { name: "Create CSV snapshot" }).click();
  await expect(drawer.getByRole("link", { name: "Download" })).toBeVisible();
});

test("dark theme is remembered", async ({ page }) => {
  await page.goto("/dashboard");
  await page.getByRole("button", { name: "Account" }).click();
  await page.getByLabel("Theme").selectOption("dark");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
});

test("a custom object has a list and a record page", async ({ page, api }) => {
  await api.send("POST", "/metadata", {
    query: "mutation($input: CreateOneObjectInput!) { createOneObject(input: $input) { id } }",
    variables: { input: { object: { nameSingular: "contract", namePlural: "contracts", labelSingular: "Contract", labelPlural: "Contracts" } } },
  });
  await page.goto("/dashboard");
  await page.getByRole("link", { name: "Contracts" }).click();
  await page.getByRole("button", { name: "New contract" }).first().click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel(/^Name/).fill("Framework 2031");
  await dialog.getByRole("button", { name: /^(Create|Save)/ }).first().click();
  await page.goto("/custom/contract");
  await page.getByRole("link", { name: "Framework 2031" }).click();
  await expect(page.getByRole("heading", { name: "Framework 2031" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Timeline" })).toBeVisible();
});

test("members who may only read are not offered changes", async ({ page, api }) => {
  // The server enforces this too (tests/crm.rs); here only what the page offers.
  const person = await api.create("person", { firstName: "Read", lastName: "Only" });
  const deal = await api.create("opportunity", { name: "Fixed" });
  await page.route("**/api/rest/crm/config", async (route) => {
    const body = await (await route.fetch()).json();
    await route.fulfill({ json: { ...body, can: { read: true, update: false, archive: false, destroy: false, shareViews: false, configure: false } } });
  });
  await page.goto(`/objects/people/${person.id}`);
  await expect(page.getByRole("heading", { name: "Read Only" })).toBeVisible();
  await expect(page.getByRole("button", { name: /^(Create$|Archive|Add$|Save)/ })).toHaveCount(0);
  await page.goto("/objects/people");
  await expect(page.getByRole("link", { name: "Read Only" })).toBeVisible();
  await expect(page.getByRole("button", { name: /^(New person|Import|Edit )/ })).toHaveCount(0);
  await page.goto("/pipelines");
  await expect(page.locator(`[data-deal="${deal.id}"]`)).toHaveAttribute("draggable", "false");
  await expect(page.getByLabel("Move Fixed to")).toHaveCount(0);
});

test("someone is invited, joins with the link and is removed", async ({ page, browser, baseURL }) => {
  const email = `invited-${Date.now()}@example.com`;
  await page.goto("/settings/members");
  await page.getByRole("button", { name: "Invite" }).click();
  await page.getByLabel("Email").fill(email);
  await page.getByRole("button", { name: "Create link" }).click();
  const link = await page.getByRole("textbox", { name: "Invitation link" }).inputValue();
  expect(link).toContain(`${baseURL}/invite#`);

  const guest = await (await browser.newContext({ baseURL })).newPage();
  await guest.goto(link);
  await expect(guest.getByRole("heading", { name: "Join Browser tests" })).toBeVisible();
  await guest.getByLabel("Password").fill("a-long-enough-password");
  await guest.getByRole("button", { name: "Join" }).click();
  await expect(guest).toHaveURL(/dashboard/);
  await guest.goto("/settings/members");
  await expect(guest.getByText(email).first()).toBeVisible();
  await expect(guest.getByRole("button", { name: /Invite|Remove/ })).toHaveCount(0);

  for (const path of ["/settings/api-keys", "/settings/webhooks"]) {
    await guest.goto(path);
    await expect(guest.locator(".alert").first()).toBeVisible();
    await expect(guest.getByRole("button", { name: /^New / })).toHaveCount(0);
  }

  await page.reload();
  await page.getByRole("button", { name: `Remove ${email}` }).click();
  await page.getByRole("button", { name: "Remove member" }).click();
  await expect(page.getByText(`${email} no longer has access.`)).toBeVisible();
  await guest.goto("/dashboard");
  await expect(guest).toHaveURL(/signin/);
  await guest.context().close();
});

const PAGES = ["/dashboard", "/objects/people", "/objects/leads", "/objects/notes", "/pipelines", "/forecast", "/activities", "/tasks", "/calendar", "/communications", "/audiences", "/reports", "/data-quality", "/files", "/search?q=ann", "/settings", "/settings/members", "/settings/pipelines", "/settings/automations", "/settings/lead-scoring", "/settings/forms", "/settings/channels", "/settings/metadata"];

for (const [name, width] of [["phone", 375], ["tablet", 820], ["desktop", 1440]] as const) {
  // Two halves, which run side by side.
  for (const half of [0, 1]) test(`every page fits a ${name}, part ${half + 1}`, async ({ page, api }) => {
    test.setTimeout(240_000);
    const person = await api.create("person", { firstName: "Ann", lastName: "Example", email: "ann@example.com" });
    const deal = await api.create("opportunity", { name: "A deal with a rather long name", amount: { amountMicros: 1_234_567_000_000, currencyCode: "EUR" } });
    await page.setViewportSize({ width, height: 800 });
    const paths = [...PAGES, `/objects/people/${person.id}`, `/objects/opportunities/${deal.id}`];
    for (const path of paths.filter((_, i) => i % 2 === half)) {
      await page.goto(path);
      await page.waitForLoadState("networkidle");
      await expect(page.getByRole("heading").first(), path).toBeVisible();
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
      expect(overflow, `${path} is wider than the screen`).toBeLessThanOrEqual(0);
    }
    if (width < 840) {
      await page.getByRole("button", { name: "Open navigation" }).click();
      await page.getByRole("link", { name: "Tasks" }).click();
      await expect(page).toHaveURL(/\/tasks$/);
    }
  });
}
