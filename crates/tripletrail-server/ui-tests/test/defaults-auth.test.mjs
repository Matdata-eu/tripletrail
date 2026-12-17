// The default dataset and map views with authentication: the server names only datasets the
// caller may list, and the web UI asks for them again with its token, since a page load carries
// none. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` of the
// workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync, rmSync } from "node:fs";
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

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "tripletrail-ui-defaults-auth-"));
  // Anyone reads ds; only those signed in read rail, which is the default and has a map view.
  writeFileSync(join(dir, "open.ttl"), "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .\n<urn:p:open> a sg:Policy ; sg:agent sg:Anyone ; sg:readAllGraphs true .\n");
  writeFileSync(join(dir, "signed.ttl"), "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .\n<urn:p:signed> a sg:Policy ; sg:agent sg:AuthenticatedAgent ; sg:readAllGraphs true .\n");
  writeFileSync(join(dir, "auth.json"), JSON.stringify({
    // The key "admin-secret".
    auth: { anonymous: true, apiKeys: [{ sha256: "16175223c8ddce5ace0493c948569c211b03c4c6bb3d3e484434999448cffe01", agent: "https://example.org/people/admin", groups: ["tripletrail:admin"] }] },
    datasets: { ds: { policies: ["open.ttl"] }, rail: { policies: ["signed.ttl"] } },
  }));
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--auth-config", join(dir, "auth.json"),
    "--ui-home", "map", "--default-dataset", "rail", "--map-view", "rail=7/50.8/4.4"],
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
  const made = await fetch(base + "/$/datasets", {
    method: "POST", headers: { Authorization: "Bearer admin-secret" },
    body: new URLSearchParams({ dbName: "rail", dbType: "mem" }),
  });
  assert.equal(made.status, 200);
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  if (server) {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  }
  if (dir) rmSync(dir, { recursive: true, force: true });
});

async function open(token) {
  const context = await browser.newContext();
  await context.addInitScript((t) => {
    localStorage.setItem("tripletrail-tour", "9999");
    if (t) localStorage.setItem("tripletrail-admin-token", t);
  }, token);
  await context.route((url) => !url.href.startsWith(base), (route) => route.abort());
  const page = await context.newPage();
  await page.goto(base + "/");
  await page.waitForURL(/\/\$\/ui\/map/);
  return { context, page };
}

test("anonymous, the pages name no dataset the caller may not list", async () => {
  const { context, page } = await open(null);
  await page.waitForFunction(() => document.querySelector("#map-ds") && document.querySelector("#map-ds").value);
  assert.equal(await page.locator("#map-ds").inputValue(), "ds");
  assert.equal(await page.locator("html").getAttribute("data-default-dataset"), "");
  assert.equal(await page.locator("html").getAttribute("data-map-views"), "{}");
  await context.close();
});

test("with a token, the default dataset and its map view come back from the config", async () => {
  const { context, page } = await open("admin-secret");
  await page.waitForFunction(() => /^#7\/50\.8\/4\.4/.test(location.hash), null, { timeout: 15000 });
  assert.equal(await page.locator("#map-ds").inputValue(), "rail");
  assert.equal(await page.locator("html").getAttribute("data-default-dataset"), "rail");
  await page.locator('.tabs a[data-page="query"]').click();
  await page.waitForFunction(() => document.querySelector("#query-ds") && document.querySelector("#query-ds").value === "rail");
  await context.close();
});
