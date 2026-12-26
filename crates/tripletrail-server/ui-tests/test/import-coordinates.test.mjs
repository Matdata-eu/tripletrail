// GeoJSON and CSV files with coordinates on the Import page (#1761): they are drafted with their
// geometry, and the page asks for the coordinate system where the numbers are no degrees.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` of the workspace
// by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const { chromium } = createRequire(import.meta.url)("playwright");

const here = dirname(fileURLToPath(import.meta.url));
const workspace = join(here, "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");

let browser;
let server;
let base;

async function start(args, env = {}) {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--dataset", "ds", ...args], {
    stdio: ["ignore", "pipe", "pipe"],
    env: { ...process.env, ...env },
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
  ({ child: server, address: base } = await start([]));
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

const ASK = "ASK { GRAPH <GRAPH> { ?s <http://www.opengis.net/ont/geosparql#hasGeometry>/<http://www.opengis.net/ont/geosparql#asWKT> ?w } }";

/** Whether the graph has a geometry. */
async function hasGeometry(graph) {
  const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(ASK.replace("GRAPH>", graph + ">")), { headers: { Accept: "application/sparql-results+json" } });
  return (await r.json()).boolean;
}

async function open(name, text) {
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + "/$/ui/import/ds");
  await page.setInputFiles("#imp-file", { name, mimeType: "text/plain", buffer: Buffer.from(text) });
  await page.locator("#imp-query").waitFor();
  return { page, errors };
}

const add = async (page) => {
  await page.selectOption("#imp-into", "graph");
  await page.click("#imp-run");
  await page.locator("#imp-out h2", { hasText: "Added to" }).waitFor();
};

test("a GeoJSON file gives its features, with their geometry", async () => {
  const feature = (id, x) => ({ type: "Feature", properties: { valve_id: id }, geometry: { type: "Point", coordinates: [x, 50.88] } });
  const { page, errors } = await open("valves.geojson", JSON.stringify({ type: "FeatureCollection", features: [feature("V1", 4.69), feature("V2", 4.7)] }));
  const kinds = page.locator("#imp-kinds > label");
  assert.equal(await kinds.count(), 1);
  assert.match(await kinds.textContent(), /^Valves 2 features/);
  assert.equal(await page.locator("#imp-crs").inputValue(), "");
  await add(page);
  assert.equal(await hasGeometry("urn:import:valves"), true);
  assert.deepEqual(errors, []);
  await page.close();
});

test("a CSV file with decimal commas reads them as numbers, unless told not to (#2100)", async () => {
  const { page, errors } = await open("bridges.csv", "code;km;height\nB1;23,689;4,0\nB2;7;\n");
  assert.match(await page.locator("#imp-warnings").textContent(), /^Numbers with a decimal comma in km and height: they are read as numbers, 23,689 as 23\.689/);
  const sign = page.locator("#imp-decimal");
  assert.equal(await sign.inputValue(), "comma");
  assert.match(await page.inputValue("#imp-query"), /xsd:decimal\(REPLACE\(STR\(\?_\w*km\), ",", "\."\)\)/);
  await sign.selectOption("point");
  await page.locator("#imp-warnings", { hasText: "they stay text" }).waitFor();
  assert.doesNotMatch(await page.inputValue("#imp-query"), /REPLACE/);
  assert.deepEqual(errors, []);
  await page.close();
});

test("a CSV file in metres asks for its coordinate system, and gets geometries with it", async () => {
  const { page, errors } = await open("poles.csv", "id,x,y\nP1,150000,170000\nP2,150100,170100\n");
  const query = page.locator("#imp-query");
  const crs = page.locator("#imp-crs");
  assert.match(await page.locator("#imp-crs-hint").textContent(), /^x and y hold coordinates that are not degrees/);
  assert.doesNotMatch(await query.inputValue(), /geo:asWKT/);

  // What is no coordinate system leaves the page as it was.
  await crs.fill("Lambert");
  await crs.press("Tab");
  await page.locator("#imp-work", { hasText: "give EPSG:<code>" }).waitFor();
  assert.equal(await crs.inputValue(), "");

  await crs.fill("31370");
  await crs.press("Tab");
  await page.waitForFunction(() => /geo\.crs=EPSG:31370/.test(document.getElementById("imp-query")?.value));
  assert.equal(await crs.inputValue(), "EPSG:31370");
  assert.match(await query.inputValue(), /geo\.x=x,geo\.y=y/);
  assert.match(await page.locator("#imp-crs-hint").textContent(), /^The geometries come from x and y/);
  await add(page);
  assert.equal(await hasGeometry("urn:import:poles"), true);

  // Without it, the columns are plain numbers again.
  await crs.fill("");
  await crs.press("Tab");
  await page.waitForFunction(() => !/geo\.x/.test(document.getElementById("imp-query")?.value));
  assert.deepEqual(errors, []);
  await page.close();
});

test("degrees in a CSV file need nothing, and a table without coordinates has no field", async () => {
  const { page } = await open("stops.csv", "id;lat;lon\nS1;51.03;3.71\n");
  assert.match(await page.locator("#imp-query").inputValue(), /geo\.x=lon,geo\.y=lat/);
  // Another separator reads no coordinates, and the first one finds them again.
  await page.selectOption("#imp-separator", "%2C");
  await page.waitForFunction(() => !document.getElementById("imp-crs"));
  await page.selectOption("#imp-separator", ";");
  await page.locator("#imp-crs").waitFor();
  assert.match(await page.locator("#imp-query").inputValue(), /geo\.x=lon,geo\.y=lat/);
  await page.close();
});
