// Browsing shapes (#1225): the tree groups node shapes by area and is worked with the keys, a
// search narrows it, the shape's page has tabs (Overview, Properties, Diagram, Turtle, Used by)
// kept in the link and kept while other shapes are picked, and a phone gets a picker.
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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-browse-"));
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
const shape = (c) => "urn:tripletrail:shape:" + encodeURIComponent(EX + c);
const SECTION = shape("Section");
const STATION = shape("Station");

test("the tree is worked with the keys, and picking a shape keeps the tab (#1225)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds", 1280);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const tree = page.getByRole("tree", { name: "Shapes by area" });
  await tree.waitFor();
  // One area, open: the generated shapes.
  const area = tree.getByRole("treeitem", { name: /Generated from the data/ }).first();
  assert.equal(await area.getAttribute("aria-expanded"), "true");
  assert.equal(await page.getByRole("tab", { selected: true }).textContent(), "Overview");
  // One stop in the tab order; Down, Down, Enter opens Station.
  assert.equal(await tree.locator('[tabindex="0"]').count(), 1);
  await area.focus();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.locator(".shapes-main h3", { hasText: "Station" }).waitFor();
  assert.match(page.url(), /shape=urn%3Atripletrail%3Ashape%3A/);
  assert.equal(await page.locator(".shapes-item.active .shapes-item-title").textContent(), "Station");
  // Right opens the shape's property shapes; picking one opens Properties at its settings.
  await page.keyboard.press("ArrowRight");
  const code = tree.getByRole("treeitem", { name: "code" });
  await code.waitFor();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  assert.equal(await page.evaluate(() => document.activeElement.textContent), "code");
  await page.keyboard.press("Enter");
  assert.equal(await page.getByRole("tab", { selected: true }).textContent(), "Properties");
  assert.match(page.url(), /tab=properties/);
  assert.equal(await page.getByTitle("All settings of " + EX + "code").getAttribute("aria-expanded"), "true");
  // Left goes back to the shape, and Left again closes it.
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("ArrowLeft");
  assert.equal(await code.count(), 0);
  // The tabs: arrow keys move between them, and the tab stays when another shape is picked.
  await page.getByRole("tab", { name: "Properties" }).focus();
  await page.keyboard.press("ArrowRight");
  assert.equal(await page.getByRole("tab", { selected: true }).textContent(), "Diagram");
  await page.locator(".shapes-diagram").waitFor();
  await tree.getByRole("treeitem", { name: /^Section/ }).locator(".shapes-item-title").click();
  await page.locator(".shapes-main h3", { hasText: "Section" }).waitFor();
  assert.equal(await page.getByRole("tab", { selected: true }).textContent(), "Diagram");
  assert.match(page.url(), /tab=diagram/);
  // The search finds shapes by a property's name too.
  await page.getByLabel("Find a shape, class or property").fill("maxSpeed");
  assert.equal(await tree.locator(".shapes-item").count(), 1);
  assert.match(await page.locator(".shapes-side [role=status]").textContent(), /^1 of 2 node shapes/);
});

test("Turtle shows one shape, and Used by names the shapes that link to it (#1225)", async (t) => {
  const base = await serve();
  // The server's side: one shape as Turtle, a missing shape, and a value that is no IRI.
  const one = await fetch(base + "/$/datasets/ds/shapes?shape=" + encodeURIComponent(STATION), { headers: { Accept: "text/turtle" } });
  assert.equal(one.status, 200);
  const text = await one.text();
  assert.match(text, /rail#code/);
  assert.doesNotMatch(text, /rail#maxSpeed/, "only the one shape");
  assert.equal((await fetch(base + "/$/datasets/ds/shapes?shape=" + encodeURIComponent(EX + "Nothing"))).status, 404);
  assert.equal((await fetch(base + "/$/datasets/ds/shapes?shape=not%20an%20iri")).status, 400);

  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(STATION) + "&tab=turtle", 1280);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const pre = page.getByLabel("Turtle of Station");
  await pre.waitFor();
  assert.match(await pre.textContent(), /rail#code/);
  await page.getByRole("tab", { name: "Used by" }).click();
  const others = page.locator(".shapes-usedby section", { hasText: "Other shapes" });
  assert.match(await others.textContent(), /Section.*links here through from, to/s);
  await others.getByRole("button", { name: "Section" }).click();
  await page.locator(".shapes-main h3", { hasText: "Section" }).waitFor();
  assert.equal(await page.getByRole("tab", { selected: true }).textContent(), "Used by");
  assert.match(await page.locator(".shapes-usedby").textContent(), /No other shape links to this one/);
});

test("on a phone a picker takes the tree's place (#1225)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(SECTION), 390);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const picker = page.getByLabel("Shape", { exact: true });
  await picker.waitFor();
  assert.equal(await page.locator(".shapes-tree").isVisible(), false);
  await picker.selectOption(STATION);
  await page.locator(".shapes-main h3", { hasText: "Station" }).waitFor();
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth), 0, "the page scrolls sideways");
});
