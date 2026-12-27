// The Map page goes to the data when the server gives the layers' extents late (#1947): it reads
// them in the background, and answers without those it does not have yet. In Chromium.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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

const BRIDGE = `@prefix ex: <https://example.org/rail#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:B1 a ex:Bridge ; geo:hasGeometry [ geo:asWKT "LINESTRING(4 50, 4.5 50.5)"^^geo:wktLiteral ] .`;

let server;
let browser;
let base;
let dir;

/** Starts `tripletrail serve` on a free port, and waits until it is ready. */
async function start(data) {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", data], {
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
  dir = mkdtempSync(join(tmpdir(), "tt-map-fit-"));
  const data = join(dir, "bridges.ttl");
  writeFileSync(data, BRIDGE);
  ({ child: server, address: base } = await start(data));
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

/** Takes the extents out of the first `n` answers; the count of the requests so far. */
async function late(page, n) {
  const asked = { count: 0 };
  await page.route(/\/ogc\/collections(\?|$)/, async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    if (++asked.count <= n) for (const c of body.collections) delete c.extent;
    await route.fulfill({ response, json: body });
  });
  return asked;
}
/** Zoom, latitude and longitude of the map, from the page's link. */
const place = (page) => page.evaluate(() => location.hash.slice(1).split("/").map(Number));

test("the map goes to the data when the extents come at the third request (#1947)", async (t) => {
  const page = await open(t);
  const asked = await late(page, 2);
  await page.goto(base + "/$/ui/map/ds");
  // Until then the page says what it waits for.
  await page.locator("#map-status", { hasText: "finding where the data is" }).waitFor();
  await page.waitForFunction(() => Number(location.hash.slice(1).split("/")[0]) > 7);
  const [, lat, lon] = await place(page);
  assert.ok(Math.abs(lat - 50.25) < 0.1 && Math.abs(lon - 4.25) < 0.1, `at ${lat}, ${lon}`);
  await page.locator("#map-status", { hasText: /^zoom [\d.]+$/ }).waitFor();
  assert.equal(asked.count, 3);
});

test("a map moved meanwhile stays where it is (#1947)", async (t) => {
  const page = await open(t);
  const asked = await late(page, 1);
  await page.goto(base + "/$/ui/map/ds");
  await page.locator("#map-status", { hasText: "finding where the data is" }).waitFor();
  await page.locator(".maplibregl-ctrl-zoom-in").click();
  while (asked.count < 2) await page.waitForTimeout(50);
  await page.waitForTimeout(1000);
  const [zoom] = await place(page);
  assert.ok(zoom < 4, `zoom ${zoom}`);
  assert.match(await page.locator("#map-status").textContent(), /^zoom [\d.]+$/);
});

test("a map opened at a place stays there (#1947)", async (t) => {
  const page = await open(t);
  const asked = await late(page, 1);
  await page.goto(base + "/$/ui/map/ds#5/10/20");
  await page.locator("#map-status", { hasText: "zoom 5.0" }).waitFor();
  await page.waitForTimeout(1500);
  assert.deepEqual(await place(page), [5, 10, 20]);
  assert.equal(asked.count, 0, "no extents are asked");
});
