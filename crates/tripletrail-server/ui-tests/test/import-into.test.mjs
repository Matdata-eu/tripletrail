// Where the Import page adds a file (#2209): the whole dataset, whose records the pages show, or a
// graph of its own, whose records the pages say they do not.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` of the workspace
// by default).

import { test, before, after } from "node:test";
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

let browser;

async function start(args, env = {}) {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--dataset", "ds", ...args], {
    stdio: ["ignore", "pipe", "pipe"],
    env: { ...process.env, ...env },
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
  browser = await chromium.launch();
});

after(() => browser?.close());

const CSV = "id,name,lat,lon\nS1,Gent,51.03,3.71\nS2,Brugge,51.19,3.21\n";

/** A server of its own with `args`, and a page on it. */
async function open(t, args = []) {
  const workspaces = mkdtempSync(join(tmpdir(), "tripletrail-import-into-"));
  const { child, address: base } = await start(["--workspace-dir", workspaces, ...args]);
  // A killed server leaves its workspaces, so they are in a folder that goes with the test.
  t.after(async () => {
    await new Promise((done) => child.once("exit", done).kill());
    rmSync(workspaces, { recursive: true, force: true });
  });
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  t.after(() => context.close());
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  t.after(() => assert.deepEqual(errors, []));
  return { page, base };
}

async function send(page, base, name = "stops.csv", csv = CSV) {
  await page.goto(base + "/$/ui/import/ds");
  await page.setInputFiles("#imp-file", { name, mimeType: "text/csv", buffer: Buffer.from(csv) });
  await page.locator("#imp-into").waitFor();
}

test("a file goes into the whole dataset as offered, and the pages show its records", async (t) => {
  const { page, base } = await open(t);
  await send(page, base);
  assert.equal(await page.inputValue("#imp-into"), "default");
  assert.equal(await page.locator("#imp-graph").isVisible(), false);
  assert.equal(await page.textContent("#imp-run"), "Add to the dataset");
  await page.click("#imp-run");
  await page.locator("#imp-out h2", { hasText: "Added to the dataset" }).waitFor();
  await page.click("#imp-out a:text-is('records')");
  await page.locator(".tabulator-row").nth(1).waitFor();
  assert.equal(await page.locator(".records-none").count(), 0);
  await page.goto(base + "/$/ui/search/ds");
  await page.getByText("2 of 2 Stops").waitFor();
  // The next file is offered the same.
  await send(page, base, "more.csv");
  assert.equal(await page.inputValue("#imp-into"), "default");
});

test("records only in a graph of their own: the pages say where they are", async (t) => {
  const { page, base } = await open(t);
  await send(page, base);
  await page.selectOption("#imp-into", "graph");
  assert.equal(await page.inputValue("#imp-graph"), "urn:import:stops");
  assert.match(await page.textContent("#imp-into-note"), /show the default graph, so its records are not there/);
  await page.click("#imp-run");
  await page.locator("#imp-out h2", { hasText: "Added to urn:import:stops" }).waitFor();

  const why = /The records of Stops are in the named graph urn:import:stops, .*ADD <urn:import:stops> TO DEFAULT.*--union-default-graph ds\./;
  for (const [path, at] of [["records", ".records-none"], ["search", ".sb-none"], ["explore", ".ex-home [role=status]"], ["map", ".map-in-graphs"]]) {
    await page.goto(base + "/$/ui/" + path + "/ds");
    const said = page.locator(at, { hasText: "named graph" });
    await said.waitFor({ timeout: 15000 });
    assert.match(await said.textContent(), why, path);
  }
  // The map has stopped looking for them.
  await page.getByText("no features to show").waitFor();
  assert.equal(await page.getByText("finding where the data is").count(), 0);

  // The dataset has a named graph now, so the next file is offered one of its own.
  await send(page, base, "more.csv");
  assert.equal(await page.inputValue("#imp-into"), "graph");

  // What the message says to do.
  const update = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body: "ADD <urn:import:stops> TO DEFAULT" });
  assert.ok(update.ok, String(update.status));
  await page.goto(base + "/$/ui/records/ds");
  await page.locator(".tabulator-row").nth(1).waitFor();
});

test("a server that reads all graphs as one offers a graph of its own", async (t) => {
  const { page, base } = await open(t, ["--union-default-graph", "ds"]);
  await send(page, base);
  assert.equal(await page.inputValue("#imp-into"), "graph");
  assert.equal(await page.textContent("#imp-into-note"), "A graph of its own can be replaced or removed later.");
  await page.click("#imp-run");
  await page.locator("#imp-out h2", { hasText: "Added to urn:import:stops" }).waitFor();
  await page.goto(base + "/$/ui/records/ds");
  await page.locator(".tabulator-row").nth(1).waitFor();
});

test("the lift step of a workspace adds to the default graph too", async (t) => {
  const { page, base } = await open(t);
  await send(page, base);
  await page.click("#imp-save");
  await page.locator("#imp-out", { hasText: "a lift step into the default graph" }).waitFor();
  await page.click("#imp-ws-save");
  await page.locator("#imp-ws-msg", { hasText: "Saved." }).waitFor();
  const [ws] = (await (await fetch(base + "/$/workspaces")).json()).workspaces;
  const yaml = await (await fetch(base + "/$/workspaces/" + ws.id + "/files/pipeline.yaml")).text();
  assert.match(yaml, /lift: lift\/stops\.rq/);
  assert.doesNotMatch(yaml, /graph:|clear:/);
});

test("a new version of a file: the page says what differs before it writes (#2416)", async (t) => {
  const { page, base } = await open(t);
  const names = async () => {
    const r = await fetch(base + "/ds/query?query=" + encodeURIComponent('SELECT ?n { ?s ?p ?n FILTER(STRENDS(STR(?p), "/name")) } ORDER BY ?n'), { headers: { Accept: "text/csv" } });
    return (await r.text()).trim().split(/\r?\n/).slice(1);
  };
  await send(page, base);
  await page.click("#imp-run");
  await page.locator("#imp-out h2", { hasText: "Added to the dataset" }).waitFor();

  // The same file again changes nothing, so nothing is asked.
  await send(page, base);
  await page.click("#imp-run");
  await page.locator("#imp-out", { hasText: "2 records of the file were there already, with no other values." }).waitFor();

  const changed = CSV.replace("Gent", "Ghent").replace("Brugge", "Bruges") + "S3,Aalst,50.94,4.04\n";
  await send(page, base, "stops.csv", changed);
  await page.click("#imp-run");
  await page.locator("#imp-found").waitFor();
  assert.equal((await page.textContent("#imp-found")).trim(), "2 records of the file are in the dataset already. 2 values differ from what is there.");
  assert.deepEqual(await names(), ["Brugge", "Gent"]);
  await page.click("#imp-out button:text-is('Cancel')");
  assert.equal(await page.locator("#imp-out").isVisible(), false);
  assert.deepEqual(await names(), ["Brugge", "Gent"]);

  await page.click("#imp-run");
  await page.click("#imp-replace");
  await page.locator("#imp-out h2", { hasText: "Values replaced in the dataset" }).waitFor();
  assert.deepEqual(await names(), ["Aalst", "Bruges", "Ghent"]);

  // Adding stays the first choice, and keeps both.
  await send(page, base);
  await page.click("#imp-run");
  await page.click("#imp-add.primary");
  await page.locator("#imp-out h2", { hasText: "Added to the dataset" }).waitFor();
  assert.deepEqual(await names(), ["Aalst", "Bruges", "Brugge", "Gent", "Ghent"]);
});
