// The Explore page's start (#1108): without a start IRI it offers a search box with type-ahead
// and the dataset's classes with their counts, named as the shapes name them; on the canvas a
// legend lists the classes drawn, highlights one and hides one. Also the empty, error and
// keyboard states. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail`
// of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync, rmSync } from "node:fs";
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
const EX = "https://example.org/start#";

/** Five stations, three tracks between them (one without a label), one operator. */
const DATA = `@prefix ex: <${EX}> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:Gent a ex:Station ; rdfs:label "Gent-Sint-Pieters" .
ex:Brugge a ex:Station ; rdfs:label "Brugge" .
ex:Aalst a ex:Station ; rdfs:label "Aalst" .
ex:Leuven a ex:Station ; rdfs:label "Leuven" .
ex:Mechelen a ex:Station ; rdfs:label "Mechelen" .
ex:T1 a ex:Track ; rdfs:label "Track Gent-Brugge" ; ex:from ex:Gent ; ex:to ex:Brugge ; ex:operator ex:Infrabel .
ex:T2 a ex:Track ; rdfs:label "Track Gent-Aalst" ; ex:from ex:Gent ; ex:to ex:Aalst ; ex:operator ex:Infrabel .
ex:T3 a ex:Track ; ex:from ex:Brugge ; ex:to ex:Aalst .
ex:Infrabel a ex:Operator ; rdfs:label "Infra manager" .
`;
/** The dataset's own shapes name the stations their way. */
const SHAPES = `@prefix ex: <${EX}> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:refines true ; sh:name "Railway station" .
`;

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "tt-explore-start-"));
  writeFileSync(join(dir, "start.ttl"), DATA);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", join(dir, "start.ttl")], { stdio: ["ignore", "pipe", "pipe"] });
  base = await new Promise((resolve, reject) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) resolve(m[1]);
    };
    server.stdout.on("data", look);
    server.stderr.on("data", look);
    server.on("exit", (code) => reject(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 600; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  const put = await fetch(base + "/$/datasets/ds/shapes/files/names.ttl", { method: "PUT", headers: { "Content-Type": "text/turtle" }, body: SHAPES });
  assert.ok(put.ok, "the shapes file: " + put.status + " " + (await put.text()));
  // A second dataset with nothing typed in it.
  const made = await fetch(base + "/$/datasets", { method: "POST", body: new URLSearchParams({ dbName: "plain", dbType: "mem" }) });
  assert.ok(made.ok, "the plain dataset: " + made.status);
  const update = await fetch(base + "/plain/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" },
    body: `INSERT DATA { <${EX}x> <${EX}knows> <${EX}y> }` });
  assert.ok(update.ok, "the plain data: " + update.status);
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  // Wait for the server to exit before removing its store, which it may still be writing (#1303).
  if (server) {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  }
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page reaching only the test's server, without the first-visit tour; errors on it fail the test. */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1400, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) => (route.request().url().startsWith(base) ? route.continue() : route.abort()));
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}
const box = (page) => page.getByRole("combobox", { name: "Search by name or paste an IRI" });
const chips = (page) => page.locator(".ex-class-chip");
const options = (page) => page.locator(".ex-pick [role=option]");

test("the start page lists the classes, largest first, with the shapes' names and counts", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds");
  await chips(page).first().waitFor();
  const texts = await chips(page).allTextContents();
  assert.deepEqual(texts.slice(0, 3), ["Railway station5", "Track3", "Operator1"]);
  // The box has the focus: typing searches at once.
  assert.equal(await page.evaluate(() => document.activeElement.getAttribute("role")), "combobox");
});

test("the label path of a superclass's shape names the resources", async (t) => {
  // #2253: IRIs that say nothing, and one shape for the top class of the model.
  const made = await fetch(base + "/$/datasets", { method: "POST", body: new URLSearchParams({ dbName: "grid", dbType: "mem" }) });
  assert.ok(made.ok, "the grid dataset: " + made.status);
  const turtle = { "Content-Type": "text/turtle" };
  const prefixes = `@prefix ex: <${EX}> . @prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> .
    @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> . @prefix geo: <http://www.opengis.net/ont/geosparql#> .`;
  const data = await fetch(base + "/grid/data?default", { method: "PUT", headers: turtle, body: `${prefixes}
    ex:Breaker rdfs:subClassOf ex:Named . ex:Feeder rdfs:subClassOf ex:Named .
    ex:_b5 a ex:Breaker ; ex:name "Breaker 5" ; ex:feeder ex:_f1 ; geo:hasGeometry [ geo:asWKT "POINT(4 51)"^^geo:wktLiteral ] .
    ex:_f1 a ex:Feeder ; ex:name "Feeder 0-1" .` });
  assert.ok(data.ok, "the grid: " + data.status);
  const shape = await fetch(base + "/$/datasets/grid/shapes/files/own.ttl", { method: "PUT", headers: turtle, body: `${prefixes}
    ex:NamedShape a sh:NodeShape ; sh:targetClass ex:Named ; tts:labelPath ex:name ; sh:property [ sh:path ex:name ] .` });
  assert.ok(shape.ok, "the shape: " + shape.status);
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/grid");
  await chips(page).filter({ hasText: "Breaker" }).click();
  assert.match(await options(page).first().textContent(), /^Breaker 5/);
  await box(page).fill("break");
  await options(page).first().waitFor();
  await options(page).filter({ hasText: "Breaker 5" }).click();
  await page.locator(".ex-node", { hasText: "Breaker 5" }).waitFor();
  await page.locator(".ex-node", { hasText: "Feeder 0-1" }).waitFor();
  // The Records grid and the map's search know the names too.
  await page.goto(base + "/$/ui/records/grid?class=Breaker");
  const row = page.locator("#records-grid .tabulator-row").first();
  await row.waitFor();
  assert.match(await row.textContent(), /^Breaker 5.*Feeder 0-1/);
  await page.goto(base + "/$/ui/map/grid");
  await page.locator(".map-entry").first().waitFor();
  await page.getByRole("searchbox", { name: "Find a feature by name" }).fill("Breaker 5");
  await page.locator(".map-found-item", { hasText: "Breaker 5" }).waitFor();
});

test("typing a name, the arrow keys and Enter start the exploration", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds");
  await box(page).fill("Gent");
  await options(page).first().waitFor();
  // Grouped by class: the station, then the tracks.
  assert.deepEqual(await page.locator(".ex-pick-group").allTextContents(), ["Railway station", "Track"]);
  assert.equal(await box(page).getAttribute("aria-expanded"), "true");
  await box(page).press("ArrowDown");
  const second = await options(page).nth(1).textContent();
  assert.equal(await options(page).nth(1).getAttribute("aria-selected"), "true");
  assert.equal(await box(page).getAttribute("aria-activedescendant"), await options(page).nth(1).getAttribute("id"));
  await box(page).press("Escape");
  assert.equal(await box(page).getAttribute("aria-expanded"), "false");
  await box(page).press("ArrowDown"); // opens the list again where it was
  await box(page).press("Enter");
  await page.waitForURL(/[?&]iri=/);
  const iri = new URL(page.url()).searchParams.get("iri");
  assert.ok(second.startsWith("Track Gent-"), second);
  assert.ok(iri.startsWith(EX + "T"), iri);
  await page.locator(".ex-node", { hasText: "Track Gent-" }).first().waitFor();
});

test("a class chip lists its instances, and Backspace leaves the class", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds");
  await chips(page).first().waitFor();
  await chips(page).filter({ hasText: "Railway station" }).click();
  assert.equal(await chips(page).first().getAttribute("aria-pressed"), "true");
  await options(page).filter({ hasText: "Mechelen" }).waitFor();
  assert.deepEqual(await options(page).locator(".top-search-label").allTextContents(), ["Aalst", "Brugge", "Gent-Sint-Pieters", "Leuven", "Mechelen"]);
  // Words search within the class only.
  await box(page).fill("Gent");
  await page.waitForFunction(() => document.querySelectorAll(".ex-pick [role=option]").length === 1);
  await box(page).fill("");
  await box(page).press("Backspace");
  assert.equal(await chips(page).first().getAttribute("aria-pressed"), "false");
  assert.equal(await box(page).getAttribute("placeholder"), "Search by name or paste an IRI");
});

test("the list of a class chip stays after the click, and closes when the focus leaves (#1955)", async (t) => {
  const page = await open(t);
  for (const path of ["/$/ui/explore/ds", "/~/ds/explore"]) {
    await page.goto(base + path);
    await chips(page).first().waitFor();
    // The focus leaves the box at the press, and the answer comes at once after the release.
    await chips(page).filter({ hasText: "Railway station" }).click({ delay: 60 });
    await options(page).filter({ hasText: "Mechelen" }).waitFor();
    await page.waitForTimeout(500);
    assert.equal(await options(page).count(), 5, path);
    assert.ok(await options(page).first().isVisible(), `the list is still shown on ${path}`);
    // It closes when the focus leaves the box for good.
    await page.evaluate(() => document.activeElement.blur());
    await options(page).first().waitFor({ state: "hidden" });
  }
});

test("a class's records without a label are found by the name its list shows (#1187)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds");
  await chips(page).first().waitFor();
  await chips(page).filter({ hasText: "Track" }).click();
  await options(page).filter({ hasText: "T3" }).waitFor();
  // The list names T3 by its IRI's last part, and typing that name finds it, case aside.
  await box(page).fill("t3");
  await page.waitForFunction(() => document.querySelectorAll(".ex-pick [role=option]").length === 1);
  assert.deepEqual(await options(page).locator(".top-search-label").allTextContents(), ["T3"]);
  assert.equal(await options(page).locator(".top-search-class").textContent(), "no label");
  // Labelled records are still found by their labels, not by their IRIs.
  await box(page).fill("T1");
  await page.locator(".top-search-msg", { hasText: "Nothing found among the Track" }).waitFor();
  await box(page).fill("brugge");
  await options(page).filter({ hasText: "Track Gent-Brugge" }).waitFor();
  assert.equal(await options(page).count(), 1);
  await box(page).fill("T3");
  await page.waitForFunction(() => [...document.querySelectorAll(".ex-pick [role=option] .top-search-label")].map((e) => e.textContent).join() === "T3");
  await box(page).press("Enter");
  await page.waitForURL((u) => u.searchParams.get("iri") === EX + "T3");
});

test("a pasted IRI starts there with Enter, and words that match nothing say so", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds");
  await box(page).fill("zzzz");
  await page.locator(".top-search-msg", { hasText: "Nothing found" }).waitFor();
  await box(page).fill(EX + "Leuven");
  await options(page).filter({ hasText: "Leuven" }).first().waitFor();
  await box(page).press("Enter");
  await page.waitForURL((u) => u.searchParams.get("iri") === EX + "Leuven");
  await page.locator(".ex-node", { hasText: "Leuven" }).first().waitFor();
});

test("a dataset without classes, and classes or a search that fail, say so", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/plain");
  await page.getByText("plain has no typed resources yet").waitFor();
  assert.equal(await chips(page).count(), 0);

  await page.route("**/ds/search/classes*", (r) => r.fulfill({ status: 500, body: "the store is gone" }));
  await page.route("**/ds/search/labels*", (r) => r.fulfill({ status: 500, body: "the index is gone" }));
  await page.goto(base + "/$/ui/explore/ds");
  await page.locator(".error", { hasText: "The classes of ds could not be read: the store is gone" }).waitFor();
  await box(page).fill("Gent");
  await page.locator(".top-search-msg", { hasText: "The search failed: the index is gone" }).waitFor();
});

test("the legend lists the classes drawn, highlights one and hides one", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds?iri=" + encodeURIComponent(EX + "T1"));
  const legend = page.getByRole("group", { name: "Classes on the canvas" });
  await legend.locator(".ex-legend-chip", { hasText: "Operator" }).waitFor();
  const station = legend.locator(".ex-legend-chip", { hasText: "Railway station" });
  assert.equal(await station.textContent(), "Railway station2");
  // Highlight: the other classes' nodes fade.
  await station.click();
  assert.equal(await station.getAttribute("aria-pressed"), "true");
  assert.equal(await page.locator(".ex-node.ex-dim").count(), 2); // the track and the operator
  await station.click();
  assert.equal(await page.locator(".ex-node.ex-dim").count(), 0);
  // Hide, with the keyboard: the stations leave the canvas and the link.
  await legend.getByRole("button", { name: "Hide Railway station" }).focus();
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => !document.querySelector(".ex-node[data-node$='#Gent']"));
  assert.ok(new URL(page.url()).searchParams.get("hideClasses").includes(EX + "Station"));
  await legend.locator(".ex-legend-hidden", { hasText: "Railway station" }).click();
  await page.locator(".ex-node[data-node$='#Brugge']").waitFor();
});
