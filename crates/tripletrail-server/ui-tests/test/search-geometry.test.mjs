// The Search page's geometry facet (#1680): the type of the geometry, no geometry, and the length
// and the area with their bars, in the admin UI and the tools app, in Chromium.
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
// The guide's sample network, sites of several types of geometry (one with two, one without), and
// a class without geometries.
const network = join(mkdtempSync(join(tmpdir(), "tt-geometry-")), "data.ttl");
const site = (id, ...wkt) => `ex:${id} a ex:Site ; rdfs:label "${id}"` +
  wkt.map((w) => ` ; geo:hasGeometry [ geo:asWKT "${w}"^^geo:wktLiteral ]`).join("") + " .\n";
const square = (side) => `POLYGON((4 50, ${4 + side} 50, ${4 + side} ${50 + side}, 4 ${50 + side}, 4 50))`;
writeFileSync(network, readFileSync(join(workspace, "docs", "guide", "data", "network.ttl"), "utf8") +
  site("Mast", "POINT(4 50)") + site("Halt", "POINT(4 51)") + site("Fence", "LINESTRING(4 50, 4 50.01)") +
  site("Hedge", "LINESTRING(4 50, 4 50.1)") + site("Yard", square(0.01)) + site("Depot", "POINT(4 50)", square(0.1)) +
  site("Planned") + 'ex:P1 a ex:Pole ; rdfs:label "A pole" ; ex:height 7 .\n');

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
const facet = (page, key) => page.locator(`.sb-facet[data-key="${key}"]`);
/** Opens a facet, which starts folded. */
const unfold = (page, key) => facet(page, key).locator("> summary").click();
const tick = (page, name) => facet(page, "@geometry").getByRole("checkbox", { name });

for (const [app, path] of [["admin UI", "/$/ui/search/ds"], ["tools app", "/~/ds/search"]]) {
  test(`Geometry: each type and no geometry, with counts that hold (${app})`, async (t) => {
    const page = await open(t);
    await page.goto(base + path + "?m=" + encodeURIComponent(JSON.stringify({ class: "Site" })));
    await found(page, "7 of 7 Site");
    await unfold(page, "@geometry");
    await tick(page, "Point, 3 results").waitFor();
    const rows = await facet(page, "@geometry").locator(".sb-fv").allInnerTexts();
    assert.match(rows[0], /^no geometry\s+1$/, "the resources without a geometry come first");
    assert.equal(rows.length, 4);
    await tick(page, "no geometry, 1 results").check();
    await found(page, "1 of 7 Site");
    assert.deepEqual(await names(page), ["Planned"]);
    assert.match(await flat(chips(page)), /^Geometry is missing/);
    assert.deepEqual(model(page).where, [{ key: "@geometry", op: "missing" }]);
    await tick(page, /^no geometry/).uncheck();
    await found(page, "7 of 7 Site");
    for (const [type, of] of [["Point", ["Depot", "Halt", "Mast"]], ["LineString", ["Fence", "Hedge"]], ["Polygon", ["Depot", "Yard"]]]) {
      await tick(page, `${type}, ${of.length} results`).check();
      await found(page, `${of.length} of 7 Site`);
      assert.deepEqual(await names(page), of);
      await tick(page, new RegExp("^" + type)).uncheck();
      await found(page, "7 of 7 Site");
    }
  });
}

test("Geometry: length and area in metres, with bars that work by keyboard", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Site" }));
  await found(page, "7 of 7 Site");
  await unfold(page, "@geometry");
  await unfold(page, "@length");
  assert.equal((await flat(facet(page, "@length").locator("> summary"))), "Length (m)");
  const bars = (key) => facet(page, key).locator(".sb-bar");
  await bars("@length").first().waitFor();
  assert.match(await bars("@length").first().getAttribute("aria-label"), /: 1 results$/);
  // The last bar holds the longest line, 11 km.
  await bars("@length").last().focus();
  await page.keyboard.press("Enter");
  await found(page, "1 of 7 Site");
  assert.deepEqual(await names(page), ["Hedge"]);
  assert.match(await flat(chips(page)), /^Length \(m\) ≥ /);
  await facet(page, "@geometry").locator("> summary .sb-facet-on").waitFor();
  // The link opens the same search, with both facets open; the counts follow it.
  await page.reload();
  await found(page, "1 of 7 Site");
  await tick(page, "LineString, 1 results").waitFor();
  await facet(page, "@length").locator(".sb-bar.on").waitFor();
  await facet(page, "@length").getByLabel("Length (m) from").fill("");
  await facet(page, "@length").getByLabel("Length (m) from").press("Enter");
  await found(page, "7 of 7 Site");
  // An area: the small square is about 0.8 km².
  await unfold(page, "@area");
  await bars("@area").first().waitFor();
  await facet(page, "@area").getByLabel("Area (m²) to").fill("1000000");
  await facet(page, "@area").getByLabel("Area (m²) to").press("Enter");
  await found(page, "1 of 7 Site");
  assert.deepEqual(await names(page), ["Yard"]);
});

test("Geometry: a measure only for a class that has it, and nothing without a geometry", async (t) => {
  const page = await open(t);
  for (const [cls, all, has] of [["Station", 10, []], ["Section", 12, ["@length"]]]) {
    await page.goto(link({ class: cls }));
    await found(page, `${all} of ${all} ${cls}`);
    const types = page.waitForResponse((r) => r.url().includes("/search/values") && r.url().includes("%40geometry"));
    await unfold(page, "@geometry");
    await types;
    await page.waitForLoadState("networkidle");
    assert.deepEqual(await facet(page, "@geometry").locator(".sb-facet").evaluateAll((l) => l.map((x) => x.dataset.key)), has, cls);
  }
  await page.goto(link({ class: "Pole" }));
  await found(page, "1 of 1 Pole");
  assert.equal(await facet(page, "@geometry").count(), 0);
});

test("Geometry: types that take too long are left out, and no geometry still works", async (t) => {
  const page = await open(t);
  await page.route(/search\/values.*%40geometry/, (route) =>
    route.fulfill({ status: 503, contentType: "application/json", body: '{"error":"the query took too long"}' }));
  await page.goto(link({ class: "Site" }));
  await found(page, "7 of 7 Site");
  await unfold(page, "@geometry");
  await facet(page, "@geometry").getByText("The types are left out:").waitFor();
  await tick(page, /^no geometry/).check();
  await found(page, "1 of 7 Site");
});
