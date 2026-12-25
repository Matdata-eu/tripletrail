// The Search page's Sort menu (#1679): the nearest to a place first with its distance, back to the
// sort before when the place goes, in the admin UI and the tools app, in Chromium.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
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
// The guide's sample network, and a class without geometries.
const network = join(mkdtempSync(join(tmpdir(), "tt-sort-")), "data.ttl");
writeFileSync(network, readFileSync(join(workspace, "docs", "guide", "data", "network.ttl"), "utf8") +
  'ex:P1 a ex:Pole ; rdfs:label "Brussels pole" ; ex:height 7 .\n');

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

const count = (page) => page.locator("#sb-count");
const flat = async (loc) => (await loc.innerText()).replace(/\s+/g, " ").trim();
const link = (m) => base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify(m));
const BXS = "https://example.org/rail#BXS";
const model = (page) => JSON.parse(new URL(page.url()).searchParams.get("m"));
const found = (page, text) => count(page).filter({ hasText: text }).waitFor();
/** The names in the table, in its order. */
const names = (page) => page.locator("#sb-results tbody .sb-row-first").allInnerTexts();
const sort = (page) => page.getByLabel("Sort", { exact: true });
const options = (page) => sort(page).locator("option").allInnerTexts();
const header = (page, direction) => page.locator(`#sb-results thead th[aria-sort=${direction}]`);
const near = { geometry: BXS, rel: "dwithin", dist: 30000, label: "Brussels-South" };

for (const [app, path] of [["admin UI", "/$/ui/search/ds"], ["tools app", "/~/ds/search"]]) {
  test(`Sort: the nearest to a place first, with the distance (${app})`, async (t) => {
    const page = await open(t);
    await page.goto(base + path + "?m=" + encodeURIComponent(JSON.stringify({ class: "Station", show: ["code"], area: near })));
    await header(page, "ascending").filter({ hasText: "Station" }).waitFor();
    assert.deepEqual(await options(page), ["Name", "code", "Nearest first"]);
    await sort(page).selectOption({ label: "Nearest first" });
    await header(page, "ascending").filter({ hasText: "Distance" }).waitFor();
    assert.deepEqual(model(page).sort, { distance: "area", desc: false });
    assert.equal(await page.evaluate(() => document.activeElement.id), "sb-sort", "the menu keeps the focus");
    // The place itself first, then outwards, in metres and kilometres.
    assert.deepEqual((await names(page)).slice(0, 3), ["Brussels-South", "Brussels-Central", "Brussels-North"]);
    const far = await page.locator("#sb-results tbody tr td:nth-last-child(2)").allInnerTexts();
    assert.equal(far[0], "0 m");
    assert.ok(far.slice(1).every((x) => /^[\d.]+ km$/.test(x)), far.join());
    const km = far.map((x) => parseFloat(x));
    assert.deepEqual(km, [...km].sort((a, b) => a - b));
    // The header turns it round, and the link keeps it.
    await page.getByRole("button", { name: /^Distance/ }).click();
    await header(page, "descending").filter({ hasText: "Distance" }).waitFor();
    assert.equal((await names(page)).at(-1), "Brussels-South");
    await page.reload();
    await header(page, "descending").filter({ hasText: "Distance" }).waitFor();
    assert.equal(await sort(page).locator("option:checked").innerText(), "Farthest first");
    // The cards and the map's list say it too.
    await sort(page).selectOption({ label: "Nearest first" });
    await header(page, "ascending").filter({ hasText: "Distance" }).waitFor();
    await page.getByRole("radio", { name: "Cards" }).click();
    assert.match(await page.locator(".sb-cardx").first().innerText(), /Brussels-South[\s\S]*Distance\s+0 m/);
    await page.getByRole("radio", { name: "Map" }).click();
    assert.match(await page.locator(".sb-maplist li").nth(1).innerText(), /Brussels-Central [\d.]+ km/);
  });
}

test("Sort: when the place goes, the sort before it is back", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station", show: ["code"], area: near }));
  await header(page, "ascending").filter({ hasText: "Station" }).waitFor();
  await sort(page).selectOption({ label: "code" });
  await header(page, "ascending").filter({ hasText: "code" }).waitFor();
  await sort(page).selectOption({ label: "Nearest first" });
  await header(page, "ascending").filter({ hasText: "Distance" }).waitFor();
  await page.locator("#sb-chips").getByRole("button", { name: /^Remove within/ }).click();
  await found(page, "10 of 10 Station");
  await header(page, "ascending").filter({ hasText: "code" }).waitFor();
  assert.deepEqual(model(page).sort, { key: "code", desc: false });
  assert.deepEqual(await options(page), ["Name", "code"]);
  assert.equal(await page.getByRole("columnheader", { name: /Distance/ }).count(), 0);
  assert.equal(await page.locator("#sb-results .error").count(), 0);
  // A link that sorts by a distance to nothing opens by name.
  await page.goto(link({ class: "Station", sort: { distance: "area", desc: false } }));
  await found(page, "10 of 10 Station");
  await header(page, "ascending").filter({ hasText: "Station" }).waitFor();
});

test("Sort: a search by distance that takes too long offers the name", async (t) => {
  const page = await open(t);
  await page.route(/\/search\/results.*distance/, (route) => route.fulfill({ status: 503, contentType: "text/plain", body: "The query timed out." }));
  await page.goto(link({ class: "Station", area: near, sort: { distance: "area", desc: false } }));
  const said = page.locator("#sb-results [role=alert]");
  await said.waitFor();
  assert.match(await said.innerText(), /timed out\. +Sorting by distance takes longer: choose a smaller distance or area\./);
  await said.getByRole("button", { name: "Sort by name" }).click();
  await header(page, "ascending").filter({ hasText: "Station" }).waitFor();
  assert.equal(model(page).sort, undefined);
});

test("Download: its menu opens over the results in a narrow window too, where the toolbar wraps", async (t) => {
  const page = await open(t);
  await page.setViewportSize({ width: 1100, height: 900 });
  await page.goto(link({ class: "Station", q: "M" }));
  await found(page, "3 of 10 Station");
  for (const width of [1100, 1500, 700, 390]) {
    await page.setViewportSize({ width, height: 900 });
    for (const id of ["sb-download", "sb-sparql-menu"]) {
      await page.locator(`#${id} summary`).click();
      const item = page.locator(`#${id} [role=menuitem]`).first();
      await item.click({ trial: true });
      await page.keyboard.press("Escape");
    }
  }
});
