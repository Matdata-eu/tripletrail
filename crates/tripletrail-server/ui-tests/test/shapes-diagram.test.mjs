// The Shapes page's Diagram (#1106): every node shape as a class diagram with links and
// cardinalities, filtered by layer, with the draft's changes; Mermaid as the server writes it,
// SVG and PNG; boxes dragged and moved with the keys; 200 shapes drawn in under 2 s.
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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-diagram-"));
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
const EX = "https://example.org/rail#";
const SECTION = "urn:tripletrail:shape:" + encodeURIComponent(EX + "Section");

test("the Diagram: boxes, links, filters, the draft, Mermaid, SVG, PNG and moving a box (#1106)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(SECTION) + "&tab=properties", 1440);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // A change in the draft: the diagram shows it.
  await page.getByLabel("name of the node shape").fill("Track section");
  await page.getByLabel("name of the node shape").press("Tab");
  await page.locator("#shapes-mode-diagram").click();
  assert.match(page.url(), /mode=diagram/);
  const boxes = page.locator(".sdg-box");
  await boxes.first().waitFor();
  assert.equal(await boxes.count(), 2);
  assert.match(await page.locator("#shapes-dgm-count").textContent(), /^2 of 2 node shapes/);
  const section = page.getByRole("button", { name: /^Track section, generated/ });
  assert.match(await section.textContent(), /maxSpeed : integer \[1\]/);
  assert.equal(await page.getByRole("img", { name: "Track section to Station, from, 1" }).count(), 1);
  // Mermaid: the server's text, with the draft's name.
  await page.locator("#shapes-dgm-mermaid").click();
  const text = await page.locator("#shapes-dgm-mermaid-text").textContent();
  const served = await (await fetch(base + "/$/datasets/ds/shapes/diagram?format=mermaid")).text();
  assert.equal(text, served.replace("class Section {", "class Track_section {").replaceAll("Section -->", "Track_section -->"));
  // SVG and PNG downloads.
  const [svgFile] = await Promise.all([page.waitForEvent("download"), page.locator("#shapes-dgm-svg").click()]);
  assert.equal(svgFile.suggestedFilename(), "shapes-ds.svg");
  const svgText = await (await svgFile.createReadStream()).toArray().then((c) => Buffer.concat(c).toString());
  assert.match(svgText, /^<svg[^>]*xmlns="http:\/\/www.w3.org\/2000\/svg"/);
  assert.match(svgText, /<style>/);
  const [pngFile] = await Promise.all([page.waitForEvent("download"), page.locator("#shapes-dgm-png").click()]);
  assert.equal(pngFile.suggestedFilename(), "shapes-ds.png");
  // A box picked with the keys, moved with the arrows, and kept there.
  await section.focus();
  await page.keyboard.press("Enter");
  // The panel of the box picked, with its name to change (#1229).
  assert.equal(await page.locator(".shapes-dgm-picked #shapes-dgm-name").inputValue(), "Track section");
  const before = await page.getByRole("button", { name: /^Track section, generated/ }).getAttribute("transform");
  await page.getByRole("button", { name: /^Track section, generated/ }).press("ArrowRight");
  const after = await page.getByRole("button", { name: /^Track section, generated/ }).getAttribute("transform");
  const x = (tr) => Number(/translate\(([-\d.]+)/.exec(tr)[1]);
  assert.equal(x(after) - x(before), 20);
  // Layers: without the generated one, nothing is drawn.
  await page.getByRole("checkbox", { name: /^Generated/ }).uncheck();
  assert.match(await page.locator("#shapes-dgm-count").textContent(), /^0 of 2 node shapes/);
  await page.getByRole("checkbox", { name: /^Generated/ }).check();
  // Open the shape's page from the box picked.
  await page.getByRole("button", { name: "Open the shape's page" }).click();
  await page.locator(".shapes-main h3", { hasText: "Section" }).waitFor();
  assert.doesNotMatch(page.url(), /mode=diagram/);
});

test("the Mermaid text stays open when the page draws itself again, with the diagram as it now is (#1837)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds", 1440);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // The superclasses, which the drawing is made again for, answer after the click.
  let answer;
  const held = new Promise((r) => { answer = r; });
  await page.route("**/shapes/diagram", async (route) => {
    await held;
    const response = await route.fetch();
    const json = await response.json();
    json.shapes[0].parents = [json.shapes[1].iri];
    await route.fulfill({ response, json });
  });
  await page.locator("#shapes-mode-diagram").click();
  await page.locator(".sdg-box").first().waitFor();
  await page.locator("#shapes-dgm-mermaid").click();
  const text = page.locator("#shapes-dgm-mermaid-text");
  const before = await text.textContent();
  assert.doesNotMatch(before, /<\|--/);
  answer();
  await page.locator(".sdg-edge.up").first().waitFor({ state: "attached" });
  const whole = await text.textContent();
  assert.match(whole, /<\|--/);
  // A zoom keeps it, and a filter changes it.
  await page.getByRole("button", { name: "Zoom in" }).click();
  assert.equal(await text.textContent(), whole);
  await page.getByRole("checkbox", { name: "Attributes" }).uncheck();
  assert.equal(await text.count(), 1);
  await page.getByRole("checkbox", { name: /^Generated/ }).uncheck();
  assert.equal(await text.textContent(), "classDiagram\n");
  await page.getByRole("checkbox", { name: /^Generated/ }).check();
  assert.equal(await text.textContent(), whole);
  // Closed, it stays closed.
  await page.locator("#shapes-dgm-out summary").click({ position: { x: 5, y: 5 } });
  await text.waitFor({ state: "hidden" });
  await page.getByRole("button", { name: "Zoom in" }).click();
  assert.equal(await text.count(), 0);
});

test("200 node shapes draw in under 2 s, and Fit makes them fit (#1106)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds", 1440);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const outline = await (await fetch(base + "/$/datasets/ds/shapes/outline")).json();
  outline.shapes = Array.from({ length: 200 }, (_, i) => ({ iri: "urn:s" + i, name: "Shape " + i, classes: ["urn:c" + i], layer: "own", instances: i,
    properties: Array.from({ length: 6 }, (_, j) => ({ path: "urn:p" + j, name: "p" + j,
      constraints: j === 0 ? { class: "urn:c" + ((i + 1) % 200), minCount: 1, maxCount: 1 } : { datatype: "http://www.w3.org/2001/XMLSchema#string" } })) }));
  await page.route("**/shapes/outline", (route) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(outline) }));
  await page.route("**/shapes/diagram", (route) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ shapes: [] }) }));
  await page.goto(base + "/$/ui/shapes/ds?mode=diagram");
  await page.locator(".shapes-dgm").waitFor();
  const ms = await page.evaluate(async () => {
    const t0 = performance.now();
    document.querySelector("#shapes-mode-table").click();
    document.querySelector("#shapes-mode-diagram").click();
    await new Promise((r) => requestAnimationFrame(() => r()));
    return performance.now() - t0;
  });
  assert.equal(await page.locator(".sdg-box").count(), 200);
  assert.ok(ms < 2000, `drawn in ${Math.round(ms)} ms`);
  await page.locator("#shapes-dgm-fit").click();
  const fits = await page.evaluate(() => {
    const wrap = document.querySelector(".shapes-dgm-wrap");
    return document.querySelector(".shapes-dgm-svg").getBoundingClientRect().width <= wrap.clientWidth;
  });
  assert.ok(fits, "Fit makes the diagram as wide as its box");
});
