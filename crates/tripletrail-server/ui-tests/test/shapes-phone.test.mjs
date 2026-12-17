// The Shapes page on a phone and on a long page (#1188): the page is never wider than the
// window (wide tables scroll in their own box), the bar with Save stays at the foot of the
// window while there are unsaved changes, and Discard is off with nothing to discard.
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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-phone-"));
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

for (const width of [390, 1440]) {
  test(`at ${width} px the page fits the window and Save stays in reach (#1188)`, async (t) => {
    const base = await serve();
    const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(SECTION) + "&tab=properties", width);
    t.after(async () => {
      await context.close();
      assert.deepEqual(errors, [], "errors on the page");
    });
    const wide = () => page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
    await page.locator(".shapes-table").waitFor();
    assert.equal(await wide(), 0, "the page scrolls sideways");
    // Nothing to discard yet.
    assert.equal(await page.locator("#shapes-discard").isDisabled(), true);
    // A property's settings opened in the inspector (#1226), and its name changed.
    await page.getByTitle("All settings of " + EX + "maxSpeed").click();
    assert.equal(await wide(), 0, "the page scrolls sideways with a property's settings open");
    const name = page.locator(".shapes-inspector input[type=text]").first();
    await name.fill("Speed limit");
    await name.press("Tab");
    // Save, in the window without scrolling the page, and Discard enabled.
    const save = page.locator("#shapes-save");
    await page.evaluate(() => window.scrollTo(0, 0));
    await name.scrollIntoViewIfNeeded();
    const box = await save.boundingBox();
    const view = page.viewportSize();
    assert.ok(box && box.y >= 0 && box.y + box.height <= view.height, `Save at ${box && box.y} in a window ${view.height} high`);
    assert.equal(await page.locator("#shapes-discard").isDisabled(), false);
    await save.click();
    await page.getByText(/Saved as version/).waitFor();
    // Saved: nothing pending, the bar back in its place.
    assert.equal(await page.locator(".shapes-actions[data-pending]").count(), 0);
    assert.equal(await page.locator("#shapes-discard").isDisabled(), true);
  });
}
