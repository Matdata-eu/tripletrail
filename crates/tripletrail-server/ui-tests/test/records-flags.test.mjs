// A saved record that breaks the shapes says so on the Records page (#1054): the record view
// runs the edit form's dry check and marks each value concerned with the shape's message, also
// after a save; a record that breaks nothing, or a dataset without such shapes, shows nothing
// new. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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

const SPEED = `@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <https://example.org/rail#> .
ex:SpeedShape a sh:NodeShape ; sh:targetClass ex:Section ;
  sh:property [ sh:path ex:maxSpeed ; sh:maxInclusive 250 ;
    sh:message "A section's maximum speed is at most 250 km/h" ] .
`;

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on the guide's network in a store of its own; its base URL. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-flags-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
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

async function open(base, path) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  return { context, page, errors };
}

const section = (id) => "/$/ui/records/ds?class=Section&iri=" + encodeURIComponent("https://example.org/rail#" + id);

/** The record shown: its note, and the row of `key` with its marks. */
async function shown(page, title, key) {
  await page.locator(".records-record-head h2", { hasText: title }).waitFor();
  // The marks come with the record, or a little after it.
  await page.waitForTimeout(500);
  return page.evaluate((key) => {
    const note = document.querySelector("#records-record .records-flags");
    const row = [...document.querySelectorAll("#records-record .records-field")]
      .find((r) => r.querySelector(".records-label").textContent === key);
    return {
      note: note && !note.hidden ? note.textContent : null,
      marks: row ? [...row.querySelectorAll(".records-flag")].map((f) => f.textContent) : null,
      all: document.querySelectorAll("#records-record .records-flag").length,
    };
  }, key);
}

test("a record that breaks the shapes is marked where it is read, also after a save", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const put = await fetch(base + "/$/datasets/ds/shapes/files/speed.ttl",
    { method: "PUT", headers: { "Content-Type": "text/turtle" }, body: SPEED });
  assert.ok(put.ok, `the shape file: ${put.status}`);
  const { context, page, errors } = await open(base, section("S07"));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // S07 was loaded with maxSpeed 300.
  let m = await shown(page, "S07", "maxSpeed");
  assert.match(m.note ?? "", /breaks the shapes/);
  assert.deepEqual(m.marks, ["⚠Breaks the shapes: A section's maximum speed is at most 250 km/h"]);
  assert.equal(m.all, 1);
  // S02 (50 km/h) breaks nothing: nothing new.
  await page.goto(base + section("S02"));
  m = await shown(page, "S02", "maxSpeed");
  assert.equal(m.note, null);
  assert.equal(m.all, 0);
  // S03 saved at 320 km/h: the save is flagged, and the record says so afterwards.
  await page.goto(base + section("S03"));
  await page.locator(".records-record-head h2", { hasText: "S03" }).waitFor();
  await page.click("#records-edit");
  await page.fill("#records-edit-maxSpeed-0", "320");
  await page.locator("#records-edit-maxSpeed-0").blur();
  await page.locator(".records-edit-status", { hasText: "breaks the shapes" }).waitFor();
  await page.click("#records-save");
  m = await shown(page, "S03", "maxSpeed");
  assert.match(m.note ?? "", /breaks the shapes/);
  assert.deepEqual(m.marks, ["⚠Breaks the shapes: A section's maximum speed is at most 250 km/h"]);
});

test("without a message in the shape, a sentence with the property's name says what is wrong (#2244)", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const put = await fetch(base + "/$/datasets/ds/shapes/files/speed.ttl", { method: "PUT", headers: { "Content-Type": "text/turtle" },
    body: `@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <https://example.org/rail#> .
ex:SpeedShape a sh:NodeShape ; sh:targetClass ex:Section ;
  sh:property [ sh:path ex:maxSpeed ; sh:name "Top speed" ; sh:maxInclusive 250 ] ;
  sh:property [ sh:path ex:owner ; sh:name "Owner" ; sh:minCount 1 ] .` });
  assert.ok(put.ok, `the shape file: ${put.status}`);
  const { context, page, errors } = await open(base, section("S07"));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator("#records-record .records-flags", { hasText: "breaks the shapes" }).waitFor();
  const flag = page.locator("#records-record .records-flag");
  assert.equal(await flag.textContent(), "⚠Breaks the shapes: Top speed must be 250 or less.");
  assert.equal(await flag.getAttribute("title"), "SHACL: sh:maxInclusive");
  const missing = page.locator("#records-record .records-flags [title='SHACL: sh:minCount']");
  assert.equal(await missing.textContent(), "Owner is missing.");
  assert.match(await page.textContent("#records-record .records-flags"), /This record breaks the shapes: Owner is missing\.$/);
});

test("shapes that can't be used: the record says that it was not checked (#1723)", async (t) => {
  const base = await serve();
  // A SPARQL constraint in the data whose prefix nothing declares, beside the speed limit.
  const loaded = await fetch(base + "/ds/data?default", { method: "POST", headers: { "Content-Type": "text/turtle" },
    body: SPEED + `ex:SpeedShape sh:sparql [ sh:select "SELECT $this WHERE { $this ex:maxSpeed ?v FILTER(?v < 0) }" ] .` });
  assert.ok(loaded.ok, `the shapes: ${loaded.status}`);
  const { context, page, errors } = await open(base, section("S07"));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const m = await shown(page, "S07", "maxSpeed");
  assert.match(m.note ?? "", /Not checked against the shapes.*unknown prefix ex:/);
  assert.doesNotMatch(m.note, /breaks the shapes/);
  await page.click("#records-edit");
  await page.fill("#records-edit-maxSpeed-0", "900");
  await page.locator("#records-edit-maxSpeed-0").blur();
  await page.locator(".records-edit-status", { hasText: "could not be checked against the shapes" }).waitFor();
});

test("without such shapes, a record shows no marks", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, section("S07"));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const m = await shown(page, "S07", "maxSpeed");
  assert.equal(m.note, null);
  assert.equal(m.all, 0);
});
