// The map of a feature's page beside the Map page (QA journey 3, #742): it uses the base map the
// Map page has (grey, or none, and then asks no outside host for tiles), follows a change of it,
// and draws the feature in its layer's colour. In Chromium, on the guide's sample network.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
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
const EX = "https://example.org/rail#";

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

const OSM = "tile.openstreetmap.org";

/** The Map page with `query`, its first tiles drawn, and the requests made to the OSM tile host
 *  (from the page and from the panel's frame) counted from the start. */
async function openMap(t, query, prepare) {
  const page = await open(t);
  if (prepare) await prepare(page);
  const osm = [];
  page.on("request", (r) => {
    if (new URL(r.url()).host === OSM) osm.push({ url: r.url(), panel: r.frame() !== page.mainFrame() });
  });
  const tile = page.waitForResponse((r) => /\/ds\/tiles\/[^/]+\/\d+\/\d+\/\d+\.mvt/.test(r.url()) && r.status() === 200);
  await page.goto(base + "/$/ui/map/ds" + query);
  await page.locator("#map-layers").getByText("Station").first().waitFor();
  await tile;
  return { page, osm };
}

/** Finds Leuven by name and opens it beside the map; answers the panel's map element. */
async function openLeuven(page) {
  const find = page.getByPlaceholder("Find a feature by name…");
  await find.fill("Leuven");
  await page.locator("#map-found li").first().waitFor();
  await find.press("Enter");
  const frame = page.frameLocator("#map-detail iframe");
  const live = frame.locator("#mg-live-map");
  // MapLibre has made its canvas: the map runs.
  await live.locator("canvas").waitFor();
  return live;
}

/** The Station layer's colour on the Map page. */
const stationColour = (page) =>
  page.locator("#map-layers .map-layer", { hasText: "Station" }).first().locator(".map-swatch")
    .evaluate((s) => s.style.background);

test("Map panel: with no base map, the feature's map asks the OSM tile host for nothing", async (t) => {
  const { page, osm } = await openMap(t, "?basemap=none");
  const live = await openLeuven(page);
  assert.equal(await live.getAttribute("data-tiles"), null, "no base map on the panel's map");
  // Time for its tiles, had it asked for any.
  await page.waitForTimeout(1500);
  assert.deepEqual(osm.map((r) => r.url), [], "requests to the OSM tile host");
});

test("Map panel: the feature's map is grey with a grey Map page, in the layer's colour, and follows a switch", async (t) => {
  const { page, osm } = await openMap(t, "?basemap=grey");
  const live = await openLeuven(page);
  assert.match(await live.getAttribute("data-tiles"), /tile\.openstreetmap\.org/);
  assert.equal(await live.getAttribute("data-grey"), "", "in grey");
  const colour = await stationColour(page);
  const drawn = await live.getAttribute("data-colour");
  assert.ok(drawn, "the layer's colour");
  assert.equal(await page.evaluate((c) => { const s = document.createElement("span"); s.style.background = c; return s.style.background; }, drawn), colour);

  // No base map while the panel is open: its map drops its tiles too.
  await page.getByRole("button", { name: "Base map" }).click();
  await page.getByRole("menuitemradio", { name: "No base map" }).click();
  await page.waitForFunction(() => {
    const doc = document.querySelector("#map-detail iframe").contentDocument;
    return doc && !doc.getElementById("mg-live-map").hasAttribute("data-tiles");
  });
  const before = osm.length;
  // A move of the panel's map would ask for tiles of its base map, had it one.
  await live.locator("canvas").scrollIntoViewIfNeeded();
  await live.dblclick();
  await page.waitForTimeout(1500);
  assert.deepEqual(osm.slice(before), [], "requests to the OSM tile host after the switch");
});

/** A blank 1×1 PNG, as a tile. */
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==", "base64");

test("Map panel: a switch to no base map applies while the panel's map still waits for tiles", async (t) => {
  // The tile host answers until `hold`, then never: the panel's map is left loading.
  let hold = false;
  const { page, osm } = await openMap(t, "?basemap=grey", (page) =>
    page.route((url) => url.host === OSM, (route) => {
      if (!hold) route.fulfill({ status: 200, contentType: "image/png", body: PNG }).catch(() => {});
    }));
  const live = await openLeuven(page);
  await page.waitForFunction(() => {
    const frame = document.querySelector("#map-detail iframe");
    return frame && frame.contentWindow.ttDescribeMap;
  });
  await page.waitForTimeout(1000);
  assert.match(await live.locator(".maplibregl-ctrl-attrib").innerText(), /OpenStreetMap/, "the base map's credit");
  // A zoom asks for tiles that do not come.
  hold = true;
  const asked = osm.filter((r) => r.panel).length;
  await live.locator("canvas").scrollIntoViewIfNeeded();
  await live.dblclick();
  await page.waitForTimeout(500);
  assert.ok(osm.filter((r) => r.panel).length > asked, "the zoom asked for tiles");

  await page.getByRole("button", { name: "Base map" }).click();
  await page.getByRole("menuitemradio", { name: "No base map" }).click();
  // The base layer is gone, and its credit with it. (Counting requests would not show it: the
  // map's few request slots are taken by the tiles that never come.)
  const credit = live.locator(".maplibregl-ctrl-attrib");
  let text = "";
  for (let i = 0; i < 30; i++) {
    text = await credit.innerText();
    if (!/OpenStreetMap/.test(text)) break;
    await page.waitForTimeout(100);
  }
  assert.doesNotMatch(text, /OpenStreetMap/, "the panel's map still has the OSM base layer");
});
