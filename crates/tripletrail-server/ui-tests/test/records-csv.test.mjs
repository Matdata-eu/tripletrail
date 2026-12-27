// Records' Download CSV and Import CSV (#2419): the file has every value of a record, also of a
// property with more than the grid shows and under a filter on it, so that importing it again
// changes nothing. The review shows every value that a changed file deletes, and the grid says
// which cells don't show all. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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

const ROADS = Array.from({ length: 12 }, (_, i) => "N" + (100 + i));
const DATA = `@prefix s: <https://data.example.org/roads/> .
s:Contract1 a s:Contracts ; s:code "C1" ; s:road ${ROADS.map((r) => `"${r}"`).join(", ")} .
s:Contract2 a s:Contracts ; s:code "C2" ; s:road "N100", "N101", "N102" .
s:Contract3 a s:Contracts ; s:code "C3" ; s:road "N200" .
`;

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on the contracts in a store of its own; its base URL and folder. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-csv-"));
  const data = join(dir, "contracts.ttl");
  writeFileSync(data, DATA);
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", data],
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

/** Every road of every contract, as "Contract1 N100". */
async function roads(base) {
  const q = "SELECT ?s ?r WHERE { ?s <https://data.example.org/roads/road> ?r } ORDER BY ?s ?r";
  const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(q), { headers: { Accept: "application/sparql-results+json" } });
  return (await r.json()).results.bindings.map((b) => b.s.value.replace(/^.*\//, "") + " " + b.r.value);
}

/** The grid of the contracts, with the filter "road is N101" when asked. */
async function open(t, base, filtered) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, acceptDownloads: true });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) => (route.request().url().startsWith(base) ? route.continue() : route.abort()));
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const where = filtered ? "&f=" + encodeURIComponent("road is N101") : "";
  await page.goto(base + "/$/ui/records/ds?class=Contracts" + where);
  await page.locator("#records-grid .tabulator-row").nth(filtered ? 1 : 2).waitFor();
  return page;
}

/** What Download CSV gives. */
async function download(page) {
  await page.click(".records-more summary");
  const [file] = await Promise.all([page.waitForEvent("download"), page.click("#records-csv")]);
  return readFileSync(await file.path(), "utf8");
}

/** Opens Import CSV… with `csv` as the file, up to the review. */
async function review(page, dir, csv) {
  await page.click(".records-more summary");
  await page.click("#records-import");
  const file = join(dir, "rows.csv");
  writeFileSync(file, csv);
  await page.setInputFiles("#records-import-file", file);
  await page.locator("#records-import-read").waitFor();
  await page.click("#records-import-next");
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
}

for (const filtered of [false, true]) {
  test(`a file ${filtered ? "of a filter" : "of the class"} imported unchanged leaves the data as it was (#2419)`, async (t) => {
    const { base, dir } = await serve();
    const before = await roads(base);
    const page = await open(t, base, filtered);
    const csv = await download(page);
    assert.ok(csv.includes(ROADS.join(" | ")), csv);
    assert.ok(csv.includes("N100 | N101 | N102\r\n") || csv.includes("N100 | N101 | N102,"), csv);
    await review(page, dir, csv);
    const n = filtered ? 2 : 3;
    assert.equal(await page.locator("#records-import-rows .ri-pill-same").count(), n);
    assert.equal(await page.locator("#records-import-rows .ri-changed").count(), 0);
    // Nothing is written, not even as it was (#2420).
    assert.equal(await page.innerText("#records-import-next"), "Nothing to import");
    assert.equal(await page.isDisabled("#records-import-next"), true);
    assert.match(await page.innerText(".records-import"), new RegExp(`${n} records stay as they are`));
    assert.deepEqual(await roads(base), before);
  });
}

test("of a file with one corrected cell only that row is a change, and only it is sent (#2420)", async (t) => {
  const { base, dir } = await serve();
  const page = await open(t, base, false);
  const csv = (await download(page)).replace(/N100 \| N101 \| N102(?! \|)/, "N100 | N101 | N109");
  await review(page, dir, csv);
  await page.getByRole("group", { name: "Show rows" }).getByRole("button", { name: /^Changed 1$/ }).click();
  assert.equal(await page.locator("#records-import-rows tr.ri-row").count(), 1);
  assert.match(await page.innerText("#records-import-rows .ri-changed"), /N100, N101, N102 → N100, N101, N109/);
  assert.equal(await page.innerText("#records-import-next"), "Import 1 record");
  const sent = page.waitForRequest((r) => r.method() === "POST" && /\/api\/import(\?|$)/.test(r.url()));
  await page.click("#records-import-next");
  assert.equal(JSON.parse((await sent).postData()).csv.trim().split(/\r?\n/).length, 2);
  await page.locator("#records-import-done").waitFor();
  assert.equal(await page.innerText("#records-import-done"), "1 record imported");
  assert.match(await page.innerText(".ri-done"), /0 new and 1 changed.*2 records stayed as they were/);
});

test("the review shows every value that an import deletes (#2419)", async (t) => {
  const { base, dir } = await serve();
  const page = await open(t, base, false);
  const iri = "https://data.example.org/roads/Contract1";
  await review(page, dir, `iri,code,road\n${iri},C1,${ROADS.slice(0, 10).join(" | ")}\n`);
  assert.equal(await page.innerText("#records-import-rows .ri-changed"), `${ROADS.join(", ")} → ${ROADS.slice(0, 10).join(", ")}`);
});

test("a cell says when the record has more values, and is not edited then (#2419)", async (t) => {
  const { base } = await serve();
  const page = await open(t, base, true);
  const cell = (name) => page.locator("#records-grid .tabulator-row", { hasText: name }).locator('[tabulator-field="road"]');
  assert.equal(await cell("Contract2").innerText(), "N100, N101, N102");
  assert.equal(await cell("Contract1").innerText(), ROADS.slice(0, 10).join(", ") + " +2 more");
  await page.click("#records-edit-cells");
  await page.locator("#records-edit-cells[aria-pressed=true]").waitFor();
  assert.match(await cell("Contract1").innerText(), /N109 \+2 more$/);
  await cell("Contract1").dblclick();
  assert.equal(await page.locator(".records-cell-editor").count(), 0);
  // A list that is shown whole is edited, and the preview says nothing of another's change.
  await cell("Contract2").dblclick();
  await page.locator(".records-cell-editor textarea").fill("N100\nN101\nN103");
  await page.keyboard.press("Enter");
  await page.click("#records-save-cells");
  const row = page.locator(".records-diff-table tbody tr");
  assert.equal((await row.locator(".records-diff-before").innerText()).trim(), "N100, N101, N102");
  await page.click("#records-diff-save");
  await page.locator(".records-pending-note.ok").waitFor();
  assert.deepEqual((await roads(base)).filter((r) => r.startsWith("Contract2")), ["Contract2 N100", "Contract2 N101", "Contract2 N103"]);
});
