// Changes to many records in the Records grid (#1154): Set value gives a key a value on every
// record of the grid's filter, also those on other pages, and Find and replace changes a text
// in one key; both after a preview of the count, and both through the grid's pending changes,
// its batch save and its undo (#1153).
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

/** Adds a filter chip with + Filter (#1261): a column, an operator as the menu shows it, a value. */
async function addFilter(page, column, op, value) {
  await page.click("#records-add-filter-btn");
  await page.selectOption("#records-filter-key", { label: column });
  await page.selectOption("#records-filter-op", { label: op });
  if (value != null) await page.fill("#records-filter-value", value);
  await page.click("#records-filter-add");
}

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on the guide's network in a store of its own; its base URL. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-bulk-"));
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

async function open(base, path, before) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  if (before) await context.addInitScript(before);
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  return { context, page, errors };
}

const EX = "https://example.org/rail#";
const grid = "/$/ui/records/ds?class=Section";

/** A Section's values as the REST API reads them, with its ETag. */
async function section(base, id) {
  const r = await fetch(base + "/ds/api/v1/Section/" + encodeURIComponent(EX + id) + "?f=json");
  assert.equal(r.status, 200);
  return { etag: r.headers.get("ETag"), ...(await r.json()) };
}

/** The grid's cell of `key` in the row of section `id`. */
const cell = (page, id, key) =>
  page.locator(".tabulator-row", { has: page.locator(`a[title="${EX + id}"]`) }).locator(`.tabulator-cell[tabulator-field="${key}"]`);

/** Opens the grid of sections in edit mode. */
async function editing(base, before) {
  const opened = await open(base, grid, before);
  await opened.page.locator(".tabulator-row a[title$='#S01']").waitFor();
  await opened.page.click("#records-edit-cells");
  await opened.page.locator("#records-edit-cells[aria-pressed=true]").waitFor();
  await opened.page.locator(".tabulator-row a[title$='#S01']").waitFor();
  return opened;
}

/** Adds sections S100 to S179 on line "X" at 80 km/h: more than one page of the grid. */
async function more(base) {
  let data = "PREFIX ex: <" + EX + ">\nINSERT DATA {\n";
  for (let i = 100; i < 180; i++) data += `ex:S${i} a ex:Section ; ex:line "X" ; ex:maxSpeed 80 .\n`;
  const r = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body: data + "}" });
  assert.ok(r.ok, await r.text());
}

test("Set value reaches every filtered record, past the page shown, and is saved and undone", async (t) => {
  const base = await serve();
  await more(base);
  // Pages (#1263): the grid shows 50 of the 80 records it sets.
  const { context, page, errors } = await editing(base, () => localStorage.setItem("tripletrail-records-paging", "pages"));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // The grid keeps the 80 sections at 80 km/h: two pages of 50.
  await addFilter(page, "maxSpeed", "=", "80");
  await page.locator("#records-count", { hasText: /^80 of \d+ records$/ }).waitFor();
  await page.click("#records-set-all");
  await page.selectOption("#records-bulk-key", "line");
  await page.fill("#records-bulk-value", "Y");
  await page.click("#records-bulk-check");
  await page.locator("#records-bulk-count", { hasText: "80 records of the grid's filter would be set to Y." }).waitFor();
  assert.equal(await page.locator("#records-bulk .records-diff-table tbody tr").count(), 5, "five examples");
  assert.deepEqual(await page.locator("#records-bulk .records-diff-table tbody tr").first().evaluate((tr) => [...tr.cells].slice(1).map((c) => c.textContent)), ["X", "Y"]);
  await page.click("#records-bulk-add");
  await page.locator(".records-pending-count", { hasText: "80 changes in 80 records" }).waitFor();
  // The page shown marks its changes; nothing is written yet.
  assert.equal(await page.locator(".records-cell-changed").count(), 50);
  assert.equal((await section(base, "S150")).line, "X");
  await page.click("#records-save-cells");
  await page.locator(".records-diff-table tbody tr").nth(79).waitFor();
  await page.click("#records-diff-save");
  await page.locator(".records-pending-note", { hasText: "Saved 80 records." }).waitFor();
  assert.equal((await section(base, "S100")).line, "Y");
  assert.equal((await section(base, "S179")).line, "Y");
  assert.equal((await section(base, "S01")).line, "0", "a record outside the filter is left as it was");
  await page.click("#records-undo");
  await page.locator(".records-pending-note", { hasText: "The last save is undone." }).waitFor();
  assert.equal((await section(base, "S179")).line, "X");
});

test("Find and replace previews its count and examples, with a regular expression's groups", async (t) => {
  const base = await serve();
  const { context, page, errors } = await editing(base);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.click("#records-replace");
  await page.selectOption("#records-bulk-key", "line");
  // A bad expression is said, and nothing is added.
  await page.fill("#records-bulk-find", "(");
  await page.check("#records-bulk-regex");
  await page.click("#records-bulk-check");
  await page.locator("#records-bulk-result .error", { hasText: "Not a regular expression" }).waitFor();
  assert.ok(await page.locator("#records-bulk-add").isDisabled());
  // Lines that are only digits get an L; 50A is left.
  await page.fill("#records-bulk-find", "^(\\d+)$");
  await page.fill("#records-bulk-replace", "L$1");
  await page.click("#records-bulk-check");
  await page.locator("#records-bulk-count", { hasText: "11 records of the grid's filter would be changed." }).waitFor();
  const examples = await page.locator("#records-bulk .records-diff-table tbody tr").evaluateAll((trs) => trs.map((tr) => [...tr.cells].slice(1).map((c) => c.textContent)));
  assert.equal(examples.length, 5);
  for (const [now, after] of examples) assert.equal(after, "L" + now);
  await page.click("#records-bulk-add");
  await page.locator(".records-pending-count", { hasText: "11 changes in 11 records" }).waitFor();
  await page.click("#records-save-cells");
  await page.click("#records-diff-save");
  await page.locator(".records-pending-note", { hasText: "Saved 11 records." }).waitFor();
  assert.equal((await section(base, "S03")).line, "L25");
  assert.equal((await section(base, "S09")).line, "L161");
  assert.equal((await section(base, "S08")).line, "50A");
  // As typed, case and all: "l" finds nothing, "L1" three lines (L161 twice and L125).
  await page.click("#records-replace");
  await page.selectOption("#records-bulk-key", "line");
  await page.fill("#records-bulk-find", "l");
  await page.click("#records-bulk-check");
  await page.locator("#records-bulk-count", { hasText: /^0 records/ }).waitFor();
  assert.ok(await page.locator("#records-bulk-add").isDisabled());
  await page.fill("#records-bulk-find", "L1");
  await page.click("#records-bulk-check");
  await page.locator("#records-bulk-count", { hasText: /^3 records/ }).waitFor();
});
