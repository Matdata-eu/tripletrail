// Records' CSV import (#1155): a file's columns are mapped to the class's keys, a check says per
// row what would be created, changed or rejected and writes nothing, and Import writes them all;
// a file with a row that cannot be written cannot be imported. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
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
const network = join(workspace, "docs", "guide", "data", "network.ttl");

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on the guide's network in a store of its own; its base URL and folder. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-import-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
    { stdio: ["ignore", "pipe", "pipe"] });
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
  return { base, dir };
}

async function labels(base) {
  const q = "SELECT ?l WHERE { ?s a <https://example.org/rail#Station> ; <http://www.w3.org/2000/01/rdf-schema#label> ?l } ORDER BY ?l";
  const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(q), { headers: { Accept: "application/sparql-results+json" } });
  return (await r.json()).results.bindings.map((b) => b.l.value);
}

test("a CSV is checked, then imported into the class shown", async (t) => {
  const { base, dir } = await serve();
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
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
  const before = await labels(base);
  await page.goto(base + "/$/ui/records/ds?class=Station");
  await page.click(".records-more summary");
  await page.click("#records-import");
  // `Label` and `ID` map by name; `Short` is mapped by hand to code.
  const file = join(dir, "stations.csv");
  writeFileSync(file, "ID,Label,Short\nhttps://example.org/rail#LV,,LVN\nhttps://example.org/rail#HAL,Halle,HAL\n,Vilvoorde,VV\n");
  await page.setInputFiles("#records-import-file", file);
  await page.locator("#records-import-col-0").waitFor();
  assert.equal(await page.inputValue("#records-import-col-0"), "id");
  assert.equal(await page.inputValue("#records-import-col-1"), "label");
  assert.equal(await page.inputValue("#records-import-col-2"), "");
  await page.selectOption("#records-import-col-2", "code");
  assert.ok(await page.isDisabled("#records-import-write"), "Import waits for a check");
  await page.click("#records-import-check");
  await page.locator("#records-import-summary").waitFor();
  assert.equal(await page.textContent("#records-import-summary"), "2 to create, 1 to change, 0 rejected");
  assert.deepEqual(await labels(base), before, "the check writes nothing");
  await page.click("#records-import-write");
  await page.locator(".records-import").waitFor({ state: "detached" });
  const after = await labels(base);
  assert.deepEqual(after, [...before, "Halle", "Vilvoorde"].sort());
  const lv = await (await fetch(base + "/ds/api/v1/Station/" + encodeURIComponent("https://example.org/rail#LV"))).json();
  assert.equal(lv.code, "LVN");
  assert.equal(lv.label, "Leuven", "an empty cell leaves the key as it was");

  // A row that cannot be written: rejected with its reason, and Import stays off.
  await page.click(".records-more summary");
  await page.click("#records-import");
  writeFileSync(file, "id,label\nnot an iri,Mons\n,Aalst\n");
  await page.setInputFiles("#records-import-file", file);
  await page.click("#records-import-check");
  await page.locator("#records-import-summary").waitFor();
  assert.equal(await page.textContent("#records-import-summary"), "1 to create, 0 to change, 1 rejected");
  assert.match(await page.textContent(".records-import-reject"), /not an iri|IRI/);
  assert.ok(await page.isDisabled("#records-import-write"));
});
