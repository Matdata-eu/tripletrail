// The Map page's feature card on a phone (#2068) and by keyboard, and the admin UI's link past
// the top bar (#2069), in Chromium.

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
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

let dir;
let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "ui-map-card-"));
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--ui", "admin,tools"], { stdio: ["ignore", "pipe", "pipe"] });
  base = await new Promise((done, fail) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) done(m[1]);
    };
    server.stdout.on("data", look);
    server.stderr.on("data", look);
    server.on("exit", (code) => fail(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 600; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
  if (server) await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page that reaches only the test's server; errors on it fail the test. */
async function open(t, options = {}) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, ...options });
  await context.addInitScript(() => { try { localStorage.setItem("tripletrail-tour", "9999"); } catch (e) { /* no storage */ } });
  await context.route((url) => !url.href.startsWith(base), (route) => route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

const PHONE = { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true };

/** Whether the card's name and its close button are on the screen, not under anything. */
const inSight = (page) => page.evaluate(() => [".map-name", ".close"].every((s) => {
  const e = document.querySelector("#map-detail .map-detail-head " + s);
  const b = e.getBoundingClientRect();
  return b.width > 0 && b.top >= 0 && b.bottom <= innerHeight && b.left >= 0 && b.right <= innerWidth && e.contains(document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2));
}));
/** Opens the map and waits for its find box. */
async function openMap(page) {
  await page.goto(base + "/$/ui/map/ds");
  await page.locator("#map-layers").getByText("Station").waitFor();
  await page.locator("#map-canvas canvas").waitFor();
}
/** Finds `name` in the box, by keyboard. */
async function find(page, name) {
  await page.locator(".map-find").focus();
  await page.keyboard.type(name);
  await page.locator(".map-found-item", { hasText: name }).first().waitFor();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.locator("#map-detail:not([hidden])").waitFor();
}

/** Where the station's dot is on the screen, once the map stands still: the middle of the pixels
 *  in the layer's colour (the ring around a chosen one tints it), over the map only. */
async function dot(page) {
  let last = null;
  for (let i = 0; i < 40; i++) {
    const shot = (await page.screenshot({ scale: "css" })).toString("base64");
    const at = await page.evaluate(async (png) => {
      const [r, g, b] = getComputedStyle([...document.querySelectorAll(".map-entry")].find((e) => /Station/.test(e.textContent)).querySelector(".map-swatch")).backgroundColor.match(/\d+/g).map(Number);
      const img = new Image();
      img.src = "data:image/png;base64," + png;
      await img.decode();
      const c = Object.assign(document.createElement("canvas"), { width: img.width, height: img.height }).getContext("2d");
      c.drawImage(img, 0, 0);
      const { data } = c.getImageData(0, 0, img.width, img.height);
      const map = document.getElementById("map-canvas").getBoundingClientRect();
      const card = document.getElementById("map-detail");
      const bottom = Math.min(map.bottom, img.height, card.hidden ? Infinity : card.getBoundingClientRect().top);
      let n = 0, x = 0, y = 0;
      for (let v = Math.max(0, Math.ceil(map.top)); v < bottom; v++) for (let u = 0; u < img.width; u++) {
        const k = 4 * (v * img.width + u);
        if (Math.abs(data[k] - r) + Math.abs(data[k + 1] - g) + Math.abs(data[k + 2] - b) < 110) { n++; x += u; y += v; }
      }
      return n > 20 ? { x: Math.round(x / n), y: Math.round(y / n) } : null;
    }, shot);
    if (at && last && at.x === last.x && at.y === last.y) return at;
    last = at;
    await page.waitForTimeout(250);
  }
  assert.fail("no station on the map");
}

test("on a phone, the card of a feature found or tapped is on the screen", async (t) => {
  const page = await open(t, PHONE);
  await openMap(page);
  await find(page, "Brussels-South");
  assert.ok(await inSight(page), "the card of a feature found");
  // The feature is in the part of the map above the card.
  const at = await dot(page);
  const top = await page.evaluate(() => document.getElementById("map-detail").getBoundingClientRect().top);
  assert.ok(at.y < top, `the feature at ${at.y} is above the card at ${top}`);
  await page.locator("#map-detail .close").tap();
  await page.locator("#map-detail").waitFor({ state: "hidden" });
  // Without the sections that meet at the station: a tap on several features lists them first.
  await page.locator(".map-entry", { hasText: "Section" }).locator(".map-eye").tap();
  const now = await dot(page);
  await page.touchscreen.tap(now.x, now.y);
  await page.locator("#map-detail:not([hidden])").waitFor();
  assert.ok(await inSight(page), "the card of a feature tapped");
});

test("by keyboard, the card takes the focus, and Escape closes it and gives the focus back", async (t) => {
  const page = await open(t);
  await openMap(page);
  await find(page, "Brussels-South");
  assert.equal(await page.evaluate(() => document.activeElement.closest("#map-detail") && document.activeElement.textContent), "Brussels-South");
  await page.frameLocator("#map-detail iframe").getByText("Brussels-South").first().waitFor();
  await page.keyboard.press("Tab");
  assert.ok(await page.evaluate(() => !!document.activeElement.closest("#map-detail")));
  await page.keyboard.press("Escape");
  await page.locator("#map-detail").waitFor({ state: "hidden" });
  assert.ok(await page.evaluate(() => document.activeElement.matches(".map-find")));
  assert.ok(!page.url().includes("feature="));
  // From inside the card's page too.
  await page.locator(".map-find").fill("");
  await find(page, "Brussels-South");
  await page.frameLocator("#map-detail iframe").getByText("Brussels-South").first().waitFor();
  await page.waitForFunction(() => document.querySelector("#map-detail iframe").contentDocument.readyState === "complete");
  await page.locator("#map-detail iframe").focus();
  await page.frameLocator("#map-detail iframe").locator("a[href]").first().focus();
  await page.keyboard.press("Escape");
  await page.locator("#map-detail").waitFor({ state: "hidden" });
  assert.ok(await page.evaluate(() => document.activeElement.matches(".map-find")));
});

test("the first Tab of the admin UI's pages reaches a link past the top bar", async (t) => {
  const page = await open(t);
  for (const [path, ready, first] of [["datasets", "#datasets-table tbody tr", "#refresh-btn"], ["map/ds", "#map-layers", null], ["server", "#page-server", null]]) {
    await page.goto(base + "/$/ui/" + path);
    await page.locator(ready).first().waitFor();
    await page.keyboard.press("Tab");
    assert.ok(await page.evaluate(() => document.activeElement.matches(".skip-link")), path);
    const url = page.url();
    await page.keyboard.press("Enter");
    assert.equal(page.url(), url, "the link leaves the address alone");
    await page.keyboard.press("Tab");
    assert.ok(await page.evaluate(() => !!document.activeElement.closest("#main")), path);
    if (first) assert.ok(await page.evaluate((s) => document.activeElement.matches(s), first), path);
  }
});
