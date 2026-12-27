// The dataset dialog (#1211): a header with the name, mode, title and description, one "Open in"
// row with the tools and the SPARQL endpoint to copy, and a section menu by task (Overview,
// Connect, Add data, Limits, Maintenance; an alias has Swap target and Remove alias), the
// section in the link.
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
  const dir = mkdtempSync(join(tmpdir(), "ui-dataset-dialog-"));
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


test("the dialog groups a dataset by task, the section in the link (#1211)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/datasets/ds", 1280);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const dialog = page.locator("#ds-dialog");
  await dialog.locator("#ds-stats dt").first().waitFor();
  assert.match(await page.locator("#ds-title").innerText(), /ds\s*read-write/);
  // Open in: the tools, then the endpoint.
  const tools = page.getByRole("group", { name: "Open in" });
  assert.deepEqual(await tools.getByRole("button").allInnerTexts(), ["Query", "Map", "Search", "Records", "Explore", "API", "GraphQL", "Shapes"]);
  assert.equal(await page.locator(".ds-copy-endpoint").getAttribute("title"), base + "/ds/sparql");
  // The sections, one at a time; Overview first.
  const nav = page.getByRole("navigation", { name: "Dataset sections" });
  assert.deepEqual(await nav.getByRole("button").allInnerTexts(), ["Overview", "Connect", "Add data", "Write checks", "Limits", "Maintenance"]);
  assert.equal(await nav.getByRole("button", { name: "Overview" }).getAttribute("aria-current"), "page");
  assert.deepEqual(await dialog.locator(".ds-group h4").allInnerTexts(), ["STORAGE", "FEATURES"], "the overview's groups");
  assert.equal(await page.locator("#ds-upload").isVisible(), false);
  // Connect: every endpoint, each with a copy button.
  await nav.getByRole("button", { name: "Connect" }).click();
  assert.match(page.url(), /\/datasets\/ds\?section=connect$/);
  const endpoints = page.locator("#ds-connect li");
  assert.equal(await endpoints.count(), 8);
  assert.match(await endpoints.filter({ hasText: "OGC API Features" }).innerText(), /\/ds\/ogc[\s\S]*QGIS/);
  assert.equal(await endpoints.locator(".copy-btn").count(), 8);
  assert.equal(await page.locator("#ds-stats").isVisible(), false);
  // Maintenance: back up, snapshot and detach, each said in a line.
  await nav.getByRole("button", { name: "Maintenance" }).click();
  assert.deepEqual(await page.locator("#ds-actions .ds-task h4").allInnerTexts(), ["Back up", "Snapshot", "Detach"]);
  // Add data, from the link too.
  await page.goto(base + "/$/ui/datasets/ds?section=add");
  await page.locator("#ds-upload").waitFor();
  assert.equal(await nav.getByRole("button", { name: "Add data" }).getAttribute("aria-current"), "page");
  // Open in goes to the tool, with the dataset.
  await tools.getByRole("button", { name: "Records" }).click();
  await page.waitForURL(/\/\$\/ui\/records\/ds/);
  assert.equal(await dialog.isVisible(), false);
});

test("an alias has Overview, Connect, Swap target and Remove alias (#1211)", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets?name=live&alias-of=ds", { method: "POST" })).status, 200);
  const { context, page, errors } = await open(base, "/$/ui/datasets/live?section=add", 390);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const nav = page.getByRole("navigation", { name: "Dataset sections" });
  await nav.getByRole("button").first().waitFor();
  assert.deepEqual(await nav.getByRole("button").allInnerTexts(), ["Overview", "Connect", "Swap target", "Remove alias"]);
  // An alias has no Add data: the link's section falls back to the overview.
  assert.equal(await nav.getByRole("button", { name: "Overview" }).getAttribute("aria-current"), "page");
  assert.match(await page.locator("#ds-title").innerText(), /alias → ds/);
  await nav.getByRole("button", { name: "Swap target" }).click();
  assert.equal(await page.locator("#swap-to").isVisible(), true);
  await nav.getByRole("button", { name: "Remove alias" }).click();
  assert.match(await page.locator("#ds-actions").innerText(), /Requests to \/live will answer 404/);
  // On a phone the dialog fits the window.
  assert.equal(await page.evaluate(() => document.querySelector("#ds-dialog").scrollWidth <= innerWidth), true);
});
