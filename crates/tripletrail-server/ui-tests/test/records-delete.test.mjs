// Delete in Records takes the whole record, also from its other classes (#2212), and says first what
// stays when it has values that the form does not show.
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
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:hall a ex:Space ; rdfs:label "Hall" .
ex:r1 a ex:Space, ex:Room ; rdfs:label "Room 1" ; geo:hasGeometry ex:g1 .
ex:g1 a geo:Geometry ; geo:asWKT "POINT(4.4 50.9)"^^geo:wktLiteral .
ex:r2 a ex:Space, ex:Room ; rdfs:label "Room 2" .
ex:door a ex:Door ; ex:opensTo ex:r1 .
`;

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on a few rooms in a store of its own; its base URL. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-delete-"));
  writeFileSync(join(dir, "rooms.ttl"), DATA);
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", join(dir, "rooms.ttl")],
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

test("Records: Delete takes a record of two classes whole, and says what stays", async () => {
  const base = await serve();
  const page = await browser.newPage();
  await page.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  const record = (cls, id) => page.goto(`${base}/$/ui/records/ds?class=${cls}&iri=${encodeURIComponent(EX + id)}`);
  const status = async (cls, id) => (await fetch(`${base}/ds/api/v1/${cls}/${encodeURIComponent(EX + id)}?f=json`)).status;
  const dialog = page.locator("#confirm-dialog");

  await record("Room", "r1");
  await page.click("#records-edit");
  await page.click("#records-delete");
  await dialog.waitFor();
  assert.equal(await page.locator("#confirm-text").innerText(),
    "1 link you can see from other resources to this record will be left pointing at nothing.");
  await page.click("#confirm-ok");
  await page.locator("#records-count", { hasText: "1 record" }).waitFor();
  assert.equal(await status("Space", "r1"), 404);
  const classes = (await (await fetch(base + "/ds/search/classes")).json()).classes.map((c) => c.id).sort();
  assert.deepEqual(classes, ["Door", "Room", "Space"]);

  // The answer of a class whose shape does not show every value.
  await page.route(/\/ds\/api\/v1\/Room\/[^?]+\?dry=true/, (route) => (route.request().method() !== "DELETE" ? route.continue()
    : route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({
      dry: true, id: EX + "r2", referencedBy: 0, stays: { classes: [{ class: EX + "Space", title: "Space" }], values: 3 } }) })));
  await record("Room", "r2");
  await page.click("#records-edit");
  await page.click("#records-delete");
  await dialog.waitFor();
  assert.equal(await page.locator("#confirm-text").innerText(),
    "Part of the record is not deleted: it stays in Space, with 3 values that this form does not show. "
      + "No link you can see from another resource points to this record.");
  await page.close();
});
