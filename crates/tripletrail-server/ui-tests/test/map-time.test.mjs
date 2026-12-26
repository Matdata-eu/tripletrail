// The Map page's Time panel (#37, #2257), in Chromium: its sliders run from the earliest start or
// end that is known, also when a feature has an end and no start. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

// require() also finds a Playwright installed globally (NODE_PATH), which import does not.
const { chromium } = createRequire(import.meta.url)("playwright");

const workspace = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");

const CLOSURES = `@prefix ex: <https://example.org/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:c1 a ex:Closure ; ex:from "2026-12-24"^^xsd:date ; ex:to "2026-12-25"^^xsd:date ;
  geo:hasGeometry [ geo:asWKT "POINT(4.3 50.8)"^^geo:wktLiteral ] .
ex:c2 a ex:Closure ; ex:from "2026-12-26"^^xsd:date ;
  geo:hasGeometry [ geo:asWKT "POINT(4.4 50.8)"^^geo:wktLiteral ] .
ex:c3 a ex:Closure ; ex:to "2026-12-20"^^xsd:date ;
  geo:hasGeometry [ geo:asWKT "POINT(4.5 50.8)"^^geo:wktLiteral ] .
`;
const SHAPE = `@prefix ex: <https://example.org/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:ClosureShape a sh:NodeShape ; sh:targetClass ex:Closure ;
  tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;
  sh:property [ sh:path ex:from ; tts:key "from" ; tts:time tts:Time-Start ] ,
    [ sh:path ex:to ; tts:key "to" ; tts:time tts:Time-End ] .
`;

let server;
let browser;
let base;
let dir;

before(async () => {
  dir = mkdtempSync(join(tmpdir(), "tripletrail-map-time-"));
  const data = join(dir, "closures.ttl");
  writeFileSync(data, CLOSURES);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", data], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  base = await new Promise((resolve, reject) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) resolve(m[1]);
    };
    server.stdout.on("data", look);
    server.stderr.on("data", look);
    server.on("exit", () => reject(new Error(seen)));
  });
  while (!(await fetch(`${base}/$/ready`)).ok) await new Promise((r) => setTimeout(r, 50));
  const put = await fetch(`${base}/$/datasets/ds/shapes/files/closures.ttl`, { method: "PUT", body: SHAPE });
  assert.ok(put.ok, await put.text());
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
  rmSync(dir, { recursive: true, force: true });
});

test("the time sliders reach the end of a closure without a start", async () => {
  const page = await browser.newPage();
  await page.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await page.goto(`${base}/$/ui/map/ds`);
  await page.locator('[aria-label="Time"], [title^="Time"]').first().click();
  const slider = page.getByRole("slider", { name: "From day" });
  await slider.waitFor();
  assert.equal(await page.getByLabel("From", { exact: true }).getAttribute("min"), "2026-12-20");
  await slider.focus();
  await slider.press("ArrowRight");
  await slider.press("Home");
  assert.equal(await page.getByLabel("From", { exact: true }).inputValue(), "2026-12-20");
  await page.waitForURL(/datetime=2026-12-20/);
  await page.close();
});
