// The Map page's OGC API panel (#1215): the dataset's OGC API landing URL with Copy, the URL of
// each layer in view, short QGIS steps, and whether the caller may edit a layer (Part 4). In
// Chromium, on the guide's sample network; base-path.test.mjs checks it behind a path prefix.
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

test("the OGC API panel gives the landing URL, the layers in view, QGIS steps and who may edit", async (t) => {
  const page = await open(t);
  await page.goto(`${base}/$/ui/map/ds`, { waitUntil: "networkidle" });
  await page.click("#map-ogc-btn");
  const dlg = page.locator("#map-ogc");
  await dlg.waitFor();
  assert.equal((await page.textContent("#map-ogc-url")).trim(), `${base}/ds/ogc`);
  assert.match(await dlg.locator(".map-ogc-steps").textContent(), /OGC API – Features/);
  const layers = dlg.locator(".map-ogc-layer");
  await layers.first().waitFor();
  assert.ok((await layers.count()) > 0);
  const url = (await layers.first().locator("code.map-ogc-url").textContent()).trim();
  assert.ok(url.startsWith(`${base}/ds/ogc/collections/`), url);
  // Without access control, anyone may write: the layer says so.
  await page.waitForSelector(".map-ogc-edit.ok");
  assert.match(await dlg.locator(".map-ogc-edit").first().textContent(), /you may edit it/);
  // Copy puts the landing URL on the clipboard.
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"], { origin: base });
  await dlg.locator(".map-ogc-home button").first().click();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), `${base}/ds/ogc`);
});

test("the OGC API panel says when no layer is in view", async (t) => {
  const page = await open(t);
  await page.goto(`${base}/$/ui/map/ds`, { waitUntil: "networkidle" });
  // Hide every layer, then open the panel.
  await page.click("#map-layers .map-all button:has-text('Hide all')");
  await page.click("#map-ogc-btn");
  // The panel first says it is reading the OGC API (#1256): wait for its answer, not the panel.
  await page.locator("#map-ogc").getByText(/No layer is shown on the map right now/).waitFor();
  assert.doesNotMatch(await page.locator("#map-ogc").textContent(), /Reading the OGC API/);
});
