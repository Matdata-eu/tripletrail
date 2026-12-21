// The tools app's Query page draws the results' Geo tab over a base map (#1439): its
// backgrounds are the Map page's (the server's, or the tools configuration's), which the app's
// Content-Security-Policy lets it load, not MatGUI's own list, which it refuses. In Chromium,
// on the guide's sample network, with the route of guide chapter 5 ("The route on a map").
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync, rmSync } from "node:fs";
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
const EX = "https://example.org/rail#";
// A 1×1 PNG: what the test's tile server answers.
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=", "base64");

const servers = [];
let browser;
let dir;

/** Starts `tripletrail serve` with the sample network and `args`, and waits until it is ready. */
async function start(args = []) {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, ...args], { stdio: ["ignore", "pipe", "pipe"] });
  servers.push(child);
  const address = await new Promise((done, fail) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) done(m[1]);
    };
    child.stdout.on("data", look);
    child.stderr.on("data", look);
    child.on("exit", (code) => fail(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 200; i++) {
    const r = await fetch(address + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  return address;
}

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "tt-tools-query-geo-"));
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  for (const s of servers) s.kill();
  if (dir) rmSync(dir, { recursive: true, force: true });
});

const ROUTE = `PREFIX ex:   <${EX}>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX rail: <http://w3id.org/tripletrail/rail#>
SELECT ?km ?sections ?geometry WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] pgr:function pgr:pgr_dijkstra ;
       pgr:start_vid ex:OTN ; pgr:end_vid ex:LG ; pgr:directed false ;
       pgr:agg_cost ?km ; rail:routeAsList ?sections ; rail:routeGeometry ?geometry .
    { SELECT ?id ?source ?target ?cost ?geom WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost ;
            geo:hasGeometry/geo:asWKT ?geom .
    } }
  }
}`;

/** Runs the route on `base`'s tools Query page and opens the Geo tab: the route draws over the
 *  base map whose tiles come from `host` (answered by the test), the tab offers `names`, and the
 *  page's CSP refuses nothing. */
async function routeOverBasemap(t, base, host, names) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  t.after(() => context.close());
  await context.addInitScript(() => {
    localStorage.setItem("tripletrail-tour", "9999");
    window.__refused = [];
    document.addEventListener("securitypolicyviolation", (e) => window.__refused.push(`${e.violatedDirective} ${e.blockedURI}`));
  });
  // The base map's tiles come from the test; nothing else leaves the machine.
  const tiles = [];
  await context.route("**/*", (route) => {
    const url = route.request().url();
    if (url.startsWith(base)) return route.continue();
    if (new URL(url).hostname === host) {
      tiles.push(url);
      return route.fulfill({ status: 200, contentType: "image/png", body: PNG });
    }
    return route.abort();
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (m.type() === "error" && /Content Security Policy/.test(m.text())) errors.push(m.text()); });

  await page.goto(base + "/~/ds/query?query=" + encodeURIComponent(ROUTE));
  await page.locator(".yasgui-runButton").waitFor();
  await page.click(".yasgui-runButton");
  await page.waitForFunction(() => document.querySelectorAll(".yasr .tabulator-row").length === 1);
  await page.locator(".yasr button", { hasText: "Geo" }).first().click();
  await page.locator(".yasr .leaflet-overlay-pane path").first().waitFor();
  // The base map's tiles load under the route.
  await page.locator(".yasr .leaflet-tile-pane img.leaflet-tile-loaded").first().waitFor();
  assert.ok(tiles.length > 0, "no tile asked for");

  // The backgrounds it offers are the Map page's and none: each one loads.
  const offered = await page.evaluate(async () => {
    const { matgui } = await import(document.documentElement.dataset.assets + "tools/query.js");
    return Object.keys(matgui().getTab().getYasr().plugins.Geo.basemaps);
  });
  assert.deepEqual(offered, names);

  assert.deepEqual(await page.evaluate(() => window.__refused), []);
  assert.deepEqual(errors, []);
}

test("Tools Query: the Geo tab draws the route over the server's base map, nothing refused by the CSP", async (t) => {
  const base = await start();
  await routeOverBasemap(t, base, "tile.openstreetmap.org", ["OpenStreetMap", "None"]);
});

test("Tools Query: with base maps in the tools configuration, the Geo tab offers those", async (t) => {
  writeFileSync(join(dir, "tools.yaml"), `basemaps:
  - {title: Example tiles, tiles: "https://tiles.example/{z}/{x}/{y}.png", attribution: "<i>Example</i>"}
`);
  const base = await start(["--tools-config", join(dir, "tools.yaml")]);
  await routeOverBasemap(t, base, "tiles.example", ["Example tiles", "None"]);
});
