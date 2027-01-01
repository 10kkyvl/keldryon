"use strict";

const assert = require("node:assert/strict");
const { chromium } = require("playwright");
const { key, player, expected } = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
const url = "http://127.0.0.1:" + process.argv[2] + "/console/";

async function exercise(browser) {
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", () => errors.push("script error"));
  page.setDefaultTimeout(5000);
  const get = id => page.locator("#" + id);
  const idle = () => page.waitForSelector("#dashboard:not([aria-busy])");
  async function login(token, role) {
    await get("token").fill(token);
    await page.click("#login button");
    await idle();
    assert.ok((await get("role").textContent()).startsWith(role));
  }
  async function issue(role) {
    await get("grantRole").selectOption(role);
    await page.click("#grant button");
    await get("issued").waitFor();
    const token = await get("issuedToken").textContent();
    assert.ok(token.length > 32);
    await get("closeIssued").click();
    await idle();
    await page.waitForFunction(() => !document.querySelector("#issuedToken").textContent);
    return token;
  }
  async function revoke(role) {
    const row = get("grants").locator("tr").filter({ hasText: role });
    await row.locator("button").click();
    await get("confirm").click();
    await idle();
    assert.equal(await row.count(), 0);
  }
  await page.goto(url);
  await login(key, "owner");
  await get("budgetTab").click();
  await get("cap").fill("10.00");
  await page.click("#policy button");
  await get("confirm").click();
  await idle();
  assert.equal(await get("monthly").textContent(), "$10.00");
  await get("staffTab").click();
  const support = await issue("support");
  const operator = await issue("operator");
  for (const role of ["dispatcher", "identity"]) {
    await issue(role);
    await revoke(role);
  }

  await get("logout").click();
  await login(operator, "operator");
  assert.ok(await get("staffTab").isHidden());
  assert.equal(await get("grants").textContent(), "");
  await page.getByRole("button", { name: player }).click();
  assert.ok(await get("access").isHidden());
  await get("revoke").click();
  await get("confirm").click();
  await idle();
  await get("reportsTab").click();
  await get("cases").locator("bdi").waitFor();
  assert.equal(await get("cases").locator("bdi").textContent(), "<b>synthetic</b>");
  assert.equal(await get("cases").locator("b").count(), 0);

  await get("incidentsTab").click();
  await idle();
  await get("incidentAction").selectOption("admin.access");
  await page.click("#incidentFilter button.primary");
  await idle();
  const downloads = [];
  page.on("download", file => downloads.push(file));
  const all = [];
  for (const count of [50, 2]) {
    const ready = page.waitForEvent("download");
    await get("exportIncidents").click();
    const file = await ready;
    const data = JSON.parse(await require("node:fs/promises").readFile(await file.path(), "utf8"));
    await file.delete();
    assert.equal(data.events.length, count);
    assert.equal(data.next, count === 50 ? data.events.at(-1).id : null);
    all.push(...data.events);
    await idle();
    if (count === 50) {
      await get("nextIncidents").click();
      await idle();
    }
  }
  assert.deepEqual(all, expected);
  await get("prevIncidents").click();
  await idle();
  await get("incidentRows").locator("button").first().click();
  await idle();
  assert.equal(await get("operationId").inputValue(), expected[0].operation_id);
  assert.equal(await get("incidentRows").locator("tr").count(), 2);
  assert.ok((await get("incidentRows").textContent()).includes("attempt"));

  // Sign out after the server has answered but before the export reaches the page.
  let resume;
  const paused = new Promise(resolve => { resume = resolve; });
  let intercepted;
  const captured = new Promise(resolve => { intercepted = resolve; });
  await page.route("**/admin.incidents", async route => {
    const response = await route.fetch();
    intercepted();
    await paused;
    await route.fulfill({ response });
  }, { times: 1 });
  await get("exportIncidents").click();
  await captured;
  await get("logout").click();
  resume();
  await page.unrouteAll({ behavior: "wait" });
  assert.equal(await get("incidentRows").textContent(), "");
  assert.equal(await get("operationId").inputValue(), "");
  await login(operator, "operator");
  await get("incidentsTab").click();
  await idle();
  assert.equal(downloads.length, 2);

  // Keep both a visible report and an exportable page in separate windows.
  const reports = await browser.newPage();
  reports.setDefaultTimeout(5000);
  await reports.goto(url);
  await reports.fill("#token", operator);
  await reports.click("#login button");
  await reports.click("#reportsTab");
  await reports.waitForSelector("#cases bdi");

  // Revocation after reading a page must block the next download.
  const owner = await browser.newPage();
  owner.setDefaultTimeout(5000);
  await owner.goto(url);
  await owner.fill("#token", key);
  await owner.click("#login button");
  await owner.click("#staffTab");
  await owner.locator("#grants tr").filter({ hasText: "operator" }).locator("button").click();
  await owner.click("#confirm");
  await owner.waitForSelector("#grants tr:has-text('operator')", { state: "detached" });
  await get("exportIncidents").click();
  await get("token").waitFor();
  assert.equal(downloads.length, 2);
  assert.equal(await get("incidentRows").textContent(), "");
  assert.equal(await get("cases").textContent(), "");
  assert.equal(await get("rows").textContent(), "");
  assert.equal(await get("list").textContent(), "");
  await reports.click("#refresh");
  await reports.waitForSelector("#token");
  assert.equal(await reports.locator("#cases").textContent(), "");
  await reports.close();
  await owner.close();

  await login(support, "support");
  for (const id of ["reportsTab", "staffTab", "incidentsTab"]) assert.ok(await get(id).isHidden());
  await page.getByRole("button", { name: player }).click();
  await get("details").waitFor();
  for (const id of ["access", "revoke"]) assert.ok(await get(id).isHidden());
  await get("close").click();
  await get("budgetTab").click();
  await get("balance").waitFor();
  assert.equal(await get("monthly").textContent(), "$10.00");
  assert.equal(await get("statement").textContent(), "");
  for (const id of ["policy", "reserve", "history"]) assert.ok(await get(id).isHidden());
  await page.click("#allocation button");
  await get("quote").waitFor();
  assert.ok(await get("reserve").isHidden());

  await get("logout").click();
  await login(key, "owner");
  await get("incidentsTab").click();
  await idle();
  for (const width of [1024, 768, 375]) {
    await page.setViewportSize({ width, height: 800 });
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  }
  await get("reportsTab").click();
  await get("cases").locator("bdi").waitFor();
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await get("cases").getByText("Remove").click();
  await get("confirm").click();
  await get("noReports").waitFor();
  await get("staffTab").click();
  await revoke("support");
  assert.deepEqual(errors, []);
}

(async () => {
  const browser = await chromium.launch({
    headless: true,
    executablePath: process.env.CHROMIUM_EXECUTABLE,
  });
  try {
    await exercise(browser);
  } finally {
    await browser.close();
  }
})().catch(error => {
  // Drop automation call logs, which can contain typed test credentials.
  console.error(error.name, error.stack?.split("\n").filter(line => line.includes("console_roles.cjs:")).join("\n"));
  process.exitCode = 1;
});
