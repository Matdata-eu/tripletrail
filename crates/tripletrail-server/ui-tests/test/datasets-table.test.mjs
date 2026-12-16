// The Datasets page's table (#1210), in Chromium: a description column, every column sorted by
// its header (shown and announced), a search by name and description, Query and Map first in
// each row, a Columns menu kept in the browser, and no sideways scrolling at 1280 px with every
// column shown. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync } from "node:fs";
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

let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "tt-ds-table-"));
  const catalog = join(dir, "catalog.ttl");
  writeFileSync(catalog, `@prefix dct: <http://purl.org/dc/terms/> .
<ds/void#dataset> dct:title "Sample network" ; dct:description "Stations and sections of a small rail network, with a description long enough to wrap over more than one line in its column: the table keeps to the page width and shows the whole text on hover." .
<zeta/void#dataset> dct:title "Zeta" ; dct:description "Power lines and substations." .
`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--catalog", catalog], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  base = await new Promise((resolve, reject) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) resolve(m[1]);
    };
    server.stdout.on("data", look);
    server.stderr.on("data", look);
    server.on("exit", (code) => reject(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (const name of ["alpha", "zeta"]) {
    const made = await fetch(base + "/$/datasets", { method: "POST", body: new URLSearchParams({ dbName: name, dbType: "mem" }) });
    assert.ok(made.ok, `dataset ${name}: ${made.status}`);
  }
  // Two triples in alpha, so that sorting by triples puts it between the empty zeta and ds.
  const put = await fetch(base + "/alpha/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" },
    body: "INSERT DATA { <urn:a> <urn:p> 1 , 2 }" });
  assert.ok(put.ok, `update: ${put.status}`);
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

async function open(width, path = "/$/ui/datasets") {
  const context = await browser.newContext({ viewport: { width, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  await page.locator("#datasets-table tbody tr").first().waitFor();
  return { context, page, errors };
}

const names = (page) => page.locator("#datasets-table tbody td.ds-name .link-btn").allInnerTexts();
const fits = (page) => page.locator(".ds-card .table-wrap").evaluate((w) => w.scrollWidth <= w.clientWidth);

test("sort, search, columns and the Query and Map buttons", async (t) => {
  const { context, page, errors } = await open(1280);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  assert.deepEqual(await names(page), ["alpha", "ds", "zeta"]);
  // The description is a column, the first cell holds Query and Map.
  assert.match(await page.locator("#datasets-table tr", { hasText: "Zeta" }).locator("td.ds-desc").innerText(), /Power lines/);
  const first = page.locator("#datasets-table tbody tr").first().locator("td").first();
  assert.deepEqual(await first.locator("button").allInnerTexts(), ["Query", "Map"]);
  assert.equal(await fits(page), true, "the default columns fit 1280 px");
  // The layout holds (#1257): the dataset dialog's rules for its "Open in" row and its cards
  // once matched this table's first cell and card, which made the cell a narrow flex box and
  // the tools wrap. Query and Map sit side by side, one size and one look, on one line per row.
  assert.equal(await first.evaluate((td) => getComputedStyle(td).display), "table-cell");
  assert.equal(await page.locator(".ds-card").evaluate((c) => getComputedStyle(c).display), "block");
  const look = await first.locator("button").evaluateAll((bs) => bs.map((b) => {
    const r = b.getBoundingClientRect();
    const s = getComputedStyle(b);
    return { top: Math.round(r.top), width: Math.round(r.width), height: Math.round(r.height), bg: s.backgroundColor, color: s.color };
  }));
  assert.deepEqual(look[0], look[1], "Query and Map look the same and sit on one line");
  const heights = await page.locator("#datasets-tools").locator("input, button").evaluateAll((xs) =>
    [...new Set(xs.filter((x) => x.offsetParent).map((x) => Math.round(x.getBoundingClientRect().height)))]);
  assert.deepEqual(heights, [32], "the search, the mode buttons and Columns are one height");

  // Sort: the header is a button; aria-sort says the order; a second click reverses it.
  const triples = page.locator('#datasets-table [data-sort="triples"]');
  await triples.click();
  assert.equal(await triples.locator("xpath=..").getAttribute("aria-sort"), "ascending");
  assert.deepEqual(await names(page), ["zeta", "alpha", "ds"]);
  await triples.press("Enter");
  assert.equal(await triples.locator("xpath=..").getAttribute("aria-sort"), "descending");
  assert.deepEqual(await names(page), ["ds", "alpha", "zeta"]);
  assert.match(page.url(), /sort=triples&dir=desc/);
  await page.locator('#datasets-table [data-sort="description"]').click();
  assert.deepEqual(await names(page), ["zeta", "ds", "alpha"], "empty descriptions sort last");

  // Search by description, then a search with no match and Clear.
  const search = page.getByLabel("Search datasets");
  await search.fill("power");
  assert.deepEqual(await names(page), ["zeta"]);
  assert.equal(await page.locator("#datasets-count").innerText(), "1 of 3");
  await search.fill("nothing like this");
  assert.equal(await page.locator("#datasets-table tbody tr").count(), 0);
  await page.getByRole("button", { name: "Clear the search" }).click();
  assert.equal(await search.inputValue(), "");
  assert.equal(await page.locator("#datasets-table tbody tr").count(), 3);

  // Every column shown still fits at 1280 px; the choice is kept across a reload.
  await page.getByRole("button", { name: "Columns" }).click();
  for (const box of await page.locator("#datasets-columns input[type=checkbox]").all()) if (!(await box.isChecked())) await box.check();
  assert.equal(await page.locator("#datasets-table thead th").count(), 18);
  assert.equal(await fits(page), true, "every column fits 1280 px");
  await page.locator("#datasets-columns label", { hasText: "Description" }).locator("input").uncheck();
  await page.reload();
  await page.locator("#datasets-table tbody tr").first().waitFor();
  assert.equal(await page.locator("#datasets-table thead th").count(), 17);
  assert.equal(await page.locator("#datasets-table td.ds-desc").count(), 0);
  await page.getByRole("button", { name: "Columns" }).click();
  await page.locator("#datasets-columns").getByRole("button", { name: "Reset" }).click();
  assert.equal(await page.locator("#datasets-table td.ds-desc").count(), 3);

  // Query and Map open the row's dataset.
  const row = page.locator("#datasets-table tbody tr", { hasText: "Zeta" });
  await row.getByRole("button", { name: "Map" }).click();
  await page.waitForURL(/\/\$\/ui\/map\/zeta/);
  await page.goBack();
  await page.locator("#datasets-table tbody tr", { hasText: "Zeta" }).getByRole("button", { name: "Query" }).click();
  await page.waitForURL(/\/\$\/ui\/query\/zeta/);
});

test("a phone scrolls the table in its own box", async (t) => {
  const { context, page, errors } = await open(390);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const pageFits = await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth);
  assert.equal(pageFits, true, "the page itself does not scroll sideways");
});
