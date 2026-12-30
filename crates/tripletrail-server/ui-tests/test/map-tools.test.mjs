// The Map page's Tools as a user works them (QA journey 3): an area drawn on the map filters
// every layer and goes into the page's link, a layer's filters count only what is in it, Clear
// area shows everything again, and Measure gives a length. In Chromium, on the guide's sample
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
async function open(t, device = { viewport: { width: 1500, height: 1000 } }) {
  const context = await browser.newContext(device);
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

/** The map page with its layers listed and its first tiles drawn. */
async function openMap(t, query = "", device) {
  const page = await open(t, device);
  const tile = page.waitForResponse((r) => /\/ds\/tiles\/[^/]+\/\d+\/\d+\/\d+\.mvt/.test(r.url()) && r.status() === 200);
  await page.goto(base + "/$/ui/map/ds" + query);
  await page.locator("#map-layers").getByText("Station").first().waitFor();
  await tile;
  return page;
}

const tools = (page) => page.getByTitle("Tools: filter by an area, measure, coordinates");

test("Map Tools: a rectangle filters the layers and goes into the link; Clear area takes it out", async (t) => {
  const page = await openMap(t);
  await tools(page).click();
  const panel = page.locator("#map-tools");
  await panel.getByRole("button", { name: "Rectangle" }).click();
  const box = await page.locator("#map-canvas").boundingBox();
  const cx = box.x + box.width / 2;
  const cy = box.y + box.height / 2;
  // Corners left of the centre: the Tools panel covers the right of the map.
  await page.mouse.click(cx - box.width / 3, cy - box.height / 4);
  await page.waitForTimeout(300);
  await page.mouse.click(cx, cy + box.height / 4);
  await panel.getByText(/An area of [\d.,]+ km²/).waitFor();
  assert.match(decodeURIComponent(page.url()), /[?&]area=POLYGON\(\(/, "the area is in the page's link");

  // A layer's filters count only the features in the area: fewer than all ten stations.
  await page.getByTitle("Filter Station by its values").click();
  await page.waitForFunction(() => {
    const row = [...document.querySelectorAll("#map-layers .map-layer")].find((r) => /\bStation\b/.test(r.innerText));
    const n = row && Number((row.innerText.match(/\b(\d+)\b/) || [])[1]);
    return n > 0 && n < 10;
  });

  await panel.getByRole("button", { name: "Clear area" }).click();
  await panel.getByText(/No area/).waitFor();
  await page.waitForFunction(() => !/[?&]area=/.test(location.search));
});

test("Map Tools: Measure draws a line and gives its length and each leg's bearing", async (t) => {
  const page = await openMap(t);
  await tools(page).click();
  const panel = page.locator("#map-tools");
  await panel.getByRole("button", { name: "Distance" }).click();
  const box = await page.locator("#map-canvas").boundingBox();
  const y = box.y + box.height / 2;
  await page.mouse.click(box.x + box.width * 0.15, y);
  await page.waitForTimeout(300);
  await page.mouse.dblclick(box.x + box.width * 0.45, y);
  await panel.getByText(/Length/).waitFor();
  const text = (await panel.innerText()).replace(/\s+/g, " ");
  assert.match(text, /\d+(\.\d+)? km/, "a length in km");
  assert.match(text, /\d+° [NESW]/, "a bearing");
  // Measuring filters nothing: the link has no area.
  assert.doesNotMatch(page.url(), /[?&]area=/);
});

const PHONE = { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true };

/** Whether the map itself, not a panel over it, is at `x, y`. */
const onMap = (page, x, y) => page.evaluate(([x, y]) => document.elementFromPoint(x, y)?.id === "map-canvas" ||
  document.elementFromPoint(x, y)?.classList.contains("maplibregl-canvas"), [x, y]);

test("Map Tools on a phone: the panel folds while a rectangle is drawn over the map (#1381)", async (t) => {
  const page = await openMap(t, "", PHONE);
  await page.locator("#map-canvas").scrollIntoViewIfNeeded();
  await tools(page).tap();
  const panel = page.locator("#map-tools");
  await panel.getByRole("button", { name: "Rectangle" }).tap();
  // Folded to a strip: the hint, Stop and Show tools; the map is free to draw on.
  await panel.getByRole("button", { name: "Show tools" }).waitFor();
  assert.ok(await panel.evaluate((p) => p.classList.contains("folded")));
  const strip = await panel.boundingBox();
  const map = await page.locator("#map-canvas").boundingBox();
  assert.ok(strip.height < map.height / 3, `the strip is ${strip.height} px of a ${map.height} px map`);
  // Corners as far apart as the desktop test's, on the map and not on the strip.
  const a = [map.x + map.width * 0.15, map.y + map.height * 0.2];
  const b = [map.x + map.width * 0.6, map.y + map.height * 0.85];
  for (const [x, y] of [a, b]) assert.ok(await onMap(page, x, y), `the map is under ${x}, ${y}`);
  await page.touchscreen.tap(...a);
  await page.waitForTimeout(300);
  await page.touchscreen.tap(...b);
  await panel.getByText(/An area of [\d.,]+ km²/).waitFor();
  assert.match(decodeURIComponent(page.url()), /[?&]area=POLYGON\(\(/);
  assert.equal(await panel.evaluate((p) => p.classList.contains("folded")), false, "the whole panel is back");

  // Show tools unfolds the panel while the tool is still on; Stop ends it.
  await panel.getByRole("button", { name: "Polygon" }).tap();
  await panel.getByRole("button", { name: "Show tools" }).tap();
  await panel.getByRole("button", { name: "Polygon", pressed: true }).waitFor();
  await panel.getByRole("button", { name: "Polygon" }).tap();
  await panel.getByRole("button", { name: "Polygon", pressed: false }).waitFor();
});

test("Map Tools on a phone: Base map opens above the Tools panel (#1381)", async (t) => {
  const page = await openMap(t, "", PHONE);
  await page.locator("#map-canvas").scrollIntoViewIfNeeded();
  await tools(page).tap();
  await page.locator("#map-tools").getByRole("button", { name: "Rectangle" }).waitFor();
  await page.getByRole("button", { name: "Base map" }).tap();
  const menu = page.getByRole("menu", { name: "Base map" });
  await menu.waitFor();
  const item = menu.getByRole("menuitemradio").first();
  const box = await item.boundingBox();
  const hit = await page.evaluate(([x, y]) => !!document.elementFromPoint(x, y)?.closest(".map-basemaps"),
    [box.x + box.width / 2, box.y + box.height / 2]);
  assert.ok(hit, "the menu, not the panel, is on top");
});

test("Map Tools on a wide screen: the panel stays whole while a tool is on", async (t) => {
  const page = await openMap(t);
  await tools(page).click();
  const panel = page.locator("#map-tools");
  await panel.getByRole("button", { name: "Rectangle" }).click();
  await panel.getByRole("button", { name: "Rectangle", pressed: true }).waitFor();
  assert.equal(await panel.evaluate((p) => p.classList.contains("folded")), false);
  await page.keyboard.press("Escape");
});

for (const theme of ["light", "dark"]) {
  test(`Map Tools in the ${theme} theme: the open ruler, and the chosen tool under the pointer, can be read (#2623)`, async (t) => {
    const page = await open(t);
    await page.addInitScript((theme) => localStorage.setItem("tripletrail-theme", theme), theme);
    await page.goto(base + "/$/ui/map/ds");
    await page.locator("#map-layers").getByText("Station").first().waitFor();
    assert.equal(await page.evaluate(() => document.documentElement.dataset.theme), theme);
    /** The element's colour, what is behind it, and the contrast of the two. */
    const seen = (of) => of.evaluate((e) => {
      // Any colour, as the browser paints it.
      const canvas = Object.assign(document.createElement("canvas"), { width: 1, height: 1 }).getContext("2d");
      const painted = (...colours) => {
        canvas.clearRect(0, 0, 1, 1);
        for (const c of colours) { canvas.fillStyle = c; canvas.fillRect(0, 0, 1, 1); }
        return [...canvas.getImageData(0, 0, 1, 1).data.slice(0, 3)];
      };
      const behind = [];
      for (let n = e; n; n = n.parentElement) behind.unshift(getComputedStyle(n).backgroundColor);
      const light = (rgb) => rgb.map((v) => v / 255).map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4))
        .reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i], 0);
      const back = painted("#fff", ...behind);
      const [a, b] = [painted("#fff", ...behind, getComputedStyle(e).color), back].map(light).sort((x, y) => y - x);
      return { back: back.join(), contrast: (a + 0.05) / (b + 0.05) };
    });
    const ruler = tools(page);
    const closed = await seen(ruler);
    await ruler.click();
    const panel = page.locator("#map-tools");
    const tool = panel.getByRole("button", { name: "Polygon" });
    await tool.click();
    await page.waitForFunction(() => document.querySelector("#map-tools .btn.primary:hover"));
    // A colour that fades in has its last value.
    const settled = () => page.evaluate(() => Promise.all(document.getAnimations().map((a) => a.finished.catch(() => null))));
    await settled();
    const chosen = await seen(tool);
    assert.ok(chosen.contrast >= 4.5, `the chosen tool under the pointer: ${chosen.contrast.toFixed(1)}:1`);
    const opened = await seen(ruler);
    assert.ok(opened.contrast >= 3, `the ruler with its panel open: ${opened.contrast.toFixed(1)}:1`);
    assert.notEqual(opened.back, closed.back, "the open ruler looks like the closed one");
  });
}
