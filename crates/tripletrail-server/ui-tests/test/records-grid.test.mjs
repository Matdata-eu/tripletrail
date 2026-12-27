// Editing in the Records grid (#1153): cells are edited in place (double-click, or Enter on
// the cell chosen with a click or the arrow keys; Esc cancels), the changes wait in a bar with
// Save and Discard, Save shows them as a diff and writes them in one batch, a record the batch
// refuses is marked on its row, and the last save can be undone.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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
  const dir = mkdtempSync(join(tmpdir(), "ui-records-grid-"));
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
const grid = "/$/ui/records/ds?class=Section";

/** A Section's values as the REST API reads them, with its ETag. */
async function section(base, id) {
  const r = await fetch(base + "/ds/api/v1/Section/" + encodeURIComponent(EX + id) + "?f=json");
  assert.equal(r.status, 200);
  return { etag: r.headers.get("ETag"), ...(await r.json()) };
}

/** The grid's cell of `key` in the row of section `id`. */
const cell = (page, id, key) =>
  page.locator(".tabulator-row", { has: page.locator(`a[title="${EX + id}"]`) }).locator(`.tabulator-cell[tabulator-field="${key}"]`);

/** Opens the grid of sections in edit mode. */
async function editing(base) {
  const opened = await open(base, grid);
  await opened.page.locator(".tabulator-row a[title$='#S01']").waitFor();
  await opened.page.click("#records-edit-cells");
  await opened.page.locator("#records-edit-cells[aria-pressed=true]").waitFor();
  await opened.page.locator(".tabulator-row a[title$='#S01']").waitFor();
  return opened;
}

test("three cells edited, previewed, saved in one batch, and the save undone", async (t) => {
  const base = await serve();
  const { context, page, errors } = await editing(base);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // A double-click edits a cell; Enter keeps the value.
  await cell(page, "S01", "maxSpeed").dblclick();
  await page.locator(".records-cell-editor input").fill("60");
  await page.keyboard.press("Enter");
  // A click chooses a cell, Enter edits it.
  await cell(page, "S02", "line").click();
  await page.keyboard.press("Enter");
  await page.locator(".records-cell-editor input").fill("0/1");
  await page.keyboard.press("Enter");
  // The arrow keys move to the next row's cell.
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.locator(".records-cell-editor input").fill("26");
  await page.keyboard.press("Enter");
  // Esc cancels an edit.
  await cell(page, "S04", "maxSpeed").dblclick();
  await page.locator(".records-cell-editor input").fill("999");
  await page.keyboard.press("Escape");
  assert.equal((await cell(page, "S04", "maxSpeed").textContent()).trim(), "160");
  // Changed cells say so beyond their colour, and the bar counts them.
  await page.locator(".records-pending-count", { hasText: "3 changes in 3 records" }).waitFor();
  assert.match(await cell(page, "S01", "maxSpeed").textContent(), /✎.*Changed: 60/);
  assert.equal(await cell(page, "S01", "maxSpeed").getAttribute("title"), "Changed, was: 50");
  assert.equal(await page.locator(".records-cell-changed").count(), 3);
  // Nothing is written before the save.
  assert.equal((await section(base, "S01")).maxSpeed, 50);
  // The preview lists each change with the value now and after.
  await page.click("#records-save-cells");
  const rows = page.locator(".records-diff-table tbody tr");
  await rows.first().waitFor();
  assert.deepEqual(await rows.evaluateAll((trs) => trs.map((tr) => [...tr.cells].map((c) => c.textContent))), [
    ["S01", "maxSpeed", "50", "60"],
    ["S02", "line", "0", "0/1"],
    ["S03", "line", "25", "26"],
  ]);
  await page.click("#records-diff-save");
  await page.locator(".records-pending-note", { hasText: "Saved 3 records." }).waitFor();
  assert.equal((await section(base, "S01")).maxSpeed, 60);
  assert.equal((await section(base, "S02")).line, "0/1");
  assert.equal((await section(base, "S03")).line, "26");
  await page.locator(".tabulator-cell[tabulator-field=maxSpeed]", { hasText: /^60$/ }).waitFor();
  assert.equal(await page.locator(".records-cell-changed").count(), 0);
  // Undo writes the old values back.
  await page.click("#records-undo");
  await page.locator(".records-pending-note", { hasText: "The last save is undone." }).waitFor();
  assert.equal((await section(base, "S01")).maxSpeed, 50);
  assert.equal((await section(base, "S02")).line, "0");
  assert.equal((await section(base, "S03")).line, "25");
  assert.equal(await page.locator("#records-undo").count(), 0);
});

test("a record changed since the preview is refused on its row, and nothing is written", async (t) => {
  const base = await serve();
  const { context, page, errors } = await editing(base);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await cell(page, "S01", "maxSpeed").dblclick();
  await page.locator(".records-cell-editor input").fill("70");
  await page.keyboard.press("Enter");
  await cell(page, "S02", "maxSpeed").dblclick();
  await page.locator(".records-cell-editor input").fill("80");
  await page.keyboard.press("Enter");
  await page.click("#records-save-cells");
  await page.locator(".records-diff-table tbody tr").first().waitFor();
  // Someone else writes S02 in the meantime.
  const s02 = await section(base, "S02");
  const w = await fetch(base + "/ds/api/v1/Section/" + encodeURIComponent(EX + "S02"), {
    method: "PATCH", headers: { "Content-Type": "application/merge-patch+json", "If-Match": s02.etag },
    body: JSON.stringify({ lengthKm: 3 }) });
  assert.ok(w.ok, `the other write: ${w.status}`);
  await page.click("#records-diff-save");
  await page.locator(".records-pending-note", { hasText: "Nothing was saved: 1 record was refused" }).waitFor();
  assert.equal(await page.locator(".records-refused li").count(), 1);
  assert.match(await page.locator(".records-refused li").textContent(), /S02/);
  assert.equal(await page.locator(".tabulator-row.records-row-refused").count(), 1);
  assert.match(await page.locator(".tabulator-row.records-row-refused").getAttribute("title"), /^Not saved: /);
  assert.equal((await section(base, "S01")).maxSpeed, 50);
  assert.equal((await section(base, "S02")).maxSpeed, 50);
  // The changes wait still, and Discard drops them.
  await page.locator(".records-pending-count", { hasText: "2 changes in 2 records" }).waitFor();
  await page.click("#records-discard");
  assert.equal(await page.locator(".records-cell-changed").count(), 0);
  assert.equal((await cell(page, "S01", "maxSpeed").textContent()).trim(), "50");
});

test("out of edit mode a click opens the record", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, grid);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await cell(page, "S01", "maxSpeed").click();
  await page.locator(".records-record-head h2", { hasText: "S01" }).waitFor();
  assert.equal(await page.locator("#records-edit-cells[aria-pressed=false]").count(), 1);
  assert.equal(await page.locator("#records-pending:not([hidden])").count(), 0);
});

test("Enter on a cell the grid does not edit says where it is edited, without an error (#1184)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await editing(base);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // The Label cell, picked with the arrow keys from the first key's cell.
  await cell(page, "S01", "electrified").click();
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("Enter");
  await page.locator(".records-pending-note", { hasText: "The label is edited in the record's form" }).waitFor();
  assert.equal(await page.locator(".records-cell-editor").count(), 0);
  // A double-click on it opens no editor either; a key's cell still edits.
  await page.locator(".tabulator-row a[title$='#S02']").evaluate((a) => a.closest(".tabulator-cell").dispatchEvent(new MouseEvent("dblclick", { bubbles: true })));
  assert.equal(await page.locator(".records-cell-editor").count(), 0);
  await cell(page, "S01", "maxSpeed").click();
  await page.keyboard.press("Enter");
  await page.locator(".records-cell-editor input").waitFor();
  await page.keyboard.press("Escape");
});

/** Gives the dataset a shape of its own that lists the values of three keys of Section. */
async function lists(base) {
  const r = await fetch(base + "/$/datasets/ds/shapes/files/lists.ttl", { method: "PUT", headers: { "Content-Type": "text/turtle", "X-TripleTrail-Client": "ui" }, body: `
    @prefix sh: <http://www.w3.org/ns/shacl#> .
    @prefix ex: <${EX}> .
    ex:Lists a sh:NodeShape ; sh:targetClass ex:Section ;
      sh:property [ sh:path ex:line ; sh:in ( "25" "36" "50A" ) ] ,
        [ sh:path ex:maxSpeed ; sh:in ( 50 120 160 ) ] ,
        [ sh:path ex:from ; sh:in ( ex:BXS ex:MEC ) ] .` });
  assert.ok(r.ok, `${r.status} ${await r.text()}`);
}

test("the values a shape allows are a list in the form, by keyboard too (#2019)", async (t) => {
  const base = await serve();
  await lists(base);
  const { context, page, errors } = await open(base, grid);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator(".tabulator-row a[title$='#S01']").click();
  await page.locator("#records-record").getByRole("button", { name: "Edit" }).click();
  const form = page.locator("#records-record");
  const texts = (select) => select.locator("option").evaluateAll((os) => os.map((o) => o.textContent));
  const selected = (select) => select.evaluate((s) => s.selectedOptions[0].textContent);
  const line = form.locator("select", { has: page.locator('option[value="50A"]') });
  // The stored value is not in the list: shown, and not dropped.
  assert.equal(await selected(line), "0 (not in the list)");
  assert.deepEqual(await texts(line), ["none", "0 (not in the list)", "25", "36", "50A", "Another value…"]);
  // By keyboard: the first letters choose.
  await line.focus();
  await page.keyboard.type("36");
  assert.equal(await selected(line), "36");
  // A station by its name.
  const from = form.locator("select", { has: page.locator(`option[value="${EX}MEC"]`) });
  assert.ok(!(await texts(from)).some((x) => x.includes("://")), String(await texts(from)));
  await from.selectOption(EX + "MEC");
  // Another value than the list's is still possible.
  const speed = form.locator("select", { has: page.locator('option[value="160"]') });
  assert.equal(await selected(speed), "50");
  const id = await speed.getAttribute("id");
  await speed.selectOption({ label: "Another value…" });
  await form.locator(`input[id="${id}"]`).fill("90");
  const saved = page.waitForResponse((r) => r.request().method() === "PATCH" && !r.url().includes("dry"));
  await form.getByRole("button", { name: /^Save/ }).click();
  assert.equal((await saved).status(), 200);
  const now = await section(base, "S01");
  assert.equal(now.line, "36");
  assert.equal(now.maxSpeed, 90);
  assert.equal(now.from.id ?? now.from["@id"] ?? now.from, EX + "MEC");
});

test("Edit cells offers the values a shape allows, and an optional one can be emptied (#2019)", async (t) => {
  const base = await serve();
  await lists(base);
  const { context, page, errors } = await editing(base);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await cell(page, "S01", "maxSpeed").dblclick();
  await page.locator(".records-cell-editor select").selectOption("160");
  await page.keyboard.press("Enter");
  await cell(page, "S02", "line").dblclick();
  await page.locator(".records-cell-editor select").selectOption("");
  await page.keyboard.press("Enter");
  await cell(page, "S03", "maxSpeed").dblclick();
  await page.locator(".records-cell-editor select").selectOption({ label: "Another value…" });
  await page.locator(".records-cell-editor input").fill("70");
  await page.keyboard.press("Enter");
  // Opened and left as it was: no change.
  await cell(page, "S04", "line").dblclick();
  await page.keyboard.press("Enter");
  await page.locator(".records-pending-count", { hasText: "3 changes in 3 records" }).waitFor();
  await page.click("#records-save-cells");
  await page.locator(".records-diff-table tbody tr").first().waitFor();
  const saved = page.waitForResponse((r) => r.request().method() === "POST" && r.url().includes("batch"));
  await page.locator("dialog, .dlg").getByRole("button", { name: /^Save/ }).click();
  assert.equal((await saved).status(), 200);
  assert.equal((await section(base, "S01")).maxSpeed, 160);
  assert.equal((await section(base, "S02")).line, undefined);
  assert.equal((await section(base, "S03")).maxSpeed, 70);
});

test("on a slow page a cell's value is kept, and the next cell opens (#2506)", async (t) => {
  const base = await serve();
  await lists(base);
  const { context, page, errors } = await editing(base);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // The page's timers come late: the editor has no focus yet when the next key or click comes.
  await page.evaluate(() => {
    const now = window.setTimeout.bind(window);
    window.setTimeout = (f, ms, ...rest) => now(f, (ms || 0) + 400, ...rest);
  });
  const select = page.locator(".records-cell-editor select");
  await cell(page, "S01", "maxSpeed").dblclick();
  await select.selectOption("160");
  await page.keyboard.press("Enter");
  await cell(page, "S02", "maxSpeed").dblclick();
  await select.selectOption("120");
  // Without Enter: a double-click on the next cell keeps this one too.
  await cell(page, "S03", "line").dblclick();
  await select.selectOption("36");
  await page.keyboard.press("Enter");
  // Esc leaves a cell as it was, and typed text is the editor's.
  await cell(page, "S04", "maxSpeed").dblclick();
  await select.selectOption("50");
  await page.keyboard.press("Escape");
  await cell(page, "S04", "lengthKm").dblclick();
  await page.keyboard.type("12");
  await page.keyboard.press("Enter");
  await page.locator(".records-pending-count", { hasText: "4 changes in 4 records" }).waitFor();
  assert.match(await cell(page, "S01", "maxSpeed").textContent(), /160$/);
  assert.match(await cell(page, "S02", "maxSpeed").textContent(), /120$/);
  assert.match(await cell(page, "S03", "line").textContent(), /36$/);
  assert.match(await cell(page, "S04", "lengthKm").textContent(), / 12$/);
});
