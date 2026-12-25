// A richer Records grid (#1217): how many rows a page shows, a filter on every column (Label and
// references too), fitting the columns from the header's menu or the Columns menu, and Ctrl+click /
// Ctrl+Shift+click (and Ctrl+Enter) to describe an IRI or what links to it. `TRIPLETRAIL_BIN` names the `tripletrail`
// binary (`target/debug/tripletrail` by default).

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
  const dir = mkdtempSync(join(tmpdir(), "ui-records-table-"));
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

const EX = "https://example.org/rail#";
const rows = (page) => page.locator("#records-table .tabulator-row");

test("page size, the search box and reference filters, fitting the columns (#1217, #1261)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  assert.equal(await rows(page).count(), 12);
  // Pages instead of scrolling, in the ⋯ menu (#1263), kept in the browser.
  await page.click(".records-more summary");
  await page.check("#records-paging");
  await page.waitForFunction(() => localStorage.getItem("tripletrail-records-paging") === "pages");
  await rows(page).first().waitFor();
  // Page size: 25 shows the 12 sections on one page, and is kept for the next visit.
  const sizes = page.getByLabel("Records per page");
  assert.deepEqual(await sizes.locator("option").allTextContents(), ["25", "50", "100", "500"]);
  await sizes.selectOption("25");
  await page.waitForFunction(() => localStorage.getItem("tripletrail-records-page-size") === "25");
  // The search box is the label search, and emptied it searches nothing again (#1261).
  const count = (n) => page.waitForFunction((n) => document.querySelector("#records-count").textContent === n, n);
  await page.getByLabel("Search sections by name or IRI").fill("S0");
  await page.getByLabel("Search sections by name or IRI").press("Enter");
  await count("9 of 12 records");
  await page.getByLabel("Search sections by name or IRI").fill("");
  await page.getByLabel("Search sections by name or IRI").press("Enter");
  await count("12 records");
  assert.equal(await rows(page).count(), 12);
  // A reference by its label…
  await addFilter(page, "from", "contains", "south");
  await count("3 of 12 records");
  assert.equal(await rows(page).count(), 3);
  // …or by its IRI.
  await page.getByRole("button", { name: "Remove the filter from contains south" }).click();
  await addFilter(page, "from", "contains", "rail#bx");
  await count("6 of 12 records");
  await page.getByRole("button", { name: "Remove the filter from contains rail#bx" }).click();
  await count("12 records");
  const width = async (field) => (await page.locator(`#records-table .tabulator-col[tabulator-field="${field}"]`).boundingBox()).width;
  const widths = () => page.evaluate(() => {
    const cols = [...document.querySelectorAll("#records-table .tabulator-headers .tabulator-col")];
    return { sum: cols.reduce((n, c) => n + c.getBoundingClientRect().width, 0), room: document.querySelector("#records-table").clientWidth };
  });
  // The grid starts with its columns as wide as their values, filler after the last (#1379).
  const start = await widths();
  assert.ok(start.sum < start.room - 50, JSON.stringify(start));
  // Fit to content, from the ⋯ menu with the keys (#1261), keeps them so.
  const before = await width("to");
  await page.locator(".records-more summary").focus();
  await page.keyboard.press("Enter");
  await page.locator("#records-fit-content").focus();
  await page.keyboard.press("Enter");
  assert.ok(Math.abs((await width("to")) - before) < 30, "to is as wide as its values");
  assert.equal(await page.locator(".records-more").getAttribute("open"), null);
  const content = await widths();
  assert.ok(content.sum < content.room - 50, JSON.stringify(content));
  // Fit to the page from the header's right-click menu: the columns fill the grid again.
  await page.locator('#records-table .tabulator-col[tabulator-field="maxSpeed"] .tabulator-col-title').click({ button: "right" });
  await page.locator(".tabulator-menu .tabulator-menu-item", { hasText: "Fit columns to the page" }).click();
  const fitted = await widths();
  assert.ok(Math.abs(fitted.sum - fitted.room) < 30, JSON.stringify(fitted));
});

test("Ctrl+click describes an IRI in place, Ctrl+Shift+click shows what links to it (#1217)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  const station = page.locator("#records-table a.records-iri", { hasText: "Brussels-South" }).first();
  // A plain click opens the row's record; Ctrl+click describes the station.
  await station.click({ modifiers: ["Control"] });
  await page.waitForFunction(() => new URL(location.href).searchParams.get("iri") === "https://example.org/rail#BXS");
  assert.equal(new URL(page.url()).searchParams.get("class"), "Section");
  assert.notEqual(await page.locator(".records-record-head h2").first().textContent(), "");
  // Ctrl+Shift+click: what links to it, its Linked from tab picked and focused (#1260), as on
  // the Query page.
  await station.click({ modifiers: ["Control", "Shift"] });
  await page.waitForFunction(() => document.activeElement && document.activeElement.closest("#records-incoming"));
  assert.equal(await page.locator("#records-tab-incoming").getAttribute("aria-selected"), "true");
  assert.equal(await page.locator("#records-details").isVisible(), false);
  assert.match(await page.locator("#records-incoming").innerText(), /from|to/);
  // With the keys: Ctrl+Enter on a link describes it here.
  const other = page.locator("#records-table a.records-iri", { hasText: "Mechelen" }).first();
  await other.focus();
  await page.keyboard.press("Control+Enter");
  await page.waitForFunction(() => new URL(location.href).searchParams.get("iri") === "https://example.org/rail#MEC");
  // A plain click on a reference opens the row's record, as a click on the row does.
  await station.click();
  await page.waitForFunction(() => /#S0\d|S0\d/.test(new URL(location.href).searchParams.get("iri") || ""));
});

test("in edit mode, Ctrl+click and Ctrl+Enter on the cell picked describe its IRI (#1217)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  await page.locator("#records-edit-cells").click();
  await page.locator("#records-edit-cells[aria-pressed=true]").waitFor();
  const cell = (row, field) => rows(page).nth(row).locator(`.tabulator-cell[tabulator-field="${field}"]`);
  const iri = () => new URL(page.url()).searchParams.get("iri");
  // The first record is read slowly, so that it arrives after the next cell is picked (#1530).
  let slow = true;
  let release;
  const held = new Promise((r) => { release = r; });
  await page.route((u) => u.pathname.endsWith("/describe"), async (route) => {
    if (slow) { slow = false; await held; }
    await route.continue();
  });
  // Ctrl+click on a reference cell describes the resource it holds.
  await cell(0, "from").click({ modifiers: ["Control"] });
  await page.waitForFunction(() => /rail#[A-Z]{3}$/.test(new URL(location.href).searchParams.get("iri") || ""));
  const first = iri();
  // Ctrl+Enter on the cell picked (by a click, then the arrow keys): the next row's (left of
  // the drawer, which covers the grid's right side). The record that arrives in between leaves
  // the focus in the grid.
  await cell(1, "from").click();
  release();
  await page.locator("#records-record h2#records-record-title:not(.visually-hidden)").waitFor();
  assert.ok(await page.evaluate(() => !!document.activeElement?.closest("#records-table")), "the focus stays in the grid");
  await page.keyboard.press("Control+Enter");
  await page.waitForFunction((was) => { const i = new URL(location.href).searchParams.get("iri"); return i && i !== was; }, first);
  assert.match(iri(), /rail#[A-Z]{3}$/);
});

test("a search right after the grid is made anew reads it once it is built (#2147)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  // Tabulator builds a grid in the task after the one that makes it: search between the two.
  await page.evaluate(() => {
    const Made = window.Tabulator;
    window.Tabulator = class extends Made {
      constructor(...args) {
        super(...args);
        window.Tabulator = Made;
        Promise.resolve().then(() => {
          const search = document.querySelector("#records-search");
          search.value = "S0";
          search.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
          window.searchedAt = this.initialized;
        });
      }
    };
  });
  await page.click(".records-more summary");
  await page.check("#records-paging");
  await page.waitForFunction(() => document.querySelector("#records-count").textContent === "9 of 12 records");
  assert.equal(await page.evaluate(() => window.searchedAt), false, "searched before the grid was built");
  await page.waitForFunction(() => document.querySelectorAll("#records-table .tabulator-row").length === 9);
});
