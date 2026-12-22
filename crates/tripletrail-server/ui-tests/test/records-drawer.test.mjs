// The Records page's record drawer (#1260): the grid keeps the whole width beside the class rail,
// and a record opens in a drawer over the grid's right side, with previous and next through the
// grid as it is filtered and sorted (across pages), tabs, and a small map of its geometry. Esc
// and × close it; the link (?iri=) opens it. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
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

/** Adds a filter chip with + Filter (#1261): a column, an operator as the menu shows it, a value. */
async function addFilter(page, column, op, value) {
  await page.click("#records-add-filter-btn");
  await page.selectOption("#records-filter-key", { label: column });
  await page.selectOption("#records-filter-op", { label: op });
  if (value != null) await page.fill("#records-filter-value", value);
  await page.click("#records-filter-add");
}

const cleanup = [];
let browser;
let base;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** One server on the guide's network in a store of its own, for every test that only reads. */
async function serve() {
  if (base) return base;
  base = await start();
  return base;
}

/** A server on the guide's network in a store of its own: its address. */
async function start() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-drawer-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
    { stdio: ["ignore", "pipe", "pipe"] });
  cleanup.push(async () => {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
    rmSync(dir, { recursive: true, force: true });
  });
  const url = await new Promise((done, fail) => {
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
  for (let i = 0; i < 200; i++) {
    const r = await fetch(url + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  browser ??= await chromium.launch();
  return url;
}

async function open(path, viewport = { width: 1440, height: 900 }, before, server) {
  const url = server ?? await serve();
  const context = await browser.newContext({ viewport });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  if (before) await context.addInitScript(before);
  await context.route("**/*", (route) =>
    route.request().url().startsWith(url) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(url + path);
  return { context, page, errors };
}

const EX = "https://example.org/rail#";
const rows = (page) => page.locator("#records-table .tabulator-row");
const drawer = (page) => page.locator("#records-record");
const title = (page) => page.locator("#records-record-title");
/** The widths of the grid's columns, by field. */
const widths = (page) => page.evaluate(() => Object.fromEntries(
  [...document.querySelectorAll("#records-table .tabulator-headers .tabulator-col")]
    .map((c) => [c.getAttribute("tabulator-field"), Math.round(c.getBoundingClientRect().width)])));

test("a record opens in a drawer over the grid, which keeps its column widths", async (t) => {
  const { context, page, errors } = await open("/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  const before = await widths(page);
  const grid = await page.locator("#records-grid").boundingBox();
  // No record open: the grid only, the drawer hidden.
  assert.equal(await drawer(page).isVisible(), false);
  await rows(page).nth(2).locator("a").first().click();
  await title(page).filter({ hasText: "S03" }).waitFor();
  // A labelled dialog, over the grid's right side, which did not move or shrink.
  assert.equal(await drawer(page).getAttribute("role"), "dialog");
  assert.equal(await drawer(page).getAttribute("aria-labelledby"), "records-record-title");
  const box = await drawer(page).boundingBox();
  assert.ok(box.width >= 380 && box.width <= 480, `the drawer is ${box.width} px wide`);
  assert.ok(Math.abs(box.x + box.width - (grid.x + grid.width)) < 2, "the drawer ends at the grid's right edge");
  assert.deepEqual(await page.locator("#records-grid").boundingBox(), grid, "the grid kept its place and size");
  assert.deepEqual(await widths(page), before, "the columns kept their widths");
  // The selected row is marked, and focus moved into the drawer.
  assert.equal(await rows(page).nth(2).getAttribute("aria-selected"), "true");
  assert.equal(await rows(page).nth(1).getAttribute("aria-selected"), "false");
  assert.ok(await page.evaluate(() => document.querySelector("#records-record").contains(document.activeElement)), "focus is in the drawer");
  // The head: the class, the IRI once (with a copy button), Edit, Map and Open in.
  const head = (await drawer(page).locator(".records-record-head").innerText()).replace(/\s+/g, " ");
  assert.match(head, /S03 Section/);
  assert.equal((await drawer(page).innerText()).split(EX + "S03").length - 1, 1, "the IRI shows once");
  assert.equal(await drawer(page).getByRole("button", { name: "Edit" }).count(), 1);
  assert.equal(await drawer(page).getByRole("link", { name: "Map" }).count(), 1);
  await drawer(page).locator(".records-open-in summary").click();
  for (const name of ["Describe", "Explore"]) assert.equal(await drawer(page).getByRole("link", { name }).count(), 1, name);
  assert.equal(await drawer(page).getByRole("button", { name: "Open as SPARQL" }).count(), 1);
  // Esc closes the menu first, and leaves the drawer open.
  await page.keyboard.press("Escape");
  assert.equal(await drawer(page).locator(".records-open-in[open]").count(), 0);
  assert.equal(await drawer(page).isVisible(), true);
  // The tabs: Details (with a small map of the geometry), Linked from (n) and Triples.
  const tabs = drawer(page).getByRole("tab");
  assert.deepEqual(await tabs.allInnerTexts(), ["Details", "Linked from (0)", "Triples"]);
  assert.equal(await drawer(page).locator(".records-sketch svg path").count() > 0, true, "a map of the geometry");
  await drawer(page).getByRole("tab", { name: "Triples" }).click();
  await drawer(page).locator(".records-triples td", { hasText: EX + "BXN" }).first().waitFor();
  // Esc closes it; the grid is as it was and the row has focus again.
  await page.keyboard.press("Escape");
  await drawer(page).waitFor({ state: "hidden" });
  assert.equal(new URL(page.url()).searchParams.get("iri"), null);
  assert.deepEqual(await widths(page), before);
  assert.ok(await page.evaluate(() => document.activeElement.closest(".tabulator-row") != null), "focus is back on the row");
});

test("a class of blank nodes lists no records and says why (#1382)", async (t) => {
  await serve();
  const r = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" },
    body: `PREFIX ex: <${EX}> PREFIX owl: <http://www.w3.org/2002/07/owl#>
      INSERT DATA { [] a owl:AllDisjointClasses ; owl:members ( ex:Station ex:Section ) . }` });
  assert.ok(r.ok, await r.text());
  // The class list counts records, as the grid does: none, and it says they are blank nodes.
  const { classes } = await (await fetch(base + "/ds/search/classes")).json();
  const adc = classes.find((c) => c.class === "http://www.w3.org/2002/07/owl#AllDisjointClasses");
  assert.equal(adc.count, 0, JSON.stringify(adc));
  assert.equal(adc.blankNodes, true);
  assert.equal(classes.find((c) => c.id === "Section").blankNodes, undefined);
  const { context, page, errors } = await open("/$/ui/records/ds?class=" + adc.id);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator("#records-count", { hasText: "0 records" }).waitFor();
  await page.locator("#records-table .tabulator-placeholder", { hasText: "blank nodes" }).waitFor();
  assert.equal(await rows(page).count(), 0);
});

test("with few columns, the last one's values stay left of an open record (#1379)", async (t) => {
  await serve();
  const masts = Array.from({ length: 3 }, (_, i) => `ex:M${i + 1} a ex:Mast ; rdfs:label "Mast ${i + 1}" ;
    ex:heightM ${8 + i} ; ex:lengthKm ${10.5 + i} .`).join("\n");
  const r = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" },
    body: `PREFIX ex: <${EX}> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> INSERT DATA { ${masts} }` });
  assert.ok(r.ok, await r.text());
  for (const width of [1440, 1024]) {
    const { context, page, errors } = await open("/$/ui/records/ds?class=Mast", { width, height: 900 });
    t.after(async () => {
      await context.close();
      assert.deepEqual(errors, [], "errors on the page");
    });
    await rows(page).first().waitFor();
    await rows(page).first().locator("a").first().click();
    await title(page).filter({ hasText: "Mast" }).waitFor();
    const box = await drawer(page).boundingBox();
    const cell = rows(page).first().locator('.tabulator-cell[tabulator-field="lengthKm"]');
    assert.equal((await cell.innerText()).trim(), "10.5");
    const value = await cell.boundingBox();
    assert.ok(value.x + value.width <= box.x, `at ${width} px the lengthKm value ends at ${value.x + value.width}, the drawer starts at ${box.x}`);
  }
});

test("previous and next follow the grid's filter and sort, across its pages", async (t) => {
  // 30 more sections, so that the filtered grid has two pages of 25 (with Pages on, #1263).
  await serve();
  const extra = Array.from({ length: 30 }, (_, i) => `ex:X${String(i + 1).padStart(2, "0")} a ex:Section ; rdfs:label "X${i + 1}" ;
    ex:from ex:BXS ; ex:to ex:MEC ; ex:lengthKm ${100 + i} ; ex:maxSpeed 200 .`).join("\n");
  const r = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" },
    body: `PREFIX ex: <${EX}> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> INSERT DATA { ${extra} }` });
  assert.ok(r.ok, await r.text());
  const { context, page, errors } = await open("/$/ui/records/ds?class=Section", { width: 1440, height: 900 },
    () => { localStorage.setItem("tripletrail-records-page-size", "25"); localStorage.setItem("tripletrail-records-paging", "pages"); });
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  // Filter: the sections from 120 km/h, sorted by length, longest first.
  await addFilter(page, "maxSpeed", "≥", "120");
  // The grid's order, as the server gives it for the same search.
  const m = { class: "Section", where: [{ key: "maxSpeed", op: "ge", value: "120" }], sort: { key: "lengthKm", desc: true }, show: ["lengthKm", "maxSpeed"] };
  const answer = await (await fetch(base + "/ds/search/results?limit=100&m=" + encodeURIComponent(JSON.stringify(m)))).json();
  const order = answer.rows.map((r) => r.iri);
  assert.ok(order.length > 25, `${order.length} sections`);
  await page.waitForFunction((n) => document.querySelector("#records-count")?.textContent === n + " of 42 records", order.length);
  const length = page.locator('.tabulator-col[tabulator-field="lengthKm"] .tabulator-col-title');
  await length.click();
  await length.click();
  await page.waitForFunction(() => document.querySelector('.tabulator-col[tabulator-field="lengthKm"]').getAttribute("aria-sort") === "descending");
  await page.waitForFunction((n) => document.querySelector("#records-table .tabulator-row a[data-iri]")?.dataset.iri === n, order[0]);
  // Open the 24th, then step down over the page's end and back up again.
  await rows(page).nth(23).locator("a[data-iri]").first().click();
  const at = (i) => page.waitForFunction(([iri, n]) => new URL(location.href).searchParams.get("iri") === iri
    && document.querySelector("#records-position")?.textContent === n
    && document.querySelector("#records-record .records-tabs") != null, [order[i], `${i + 1} of ${order.length}`]);
  await at(23);
  const next = drawer(page).getByRole("button", { name: "Next record" });
  const prev = drawer(page).getByRole("button", { name: "Previous record" });
  await next.click();
  await at(24);
  await next.click();
  await at(25); // the next page's first
  assert.equal(await rows(page).first().getAttribute("aria-selected"), "true");
  await prev.click();
  await at(24); // back on the first page, its last
  // The buttons are reachable by Tab, and stay focused while stepping.
  assert.equal(await prev.evaluate((b) => b === document.activeElement), true);
  await page.keyboard.press("Tab");
  assert.equal(await next.evaluate((b) => b === document.activeElement), true);
  // × closes it.
  await drawer(page).getByRole("button", { name: "Close the record" }).click();
  await drawer(page).waitFor({ state: "hidden" });
});

test("the link opens the record; a record without a geometry has no map; a gone one says so", async (t) => {
  const { context, page, errors } = await open(`/$/ui/records/ds?class=Station&iri=${encodeURIComponent(EX + "ANT")}`);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await title(page).filter({ hasText: "Antwerp-Central" }).waitFor();
  assert.equal(await page.locator("#records-position").textContent(), "1 of 10");
  // Linked from: the sections that end there.
  const linked = drawer(page).getByRole("tab", { name: /Linked from \(\d+\)/ });
  await linked.click();
  assert.equal(await linked.getAttribute("aria-selected"), "true");
  assert.match(await page.locator("#records-incoming").innerText(), /S04/);
  // A record that is not (or no longer) in the dataset: a message, no map and no Map button.
  await page.goto(base + `/$/ui/records/ds?iri=${encodeURIComponent(EX + "NoSuchThing")}`);
  await drawer(page).locator(".records-gone").waitFor();
  assert.equal(await drawer(page).locator(".records-sketch").count(), 0);
  assert.equal(await drawer(page).getByRole("link", { name: "Map" }).count(), 0);
  await rows(page).first().waitFor();
});

test("Ctrl+click on a reference opens and edits the record in its own class (#1500)", async (t) => {
  // It writes, so it has a server of its own.
  const own = await start();
  const { context, page, errors } = await open("/$/ui/records/ds?class=Section", undefined, undefined, own);
  const failed = [];
  page.on("response", (r) => { if (r.status() >= 400) failed.push(r.status() + " " + r.request().method() + " " + r.url()); });
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  // S01's "from" is Brussels-South, a station.
  const from = rows(page).first().locator(".tabulator-cell[tabulator-field=from] a.records-ref");
  await from.click({ modifiers: ["ControlOrMeta"] });
  await title(page).filter({ hasText: "Brussels-South" }).waitFor();
  assert.match(await drawer(page).locator(".records-record-head").innerText(), /Station/);
  // The address names the record's class beside the grid's, and the grid stays on sections.
  await page.waitForFunction(() => new URL(location.href).searchParams.get("of"));
  const address = new URL(page.url()).searchParams;
  assert.equal(address.get("class"), "Section");
  assert.equal(address.get("of"), "Station");
  assert.equal(address.get("iri"), EX + "BXS");
  // Edit opens the station's form and saves to the station.
  await drawer(page).getByRole("button", { name: "Edit" }).click();
  const code = page.locator("#records-edit-code-0");
  await code.waitFor();
  assert.equal(await code.inputValue(), "BXS");
  await code.fill("BXS-1");
  const saved = page.waitForResponse((r) => r.request().method() !== "GET" && r.url().includes("/api/v1/Station/") && !r.url().includes("dry="));
  await page.click("#records-save");
  assert.equal((await saved).status() < 300, true, "the station was saved");
  await title(page).filter({ hasText: "Brussels-South" }).waitFor();
  assert.match(await drawer(page).innerText(), /BXS-1/);
  assert.deepEqual(failed, [], "no request failed");
  // The address opens the same record again, as a station.
  await page.goto(page.url());
  await title(page).filter({ hasText: "Brussels-South" }).waitFor();
  assert.equal(await drawer(page).getByRole("button", { name: "Edit" }).count(), 1);
  await drawer(page).getByRole("button", { name: "Edit" }).click();
  await code.waitFor();
  assert.equal(await code.inputValue(), "BXS-1");
  assert.deepEqual(failed, [], "no request failed");
});

test("on a phone the drawer covers the page and closes", async (t) => {
  const { context, page, errors } = await open("/$/ui/records/ds?class=Station", { width: 390, height: 844 });
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  await rows(page).first().locator("a").first().click();
  await title(page).waitFor();
  const box = await drawer(page).boundingBox();
  assert.deepEqual([box.x, box.y, box.width, box.height].map(Math.round), [0, 0, 390, 844]);
  await drawer(page).getByRole("button", { name: "Close the record" }).click();
  await drawer(page).waitFor({ state: "hidden" });
});
