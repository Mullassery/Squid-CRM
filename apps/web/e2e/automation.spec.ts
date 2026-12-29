import { expect, test } from "./fixtures";

test("a rule is built in settings, works on a new lead and shows its run", async ({ page, api }) => {
  await page.goto("/settings/automations");
  await page.getByRole("button", { name: "New rule" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill("Answer web leads");
  await dialog.getByRole("group", { name: "Members" }).getByRole("button").first().click();
  await dialog.getByLabel("First answer due within, minutes").fill("30");
  await dialog.getByRole("button", { name: "Add condition" }).click();
  await dialog.getByLabel("Field", { exact: true }).selectOption({ label: "Lead source" });
  await dialog.getByRole("textbox").last().fill("Web");
  await dialog.getByRole("button", { name: "Add action" }).click();
  await dialog.getByLabel("Title").fill("Call {record}");
  await dialog.getByRole("button", { name: "Save rule" }).click();
  const row = page.getByRole("row", { name: /Answer web leads/ });
  await expect(row).toContainText("Assign it, Create a task");

  const lead = await api.create("lead", { firstName: "Katherine", leadSource: "Website" });
  await expect.poll(async () => (await api.get(`/rest/crm/records/lead/${lead.id}`)).fields.respondBy, { timeout: 20_000 }).toBeTruthy();
  await page.goto(`/objects/leads/${lead.id}`);
  await expect(page.getByText(/The first answer is due/)).toBeVisible();
  await expect(page.getByRole("region", { name: "Open tasks" })).toContainText("Call Katherine");
  await expect(page.getByRole("region", { name: "Timeline" })).toContainText("Automation");
  await page.getByRole("tab", { name: "Call" }).click();
  await page.getByRole("textbox", { name: "Title" }).fill("Spoke");
  await page.getByRole("button", { name: "Log call" }).click();
  await expect(page.getByText(/The first answer is due/)).toHaveCount(0);

  await page.goto("/settings/automations");
  await row.getByRole("button", { name: /ago|now|minute/ }).click();
  await expect(page.getByRole("dialog")).toContainText("succeeded");
});

test("leads are scored and say why", async ({ page, api }) => {
  const lead = await api.create("lead", { firstName: "Dorothy", email: "dorothy@example.com" });
  await page.goto("/settings/lead-scoring");
  await page.getByRole("button", { name: "Add rule" }).click();
  await page.getByLabel("Reason shown on the lead").fill("Has an address");
  await page.getByLabel("Points").fill("35");
  await page.getByRole("button", { name: "Save and score all leads" }).click();
  await expect(page.getByText("Saved. 1 lead changed.")).toBeVisible();
  await page.goto(`/objects/leads/${lead.id}`);
  const score = page.getByRole("region", { name: "Score" });
  await expect(score).toContainText("35");
  await expect(score).toContainText("Has an address");
});

test("a visitor sends a web form and becomes a lead with consent", async ({ page, api, browser, baseURL }) => {
  await page.goto("/settings/forms");
  await page.getByRole("button", { name: "New form" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name, for you").fill("Contact page");
  await dialog.getByLabel("Address of your privacy notice").fill("https://acme.example/privacy");
  await dialog.getByLabel("Text of the consent box").fill("Send me news by email");
  await dialog.getByRole("button", { name: "Marketing email" }).click();
  await expect(dialog.getByLabel("Must be ticked to send")).toBeDisabled();
  await dialog.getByRole("button", { name: "Save form" }).click();
  await page.getByRole("button", { name: "Share" }).click();
  const address = await page.getByRole("dialog").locator(".code-block").first().textContent();
  expect(address).toContain(`${baseURL}/f/`);

  const visitor = await browser.newContext();
  const form = await visitor.newPage();
  await form.goto(address!);
  await expect(form.getByRole("link", { name: "Privacy notice" })).toBeVisible();
  const consent = form.getByLabel("Send me news by email");
  await expect(consent).not.toBeChecked();
  await form.getByLabel("Name").fill("Annie");
  await form.getByLabel("Email", { exact: false }).first().fill("annie@example.com");
  await consent.check();
  await form.waitForTimeout(2500);
  await form.getByRole("button", { name: "Send" }).click();
  await expect(form.getByRole("status")).toContainText("We will be in touch");
  await visitor.close();

  const { records } = await api.get("/rest/crm/fields/lead").then(() => api.send("POST", "/rest/crm/query/lead", {}));
  expect(records).toHaveLength(1);
  await page.goto(`/objects/leads/${records[0].id}`);
  await expect(page.getByRole("region", { name: "Consent from web forms" })).toContainText("Agreed");
  await expect(page.getByRole("region", { name: "Timeline" })).toContainText("Web form");
});

test("a provider reports a call to the person with the number", async ({ page, api, request }) => {
  const person = await api.create("person", { firstName: "Mae", phone: "+1 415 555 0199" });
  await page.goto("/settings/channels");
  await page.getByRole("button", { name: "New connection" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Provider").selectOption("Twilio Voice");
  await expect(dialog.getByLabel("Keep links to recordings")).not.toBeChecked();
  await dialog.getByRole("button", { name: "Save connection" }).click();
  const shown = page.getByRole("dialog", { name: "Set up your provider" });
  await expect(shown.locator(".code-block")).toHaveCount(2);
  const [address, token] = await shown.locator(".code-block").allTextContents();
  const reply = await request.post(address, {
    headers: { "X-Squid-Token": token },
    form: { CallSid: "CA1", Direction: "inbound", From: "+14155550199", To: "+14155550100", CallStatus: "completed", CallDuration: "95", RecordingUrl: "https://example.com/r" },
  });
  expect(await reply.json()).toMatchObject({ matched: 1 });
  await page.goto(`/objects/people/${person.id}`);
  const timeline = page.getByRole("region", { name: "Timeline" });
  await expect(timeline).toContainText("Incoming call");
  await expect(timeline.getByRole("link", { name: "Recording" })).toHaveCount(0);
});
