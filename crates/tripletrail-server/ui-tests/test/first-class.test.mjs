// The class Records and Search open on when the link names none (#1283): on a store with an
// ontology next to the data, a class with a shape of its own comes first, then the largest,
// and the ontology's own classes (owl:Class, owl:AllDisjointClasses…) last; a link that names
// a class still opens that one. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` of the workspace by default).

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
const EX = "https://example.org/first#";

/** Three stations, five sections, and the ontology that declares them, with more classes than records. */
function data() {
  let ttl = `@prefix ex: <${EX}> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:Gent a ex:Station ; rdfs:label "Gent" .
ex:Brugge a ex:Station ; rdfs:label "Brugge" .
ex:Aalst a ex:Station ; rdfs:label "Aalst" .
[] a owl:AllDisjointClasses ; owl:members ( ex:Station ex:Section ) .
`;
  for (let i = 1; i <= 5; i++) ttl += `ex:S${i} a ex:Section ; rdfs:label "Section ${i}" .\n`;
  for (let i = 1; i <= 12; i++) ttl += `ex:Kind${i} a owl:Class ; rdfs:label "Kind ${i}" .\n`;
  return ttl;
}
/** The dataset's own shape for the stations; the sections have only the generated one. */
const SHAPES = `@prefix ex: <${EX}> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; sh:name "Station" .
`;

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "tt-first-class-"));
  writeFileSync(join(dir, "first.ttl"), data());
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", join(dir, "first.ttl")], { stdio: ["ignore", "pipe", "pipe"] });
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
  const put = await fetch(base + "/$/datasets/ds/shapes/files/station.ttl", { method: "PUT", headers: { "Content-Type": "text/turtle" }, body: SHAPES });
  assert.ok(put.ok, "the shapes file: " + put.status + " " + (await put.text()));
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
  if (dir) rmSync(dir, { recursive: true, force: true });
});

async function open(t, path) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.goto(base + path);
  return page;
}

const flat = (s) => s.replace(/\s+/g, " ").trim();

test("the classes come shaped first, then the largest, the ontology's own last", async () => {
  const { classes } = await (await fetch(base + "/ds/search/classes")).json();
  const order = classes.map((c) => c.class.replace(EX, "ex:").replace("http://www.w3.org/2002/07/owl#", "owl:"));
  assert.deepEqual(order.slice(0, 2), ["ex:Station", "ex:Section"], JSON.stringify(order));
  for (const meta of ["owl:Class", "owl:AllDisjointClasses"]) {
    if (order.includes(meta)) assert.ok(order.indexOf(meta) > 1, `${meta} after the data: ${order}`);
  }
  assert.equal(classes[0].shaped, true);
  assert.ok(classes.filter((c) => c.class.startsWith("http://www.w3.org/2002/07/owl#")).every((c) => c.meta));
});

test("Records opens on the shaped class, and a link's class still wins", async (t) => {
  const page = await open(t, "/$/ui/records/ds");
  await page.locator("#records-table .tabulator-row").first().waitFor();
  assert.equal(await page.locator(".records-class.active").getAttribute("title"), `Station (${EX}Station)`);
  assert.match(page.url(), /class=Station/);
  const other = await open(t, "/$/ui/records/ds?class=Section");
  await other.locator("#records-table .tabulator-row").first().waitFor();
  assert.match(await other.locator(".records-class.active").getAttribute("title"), /^Section \(/);
});

test("Search opens on the shaped class, and a link's class still wins", async (t) => {
  const page = await open(t, "/$/ui/search/ds");
  await page.locator("#sb-count").filter({ hasText: "3 of 3 Station" }).waitFor();
  const tabs = page.locator("#sb-tabs [role=tab]");
  assert.equal(flat(await tabs.first().innerText()), "Station 3");
  assert.equal(await tabs.first().getAttribute("aria-selected"), "true");
  const m = { class: "Section", where: [], show: [] };
  const other = await open(t, "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify(m)));
  await other.locator("#sb-count").filter({ hasText: "5 of 5 Section" }).waitFor();
  assert.equal(flat(await other.locator("#sb-tabs [role=tab][aria-selected=true]").innerText()), "Section 5");
});
