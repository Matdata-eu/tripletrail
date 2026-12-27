// The Search page's results toolbar (#1268): Save search (kept per dataset in the browser, with
// Saved (n) to open, rename or remove), Download as CSV and the SPARQL menu, in Chromium. `TRIPLETRAIL_BIN` names the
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
const network = join(mkdtempSync(join(tmpdir(), "tt-save-")), "data.ttl");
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
async function open(t, storageState) {
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 }, acceptDownloads: true, storageState });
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
/** A link as today's page makes it: the model as JSON in `m`. */
const link = (m) => base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify(m));
const model = async (page) => JSON.parse(new URL(page.url()).searchParams.get("m"));
const names = (page) => page.locator("#sb-results tbody th.sb-name a").allInnerTexts();

test("Save search: a named search reopens with the same results in a new browser", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station", q: "M", show: ["code"], sort: { key: "code", desc: true } }));
  await count(page).filter({ hasText: /of 10 Station/ }).waitFor();
  const before = await names(page);
  assert.ok(before.length > 0 && before.length < 10, `${before}`);
  assert.equal(await page.locator("#sb-saved summary").count(), 0);
  await page.getByRole("button", { name: "Save search" }).click();
  const name = page.locator("#sb-save-form input[name=name]");
  // The name offered says what is searched for, and has the focus.
  assert.match(await name.inputValue(), /Station, "M"/);
  assert.equal(await page.evaluate(() => document.activeElement.name), "name");
  await name.fill("Stations with an M");
  await name.press("Enter");
  await page.locator("#sb-saved summary", { hasText: "Saved (1)" }).waitFor();
  assert.ok(await page.locator("#sb-save-form").isHidden());

  // A new browser with the same storage: the page opens on its first class, and the saved
  // search brings back the class, the words, the columns, the order and the rows.
  const state = await page.context().storageState();
  const again = await open(t, state);
  await again.goto(base + "/$/ui/search/ds");
  await count(again).filter({ hasText: "120 of 120 Pole" }).waitFor();
  await again.locator("#sb-saved summary").click();
  await again.getByRole("menuitem", { name: "Stations with an M" }).click();
  await count(again).filter({ hasText: `${before.length} of 10 Station` }).waitFor();
  assert.deepEqual(await names(again), before);
  const m = await model(again);
  assert.equal(m.q, "M");
  assert.deepEqual(m.show, ["code"]);
  assert.deepEqual(m.sort, { key: "code", desc: true });
  assert.equal(await again.locator("#sb-q").inputValue(), "M");
});

test("Saved (n): rename with Enter, Escape cancels, and Remove takes it out", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Section" }));
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  for (const n of ["first", "second"]) {
    await page.getByRole("button", { name: "Save search" }).click();
    await page.locator("#sb-save-form input[name=name]").fill(n);
    await page.locator("#sb-save-form").getByRole("button", { name: "Save" }).click();
  }
  await page.locator("#sb-saved summary", { hasText: "Saved (2)" }).waitFor();
  await page.locator("#sb-saved summary").click();
  await page.getByRole("button", { name: "Rename first" }).click();
  const input = page.getByLabel("New name for first");
  await input.fill("ignored");
  await input.press("Escape");
  await page.getByRole("menuitem", { name: "first" }).waitFor();
  await page.getByRole("button", { name: "Rename first" }).click();
  await page.getByLabel("New name for first").fill("renamed");
  await page.getByLabel("New name for first").press("Enter");
  await page.getByRole("menuitem", { name: "renamed" }).waitFor();
  await page.getByRole("button", { name: "Remove second" }).click();
  await page.locator("#sb-saved summary", { hasText: "Saved (1)" }).waitFor();
  const kept = await page.evaluate(() => JSON.parse(localStorage.getItem("tripletrail-saved-searches")));
  assert.deepEqual(kept.ds.map((x) => x.name), ["renamed"]);
  // The menu stays open after a removal.
  await page.getByRole("button", { name: "Remove renamed" }).click();
  await page.locator("#sb-saved details").waitFor({ state: "detached" });
});

test("Download: CSV has the matching rows and the shown columns", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station", q: "M", show: ["code"] }));
  await count(page).filter({ hasText: /of 10 Station/ }).waitFor();
  const shown = (await names(page)).length;
  await page.locator("#sb-download summary").click();
  const [download] = await Promise.all([page.waitForEvent("download"), page.getByRole("menuitem", { name: "CSV" }).click()]);
  assert.match(download.suggestedFilename(), /\.csv$/);
  const text = readFileSync(await download.path(), "utf8").trim().split(/\r?\n/);
  assert.match(text[0], /code/i);
  assert.equal(text.length - 1, shown);
});

test("SPARQL menu: the query with a copy button, and Open in Query", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Section" }));
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  await page.locator("#sb-sparql-menu summary").click();
  assert.match(await page.locator("#sb-sparql").innerText(), /SELECT/);
  await page.locator("#sb-sparql-menu").getByRole("button", { name: /copy/i }).waitFor();
  // Escape closes the menu and gives the focus back to its button.
  await page.keyboard.press("Escape");
  assert.equal(await page.locator("#sb-sparql-menu").getAttribute("open"), null);
  await page.locator("#sb-sparql-menu summary").click();
  await page.getByRole("menuitem", { name: "Open in Query" }).click();
  await page.waitForURL(/\/query\/ds/);
});

test("Saved searches keep their area, and one with a box from before relations opens (#1671)", async (t) => {
  const page = await open(t);
  // As the page saved it before an area had a relation.
  const old = { name: "Central Brussels", m: { class: "Station", where: [], show: [], area: [4.3, 50.82, 4.4, 50.87] } };
  await page.addInitScript((x) => { if (!localStorage.getItem("tripletrail-saved-searches")) localStorage.setItem("tripletrail-saved-searches", JSON.stringify({ ds: [x] })); }, old);
  const area = { geometry: "https://example.org/rail#BXS", rel: "dwithin", dist: 5000, label: "Brussels-South" };
  await page.goto(link({ class: "Station", area }));
  await count(page).filter({ hasText: "3 of 10 Station" }).waitFor();
  await page.getByRole("button", { name: "Save search" }).click();
  assert.equal(await page.locator("#sb-save-form input[name=name]").inputValue(), "Station, within 5 km of Brussels-South");
  await page.locator("#sb-save-form input[name=name]").press("Enter");
  await page.locator("#sb-saved summary", { hasText: "Saved (2)" }).waitFor();
  await page.goto(base + "/$/ui/search/ds");
  await count(page).filter({ hasText: "120 of 120 Pole" }).waitFor();
  const open1 = async (name) => {
    await page.locator("#sb-saved summary").click();
    await page.getByRole("menuitem", { name, exact: true }).click();
  };
  await open1("Central Brussels");
  await page.locator("#sb-chips").filter({ hasText: "In the map area" }).waitFor();
  await count(page).filter({ hasText: "3 of 10 Station" }).waitFor();
  assert.deepEqual((await model(page)).area, old.m.area);
  await open1("Station, within 5 km of Brussels-South");
  await page.locator("#sb-chips").filter({ hasText: "within 5 km of Brussels-South" }).waitFor();
  assert.deepEqual((await model(page)).area, area);
});
