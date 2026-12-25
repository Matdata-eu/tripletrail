// Shapes in the data (#1482): the Shapes page lists the node shapes the data holds under an
// area of their own, says which graph holds each, and that they are changed by writing the data.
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
  assert.match(await badge.getAttribute("title"), /In the data, graph urn:model: changed by writing the data/);
  await page.getByRole("tab", { name: "Properties" }).click();
  assert.match(await page.locator("#shapes-data-home").textContent(), /in the data, graph urn:model: change it there by writing the data/);
});

const SECTION = "https://example.org/rail#SectionShape";
async function sparql(base, update) {
  const r = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body: update });
  assert.ok(r.ok, await r.text());
}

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
