"use strict";

const assert = require("node:assert/strict");
const { chromium } = require("playwright");
const { key, player } = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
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

  // Revoke from a second session while the first still has a visible report.
  const owner = await browser.newPage();
  owner.setDefaultTimeout(5000);
  await owner.goto(url);
  await owner.fill("#token", key);
  await owner.click("#login button");
  await owner.click("#staffTab");
  await owner.locator("#grants tr").filter({ hasText: "operator" }).locator("button").click();
  await owner.click("#confirm");
  await owner.waitForSelector("#grants tr:has-text('operator')", { state: "detached" });
  await get("refresh").click();
  await get("token").waitFor();
  assert.equal(await get("cases").textContent(), "");
  assert.equal(await get("rows").textContent(), "");
  assert.equal(await get("list").textContent(), "");
  await owner.close();

  await login(support, "support");
  for (const id of ["reportsTab", "staffTab"]) assert.ok(await get(id).isHidden());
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
  await page.setViewportSize({ width: 375, height: 800 });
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
