// The Shapes page's Changes (#1228): the bar under Browse and Table keeps Undo, Redo, Save,
// Review and Discard; Changes lists what the draft changes against the saved shapes, each item
// opening where it was changed, offers the previews per reader and validation before and after,
// and makes the draft live with Save, Export or Discard. A refused save opens the field.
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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-changes-"));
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

test("Changes: the summary, back to where a change was made, Export, Save (#1228)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(SECTION) + "&tab=properties", 1440);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // The bar: the previews and validation are gone from it.
  const bar = page.locator(".shapes-actions");
  await bar.waitFor();
  assert.deepEqual(await bar.locator("button").allTextContents(), ["Undo", "Redo", "Save changes", "Review the changes", "Discard"]);
  // Two changes: a property's name and its facet.
  await page.getByTitle("All settings of " + EX + "maxSpeed").click();
  await page.locator("#shapes-f-p-name").fill("Max speed");
  await page.locator("#shapes-f-p-name").press("Tab");
  await page.locator("#shapes-f-p-facet").selectOption({ label: "Range" });
  assert.equal(await page.locator("#shapes-changes-count").textContent(), "2");
  await page.getByRole("button", { name: "Review the changes" }).click();
  assert.match(page.url(), /mode=changes/);
  const rows = page.locator(".shapes-changes-table tbody tr");
  assert.equal(await rows.count(), 2);
  const words = await rows.evaluateAll((rs) => rs.map((r) => [...r.children].map((c) => c.textContent)));
  assert.deepEqual(words, [
    ["Changed", "Section › maxSpeed", "Name", "maxSpeed", "Max speed"],
    ["Changed", "Section › maxSpeed", "Facet", "values", "range"],
  ]);
  // The previews per reader and validation are here.
  for (const name of [/^Map/, /^Describe page/, /^Search/, /^REST API/]) assert.equal(await page.getByRole("button", { name }).isDisabled(), false);
  // Export: the files a save writes.
  await page.getByRole("button", { name: "Export Turtle" }).click();
  await page.locator("#shapes-out pre").first().waitFor();
  assert.match(await page.locator("#shapes-out pre").first().textContent(), /Max speed/);
  // An item opens where it was changed.
  await rows.first().getByRole("button").click();
  await page.locator("#shapes-f-p-name").waitFor();
  assert.equal(await page.locator("#shapes-f-p-name").inputValue(), "Max speed");
  // Save from Changes: nothing pending after, and the summary says so.
  await page.locator("#shapes-mode-changes").click();
  await page.locator("#shapes-save").click();
  await page.getByText(/Saved as version/).waitFor();
  await page.getByText(/No unsaved changes/).waitFor();
  assert.equal(await page.locator("#shapes-changes-count").isHidden(), true);
  assert.equal(await page.getByRole("button", { name: "Discard the draft" }).isDisabled(), true);
});

test("a save refused on Changes opens the field it is about (#1228)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(SECTION) + "&tab=properties", 1440);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.getByTitle("All settings of " + EX + "maxSpeed").click();
  await page.getByLabel("Add a constraint to maxSpeed").selectOption("pattern");
  const field = page.locator("#shapes-c-p-" + (EX + "maxSpeed").replace(/[^A-Za-z0-9]+/g, "_") + "-pattern");
  await field.fill("([A-Z");
  await field.press("Tab");
  await page.locator("#shapes-mode-changes").click();
  await page.locator("#shapes-save").click();
  // Back on Browse, at the field, with the server's word next to it.
  await page.locator("#shapes-c-p-" + (EX + "maxSpeed").replace(/[^A-Za-z0-9]+/g, "_") + "-pattern-error").waitFor();
  assert.equal(await page.locator("#shapes-mode-browse").getAttribute("aria-pressed"), "true");
});
