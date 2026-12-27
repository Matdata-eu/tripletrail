// An address that names no dataset of the server (#2425): the pages of a dataset say so and open
// no other one, so an import or an edit doesn't go into the wrong dataset. `TRIPLETRAIL_BIN` names
// the `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const { chromium } = createRequire(import.meta.url)("playwright");

const here = dirname(fileURLToPath(import.meta.url));
const workspace = join(here, "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");

let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0"], { stdio: ["ignore", "pipe", "pipe"] });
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
  for (const name of ["net", "roads"]) {
    const made = await fetch(base + "/$/datasets", { method: "POST", body: new URLSearchParams({ dbName: name, dbType: "mem" }) });
    assert.equal(made.status, 200, name);
  }
  const put = await fetch(base + "/roads/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" },
    body: 'INSERT DATA { <https://example.org/a> a <https://example.org/Road> ; <http://www.w3.org/2000/01/rdf-schema#label> "A" }' });
  assert.ok(put.ok, "roads: " + put.status);
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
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

for (const at of ["import", "records", "search", "map", "query", "explore", "api", "graphql"]) {
  test(`${at} names a dataset that is not there, and opens no other one`, async (t) => {
    const page = await open(t);
    await page.goto(`${base}/$/ui/${at}/roads_2025`);
    const missing = page.locator("#page-unknown-dataset");
    await missing.getByRole("heading", { name: "No dataset roads_2025" }).waitFor();
    assert.equal(await page.locator("#page-" + at).isVisible(), false);
    assert.equal(new URL(page.url()).pathname, `/$/ui/${at}/roads_2025`);
    // One of those there are.
    await missing.getByLabel("Dataset").selectOption("roads");
    await page.locator("#page-" + at).waitFor();
    assert.equal(new URL(page.url()).pathname, `/$/ui/${at}/roads`);
    assert.equal(await missing.isVisible(), false);
  });
}

test("no file and no edit goes into a dataset that was not chosen", async (t) => {
  const page = await open(t);
  const written = [];
  page.on("request", (r) => { if (r.method() !== "GET") written.push(r.method() + " " + r.url()); });
  // Also after a page was open on another dataset.
  await page.goto(base + "/$/ui/import/net");
  await page.locator("#imp-file").waitFor({ state: "attached" });
  await page.goto(base + "/$/ui/import/roads_2025");
  await page.getByRole("heading", { name: "No dataset roads_2025" }).waitFor();
  assert.equal(await page.locator("#imp-file:visible").count(), 0);
  await page.goto(base + "/$/ui/records/roads_2025");
  await page.getByRole("heading", { name: "No dataset roads_2025" }).waitFor();
  assert.equal(await page.locator("#records-grid:visible").count(), 0);
  assert.deepEqual(written, []);
});

test("an address without a dataset opens the first one", async (t) => {
  const page = await open(t);
  const [first] = (await (await fetch(base + "/$/datasets")).json()).datasets.map((d) => d.name);
  await page.goto(base + "/$/ui/import");
  await page.locator("#page-import .imp-drop").waitFor();
  assert.equal(new URL(page.url()).pathname, "/$/ui/import/" + first);
});
