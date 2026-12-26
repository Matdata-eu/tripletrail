// Names, dates and the focus as people expect them: the spans on the map's Overview (#2210), labels
// in the browser's language on Explore (#2211), column names from encoded IRIs (#2232), and the
// form's + Add and the class rail's numbers in Records (#2234).
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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
const EX = "http://example.org/";
const DATA = `@prefix ex: <${EX}> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> . @prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:P1 a ex:Pump ; rdfs:label "Pomp 1"@nl, "Pompe 1"@fr ; ex:feeds ex:P2 ; ex:tag "a", "b" ; ex:load 1200 ;
  <${EX}In%20dienst> true ; <${EX}Vermogen%20%28kW%29> 5 ; <${EX}100%25> "x" ;
  ex:installed "2004"^^xsd:gYear ; ex:inspected "2026-03-01"^^xsd:date ; geo:hasGeometry [ geo:asWKT "POINT(4.40 50.90)"^^geo:wktLiteral ] .
ex:P2 a ex:Pump ; rdfs:label "Pomp 2"@nl, "Pompe 2"@fr ; ex:load 25000 ;
  ex:installed "2019"^^xsd:gYear ; ex:inspected "2026-09-15"^^xsd:date ; geo:hasGeometry [ geo:asWKT "POINT(4.41 50.91)"^^geo:wktLiteral ] .
`;

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on two pumps in a store of its own; its base URL. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-names-dates-"));
  writeFileSync(join(dir, "pumps.ttl"), DATA);
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", join(dir, "pumps.ttl")],
    { stdio: ["ignore", "pipe", "pipe"] });
  // Wait for the server to exit before removing its store, which it may still be writing.
  cleanup.push(async () => {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
    rmSync(dir, { recursive: true, force: true });
  });
  const base = await new Promise((done, fail) => {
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

let base;
/** A page in a browser of language `locale`. */
async function open(t, path, locale = "en-GB") {
  base ??= await serve();
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 }, locale });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) => (route.request().url().startsWith(base) ? route.continue() : route.abort()));
  const page = await context.newPage();
  t.after(() => context.close());
  await page.goto(base + path);
  return page;
}

test("Map: the Overview writes dates and years as they are (#2210)", async (t) => {
  const page = await open(t, "/$/ui/map/ds");
  const span = (title) => page.locator("#map-overview .map-ov-range").filter({ hasText: title + ":" });
  await page.locator("#map-overview").waitFor({ state: "attached" });
  if (!(await span("installed").count())) await page.locator("#map-ov-head").click();
  await span("installed").waitFor();
  assert.equal(await span("installed").innerText(), "installed: 2004 – 2019");
  assert.equal(await span("inspected").innerText(), "inspected: 2026-03-01 – 2026-09-15");
  assert.equal(await span("load").innerText(), "load: 1,200 – 25,000");
});

for (const [locale, one, two] of [["fr-BE", "Pompe 1", "Pompe 2"], ["nl-NL", "Pomp 1", "Pomp 2"]]) {
  test(`Explore: labels are in the browser's language, ${locale} (#2211)`, async (t) => {
    const page = await open(t, "/$/ui/explore/ds?iri=" + encodeURIComponent(EX + "P1"), locale);
    await page.locator(".ex-node", { hasText: two }).first().waitFor();
    await page.locator(".ex-node", { hasText: one }).first().waitFor();
    await page.locator(".ex-panel h3", { hasText: one }).waitFor();
  });
}

test("Records: encoded names are readable, + Add takes the focus, and the rail counts a new record (#2232, #2234)", async (t) => {
  const page = await open(t, "/$/ui/records/ds?class=Pump");
  await page.locator(".tabulator-row a[title$='P1']").waitFor();
  const heads = await page.locator("#records-table .tabulator-col-title").allInnerTexts();
  for (const h of ["In dienst", "Vermogen (kW)", "100%"]) assert.ok(heads.includes(h), `${h} in ${heads}`);

  const rail = page.locator(".records-class.active .records-class-count");
  assert.equal(await rail.innerText(), "2");
  await page.click("#records-new");
  const field = page.locator('.records-edit-field[data-key="tag"]');
  await field.getByRole("button", { name: "+ Add" }).click();
  await page.keyboard.type("spare");
  await field.getByRole("button", { name: "+ Add" }).click();
  await page.keyboard.type("old");
  assert.deepEqual(await field.locator("input").evaluateAll((all) => all.map((i) => i.value)), ["spare", "old"]);
  await field.getByRole("button", { name: "Remove this value" }).last().click();
  assert.equal(await page.evaluate(() => document.activeElement.value), "spare");
  await field.getByRole("button", { name: "Remove this value" }).click();
  assert.equal(await page.evaluate(() => document.activeElement.textContent), "+ Add");
  await page.keyboard.press("Enter");
  await page.keyboard.type("new");
  await page.click("#records-save");
  await page.locator("#records-count", { hasText: "3 records" }).waitFor();
  await page.waitForFunction(() => document.querySelector(".records-class.active .records-class-count").textContent === "3");
});
