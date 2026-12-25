// The Server page (#1223), in Chromium: figures the server already keeps, each with a unit and
// a one-line explanation, a row per dataset, and a refresh without reloading the page.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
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

const dir = mkdtempSync(join(tmpdir(), "tt-server-page-"));
let server;
let browser;
let base;

async function start(args) {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, ...args], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  const address = await new Promise((resolve, reject) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) resolve(m[1]);
    };
    child.stdout.on("data", look);
    child.stderr.on("data", look);
    child.on("exit", (code) => reject(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 200; i++) {
    const r = await fetch(address + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  return { child, address };
}

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  ({ child: server, address: base } = await start(["--location", dir, "--memory-limit", "512M"]));
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1300, height: 1000 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

const tile = (page, label) => page.locator("#server-stats > div").filter({ has: page.locator("dt", { hasText: label }) });

test("the Server page shows memory, disk, requests and a row per dataset, each explained", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/server");
  await page.locator("#server-updated").filter({ hasText: "Updated" }).waitFor();

  await assert.doesNotReject(tile(page, "Memory in use").locator("dd strong").filter({ hasText: /\d+(\.\d)? (KiB|MiB|GiB)/ }).waitFor());
  assert.match(await tile(page, "Memory in use").locator("dd").first().innerText(), /of 512 MiB/);
  assert.match(await tile(page, "Free disk").locator("strong").innerText(), /\d+(\.\d)? (MiB|GiB|TiB)/);
  assert.equal(await tile(page, "Requests / min").locator("strong").innerText(), "measuring…");
  // Every figure has its one-line explanation.
  const tiles = await page.locator("#server-stats > div").count();
  assert.ok(tiles >= 8, `${tiles} figures`);
  assert.equal(await page.locator("#server-stats .stat-hint").count(), tiles);

  // Without tokens or --auth-config, the page warns that anyone can change datasets.
  assert.match(await page.locator("#server-kv").innerText(), /open: anyone who reaches the server can change datasets/);

  const row = page.locator("#server-datasets tbody tr").filter({ hasText: "ds" });
  const cells = row.locator("td");
  assert.equal(await cells.nth(1).innerText(), "158");
  assert.match(await cells.nth(2).innerText(), /\d+(\.\d)? (KiB|MiB)/);
  assert.equal(await cells.nth(6).innerText(), "ready");
  assert.equal(await cells.nth(8).innerText(), "none");

  // A few queries, two of them the same (a cache hit), then Refresh: no reload.
  const ask = "ASK { ?s ?p ?o }";
  for (let i = 0; i < 3; i++) {
    const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(ask), { headers: { Accept: "application/sparql-results+json" } });
    assert.equal(r.status, 200);
  }
  await page.evaluate(() => { window.notReloaded = true; });
  await page.locator("#server-refresh").click();
  await page.waitForFunction(() => document.querySelector("#server-datasets tbody tr td:nth-child(5)")?.textContent !== "–");
  assert.ok(await page.evaluate(() => window.notReloaded), "the page was reloaded");
  assert.match(await cells.nth(4).innerText(), /^\d/);
  assert.notEqual(await tile(page, "Requests / min").locator("strong").innerText(), "measuring…");
  assert.match(await cells.nth(5).innerText(), /^\d+ %$/);

  // The page refreshes by itself every 10 seconds.
  const before = await page.locator("#server-updated").innerText();
  await page.waitForFunction((b) => document.querySelector("#server-updated").textContent !== b, before, { timeout: 15000 });
});
