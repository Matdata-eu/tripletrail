// Explore's To query (#1110): the links shown become a SELECT pattern, each node a variable
// unless its IRI is kept, opened in a new tab of the Query page. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` by default).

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
  const dir = mkdtempSync(join(tmpdir(), "ui-explore-query-"));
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

const BXC = "https://example.org/rail#BXC";
const nodes = (page) => page.locator(".ex-node");

const GEO = "http://www.opengis.net/ont/geosparql#hasGeometry";

test("patternQuery names variables uniquely and keeps IRIs and classes as asked", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/explore/ds?iri=" + encodeURIComponent(BXC));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator(".ex-node.start").first().waitFor();
  const q = await page.evaluate(() => window.TripleTrailExplore.patternQuery([
    { id: "a", iri: "urn:x:a", label: "Gare du Midi", classes: ["urn:x:Station"], typed: true },
    { id: "b", iri: "urn:x:b", label: "Gare du Midi", classes: [] },
    { id: "c", iri: "urn:x:c", label: "gare-du-midi", classes: ["urn:x:Station"], keep: true, typed: true },
    { id: "_:b0", iri: null, label: "hasGeometry · Point", classes: [], keep: true },
    { id: "d", iri: "urn:x:d", label: "Liège", classes: [] },
    { id: "e", iri: "urn:x:e", label: "", classes: [] },
  ], [
    { from: "a", pred: "urn:x:next", to: "b" },
    { from: "b", pred: "urn:x:next", to: "c" },
    { from: "a", pred: "urn:x:geo", to: "_:b0" },
    { from: "d", pred: "urn:x:next", to: "e" },
    { from: "d", pred: "urn:x:next", to: "e" },
  ], "ds", "urn:x:a"));
  const lines = q.split("\n");
  assert.equal(lines[2], "SELECT DISTINCT ?Gare_du_Midi ?Gare_du_Midi_2 ?hasGeometry_Point ?Liege ?node WHERE {", q);
  assert.deepEqual(lines.slice(3, 10), [
    "  ?Gare_du_Midi <urn:x:next> ?Gare_du_Midi_2 .",
    // Kept: the IRI. A blank node can't be kept: a variable.
    "  ?Gare_du_Midi_2 <urn:x:next> <urn:x:c> .",
    "  ?Gare_du_Midi <urn:x:geo> ?hasGeometry_Point .",
    // A link drawn once.
    "  ?Liege <urn:x:next> ?node .",
    "  ?Gare_du_Midi a <urn:x:Station> .",
    "  <urn:x:c> a <urn:x:Station> .",
    "}",
  ], q);
  assert.equal(lines[10], "LIMIT 100");
  // Every node kept: SELECT *.
  const all = await page.evaluate(() => window.TripleTrailExplore.patternQuery(
    [{ id: "a", iri: "urn:x:a", label: "a", keep: true }, { id: "b", iri: "urn:x:b", label: "b", keep: true }],
    [{ from: "a", pred: "urn:x:p", to: "b" }], "ds", "urn:x:a"));
  assert.match(all, /SELECT DISTINCT \* WHERE \{\n  <urn:x:a> <urn:x:p> <urn:x:b> \.\n\}/);
});

test("To query opens the links shown as a pattern in a new Query tab (#1110)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/explore/ds?iri=" + encodeURIComponent(BXC));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const button = page.getByRole("button", { name: "To query" });
  await page.locator(".ex-node", { hasText: "S01" }).first().waitFor();
  // A station, its two sections and their other stations; the geometries hidden.
  for (const s of ["S01", "S02"]) {
    const before = await nodes(page).count();
    await page.locator(".ex-node", { hasText: s }).first().click();
    await page.waitForFunction((n) => document.querySelectorAll(".ex-node").length > n, before);
  }
  await page.getByRole("button", { name: "Filter" }).click();
  await page.locator(`.ex-filters label[title="${GEO}"] input`).uncheck();
  await page.getByRole("button", { name: "Close" }).click();
  assert.equal(await button.isEnabled(), true);
  const text = await page.evaluate(() => window.TripleTrailExplore.shownPattern());
  const patterns = text.split("\n").filter((l) => l.startsWith("  "));
  assert.equal(patterns.length, 4, text);
  assert.equal(text.match(/^SELECT DISTINCT (.*) WHERE/m)[1].split(" ").length, 5, text);
  // Its answers hold the combination drawn.
  const r = await fetch(base + "/ds/sparql", {
    method: "POST",
    headers: { "Content-Type": "application/sparql-query", Accept: "text/csv" },
    body: text,
  });
  assert.equal(r.status, 200, text);
  assert.ok((await r.text()).includes("https://example.org/rail#BXC"), text);
  // Keep the start's IRI: the pattern names it, one variable fewer.
  await page.locator(".ex-node.start").first().click({ modifiers: ["Control"] });
  await page.locator(".ex-keep-iri").check();
  const kept = await page.evaluate(() => window.TripleTrailExplore.shownPattern());
  assert.ok(kept.includes("<https://example.org/rail#BXC>"), kept);
  assert.equal(kept.match(/^SELECT DISTINCT (.*) WHERE/m)[1].split(" ").length, 4, kept);
  // Opened in a tab of its own on the Query page.
  await button.click();
  await page.waitForURL(/\/\$\/ui\/query\/ds/);
  // A tab of its own: the tab that was there keeps its query.
  await page.waitForFunction((q) => [...document.querySelectorAll("#yasgui .CodeMirror")].some((c) => c.CodeMirror.getValue() === q), kept);
  assert.ok(await page.evaluate(() => document.querySelectorAll("#yasgui .CodeMirror").length) >= 2);
});

test("To query is off on an empty canvas", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/explore/ds?iri=" + encodeURIComponent("https://example.org/rail#nothing"));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator(".ex-node.start").first().waitFor();
  await page.waitForTimeout(500);
  const button = page.getByRole("button", { name: "To query" });
  assert.equal(await button.isDisabled(), true);
  assert.match(await button.getAttribute("title"), /Expand a node first/);
});
