// rdf:List values (#1275): the Describe page shows a list as its members in order, and Explore
// draws a list as one node, named by its members, with the members in order in the side panel.
// An empty list (rdf:nil) is named as one, and a chain that loops stays a blank node.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` of the
// workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync, rmSync } from "node:fs";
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
const EX = "https://example.org/lists#";

const DATA = `@prefix ex: <${EX}> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:Shape a sh:NodeShape ; rdfs:label "Kind shape" ;
  sh:in ( "a" "b" "c" ) ; ex:stops ( ex:Gent ex:Brugge ) ; ex:none () ; ex:loop _:x .
_:x rdf:first "x" ; rdf:rest _:x .
ex:Gent rdfs:label "Gent" .
ex:Brugge rdfs:label "Brugge" .
`;

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "tt-explore-lists-"));
  writeFileSync(join(dir, "lists.ttl"), DATA);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", join(dir, "lists.ttl")], { stdio: ["ignore", "pipe", "pipe"] });
  base = await new Promise((resolve, reject) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) resolve(m[1]);
    };
    server.stdout.on("data", look);
    server.stderr.on("data", look);
    server.on("exit", (code) => reject(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 600; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  // Wait for the server to exit before removing its store, which it may still be writing (#1303).
  if (server) {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  }
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page reaching only the test's server, without the first-visit tour; errors on it fail the test. */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1400, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) => (route.request().url().startsWith(base) ? route.continue() : route.abort()));
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}
const SHAPE = encodeURIComponent(EX + "Shape");

test("the Describe page shows a list's members in order", async (t) => {
  const page = await open(t);
  await page.goto(base + "/ds/describe?iri=" + SHAPE);
  const row = page.locator("tr", { has: page.locator("th", { hasText: /^in$/ }) }).first();
  assert.deepEqual(await row.locator("ol.rdf-list > li").allTextContents(), ["a", "b", "c"]);
  // Members that are resources stay links, reachable with the keyboard.
  const stops = page.locator("tr", { has: page.locator("th", { hasText: /^stops$/ }) }).first();
  const links = stops.locator("ol.rdf-list > li a");
  assert.deepEqual(await links.allTextContents(), ["Gent", "Brugge"]);
  await links.first().focus();
  assert.equal(await page.evaluate(() => document.activeElement.textContent), "Gent");
  assert.equal(await page.locator("tr", { has: page.locator("th", { hasText: /^none$/ }) }).first().locator(".rdf-list.empty").textContent(), "empty list");
});

test("Explore draws a list as one node with its members in order", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds?iri=" + SHAPE);
  const list = page.locator(".ex-node", { hasText: "(a b c)" });
  await list.waitFor();
  assert.equal(await list.count(), 1);
  await page.locator(".ex-node", { hasText: "(Gent Brugge)" }).waitFor();
  await page.locator(".ex-node", { hasText: "empty list" }).waitFor();
  // The chain that loops stays a blank node, named by its link.
  await page.locator(".ex-node", { hasText: "loop" }).waitFor();
  // No node for the cells of a list.
  assert.equal(await page.locator(".ex-node", { hasText: "rest" }).count(), 0);
  await list.click({ modifiers: ["Control"] });
  const panel = page.locator(".ex-panel");
  await panel.locator("text=A list of 3 members, in order:").waitFor();
  assert.deepEqual(await panel.locator("ol.ex-list > li").allTextContents(), ["a", "b", "c"]);
  // A member that is a resource is a link that starts there.
  await page.locator(".ex-node", { hasText: "(Gent Brugge)" }).click({ modifiers: ["Control"] });
  const gent = panel.locator("ol.ex-list a", { hasText: "Gent" });
  await gent.focus();
  await page.keyboard.press("Enter");
  await page.waitForURL((u) => new URL(u).searchParams.get("iri") === EX + "Gent");
});
