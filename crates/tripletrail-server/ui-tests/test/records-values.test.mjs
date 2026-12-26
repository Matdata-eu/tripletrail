// Readable values in the Records grid and drawer (#1262): a record without a label by its IRI's
// local name, references as chips, booleans as Yes or No, numbers with the shape's unit and
// columns headed by the shape's name; the CSV keeps the raw values and sorting and filtering
// work as before. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail`
// by default).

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

/** One server on the guide's network in a store of its own, for every test (they only read). */
async function serve() {
  if (base) return base;
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-values-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
    { stdio: ["ignore", "pipe", "pipe"] });
  cleanup.push(async () => {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
    rmSync(dir, { recursive: true, force: true });
  });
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
  for (let i = 0; i < 200; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  browser ??= await chromium.launch();
  return base;
}

async function open(path, viewport = { width: 1440, height: 900 }, before) {
  const url = await serve();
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
const SHAPE = "urn:tripletrail:shape:" + encodeURIComponent(EX + "Section") + ":";

/** The dataset's own shapes, with units on two keys and a name on one (#1262). */
let shaped = false;
async function shapes() {
  const url = await serve();
  if (shaped) return;
  shaped = true;
  assert.equal((await fetch(url + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const file = url + "/$/datasets/ds/shapes/files/Section.ttl";
  // The generated shape names maxSpeed "maxSpeed": replace that name, so there is one.
  const ttl = (await (await fetch(file)).text()).replace('sh:name "maxSpeed"', 'sh:name "Maximum speed"');
  assert.ok(ttl.includes('sh:name "Maximum speed"'), "the generated name of maxSpeed");
  const more = `
<${SHAPE}${encodeURIComponent(EX + "lengthKm")}> <http://qudt.org/schema/qudt/hasUnit> <http://qudt.org/vocab/unit/KiloM> .
<${SHAPE}${encodeURIComponent(EX + "maxSpeed")}> <http://qudt.org/schema/qudt/hasUnit> <http://qudt.org/vocab/unit/KiloM-PER-HR> .
`;
  const put = await fetch(file, { method: "PUT", headers: { "Content-Type": "text/turtle" }, body: ttl + more });
  assert.ok(put.ok, `the shape file: ${put.status}`);
}

test("values read as text: short names, chips, Yes/No and units, in the grid and the drawer", async (t) => {
  await shapes();
  // The search API gives each key its unit.
  const classes = await (await fetch(base + "/ds/search/classes")).json();
  const section = classes.classes.find((c) => c.id === "Section");
  const units = Object.fromEntries(section.properties.map((p) => [p.key, p.unit ?? null]));
  assert.equal(units.lengthKm, "km");
  assert.equal(units.maxSpeed, "km/h");
  assert.equal(units.line, null);

  const { context, page, errors } = await open("/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  const headers = await page.locator("#records-table .tabulator-col-title").allInnerTexts();
  assert.equal(headers[0], "Section");
  assert.ok(headers.includes("Maximum speed"), headers.join(", "));
  // Sections have no label: S01…S12, in monospace, the IRI as the tooltip.
  const names = page.locator("#records-table .tabulator-row a.records-name");
  assert.deepEqual(await names.allInnerTexts(), ["S01", "S02", "S03", "S04", "S05", "S06", "S07", "S08", "S09", "S10", "S11", "S12"]);
  assert.equal(await names.nth(2).getAttribute("title"), EX + "S03");
  assert.equal(await names.nth(2).evaluate((a) => a.classList.contains("records-short")), true);
  const cell = (row, field) => rows(page).nth(row).locator(`.tabulator-cell[tabulator-field="${field}"]`);
  assert.equal(await cell(2, "lengthKm").innerText(), "20 km");
  assert.equal(await cell(2, "maxSpeed").innerText(), "160 km/h");
  assert.equal(await cell(2, "line").innerText(), "25");
  assert.equal(await cell(2, "electrified").innerText(), "✓ Yes");
  assert.equal(await cell(11, "electrified").innerText(), "No");
  const chip = cell(2, "from").locator("a.records-ref");
  assert.equal(await chip.innerText(), "Brussels-North");
  assert.equal(await chip.getAttribute("data-iri"), EX + "BXN");
  assert.equal(await cell(2, "lengthKm").evaluate((c) => getComputedStyle(c).textAlign), "right");

  // The drawer reads the same way.
  await names.nth(2).click();
  await page.locator("#records-details .records-field").first().waitFor();
  const field = (key) => page.locator("#records-details .records-field", { has: page.locator(".records-label", { hasText: new RegExp("^" + key + "$") }) });
  assert.equal((await field("electrified").innerText()).replace(/\s+/g, " "), "electrified ✓ Yes");
  assert.equal((await field("lengthKm").innerText()).replace(/\s+/g, " "), "lengthKm 20 km");
  assert.equal(await field("from").locator("a.records-ref").innerText(), "Brussels-North");
  // A chip still opens the record it names.
  await field("from").locator("a.records-ref").click();
  await page.locator(".records-record-head h2", { hasText: "Brussels-North" }).waitFor();
});

test("the CSV keeps raw values, and sorting and filtering are as before", async (t) => {
  await shapes();
  const { context, page, errors } = await open("/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  await page.click(".records-more summary");
  const [download] = await Promise.all([page.waitForEvent("download"), page.click("#records-csv")]);
  const csv = (await (await download.createReadStream()).toArray()).join("").replace(/\r/g, "");
  const line = csv.split("\n").find((l) => l.startsWith(EX + "S03,"));
  assert.ok(line, csv);
  assert.ok(line.split(",").includes("20") && line.split(",").includes("160") && line.split(",").includes("true"), line);
  assert.doesNotMatch(csv, /km\/h|Yes/);

  // Sort by length, longest first: the order the API gives.
  const header = page.locator('#records-table .tabulator-col[tabulator-field="lengthKm"] .tabulator-col-title');
  await header.click();
  await header.click();
  const want = await (await fetch(base + "/ds/search/results?" + new URLSearchParams({
    m: JSON.stringify({ class: "Section", show: ["lengthKm"], sort: { key: "lengthKm", desc: true } }), limit: "12" }))).json();
  const order = want.rows.map((r) => r.iri.slice(EX.length));
  await page.waitForFunction((first) => document.querySelector("#records-table .tabulator-row a.records-name")?.textContent === first, order[0]);
  assert.deepEqual(await page.locator("#records-table .tabulator-row a.records-name").allInnerTexts(), order);

  // A filter on a number with a unit takes the number alone.
  await addFilter(page, "Maximum speed", "≥", "160");
  await page.waitForFunction(() => document.querySelector("#records-count")?.textContent === "7 of 12 records");
  for (const t of await page.locator('#records-table .tabulator-cell[tabulator-field="maxSpeed"]').allInnerTexts()) {
    assert.match(t, /^(160|300) km\/h$/);
  }
});

test("a wrong value in a column of numbers is corrected in the form (#2243)", async (t) => {
  await serve();
  const turtle = (path, method, body) => fetch(base + path, { method, headers: { "Content-Type": "text/turtle" }, body });
  const prefixes = "@prefix ex: <http://example.com/rooms/> . @prefix sh: <http://www.w3.org/ns/shacl#> . @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n";
  assert.ok((await turtle("/ds/data?default", "POST", prefixes +
    'ex:R1 a ex:Room ; ex:area "large" . ex:R2 a ex:Room ; ex:area "small" . ex:R3 a ex:Room ; ex:area 20.5 .')).ok);
  assert.ok((await turtle("/$/datasets/ds/shapes/files/rooms.ttl", "PUT", prefixes +
    "ex:RoomShape a sh:NodeShape ; sh:targetClass ex:Room ; sh:property [ sh:path ex:area ; sh:datatype xsd:decimal ] .")).ok);
  const { context, page, errors } = await open("/$/ui/records/ds?class=Room&iri=" + encodeURIComponent("http://example.com/rooms/R1"));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator("#records-record").getByRole("button", { name: "Edit" }).click();
  const area = page.locator("#records-edit-area-0");
  await area.waitFor();
  assert.equal(await area.inputValue(), "large");
  await area.fill("8,5"); // as a Dutch or French reader types it
  await area.press("Tab");
  const saved = page.waitForResponse((r) => r.request().method() !== "GET" && r.url().includes("/api/v1/Room/") && !r.url().includes("dry="));
  await page.click("#records-save");
  assert.ok((await saved).ok());
  const found = await (await fetch(base + "/ds/query?query=" + encodeURIComponent(
    "SELECT ?a { <http://example.com/rooms/R1> <http://example.com/rooms/area> ?a }"), { headers: { Accept: "application/sparql-results+json" } })).json();
  assert.equal(found.results.bindings[0].a.datatype, "http://www.w3.org/2001/XMLSchema#decimal");
  assert.equal(found.results.bindings[0].a.value, "8.5");
});
