// One name per class across the tools (#1284): a node shape named by rdfs:label, with a
// tts:key and no sh:name, is called by its label on the Shapes page, in /search/classes, the
// OGC API's collections (the Map's layers), Explore, Records and Search, not by its key. `TRIPLETRAIL_BIN` names the `tripletrail` binary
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
const EX = "https://example.org/names#";

const DATA = `@prefix ex: <${EX}> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:Gent a ex:OperationalPoint ; rdfs:label "Gent" ; geo:hasGeometry [ geo:asWKT "POINT(3.71 51.04)"^^geo:wktLiteral ] .
ex:Aalst a ex:OperationalPoint ; rdfs:label "Aalst" ; geo:hasGeometry [ geo:asWKT "POINT(4.04 50.94)"^^geo:wktLiteral ] .
`;
/** A pack-style shape: named by rdfs:label, keyed, no sh:name. */
const SHAPES = `@prefix ex: <${EX}> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:OperationalPointShape a sh:NodeShape ; sh:targetClass ex:OperationalPoint ;
  rdfs:label "Operational Point" , "Point opérationnel"@fr ; tts:key "operational-point" ;
  tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;
  sh:property [ sh:path rdfs:label ; sh:datatype <http://www.w3.org/2001/XMLSchema#string> ] .
`;
const NAME = "Operational Point";

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "tt-shape-names-"));
  writeFileSync(join(dir, "names.ttl"), DATA);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", join(dir, "names.ttl")], { stdio: ["ignore", "pipe", "pipe"] });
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
  const put = await fetch(base + "/$/datasets/ds/shapes/files/op.ttl", { method: "PUT", headers: { "Content-Type": "text/turtle" }, body: SHAPES });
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

test("the APIs name the class by the shape's label, not its key", async () => {
  const { classes } = await (await fetch(base + "/ds/search/classes")).json();
  const op = classes.find((c) => c.class === EX + "OperationalPoint");
  assert.equal(op.id, "operational-point");
  assert.equal(op.title, NAME);
  const { collections } = await (await fetch(base + "/ds/ogc/collections?f=json")).json();
  const c = collections.find((x) => x.id === "operational-point");
  assert.ok(c, JSON.stringify(collections.map((x) => x.id)));
  assert.equal(c.title, NAME);
});

test("Explore, Records, Search, the Map and Shapes give it the same name", async (t) => {
  const explore = await open(t, "/$/ui/explore/ds");
  const chip = explore.locator(".ex-class-chip", { hasText: NAME });
  await chip.waitFor();
  assert.equal(await explore.locator(".ex-class-chip", { hasText: "operational-point" }).count(), 0);
  const records = await open(t, "/$/ui/records/ds");
  await records.locator("#records-table .tabulator-row").first().waitFor();
  assert.match(await records.locator(".records-class.active").getAttribute("title"), new RegExp("^" + NAME + " \\("));
  const search = await open(t, "/$/ui/search/ds");
  await search.locator("#sb-count").filter({ hasText: "of 2 " + NAME }).waitFor();
  const map = await open(t, "/$/ui/map/ds");
  await map.locator("#map-layers").getByText(NAME).first().waitFor();
  assert.equal(await map.locator("#map-layers").getByText("operational-point", { exact: true }).count(), 0);
  const shapes = await open(t, "/$/ui/shapes/ds");
  await shapes.locator(".shapes-tree").getByText(NAME).first().waitFor();
});
