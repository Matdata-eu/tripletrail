// The Datasets and Server pages with --auth-config (#1806), in Chromium: every caller sees the
// datasets they may read, with the figures they may see, and no dialog opens on a page load.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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

const dir = mkdtempSync(join(tmpdir(), "tt-datasets-keys-"));
let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const sg = "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .\n";
  writeFileSync(join(dir, "open.ttl"), sg + "<urn:p:open> a sg:Policy ; sg:agent sg:Anyone ; sg:readAllGraphs true .\n");
  writeFileSync(join(dir, "team.ttl"), sg + '<urn:p:team> a sg:Policy ; sg:group "team" ; sg:readAllGraphs true ; sg:writeAllGraphs true .\n');
  const key = (name, groups, more) => ({ sha256: createHash("sha256").update(name).digest("hex"), agent: "https://example.org/" + name, groups, ...more });
  writeFileSync(join(dir, "auth.json"), JSON.stringify({
    auth: { anonymous: true, apiKeys: [
      key("ops-key", ["tripletrail:admin"]), key("team-key", ["team"]), key("builder-key", ["builders"], { datasets: ["cycling*"] })] },
    datasets: { addresses: { policies: ["team.ttl"] }, "cycling*": { admins: ["builders"], policies: ["open.ttl"] } },
  }));
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--auth-config", join(dir, "auth.json")],
    { stdio: ["ignore", "pipe", "pipe"] });
  base = await new Promise((resolve, reject) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) resolve(m[1]);
    };
    server.stdout.on("data", look);
    server.stderr.on("data", look);
    server.on("exit", (code) => reject(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 200; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  for (const name of ["addresses", "cycling_v1"]) {
    const r = await fetch(base + "/$/datasets", { method: "POST", headers: { Authorization: "Bearer ops-key" }, body: new URLSearchParams({ dbName: name, dbType: "mem" }) });
    assert.equal(r.status, 200, await r.text());
  }
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  if (server) {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  }
  rmSync(dir, { recursive: true, force: true });
});

async function open(path, token) {
  const context = await browser.newContext();
  await context.addInitScript((t) => {
    localStorage.setItem("tripletrail-tour", "9999");
    if (t) localStorage.setItem("tripletrail-admin-token", t);
  }, token);
  await context.route((url) => !url.href.startsWith(base), (route) => route.abort());
  const page = await context.newPage();
  await page.goto(base + path);
  return page;
}
const names = async (page) => {
  await page.waitForSelector("#datasets-table tbody tr");
  return page.locator("#datasets-table .ds-name .link-btn").allTextContents();
};
const quiet = async (page) => {
  await page.waitForLoadState("networkidle");
  assert.equal(await page.locator("dialog[open]").count(), 0, "no dialog on a page load");
  assert.equal(await page.locator(".toast.bad").count(), 0, "no error on a page load");
};

test("every caller sees the datasets they may read", async () => {
  for (const [token, expected] of [[null, ["cycling_v1"]], ["team-key", ["addresses", "cycling_v1"]], ["builder-key", ["cycling_v1"]], ["ops-key", ["addresses", "cycling_v1", "ds"]]]) {
    const page = await open("/$/ui/", token);
    assert.deepEqual(await names(page), expected, String(token));
    await quiet(page);
    const tiles = await page.locator("#overview dt").allTextContents();
    assert.equal(tiles.includes("Uptime"), token === "ops-key", String(token));
    await page.context().close();
  }
});

test("the admin of some datasets opens the dialog of its own", async () => {
  const page = await open("/$/ui/", "builder-key");
  await names(page);
  await page.locator("#datasets-table .link-btn").click();
  await page.waitForSelector("#ds-dialog[open] #ds-kv dd");
  assert.match(await page.locator("#ds-title").textContent(), /cycling_v1/);
  assert.match(await page.locator("#ds-stats").textContent(), /Triples0/);
  await page.waitForLoadState("networkidle");
  // With its limits (#2102).
  assert.doesNotMatch(await page.locator("#ds-dialog").textContent(), /could not be read/);
  assert.equal(await page.locator("#token-dialog[open]").count(), 0);
  await page.context().close();
});

test("a change without a key asks for an API key, and the page then shows what it may read", async () => {
  const page = await open("/$/ui/", null);
  await names(page);
  await page.locator("#new-btn").click();
  await page.locator("#new-dialog input[name=name]").fill("mine");
  assert.equal(await page.locator("#token-dialog[open]").count(), 0);
  await page.locator("#new-submit").click();
  await page.waitForSelector("#token-dialog[open]");
  assert.equal(await page.locator("#token-title").textContent(), "API key");
  assert.match(await page.locator("#token-why").textContent(), /^That needs an API key\./);
  await page.locator("#token-form input[name=token]").fill("team-key");
  await page.locator("#token-form button[type=submit]").click();
  await page.waitForFunction(() => document.querySelectorAll("#datasets-table tbody tr").length === 2);
  await page.context().close();
});

test("the Server and Tasks pages open without a dialog, and the Server page says what it needs", async () => {
  for (const token of [null, "team-key", "builder-key"]) {
    const page = await open("/$/ui/server", token);
    await page.waitForSelector("#server-refused:not([hidden])");
    assert.match(await page.locator("#server-refused").textContent(), /API key of the group tripletrail:admin or tripletrail:monitor/);
    assert.equal(await page.locator("#server-body").isVisible(), false);
    await quiet(page);
    await page.goto(base + "/$/ui/tasks");
    await quiet(page);
    await page.context().close();
  }
  const page = await open("/$/ui/server", "ops-key");
  await page.waitForSelector("#server-datasets tbody tr");
  assert.equal(await page.locator("#server-refused").isVisible(), false);
  await page.context().close();
});
