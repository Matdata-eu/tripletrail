// The Shapes page's history (#1349): the History tab lists who saved what on a shape, when and
// with which note, newest first; the Changes view lists the saved changes of the whole set, each
// shape opening its own history. Empty and failed answers say so.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-history-"));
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

async function open(base, path, width) {
  const context = await browser.newContext({ viewport: { width, height: 800 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  return { context, page, errors };
}
const EX = "https://example.org/rail#";
const SECTION = "urn:tripletrail:shape:" + encodeURIComponent(EX + "Section");

const PAGE = (tab) => "/$/ui/shapes/ds?shape=" + encodeURIComponent(SECTION) + "&tab=" + tab;
async function opened(t, base, path) {
  const o = await open(base, path, 1440);
  t.after(async () => {
    await o.context.close();
    assert.deepEqual(o.errors, [], "errors on the page");
  });
  return o;
}

test("History: empty at first, then the saved change with its note, here and on Changes (#1349)", async (t) => {
  const base = await serve();
  const { page } = await opened(t, base, PAGE("history"));
  const panel = page.locator("#shapes-history");
  await page.locator(".shapes-history-empty").waitFor();
  assert.match(await panel.textContent(), /No saved changes to this shape yet/);
  assert.equal(await page.locator("#shapes-tab-history").getAttribute("aria-selected"), "true");
  // A change saved with a note, from Changes.
  await page.locator("#shapes-tab-properties").click();
  await page.getByTitle("All settings of " + EX + "maxSpeed").click();
  await page.locator("#shapes-f-p-name").fill("Max speed");
  await page.locator("#shapes-f-p-name").press("Tab");
  await page.locator("#shapes-mode-changes").click();
  await page.locator("#shapes-note").fill("A clearer name");
  await page.locator("#shapes-save").click();
  await page.getByText(/Saved as version/).waitFor();
  // Changes lists it among the saved changes of the set.
  const saved = page.locator("#shapes-saved tbody tr");
  await saved.first().waitFor();
  assert.match(await page.locator("#shapes-saved").textContent(), /Edited on this page, version 1/);
  assert.match(await page.locator("#shapes-saved").textContent(), /“A clearer name”/);
  assert.equal(await page.locator("#shapes-note").inputValue(), "", "the note is spent on the save");
  // A shape there opens its history, which has the change too.
  await saved.getByRole("button", { name: "Section › maxSpeed" }).first().click();
  assert.match(page.url(), /tab=history/);
  const rows = page.locator("#shapes-history tbody tr");
  await rows.first().waitFor();
  const text = await page.locator("#shapes-history").textContent();
  assert.match(text, /Section › maxSpeed/);
  assert.match(text, /A clearer name/);
  assert.equal(await page.locator("#shapes-history table caption").textContent(), "Saved changes to Section, newest first");
  // A second save is listed first.
  await page.locator("#shapes-tab-properties").click();
  // The property's settings are still open from the first change.
  if (!(await page.locator("#shapes-f-p-name").isVisible())) await page.getByTitle("All settings of " + EX + "maxSpeed").click();
  await page.locator("#shapes-f-p-name").fill("Top speed");
  await page.locator("#shapes-f-p-name").press("Tab");
  await page.locator("#shapes-save").click();
  await page.getByText(/Saved as version 2/).waitFor();
  await page.locator("#shapes-tab-history").click();
  await page.locator("#shapes-history tbody tr").first().waitFor();
  const first = await page.locator("#shapes-history tbody tr").first().textContent();
  assert.match(first, /version 2/);
  assert.match(first, /Max speed/);
  assert.match(first, /Top speed/);
});

test("History: a failed answer says so (#1349)", async (t) => {
  const base = await serve();
  const { page, context } = await opened(t, base, PAGE("overview"));
  await context.route("**/shapes/history**", (route) =>
    route.fulfill({ status: 500, contentType: "application/json", body: JSON.stringify({ error: "disk on fire" }) }));
  await page.locator("#shapes-tab-history").click();
  const alert = page.locator("#shapes-history [role=alert]");
  await alert.waitFor();
  assert.match(await alert.textContent(), /The history could not be read/);
});
