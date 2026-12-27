// A dataset that refuses the writes that break its shapes, in the web UI (#1662): the setting,
// and what an upload, an update, the form of a record, the grid and the CSV import say of a
// refused write.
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

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

const EX = "https://example.org/rail#";
const DATA = `@prefix ex: <${EX}> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:MEC a ex:Station ; rdfs:label "Mechelen" ; ex:tracks 10 .
ex:BXS a ex:Station ; rdfs:label "Brussels" ; ex:tracks 12 .
ex:OLD a ex:Station ; ex:tracks 0 .
ex:S1 a ex:Section ; rdfs:label "S1" ; ex:from ex:MEC ; ex:to ex:BXS .`;
const SHAPES = `@prefix ex: <${EX}> . @prefix sh: <http://www.w3.org/ns/shacl#> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ;
  sh:property [ sh:path rdfs:label ; sh:minCount 1 ; sh:maxCount 1 ; sh:message "A station has a name"@en, "Een station heeft een naam"@nl ] ;
  sh:property [ sh:path ex:tracks ; sh:minInclusive 1 ; sh:maxCount 1 ; sh:message "A station has a track" ] .
ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ;
  sh:property [ sh:path rdfs:label ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:from ; sh:class ex:Station ; sh:maxCount 1 ; sh:message "A section starts at a station" ] ;
  sh:property [ sh:path ex:to ; sh:class ex:Station ; sh:maxCount 1 ; sh:message "A section ends at a station" ] .`;

/** A server on `DATA` with `SHAPES`, which refuses what breaks them when `refuse`; its URL. */
async function serve(refuse = true) {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-refused-writes-"));
  const network = join(dir, "data.ttl");
  writeFileSync(network, DATA);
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
  const put = await fetch(base + "/$/datasets/ds/shapes/files/network.ttl", { method: "PUT", headers: { "Content-Type": "text/turtle" }, body: SHAPES });
  assert.ok(put.ok, `the shapes: ${put.status}`);
  if (refuse) assert.ok((await fetch(base + "/$/datasets/ds/on-violation?onViolation=refuse", { method: "POST" })).ok);
  browser ??= await chromium.launch();
  return base;
}

async function open(t, base, path) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, locale: "nl-BE" });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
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

const ask = async (base, pattern) => {
  const r = await fetch(base + "/ds/sparql?format=json&query=" + encodeURIComponent(`PREFIX ex: <${EX}> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> ASK { ${pattern} }`));
  return (await r.json()).boolean;
};
/** The rows of the table of a refusal in `box`. */
const reasons = (box) => box.locator(".refused tbody tr").evaluateAll((rows) => rows.map((r) => [...r.cells].map((c) => c.textContent)).sort());
const station = (id) => "/$/ui/records/ds?class=Station&iri=" + encodeURIComponent(EX + id);

test("an administrator sets what happens to writes that break the shapes, by keyboard", async (t) => {
  const base = await serve(false);
  const page = await open(t, base, "/$/ui/datasets/ds?section=checks");
  const radio = (name) => page.getByRole("radio", { name });
  await radio(/^Write it/).waitFor();
  assert.ok(await radio(/^Write it/).isChecked());
  assert.ok(await page.locator("#checks-save").isDisabled());
  // What the data breaks already is told before anything is saved.
  await radio(/^Write it/).focus();
  await page.keyboard.press("ArrowDown");
  await page.locator("#checks-now[role=status]", { hasText: "The data has 2 violations now. They stay as they are and block no other write" }).waitFor();
  const setting = async () => (await (await fetch(base + "/$/datasets/ds")).json()).onViolation;
  assert.equal(await setting(), "flag");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await page.locator("#checks-msg[role=status]", { hasText: "A write that adds a violation is refused from now on." }).waitFor();
  assert.equal(await setting(), "refuse");
  assert.ok(await page.locator("#checks-save").isDisabled());
  await page.reload();
  await radio(/^Refuse it/).waitFor();
  assert.ok(await radio(/^Refuse it/).isChecked());
  // An error keeps the choice, to try again.
  let status = 500;
  await page.route("**/on-violation*", (route) => route.fulfill({ status, body: "The disk is full" }));
  await radio(/^Write it/).check();
  await page.click("#checks-save");
  await page.locator("#checks-msg", { hasText: "Not saved: The disk is full" }).waitFor();
  assert.ok(await radio(/^Write it/).isChecked());
  assert.ok(await page.locator("#checks-save").isEnabled());
  status = 403;
  await page.click("#checks-save");
  await page.locator("#checks-msg", { hasText: "only an administrator of this dataset" }).waitFor();
  await page.unroute("**/on-violation*");
  await page.click("#checks-save");
  await page.locator("#checks-msg", { hasText: "Every write passes from now on." }).waitFor();
  assert.equal(await setting(), "flag");
});

test("an upload and an update that are refused say why, and keep the file and the update", async (t) => {
  const base = await serve();
  const page = await open(t, base, "/$/ui/datasets/ds?section=add");
  await page.locator("#upload-btn").waitFor();
  const file = (name, id, tracks) => ({ name, mimeType: "text/turtle", buffer: Buffer.from(
    `@prefix ex: <${EX}> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> . ex:${id} a ex:Station ; rdfs:label "${id}" ; ex:tracks ${tracks} .`) });
  await page.setInputFiles("#upload-file", [file("good.ttl", "GOOD", 2), file("bad.ttl", "BAD", 0)]);
  await page.locator("#upload-files li").nth(1).waitFor();
  await page.click("#upload-btn");
  await page.locator("#upload-msg .refused[role=alert]").waitFor();
  assert.match(await page.locator("#upload-msg").innerText(), /Loaded good\.ttl in .* Not loaded: bad\.ttl\.\s+Nothing was written\./);
  assert.deepEqual(await reasons(page.locator("#upload-msg")), [["BAD", "tracks", "0", "A station has a track"]]);
  assert.deepEqual(await page.locator("#upload-files li .grow").allInnerTexts(), ["bad.ttl 152 B"]);
  assert.equal(await ask(base, "ex:GOOD a ex:Station"), true);
  assert.equal(await ask(base, "ex:BAD ?p ?o"), false);

  const update = `PREFIX ex: <${EX}> INSERT DATA { ex:NEW a ex:Station ; ex:tracks 0 }`;
  await page.goto(base + "/$/ui/query/ds?query=" + encodeURIComponent(update));
  await page.locator(".yasgui-runButton").waitFor();
  await page.click(".yasgui-runButton");
  await page.locator(".yasr .refused[role=alert]").waitFor();
  assert.deepEqual(await reasons(page.locator(".yasr")), [
    ["NEW", "label", "", "Een station heeft een naam"], ["NEW", "tracks", "0", "A station has a track"]]);
  assert.match(await page.locator(".yasr .refused").innerText(), /Nothing was written\..* adds 2 violations/);
  assert.match(await page.locator(".CodeMirror").evaluate((cm) => cm.CodeMirror.getValue()), /ex:NEW a ex:Station/);
});

test("the form of a record says why a save or a delete is refused, and keeps what was typed", async (t) => {
  const base = await serve();
  const page = await open(t, base, station("MEC"));
  await page.click("#records-edit");
  const tracks = page.locator("#records-edit-tracks-0");
  await tracks.fill("0");
  await tracks.blur();
  const status = page.locator(".records-edit-status");
  await status.filter({ hasText: "This dataset refuses writes that break its shapes. Fix what is marked below." }).waitFor();
  const problem = page.locator('[data-key="tracks"] .records-edit-problem');
  assert.equal(await problem.innerText(), "A station has a track");
  // An error, not a warning that a save would pass.
  assert.equal(await problem.locator(".warn").count(), 0);
  await page.click("#records-save");
  await status.filter({ hasText: "Not saved. This dataset refuses writes" }).waitFor();
  assert.equal(await tracks.inputValue(), "0");
  assert.equal(await ask(base, "ex:MEC ex:tracks 10"), true);
  // The section that starts there would lose its station.
  await page.click("#records-delete");
  await status.filter({ hasText: "Not deleted. This dataset refuses writes" }).waitFor();
  await page.locator(".records-edit-problem", { hasText: "S1, from (MEC): A section starts at a station" }).waitFor();
  assert.equal(await ask(base, "ex:MEC a ex:Station"), true);
  await tracks.fill("4");
  await tracks.blur();
  await status.filter({ hasText: "Ready to save." }).waitFor();
  await page.click("#records-save");
  await page.locator("#records-edit").waitFor();
  assert.equal(await ask(base, "ex:MEC ex:tracks 4"), true);

  // What the record broke before stays a warning, and does not stop a save.
  await page.goto(base + station("OLD"));
  await page.click("#records-edit");
  await page.locator("#records-edit-label-0").fill("Oud");
  await page.locator("#records-edit-label-0").blur();
  await status.filter({ hasText: "Can be saved, but breaks the shapes" }).waitFor();
  await page.click("#records-save");
  await page.locator("#records-edit").waitFor();
  assert.equal(await ask(base, "ex:OLD rdfs:label ?l"), true);
});

test("the grid and the CSV import mark the records that the shapes refuse", async (t) => {
  const base = await serve();
  const page = await open(t, base, "/$/ui/records/ds?class=Station");
  await page.locator(".tabulator-row a[title$='#MEC']").waitFor();
  await page.click("#records-edit-cells");
  await page.locator("#records-edit-cells[aria-pressed=true]").waitFor();
  const cell = (id) => page.locator(".tabulator-row", { has: page.locator(`a[title="${EX + id}"]`) }).locator('.tabulator-cell[tabulator-field="tracks"]');
  for (const [id, v] of [["MEC", "0"], ["BXS", "7"]]) {
    await cell(id).dblclick();
    await page.locator(".records-cell-editor input").fill(v);
    await page.keyboard.press("Enter");
  }
  await page.click("#records-save-cells");
  await page.click("#records-diff-save");
  await page.locator(".records-pending-note[role=alert]", { hasText: "Nothing was saved: 1 record was refused, as marked below. This dataset refuses writes that break its shapes." }).waitFor();
  assert.deepEqual(await page.locator(".records-refused li").allInnerTexts(), ["Mechelen: tracks: A station has a track."]);
  assert.equal(await ask(base, "ex:BXS ex:tracks 12"), true);
  // Both changes wait still: repaired, they are saved.
  await page.locator(".records-pending-count", { hasText: "2 changes in 2 records" }).waitFor();
  await cell("MEC").dblclick();
  await page.locator(".records-cell-editor input").fill("3");
  await page.keyboard.press("Enter");
  await page.click("#records-save-cells");
  await page.click("#records-diff-save");
  await page.locator(".records-pending-note", { hasText: "Saved 2 records." }).waitFor();
  assert.equal(await ask(base, "ex:MEC ex:tracks 3 . ex:BXS ex:tracks 7"), true);

  await page.goto(base + "/$/ui/records/ds?class=Station");
  await page.locator(".tabulator-row a[title$='#MEC']").waitFor();
  await page.click(".records-more summary");
  await page.click("#records-import");
  await page.setInputFiles("#records-import-file", { name: "stations.csv", mimeType: "text/csv",
    buffer: Buffer.from(`id,label,tracks\n${EX}A1,Aalst,5\n${EX}A2,Asse,0\n`) });
  await page.locator("#records-import-read").waitFor();
  await page.click("#records-import-next");
  await page.locator("#records-import-col-0").waitFor();
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
  assert.match(await page.locator('#records-import-rows tr[data-line="3"]').innerText(), /Skipped/);
  assert.match(await page.locator("#records-import-rows .ri-why-bad").innerText(), /A station has a track/);
  assert.equal(await page.locator("#records-import-rows .ri-why-warn").count(), 0);
  // The other row goes in without it.
  if (!(await page.locator("#records-import-skip").isChecked())) await page.check("#records-import-skip");
  await page.click("#records-import-next");
  await page.locator("#records-import-done", { hasText: "1 record imported" }).waitFor();
  assert.equal(await ask(base, "ex:A1 a ex:Station"), true);
  assert.equal(await ask(base, "ex:A2 ?p ?o"), false);
});
