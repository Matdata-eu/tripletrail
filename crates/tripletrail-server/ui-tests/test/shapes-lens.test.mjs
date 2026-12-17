// The Shapes page's reader lens (#1226): Properties opens on All readers, a property × reader
// matrix worked with the arrow keys; a cell opens the property in the inspector with that
// reader's part open, apart from the data part; one reader shows its columns, "Also read by"
// and a preview, and unticking Read goes into the draft and shows in every view.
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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-lens-"));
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

test("All readers, a cell in the inspector, one reader and its preview (#1226)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(SECTION) + "&tab=properties", 1440);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const lens = page.getByRole("radiogroup", { name: "Seen by" });
  assert.equal(await lens.getByRole("radio", { checked: true }).textContent(), "All readers");
  const matrix = page.locator(".shapes-matrix");
  await matrix.waitFor();
  const heads = await matrix.locator("thead th").allTextContents();
  assert.deepEqual(heads, ["Property", "Values", "Count", "Validation", "Map", "Describe", "Search", "OGC", "REST", "GraphQL", "AI", "Forms"]);
  // The cells say how each reader uses the property.
  const speed = page.getByRole("button", { name: "Map of maxSpeed: values facet" });
  assert.equal(await page.getByRole("button", { name: "REST of maxSpeed: maxSpeed" }).count(), 1);
  // One cell in the Tab order; the arrow keys move between them.
  await page.getByRole("button", { name: "Validation of maxSpeed: ✓" }).focus();
  await page.keyboard.press("ArrowRight");
  assert.equal(await page.evaluate(() => document.activeElement.getAttribute("aria-label")), "Map of maxSpeed: values facet");
  assert.equal(await matrix.locator('[tabindex="0"]').count(), 1);
  // A cell opens the property: the data part apart from each reader's, that reader's open.
  await speed.click();
  const inspector = page.locator(".shapes-inspector");
  await inspector.waitFor();
  assert.match(await inspector.locator("h5").first().textContent(), /The data · every reader/);
  assert.equal(await inspector.locator("details[open]").count(), 1);
  assert.equal(await inspector.locator("details[open]").getAttribute("data-reader"), "map");
  assert.equal(await inspector.locator("#shapes-f-p-facet").count(), 1);
  // Hidden from the AI in the inspector: the matrix follows, and it is in the draft.
  await inspector.locator("details[data-reader=ai] summary").click();
  await inspector.getByLabel("Read by AI").uncheck();
  await page.getByRole("button", { name: "AI of maxSpeed: left out" }).waitFor();
  await page.locator("#shapes-save", { hasText: "Save 1 change" }).waitFor();
  // One reader: its columns, "Also read by", the preview; kept in the link.
  await lens.getByRole("radio", { name: "Map" }).click();
  assert.match(page.url(), /lens=map/);
  const table = page.locator(".shapes-lens-table");
  assert.deepEqual(await table.locator("thead th").allTextContents(), ["Property", "Read", "Facet", "Colour by", "Time", "Also read by"]);
  const row = table.locator("tbody tr", { has: page.getByRole("button", { name: "maxSpeed", exact: true }) });
  assert.equal(await row.locator("td").last().textContent(), "7 others, not AI");
  const preview = page.locator("#shapes-lens-preview");
  await preview.locator(".shapes-popup").waitFor();
  assert.match(await preview.textContent(), /Map, with the draft/);
  assert.match(await preview.textContent(), /maxSpeed/);
  // The geometry is named as the map draws it, not by its blank node's id (#1306).
  const geometry = preview.locator(".shapes-popup dt", { hasText: "hasGeometry" }).locator("xpath=following-sibling::dd[1]");
  assert.equal(await geometry.textContent(), "a line");
  assert.doesNotMatch(await preview.textContent(), /[0-9a-f]{32}/);
  // An API's preview is the fields and the values as text, said so, with no made-up envelope.
  await lens.getByRole("radio", { name: "REST" }).click();
  await preview.locator(".shapes-lens-fields").waitFor();
  assert.match(await preview.locator(".shapes-lens-about").textContent(), /a sketch, not the API's exact answer/);
  assert.equal(await preview.locator("pre").count(), 0);
  assert.equal(await preview.getByRole("rowheader", { name: "maxSpeed" }).count(), 1);
  await lens.getByRole("radio", { name: "Map" }).click();
  // The arrow keys move the lens; unticking Read hides the property from that reader.
  await lens.getByRole("radio", { name: "Map" }).press("ArrowRight");
  assert.equal(await lens.getByRole("radio", { checked: true }).textContent(), "Describe");
  await page.getByLabel("Describe reads maxSpeed").uncheck();
  // The same setting as before (Hidden from), now with two readers.
  await page.locator("#shapes-save", { hasText: "Save 1 change" }).waitFor();
  assert.equal(await page.getByLabel("Describe reads maxSpeed").isChecked(), false);
  assert.equal(await row.locator("td").last().textContent(), "7 others, not AI", "Describe itself is left out of the others");
  assert.match(await preview.textContent(), /Describe, with the draft/);
  assert.doesNotMatch(await page.locator("#shapes-lens-preview").textContent(), /maxSpeed/);
});
