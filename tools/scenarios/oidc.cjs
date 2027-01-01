"use strict";

// A private callback listener serves a single synthetic browser at a time.
// Only the parent test receives the resulting proof, through an anonymous file descriptor.
const assert = require("node:assert/strict");
const { readFileSync, writeFileSync } = require("node:fs");
const { createServer } = require("node:http");
const { chromium } = require("playwright");

async function run() {
  const { fd, output, config, user, password, test, target } = JSON.parse(readFileSync(0));
  const { studioBridge } = await import("./bridge.mjs");
  const begin = await studioBridge(config);
  const attempt = await begin(target);
  const callback = new URL(config.redirectUri);
  let current;
  const listener = createServer((request, response) => {
    const url = new URL(request.url, callback);
    if (request.method !== "GET" || request.headers.host !== callback.host ||
        url.origin !== callback.origin || url.pathname !== callback.pathname || current) {
      response.writeHead(400).end();
      return;
    }
    current = url;
    response.writeHead(200, { "Content-Type": "text/plain", "Cache-Control": "no-store",
      "Referrer-Policy": "no-referrer" }).end("Return to the local game.");
  });
  listener.listen({ fd });
  const browser = await chromium.launch({ headless: true, executablePath: process.env.CHROMIUM_EXECUTABLE });
  try {
    const page = await browser.newPage();
    page.setDefaultTimeout(8000);
    await page.route("**/*", route => {
      const origin = new URL(route.request().url()).origin;
      return [new URL(config.issuer).origin, callback.origin].includes(origin)
        ? route.continue() : route.abort();
    });
    if (test === "refusal") {
      // A fresh browser cannot complete silent login without a provider session.
      attempt.url.searchParams.set("prompt", "none");
    } else {
      // Keycloak remembers consent across browser sessions for the same user.
      attempt.url.searchParams.set("prompt", "consent");
    }
    await page.goto(attempt.url.href);
    if (test !== "refusal") {
      await page.locator("#username").fill(user);
      const field = page.locator("#password");
      await field.fill(password);
      // Submit from the focused field and observe the provider's navigation
      // before interacting with the consent form on the next page.
      const posted = page.waitForResponse(response =>
        response.request().isNavigationRequest() && response.request().method() === "POST" &&
        new URL(response.url()).origin === new URL(config.issuer).origin);
      const [response] = await Promise.all([posted, field.press("Enter")]);
      assert.ok(response.status() >= 200 && response.status() < 400);
      const choice = page.locator(test === "cancel" ? '[name="cancel"]' : '[name="accept"]');
      await choice.click();
    }
    await page.waitForURL(url => url.origin === callback.origin && url.pathname === callback.pathname);
    assert.ok(current);
    if (test === "refusal") {
      assert.equal(current.searchParams.get("error"), "login_required");
      await assert.rejects(attempt.finish(current), /provider_rejected/);
    } else if (test === "cancel") {
      assert.equal(current.searchParams.get("error"), "access_denied");
      await assert.rejects(attempt.finish(current), /cancelled/);
    } else if (test === "unlinked") {
      await assert.rejects(attempt.finish(current), /no_link_or_target/);
    } else {
      const proof = await attempt.finish(current);
      writeFileSync(output, JSON.stringify(proof));
    }
    await assert.rejects(attempt.finish(current), /attempt_closed/);
  } finally {
    await browser.close();
    listener.close();
  }
}

run().catch(error => {
  // Browser exceptions may include sensitive URLs, form inputs or response details.
  const frame = error.stack?.match(/oidc\.cjs:(\d+)/);
  console.error("OIDC fixture failed at step", frame?.[1] ?? "setup");
  process.exit(1);
});
