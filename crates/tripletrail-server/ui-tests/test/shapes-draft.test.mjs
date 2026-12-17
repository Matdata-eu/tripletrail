// The Shapes pages' draft (#1224): an edit goes into the dataset's draft, which stays when
// another shape is picked and when the page is reloaded (the reload asks first); the bar
// switches between the draft and the saved version, and Discard empties the draft.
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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-draft-"));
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

test("the draft survives a reload, shows next to the saved version, and is discarded", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const before = (await (await fetch(base + "/$/datasets/ds/shapes/outline")).json()).shapes.find((x) => x.iri === STATION);
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(STATION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const dialogs = [];
  page.on("dialog", (d) => { dialogs.push(d.type()); d.accept(); });
  const name = page.getByLabel("name of the node shape");
  const save = page.locator("#shapes-save");
  const count = page.locator("#shapes-showing-count");
  await name.waitFor();
  assert.equal(await count.textContent(), "no unsaved changes");
  assert.equal(await page.locator("#shapes-show-saved").isDisabled(), true);

  await name.fill("Railway station");
  await name.press("Tab");
  assert.equal(await count.textContent(), "1 unsaved change");
  assert.equal(await save.textContent(), "Save 1 change");

  // Another shape and back: the draft is the dataset's, not the shape's.
  await page.locator(".shapes-item:not(.active)").first().click();
  assert.equal(await count.textContent(), "1 unsaved change");
  const station = before.label || before.name || "Station";
  await page.locator(".shapes-item", { has: page.locator(".shapes-item-title", { hasText: new RegExp("^" + station + "$") }) }).click();
  assert.equal(await name.inputValue(), "Railway station");

  // A reload asks first, and the draft is still there after it.
  await page.reload();
  assert.deepEqual(dialogs, ["beforeunload"]);
  await name.waitFor();
  assert.equal(await name.inputValue(), "Railway station");
  assert.equal(await save.textContent(), "Save 1 change");
  assert.match(await page.locator("#shapes-showing").textContent(), /Showing: draft/);

  // The saved version: the name as saved, nothing to change, and the draft kept.
  await page.locator("#shapes-show-saved").click();
  assert.match(await page.locator("#shapes-showing").textContent(), /Showing: saved version/);
  assert.equal(await name.inputValue(), before.name ?? "");
  assert.equal(await name.isDisabled(), true);
  assert.equal(await page.locator("#shapes-save").count(), 0);
  assert.equal(await count.textContent(), "1 unsaved change");
  await page.locator("#shapes-show-draft").click();
  assert.equal(await name.inputValue(), "Railway station");
  assert.equal(await name.isDisabled(), false);

  // Discard empties the draft, here and in the browser: the next reload asks nothing.
  await page.locator("#shapes-discard").click();
  assert.equal(await count.textContent(), "no unsaved changes");
  await page.reload();
  await name.waitFor();
  assert.deepEqual(dialogs, ["beforeunload"]);
  assert.equal(await name.inputValue(), before.name ?? "");
  assert.equal(await page.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith("tripletrail-shapes-draft:")).length), 0);
});
