// The Map page's "Colour by" with a value that comes in two datatypes, `160` and `"160"`
// (#1727): one colour, one row in the key and in the filter. In Chromium, on twenty lines.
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

// Eleven bridges at 160 km/h, of which one has its speed as text, and nine at 80.
const BRIDGES = `@prefix ex: <https://example.org/rail#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
` + Array.from({ length: 20 }, (_, i) => {
  const lat = (50 + i / 20).toFixed(2);
  const speed = i === 0 ? '"160"' : i < 11 ? 160 : 80;
  return `ex:B${i} a ex:Bridge ; ex:speed ${speed} ; geo:hasGeometry [ geo:asWKT "LINESTRING(4 ${lat}, 4.5 ${lat})"^^geo:wktLiteral ] .`;
}).join("\n");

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
  dir = mkdtempSync(join(tmpdir(), "tt-map-colour-"));
  const data = join(dir, "bridges.ttl");
  writeFileSync(data, BRIDGES);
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

/** How many pixels of the map have each of these colours (`#rrggbb`). */
async function pixels(page, colours) {
  const png = (await page.locator("#map-canvas canvas, .maplibregl-canvas").first().screenshot()).toString("base64");
  return page.evaluate(async ({ png, colours }) => {
    const bytes = Uint8Array.from(atob(png), (c) => c.charCodeAt(0));
    const image = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
    const ctx = new OffscreenCanvas(image.width, image.height).getContext("2d");
    ctx.drawImage(image, 0, 0);
    const { data } = ctx.getImageData(0, 0, image.width, image.height);
    const near = colours.map((c) => [1, 3, 5].map((i) => parseInt(c.slice(i, i + 2), 16)));
    const seen = colours.map(() => 0);
    for (let i = 0; i < data.length; i += 4) {
      near.forEach((c, k) => { if (c.every((v, j) => Math.abs(v - data[i + j]) < 24)) seen[k]++; });
    }
    return seen;
  }, { png, colours });
}

/** Waits until the lines have the colours of the key. */
async function drawn(page) {
  let seen = [];
  for (let i = 0; i < 50 && !(seen[0] > 50 && seen[1] > 50); i++) {
    await page.waitForTimeout(200);
    seen = await pixels(page, ["#4e79a7", "#f28e2b"]);
  }
  assert.ok(seen[0] > 50 && seen[1] > 50, `pixels of each colour: ${seen}`);
}

/** Opens the map at the lines, and colours them by speed. */
async function colourBySpeed(page) {
  await page.goto(base + "/$/ui/map/ds#8.5/50.4774/4.25");
  await page.getByTitle("Filter Bridge by its values").click();
  await page.locator('#map-layers .map-entry[data-id="Bridge"] .map-colour select').selectOption({ label: "speed" });
}

test("Map colours: a value in two datatypes is one colour, one row in the key and the filter", async (t) => {
  const page = await open(t);
  // At a place the link gives: the server may answer the first request for the layers without
  // their extents (it reads them in the background), and the map then stays at the whole world,
  // where the lines are a few pixels.
  await page.goto(base + "/$/ui/map/ds#8.5/50.4774/4.25");
  await page.getByTitle("Filter Bridge by its values").click();
  const panel = page.locator('#map-layers .map-entry[data-id="Bridge"] .map-facets');
  await panel.locator(".map-colour select").selectOption({ label: "speed" });
  const key = panel.locator(".map-key li");
  await key.first().waitFor();
  assert.deepEqual(await key.allInnerTexts(), ["160", "80"]);
  const rows = panel.locator(".map-value");
  assert.deepEqual((await rows.allInnerTexts()).map((r) => r.split(/\s+/).filter(Boolean)), [["160", "11"], ["80", "9"]]);

  // The lines take the colours of the key.
  await drawn(page);

  // Its filter keeps the features with either.
  await rows.filter({ hasText: "160" }).locator("input").check();
  await page.locator('#map-layers .map-entry[data-id="Bridge"] .map-count', { hasText: /^11$/ }).waitFor();
});

test("Map colours: a colour picked before the map has its style is drawn", async (t) => {
  const page = await open(t);
  // The map takes its style in an animation frame: none for the first three seconds.
  await page.addInitScript(() => {
    const frame = window.requestAnimationFrame.bind(window);
    const from = Date.now() + 3000;
    window.requestAnimationFrame = (f) => (Date.now() < from ? setTimeout(() => frame(f), from - Date.now()) : frame(f));
  });
  await colourBySpeed(page);
  await drawn(page);
});

test("Map colours: a colour picked while the first tiles are on their way is drawn", async (t) => {
  const page = await open(t);
  const asked = [];
  await page.route(/\/tiles\/all\/\d+\/\d+\/\d+/, async (route) => {
    const url = route.request().url();
    asked.push(url);
    if (!url.includes("color.")) await new Promise((r) => setTimeout(r, 2000));
    await route.continue().catch(() => { /* given up */ });
  });
  await colourBySpeed(page);
  await drawn(page);
  assert.ok(!asked[0].includes("color."), `the first tiles were asked with the colour: ${asked[0]}`);
});

test("Map colours: a colour picked as the tiles are asked again after a write is drawn (#2409)", async (t) => {
  const page = await open(t);
  // Slow animation frames, in which the map takes the addresses of its tiles.
  await page.addInitScript(() => {
    const frame = window.requestAnimationFrame.bind(window);
    const cancel = window.cancelAnimationFrame.bind(window);
    const waiting = new Map();
    window.requestAnimationFrame = (f) => {
      if (!window.slowFrames) return frame(f);
      const id = -waiting.size - 1;
      waiting.set(id, setTimeout(() => frame(f), 1000));
      return id;
    };
    window.cancelAnimationFrame = (id) => (waiting.has(id) ? clearTimeout(waiting.get(id)) : cancel(id));
  });
  // The server says that its tiles are of the data before a write, and that they are not any more
  // just after the colour is picked.
  let ready;
  const picked = new Promise((r) => { ready = r; });
  let asked = 0;
  await page.route(/\/tiles\/version/, async (route) => {
    const answer = await (await route.fetch()).json();
    const first = asked++ === 0;
    if (!first) await picked;
    await route.fulfill({ json: { ...answer, tilesBehind: first } }).catch(() => { /* given up */ });
  });
  await page.goto(base + "/$/ui/map/ds#8.5/50.4774/4.25");
  await page.getByTitle("Filter Bridge by its values").click();
  const by = page.locator('#map-layers .map-entry[data-id="Bridge"] .map-colour select');
  await by.waitFor();
  await page.evaluate(() => { window.slowFrames = true; });
  await by.selectOption({ label: "speed" });
  ready();
  await page.waitForTimeout(500);
  await page.evaluate(() => { window.slowFrames = false; });
  await drawn(page);
});
