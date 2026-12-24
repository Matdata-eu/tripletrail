// The Search page's Where facet (#1669): a place picked by name, the relations to it, links with
// a box, a place that is gone, and the keyboard, in the admin UI and the tools app, in Chromium.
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
// The guide's sample network, and a class without geometries.
const network = join(mkdtempSync(join(tmpdir(), "tt-where-")), "data.ttl");
writeFileSync(network, readFileSync(join(workspace, "docs", "guide", "data", "network.ttl"), "utf8") +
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
const BXS = "https://example.org/rail#BXS";
const model = (page) => JSON.parse(new URL(page.url()).searchParams.get("m"));
const chips = (page) => page.locator("#sb-chips");
const place = (page) => page.getByRole("combobox", { name: "Place" });
/** The places the field lists. */
const option = (page, o) => page.locator("#sb-where-list").getByRole("option", o);
const found = (page, text) => count(page).filter({ hasText: text }).waitFor();
/** The names in the table. */
const names = async (page) => (await page.locator("#sb-results tbody .sb-row-first").allInnerTexts()).sort();
/** Opens the Where facet, which starts folded. */
const where = (page) => page.locator("#sb-facet-where > summary").click();

for (const [app, path] of [["admin UI", "/$/ui/search/ds"], ["tools app", "/~/ds/search"]]) {
  test(`Where: a place by its name, a relation and a distance (${app})`, async (t) => {
    const page = await open(t);
    await page.goto(base + path + "?m=" + encodeURIComponent(JSON.stringify({ class: "Station" })));
    await found(page, "10 of 10 Station");
    await where(page);
    await place(page).fill("brussels s");
    await option(page, { name: /Brussels-South/ }).click();
    await found(page, "1 of 10 Station");
    assert.equal(await place(page).inputValue(), "Brussels-South");
    assert.match(await flat(chips(page)), /^meets Brussels-South/);
    // Within a distance: the metres show, the results and the other facets follow.
    await page.getByLabel("A result").selectOption("dwithin");
    await page.getByLabel("Metres", { exact: true }).fill("5000");
    await page.getByLabel("Metres", { exact: true }).press("Enter");
    await found(page, "3 of 10 Station");
    assert.deepEqual(await names(page), ["Brussels-Central", "Brussels-North", "Brussels-South"]);
    assert.match(await flat(chips(page)), /^within 5 km of Brussels-South/);
    await page.waitForFunction(() => document.querySelectorAll('.sb-facet[data-key="code"] .sb-fv').length === 3);
    assert.deepEqual(model(page).area, { geometry: BXS, rel: "dwithin", dist: 5000, label: "Brussels-South" });
    // The link opens the same search, with the facet open.
    await page.reload();
    await found(page, "3 of 10 Station");
    assert.equal(await place(page).inputValue(), "Brussels-South");
    assert.equal(await page.getByLabel("Metres", { exact: true }).inputValue(), "5000");
    // The map draws the same results, and the Map page's link has the area.
    await page.getByRole("radio", { name: "Map" }).click();
    await page.locator(".sb-map[data-drawn='3']").waitFor();
    await page.locator("#sb-map-page[href*='dist=5000']").waitFor();
    // Removing the chip searches anywhere again.
    await chips(page).getByRole("button", { name: "Remove within 5 km of Brussels-South" }).click();
    await found(page, "10 of 10 Station");
    assert.equal(model(page).area, undefined);
    assert.equal(await place(page).inputValue(), "");
  });
}

test("Where: by keyboard alone, with the results announced", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Section" }));
  await found(page, "12 of 12 Section");
  await page.locator("#sb-facet-where > summary").focus();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Tab"); // By
  await page.keyboard.press("Tab");
  assert.equal(await place(page).evaluate((x) => x === document.activeElement), true);
  await page.keyboard.type("brussels");
  const status = page.locator(".sb-where-pick [role=status]");
  await status.filter({ hasText: "3 places" }).waitFor();
  await page.keyboard.press("ArrowDown");
  const active = await place(page).getAttribute("aria-activedescendant");
  const picked = await page.locator("#" + active + " .top-search-label").innerText();
  await page.keyboard.press("Enter");
  await chips(page).filter({ hasText: "meets " + picked }).waitFor();
  assert.equal(await status.innerText(), picked + " chosen");
  // Escape closes the list and keeps the place; a text not picked is put back on leaving.
  await place(page).fill("mechelen");
  await option(page).first().waitFor();
  await page.keyboard.press("Escape");
  assert.equal(await option(page).count(), 0);
  await page.keyboard.press("Tab");
  assert.equal(await place(page).inputValue(), picked);
  // No place of that name, or one without a geometry, is said.
  await place(page).fill("nowhere");
  await status.filter({ hasText: "No place named “nowhere” with a geometry." }).waitFor();
  // Emptying the field searches anywhere.
  await place(page).fill("");
  await found(page, "12 of 12 Section");
});

test("Where: each relation, and a bad distance is refused with its reason", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Section", area: { geometry: BXS, rel: "intersects", label: "Brussels-South" } }));
  await found(page, "3 of 12 Section");
  const rel = page.getByLabel("A result");
  await rel.selectOption("disjoint");
  await found(page, "9 of 12 Section");
  await chips(page).filter({ hasText: "outside Brussels-South" }).waitFor();
  await rel.selectOption("touches");
  await found(page, "3 of 12 Section");
  for (const r of ["within", "contains", "crosses", "overlaps"]) {
    const answered = page.waitForResponse((x) => x.url().includes("/search/results") && decodeURIComponent(x.url()).includes(`"rel":"${r}"`));
    await rel.selectOption(r);
    assert.equal((await answered).status(), 200, r);
  }
  await rel.selectOption("dwithin");
  await chips(page).filter({ hasText: "within 50 m of Brussels-South" }).waitFor();
  await page.getByLabel("Metres", { exact: true }).fill("-5");
  await page.getByLabel("Metres", { exact: true }).press("Tab");
  await page.getByRole("alert").filter({ hasText: "Give a distance from 0 to 1,000,000 metres." }).waitFor();
  assert.equal(await page.getByLabel("Metres", { exact: true }).getAttribute("aria-invalid"), "true");
  assert.equal(model(page).area.dist, 50);
});

test("Where: a link with a box opens as before, and takes a relation", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station", where: [], show: [], area: [4.3, 50.82, 4.4, 50.87] }));
  await found(page, "3 of 10 Station");
  assert.match(await flat(chips(page)), /^In the map area/);
  assert.match(await flat(page.locator(".sb-where-now")), /4\.300, 50\.820, 4\.400, 50\.870/);
  await page.getByLabel("A result").selectOption("disjoint");
  await found(page, "7 of 10 Station");
  await page.getByLabel("A result").selectOption("intersects");
  await found(page, "3 of 10 Station");
  assert.deepEqual(model(page).area, [4.3, 50.82, 4.4, 50.87]);
  await page.getByRole("button", { name: "Search anywhere" }).click();
  await found(page, "10 of 10 Station");
});

test("Where: a place that is gone says so, and a class without geometries has no Where", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station", area: { geometry: BXS + "-gone", rel: "within", label: "Old yard" } }));
  await page.getByRole("alert").filter({ hasText: "Old yard has no geometry to search by" }).waitFor();
  await page.locator("#sb-results").getByRole("button", { name: "Search anywhere" }).click();
  await found(page, "10 of 10 Station");
  await page.goto(link({ class: "Pole" }));
  await page.locator("#sb-facet-list .sb-facet").first().waitFor();
  assert.equal(await page.locator("#sb-facet-where").count(), 0);
});

test("Where: on a phone it opens under Filters", async (t) => {
  const page = await open(t);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(link({ class: "Station" }));
  await found(page, "10 of 10 Station");
  await page.locator("#sb-filters-btn").click();
  await where(page);
  await place(page).fill("mech");
  await option(page, { name: /Mechelen/ }).click();
  await found(page, "1 of 10 Station");
  assert.equal(await page.locator("#sb-filters-btn").innerText(), "Filters (1)");
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "no sideways scroll");
});

test("Where: near a point, typed, with what is wrong said beside it", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station" }));
  await found(page, "10 of 10 Station");
  await where(page);
  await page.getByLabel("By", { exact: true }).selectOption("point");
  assert.equal(await place(page).isVisible(), false);
  await page.getByLabel("Longitude", { exact: true }).fill("4.3357");
  await page.getByLabel("Latitude", { exact: true }).fill("508355");
  await page.getByLabel("Latitude", { exact: true }).press("Enter");
  const alert = page.locator("#sb-facet-where").getByRole("alert");
  await alert.filter({ hasText: "Give a latitude from -90 to 90 degrees." }).waitFor();
  assert.equal(await page.getByLabel("Latitude", { exact: true }).getAttribute("aria-invalid"), "true");
  await page.getByLabel("Latitude", { exact: true }).fill("50.8355");
  await page.getByLabel("Within metres").fill("5000");
  await page.getByLabel("Within metres").press("Enter");
  await found(page, "3 of 10 Station");
  assert.match(await flat(chips(page)), /^within 5 km of 50.8355° N, 4.3357° E/);
  assert.deepEqual(model(page).area, { geometry: "POINT(4.3357 50.8355)", rel: "dwithin", dist: 5000 });
  await page.reload();
  await found(page, "3 of 10 Station");
  assert.equal(await page.getByLabel("Longitude", { exact: true }).inputValue(), "4.3357");
  assert.equal(await page.getByLabel("Within metres").inputValue(), "5000");
});

const SQUARE = [[4.3, 50.82], [4.4, 50.82], [4.4, 50.87], [4.3, 50.87], [4.3, 50.82]];

test("Where: a pasted geometry, WKT or GeoJSON; one that cannot be read says why and stays", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station" }));
  await found(page, "10 of 10 Station");
  await where(page);
  await page.getByLabel("By", { exact: true }).selectOption("geometry");
  const text = page.getByLabel("WKT or GeoJSON");
  const use = page.getByRole("button", { name: "Use this geometry" });
  const alert = page.locator("#sb-facet-where").getByRole("alert");
  await text.fill("POLYGON((4.3 50.82, 4.4 50.82, 4.4 50.87))");
  await use.click();
  await alert.filter({ hasText: "A polygon's ring needs 4 positions or more" }).waitFor();
  assert.equal(await text.inputValue(), "POLYGON((4.3 50.82, 4.4 50.82, 4.4 50.87))");
  assert.equal(await text.getAttribute("aria-invalid"), "true");
  await text.fill(JSON.stringify({ type: "Feature", properties: {}, geometry: { type: "Polygon", coordinates: [SQUARE] } }));
  await use.click();
  await found(page, "3 of 10 Station");
  assert.match(await flat(chips(page)), /^meets the polygon given/);
  await page.getByLabel("A result").selectOption("disjoint");
  await found(page, "7 of 10 Station");
  await text.fill("LINESTRING(4.3357 50.8355, 4.3571 50.8456)");
  await use.click();
  await chips(page).filter({ hasText: "outside the line given" }).waitFor();
  await found(page, "8 of 10 Station");
});

test("Where: a long geometry is sent as a form, and its link still opens", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station" }));
  await found(page, "10 of 10 Station");
  await where(page);
  await page.getByLabel("By", { exact: true }).selectOption("geometry");
  // A circle of 800 corners round Brussels.
  const ring = Array.from({ length: 800 }, (_, i) => [4.35 + 0.05 * Math.cos((i * Math.PI) / 400), 50.85 + 0.03 * Math.sin((i * Math.PI) / 400)]);
  await page.getByLabel("WKT or GeoJSON").fill(JSON.stringify({ type: "Polygon", coordinates: [[...ring, ring[0]]] }));
  const asked = page.waitForRequest((r) => r.url().endsWith("/ds/search/results") && r.method() === "POST");
  await page.getByRole("button", { name: "Use this geometry" }).click();
  await asked;
  await found(page, "3 of 10 Station");
  await page.locator("#sb-map-left").filter({ hasText: "too long for its link" }).waitFor();
  const url = new URL(page.url());
  assert.equal(url.search, "");
  assert.match(url.hash, /^#m=/);
  await page.reload();
  await found(page, "3 of 10 Station");
  await chips(page).filter({ hasText: "meets the polygon given" }).waitFor();
  const [download] = await Promise.all([page.waitForEvent("download"), (async () => {
    await page.locator("#sb-download summary").click();
    await page.getByRole("menuitem", { name: "CSV" }).click();
  })()]);
  assert.equal(readFileSync(await download.path(), "utf8").trim().split("\n").length, 4);
  // Without it, the link is a plain one again.
  await page.getByRole("button", { name: "Search anywhere" }).click();
  await found(page, "10 of 10 Station");
  assert.equal(new URL(page.url()).hash, "");
});
