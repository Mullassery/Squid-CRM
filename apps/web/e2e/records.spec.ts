import { readFile } from "node:fs/promises";
import { expect, test } from "./fixtures";

test("a person is created from the header, found by search and edited on the record page", async ({ page, api }) => {
  await page.goto("/dashboard");
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await page.getByRole("menuitem", { name: "Person" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("First name").fill("Ada");
  await dialog.getByLabel("Last name").fill("Lovelace");
  await dialog.getByLabel("Email", { exact: true }).fill("ada@example.com");
  await dialog.getByRole("button", { name: /^(Create|Save)/ }).first().click();
  await expect(page.getByRole("heading", { name: "Ada Lovelace" })).toBeVisible();

  await page.goto("/dashboard");
  await page.keyboard.press("ControlOrMeta+k");
  await page.getByRole("combobox", { name: "Search everything" }).fill("lovelace");
  await page.getByRole("option", { name: /Ada Lovelace/ }).click();
  await expect(page.getByRole("heading", { name: "Ada Lovelace" })).toBeVisible();

  // A note goes on the timeline and stays after a reload.
  await page.getByRole("button", { name: /^Note/ }).or(page.getByRole("tab", { name: /^Note/ })).first().click();
  await page.locator(".composer textarea").first().fill("Prefers calls in the morning");
  await page.locator(".composer").getByRole("button", { name: /^(Add|Save|Log)/ }).click();
  await expect(page.locator(".timeline")).toContainText("Prefers calls in the morning");
  await page.reload();
  await expect(page.locator(".timeline")).toContainText("Prefers calls in the morning");
  const id = page.url().split("/").pop();
  const notes = await api.get(`/rest/crm/records/person/${id}/associations`);
  expect(JSON.stringify(notes)).toContain("note");
});

test("a list is filtered, sorted, saved as a view and edited inline", async ({ page, api }) => {
  for (const [firstName, jobTitle] of [["Ann", "Engineer"], ["Bob", "Designer"], ["Cleo", "Engineer"]]) {
    await api.create("person", { firstName, lastName: "Test", jobTitle, email: `${firstName.toLowerCase()}@example.com` });
  }
  await page.goto("/objects/people");
  const rows = page.locator("table.records tbody tr");
  await expect(rows).toHaveCount(3);

  await page.getByRole("button", { name: "Filter", exact: true }).click();
  await page.getByRole("button", { name: /Add (condition|filter)/ }).first().click();
  const rule = page.locator(".filter-rule").first();
  await rule.locator("select").first().selectOption("jobTitle");
  await rule.locator("input").fill("Engineer");
  await expect(rows).toHaveCount(2);

  await page.getByRole("button", { name: "Save as view" }).click();
  await page.getByRole("dialog").getByLabel("Name").fill("Engineers");
  await page.getByRole("dialog").getByRole("button", { name: /^Save/ }).click();
  await expect(page.getByRole("tab", { name: "Engineers" })).toHaveAttribute("aria-selected", "true");
  await page.reload();
  await expect(page.getByRole("tab", { name: "Engineers" })).toHaveAttribute("aria-selected", "true");
  await expect(rows).toHaveCount(2);

  await page.getByRole("button", { name: "Edit Job title of Ann Test" }).click({ force: true });
  await page.locator("td.editing input").fill("Architect");
  await page.keyboard.press("Enter");
  // No longer an engineer, so no longer in this view.
  await expect(rows).toHaveCount(1);
  await page.getByRole("tab", { name: /^All/ }).click();
  await expect(page.getByRole("row", { name: /Ann Test/ })).toContainText("Architect");
});

test("selected records are archived and restored", async ({ page, api }) => {
  await api.create("company", { name: "Acme" });
  await api.create("company", { name: "Globex" });
  await page.goto("/objects/companies");
  await page.getByRole("checkbox", { name: "Select Acme" }).check();
  await page.locator(".bulk-bar").getByRole("button", { name: "Archive" }).click();
  const confirm = page.getByRole("dialog");
  if (await confirm.isVisible()) await confirm.getByRole("button", { name: "Archive" }).click();
  await expect(page.getByRole("link", { name: "Acme" })).toHaveCount(0);
  await page.getByRole("checkbox", { name: "Archived" }).check();
  await page.getByRole("checkbox", { name: "Select Acme" }).check();
  await page.locator(".bulk-bar").getByRole("button", { name: "Restore" }).click();
  await expect(page.getByText("1 restored.")).toBeVisible();
  await page.getByRole("checkbox", { name: "Archived" }).uncheck();
  await expect(page.getByRole("link", { name: "Acme" })).toBeVisible();
});

test("a CSV file is imported and exported again", async ({ page, api }) => {
  await api.create("company", { name: "Navy" });
  await page.goto("/objects/people");
  await page.getByRole("button", { name: "Import" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.locator("input[type=file]").setInputFiles({
    name: "people.csv", mimeType: "text/csv",
    buffer: Buffer.from("First name,Last name,Email,Company\nGrace,Hopper,grace@example.com,Navy\nAlan,Turing,alan@example.com,\n"),
  });
  await dialog.getByRole("button", { name: /(Check|Preview|Continue)/ }).first().click();
  await dialog.getByRole("button", { name: /^Import/ }).click();
  await expect(page.getByRole("link", { name: "Grace Hopper" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("row", { name: /Grace Hopper/ })).toContainText("Navy");
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "Export" }).click();
  const csv = await readFile(await (await download).path(), "utf8");
  expect(csv).toContain("grace@example.com");
  expect(csv).toContain("Turing");
  expect(csv).toContain("Navy");
});
