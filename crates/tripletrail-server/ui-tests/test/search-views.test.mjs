// The Search page's results (#1267): the Table sorted by a header, Columns (n), a page of 50 at
// a time with Show 50 more, and the Cards view, in Chromium. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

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
// The guide's sample network and 120 made-up poles, enough to page through.
const network = join(mkdtempSync(join(tmpdir(), "tt-views-")), "data.ttl");
writeFileSync(network, readFileSync(join(workspace, "docs", "guide", "data", "network.ttl"), "utf8") +
  Array.from({ length: 120 }, (_, i) => `ex:P${String(i).padStart(3, "0")} a ex:Pole ; rdfs:label "Pole ${String(i).padStart(3, "0")}" ; ex:height ${i % 7} .`).join("\n") + "\n");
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

const count = (page) => page.locator("#sb-count");
const flat = async (loc) => (await loc.innerText()).replace(/\s+/g, " ").trim();
/** A link as today's page makes it: the model as JSON in `m`. */
const link = (m) => base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify(m));


const rows = (page) => page.locator("#sb-results tbody tr");
const names = (page) => page.locator("#sb-results tbody th.sb-name a").allInnerTexts();
const model = async (page) => JSON.parse(new URL(page.url()).searchParams.get("m"));

test("Results: a click on a header sorts, the other way on a second click, and a reload keeps it", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Section", show: ["lengthKm"] }));
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  const header = page.locator("#sb-results thead th", { hasText: /lengthKm/i });
  assert.equal(await header.getAttribute("aria-sort"), "none");
  await header.getByRole("button").click();
  await page.locator("#sb-results thead th[aria-sort=ascending]", { hasText: /lengthKm/i }).waitFor();
  assert.deepEqual((await model(page)).sort, { key: "lengthKm", desc: false });
  const km = async () => (await page.locator("#sb-results tbody td.num").allInnerTexts()).map(Number);
  const up = await km();
  assert.deepEqual(up, [...up].sort((a, b) => a - b));
  await header.getByRole("button").click();
  await page.locator("#sb-results thead th[aria-sort=descending]", { hasText: /lengthKm/i }).waitFor();
  const down = await km();
  assert.deepEqual(down, [...up].reverse());
  // The focus stays on the header that sorts.
  assert.match(await page.evaluate(() => document.activeElement.className), /sb-sort/);
  await page.reload();
  await page.locator("#sb-results thead th[aria-sort=descending]", { hasText: /lengthKm/i }).waitFor();
  assert.deepEqual(await km(), down);
});

test("Results: 50 at a time, and Show 50 more adds the next ones", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Pole" }));
  await count(page).filter({ hasText: "120 of 120 Pole" }).waitFor();
  assert.equal(await rows(page).count(), 50);
  assert.match(await flat(page.locator(".sb-foot")), /1–50 of 120/);
  await page.locator("#sb-more").click();
  await page.locator(".sb-foot", { hasText: "1–100 of 120" }).waitFor();
  assert.equal(await rows(page).count(), 100);
  // The first new row has the focus, and the rows follow on in order.
  assert.equal(await page.evaluate(() => document.activeElement.textContent), "Pole 050");
  await page.locator("#sb-more", { hasText: "Show 20 more" }).click();
  await page.locator(".sb-foot", { hasText: "1–120 of 120" }).waitFor();
  const all = await names(page);
  assert.deepEqual(all, Array.from({ length: 120 }, (_, i) => `Pole ${String(i).padStart(3, "0")}`));
  assert.equal(await page.locator("#sb-more").count(), 0);
  // A new search starts again from the first page.
  await page.locator("#sb-q").fill("Pole 01");
  await count(page).filter({ hasText: "10 of 120 Pole" }).waitFor();
  assert.equal(await rows(page).count(), 10);
});

test("Results: Columns stays open, and takes ticks made faster than the search (#2269)", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station" }));
  await count(page).filter({ hasText: "10 of 10 Station" }).waitFor();
  await page.locator(".sb-columns summary").click();
  // Both in one go: no search answers between them.
  const keys = await page.evaluate(() => {
    const boxes = [...document.querySelectorAll(".sb-columns-list input")].slice(0, 2);
    boxes[1].focus();
    for (const b of boxes) b.click();
    return boxes.map((b) => b.value);
  });
  assert.equal(keys.length, 2);
  await page.locator(".sb-columns summary", { hasText: "Columns (2)" }).waitFor();
  assert.deepEqual((await model(page)).show, keys);
  assert.equal(await page.locator(".sb-columns").evaluate((d) => d.open), true);
  assert.equal(await page.evaluate(() => document.activeElement.value), keys[1], "the focus stays on the tick");
  await page.keyboard.press("Escape");
  assert.equal(await page.locator(".sb-columns").evaluate((d) => d.open), false);
});

test("Results: Columns picks the shown properties, and Cards shows them per result", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station" }));
  await count(page).filter({ hasText: "10 of 10 Station" }).waitFor();
  await page.locator(".sb-columns summary").click();
  await page.getByRole("group", { name: "Columns" }).getByLabel("code").check();
  await page.locator("#sb-results thead th", { hasText: /^code$/i }).waitFor();
  assert.deepEqual((await model(page)).show, ["code"]);
  assert.match(await flat(page.locator(".sb-columns summary")), /Columns \(1\)/);
  // Each row opens its describe page, and Explore in the Open in column.
  const first = rows(page).first();
  assert.match(await first.locator("th.sb-name a").getAttribute("href"), /describe|\/ds\//);
  assert.match(await first.locator(".sb-open a", { hasText: "Explore" }).getAttribute("href"), /\/explore\/ds\?iri=/);
  // Cards: one per result, with the class and the shown property; the link keeps the view.
  await page.getByRole("radio", { name: "Cards" }).click();
  await page.locator(".sb-cards").waitFor();
  assert.equal(await page.locator(".sb-cards > li").count(), 10);
  const card = page.locator(".sb-cardx", { hasText: "Mechelen" });
  assert.match(await flat(card), /Station/);
  assert.match(await flat(card), /code MEC/);
  assert.equal((await model(page)).view, "cards");
  await page.reload();
  await page.locator(".sb-cards").waitFor();
  assert.equal(await page.getByRole("radio", { name: "Cards" }).getAttribute("aria-checked"), "true");
  // The view is the page's own: the server is not sent it.
  assert.doesNotMatch(await page.locator("#sb-sparql").textContent(), /cards/);
});
