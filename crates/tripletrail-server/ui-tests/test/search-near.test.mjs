// Near another class in the Search page's Where facet (#1678): choosing the class, filtering it,
// removing it, links and saved searches, and the keyboard, in the admin UI and the tools app, in
// Chromium.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

// require() also finds a Playwright installed globally (NODE_PATH), which import does not.
const { chromium } = createRequire(import.meta.url)("playwright");

const here = dirname(fileURLToPath(import.meta.url));
const workspace = join(here, "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");
// The guide's sample network, with level crossings: an open one 21 m from Brussels-South, a closed
// one 33 m from Mechelen and an open one 500 m from Liège; and a class without geometries.
const network = join(mkdtempSync(join(tmpdir(), "tt-near-")), "data.ttl");
const crossing = (id, status, tracks, wkt) => `ex:${id} a ex:LevelCrossing ; rdfs:label "Crossing ${id}" ; ex:status "${status}" ; ex:tracks ${tracks} ; geo:hasGeometry [ geo:asWKT "${wkt}"^^geo:wktLiteral ] .\n`;
writeFileSync(network, readFileSync(join(workspace, "docs", "guide", "data", "network.ttl"), "utf8") +
  'ex:LevelCrossing a <http://www.w3.org/2002/07/owl#Class> ; rdfs:label "Level crossing" .\n' +
  crossing("X1", "open", 2, "POINT(4.3360 50.8355)") + crossing("X2", "closed", 1, "POINT(4.4828 51.0180)") + crossing("X3", "open", 4, "POINT(5.5667 50.6290)") +
  'ex:P1 a ex:Pole ; rdfs:label "Brussels pole" ; ex:height 7 .\n');

let server;
let browser;
let base;

/** Starts `tripletrail serve` with the sample network on a free port, and waits until it is ready. */
async function start() {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  const address = await new Promise((resolve, reject) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) resolve(m[1]);
    };
    child.stdout.on("data", look);
    child.stderr.on("data", look);
    child.on("exit", (code) => reject(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 200; i++) {
    const r = await fetch(address + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  return { child, address };
}

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  ({ child: server, address: base } = await start());
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

/**
 * A page of a fresh browser context: wide enough for the top bar's search box, without the
 * first-visit tour, and reaching only the test's server (the map's base tiles are refused, so
 * the tests need no network). Errors thrown on the page fail the test.
 */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

const count = (page) => page.locator("#sb-count");
const flat = async (loc) => (await loc.innerText()).replace(/\s+/g, " ").trim();
const link = (m) => base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify(m));
const model = (page) => JSON.parse(new URL(page.url()).searchParams.get("m"));
const chips = (page) => page.locator("#sb-chips");
const found = (page, text) => count(page).filter({ hasText: text }).waitFor();
/** The names in the table. */
const names = async (page) => (await page.locator("#sb-results tbody .sb-row-first").allInnerTexts()).sort();
/** Opens the Where facet, which starts folded. */
const where = (page) => page.locator("#sb-facet-where > summary").click();
const near = (page) => page.getByRole("group", { name: "Near another class" });
const other = (page) => near(page).getByLabel("Class", { exact: true });
const away = (page) => near(page).getByLabel("Metres away");
/** A facet of the other class. */
const facet = (page, title) => near(page).locator("details.sb-facet").filter({ has: page.locator("summary", { hasText: title }) });

for (const [app, path] of [["admin UI", "/$/ui/search/ds"], ["tools app", "/~/ds/search"]]) {
  test(`Near: a class, a distance and that class's own filters (${app})`, async (t) => {
    const page = await open(t);
    await page.goto(base + path + "?m=" + encodeURIComponent(JSON.stringify({ class: "Station" })));
    await found(page, "10 of 10 Station");
    await where(page);
    // Only classes with a geometry are offered, the search's own as another one.
    const offered = await other(page).locator("option").allInnerTexts();
    assert.deepEqual([...offered].sort(), ["Another Station", "Any place", "Level crossing", "Section"]);
    await other(page).selectOption({ label: "Level crossing" });
    await found(page, "2 of 10 Station");
    assert.deepEqual(await names(page), ["Brussels-South", "Mechelen"]);
    assert.match(await flat(chips(page)), /^within 50 m of a level crossing ×/);
    await near(page).getByRole("status").filter({ hasText: "Near any of 3 Level crossing." }).waitFor();
    // Its own facet counts level crossings, and narrows them.
    await facet(page, "status").locator("summary").click();
    await near(page).getByRole("checkbox", { name: "open, 2 Level crossing" }).check();
    await found(page, "1 of 10 Station");
    assert.match(await flat(chips(page)), /^within 50 m of a level crossing whose status is open ×/);
    await near(page).getByRole("status").filter({ hasText: "Near any of 2 Level crossing." }).waitFor();
    await away(page).fill("600");
    await away(page).press("Enter");
    await found(page, "2 of 10 Station");
    assert.deepEqual(await names(page), ["Brussels-South", "Liège-Guillemins"]);
    // A number's range too, with its bars.
    await facet(page, "tracks").locator("summary").click();
    await facet(page, "tracks").getByRole("button", { name: /Level crossing$/ }).first().waitFor();
    await facet(page, "tracks").getByLabel("tracks from").fill("3");
    await facet(page, "tracks").getByLabel("tracks from").press("Enter");
    await found(page, "1 of 10 Station");
    assert.deepEqual(await names(page), ["Liège-Guillemins"]);
    assert.deepEqual(model(page).near, { class: "LevelCrossing", dist: 600, where: [{ key: "status", op: "is", value: "open" }, { key: "tracks", op: "ge", value: "3" }] });
    // The link opens the same search, with its filters open; the SPARQL and the map's link know it.
    await page.reload();
    await found(page, "1 of 10 Station");
    assert.equal(await away(page).inputValue(), "600");
    assert.equal(await near(page).getByRole("checkbox", { name: /^open/ }).isChecked(), true);
    assert.match(await page.locator("#sb-sparql").textContent(), /geosparql\/distance/);
    await page.locator("#sb-map-left").filter({ hasText: "within 600 m of a level crossing whose status is open and tracks ≥ 3" }).waitFor();
    // Removing the chip removes the filter.
    await chips(page).getByRole("button", { name: /^Remove within 600 m/ }).click();
    await found(page, "10 of 10 Station");
    assert.equal(model(page).near, undefined);
    assert.equal(await other(page).inputValue(), "");
    assert.equal(await away(page).isVisible(), false);
  });
}

test("Near: together with an area, which the page says in words", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station", area: [4.3, 50.8, 4.5, 51.1], near: { class: "LevelCrossing", dist: 600 } }));
  await found(page, "2 of 10 Station");
  await near(page).getByText("Results are within 600 m of a level crossing, and also in the map area.").waitFor();
  assert.equal(await page.locator("#sb-filters-btn").textContent(), "Filters (2)");
  await page.getByRole("button", { name: "Search anywhere" }).click();
  await found(page, "3 of 10 Station");
  assert.equal(await page.locator("#sb-near-both").isVisible(), false);
});

test("Near: others of the same class, by keyboard alone", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station" }));
  await found(page, "10 of 10 Station");
  await page.locator("#sb-facet-where > summary").focus();
  await page.keyboard.press("Enter");
  for (let i = 0; i < 12 && !(await other(page).evaluate((x) => x === document.activeElement)); i++) await page.keyboard.press("Tab");
  await page.keyboard.type("Another");
  await page.keyboard.press("Tab");
  assert.equal(await away(page).evaluate((x) => x === document.activeElement), true);
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.type("3000");
  await page.keyboard.press("Enter");
  await found(page, "3 of 10 Station");
  assert.match(await flat(chips(page)), /^within 3 km of another station/);
  assert.equal(await count(page).getAttribute("aria-live"), "polite");
  // A distance the server refuses is said beside it, and changes nothing.
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.type("-1");
  await page.keyboard.press("Tab");
  await near(page).getByRole("alert").filter({ hasText: "Give a distance from 0 to 1,000,000 metres." }).waitFor();
  assert.equal(await away(page).getAttribute("aria-invalid"), "true");
  assert.equal(model(page).near.dist, 3000);
});

test("Near: nothing of the other class, a class that is gone, and none for a class without geometries", async (t) => {
  const page = await open(t);
  const none = [{ key: "status", op: "is", value: "lost" }];
  await page.goto(link({ class: "Station", near: { class: "LevelCrossing", dist: 50, where: none } }));
  await page.locator("#sb-results").getByText("No Level crossing matches its own filters, so no Station is near one.").waitFor();
  await near(page).getByRole("status").filter({ hasText: "No Level crossing matches these filters" }).waitFor();
  await page.goto(link({ class: "Station", near: { class: "Tunnel", dist: 50 } }));
  await page.locator("#sb-results").getByRole("alert").filter({ hasText: "There is no Tunnel to be near" }).waitFor();
  await page.getByRole("button", { name: "Not near a tunnel" }).click();
  await found(page, "10 of 10 Station");
  // Another class with a geometry keeps it, one without drops it.
  await page.goto(link({ class: "Station", near: { class: "LevelCrossing", dist: 50 } }));
  await found(page, "2 of 10 Station");
  await page.getByRole("tab", { name: /^Section/ }).click();
  await chips(page).filter({ hasText: "within 50 m of a level crossing" }).waitFor();
  await page.getByRole("tab", { name: /^Pole/ }).click();
  await found(page, "1 of 1 Pole");
  assert.equal(model(page).near, undefined);
});

test("Near: a saved search holds it, and an old one without it still opens", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station", near: { class: "LevelCrossing", dist: 50 } }));
  await found(page, "2 of 10 Station");
  await page.getByRole("button", { name: "Save search" }).click();
  assert.equal(await page.locator("#sb-save-form").getByLabel("Name").inputValue(), "Station, within 50 m of a level crossing");
  await page.locator("#sb-save-form").getByRole("button", { name: "Save", exact: true }).click();
  await page.evaluate(() => {
    const all = JSON.parse(localStorage.getItem("tripletrail-saved-searches"));
    all.ds.push({ name: "Old", m: { class: "Station", where: [], show: [] } });
    localStorage.setItem("tripletrail-saved-searches", JSON.stringify(all));
  });
  await page.goto(link({ class: "Section" }));
  await found(page, "12 of 12 Section");
  const saved = async (name) => { await page.locator("#sb-saved summary").click(); await page.getByRole("menuitem", { name }).click(); };
  await saved(/^Station, within 50 m/);
  await found(page, "2 of 10 Station");
  await saved("Old");
  await found(page, "10 of 10 Station");
});

test("Near: on a phone it opens under Filters", async (t) => {
  const page = await open(t);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(link({ class: "Station" }));
  await found(page, "10 of 10 Station");
  await page.locator("#sb-filters-btn").click();
  await where(page);
  await other(page).selectOption({ label: "Level crossing" });
  await found(page, "2 of 10 Station");
  await facet(page, "status").locator("summary").click();
  await near(page).getByRole("checkbox", { name: /^open/ }).waitFor();
  assert.equal(await page.locator("#sb-filters-btn").innerText(), "Filters (1)");
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "no sideways scroll");
  if (process.env.SHOT) await page.screenshot({ path: process.env.SHOT, fullPage: true });
});

test("on a phone the cells of a row are equally high, so its line runs across the table (#2494)", async (t) => {
  const page = await open(t);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(link({ class: "Station" }));
  await found(page, "10 of 10 Station");
  await page.locator("#sb-filters-btn").click();
  await where(page);
  await other(page).selectOption({ label: "Another Station" });
  await away(page).fill("3000");
  await away(page).press("Enter");
  await found(page, /^[1-9] of 10 Station/);
  await page.locator("#sb-filters-btn").click();
  await page.getByLabel("Sort", { exact: true }).selectOption({ label: "Nearest first" });
  await page.locator("#sb-results thead", { hasText: "Distance" }).waitFor();
  const rows = await page.locator("#sb-results tbody tr").evaluateAll((all) => all.map((tr) => ({
    row: tr.getBoundingClientRect().height,
    cells: [...tr.children].map((c) => c.getBoundingClientRect().height),
    lines: [...tr.children].map((c) => getComputedStyle(c).borderBottomWidth),
  })));
  assert.ok(rows.some((r) => r.row > 45), "a cell wraps: " + JSON.stringify(rows));
  for (const r of rows) {
    assert.ok(r.cells.every((h) => Math.abs(h - r.row) <= 1), JSON.stringify(r));
    assert.equal(new Set(r.lines).size, 1, JSON.stringify(r));
  }
});
