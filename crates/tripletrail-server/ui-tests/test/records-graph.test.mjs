// Records: the graph that a new or an imported record goes to (#2417). `TRIPLETRAIL_BIN` names
// the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const here = dirname(fileURLToPath(import.meta.url));
const workspace = join(here, "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");

const DATA = `@prefix ex: <https://data.example.org/> .
<https://data.example.org/graph/work> { ex:w1 a ex:WorkOrder ; ex:number 1 . ex:w2 a ex:WorkOrder ; ex:number 2 . }
<https://data.example.org/graph/inspections> { ex:i1 a ex:Inspection ; ex:number 1 . }
{ ex:n1 a ex:Note ; ex:number 1 . }
`;
const WORK = "https://data.example.org/graph/work";
const INSPECTIONS = "https://data.example.org/graph/inspections";
const KEYS = ["steward", "logger", "crew"];
const POLICIES = `@prefix sg: <https://matdata.eu/ns/sparql-guard#> . @prefix p: <https://example.org/policies/> .
p:S a sg:Policy ; sg:group "steward" ; sg:writeAllGraphs true .
p:L a sg:Policy ; sg:group "logger" ; sg:readAllGraphs true ; sg:appendGraph <${INSPECTIONS}> .
p:C a sg:Policy ; sg:group "crew" ; sg:readAllGraphs true ; sg:writeGraph <${WORK}>, <${INSPECTIONS}> .
`;

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on `data` with the keys below; its base URL and folder. */
async function serve(data = DATA) {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-graph-"));
  const file = join(dir, "water.trig");
  writeFileSync(file, data);
  writeFileSync(join(dir, "water.ttl"), POLICIES);
  writeFileSync(join(dir, "auth.json"), JSON.stringify({
    auth: { apiKeys: KEYS.map((k) => ({ sha256: createHash("sha256").update(k).digest("hex"), agent: "https://example.org/people/" + k, groups: [k] })) },
    datasets: { ds: { policies: ["water.ttl"] } },
  }));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", file,
    "--union-default-graph", "ds", "--auth-config", join(dir, "auth.json")],
    { stdio: ["ignore", "pipe", "pipe"] });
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
  return { base, dir };
}

/** The graphs that hold each number of a class: `["3 …/graph/work"]`, "" for the default graph. */
async function numbers(base, cls) {
  const q = `PREFIX ex: <https://data.example.org/> SELECT ?n ?g WHERE { ?s a ex:${cls} ; ex:number ?n . OPTIONAL { GRAPH ?g { ?s ex:number ?n } } } ORDER BY ?n`;
  const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(q), { headers: { Accept: "application/sparql-results+json", "X-API-Key": "steward" } });
  return (await r.json()).results.bindings.map((b) => b.n.value + " " + (b.g?.value ?? ""));
}

/** The grid of a class, signed in as `key`. */
async function open(t, base, key, cls) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript((k) => { localStorage.setItem("tripletrail-tour", "9999"); localStorage.setItem("tripletrail-admin-token", k); }, key);
  await context.route("**/*", (route) => (route.request().url().startsWith(base) ? route.continue() : route.abort()));
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.goto(base + "/$/ui/records/ds?class=" + cls);
  await page.locator("#records-grid .tabulator-row").first().waitFor();
  return page;
}

/** Fills the form of a new record and creates it. */
async function create(page, number, before) {
  await page.click("#records-new");
  const box = page.locator("#records-edit-number-0");
  await page.locator("#records-save").waitFor();
  if (!(await box.count())) await page.locator('[data-key="number"] button').first().click();
  await box.fill(String(number));
  if (before) await before();
  await page.click("#records-save");
}

test("a new record is proposed for the graph of its class (#2417)", async (t) => {
  const { base } = await serve();
  const page = await open(t, base, "steward", "WorkOrder");
  await create(page, 3, async () => {
    const pick = page.locator("#records-edit-graph");
    assert.equal(await pick.inputValue(), WORK);
    assert.deepEqual(await pick.locator("option").allInnerTexts(), ["Default graph", INSPECTIONS, WORK]);
  });
  await page.getByText("Created in " + WORK).waitFor();
  // Another graph when it is chosen.
  await create(page, 4, () => page.selectOption("#records-edit-graph", "default"));
  await page.getByText("Created in the default graph").waitFor();
  assert.deepEqual(await numbers(base, "WorkOrder"), ["1 " + WORK, "2 " + WORK, "3 " + WORK, "4 "]);
});

test("someone who may add to one graph creates a record there (#2417)", async (t) => {
  const { base } = await serve();
  const page = await open(t, base, "logger", "Inspection");
  await create(page, 2, async () => assert.equal(await page.innerText("#records-edit-graph"), INSPECTIONS));
  await page.getByText("Created in " + INSPECTIONS).waitFor();
  assert.deepEqual(await numbers(base, "Inspection"), ["1 " + INSPECTIONS, "2 " + INSPECTIONS]);
});

test("the graph is asked for when none can be proposed (#2417)", async (t) => {
  const { base } = await serve();
  const page = await open(t, base, "crew", "Note");
  await create(page, 2);
  await page.getByText("Not saved: choose the graph that the record goes to.").waitFor();
  await page.selectOption("#records-edit-graph", WORK);
  await page.click("#records-save");
  await page.getByText("Created in " + WORK).waitFor();
  assert.deepEqual(await numbers(base, "Note"), ["1 ", "2 " + WORK]);
});

test("an import names the graph of its new records (#2417)", async (t) => {
  const { base, dir } = await serve();
  const page = await open(t, base, "steward", "WorkOrder");
  await page.click(".records-more summary");
  await page.click("#records-import");
  const file = join(dir, "rows.csv");
  writeFileSync(file, "iri,number\nhttps://data.example.org/w1,10\nhttps://data.example.org/w7,7\n");
  await page.setInputFiles("#records-import-file", file);
  await page.locator("#records-import-read").waitFor();
  await page.click("#records-import-next");
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
  assert.equal(await page.locator("#records-import-graph").inputValue(), WORK);
  // The rows are checked again for another graph.
  await page.selectOption("#records-import-graph", INSPECTIONS);
  await page.locator("#records-import-rows").waitFor();
  assert.equal(await page.locator("#records-import-graph").inputValue(), INSPECTIONS);
  await page.selectOption("#records-import-graph", WORK);
  await page.locator("#records-import-rows").waitFor();
  await page.click("#records-import-next");
  await page.locator("#records-import-done").waitFor();
  assert.ok((await page.innerText(".ri-done")).includes("The new one is in " + WORK));
  assert.deepEqual(await numbers(base, "WorkOrder"), ["2 " + WORK, "7 " + WORK, "10 " + WORK]);
});

test("nothing about graphs on a dataset without named graphs (#2417)", async (t) => {
  const { base } = await serve("@prefix ex: <https://data.example.org/> . { ex:n1 a ex:Note ; ex:number 1 . }");
  const page = await open(t, base, "steward", "Note");
  await create(page, 2, async () => assert.equal(await page.locator("#records-edit-graph").count(), 0));
  await page.getByText("Created", { exact: true }).waitFor();
});
