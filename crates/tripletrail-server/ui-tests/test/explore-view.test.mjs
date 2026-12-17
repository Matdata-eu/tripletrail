// Explore's View menu (#1219): edges straight or curved, edge labels as names, symbols or none,
// node labels and node size, kept in the browser; Ctrl+click and Ctrl+Enter describe a node
// without opening its links. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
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

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on the guide's network in a store of its own; its base URL. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-explore-view-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
    { stdio: ["ignore", "pipe", "pipe"] });
  // Wait for the server to exit before removing its store, which it may still be writing.
  cleanup.push(async () => {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
    rmSync(dir, { recursive: true, force: true });
  });
  const base = await new Promise((done, fail) => {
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
  for (let i = 0; i < 200; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  browser ??= await chromium.launch();
  return base;
}

async function open(base, path) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  return { context, page, errors };
}

const BXC = "https://example.org/rail#BXC";
const nodes = (page) => page.locator(".ex-node");

test("the View menu draws edges, labels and nodes as picked, and keeps it (#1219)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/explore/ds?iri=" + encodeURIComponent(BXC));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator(".ex-node", { hasText: "Brussels-Central" }).first().waitFor();
  await page.locator(".ex-edge-label").first().waitFor();
  // Names first: the geometry's link is named.
  assert.ok((await page.locator(".ex-edge-label").allTextContents()).includes("hasGeometry"));
  const view = page.getByRole("dialog", { name: "View" });
  await page.locator("#ex-view-btn").click();
  await view.getByLabel("Curved").check();
  assert.match(await page.locator("path.ex-edge").first().getAttribute("d"), / Q/);
  await view.getByLabel("Symbols").check();
  assert.ok((await page.locator(".ex-edge-label").allTextContents()).includes("geo"));
  await view.getByLabel("None").check();
  assert.equal(await page.locator(".ex-edge-label").count(), 0);
  await view.getByLabel("Large").check();
  assert.equal(await page.locator(".ex-node.start circle").first().getAttribute("r"), String(11 * 1.4));
  await view.getByLabel("Node labels").uncheck();
  assert.equal(await page.locator(".ex-node", { hasText: "Brussels-Central" }).first().locator("text").isVisible(), false);
  await page.keyboard.press("Escape");
  assert.equal(await view.count(), 0);
  // Kept for the next visit.
  await page.reload();
  await page.locator(".ex-node.start").first().waitFor();
  assert.match(await page.locator("path.ex-edge").first().getAttribute("d"), / Q/);
  assert.equal(await page.locator(".ex-edge-label").count(), 0);
  await page.locator("#ex-view-btn").click();
  await view.getByRole("button", { name: "Reset" }).click();
  assert.doesNotMatch(await page.locator("path.ex-edge").first().getAttribute("d"), / Q/);
  assert.ok((await page.locator(".ex-edge-label").allTextContents()).includes("hasGeometry"));
});

test("Ctrl+click and Ctrl+Enter describe a node without opening its links (#1219)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/explore/ds?iri=" + encodeURIComponent(BXC));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const s01 = page.locator(".ex-node", { hasText: "S01" }).first();
  await s01.waitFor();
  await page.waitForTimeout(300);
  const before = await nodes(page).count();
  await s01.click({ modifiers: ["Control"] });
  await page.locator(".ex-node.selected", { hasText: "S01" }).waitFor();
  await page.locator(".ex-panel", { hasText: "S01" }).waitFor();
  await page.waitForTimeout(500);
  assert.equal(await nodes(page).count(), before, "nothing opened");
  // The keys: Ctrl+Enter on S02 describes it, Enter opens it.
  const s02 = page.locator(".ex-node", { hasText: "S02" }).first();
  await s02.focus();
  await page.keyboard.press("Control+Enter");
  await page.locator(".ex-node.selected", { hasText: "S02" }).waitFor();
  await page.waitForTimeout(500);
  assert.equal(await nodes(page).count(), before, "nothing opened");
  await page.locator(".ex-node", { hasText: "S02" }).first().focus();
  await page.keyboard.press("Enter");
  await page.waitForFunction((n) => document.querySelectorAll(".ex-node").length > n, before);
});
