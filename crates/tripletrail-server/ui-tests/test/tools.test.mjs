// The reading tools of the web UI as a user sees them (#40): Search, Map, Explore, Describe,
// Query and Records (#81), in Chromium, on the guide's sample network. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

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
/** Adds a filter chip with + Filter (#1261): a column, an operator as the menu shows it, a value. */
async function addFilter(page, column, op, value) {
  await page.click("#records-add-filter-btn");
  await page.selectOption("#records-filter-key", { label: column });
  await page.selectOption("#records-filter-op", { label: op });
  if (value != null) await page.fill("#records-filter-value", value);
  await page.click("#records-filter-add");
}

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

test("Search: a name finds its resource, and the page shows its first class", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/search/ds");
  // The top bar's box: a name gives the resource, linking to its describe page.
  await page.fill("#top-search input", "Mechelen");
  const hit = page.locator("#top-search-list a").first();
  await hit.waitFor();
  assert.match(await hit.textContent(), /Mechelen/);
  assert.equal(
    await hit.getAttribute("href"),
    base + "/ds/describe?iri=" + encodeURIComponent(EX + "MEC"),
  );
  // The page: its largest class, the 12 sections, as a table, without a click.
  await page.locator("#sb-count", { hasText: "12 of 12 Section" }).waitFor();
  assert.equal(await page.locator("#sb-results tbody tr").count(), 12);
  assert.match(await page.textContent("#sb-sparql"), /SELECT/);
});

test("Map: the style loads and a layer draws features", async (t) => {
  const page = await open(t);
  const style = page.waitForResponse((r) => r.url() === base + "/ds/tiles/style.json");
  // A tile of the area the sample lies in, with features in it. The map cancels the tiles it no
  // longer needs as it zooms to the data, and the body of a cancelled one cannot be read: such a
  // tile does not count, rather than failing the wait.
  const tile = page.waitForResponse(async (r) =>
    /\/ds\/tiles\/[^/]+\/\d+\/\d+\/\d+\.mvt(\?v=[0-9a-f]{16})?$/.test(r.url()) && r.status() === 200 &&
    (await r.body().catch(() => Buffer.alloc(0))).length > 0);
  await page.goto(base + "/$/ui/map/ds");
  assert.equal((await style).status(), 200);
  await tile;
  // The layers list each class with its number of features.
  const layers = page.locator("#map-layers");
  await layers.getByText("Station").waitFor();
  const text = (await layers.innerText()).replace(/\s+/g, " ");
  assert.match(text, /Section 12/);
  assert.match(text, /Station 10/);
  assert.ok(await page.locator("#map-canvas canvas").count(), "the map draws on a canvas");
});

test("Map: tiles named by the other scheme of the page's own host are asked as the page was (#1213)", async (t) => {
  const page = await open(t);
  // A proxy that ends TLS and passes requests on as plain HTTP makes the server name its tiles
  // http:// under an https:// page, which a browser does not fetch. Here the page is http://,
  // so the style is given the other scheme, https://, for the same host.
  const other = base.replace(/^http:/, "https:");
  await page.route(base + "/ds/tiles/style.json", async (route) => {
    const r = await route.fetch();
    const style = await r.json();
    assert.ok(style.sources.tripletrail.tiles[0].startsWith(base + "/"), style.sources.tripletrail.tiles[0]);
    style.sources.tripletrail.tiles = style.sources.tripletrail.tiles.map((u) => other + u.slice(base.length));
    await route.fulfill({ response: r, json: style });
  });
  const tile = page.waitForResponse(async (r) =>
    r.url().startsWith(base + "/ds/tiles/") && /\.mvt(\?|$)/.test(r.url()) && r.status() === 200 &&
    (await r.body().catch(() => Buffer.alloc(0))).length > 0, { timeout: 15000 });
  await page.goto(base + "/$/ui/map/ds");
  await tile;
});

test("Map: its tiles name the data they show, and move to the new data after a write", async (t) => {
  const page = await open(t);
  const versioned = (r) => {
    const m = r.url().match(/\/ds\/tiles\/[^/]+\/\d+\/\d+\/\d+\.mvt\?v=([0-9a-f]{16})/);
    return m && r.status() === 200 ? m[1] : null;
  };
  const first = page.waitForResponse((r) => versioned(r) !== null);
  await page.goto(base + "/$/ui/map/ds");
  const before = versioned(await first);
  const write = await fetch(base + "/ds/update", {
    method: "POST",
    headers: { "Content-Type": "application/sparql-update" },
    body: "INSERT DATA { <urn:ui-test:a> <urn:ui-test:b> <urn:ui-test:c> }",
  });
  assert.ok(write.ok, `the write: ${write.status}`);
  // The page asks the version every 30 s while visible, and at once when it shows again.
  const moved = page.waitForResponse((r) => versioned(r) !== null && versioned(r) !== before);
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  assert.notEqual(versioned(await moved), before);
});

test("Explore: a start IRI draws its node and its neighbours", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds?iri=" + encodeURIComponent(EX + "BXS"));
  const nodes = page.locator(".ex-node");
  await nodes.filter({ hasText: "S01" }).first().waitFor();
  const labels = await nodes.allTextContents();
  assert.ok(labels.some((l) => l.includes("Brussels-South")), labels.join(" | "));
  // Brussels-South starts sections S01, S08 and S09.
  for (const s of ["S01", "S08", "S09"]) assert.ok(labels.some((l) => l.includes(s)), `${s} in ${labels.join(" | ")}`);
  assert.ok(await page.locator(".ex-node.start").count(), "the start node is marked");
});

test("Explore: a blank node is named by its link, and CONSTRUCT gives every link drawn", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds?iri=" + encodeURIComponent(EX + "BXC"));
  const nodes = page.locator(".ex-node");
  // The station's geometry is a blank node: named by its link and its WKT type (#1056).
  await nodes.filter({ hasText: "hasGeometry · Point" }).first().waitFor();
  const labels = await nodes.allTextContents();
  assert.ok(!labels.some((l) => l.includes("blank node")), labels.join(" | "));
  for (const s of ["Brussels-Central", "S01", "S02"]) assert.ok(labels.some((l) => l.includes(s)), `${s} in ${labels.join(" | ")}`);
  // CONSTRUCT gives the three links drawn, the blank node's included.
  const query = await page.evaluate(() => window.TripleTrailExplore.constructQuery());
  const r = await fetch(base + "/ds/sparql", {
    method: "POST",
    headers: { "Content-Type": "application/sparql-query", Accept: "application/n-triples" },
    body: query,
  });
  assert.equal(r.status, 200, query);
  const triples = (await r.text()).trim().split("\n");
  assert.equal(triples.length, 3, triples.join("\n") + "\n" + query);
  assert.ok(triples.some((l) => l.includes("hasGeometry") && /_:\S+ \.$/.test(l)), triples.join("\n"));
});

test("Describe: a resource's page shows its sections", async (t) => {
  const page = await open(t);
  await page.goto(base + "/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
  assert.equal(await page.textContent("h1"), "Brussels-South");
  const headings = await page.locator("h2").allTextContents();
  for (const h of ["Attributes", "All properties", "Incoming links", "Graph", "RDF"]) {
    assert.ok(headings.includes(h), `"${h}" in ${headings.join(", ")}`);
  }
  // The incoming links include the sections that end at the station.
  assert.match(await page.locator("#tab-incoming").innerText(), /S0\d/);
});

test("Describe: the tab is in the address, and a link opens the same tab", async (t) => {
  const page = await open(t);
  await page.goto(base + "/ds/describe?iri=" + encodeURIComponent(EX + "LV"));
  await page.getByRole("tab", { name: "Graph" }).click();
  await page.waitForURL(/[?&]tab=graph(&|$)/);
  await page.getByRole("tab", { name: "Overview" }).click();
  await page.waitForURL((u) => !u.searchParams.has("tab"));
  // A shared link with a tab opens on that tab.
  await page.goto(base + "/ds/describe?iri=" + encodeURIComponent(EX + "LV") + "&tab=model");
  const selected = page.locator('[role="tab"][aria-selected="true"]');
  await selected.waitFor();
  assert.equal((await selected.innerText()).trim(), "Data model");
  // Following an incoming link opens that resource's page.
  await page.getByRole("tab", { name: /Incoming links/ }).click();
  await page.locator("#tab-incoming a", { hasText: "S05" }).click();
  await page.waitForURL(/S05/);
  assert.equal(await page.textContent("h1"), "S05");
});

test("Query: a SELECT answers a table of results", async (t) => {
  const page = await open(t);
  const q = `SELECT ?s WHERE { ?s a <${EX}Station> } ORDER BY ?s`;
  await page.goto(base + "/$/ui/query/ds?query=" + encodeURIComponent(q));
  // The query editor's own tour, on a first visit. It can show a moment after the Run
  // button, and then covers it: wait for it a little.
  const skip = page.getByRole("button", { name: "Skip" });
  await page.locator(".yasgui-runButton").waitFor();
  await skip.first().waitFor({ timeout: 2000 }).then(() => skip.first().click(), () => {});
  await page.click(".yasgui-runButton");
  // The table may be drawn more than once (the editor can also run the linked query on
  // opening): wait until it holds the ten stations, then read it in one go.
  const first = await page.waitForFunction(() => {
    const rows = document.querySelectorAll(".yasr .tabulator-row");
    return rows.length === 10 && rows[0].innerText;
  });
  assert.match(await first.jsonValue(), /ANT/);
});

test("Records: a class's records sort, filter and open as a form", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/records/ds?class=Section");
  const count = page.locator("#records-count");
  await count.filter({ hasText: "12 records" }).waitFor();
  assert.equal(await page.locator("#records-table .tabulator-row").count(), 12);
  const classes = (await page.locator("#records-classes").innerText()).replace(/\s+/g, " ");
  assert.match(classes, /Section 12/);
  assert.match(classes, /Station 10/);
  // Sorted by length, longest first (a second click on the header).
  const length = page.locator('.tabulator-col[tabulator-field="lengthKm"] .tabulator-col-title');
  const sorted = (dir) => page.waitForResponse((r) => r.url().includes("/search/results") && decodeURIComponent(r.url()).includes('"desc":' + dir));
  let answer = sorted("false");
  await length.click();
  await answer;
  answer = sorted("true");
  await length.click();
  await answer;
  await page.waitForFunction(() => /S07/.test(document.querySelector("#records-table .tabulator-row")?.innerText || ""));
  // A header filter: the sections faster than 200 km/h.
  await addFilter(page, "maxSpeed", ">", "200");
  await count.filter({ hasText: /^1 of 12 records$/ }).waitFor();
  // CSV: read with the page's token and saved as a file.
  await page.click(".records-more summary");
  const [download] = await Promise.all([page.waitForEvent("download"), page.click("#records-csv")]);
  assert.equal(download.suggestedFilename(), "Section.csv");
  // The record: a form of its values, its links open records here.
  await page.locator("#records-table .tabulator-row a").first().click();
  await page.locator(".records-record-head h2", { hasText: "S07" }).waitFor();
  const form = (await page.locator("#records-record").innerText()).replace(/\s+/g, " ");
  assert.match(form, /maxSpeed 300/);
  assert.match(form, /from Leuven/);
  assert.match(page.url(), /iri=https%3A%2F%2Fexample\.org%2Frail%23S07/);
  await page.locator("#records-record a", { hasText: "Leuven" }).click();
  await page.locator(".records-record-head h2", { hasText: "Leuven" }).waitFor();
  await page.getByRole("tab", { name: /Linked from/ }).click();
  assert.match(await page.locator("#records-incoming").innerText(), /S06/);
});

test("Records: markup in the data stays text in the grid", async (t) => {
  const page = await open(t);
  // A search answer whose values and title hold markup, as data from anywhere could.
  const markup = '<img src=x onerror="window.ran=1">';
  await page.route(/\/ds\/search\/results/, (route) => route.fulfill({
    contentType: "application/json",
    body: JSON.stringify({ class: "Station", title: "Station", count: 1, offset: 0, more: false, columns: [], sparql: "",
      rows: [{ iri: EX + "X", label: markup, values: { code: markup, label: markup } }] }),
  }));
  await page.route(/\/ds\/search\/classes/, (route) => route.fulfill({
    contentType: "application/json",
    body: JSON.stringify({ classes: [{ id: "Station", title: "Station", class: EX + "Station", count: 1, geometry: false,
      properties: [{ key: "code", title: markup, path: "<" + EX + "code>", kind: "text", single: true }] }] }),
  }));
  await page.goto(base + "/$/ui/records/ds?class=Station");
  await page.locator("#records-count", { hasText: "1 record" }).waitFor();
  await page.waitForTimeout(300);
  assert.equal(await page.locator("#page-records img").count(), 0, "no element made from the data");
  assert.equal(await page.evaluate(() => window.ran), undefined);
  assert.match(await page.locator("#records-table").innerText(), /onerror/);
});

test("Records: a record is created, edited, kept on a conflict and deleted in its form", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/records/ds?class=Station");
  await page.locator("#records-count", { hasText: "10 records" }).waitFor();
  // A new station: the server checks it as it is typed, and gives it an IRI.
  await page.click("#records-new");
  await page.locator(".records-record-head h2", { hasText: "New Station" }).waitFor();
  await page.fill("#records-edit-iri", EX + "DUF");
  await page.fill("#records-edit-label-0", "Duffel");
  await page.fill("#records-edit-code-0", "DUF");
  await page.locator("#records-edit-code-0").blur();
  await page.locator(".records-edit-status", { hasText: "Ready to save." }).waitFor();
  await page.click("#records-save");
  await page.locator(".records-record-head h2", { hasText: "Duffel" }).waitFor();
  await page.locator("#records-count", { hasText: "11 records" }).waitFor();
  // Edited: only the key that changed is sent, with the record's ETag.
  await page.click("#records-edit");
  await page.locator("#records-edit-label-0").waitFor();
  const sent = page.waitForRequest((r) => r.method() === "PATCH" && !r.url().includes("dry=true"));
  await page.fill("#records-edit-label-0", "Duffel-Centrum");
  await page.locator("#records-edit-label-0").blur();
  await page.click("#records-save");
  const patch = await sent;
  assert.deepEqual(patch.postDataJSON(), { label: "Duffel-Centrum" });
  assert.ok(patch.headers()["if-match"], "the ETag goes with the change");
  await page.locator(".records-record-head h2", { hasText: "Duffel-Centrum" }).waitFor();
  // Someone else saves the record meanwhile: a dialog shows theirs against mine.
  await page.click("#records-edit");
  await page.locator("#records-edit-code-0").waitFor();
  const url = base + "/ds/api/v1/Station/" + encodeURIComponent(EX + "DUF");
  const r = await fetch(url, { method: "PATCH", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ code: "DFL" }) });
  assert.equal(r.status, 200);
  await page.fill("#records-edit-code-0", "DFF");
  await page.locator("#records-edit-code-0").blur();
  await page.click("#records-save");
  const dialog = page.locator("dialog.records-conflict");
  await dialog.waitFor();
  assert.match((await dialog.innerText()).replace(/\s+/g, " "), /code DFL DFF/);
  await dialog.locator("button", { hasText: "Keep mine" }).click();
  await page.locator("#records-edit").waitFor(); // the record again, saved
  assert.equal((await (await fetch(url + "?f=json")).json()).code, "DFF");
  // Deleted, after saying what links to it.
  await page.click("#records-edit");
  await page.click("#records-delete");
  await page.locator("#confirm-dialog", { hasText: "No link you can see from another resource points to this record." }).waitFor();
  await page.click("#confirm-ok");
  await page.locator("#records-count", { hasText: "10 records" }).waitFor();
  assert.equal((await fetch(url + "?f=json")).status, 404);
});

test("Records: a reference is picked by name, and the server's problems show at their fields", async (t) => {
  const page = await open(t);
  // The shapes of the sample network ask nothing more, so the check's answer is the server's as a
  // shape would give it: the record breaks it, and can be saved all the same.
  await page.route(/\/ds\/api\/v1\/Section\/[^?]+\?dry=true/, (route) => route.fulfill({
    status: 200, contentType: "application/json",
    body: JSON.stringify({ dry: true, id: EX + "S07", created: false, violations: route.request().postDataJSON().maxSpeed === 900
      ? [{ key: "maxSpeed", value: 900, message: "At most 350", constraint: "sh:maxInclusive" }] : [] }),
  }));
  await page.goto(base + "/$/ui/records/ds?class=Section&iri=" + encodeURIComponent(EX + "S07"));
  await page.click("#records-edit");
  const to = page.locator("#records-edit-to-0");
  await to.waitFor();
  assert.equal(await to.inputValue(), "Liège-Guillemins");
  // Only generated shapes: every section has a length, but no key is marked required, as the
  // server holds no write to them (#576).
  assert.equal(await page.locator(".records-required").count(), 0);
  // A name that is no record found is not saved as the old reference.
  await to.fill("Nowhere");
  const field = page.locator('.records-edit-field[data-key="to"] .records-edit-problem');
  await field.filter({ hasText: "Pick a record from the list" }).waitFor();
  let writes = 0;
  page.on("request", (r) => { if (r.method() === "PATCH" && !r.url().includes("dry=true")) writes++; });
  await page.click("#records-save");
  await page.locator(".records-edit-status", { hasText: "Not saved: pick the records" }).waitFor();
  assert.equal(writes, 0);
  await to.fill("Leu");
  await page.locator("#records-edit-to-0-list option[value='Leuven']").waitFor({ state: "attached" });
  const checked = page.waitForRequest((r) => r.method() === "PATCH" && r.url().includes("dry=true"));
  await to.fill("Leuven");
  assert.deepEqual((await checked).postDataJSON(), { to: EX + "LV" });
  assert.equal(await field.filter({ hasText: "Pick a record" }).count(), 0);
  await page.fill("#records-edit-maxSpeed-0", "900");
  await page.locator("#records-edit-maxSpeed-0").blur();
  // A warning under its field (#624): the record can be saved all the same.
  await page.locator('.records-edit-field[data-key="maxSpeed"] .records-edit-problem.warn', { hasText: "At most 350" }).waitFor();
  assert.match(await page.locator(".records-edit-status").innerText(), /Can be saved, but breaks the shapes/);
  // Saved, and flagged: the write answers as the server does for a record that breaks its shape.
  await page.route(/\/ds\/api\/v1\/Section\/[^?]+$/, (route) => route.request().method() === "PATCH"
    ? route.fulfill({ status: 200, contentType: "application/ld+json", headers: { "TripleTrail-Violations": "1" }, body: JSON.stringify({ id: EX + "S07" }) })
    : route.continue());
  const saved = page.waitForRequest((r) => r.method() === "PATCH" && !r.url().includes("dry=true"));
  await page.click("#records-save");
  assert.deepEqual((await saved).postDataJSON(), { to: EX + "LV", maxSpeed: 900 });
  await page.locator(".toast.warn", { hasText: "Saved, but it breaks the shapes in one place." }).waitFor();
  await page.locator("#records-edit").waitFor();
});

test("Records: a reference typed as exactly one record's label is taken without picking it (#578)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/records/ds?class=Section&iri=" + encodeURIComponent(EX + "S07"));
  await page.click("#records-edit");
  const from = page.locator("#records-edit-from-0");
  await from.waitFor();
  const field = page.locator('.records-edit-field[data-key="from"] .records-edit-problem');
  // Typed whole, in another case, never picked from the list: leaving the box (Tab) takes it.
  await from.fill("namur");
  await page.keyboard.press("Tab");
  await page.route(/\/ds\/api\/v1\/Section\/[^?]+$/, (route) => route.request().method() === "PATCH"
    ? route.fulfill({ status: 200, contentType: "application/ld+json", body: JSON.stringify({ id: EX + "S07" }) })
    : route.continue());
  const saved = page.waitForRequest((r) => r.method() === "PATCH" && !r.url().includes("dry=true"));
  await page.click("#records-save");
  assert.deepEqual((await saved).postDataJSON(), { from: EX + "NAM" });
  assert.equal(await field.filter({ hasText: "Pick a record" }).count(), 0);
});

test("Records: a typed label two records share still asks to pick one (#578)", async (t) => {
  const page = await open(t);
  // Two stations of one name, as the search answers them.
  await page.route(/\/ds\/search\/labels/, (route) => route.fulfill({
    status: 200, contentType: "application/json",
    body: JSON.stringify({ results: [{ iri: EX + "MEC", label: "Mechelen" }, { iri: EX + "MEC2", label: "Mechelen" }] }),
  }));
  await page.goto(base + "/$/ui/records/ds?class=Section&iri=" + encodeURIComponent(EX + "S07"));
  await page.click("#records-edit");
  const from = page.locator("#records-edit-from-0");
  await from.waitFor();
  let writes = 0;
  page.on("request", (r) => { if (r.method() === "PATCH" && !r.url().includes("dry=true")) writes++; });
  await from.fill("Mechelen");
  await from.blur();
  const field = page.locator('.records-edit-field[data-key="from"] .records-edit-problem');
  await field.filter({ hasText: "Pick a record from the list, or give an IRI." }).waitFor();
  await page.click("#records-save");
  await page.locator(".records-edit-status", { hasText: "Not saved: pick the records" }).waitFor();
  assert.equal(writes, 0);
});

test("Documentation: a fixed link, page intros with their chapter, About and a tour step point at docs.tripletrail.eu (#1222)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/tasks");
  const docs = page.getByRole("link", { name: "Documentation" });
  // The guide where it shows this page (#1464).
  assert.equal(await docs.getAttribute("href"), "https://docs.tripletrail.eu/guide/13-production#backups");
  assert.equal(await docs.getAttribute("target"), "_blank");
  // Tasks and Backups say what they are for, also with nothing in them yet.
  await page.locator("#tasks-empty").waitFor();
  assert.match(await page.locator("#tasks-intro").textContent(), /loads, backups, snapshots/);
  assert.equal(await page.locator("#tasks-intro a").getAttribute("href"), "https://docs.tripletrail.eu/guide/13-production");
  assert.equal(await page.locator("#backups-intro a").getAttribute("href"), "https://docs.tripletrail.eu/guide/13-production#backups");
  assert.ok(await page.locator("#backups-intro").isVisible());
  // Another page, by its tab: the button follows to that page's chapter (#1464).
  await page.locator(".tabs a[data-page=access]").dispatchEvent("click");
  await page.waitForURL(base + "/$/ui/access");
  assert.equal(await docs.getAttribute("href"), "https://docs.tripletrail.eu/guide/12-access-control");
  await page.goto(base + "/$/ui/tasks");
  // About: the documentation site, not the docs on GitHub.
  await page.locator("#about-btn").click();
  const about = page.locator("dialog.about-dialog");
  await about.waitFor();
  assert.ok(await about.locator("a[href='https://docs.tripletrail.eu/']").count() >= 1);
  assert.equal(await about.locator("a[href*='blob/main/docs']").count(), 0);
  await about.locator(".close").click();
  // The tour's last page points at the link.
  await page.locator("#help-btn").click();
  const tour = page.locator("dialog.tour-dialog");
  await tour.waitFor();
  const dots = tour.locator(".tour-dot");
  await dots.last().click();
  await tour.getByRole("heading", { name: "Documentation" }).waitFor();
  assert.match(await tour.locator(".tour-body").textContent(), /book button in the top bar/);
});

test("Access: a server without an access configuration says so as a normal state (#1190)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/access");
  const off = page.locator("#access-off");
  await off.getByRole("heading", { name: "Access control is off" }).waitFor();
  assert.equal(await page.locator("#page-access .error").count(), 0, "not an error");
  const link = off.getByRole("link", { name: "the guide's chapter on access control" });
  assert.equal(await link.getAttribute("href"), "https://docs.tripletrail.eu/guide/12-access-control");
  assert.match(await off.textContent(), /--auth-config/);
});

test("Access: the access-control-off message sits inside its card like other empty states, wide and narrow (#1221)", async (t) => {
  const page = await open(t);
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto(base + "/$/ui/access");
    const off = page.locator("#access-off");
    await off.getByRole("heading", { name: "Access control is off" }).waitFor();
    const box = await off.evaluate((card) => {
      const c = card.getBoundingClientRect();
      return [...card.children].map((k) => {
        const r = k.getBoundingClientRect();
        return { left: r.left - c.left, right: c.right - r.right, top: r.top - c.top, bottom: c.bottom - r.bottom };
      });
    });
    // Every line is inset by the 16 px (plus the border) that `.empty` gives other pages' empty
    // states, on both sides; the first and last keep no extra margin.
    for (const k of box) {
      assert.ok(Math.abs(k.left - 17) <= 1 && Math.abs(k.right - 17) <= 1, `${width} px: inset ${JSON.stringify(k)}`);
    }
    assert.ok(Math.abs(box[0].top - 17) <= 1, `${width} px: top ${box[0].top}`);
    assert.ok(Math.abs(box[box.length - 1].bottom - 17) <= 1, `${width} px: bottom ${box[box.length - 1].bottom}`);
    // No sideways scrolling on a phone.
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), `${width} px: no horizontal overflow`);
  }
});

test("Map: the admin Map keeps its own dataset picker (#1418)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/map/ds");
  await page.locator("#map-ogc-btn").waitFor();
  assert.equal(await page.locator("#map-ds").count(), 1);
});

test("Map: with both UIs, the tools' Map has no Configure with AI and asks nothing under /$/; the admin Map keeps it (#1417)", async (t) => {
  const page = await open(t);
  const admin = [];
  page.on("request", (r) => { if (r.url().startsWith(base + "/$/")) admin.push(r.method() + " " + new URL(r.url()).pathname); });
  await page.goto(base + "/~/ds/map");
  await page.locator("#map-ogc-btn").waitFor();
  await page.waitForLoadState("networkidle");
  assert.equal(await page.getByText("Configure with AI").count(), 0);
  assert.deepEqual(admin, [], "the tools' Map asked under /$/");
  await page.goto(base + "/$/ui/map/ds");
  await page.locator("#map-ogc-btn").waitFor();
  assert.equal(await page.getByText("Configure with AI").count(), 1);
});

test("Explore: the admin Explore keeps its own dataset picker (#1428)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds?iri=" + encodeURIComponent(EX + "BXS"));
  await page.locator(".ex-node").first().waitFor();
  assert.equal(await page.locator('#page-explore select[aria-label="Dataset"]:visible').count(), 1);
});
