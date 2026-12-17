// Undo and redo of the Shapes page's unsaved changes (#1138): three edits (a setting, a
// constraint, a group), two undone by the button and Ctrl+Z, one redone by Ctrl+Shift+Z, then
// saved; Ctrl+Z in a text being typed stays the text's own; a save clears the history.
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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-undo-"));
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
const code = EX + "code";
const id = (name) => "#shapes-c-p-" + code.replace(/[^A-Za-z0-9]+/g, "_") + "-" + name;

test("unsaved changes are undone and redone, by button and keyboard, and the save keeps what is left", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(STATION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const undo = page.getByRole("button", { name: "Undo the last unsaved change" });
  const redo = page.getByRole("button", { name: "Redo the change undone last" });
  await undo.waitFor();
  assert.equal(await undo.isDisabled(), true);
  assert.equal(await redo.isDisabled(), true);
  const save = page.locator("#shapes-save");

  // 1. The node shape's name; 2. code's minCount; 3. code's group.
  const name = page.getByLabel("name of the node shape");
  await name.fill("Railway station");
  await name.press("Tab");
  await page.getByRole("button", { name: "code", exact: true }).click();
  await page.locator(id("minCount")).fill("0");
  await page.locator(id("minCount")).press("Tab");
  await page.getByLabel("group of code").first().selectOption("http://w3id.org/tripletrail/shapes#Group-Links");
  assert.equal(await save.textContent(), "Save 3 changes");
  assert.equal(await undo.isDisabled(), false);

  // Ctrl+Z in a text being typed is the text's own: the page's changes stay.
  const box = page.locator("#shapes-g-new");
  await box.focus();
  await page.keyboard.type("Ops");
  await page.keyboard.press("Control+z");
  assert.equal(await box.inputValue(), "");
  assert.equal(await save.textContent(), "Save 3 changes");

  // Undo the group by the button, then the minCount by Ctrl+Z (the focus is on the button).
  await undo.click();
  assert.equal(await save.textContent(), "Save 2 changes");
  assert.equal(await page.getByLabel("group of code").first().inputValue(), "http://w3id.org/tripletrail/shapes#Group-Attributes");
  await page.keyboard.press("Control+z");
  assert.equal(await save.textContent(), "Save 1 change");
  assert.equal(await page.locator(id("minCount")).inputValue(), "1");
  assert.equal(await redo.isDisabled(), false);
  // Redo the minCount by Ctrl+Shift+Z.
  await page.keyboard.press("Control+Shift+z");
  assert.equal(await save.textContent(), "Save 2 changes");
  assert.equal(await page.locator(id("minCount")).inputValue(), "0");
  assert.equal(await redo.isDisabled(), false);

  // The Turtle a save writes, on Changes (#1228), then the save; the history goes with it.
  await page.locator("#shapes-mode-changes").click();
  await page.getByRole("button", { name: "Export Turtle" }).click();
  const turtle = await page.locator("#shapes-out pre").first().textContent();
  await page.locator("#shapes-mode-browse").click();
  assert.match(turtle, /Railway station/);
  assert.match(turtle, /minCount 0/);
  await save.click();
  await page.getByText(/Saved as version 2/).waitFor();
  // The page is drawn again once the saved set is read back.
  await page.locator("#shapes-save", { hasText: "Save changes" }).waitFor();
  assert.equal(await undo.isDisabled(), true);
  assert.equal(await redo.isDisabled(), true);
  const o = await (await fetch(base + "/$/datasets/ds/shapes/outline")).json();
  const s = o.shapes.find((x) => x.iri === STATION);
  assert.equal(s.name, "Railway station");
  const p = s.properties.find((x) => x.path === code);
  assert.equal(p.constraints.minCount, 0);
  assert.equal(p.group, "http://w3id.org/tripletrail/shapes#Group-Attributes");
});
