// A record is named the same way everywhere (#1420): the Records edit form's heading and its
// reference boxes, and the describe page's links, give a record's label, else the end of its
// IRI, with the whole IRI as the title. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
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
const network = join(workspace, "docs", "guide", "data", "network.ttl");

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on the guide's network in a store of its own; its base URL. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-names-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
    { stdio: ["ignore", "pipe", "pipe"] });
  // Wait for the server to exit before removing its store, which it may still be writing.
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
  return base;
}

async function open(base, path) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  return { context, page, errors };
}

const EX = "https://example.org/rail#";
// A mast with a label, on a section without one (the sample's sections have no label).
const MAST = `PREFIX ex: <https://example.org/rail#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
INSERT DATA { ex:M004 a ex:Mast ; rdfs:label "Mast 4" ; ex:height 12 ; ex:onSection ex:S05 . }`;

test("the edit form names the record and the record it refers to (#1420)", async (t) => {
  const base = await serve();
  const up = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body: MAST });
  assert.ok(up.ok, `the mast: ${up.status}`);
  const link = "/$/ui/records/ds?class=Mast&iri=" + encodeURIComponent(EX + "M004") + "&field=height";
  const { context, page, errors } = await open(base, link);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator("#records-edit-height-0").waitFor();
  assert.equal(await page.locator("#records-record h2").first().textContent(), "Edit Mast 4");
  assert.equal(await page.locator("#records-record").getAttribute("aria-label"), "Edit Mast 4");
  // The IRI stays under the heading.
  await page.locator("#records-record .records-record-head .mono", { hasText: EX + "M004" }).waitFor();
  // The section by the end of its IRI, the whole IRI as the box's title.
  const ref = page.locator("#records-edit-onSection-0");
  assert.equal(await ref.inputValue(), "S05");
  assert.equal(await ref.getAttribute("title"), EX + "S05");
  // Saving another height leaves the reference as it was.
  await page.locator("#records-edit-height-0").fill("13");
  await page.locator("#records-edit-height-0").blur();
  await page.locator(".records-edit-status", { hasText: "Ready to save" }).waitFor();
  await page.click("#records-save");
  await page.locator("#records-edit").waitFor();
  const rec = await (await fetch(base + "/ds/api/v1/Mast/" + encodeURIComponent(EX + "M004") + "?f=json")).json();
  assert.equal(rec.height, 13);
  assert.equal(rec.onSection.id, EX + "S05");
});

test("the describe page names the resources it links to (#1420)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const s01 = page.locator(`a[title="${EX}S01"]`, { hasText: /^S01$/ }).first();
  await s01.waitFor({ state: "attached" });
  assert.equal(await page.locator(`a:text-is("${EX}S01")`).count(), 0, "no link shows the whole IRI");
});

test("a reference box says why it has no suggestions (#2511)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  let building = true;
  await context.route("**/search/labels?*", (route) => (building
    ? route.fulfill({ status: 503, contentType: "text/plain; charset=utf-8", body: "the full-text index is still being built: try again soon\n" })
    : route.continue()));
  const reason = "Search is not available: the full-text index is still being built: try again soon";

  // A cell of the grid.
  await page.locator(".tabulator-row a[title$='#S01']").waitFor();
  await page.click("#records-edit-cells");
  await page.locator("#records-edit-cells[aria-pressed=true]").waitFor();
  const row = page.locator(".tabulator-row", { has: page.locator(`a[title="${EX}S01"]`) });
  await row.locator('.tabulator-cell[tabulator-field="from"]').dblclick();
  const cell = page.locator(".records-cell-editor");
  await cell.locator("input").fill("Leuv");
  const why = cell.locator(".records-ref-why");
  await why.filter({ hasText: reason }).waitFor({ timeout: 5000 });
  // It is seen whole, not cut off by its cell.
  assert.ok(await why.evaluate((e) => {
    const b = e.getBoundingClientRect();
    return [[b.left + 5, b.top + 5], [b.right - 5, b.bottom - 5]].every(([x, y]) => e.contains(document.elementFromPoint(x, y)));
  }), "the reason is not covered");
  // Once the index is built, typing on gives suggestions.
  building = false;
  await cell.locator("input").fill("Leuve");
  await cell.locator("option[value=Leuven]").waitFor({ state: "attached", timeout: 5000 });
  assert.equal(await why.textContent(), "");
  await page.keyboard.press("Escape");

  // The record's form.
  building = true;
  await page.goto(base + "/$/ui/records/ds?class=Section&iri=" + encodeURIComponent(EX + "S01") + "&field=from");
  const field = page.locator('.records-edit-field[data-key="from"]');
  await field.locator("input").first().fill("Leuv");
  await field.locator(".records-ref-why").filter({ hasText: reason }).waitFor({ timeout: 5000 });
  building = false;
  await field.locator("input").first().fill("Leuve");
  await field.locator("option[value=Leuven]").waitFor({ state: "attached", timeout: 5000 });
  assert.equal(await field.locator(".records-ref-why").textContent(), "");
});
