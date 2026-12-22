// The Records grid's head (#1261): the class with its count, Edit cells, a ⋯ menu (Download CSV,
// Import CSV, Open as SPARQL, the columns) and + New; under it a search box and the filters as
// chips that + Filter adds, all kept in the link. `TRIPLETRAIL_BIN` names the `tripletrail`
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
let base;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** One server on the guide's network in a store of its own, for every test (they only read). */
async function serve() {
  if (base) return base;
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-toolbar-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
    { stdio: ["ignore", "pipe", "pipe"] });
  cleanup.push(async () => {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
    rmSync(dir, { recursive: true, force: true });
  });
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
  for (let i = 0; i < 200; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  browser ??= await chromium.launch();
  return base;
}

async function open(path, viewport = { width: 1440, height: 900 }, before) {
  const url = await serve();
  const context = await browser.newContext({ viewport });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  if (before) await context.addInitScript(before);
  await context.route("**/*", (route) =>
    route.request().url().startsWith(url) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(url + path);
  return { context, page, errors };
}

const EX = "https://example.org/rail#";
const rows = (page) => page.locator("#records-table .tabulator-row");
const count = (page, n) => page.waitForFunction((n) => document.querySelector("#records-count")?.textContent === n, n);

test("the head: Edit cells, a ⋯ menu with CSV and SPARQL, and + New, all by keyboard", async (t) => {
  const { context, page, errors } = await open("/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  const head = page.locator(".records-grid-head");
  assert.deepEqual((await head.locator(":scope > button, :scope > .records-more > summary").allInnerTexts()).map((s) => s.trim()), ["Edit cells", "⋯", "+ New Section"]);
  // No filter boxes in the header any more.
  assert.equal(await page.locator(".tabulator-header-filter").count(), 0);
  // The ⋯ menu, opened and walked with the keys: what the head had, CSV and SPARQL first.
  await page.locator(".records-more summary").focus();
  await page.keyboard.press("Enter");
  const menu = page.locator(".records-more-menu");
  assert.deepEqual((await menu.locator("button").allInnerTexts()).map((s) => s.trim()),
    ["Download CSV", "Import CSV…", "Add a column…", "Open as SPARQL", "Fit columns to the page", "Fit to content"]);
  await page.keyboard.press("Tab");
  assert.equal(await page.evaluate(() => document.activeElement.id), "records-csv");
  // Esc closes it, back on its button.
  await page.keyboard.press("Escape");
  assert.equal(await page.locator(".records-more").getAttribute("open"), null);
  assert.equal(await page.evaluate(() => document.activeElement.closest(".records-more") != null), true);
  // A column hidden from the menu, and shown again.
  await page.click(".records-more summary");
  await menu.getByLabel("line").uncheck();
  assert.equal(await page.locator('#records-table .tabulator-col[tabulator-field="line"]').isVisible(), false);
  await menu.getByLabel("line").check();
  assert.equal(await page.locator('#records-table .tabulator-col[tabulator-field="line"]').isVisible(), true);
  // Open as SPARQL: the grid's query on the Query page.
  await page.click("#records-sparql");
  await page.waitForURL(/\/\$\/ui\/query\/ds/);
});

test("filters as chips: an operator for each kind, the same result as before, kept in the link", async (t) => {
  const { context, page, errors } = await open("/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  await page.click("#records-add-filter-btn");
  const ops = async (column) => {
    await page.selectOption("#records-filter-key", { label: column });
    return page.locator("#records-filter-op option").allInnerTexts();
  };
  const presence = ["has a value", "has no value"];
  assert.deepEqual(await ops("maxSpeed"), ["=", "≠", ">", "≥", "<", "≤", "between", ...presence]);
  assert.deepEqual(await ops("electrified"), ["is yes", "is no", ...presence]);
  assert.deepEqual(await ops("from"), ["contains", ...presence]);
  assert.deepEqual(await ops("line"), ["contains", "is", "starts with", ...presence]);
  // is yes / is no take no value.
  await page.selectOption("#records-filter-key", { label: "electrified" });
  assert.equal(await page.locator("#records-filter-value").isVisible(), false);
  // A value that does not fit is said, with what fits (#1503), and no chip is made.
  await page.selectOption("#records-filter-key", { label: "lengthKm" });
  await page.selectOption("#records-filter-op", { label: "between" });
  assert.equal(await page.locator("#records-filter-value").getAttribute("placeholder"), "20..60");
  await page.fill("#records-filter-value", "abc");
  await page.click("#records-filter-add");
  const said = page.locator(".records-add-filter-form [role=status]");
  assert.equal(await said.innerText(), "lengthKm takes two numbers, such as 20..60.");
  await page.selectOption("#records-filter-op", { label: "=" });
  await page.fill("#records-filter-value", "fast");
  await page.click("#records-filter-add");
  assert.equal(await said.innerText(), "lengthKm takes a number, such as 120.");
  assert.equal(await page.locator(".records-chip").count(), 0);
  await page.selectOption("#records-filter-op", { label: "between" });
  // lengthKm between 20 and 60, with Enter; then electrified is yes, and maxSpeed > 120.
  await page.fill("#records-filter-value", "20..60");
  await page.keyboard.press("Enter");
  await count(page, "9 of 12 records");
  await page.click("#records-add-filter-btn");
  await page.selectOption("#records-filter-key", { label: "electrified" });
  await page.selectOption("#records-filter-op", { label: "is yes" });
  await page.click("#records-filter-add");
  await count(page, "8 of 12 records");
  await page.click("#records-add-filter-btn");
  await page.selectOption("#records-filter-key", { label: "maxSpeed" });
  await page.selectOption("#records-filter-op", { label: ">" });
  await page.fill("#records-filter-value", "120");
  await page.click("#records-filter-add");
  await count(page, "6 of 12 records");
  assert.deepEqual(await page.locator(".records-chip > span").allInnerTexts(), ["lengthKm between 20–60", "electrified is yes", "maxSpeed > 120"]);
  // The same as the search the header boxes made (`5..10`, `yes`, `>120`).
  const m = { class: "Section", show: ["maxSpeed"], where: [
    { key: "lengthKm", op: "between", value: "20..60" }, { key: "electrified", op: "true" }, { key: "maxSpeed", op: "gt", value: "120" }] };
  const answer = await (await fetch(base + "/ds/search/results?m=" + encodeURIComponent(JSON.stringify(m)))).json();
  assert.equal(answer.count, 6);
  // A search on top, then the link: reloaded, it has the search and the chips.
  await page.getByLabel("Search sections by name or IRI").fill("S0");
  await page.getByLabel("Search sections by name or IRI").press("Enter");
  await count(page, "5 of 12 records");
  const link = new URL(page.url());
  assert.equal(link.searchParams.get("q"), "S0");
  assert.deepEqual(link.searchParams.getAll("f"), ["lengthKm between 20..60", "electrified true", "maxSpeed gt 120"]);
  await page.reload();
  await count(page, "5 of 12 records");
  assert.equal(await page.getByLabel("Search sections by name or IRI").inputValue(), "S0");
  assert.equal(await page.locator(".records-chip").count(), 3);
  // × removes one, by keyboard too, and the link follows (the search stays).
  await page.getByRole("button", { name: "Remove the filter maxSpeed > 120" }).focus();
  await page.keyboard.press("Enter");
  await count(page, "6 of 12 records");
  assert.deepEqual(new URL(page.url()).searchParams.getAll("f"), ["lengthKm between 20..60", "electrified true"]);
  // A link's filter that is no key of the class is left out.
  await page.goto(base + "/$/ui/records/ds?class=Section&f=" + encodeURIComponent("nope eq 1") + "&f=" + encodeURIComponent("maxSpeed ge 300"));
  await count(page, "1 of 12 records");
  assert.deepEqual(await page.locator(".records-chip > span").allInnerTexts(), ["maxSpeed ≥ 300"]);
});

test("filters on every key of a class (#1486): the name, the geometry, text with is and starts with", async (t) => {
  const { context, page, errors } = await open("/$/ui/records/ds?class=Station");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  await count(page, "10 records");
  await page.click("#records-add-filter-btn");
  // The name first (the first column shows it), then the columns, then the geometry, each as
  // the grid heads it (#1503): the name column by the class's name, the geometry as Geometry.
  const keys = await page.locator("#records-filter-key option").allInnerTexts();
  const heading = await page.locator("#records-table .tabulator-col[tabulator-field=_label] .tabulator-col-title").innerText();
  assert.deepEqual(keys, [heading, "code", "Geometry"]);
  assert.equal(heading, "Station");
  const [name, , geometry] = keys;
  await page.selectOption("#records-filter-key", { label: geometry });
  assert.deepEqual(await page.locator("#records-filter-op option").allInnerTexts(), ["has a value", "has no value"]);
  assert.equal(await page.locator("#records-filter-value").isVisible(), false);
  await page.selectOption("#records-filter-key", { label: name });
  assert.deepEqual(await page.locator("#records-filter-op option").allInnerTexts(), ["contains", "is", "starts with", "has a value", "has no value"]);
  await page.keyboard.press("Escape");
  // The name starts with "brussels", case aside: three stations.
  await addFilter(page, name, "starts with", "brussels");
  await count(page, "3 of 10 records");
  // code is "BXN", exactly: one of them.
  await addFilter(page, "code", "is", "BXN");
  await count(page, "1 of 10 records");
  // Every station has a geometry.
  await page.getByRole("button", { name: "Remove the filter code is BXN" }).click();
  await addFilter(page, geometry, "has no value");
  await count(page, "0 of 10 records");
  // The link keeps the new filters, and a reload shows them again.
  const link = new URL(page.url());
  assert.equal(link.searchParams.getAll("f").length, 2);
  await page.reload();
  await count(page, "0 of 10 records");
  assert.deepEqual(await page.locator(".records-chip > span").allInnerTexts(), [name + " starts with brussels", geometry + " has no value"]);
  await page.getByRole("button", { name: "Remove the filter " + geometry + " has no value" }).click();
  await addFilter(page, geometry, "has a value");
  await count(page, "3 of 10 records");
});
