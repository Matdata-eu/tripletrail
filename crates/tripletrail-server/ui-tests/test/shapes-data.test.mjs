// Shapes in the data (#1482): the Shapes page lists the node shapes the data holds under an
// area of their own, says which graph holds each, and saves a change to that graph (#1512).
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-data-"));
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

async function open(base, path, width) {
  const context = await browser.newContext({ viewport: { width, height: 800 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  return { context, page, errors };
}

test("the shapes in the data are listed with their graph, read in place (#1482)", async (t) => {
  const base = await serve();
  const update = `PREFIX ex: <https://example.org/rail#>
    PREFIX sh: <http://www.w3.org/ns/shacl#>
    INSERT DATA { GRAPH <urn:model> {
      ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ; sh:name "Track section" } }`;
  const r = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body: update });
  assert.ok(r.ok, await r.text());
  // The outline says where it lives.
  const outline = await (await fetch(base + "/$/datasets/ds/shapes/outline")).json();
  const listed = outline.shapes.find((s) => s.iri === "https://example.org/rail#SectionShape");
  assert.equal(listed.layer, "data");
  assert.deepEqual(listed.graphs, ["urn:model"]);

  const { context, page, errors } = await open(base, "/$/ui/shapes/ds", 1280);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const tree = page.getByRole("tree", { name: "Shapes by area" });
  const area = tree.getByRole("treeitem", { name: /From the data/ }).first();
  await area.waitFor();
  // Its area opens like any other.
  await area.locator(".shapes-area-label").click();
  assert.equal(await area.getAttribute("aria-expanded"), "true");
  await tree.getByRole("treeitem", { name: /^Track section/ }).locator(".shapes-item-title").click();
  const badge = page.locator(".shapes-main h3 .shapes-layer");
  assert.equal(await badge.textContent(), "data");
  assert.equal(await badge.getAttribute("title"), "In the data, graph urn:model");
  await page.getByRole("tab", { name: "Properties" }).click();
  assert.ok(await page.getByRole("radio", { name: "graph urn:model" }).isChecked());
  assert.match(await page.locator("#shapes-to-graph-note").textContent(), /there is no undo/);
});

const SECTION = "https://example.org/rail#SectionShape";
/** The guide's network with shapes in graphs of the data: one shared property shape, one shape in two graphs. */
async function serveShapes() {
  const base = await serve();
  await sparql(base, `PREFIX ex: <https://example.org/rail#>
    PREFIX sh: <http://www.w3.org/ns/shacl#>
    INSERT DATA {
      GRAPH <urn:model> {
        ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ; sh:name "Track section" ; ex:note "kept" ;
          sh:property ex:LabelShape , [ sh:path ex:speed ; sh:name "Speed" ] .
        ex:SwitchShape a sh:NodeShape ; sh:targetClass ex:Switch ; sh:name "Switch" ; sh:property ex:LabelShape .
        ex:LabelShape sh:path ex:label ; sh:name "Label" .
        ex:TwiceShape a sh:NodeShape ; sh:targetClass ex:Twice ; sh:name "Twice" }
      GRAPH <urn:other> { ex:TwiceShape a sh:NodeShape } }`);
  return base;
}
async function sparql(base, update) {
  const r = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body: update });
  assert.ok(r.ok, await r.text());
}
const model = async (base) => (await fetch(base + "/ds/data?graph=urn:model", { headers: { Accept: "application/n-triples" } })).text();
const ownVersion = async (base) => (await (await fetch(base + "/$/datasets/ds/shapes/files")).json()).version;
const properties = (iri) => "/$/ui/shapes/ds?tab=properties&shape=" + encodeURIComponent(iri);

test("a change of a shape in the data is saved to its graph (#1512)", async (t) => {
  const base = await serveShapes();
  const { context, page, errors } = await open(base, properties(SECTION), 1280);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const name = page.getByRole("textbox", { name: "name of the node shape" });
  await name.fill("Line section");
  // By keyboard: the field, Save, and the dialog that names the graph.
  await name.press("Tab");
  const save = page.locator("#shapes-save");
  assert.equal(await save.textContent(), "Save 1 change");
  await save.press("Enter");
  const dialog = page.locator("#confirm-dialog");
  await dialog.waitFor();
  assert.match(await dialog.textContent(), /Line section|Track section/);
  assert.match(await dialog.textContent(), /in graph urn:model.*no undo/);
  // Cancelled, nothing is written and the change is still there.
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  assert.equal(await name.inputValue(), "Line section");
  assert.match(await model(base), /"Track section"/);
  await save.press("Enter");
  await dialog.getByRole("button", { name: "OK" }).or(dialog.locator("button[value=ok]")).first().press("Enter");
  await page.getByText(/Saved in the data/).waitFor();
  const now = await model(base);
  assert.match(now, /"Line section"/);
  assert.doesNotMatch(now, /"Track section"/);
  assert.match(now, /"kept"/);
  assert.equal(await ownVersion(base), null, "the own set is unchanged");
  assert.equal(await page.evaluate(() => document.activeElement.id), "shapes-panel", "the focus is back on the shape");

  // What another shape shares is read-only, and says so.
  assert.match(await page.locator("#shapes-data-shared").textContent(), /label \(SwitchShape\)/);

  // The own set stays a choice, and leaves the data as it is.
  await page.getByRole("radio", { name: "the dataset's own set" }).check();
  await name.fill("Own section");
  await name.press("Tab");
  await save.click();
  await page.getByText(/Saved as version 1/).waitFor();
  assert.equal(await ownVersion(base), 1);
  assert.equal(await model(base), now);
});

test("a question asked right after another was cancelled takes its own answer (#1963)", async (t) => {
  const base = await serveShapes();
  const { context, page, errors } = await open(base, properties(SECTION), 1280);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.getByRole("textbox", { name: "name of the node shape" }).fill("Line section");
  await page.keyboard.press("Tab");
  await page.locator("#shapes-save").click();
  const dialog = page.locator("#confirm-dialog");
  await dialog.waitFor();
  const writes = [];
  page.on("request", (r) => { if (r.method() === "PATCH") writes.push(r.url()); });
  // Cancelled and asked again in one go: the "close" of the first comes when the second is open.
  await page.evaluate(() => {
    document.querySelector("#confirm-dialog").close();
    document.querySelector("#shapes-save").click();
  });
  await dialog.getByRole("button", { name: "OK" }).click();
  await page.getByText(/Saved in the data/).waitFor();
  await page.waitForTimeout(300);
  assert.equal(writes.length, 1, "the cancelled question writes nothing: " + writes.join(" "));
  assert.match(await model(base), /"Line section"/);
});

test("a shape that changed meanwhile is not overwritten, and the edit is kept (#1512)", async (t) => {
  const base = await serveShapes();
  const { context, page, errors } = await open(base, properties(SECTION), 1280);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const name = page.getByRole("textbox", { name: "name of the node shape" });
  await name.fill("Mine");
  await name.press("Tab");
  await sparql(base, `INSERT DATA { GRAPH <urn:model> { <${SECTION}> <http://www.w3.org/ns/shacl#order> 7 } }`);
  const confirm = async () => {
    await page.locator("#shapes-save").click();
    await page.locator("#confirm-dialog button[value=ok]").click();
  };
  await confirm();
  const alert = page.locator("#shapes-refused");
  await alert.waitFor();
  assert.match(await alert.textContent(), /was not saved.*changed since it was read.*Your changes are kept/);
  assert.equal(await page.evaluate(() => document.activeElement.id), "shapes-read-again");
  assert.doesNotMatch(await model(base), /"Mine"/);
  assert.equal(await name.inputValue(), "Mine");
  await page.locator("#shapes-read-again").press("Enter");
  await alert.waitFor({ state: "detached" });
  assert.equal(await name.inputValue(), "Mine");
  await confirm();
  await page.getByText(/Saved in the data/).waitFor();
  const now = await model(base);
  assert.match(now, /"Mine"/);
  assert.match(now, /#order>/);
});

test("a shape the caller can't change in the data is read-only, with the reason (#1512)", async (t) => {
  const base = await serveShapes();
  const twice = await open(base, properties("https://example.org/rail#TwiceShape"), 1280);
  const { context, page, errors } = twice;
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const name = page.getByRole("textbox", { name: "name of the node shape" });
  await name.waitFor();
  assert.ok(await name.isDisabled());
  assert.ok(await page.locator("#shapes-to-graph").isDisabled());
  assert.match(await page.locator("#shapes-to-graph-note").textContent(), /Read-only: .*several graphs/);
  // The own set can still go over it.
  await page.getByRole("radio", { name: "the dataset's own set" }).check();
  assert.ok(await name.isEnabled());

  // Refused when it is saved, for lack of rights and for a server error: both keep the edit.
  await page.goto(base + properties(SECTION));
  await name.fill("Mine");
  await name.press("Tab");
  for (const [status, body] of [[403, "You may not write the graph urn:model"], [500, "The disk is full"]]) {
    await context.route("**/ds/data-shape?shape=*", (route) => route.fulfill({ status, body }));
    await page.locator("#shapes-save").click();
    await page.locator("#confirm-dialog button[value=ok]").click();
    await page.locator("#shapes-refused", { hasText: body }).waitFor();
    assert.equal(await page.evaluate(() => document.activeElement.id), "shapes-refused", "the reason is in view");
    assert.equal(await name.inputValue(), "Mine");
    await context.unroute("**/ds/data-shape?shape=*");
  }
});

test("a property added on the Diagram goes to the shape's graph, or the page says it does not (#1647)", async (t) => {
  const base = await serveShapes();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?mode=diagram", 1280);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const add = async (shape, path) => {
    await page.getByRole("button", { name: shape }).focus();
    await page.keyboard.press("Enter");
    await page.locator("#shapes-dgm-prop").click();
    await page.locator("#shapes-dgm-form-first").fill(path);
    const says = await page.locator("#shapes-dgm-form-home").textContent();
    await page.locator("#shapes-dgm-form-add").click();
    await page.getByRole("button", { name: "Delete the property" }).first().waitFor();
    return says;
  };
  assert.match(await add(/^Track section, data/, "https://example.org/rail#gauge"), /to the data, graph urn:model/);
  assert.match(await add(/^Twice, data/, "https://example.org/rail#second"), /own set.*can't be changed there: .*several graphs/);
  const save = page.locator("#shapes-save");
  assert.equal(await save.textContent(), "Save 2 changes");
  await save.click();
  const dialog = page.locator("#confirm-dialog");
  await dialog.waitFor();
  const asked = await dialog.textContent();
  assert.match(asked, /Track section in graph urn:model/);
  assert.doesNotMatch(asked, /Twice/);
  await dialog.locator("button[value=ok]").click();
  await page.getByText(/Saved in the data: Track section\. Saved as version 1/).waitFor();
  const now = await model(base);
  assert.match(now, /rail#gauge>/);
  assert.doesNotMatch(now, /rail#second>/);
  const own = await (await fetch(base + "/$/datasets/ds/shapes/files")).json();
  assert.deepEqual(own.files.map((f) => f.name), ["TwiceShape.ttl"]);
});

test("the header says where the shapes come from, a shape in the data has its count, and results name shapes without an IRI (#1741, #1742)", async (t) => {
  const base = await serve();
  await sparql(base, `PREFIX ex: <https://example.org/rail#>
    PREFIX sh: <http://www.w3.org/ns/shacl#>
    INSERT DATA { GRAPH <urn:model> {
      ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ;
        sh:property [ sh:path ex:maxSpeed ; sh:name "Maximum speed" ; sh:maxInclusive 1 ] .
      ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ;
        sh:property [ sh:path [ sh:inversePath ex:from ] ; sh:minCount 100 ] . } }`);
  const outline = await (await fetch(base + "/$/datasets/ds/shapes/outline")).json();
  assert.equal(outline.shapes.find((s) => s.iri === SECTION).instances, 12);

  const { context, page, errors } = await open(base, "/$/ui/shapes/ds", 1280);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const head = page.locator(".shapes-head");
  await head.getByText(/In use:/).waitFor();
  const said = await head.getByText(/In use:/).textContent();
  assert.match(said, /^In use: 2 shapes from the data · \d+ generated$/);

  await page.locator("#shapes-mode-changes").click();
  await page.getByRole("button", { name: "Validate before and after" }).click();
  const table = page.locator("#shapes-out table", { has: page.locator("caption", { hasText: "Results by shape" }) });
  await table.waitFor();
  const names = await table.locator("tbody td:first-child").allTextContents();
  assert.deepEqual(names.sort(), ["Section › Maximum speed", "Station › ← from"]);
});
