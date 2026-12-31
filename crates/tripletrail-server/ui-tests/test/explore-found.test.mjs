// Explore shows what it finds and tells classes apart: the view moves to a found path and to the
// nearest ends when they are outside it, and stays when they are not (#2036); a node takes its
// colour and its name in the legend from its most specific class, as its describe page does (#2037).
// So does it for what a click on a node opens (#2627), and "Path from here" says what is wrong with
// what was typed (#2628).
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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

/** A server on `turtle` in a store of its own; its base URL. */
async function serve(turtle, ...args) {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-explore-found-"));
  writeFileSync(join(dir, "data.ttl"), turtle);
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", join(dir, "data.ttl"), ...args],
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

async function open(base, path, viewport = { width: 1440, height: 900 }) {
  const context = await browser.newContext({ viewport });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  return { context, page, errors };
}

const EX = "https://example.org/net#";
const explore = (name) => "/$/ui/explore/ds?iri=" + encodeURIComponent(EX + name);

/** A chain of 9 nodes, `n0` to `n8`, of which `n6` to `n8` are ends. */
const CHAIN = "@prefix ex: <" + EX + "> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n" +
  Array.from({ length: 9 }, (_, i) => `ex:n${i} a ex:${i > 5 ? "End" : "Node"} ; rdfs:label "Node ${i}" . ${i ? `ex:n${i - 1} ex:next ex:n${i} .` : ""}`).join("\n");

/** The labels of the drawn nodes whose centre is outside the canvas, once the layout is still. */
async function outside(page) {
  const places = () => page.evaluate(() => [...document.querySelectorAll(".ex-node")].map((g) => {
    const m = g.getScreenCTM();
    const r = g.ownerSVGElement.getBoundingClientRect();
    return { label: g.textContent, x: Math.round(m.e - r.x), y: Math.round(m.f - r.y), w: r.width, h: r.height };
  }));
  let last = "";
  for (let same = 0, i = 0; same < 4 && i < 100; i++) {
    const now = JSON.stringify(await places());
    same = now === last ? same + 1 : 0;
    last = now;
    await page.waitForTimeout(100);
  }
  return JSON.parse(last).filter((p) => p.x < 0 || p.y < 0 || p.x > p.w || p.y > p.h).map((p) => p.label);
}
const transform = (page) => page.locator(".ex-node").first().evaluate((g) => g.parentElement.closest("[transform]").getAttribute("transform"));

async function start(t, turtle, path, ...args) {
  const base = await serve(turtle, ...args);
  const { context, page, errors } = await open(base, path);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return { base, page };
}

test("the view moves to a found path, and stays when it is in view (#2036)", async (t) => {
  const { page } = await start(t, CHAIN, explore("n0"));
  await page.locator(".ex-node", { hasText: "Node 1" }).waitFor();
  assert.deepEqual(await outside(page), []);
  const path = async (to) => {
    await page.getByRole("button", { name: "Path from here" }).click();
    const form = page.locator(".ex-path-to");
    await form.locator("input").first().fill(EX + to);
    await form.locator("button").first().click();
  };
  // One link away, in view already.
  const before = await transform(page);
  await path("n1");
  await page.locator("path.ex-edge.ex-path").first().waitFor();
  assert.deepEqual(await outside(page), []);
  assert.equal(await transform(page), before);
  await page.locator(".ex-node", { hasText: "Node 0" }).click();
  await path("n8");
  await page.locator(".ex-node", { hasText: "Node 8" }).waitFor();
  assert.deepEqual(await outside(page), []);
});

test("the view moves to the nearest ends, and the map's panel keeps them in view (#2036)", async (t) => {
  const { page } = await start(t, CHAIN, explore("n0"));
  await page.locator(".ex-node", { hasText: "Node 1" }).waitFor();
  await page.getByRole("button", { name: "Find nearest…" }).click();
  const form = page.getByRole("form", { name: /Find the nearest nodes/ });
  await form.locator("select[name=class] option[value='" + EX + "End']").waitFor({ state: "attached" });
  await form.getByLabel("Class", { exact: true }).selectOption(EX + "End");
  await form.getByLabel("How many").fill("3");
  await form.getByRole("button", { name: "Find", exact: true }).click();
  await form.getByRole("status").filter({ hasText: "Found 3 matches" }).waitFor();
  assert.deepEqual(await outside(page), []);
  await page.getByRole("button", { name: "Map", exact: true }).click();
  await page.locator(".ex-map").waitFor();
  assert.deepEqual(await outside(page), []);
});

/** The guide's sample network. */
const NETWORK = readFileSync(join(workspace, "docs", "guide", "data", "network.ttl"), "utf8");
const RAIL = "https://example.org/rail#";
const around = (name) => "/$/ui/explore/ds?iri=" + encodeURIComponent(RAIL + name);

/** The guide's example, "Click S01 and then Brussels-South", on a desktop and a phone. */
const OPENED = [{ width: 1440, height: 900 }, { width: 390, height: 844 }].map((viewport) => [viewport, "BXC", ["S01", "Brussels-South"]]);

test("what a click on a node opens is in view (#2627)", async (t) => {
  const base = await serve(NETWORK);
  const names = (page) => page.locator(".ex-node").evaluateAll((all) => all.map((g) => g.textContent));
  for (const [viewport, from, clicks] of OPENED) {
    const { context, page, errors } = await open(base, around(from), viewport);
    t.after(() => context.close());
    for (const click of clicks) {
      const node = page.locator(".ex-node", { hasText: click }).first();
      await node.waitFor();
      await outside(page); // still
      const before = await names(page);
      await node.click();
      await page.waitForFunction((n) => document.querySelectorAll(".ex-node").length > n, before.length);
      const out = await outside(page);
      assert.deepEqual(out.filter((name) => !before.includes(name)), [], `${from}, ${click} at ${viewport.width}`);
    }
    assert.deepEqual(errors, []);
  }
});

test("the view stays when what a node opens is in view already (#2627)", async (t) => {
  const { page } = await start(t, CHAIN, explore("n0"));
  await page.locator(".ex-node", { hasText: "Node 1" }).waitFor();
  await outside(page);
  // Zoomed out, with room on every side.
  const box = await page.locator(".ex-node", { hasText: "Node 0" }).locator("circle").first().boundingBox();
  await page.mouse.move(box.x + 5, box.y + 5);
  for (let i = 0; i < 6; i++) await page.mouse.wheel(0, 200);
  await outside(page);
  const before = await transform(page);
  const place = (name) => page.locator(".ex-node", { hasText: name }).first().getAttribute("transform");
  const nodes = [await place("Node 0"), await place("Node 1")];
  await page.locator(".ex-node", { hasText: "Node 1" }).click();
  await page.locator(".ex-node", { hasText: "Node 2" }).waitFor();
  assert.deepEqual(await outside(page), []);
  assert.equal(await transform(page), before);
  assert.deepEqual([await place("Node 0"), await place("Node 1")], nodes);
});

test("Path from here says what is wrong with what was typed (#2628)", async (t) => {
  const { page } = await start(t, NETWORK, around("BXN"));
  await page.getByRole("button", { name: "Path from here" }).click();
  const form = page.locator(".ex-path-to");
  const input = form.getByRole("textbox", { name: "Path to the IRI" });
  const note = form.getByRole("status");
  const find = async (text) => { await input.fill(text); await form.getByRole("button", { name: "Find" }).click(); };
  await find("Ottignies");
  await note.filter({ hasText: "Ottignies is not an IRI. Select the node, or paste its IRI." }).waitFor();
  assert.equal(await input.inputValue(), "Ottignies");
  assert.equal(await input.getAttribute("aria-invalid"), "true");
  await find(RAIL + "Otignies");
  await note.filter({ hasText: "Nothing in the data has the IRI " + RAIL + "Otignies." }).waitFor();
  assert.equal(await input.inputValue(), RAIL + "Otignies");
  await find(RAIL + "BXN");
  await note.filter({ hasText: "itself" }).waitFor();
  // The guide's path, 6 links, also with the brackets that SPARQL has.
  await find("<" + RAIL + "OTN>");
  await page.locator("path.ex-edge.ex-path").first().waitFor();
  assert.equal(await page.locator("path.ex-edge.ex-path").count(), 6);
});

const CLASSES = `@prefix ex: <${EX}> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:TrunkCable rdfs:subClassOf ex:Cable . ex:DistributionCable rdfs:subClassOf ex:Cable . ex:Cable rdfs:subClassOf ex:Asset .
ex:cab a ex:Cabinet ; ex:feeds ex:t1 , ex:d1 . `;

for (const [name, types, args] of [
  ["in the data", "ex:t1 a ex:TrunkCable , ex:Cable , ex:Asset . ex:d1 a ex:Asset , ex:DistributionCable , ex:Cable .", []],
  ["by RDFS", "ex:t1 a ex:TrunkCable . ex:d1 a ex:DistributionCable .", ["--rdfs", "ds"]],
]) {
  test("the legend has the most specific class, with superclasses " + name + " (#2037)", async (t) => {
    const { base, page } = await start(t, CLASSES + types, explore("cab"), ...args);
    const node = (label) => page.locator(".ex-node", { hasText: label });
    await node("t1").waitFor();
    const legend = page.locator(".ex-legend");
    await legend.getByText("TrunkCable").waitFor();
    await legend.getByText("DistributionCable").waitFor();
    assert.doesNotMatch((await legend.textContent()).replace(/TrunkCable|DistributionCable/g, ""), /Cable|Asset/);
    const colour = (label) => node(label).locator("circle").first().evaluate((c) => getComputedStyle(c).fill + c.getAttribute("style") + c.getAttribute("fill"));
    assert.notEqual(await colour("t1"), await colour("d1"));
    // The describe page names the same class first.
    const html = await (await fetch(base + "/ds/describe?iri=" + encodeURIComponent(EX + "d1"), { headers: { Accept: "text/html" } })).text();
    const first = ["DistributionCable", "Cable", "Asset"].map((c) => html.indexOf(">" + c + "<")).filter((i) => i >= 0);
    assert.equal(Math.min(...first), html.indexOf(">DistributionCable<"), "describe");
  });
}
