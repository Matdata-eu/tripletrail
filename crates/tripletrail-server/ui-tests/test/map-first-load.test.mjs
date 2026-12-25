// The Map page shows the layers of the first load into a dataset that was empty when the server
// started, without a reload (#2023). `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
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

const folder = mkdtempSync(join(tmpdir(), "tripletrail-first-load-"));

let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", folder, "--dataset", "ds"], { stdio: ["ignore", "pipe", "pipe"] });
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
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  if (server) {
    const gone = new Promise((r) => server.once("exit", r));
    server.kill();
    await gone;
  }
  rmSync(folder, { recursive: true, force: true });
});

/** A page reaching only the test's server (no base map tiles), without the tour; errors on it fail the test. */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route((url) => !url.href.startsWith(base), (route) => route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

test("the first load into an empty dataset is on the map at once", async (t) => {
  // The lists the server made while there was nothing.
  const collections = async () => (await (await fetch(base + "/ds/ogc/collections?f=json")).json()).collections.length;
  assert.equal(await collections(), 0);
  assert.ok((await fetch(base + "/ds/tiles/facets")).status < 500);
  const loaded = await fetch(base + "/ds/data?default", { method: "PUT", headers: { "Content-Type": "text/turtle" }, body: readFileSync(network) });
  assert.ok(loaded.ok, "ds: " + loaded.status + " " + (await loaded.text()));
  const page = await open(t);
  await page.goto(base + "/$/ui/map/ds");
  await page.locator("#map-layers .map-entry").first().waitFor();
  assert.equal(await page.getByText("Nothing with a geometry in this dataset").count(), 0);
  assert.ok((await collections()) > 0);
});
