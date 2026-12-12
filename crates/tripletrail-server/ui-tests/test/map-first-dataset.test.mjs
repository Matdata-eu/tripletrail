// The Map page opens on a dataset with something to map (#1115): with no dataset in the address
// and no --default-dataset, it skips the datasets without layers; on a dataset without layers it
// names those that have them. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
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
  // Two datasets without geometry before the one with: the first in the list has none.
  for (const name of ["atlas", "knowledge", "rail"]) {
    const made = await fetch(base + "/$/datasets", { method: "POST", body: new URLSearchParams({ dbName: name, dbType: "mem" }) });
    assert.equal(made.status, 200, name);
  }
  const plain = await fetch(base + "/atlas/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" },
    body: 'INSERT DATA { <https://example.org/a> a <https://example.org/Thing> ; <http://www.w3.org/2000/01/rdf-schema#label> "A" }' });
  assert.ok(plain.ok, "atlas: " + plain.status);
  const loaded = await fetch(base + "/rail/data?default", { method: "POST", headers: { "Content-Type": "text/turtle" }, body: readFileSync(network) });
  assert.ok(loaded.ok, "rail: " + loaded.status + " " + (await loaded.text()));
  const names = (await (await fetch(base + "/$/datasets")).json()).datasets.map((d) => d.name);
  assert.equal(names[0], "atlas", "the first dataset has nothing to map: " + names);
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

test("the Map opens on the first dataset that has layers", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/map");
  await page.locator("#map-layers .map-entry").first().waitFor();
  assert.equal(await page.locator("#map-ds").inputValue(), "rail");
});

test("a dataset without layers links to those that have them", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/map/atlas");
  await page.getByText("Nothing with a geometry in this dataset").waitFor();
  const elsewhere = page.locator(".map-elsewhere");
  await elsewhere.waitFor();
  assert.equal(await elsewhere.textContent(), "This dataset has layers: rail.");
  await elsewhere.getByRole("link", { name: "rail" }).click();
  await page.waitForURL(/\/\$\/ui\/map\/rail/);
  await page.locator("#map-layers .map-entry").first().waitFor();
  assert.equal(await page.locator("#map-ds").inputValue(), "rail");
});
