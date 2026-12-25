// A dataset name pattern on the Access page (#1535), in Chromium: the pattern `net*` is a row
// of its own with how many attached datasets it covers, and a dataset it covers names it as
// where its policies come from. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const here = dirname(fileURLToPath(import.meta.url));
const workspace = join(here, "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");
const network = join(workspace, "docs", "guide", "data", "network.ttl");

const dir = mkdtempSync(join(tmpdir(), "tt-access-patterns-"));
const ADMIN = { Authorization: "Bearer admin-secret" };
let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  writeFileSync(join(dir, "net.ttl"), `@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
<https://example.org/policies/NetReaders> a sg:Policy ; sg:group "net-readers" ; sg:readAllGraphs true .
`);
  writeFileSync(join(dir, "auth.json"), JSON.stringify({
    auth: { anonymous: true, apiKeys: [{ sha256: "16175223c8ddce5ace0493c948569c211b03c4c6bb3d3e484434999448cffe01", agent: "https://example.org/people/admin", groups: ["tripletrail:admin"] }] },
    datasets: { "net*": { policies: ["net.ttl"], admins: ["net-builders"] } },
  }));
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--auth-config", join(dir, "auth.json")], { stdio: ["ignore", "pipe", "pipe"] });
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
  for (const name of ["net-1", "net-2"]) {
    const r = await fetch(`${base}/$/datasets?name=${name}&dbType=mem`, { method: "POST", headers: ADMIN });
    assert.ok(r.ok, `creating ${name}: ${r.status}`);
  }
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

test("a name pattern is a row of its own, and the datasets it covers name it", async (t) => {
  const context = await browser.newContext({ viewport: { width: 1300, height: 1000 } });
  await context.addInitScript(() => {
    localStorage.setItem("tripletrail-tour", "9999");
    localStorage.setItem("tripletrail-admin-token", "admin-secret");
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.goto(base + "/$/ui/access");
  const pattern = page.getByRole("row").filter({ has: page.getByRole("link", { name: "net*", exact: true }) });
  await pattern.waitFor();
  assert.match(await pattern.textContent(), /\(2 datasets\)/);
  assert.match(await pattern.textContent(), /net\.ttl/);
  const covered = page.getByRole("row").filter({ has: page.getByRole("link", { name: "net-1", exact: true }) });
  assert.match(await covered.textContent(), /policies of net\*/);
});

test("the Access page says which key is one's own, and keeps the last admin key", async (t) => {
  const context = await browser.newContext({ viewport: { width: 1300, height: 1000 } });
  t.after(() => context.close());
  await context.addInitScript(() => {
    localStorage.setItem("tripletrail-tour", "9999");
    localStorage.setItem("tripletrail-admin-token", "admin-secret");
  });
  const page = await context.newPage();
  const said = [];
  page.on("dialog", async (d) => { said.push(d.message()); await d.accept(); });
  await page.goto(base + "/$/ui/access");
  const refused = page.waitForResponse((r) => r.request().method() === "DELETE");
  await page.getByRole("button", { name: /^Revoke key/ }).click();
  assert.equal((await refused).status(), 409);
  for (let i = 0; i < 100 && said.length < 2; i++) await page.waitForTimeout(20);
  assert.match(said[0], /This is the key you are signed in with/);
  assert.match(said[1], /^Not revoked: .*last way in/);
});
