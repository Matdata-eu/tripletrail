// The Map page after a write (#2184): it moves to the new data by itself, also when the server
// could only draw its tiles from the data before the write yet. In Chromium, on the guide's
// sample network. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail`
// by default).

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
  // Wait for the server to exit before removing its store, which it may still be writing (#1303).
  if (server) {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  }
});

/** A page reaching only the test's server, without the first-visit tour; errors on it fail the test. */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    // The map may still ask for something that a handler here fetches (#2490).
    await page.unrouteAll({ behavior: "ignoreErrors" });
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

const RAIL = "https://example.org/rail#";
// In the North Sea, where the network has nothing.
const SEA = "#12/51.6000/2.6000";

/** Puts a new station `code`, called `label`, at `lon lat`, or moves it there. */
async function put(code, label, lon, lat) {
  const s = `<${RAIL}${code}>`;
  const g = `<${RAIL}${code}-place>`;
  const r = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body:
    `PREFIX geo: <http://www.opengis.net/ont/geosparql#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
     DELETE WHERE { ${g} geo:asWKT ?w } ;
     DELETE WHERE { ${s} rdfs:label ?l } ;
     INSERT DATA { ${s} a <${RAIL}Station> ; rdfs:label "${label}" ; geo:hasGeometry ${g} . ${g} geo:asWKT "POINT(${lon} ${lat})"^^geo:wktLiteral }` });
  assert.ok(r.ok, `${r.status} ${await r.text()}`);
}

/** The map at `link` (query and hash), its list of the features in view open. */
async function openMap(page, link) {
  await page.goto(base + "/$/ui/map/ds" + link);
  await page.locator('#map-layers .map-entry[data-id="Station"] .map-count:not(.map-counting)').waitFor();
  await page.locator("#map-inview summary").click();
}
const inView = (page) => page.locator("#map-inview .map-inview-list button");
/** Waits until the list of the features in view is `names`. */
async function shows(page, names, timeout = 15000) {
  await page.waitForFunction((want) => {
    const list = [...document.querySelectorAll("#map-inview .map-inview-list button")].map((b) => b.textContent).sort();
    return document.querySelector(".map-inview-status").textContent && JSON.stringify(list) === want;
  }, JSON.stringify([...names].sort()), { timeout }).catch(async (e) => {
    throw new Error(`${e.message}: in view ${JSON.stringify(await inView(page).allInnerTexts())}, wanted ${JSON.stringify(names)}`);
  });
}

/** The page's check for a new version, made now: as when it is shown again. */
const check = (page) => page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));

test("Map after a write: a station that moves leaves its old place and shows at its new one", async (t) => {
  await put("M1", "Mover", 2.6, 51.6);
  await put("M2", "Anchor", 2.601, 51.601);
  const page = await open(t);
  await openMap(page, SEA);
  await shows(page, ["Mover", "Anchor"]);
  // Again and again, each time asked in the moment of the write.
  for (let i = 0; i < 5; i++) {
    await put("M1", "Mover", 2.9, 51.9);
    await check(page);
    await shows(page, ["Anchor"], 10000);
    await put("M1", "Mover", 2.602, 51.602);
    await check(page);
    await shows(page, ["Anchor", "Mover"], 10000);
  }
});

test("Map after a write: a server that does not say whether tiles are behind", async (t) => {
  await put("M1", "Mover", 2.6, 51.6);
  await put("M2", "Anchor", 2.601, 51.601);
  const page = await open(t);
  await page.route("**/tiles/version", async (route) => {
    const r = await route.fetch();
    const { tilesBehind, ...older } = await r.json();
    await route.fulfill({ response: r, json: older });
  });
  await openMap(page, SEA);
  await shows(page, ["Mover", "Anchor"]);
  await put("M1", "Mover", 2.9, 51.9);
  // Long enough for the server to have caught up.
  await page.waitForTimeout(3000);
  await check(page);
  await shows(page, ["Anchor"], 10000);
});

test("Map after a write: the list follows when the last tile to come is one the map had", async (t) => {
  await put("M1", "Mover", 2.6, 51.6);
  await put("M2", "Anchor", 2.601, 51.601);
  const page = await open(t);
  // An empty tile beside the stations, always the last and always the same to the map.
  await page.route("**/tiles/all/12/2076/1361.mvt*", async (route) => {
    const response = await route.fetch();
    await new Promise((r) => setTimeout(r, 700));
    await route.fulfill({ response, headers: { ...response.headers(), etag: '"the same"' } });
  });
  await openMap(page, SEA);
  await shows(page, ["Mover", "Anchor"]);
  await put("M1", "Mover", 2.9, 51.9);
  await check(page);
  await shows(page, ["Anchor"], 10000);
});
