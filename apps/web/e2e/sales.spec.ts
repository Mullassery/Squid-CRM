import { expect, test } from "./fixtures";

const money = (amount: number) => ({ amountMicros: amount * 1_000_000, currencyCode: "EUR" });

test("a lead becomes a person, a company and a deal", async ({ page, api }) => {
  const lead = await api.create("lead", { firstName: "Mary", lastName: "Jackson", email: "mary@example.com", companyName: "Langley" });
  await page.goto(`/objects/leads/${lead.id}`);
  await page.getByRole("button", { name: "Convert lead" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel("Create Langley")).toBeChecked();
  await dialog.getByLabel("Name", { exact: true }).fill("Wind tunnel");
  await dialog.getByRole("button", { name: "Convert", exact: true }).click();
  await expect(page.locator(".alert.success")).toBeVisible();
  await expect(page.getByRole("button", { name: "Convert lead" })).toHaveCount(0);
  await page.getByRole("link", { name: "Wind tunnel" }).first().click();
  await expect(page.getByRole("heading", { name: "Wind tunnel" })).toBeVisible();
  await expect(page.locator("[data-part=details]")).toContainText("Langley");
});

test("a deal is dragged to another stage, and a stage can ask for details first", async ({ page, api }) => {
  const [pipeline] = (await api.get("/rest/crm/pipelines")).pipelines;
  const [first, second, third] = pipeline.stages;
  await api.send("PATCH", `/rest/crm/stages/${third.id}`, { requiredFields: ["closeDate"] });
  const deal = await api.create("opportunity", { name: "Big deal", amount: money(5000), stageId: first.id });
  await page.goto("/pipelines");
  const column = (name: string) => page.getByRole("region", { name, exact: true });
  const card = page.locator(`[data-deal="${deal.id}"]`);
  await expect(column(first.name)).toContainText("Big deal");
  await card.dragTo(column(second.name));
  await expect(column(second.name)).toContainText("Big deal");
  await expect(page.getByText(`Big deal moved to ${second.name}.`)).toBeVisible();
  await page.reload();
  await expect(column(second.name)).toContainText("Big deal");

  await card.dragTo(column(third.name));
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Close date").fill("2031-05-01");
  await dialog.getByRole("button", { name: "Move deal" }).click();
  await expect(column(third.name)).toContainText("Big deal");

  // The same without a mouse.
  await page.getByLabel("Move Big deal to").selectOption({ label: first.name });
  await expect(page.getByText(`Big deal moved to ${first.name}.`)).toBeVisible();
  await expect(column(first.name)).toContainText("Big deal");
  const { history } = await api.get(`/rest/crm/opportunities/${deal.id}/history`);
  expect(history.map((h: { to: string }) => h.to).sort()).toEqual([first.name, first.name, second.name, third.name].sort());
});

test("pipelines and stages are set up in settings", async ({ page }) => {
  await page.goto("/settings/pipelines");
  await page.getByLabel("Name of the new pipeline").fill("Renewals");
  await page.getByRole("button", { name: "Create pipeline" }).click();
  const section = page.getByRole("region", { name: "Renewals" });
  await section.getByRole("button", { name: "Stage", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill("Legal review");
  await dialog.getByLabel("Probability, %").fill("65");
  await dialog.getByLabel("Amount").check();
  await dialog.getByRole("button", { name: "Save" }).click();
  const row = section.getByRole("row", { name: /Legal review/ });
  await expect(row).toContainText("65%");
  await expect(row).toContainText("Amount");
  const names = () => section.locator("tbody tr td:first-child").allTextContents();
  const before = await names();
  await section.getByRole("button", { name: "Move Legal review up" }).click();
  await expect.poll(async () => (await names()).indexOf("Legal review")).toBe(before.indexOf("Legal review") - 1);
  await section.getByRole("button", { name: "Delete Legal review" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Delete stage" }).click();
  await expect(row).toHaveCount(0);
});

test("forecast and reports count the records", async ({ page, api }) => {
  const [pipeline] = (await api.get("/rest/crm/pipelines")).pipelines;
  const open = pipeline.stages.find((s: { kind: string }) => s.kind === "OPEN");
  const won = pipeline.stages.find((s: { kind: string }) => s.kind === "WON");
  const soon = new Date(Date.now() + 40 * 86_400_000).toISOString();
  await api.create("opportunity", { name: "Expected", amount: money(1000), stageId: open.id, closeDate: soon });
  const deal = await api.create("opportunity", { name: "Closed", amount: money(700), stageId: open.id, closeDate: soon });
  await api.send("POST", `/rest/crm/opportunities/${deal.id}/move`, { stageId: won.id });
  await page.goto("/forecast");
  await expect(page.locator(".highlights")).toContainText("€1,000");
  await page.goto("/reports");
  await expect(page.getByRole("region", { name: "Won revenue" })).toContainText("€700");
  await expect(page.getByRole("region", { name: "Funnel" })).toContainText("2 created · 1 won");
  await page.getByRole("region", { name: "Funnel" }).getByRole("button", { name: "Show table" }).click();
  await expect(page.getByRole("region", { name: "Funnel" }).getByRole("table")).toBeVisible();
});
