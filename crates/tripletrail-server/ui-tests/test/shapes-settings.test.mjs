// The record and map settings of the Shapes page (#1098): an IRI template refused next to its
// field when it names no key, then saved and used for a new record; Searchable unticked and
// saved as false. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail`
// by default).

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

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on the guide's network in a store of its own; its base URL. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-settings-"));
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


const EX = "https://example.org/rail#";
const STATION = "urn:tripletrail:shape:" + encodeURIComponent(EX + "Station");

test("an IRI template is checked, saved and used for a new record, and searchable is turned off", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(STATION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const save = page.locator("#shapes-save");
  await page.getByRole("button", { name: "All settings…" }).click();
  const template = page.locator("#shapes-f-n-iriTemplate");

  // A placeholder that is no key: refused, shown next to the field, nothing saved.
  await template.fill("https://example.org/station/{nope}");
  await template.press("Tab");
  await save.click();
  const error = page.locator("#shapes-f-n-iriTemplate-error");
  await error.waitFor();
  assert.match(await error.textContent(), /\{nope\} is no key of the shape: use \{uuid\} or one of .*code/);
  assert.equal(await page.locator("#shapes-f-n-iriTemplate").getAttribute("aria-invalid"), "true");
  assert.equal(await page.evaluate(() => document.activeElement && document.activeElement.id), "shapes-f-n-iriTemplate");

  // A key of the shape: saved, and a record made without an IRI gets one from it.
  await page.locator("#shapes-f-n-iriTemplate").fill("https://example.org/station/{code}");
  await page.locator("#shapes-f-n-iriTemplate").press("Tab");
  assert.equal(await error.count(), 0);
  await page.getByLabel("searchable of the node shape").uncheck();
  await save.click();
  await page.getByText(/Saved as version 2/).waitFor();
  await page.locator("#shapes-save", { hasText: "Save changes" }).waitFor();
  const o = await (await fetch(base + "/$/datasets/ds/shapes/outline")).json();
  const s = o.shapes.find((x) => x.iri === STATION);
  assert.equal(s.iriTemplate, "https://example.org/station/{code}");
  assert.equal(s.searchable, false);
  const made = await fetch(base + "/ds/api/v1/Station", {
    method: "POST", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ label: "Halle", code: "HAL" }),
  });
  const answer = await made.json();
  assert.equal(made.status, 201, JSON.stringify(answer));
  assert.equal(answer.id, "https://example.org/station/HAL");
});

test("the label and the validity are picked among the shape's properties (#1168)", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(STATION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.getByRole("button", { name: "All settings…" }).click();
  const label = page.locator("#shapes-f-n-labelPath");
  await label.waitFor();
  const choices = await label.locator("option").evaluateAll((os) => os.map((o) => o.value));
  assert.ok(choices.includes("http://www.w3.org/2000/01/rdf-schema#label"), choices.join("|"));
  assert.ok(choices.includes(EX + "code"));
  await label.selectOption("http://www.w3.org/2000/01/rdf-schema#label");
  // Both sides, one after the other: the second keeps the first.
  await page.getByLabel("From of the node shape's validity").selectOption(EX + "code");
  await page.getByLabel("Until of the node shape's validity").selectOption("http://www.w3.org/2000/01/rdf-schema#label");
  const save = page.locator("#shapes-save");
  assert.equal(await save.textContent(), "Save 2 changes");
  await save.click();
  await page.getByText(/Saved as version 2/).waitFor();
  await page.locator("#shapes-save", { hasText: "Save changes" }).waitFor();
  const o = await (await fetch(base + "/$/datasets/ds/shapes/outline")).json();
  const s = o.shapes.find((x) => x.iri === STATION);
  assert.equal(s.labelPath, "http://www.w3.org/2000/01/rdf-schema#label");
  assert.deepEqual(s.validity, { start: EX + "code", end: "http://www.w3.org/2000/01/rdf-schema#label" });
  // Read back into the pickers (the form stays open after the save).
  if (!(await page.locator("#shapes-f-n-labelPath").isVisible())) await page.getByRole("button", { name: "All settings…" }).click();
  assert.equal(await page.locator("#shapes-f-n-labelPath").inputValue(), "http://www.w3.org/2000/01/rdf-schema#label");
  assert.equal(await page.getByLabel("From of the node shape's validity").inputValue(), EX + "code");
});

test("a path set in the Turtle is shown read-only, and editing the other validity side keeps it (#1168)", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const files = base + "/$/datasets/ds/shapes/files/";
  const name = (await (await fetch(base + "/$/datasets/ds/shapes/outline")).json()).shapes.find((x) => x.iri === STATION).file;
  // The generated label path gives way to a sequence path written in the Turtle.
  const generated = await (await fetch(files + name)).text();
  const text = generated.replace(/(tts:labelPath|<http:\/\/w3id\.org\/tripletrail\/shapes#labelPath>)\s+\S+\s*;/, "");
  assert.notEqual(text, generated, generated);
  const TTS = "http://w3id.org/tripletrail/shapes#";
  const LABEL = "http://www.w3.org/2000/01/rdf-schema#label";
  const put = await fetch(files + name, {
    method: "PUT",
    body: text + `\n<${STATION}> <${TTS}labelPath> ( <${EX}code> <${LABEL}> ) ;\n` +
      `  <${TTS}validity> [ <${TTS}start> ( <${EX}code> <${LABEL}> ) ; <${TTS}end> <${EX}code> ] .\n`,
  });
  assert.equal(put.status, 200, await put.text());
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(STATION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.getByRole("button", { name: "All settings…" }).click();
  await page.locator("#shapes-f-n-validity").waitFor();
  assert.equal(await page.locator("#shapes-f-n-labelPath").count(), 0);
  assert.equal(await page.locator("#shapes-f-n-validity-start").count(), 0);
  assert.match(await page.locator("#shapes-f-n-validity").textContent(), /From A path, set in the Turtle/);
  await page.getByLabel("Until of the node shape's validity").selectOption(LABEL);
  await page.locator("#shapes-save").click();
  await page.getByText(/Saved as version 3/).waitFor();
  const s = (await (await fetch(base + "/$/datasets/ds/shapes/outline")).json()).shapes.find((x) => x.iri === STATION);
  assert.deepEqual(s.validity, { start: null, end: LABEL });
  assert.deepEqual(s.settingsInTurtle, ["labelPath", "validity.start"]);
});

test("the set's own settings are edited, undone and saved (#1168)", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(STATION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const strip = page.locator("#shapes-set-labelStrip");
  // A pattern that is no regular expression: refused next to its field, nothing saved.
  await strip.fill("(");
  await strip.press("Tab");
  await page.locator("#shapes-save").click();
  const refused = page.locator("#shapes-set-labelStrip-error");
  await refused.waitFor();
  assert.match(await refused.textContent(), /labelStrip "\(" is not a regular expression/);
  assert.equal(await strip.getAttribute("aria-invalid"), "true");
  assert.equal(await page.evaluate(() => document.activeElement && document.activeElement.id), "shapes-set-labelStrip");
  await strip.fill("^Station \n\n (old)$");
  await strip.press("Tab");
  await page.locator("#shapes-set-mostSpecificOnly").check();
  // The readers by the names Seen by gives them, not their keys (#1307).
  assert.deepEqual((await page.locator("#shapes-set-hidesGenerated label").allTextContents()).map((s) => s.trim()),
    ["Validation", "Map", "Describe", "Search", "OGC", "REST", "GraphQL", "AI", "Forms"]);
  await page.locator("#shapes-set-hidesGenerated").getByLabel("Search", { exact: true }).check();
  await page.locator("#shapes-set-hidesGenerated").getByLabel("Map", { exact: true }).check();
  const save = page.locator("#shapes-save");
  assert.equal(await refused.count(), 0);
  assert.equal(await strip.getAttribute("aria-invalid"), null);
  assert.equal(await save.textContent(), "Save 3 changes");
  // Undo takes the last change back.
  await page.locator("#shapes-undo").click();
  assert.equal(await page.locator("#shapes-set-hidesGenerated").getByLabel("Map", { exact: true }).isChecked(), false);
  await page.locator("#shapes-set-hidesGenerated").getByLabel("Map", { exact: true }).check();
  await save.click();
  await page.getByText(/Saved as version 2/).waitFor();
  const o = await (await fetch(base + "/$/datasets/ds/shapes/outline")).json();
  assert.deepEqual(o.set, {
    labelStrip: [" (old)$", "^Station "].sort(), mostSpecificOnly: true,
    hidesGenerated: ["map", "search"], qualityReport: [],
  });
  // Read back into the panel.
  assert.equal(await page.locator("#shapes-set-mostSpecificOnly").isChecked(), true);
  assert.equal(await page.locator("#shapes-set-hidesGenerated").getByLabel("Search", { exact: true }).isChecked(), true);
});

test("a range facet's colour classes are added, edited and saved (#1168)", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const SECTION = "urn:tripletrail:shape:" + encodeURIComponent(EX + "Section");
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(SECTION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.getByRole("button", { name: "maxSpeed", exact: true }).click();
  const add = page.getByRole("button", { name: "+ Class" });
  await add.click();
  await add.click();
  // Three classes: two bounds and the last for every higher speed.
  assert.equal(await page.locator("#shapes-f-p-colorClasses tbody tr").count(), 3);
  assert.equal(await page.locator("#shapes-f-p-colorClasses tbody tr").last().locator("td").first().textContent(), "and above");
  await page.getByLabel("Up to, class 1").fill("100");
  await page.getByLabel("Up to, class 1").press("Tab");
  await page.getByLabel("Label, class 1").fill("Slow");
  await page.getByLabel("Label, class 1").press("Tab");
  await page.getByLabel("Up to, class 2").fill("160");
  await page.getByLabel("Up to, class 2").press("Tab");
  await page.getByLabel("Label, class 3").fill("Fast");
  await page.getByLabel("Label, class 3").press("Tab");
  // A bound below the one before is refused next to the field.
  await page.getByLabel("Up to, class 2").fill("50");
  await page.getByLabel("Up to, class 2").press("Tab");
  await page.locator("#shapes-save").click();
  const error = page.locator("#shapes-f-p-colorClasses-error");
  await error.waitFor();
  assert.match(await error.textContent(), /class 2: upTo 50 is not above the class before/);
  await page.getByLabel("Up to, class 2").fill("160");
  await page.getByLabel("Up to, class 2").press("Tab");
  await page.locator("#shapes-save").click();
  await page.getByText(/Saved as version 2/).waitFor();
  const o = await (await fetch(base + "/$/datasets/ds/shapes/outline")).json();
  const p = o.shapes.find((x) => x.iri === SECTION).properties.find((x) => x.path === EX + "maxSpeed");
  assert.deepEqual(p.colorClasses, [{ upTo: 100, label: "Slow" }, { upTo: 160, label: null }, { upTo: null, label: "Fast" }]);
});
