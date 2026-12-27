// The Map page's overview (#1214), in Chromium: a count per layer shown and per facet value in
// the map's view, under the filters, changing as the map pans and the filters change, and the
// listed features downloaded as GeoJSON and CSV. On the guide's sample network, with tracks
// whose ETCS level the sections roll up. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync, readFileSync, rmSync } from "node:fs";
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
const network = join(workspace, "docs", "guide", "data", "network.ttl");

const TRACKS = `@prefix rail: <https://example.org/rail#> .
rail:T1 a rail:Track ; rail:isPartOf rail:S03 ; rail:etcs "2" ; rail:trackSpeed 160 .
rail:T2 a rail:Track ; rail:isPartOf rail:S03 ; rail:etcs "1" ; rail:trackSpeed 140 .
rail:T3 a rail:Track ; rail:isPartOf rail:S05 ; rail:etcs "1" ; rail:trackSpeed 120 .
`;
const TRACK_SHAPE = `@prefix rail: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
rail:TrackShape a sh:NodeShape ;
  sh:targetClass rail:Track ;
  tts:rollsUpTo [ sh:path rail:isPartOf ; sh:class rail:Section ] ;
  sh:property [ sh:path rail:etcs ; tts:key "etcs" ; sh:name "ETCS level" ; tts:facet tts:Facet-Values ] .
`;
// Belgium, and Brussels with its three stations.
const BELGIUM = "#7/50.75/4.5";
const BRUSSELS = "#12.5/50.848/4.348";

let server;
let browser;
let base;
let dir;

/** Starts `tripletrail serve` with the sample network on a free port, and waits until it is ready. */
async function start(extra, store = "store", ...options) {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, store), "--load", network, "--load", extra, ...options], {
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
  dir = mkdtempSync(join(tmpdir(), "tt-map-overview-"));
  const extra = join(dir, "tracks.ttl");
  writeFileSync(extra, TRACKS);
  ({ child: server, address: base } = await start(extra));
  const r = await fetch(base + "/$/datasets/ds/shapes/files/Track.ttl", { method: "PUT", body: TRACK_SHAPE });
  assert.ok(r.ok, `the track shape: ${r.status}`);
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  // Wait for the server to exit before removing its store, which it may still be writing (#1303).
  if (server) {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  }
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page reaching only the test's server, without the first-visit tour; errors on it fail the test. */
async function open(t, options, origin = base) {
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 }, acceptDownloads: true, ...(options || {}) });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(origin) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

/** The overview's count of a layer, once counted. */
async function count(page, id) {
  const layer = page.locator(`#map-overview .map-ov-layer[data-layer="${id}"]`);
  await layer.waitFor();
  return (await layer.locator(".map-ov-count").innerText()).trim();
}
/** Waits until the overview's count of `id` is `want`. */
async function countIs(page, id, want) {
  await page.waitForFunction(([id, want]) => {
    const n = document.querySelector(`#map-overview .map-ov-layer[data-layer="${id}"] .map-ov-count`);
    return n && n.textContent.trim() === want;
  }, [id, want], { timeout: 15000 });
}

test("the overview counts each layer and facet value in view, and follows pans and filters", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/map/ds" + BELGIUM);
  const head = page.locator("#map-ov-head");
  await head.waitFor();
  assert.equal(await head.getAttribute("aria-expanded"), "false");
  // Opened from the keyboard.
  await head.focus();
  await page.keyboard.press("Enter");
  assert.equal(await head.getAttribute("aria-expanded"), "true");
  await countIs(page, "Station", "10");
  assert.equal(await count(page, "Section"), "12");
  // The sections' ETCS levels, rolled up from their tracks.
  const etcs = page.locator('#map-overview .map-ov-layer[data-layer="Section"] .map-ov-facet').filter({ hasText: "ETCS level" });
  assert.deepEqual((await etcs.locator("li").allInnerTexts()).map((s) => s.replace(/\s+/g, " ").trim()), ["1 2", "2 1"]);
  assert.match(await page.locator("#map-overview .map-ov-total").innerText(), /22 in view/);

  // Pan to Brussels: its three stations.
  await page.evaluate((h) => { location.hash = h; }, BRUSSELS);
  await countIs(page, "Station", "3");

  // A filter on the sections: only those at ETCS level 2.
  await page.goto(base + "/$/ui/map/ds?Section.etcs=2" + BELGIUM);
  await countIs(page, "Section", "1");
  assert.equal(await count(page, "Station"), "10");

  // A property's own filter counts for it too (#2423), of values and of a range; the filter list
  // keeps the values that could be chosen instead.
  await page.goto(base + "/$/ui/map/ds?Section.maxSpeed=160&Section.lengthKm.min=20" + BELGIUM);
  const section = page.locator('#map-overview .map-ov-layer[data-layer="Section"]');
  await section.waitFor();
  const speeds = section.locator(".map-ov-facet").filter({ hasText: /speed/i }).locator("li");
  assert.deepEqual((await speeds.allInnerTexts()).map((s) => s.replace(/\s+/g, " ").trim()), ["160 " + (await count(page, "Section"))]);
  const span = await section.locator(".map-ov-range").innerText();
  assert.ok(Number(span.match(/: ([\d.]+) –/)[1]) >= 20, span);
  const choices = await (await page.request.get(base + "/ds/tiles/facets/Section?Section.maxSpeed=160")).json();
  assert.ok(choices.facets.find((f) => f.key === "maxSpeed").values.length > 1);

  // A layer hidden leaves the list; none shown says so.
  await page.goto(base + "/$/ui/map/ds?hide=Station,Section" + BELGIUM);
  await page.locator("#map-overview .map-ov-empty").filter({ hasText: "No layer shown" }).waitFor();
});

test("the overview downloads what it lists as GeoJSON and CSV", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/map/ds" + BRUSSELS);
  // Opened before: it stays open.
  await page.evaluate(() => localStorage.setItem("tripletrail-map-overview", "open"));
  await page.reload();
  await countIs(page, "Station", "3");
  const stations = Number(await count(page, "Station"));
  const sections = Number(await count(page, "Section"));

  const [geo] = await Promise.all([page.waitForEvent("download"), page.locator("#map-ov-geojson").click()]);
  assert.equal(geo.suggestedFilename(), "ds-map.geojson");
  const fc = JSON.parse(readFileSync(await geo.path(), "utf8"));
  assert.equal(fc.type, "FeatureCollection");
  assert.equal(fc.features.filter((f) => f.properties.layer === "Station").length, stations);
  assert.equal(fc.features.filter((f) => f.properties.layer === "Section").length, sections);
  assert.deepEqual(fc.features.filter((f) => f.properties.layer === "Station").map((f) => f.properties.code).sort(), ["BXC", "BXN", "BXS"]);
  await page.locator("#map-overview .map-ov-note").filter({ hasText: `${stations + sections} features in ds-map.geojson` }).waitFor();

  const [csv] = await Promise.all([page.waitForEvent("download"), page.locator("#map-ov-csv").click()]);
  assert.equal(csv.suggestedFilename(), "ds-map.csv");
  const lines = readFileSync(await csv.path(), "utf8").trim().split("\r\n");
  assert.match(lines[0], /^layer,id,.*,geometry$/);
  assert.equal(lines.length, 1 + stations + sections);
  assert.ok(lines.some((l) => l.startsWith("Station,") && /POINT\(4\.3357 50\.8355\)/.test(l)), "Brussels-South with its WKT");
  // The CSV has the features' IRIs; the GeoJSON the ids of the OGC API (#1635).
  assert.deepEqual(csvIds(lines, "Station"), ["BXC", "BXN", "BXS"].map((s) => "https://example.org/rail#" + s));
  assert.ok(fc.features.some((f) => f.id === "https://example.org/rail%23BXS"));
  // Booleans stay true and false in both (#1636).
  assert.ok(fc.features.some((f) => f.properties.electrified === true));
  assert.ok(lines.some((l) => l.startsWith("Section,") && l.split(",").includes("true")));
});

/** The ids of a layer's rows in the CSV, sorted. */
const csvIds = (lines, layer) => lines.filter((l) => l.startsWith(layer + ",")).map((l) => l.split(",")[1]).sort();

test("the CSV gives whole IRIs on a server with --base-iri", async (t) => {
  const extra = join(dir, "percent.ttl");
  writeFileSync(extra, `@prefix rail: <https://example.org/rail#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
<https://example.org/st/50%25> a rail:Station ; rail:code "PCT" ;
  geo:hasGeometry [ geo:asWKT "POINT(4.35 50.85)"^^geo:wktLiteral ] .
`);
  const { child, address } = await start(extra, "based", "--base-iri", "ds=https://example.org/");
  t.after(() => new Promise((r) => { child.on("exit", r); child.kill(); }));
  const page = await open(t, {}, address);
  await page.goto(address + "/$/ui/map/ds" + BRUSSELS);
  await page.evaluate(() => localStorage.setItem("tripletrail-map-overview", "open"));
  await page.reload();
  await countIs(page, "Station", "4");
  const [csv] = await Promise.all([page.waitForEvent("download"), page.locator("#map-ov-csv").click()]);
  const lines = readFileSync(await csv.path(), "utf8").trim().split("\r\n");
  assert.deepEqual(csvIds(lines, "Station"),
    [...["BXC", "BXN", "BXS"].map((s) => "https://example.org/rail#" + s), "https://example.org/st/50%25"]);
});

for (const [name, path] of [["the admin UI", "/$/ui/map/ds"], ["the tools app", "/~/ds/map"]]) {
  test(`a yes/no property reads yes and no in the filter, the key and the overview of ${name}`, async (t) => {
    const page = await open(t);
    await page.goto(base + path + "?color.Section=electrified" + BELGIUM);
    await page.locator("#map-ov-head").click();
    await countIs(page, "Section", "12");
    const words = async (selector) => (await page.locator(selector).allInnerTexts()).map((s) => s.replace(/\s+/g, " ").trim());
    const facet = page.locator('#map-overview .map-ov-layer[data-layer="Section"] .map-ov-facet').filter({ hasText: "electrified" });
    assert.deepEqual((await facet.locator("li").allInnerTexts()).map((s) => s.replace(/\s+/g, " ").trim()), ["yes 11", "no 1"]);
    await page.locator(".map-key li").first().waitFor();
    assert.deepEqual(await words(".map-key .map-name"), ["yes", "no"]);
    const filter = page.locator(".map-facet").filter({ has: page.locator("summary", { hasText: "electrified" }) });
    assert.deepEqual((await filter.locator(".map-value .map-name").allTextContents()).map((s) => s.trim()), ["yes", "no"]);
  });
}

test("a layer that fails is left out of the download and named", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/map/ds" + BRUSSELS);
  await page.evaluate(() => localStorage.setItem("tripletrail-map-overview", "open"));
  await page.reload();
  await countIs(page, "Station", "3");
  const stations = Number(await count(page, "Station"));
  // The sections answer as a layer too heavy for the query memory did (#1282).
  await page.route(/\/ogc\/collections\/Section\/items/, (route) => route.fulfill({
    status: 503,
    contentType: "application/problem+json",
    body: JSON.stringify({ title: "Service Unavailable", detail: "The SPARQL query needs more memory than its limit" }),
  }));
  const [geo] = await Promise.all([page.waitForEvent("download"), page.locator("#map-ov-geojson").click()]);
  const fc = JSON.parse(readFileSync(await geo.path(), "utf8"));
  assert.equal(fc.features.length, stations);
  assert.ok(fc.features.every((f) => f.properties.layer === "Station"));
  await page.locator("#map-overview .map-ov-note")
    .filter({ hasText: `${stations} features in ds-map.geojson. Left out Section` })
    .filter({ hasText: "more memory than its limit" })
    .waitFor();
});

test("on a phone the overview opens as a bottom sheet", async (t) => {
  const page = await open(t, { viewport: { width: 390, height: 800 }, isMobile: true, hasTouch: true });
  await page.goto(base + "/$/ui/map/ds#5/50.75/4.5");
  await page.locator("#map-ov-head").click();
  await countIs(page, "Station", "10");
  const box = await page.locator("#map-overview").boundingBox();
  assert.ok(Math.abs(box.x) < 1 && Math.abs(box.width - 390) < 2, `full width: ${JSON.stringify(box)}`);
  assert.ok(Math.abs(box.y + box.height - 800) < 2, `at the bottom: ${JSON.stringify(box)}`);
});
