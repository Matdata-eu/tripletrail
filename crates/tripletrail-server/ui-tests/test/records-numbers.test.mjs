// A decimal comma in the number boxes (#2226): a box of type `number` drops the comma that the
// browser's language has no use for, so that 22,5 was stored as 225. Each test types key by key.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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

const cleanup = [];
let browser;
let base;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** One server on two rooms, for every test. */
async function serve() {
  if (base) return base;
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-numbers-"));
  const rooms = join(dir, "rooms.ttl");
  writeFileSync(rooms, `@prefix fm: <https://example.org/fm#> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
fm:r1 a fm:Room ; rdfs:label "Room one" ; fm:area 18.5 ; fm:desks 4 .
fm:r2 a fm:Room ; rdfs:label "Room two" ; fm:area 30.25 ; fm:desks 9 .
fm:m1 a fm:Measurement ; rdfs:label "above" ; fm:value 9007199254740993 .
fm:m2 a fm:Measurement ; rdfs:label "huge" ; fm:value 12345678901234567890 .
fm:m3 a fm:Measurement ; rdfs:label "decimal" ; fm:value 123456789012345678.123456789 .
`);
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", rooms],
    { stdio: ["ignore", "pipe", "pipe"] });
  cleanup.push(async () => {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
    rmSync(dir, { recursive: true, force: true });
  });
  base = await new Promise((done, fail) => {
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
  return base;
}

async function open(path, viewport = { width: 1440, height: 900 }, before) {
  const url = await serve();
  const context = await browser.newContext({ viewport });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  if (before) await context.addInitScript(before);
  await context.route("**/*", (route) =>
    route.request().url().startsWith(url) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(url + path);
  return { context, page, errors };
}


/** The areas in the data, by the room's label. */
async function areas() {
  const query = "PREFIX fm: <https://example.org/fm#> SELECT ?l ?a { ?r a fm:Room ; fm:area ?a OPTIONAL { ?r <http://www.w3.org/2000/01/rdf-schema#label> ?l } }";
  const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(query), { headers: { Accept: "application/sparql-results+json" } });
  return (await r.json()).results.bindings.map((b) => [b.l?.value ?? "", b.a.value]).sort();
}

test("the record form stores 22,5 as 22.5 and refuses 1.234,5", async (t) => {
  const { context, page, errors } = await open("/$/ui/records/ds?class=Room");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.click("#records-new");
  const box = page.locator("#records-edit-area-0");
  await box.click();
  await page.keyboard.type("1.234,5");
  await page.keyboard.press("Tab");
  const problem = page.locator('.records-edit-field[data-key="area"] .records-edit-problem');
  await problem.filter({ hasText: "“1.234,5” is not one" }).waitFor();
  await page.click("#records-save");
  assert.match(await page.locator(".records-edit-status").innerText(), /^Not saved/);
  await box.fill("");
  await box.click();
  await page.keyboard.type("22,5");
  await page.keyboard.press("Tab");
  assert.equal(await box.inputValue(), "22.5", "shown as it was read");
  await problem.waitFor({ state: "hidden" });
  await page.click("#records-save");
  await page.locator("#records-save").waitFor({ state: "detached" });
  assert.deepEqual(await areas(), [["", "22.5"], ["Room one", "18.5"], ["Room two", "30.25"]]);
});

test("Edit cells and the filters read a decimal comma", async (t) => {
  const { context, page, errors } = await open("/$/ui/records/ds?class=Room");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const cell = page.locator("#records-table .tabulator-row", { hasText: "Room one" }).locator('.tabulator-cell[tabulator-field="area"]');
  await cell.waitFor();
  await page.click("#records-edit-cells");
  await page.locator("#records-edit-cells[aria-pressed=true]").waitFor();
  const type = async (text) => {
    await cell.dblclick();
    await page.locator("#records-cell-area").waitFor();
    await page.waitForFunction(() => document.activeElement?.id === "records-cell-area");
    await page.keyboard.type(text);
    await page.keyboard.press("Enter");
  };
  await type("1.234,5");
  await page.getByText("“1.234,5” is not one. The cell is left as it was.").waitFor();
  assert.match(await cell.innerText(), /18\.5/);
  await type("22,5");
  await page.waitForFunction(() => /Changed: 22\.5/.test(document.querySelector("#records-table").textContent));

  // A filter chip, and the Search page's pair.
  await page.goto(base + "/$/ui/records/ds?class=Room");
  await cell.waitFor();
  await page.click("#records-add-filter-btn");
  await page.selectOption("#records-filter-key", "area");
  await page.selectOption("#records-filter-op", "gt");
  await page.locator("#records-filter-value").pressSequentially("30,2");
  await page.click("#records-filter-add");
  await page.locator("#records-chips", { hasText: "area > 30.2" }).waitFor();
  await page.goto(base + "/$/ui/search/ds?m=" + encodeURIComponent('{"class":"Room"}'));
  const from = page.getByLabel("area from");
  await from.click();
  await page.keyboard.type("30,2");
  await page.keyboard.press("Tab");
  await page.locator("#sb-chips", { hasText: "30.2" }).waitFor();
});

/** Numbers with more digits than a number of the browser keeps. */
const LONG = { huge: "12345678901234567890", decimal: "123456789012345678.123456789", above: "9007199254740993" };

test("long numbers are shown and stored with all their digits (#2270)", async (t) => {
  const { context, page, errors } = await open("/$/ui/records/ds?class=Measurement");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const cell = (label) => page.locator("#records-table .tabulator-row", { hasText: label }).locator('.tabulator-cell[tabulator-field="value"]');
  for (const [label, text] of Object.entries(LONG)) assert.equal((await cell(label).innerText()).trim(), text);
  const stored = async () => {
    const query = "PREFIX fm: <https://example.org/fm#> SELECT ?v { ?m a fm:Measurement ; fm:value ?v }";
    const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(query), { headers: { Accept: "application/sparql-results+json" } });
    return (await r.json()).results.bindings.map((b) => b.v.value).sort();
  };
  assert.deepEqual(await stored(), Object.values(LONG).sort());
  // The Search table and its CSV.
  const m = encodeURIComponent(JSON.stringify({ class: "Measurement", where: [], show: ["value"] }));
  const csv = await (await fetch(base + "/ds/search/results?f=csv&m=" + m)).text();
  for (const text of Object.values(LONG)) assert.ok(csv.includes("," + text + "\r\n"), csv);
  await page.goto(base + "/$/ui/search/ds?m=" + m);
  for (const text of Object.values(LONG)) await page.locator("#sb-results td", { hasText: text }).waitFor();
  await page.goto(base + "/$/ui/records/ds?class=Measurement");
  await cell("above").waitFor();
  // Edit cells: the box starts from the stored digits, and stores the ones typed.
  await page.click("#records-edit-cells");
  await page.locator("#records-edit-cells[aria-pressed=true]").waitFor();
  await cell("above").dblclick();
  const box = page.locator("#records-cell-value");
  await box.waitFor();
  assert.equal(await box.inputValue(), LONG.above);
  await box.fill("9007199254740995");
  await box.press("Enter");
  await page.click("#records-save-cells");
  await page.locator("dialog[open] button.primary").click();
  for (let i = 0; i < 100 && !(await stored()).includes("9007199254740995"); i++) await page.waitForTimeout(100);
  assert.deepEqual(await stored(), [LONG.huge, LONG.decimal, "9007199254740995"].sort());
});
