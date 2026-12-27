// The count beside each layer of the Map page (#464): what the map draws under the filters
// and the drawn area, the same whether the layer's filter panel is open or closed, with the
// features that have no geometry shown apart. In Chromium, on the guide's sample network and
// two stations without a geometry. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync, rmSync } from "node:fs";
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

// Two stations without a geometry, beside the network's ten with one.
const UNLOCATED = `@prefix ex: <https://example.org/rail#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:XU1 a ex:Station ; rdfs:label "Unlocated One" ; ex:code "XU1" .
ex:XU2 a ex:Station ; rdfs:label "Unlocated Two" ; ex:code "XU2" .
`;
// Round Brussels: its three stations.
const BRUSSELS = "POLYGON((4.30 50.80, 4.40 50.80, 4.40 50.88, 4.30 50.88, 4.30 50.80))";

let server;
let browser;
let base;
let dir;

/** Starts `tripletrail serve` with the sample network on a free port, and waits until it is ready. */
async function start(extra) {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--load", extra], {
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
  dir = mkdtempSync(join(tmpdir(), "tt-map-counts-"));
  const extra = join(dir, "unlocated.ttl");
  writeFileSync(extra, UNLOCATED);
  ({ child: server, address: base } = await start(extra));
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

/** The Station row's count and its note on features without a location, once counted. */
async function stationCount(page) {
  const entry = page.locator('#map-layers .map-entry[data-id="Station"]');
  await entry.locator(".map-count:not(.map-counting)").waitFor();
  const count = (await entry.locator(".map-count").innerText()).trim();
  const note = entry.locator(".map-unlocated");
  const apart = (await note.isVisible()) ? (await note.innerText()).trim() : "";
  return { count, apart };
}

/** The facets' own answer for the stations, with these query parameters. */
async function facets(query = "") {
  const r = await fetch(base + "/ds/tiles/facets/Station" + query);
  assert.equal(r.status, 200);
  return r.json();
}

test("Map counts: a layer counts what it draws, before and after its filter panel opens", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/map/ds");
  const closed = await stationCount(page);
  const answer = await facets();
  assert.equal(answer.features, 10);
  assert.equal(answer.unlocated, 2);
  // Ten drawn, not the class's twelve; the two without a geometry said apart.
  assert.equal(closed.count, "10");
  assert.equal(closed.apart, "· 2 without a location");
  // Several layers: Show all and Hide all head the list (#656).
  await page.locator("#map-layers .map-all").getByRole("button", { name: "Show all" }).waitFor();
  assert.equal(await page.locator("#map-layers .map-all").getByRole("button", { name: "Hide all" }).count(), 1);
  await page.getByTitle("Filter Station by its values").click();
  await page.locator('#map-layers .map-entry[data-id="Station"] .map-facets').getByText(/Counting…/).waitFor({ state: "detached" });
  assert.deepEqual(await stationCount(page), closed, "the count did not change as its panel opened");
});

test("Map counts: an area counts only what is in it, with either relation, panel open or not", async (t) => {
  for (const rel of ["intersects", "within"]) {
    const query = "?area=" + encodeURIComponent(BRUSSELS) + (rel === "within" ? "&rel=within" : "");
    const answer = await facets(query);
    assert.equal(answer.features, 3, rel);
    const page = await open(t);
    await page.goto(base + "/$/ui/map/ds" + query);
    const closed = await stationCount(page);
    // Only located features meet an area: none said apart.
    assert.deepEqual(closed, { count: "3", apart: "" }, rel);
    await page.getByTitle("Filter Station by its values").click();
    await page.locator('#map-layers .map-entry[data-id="Station"] .map-facets').getByText(/Counting…/).waitFor({ state: "detached" });
    assert.deepEqual(await stationCount(page), closed, rel);
  }
});

test("Map counts: a layer not counted within the query memory shows a dash and why (#994)", async (t) => {
  const page = await open(t);
  // The server's answer, with the stations marked as one too large for the query memory.
  await page.route(/\/ds\/tiles\/facets\?/, async (route) => {
    const response = await route.fetch();
    const out = await response.json();
    for (const c of out.collections) {
      if (c.collection !== "Station") continue;
      Object.assign(c, { counted: false, features: null, unlocated: null, facets: [], error: "too large" });
    }
    out.uncounted = ["Station"];
    await route.fulfill({ response, json: out });
  });
  await page.goto(base + "/$/ui/map/ds");
  const entry = page.locator('#map-layers .map-entry[data-id="Station"]');
  assert.deepEqual(await stationCount(page), { count: "–", apart: "" });
  assert.equal(await entry.locator(".map-count").getAttribute("title"), "Not counted: too large");
  // The other layers keep their counts.
  const other = page.locator('#map-layers .map-entry:not([data-id="Station"]) .map-count:not(.map-counting)').first();
  await other.waitFor();
  assert.match((await other.innerText()).trim(), /^\d/);
});
