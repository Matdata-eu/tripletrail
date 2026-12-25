// A server closed to callers without a key (`"anonymous": false`, #2062), in Chromium: the admin
// UI opens, asks for the key, and its pages then show what the key may read.

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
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

let dir;
let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "ui-closed-"));
  const key = (name, groups) => ({ sha256: createHash("sha256").update(name).digest("hex"), agent: "https://example.org/" + name, groups });
  writeFileSync(join(dir, "auth.json"), JSON.stringify({ auth: { anonymous: false, apiKeys: [key("ops-key", ["tripletrail:admin"])] } }));
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--ui", "admin,tools", "--auth-config", join(dir, "auth.json")], { stdio: ["ignore", "pipe", "pipe"] });
  base = await new Promise((done, fail) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) done(m[1]);
    };
    server.stdout.on("data", look);
    server.stderr.on("data", look);
    server.on("exit", (code) => fail(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 600; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
  if (server) await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page that reaches only the test's server; errors on it fail the test. */
async function open(t, options = {}) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, ...options });
  await context.addInitScript(() => { try { localStorage.setItem("tripletrail-tour", "9999"); } catch (e) { /* no storage */ } });
  await context.route((url) => !url.href.startsWith(base), (route) => route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

/** Types `key` in the dialog that asks for one. */
async function signIn(page, key) {
  await page.locator("#token-dialog[open]").waitFor();
  assert.equal(await page.locator("#token-title").textContent(), "API key");
  await page.fill("#token-form input[name=token]", key);
  await page.click("#token-form button[type=submit]");
}

test("the admin UI asks for the key, and again after a wrong one", async (t) => {
  const page = await open(t);
  await page.goto(base + "/");
  assert.equal(new URL(page.url()).pathname, "/$/ui/");
  await signIn(page, "no-such-key");
  await signIn(page, "ops-key");
  await page.locator("#datasets-table tbody tr", { hasText: "ds" }).first().waitFor();
  assert.equal(await page.locator("#token-dialog[open]").count(), 0);
});

test("a page opened by its link shows its data once the key is given", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/search/ds");
  await signIn(page, "ops-key");
  await page.locator("#sb-results tbody tr").first().waitFor();
  await page.locator("#top-search").waitFor();
});

test("the tools app's Admin link leads to a page that asks for the key", async (t) => {
  const page = await open(t);
  await page.goto(base + "/~/");
  const href = await page.locator("#tools-admin").getAttribute("href");
  await page.goto(new URL(href, base).href);
  await signIn(page, "ops-key");
  await page.locator("#datasets-table tbody tr", { hasText: "ds" }).first().waitFor();
});
