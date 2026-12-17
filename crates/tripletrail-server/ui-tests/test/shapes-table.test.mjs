// The Shapes page's Table (#1227): every node shape in one table, a view per reader whose
// columns are that reader's settings, sorted and filtered on any column, cells edited with the
// keys into the draft, and one Save for the whole table.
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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-table-"));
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
const shapeIri = (c) => "urn:tripletrail:shape:" + encodeURIComponent(EX + c);

test("the Table edits every shape per reader with the keys, and one Save keeps it (#1227)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?mode=table");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const grid = page.getByRole("grid", { name: "Node shapes" });
  await grid.waitFor();
  assert.equal(await page.locator("#shapes-mode-table").getAttribute("aria-pressed"), "true");
  assert.equal(await grid.locator("tbody tr").count(), 2);
  // A reader's view: its settings as columns, in the link.
  await page.getByLabel("View for").selectOption("map");
  assert.match(page.url(), /mode=table&reader=map/);
  const heads = await grid.locator("thead tr").first().locator("th").allTextContents();
  assert.ok(heads.some((h) => h.startsWith("Map colour")), heads.join(" | "));
  const colourAt = heads.findIndex((h) => h.startsWith("Map colour"));
  const drawAt = heads.findIndex((h) => h.startsWith("Draw order"));

  // Sorted on Instances: Station (10) above Section (12), then the other way.
  await page.getByRole("button", { name: /^Sort on Instances/ }).click();
  assert.deepEqual(await grid.locator("tbody th").allTextContents(), ["Station", "Section"]);
  await page.getByRole("button", { name: /^Sort on Instances/ }).click();
  assert.deepEqual(await grid.locator("tbody th").allTextContents(), ["Section", "Station"]);
  assert.match(page.url(), /sort=instances&dir=desc/);

  // The keys: from the first cell down to Station, right to its colour, Enter edits it.
  await grid.locator("tbody th").first().focus();
  await page.keyboard.press("ArrowDown");
  for (let i = 0; i < colourAt; i++) await page.keyboard.press("ArrowRight");
  await page.keyboard.press("Enter");
  const colour = page.getByLabel("Map colour of Station");
  assert.equal(await page.evaluate(() => document.activeElement.getAttribute("aria-label")), "Map colour of Station");
  await page.keyboard.type("#ff0000");
  await page.keyboard.press("Enter");
  const colourCell = grid.locator("tbody tr", { hasText: "Station" }).locator("td").nth(colourAt - 1);
  assert.equal(await colourCell.getAttribute("data-changed"), "");
  assert.match(await colourCell.textContent(), /changed/);
  assert.equal(await page.locator("#shapes-showing-count").textContent(), "1 unsaved change");
  assert.equal(await colour.inputValue(), "#ff0000");

  // Esc puts the value back: no change.
  const drawCell = grid.locator("tbody tr", { hasText: "Section" }).locator("td").nth(drawAt - 1);
  await drawCell.focus();
  await page.keyboard.press("Enter");
  await page.keyboard.type("5");
  await page.keyboard.press("Escape");
  assert.equal(await page.getByLabel("Draw order of Section").inputValue(), "");
  assert.equal(await page.evaluate(() => document.activeElement.dataset.col), "drawOrder");
  assert.equal(await drawCell.getAttribute("data-changed"), null);

  // Esc puts back the value kept last, not the one the table was drawn with.
  const nameCell = grid.locator("tbody tr", { hasText: "Station" }).locator("td[data-col=name]");
  const nameBox = page.getByLabel("Name of Station");
  await nameCell.focus();
  await page.keyboard.press("Enter");
  await page.keyboard.type("Stop");
  await page.keyboard.press("Enter");
  await nameCell.focus();
  await page.keyboard.press("Enter");
  await page.keyboard.type("Halt");
  await page.keyboard.press("Escape");
  assert.equal(await nameBox.inputValue(), "Stop");
  assert.equal(await nameCell.getAttribute("data-changed"), "");
  assert.equal(await page.locator("#shapes-showing-count").textContent(), "2 unsaved changes");

  // "Reads it" off for the map: Space on the cell. All readers shows it as Hidden from.
  const readsCell = grid.locator("tbody tr", { hasText: "Section" }).locator("td[data-col=reads]");
  await readsCell.focus();
  await page.keyboard.press(" ");
  assert.equal(await page.getByLabel("Reads it of Section").isChecked(), false);
  assert.equal(await page.locator("#shapes-showing-count").textContent(), "3 unsaved changes");
  await page.getByLabel("View for").selectOption("all");
  const hidden = grid.locator("tbody tr", { hasText: "Section" }).locator("td[data-col=hiddenFrom]");
  assert.match(await hidden.textContent(), /map/);
  assert.equal(await hidden.getAttribute("data-changed"), "");

  // Filters on any column.
  await page.getByLabel("Filter Name").fill("sto");
  assert.deepEqual(await grid.locator("tbody th").allTextContents(), ["Station"]);
  await page.getByRole("button", { name: "Clear the filters" }).click();
  assert.equal(await grid.locator("tbody tr").count(), 2);

  // One Save for the whole table.
  await page.locator("#shapes-save").click();
  await page.locator("#shapes-save", { hasText: "Save changes" }).waitFor();
  const outline = await (await fetch(base + "/$/datasets/ds/shapes/outline")).json();
  const station = outline.shapes.find((s) => s.iri === shapeIri("Station"));
  const section = outline.shapes.find((s) => s.iri === shapeIri("Section"));
  assert.equal(station.color, "#ff0000");
  assert.equal(station.name, "Stop");
  assert.deepEqual(section.hiddenFrom, ["map"]);
  assert.equal(await grid.locator("[data-changed]").count(), 0);
});

test("the saved version of the Table can be sorted and filtered, not edited (#1227)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?mode=table&reader=map");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.getByLabel("Map colour of Station").fill("#00ff00");
  await page.getByLabel("Map colour of Station").press("Tab");
  await page.locator("#shapes-show-saved").click();
  assert.equal(await page.getByLabel("Map colour of Station").isDisabled(), true);
  assert.notEqual(await page.getByLabel("Map colour of Station").inputValue(), "#00ff00");
  assert.equal(await page.getByLabel("Filter Name").isDisabled(), false);
  assert.equal(await page.getByRole("button", { name: /^Sort on Name/ }).isDisabled(), false);
  assert.equal(await page.getByLabel("View for").isDisabled(), false);
  await page.locator("#shapes-show-draft").click();
  assert.equal(await page.getByLabel("Map colour of Station").inputValue(), "#00ff00");

  // Deactivated: no reader reads it, at once.
  await page.getByLabel("View for").selectOption("validation");
  assert.equal(await page.getByLabel("Reads it of Station").isChecked(), true);
  await page.getByLabel("Deactivated of Station").check();
  assert.equal(await page.getByLabel("Reads it of Station").isChecked(), false);
  assert.equal(await page.getByLabel("Reads it of Station").isDisabled(), true);
});
