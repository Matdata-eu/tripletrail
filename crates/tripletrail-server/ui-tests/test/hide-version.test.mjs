// `--hide-version` (enterprise #271): the About dialog and What's new tell the version only to
// who gives the admin token. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const { chromium } = createRequire(import.meta.url)("playwright");

const here = dirname(fileURLToPath(import.meta.url));
const workspace = join(here, "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");
const network = join(workspace, "docs", "guide", "data", "network.ttl");
const TOKEN = "s3cret";

let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--hide-version", "--admin-token", TOKEN],
    { stdio: ["ignore", "pipe", "pipe"] });
  base = await new Promise((resolve, reject) => {
    let seen = "";
    const read = (chunk) => {
      seen += chunk;
      const m = /http:\/\/127\.0\.0\.1:\d+/.exec(seen);
      if (m) resolve(m[0]);
    };
    server.stdout.on("data", read);
    server.stderr.on("data", read);
    server.on("exit", (code) => reject(new Error(`the server stopped (${code}): ${seen}`)));
  });
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

test("About and What's new tell the version once the token is given", async (t) => {
  const context = await browser.newContext({ viewport: { width: 1600, height: 900 } });
  t.after(() => context.close());
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + "/$/ui/datasets");
  const button = page.locator("#about-btn");
  const about = page.locator("dialog.about-dialog:not(.wn-dialog)");
  const news = page.locator("dialog.wn-dialog");

  await button.click();
  await about.getByText("This server shows its version only to signed-in users.").waitFor({ timeout: 5000 });
  assert.doesNotMatch(await about.textContent(), /version \d/i);
  await about.getByRole("button", { name: "What's new", exact: true }).click();
  await news.getByText("only to signed-in users").waitFor({ timeout: 5000 });
  await page.keyboard.press("Escape");

  // With the token: the version, and the dot until What's new has been opened.
  await page.locator("#token-btn").click();
  await page.locator("#token-form [name=token]").fill(TOKEN);
  await page.locator("#token-form [name=token]").press("Enter");
  await page.locator("#about-btn.has-news").waitFor({ timeout: 5000 });
  await button.click();
  await about.getByText(/^Version \d/).waitFor({ timeout: 5000 });
  await about.getByRole("button", { name: /What's new in version \d/ }).click();
  await news.locator(".wn-release").first().waitFor({ timeout: 5000 });
  await page.keyboard.press("Escape");
  const releases = page.waitForResponse((r) => r.url().endsWith("/whats-new.json"));
  await page.reload();
  await releases;
  await button.click();
  await about.getByText(/^Version \d/).waitFor({ timeout: 5000 });
  assert.equal(await page.locator("#about-btn.has-news").count(), 0, "seen once");
  assert.deepEqual(errors, [], "errors on the page");
});
