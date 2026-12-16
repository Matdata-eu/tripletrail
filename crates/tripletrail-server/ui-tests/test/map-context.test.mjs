// The Map page's context menu (#1216): a right-click on the map opens a menu for that place:
// copy its coordinates, what is here (the features under it, each opening its describe page),
// measure from here, and more. It closes on Esc or a click outside it, its items take the arrow
// keys, and Shift+right-click leaves the browser's own menu. In Chromium, on the guide's sample
// network. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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


/** The Map page centred on Brussels-Central (4.3571, 50.8456) at zoom 14, its tiles drawn;
 *  answers the page and the centre of the map on the screen. */
async function openMap(t) {
  const page = await open(t);
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"], { origin: base });
  const tile = page.waitForResponse((r) => /\/ds\/tiles\/[^/]+\/\d+\/\d+\/\d+\.mvt/.test(r.url()) && r.status() === 200);
  await page.goto(`${base}/$/ui/map/ds#14/50.8456/4.3571`);
  await tile;
  await page.waitForLoadState("networkidle");
  const box = await page.locator("#map-canvas canvas").first().boundingBox();
  return { page, x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

const labels = (page) => page.locator("#map-menu .map-menu-item").evaluateAll((all) => all.map((a) => a.dataset.item));

test("a right-click opens the menu; Copy puts the place on the clipboard; Esc closes it", async (t) => {
  const { page, x, y } = await openMap(t);
  // Off every feature: no "What's here?".
  await page.mouse.click(x + 150, y + 120, { button: "right" });
  const menu = page.locator("#map-menu");
  await menu.waitFor();
  assert.deepEqual(await labels(page), ["copy", "copy-wkt", "measure", "near", "center", "zoom", "osm"]);
  // The first item has the focus, and the arrow keys move it.
  assert.equal(await page.evaluate(() => document.activeElement.dataset.item), "copy");
  await page.keyboard.press("ArrowDown");
  assert.equal(await page.evaluate(() => document.activeElement.dataset.item), "copy-wkt");
  await page.keyboard.press("End");
  assert.equal(await page.evaluate(() => document.activeElement.dataset.item), "osm");
  assert.match(await menu.locator("[data-item=osm]").getAttribute("href"), /^https:\/\/www\.openstreetmap\.org\/\?mlat=50\.8\d+&mlon=4\.3\d+#map=14\//);
  await page.keyboard.press("Escape");
  assert.equal(await menu.count(), 0);
  // Copy: "lat, lon".
  await page.mouse.click(x, y + 120, { button: "right" });
  await menu.locator("[data-item=copy]").click();
  assert.equal(await menu.count(), 0, "it closes once used");
  assert.match(await page.evaluate(() => navigator.clipboard.readText()), /^50\.8\d{4}, 4\.3\d{4}$/);
  // A click outside closes it.
  await page.mouse.click(x + 150, y + 120, { button: "right" });
  await menu.waitFor();
  await page.locator("#map-layers").click();
  assert.equal(await menu.count(), 0);
});

test("What's here? lists the station under the click and opens its describe page", async (t) => {
  const { page, x, y } = await openMap(t);
  await page.mouse.click(x, y, { button: "right" });
  await page.locator("#map-menu [data-item=here]").click();
  // The sections that end there are under it too: the station's link opens its page beside the map.
  await page.locator(".map-popup a", { hasText: "Brussels-Central" }).click();
  await page.frameLocator("#map-detail iframe").getByText("Brussels-Central").first().waitFor();
  assert.match(page.url(), /feature=https%3A%2F%2Fexample\.org%2Frail%23BXC/);
});

test("Measure from here starts a length at the place; Shift+right-click opens no menu", async (t) => {
  const { page, x, y } = await openMap(t);
  await page.mouse.click(x, y + 120, { button: "right" });
  await page.locator("#map-menu [data-item=measure]").click();
  await page.mouse.click(x + 100, y + 120);
  await page.locator("#map-tools").getByText(/\d+ m\b|\d[\d.,]* km/).first().waitFor();
  await page.keyboard.press("Escape");
  await page.keyboard.down("Shift");
  await page.mouse.click(x + 150, y - 100, { button: "right" });
  await page.keyboard.up("Shift");
  await page.waitForTimeout(200);
  assert.equal(await page.locator("#map-menu").count(), 0);
});

test("a long press on touch opens the menu", async (t) => {
  const { page, x, y } = await openMap(t);
  await page.evaluate(([x, y]) => {
    const target = document.querySelector("#map-canvas .maplibregl-canvas-container");
    const touch = new Touch({ identifier: 1, target, clientX: x, clientY: y + 120 });
    target.dispatchEvent(new TouchEvent("touchstart", { touches: [touch], changedTouches: [touch], bubbles: true }));
  }, [x, y]);
  await page.locator("#map-menu").waitFor();
  assert.equal((await labels(page))[0], "copy");
  // The finger lifts: a phone may then send a tap's touch and mouse events, which leave it open.
  await page.evaluate(([x, y]) => {
    const target = document.querySelector("#map-canvas .maplibregl-canvas-container");
    const touch = new Touch({ identifier: 1, target, clientX: x, clientY: y + 120 });
    target.dispatchEvent(new TouchEvent("touchend", { touches: [], changedTouches: [touch], bubbles: true }));
    target.dispatchEvent(new TouchEvent("touchstart", { touches: [touch], changedTouches: [touch], bubbles: true }));
    target.dispatchEvent(new TouchEvent("touchend", { touches: [], changedTouches: [touch], bubbles: true }));
    target.dispatchEvent(new MouseEvent("mousedown", { clientX: x, clientY: y + 120, bubbles: true }));
  }, [x, y]);
  await page.waitForTimeout(100);
  assert.equal(await page.locator("#map-menu").count(), 1, "the release of the long press closed the menu");
  // A later tap elsewhere closes it.
  await page.waitForTimeout(700);
  await page.mouse.click(x - 150, y - 100);
  await page.locator("#map-menu").waitFor({ state: "detached" });
});

test("building the map again leaves no extra key listener on window", async (t) => {
  const { page } = await openMap(t);
  const cdp = await page.context().newCDPSession(page);
  const keyListeners = async () => {
    const { result } = await cdp.send("Runtime.evaluate", { expression: "window" });
    const { listeners } = await cdp.send("DOMDebugger.getEventListeners", { objectId: result.objectId });
    return listeners.filter((l) => l.type === "keydown").length;
  };
  const before = await keyListeners();
  for (let i = 0; i < 3; i++) {
    // To another page and back: the map is torn down and built again.
    const tile = page.waitForResponse((r) => /\/ds\/tiles\//.test(r.url()) && r.status() === 200);
    await page.evaluate(() => { history.pushState(null, "", location.pathname.replace(/map\/.*/, "query")); dispatchEvent(new PopStateEvent("popstate")); });
    await page.waitForFunction(() => document.body.dataset.page !== "map");
    await page.goBack();
    await page.waitForFunction(() => document.body.dataset.page === "map");
    await tile;
  }
  assert.equal(await keyListeners(), before);
  // Esc still closes the menu.
  const box = await page.locator("#map-canvas canvas").first().boundingBox();
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2, { button: "right" });
  await page.locator("#map-menu").waitFor();
  await page.keyboard.press("Escape");
  await page.locator("#map-menu").waitFor({ state: "detached" });
});
