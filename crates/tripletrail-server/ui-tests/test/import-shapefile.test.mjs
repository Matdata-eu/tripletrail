// A zipped shapefile on the Import page (#1760): it is drafted with its geometry, another one in
// the zip can be chosen, and a `.shp` alone says what to upload. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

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
const zip = join(workspace, "docs", "guide", "data", "tracks.zip");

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

test("a zipped shapefile is drafted with its geometry, and another in the zip can be chosen", async () => {
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + "/$/ui/import/ds");
  await page.setInputFiles("#imp-file", zip);
  const query = page.locator("#imp-query");
  await query.waitFor();
  assert.match(await query.inputValue(), /from-archive=upload:tracks\.zip,location=tracks\.shp>/);
  assert.match(await query.inputValue(), /geo:asWKT \?tracks_wkt/);
  assert.equal(await page.inputValue("#imp-graph"), "urn:import:tracks");
  const select = page.locator("#imp-shp select");
  assert.deepEqual(await select.locator("option").allTextContents(), ["tracks.shp", "platforms.shp"]);

  await select.selectOption("platforms.shp");
  await page.waitForFunction(() => document.getElementById("imp-graph")?.value === "urn:import:platforms");
  assert.equal(await select.inputValue(), "platforms.shp");
  await page.selectOption("#imp-into", "graph");
  await page.click("#imp-run");
  await page.locator("#imp-out h2", { hasText: "Added to urn:import:platforms" }).waitFor();
  const ask = "ASK { GRAPH <urn:import:platforms> { ?s <http://www.opengis.net/ont/geosparql#hasGeometry>/<http://www.opengis.net/ont/geosparql#asWKT> ?w } }";
  const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(ask), { headers: { Accept: "application/sparql-results+json" } });
  assert.equal((await r.json()).boolean, true);
  assert.deepEqual(errors, []);
  await page.close();
});

test("a .shp alone says what to upload", async () => {
  const page = await browser.newPage();
  await page.goto(base + "/$/ui/import/ds");
  await page.setInputFiles("#imp-file", { name: "pipe.shp", mimeType: "application/octet-stream", buffer: Buffer.from("x") });
  const error = page.locator("#imp-work .error");
  await error.waitFor();
  assert.match(await error.textContent(), /\.shp, \.shx and \.dbf files .* in one zip/);
  await page.close();
});

test("coordinates in a system that nothing names give a warning", async () => {
  const page = await browser.newPage();
  // As the zip of a shapefile without a .prj answers.
  const warning = "pipes.shp: coordinates such as 150000 170000 are taken as longitude and latitude, which they cannot be.";
  await page.route("**/ds/import?name=*", async (route) => {
    const answer = await route.fetch();
    await route.fulfill({ response: answer, json: { ...(await answer.json()), warnings: [warning] } });
  });
  await page.goto(base + "/$/ui/import/ds");
  await page.setInputFiles("#imp-file", zip);
  const shown = page.locator("#imp-warnings");
  await shown.waitFor();
  assert.equal(await shown.textContent(), warning);
  await page.close();
});
