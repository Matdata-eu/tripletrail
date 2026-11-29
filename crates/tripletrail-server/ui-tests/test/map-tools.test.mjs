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

/** The map page with its layers listed and its first tiles drawn. */
async function openMap(t, query = "") {
  const page = await open(t);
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
