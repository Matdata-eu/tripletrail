// The README's quick start, word for word (QA journey 1): its stations file and its query are
// read from README.md, so the test fails when the README drifts from what the server does.
// The server starts as the README says (`serve --load stations.ttl`); the web UI opens on `/`,
// the Query page runs the README's query and the Map page draws the stations. In Chromium.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

// require() also finds a Playwright installed globally (NODE_PATH), which import does not.
const { chromium } = createRequire(import.meta.url)("playwright");

const here = dirname(fileURLToPath(import.meta.url));
const workspace = join(here, "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");

/** The README's "Quick start" section: its first block of each language. */
function quickStart() {
  const readme = readFileSync(join(workspace, "README.md"), "utf8");
  const start = readme.indexOf("\n## Quick start\n");
  assert.ok(start >= 0, "README.md has a Quick start section");
  const end = readme.indexOf("\n## ", start + 1);
  const section = readme.slice(start, end < 0 ? undefined : end);
  const block = (lang) => {
    const m = section.match(new RegExp("```" + lang + "\\n([\\s\\S]*?)```"));
    assert.ok(m, `a ${lang} block in the Quick start`);
    return m[1];
  };
  return { turtle: block("turtle"), sparql: block("sparql"), sh: section };
}

let server;
let base;
let dir;
let browser;
const readme = quickStart();

async function start(file) {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", file], {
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
  // The README starts the server with `--load stations.ttl`; this test does the same.
  assert.match(readme.sh, /tripletrail serve --load stations\.ttl/);
  dir = mkdtempSync(join(tmpdir(), "tt-quick-start-"));
  const stations = join(dir, "stations.ttl");
  writeFileSync(stations, readme.turtle);
  ({ child: server, address: base } = await start(stations));
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  // Wait for the server to exit before removing its store, which it may still be writing (#1303).
  if (server) {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  }
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page reaching only the test's server; errors thrown on it fail the test. */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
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

/** Closes the first-visit tour of the server or of the query editor, when one shows. */
async function skipTour(page) {
  const skip = page.getByRole("button", { name: /^Skip/ });
  await page.waitForTimeout(300);
  if (await skip.count()) await skip.first().click();
}

test("the README's query answers the three stations by distance, over HTTP", async () => {
  const r = await fetch(base + "/ds/query", {
    method: "POST",
    headers: { Accept: "text/csv", "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ query: readme.sparql }),
  });
  assert.equal(r.status, 200);
  const rows = (await r.text()).trim().split(/\r?\n/);
  assert.equal(rows[0], "name,km");
  assert.deepEqual(rows.slice(1).map((row) => row.split(",")[0]), ["Brussels Central", "Leuven", "Antwerp Central"]);
});

test("a new user opens the web UI, runs the README's query and sees the stations on the map", async (t) => {
  const page = await open(t);
  // `/` opens the web UI.
  await page.goto(base + "/");
  await page.waitForURL(/\/\$\/ui\//);
  await skipTour(page);

  // Query: the README's query, run with the Run button, gives the three stations, nearest first.
  // Nothing opens over the editor first (#899): Run is clicked as the page shows it.
  await page.goto(base + "/$/ui/query/ds?query=" + encodeURIComponent(readme.sparql));
  await page.locator(".yasgui-runButton").waitFor();
  // MatGUI opened its own tour 300 ms after it started; give it more than that.
  await page.waitForTimeout(1000);
  assert.equal(await page.locator("[role=dialog]:visible, dialog[open]").count(), 0, "a dialog over the query editor");
  await page.click(".yasgui-runButton", { timeout: 5000 });
  const first = await page.waitForFunction(() => {
    const rows = document.querySelectorAll(".yasr .tabulator-row");
    return rows.length === 3 && [...rows].map((r) => r.innerText).join("\n");
  });
  const text = await first.jsonValue();
  assert.ok(text.indexOf("Brussels Central") < text.indexOf("Leuven"), text);
  assert.ok(text.indexOf("Leuven") < text.indexOf("Antwerp Central"), text);

  // Map: one layer, Station, with its three stations.
  await page.goto(base + "/$/ui/map/ds");
  await skipTour(page);
  const entry = page.locator('#map-layers .map-entry[data-id="Station"]');
  await entry.locator(".map-count:not(.map-counting)").waitFor();
  assert.equal((await entry.locator(".map-count").innerText()).trim(), "3");
});

test("with one layer, the Layers panel holds the layer and its count, no stray text (#656)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/map/ds");
  await skipTour(page);
  await page.locator('#map-layers .map-entry[data-id="Station"]').waitFor();
  await page.locator('#map-layers .map-entry[data-id="Station"] .map-count:not(.map-counting)').waitFor();
  const text = await page.locator("#map-layers").innerText();
  assert.doesNotMatch(text, /\bnull\b/);
  assert.match(text, /Station\s+3/);
  // One layer has nothing to show or hide all of.
  assert.equal(await page.locator("#map-layers .map-all").count(), 0);
});
