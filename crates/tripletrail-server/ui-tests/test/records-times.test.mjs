// Dates and times in the Records form and grid (#1716): a time with whole minutes, which browsers
// give without seconds, can be saved, and a value keeps its time zone, shown beside it.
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

const EX = "http://example.org/";
const TRUCKS = `@prefix ex: <${EX}> . @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:t1 a ex:Truck ; ex:due "2026-12-27T17:00:00Z"^^xsd:dateTime .
ex:t2 a ex:Truck ; ex:due "2026-12-28T08:00:00.250+05:30"^^xsd:dateTime .
ex:t3 a ex:Truck ; ex:due "2026-12-29T08:00:00"^^xsd:dateTime .
`;

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on `TRUCKS` in a store of its own; its base URL. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-times-"));
  const data = join(dir, "trucks.ttl");
  writeFileSync(data, TRUCKS);
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", data],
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
  const context = await browser.newContext({ timezoneId: "Europe/Brussels", viewport: { width: 1440, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  return { context, page, errors };
}

/** The `due` of truck `id`, as it is stored. */
async function due(base, id) {
  const query = `SELECT ?v { <${EX}${id}> <${EX}due> ?v }`;
  const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(query), { headers: { Accept: "application/sparql-results+json" } });
  return (await r.json()).results.bindings.map((b) => b.v.value).join(" ");
}

/** The page at `path`; its errors fail the test. */
async function visit(t, base, path) {
  const { context, page, errors } = await open(base, path);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

/** Saves the form and waits for the server's answer. */
async function save(page) {
  const saved = page.waitForResponse((r) => r.request().method() !== "GET" && r.url().includes("/api/v1/Truck") && !r.url().includes("dry="));
  await page.click("#records-save");
  assert.ok((await saved).ok(), "the record is saved");
}

test("the form saves whole minutes, and keeps and shows the time zone (#1716)", async (t) => {
  const base = await serve();
  const zone = (page) => page.getByLabel("Time zone of due");
  for (const [id, was, shown, stored] of [
    ["t1", "2026-12-27T17:00", "UTC (Z)", "2026-12-27T19:15:00Z"],
    ["t2", "2026-12-28T08:00", "+05:30", "2026-12-27T19:15:00+05:30"],
    ["t3", "2026-12-29T08:00", "no time zone", "2026-12-27T19:15:00"],
  ]) {
    const page = await visit(t, base, "/$/ui/records/ds?class=Truck&iri=" + encodeURIComponent(EX + id) + "&edit=1");
    const box = page.locator("#records-edit-due-0");
    if (!(await box.isVisible())) await page.locator("#records-record").getByRole("button", { name: "Edit" }).click();
    await box.waitFor();
    assert.equal(await box.inputValue(), was);
    assert.equal(await zone(page).locator("option:checked").textContent(), shown);
    await box.fill("2026-12-27T19:15");
    await box.dispatchEvent("change");
    await save(page);
    assert.equal(await due(base, id), stored);
  }
});

test("a new record's time starts in the browser's zone, which can be changed (#1716)", async (t) => {
  const base = await serve();
  const page = await visit(t, base, "/$/ui/records/ds?class=Truck");
  for (const [n, time, pick, stored] of [
    [1, "2026-07-01T10:30", null, "2026-07-01T10:30:00+02:00"],
    [2, "2026-12-01T10:30", null, "2026-12-01T10:30:00+01:00"],
    [3, "2026-12-01T10:30", "Z", "2026-12-01T10:30:00Z"],
  ]) {
    await page.click("#records-new");
    await page.locator("#records-edit-due-0").waitFor();
    await page.fill("#records-edit-iri", EX + "new" + n);
    await page.locator("#records-edit-due-0").fill(time);
    await page.locator("#records-edit-due-0").dispatchEvent("change");
    if (pick) await page.getByLabel("Time zone of due").selectOption(pick);
    await save(page);
    assert.equal(await due(base, "new" + n), stored);
  }
});

test("+ New pressed right after a save keeps its form (#1980)", async (t) => {
  const base = await serve();
  const page = await visit(t, base, "/$/ui/records/ds?class=Truck");
  const iri = page.locator("#records-edit-iri");
  const row = (n) => page.locator(`#records-table a[title="${EX + n}"]`);
  /** Holds back the first request that `is` names, until `release()`; `asked` once it is made. */
  const hold = async (is) => {
    let release, made;
    const go = new Promise((r) => { release = r; });
    const asked = new Promise((r) => { made = r; });
    await page.route(is, async (route) => { made(); await go; await route.continue(); }, { times: 1 });
    return { release, asked };
  };
  const create = async (n) => {
    await page.click("#records-new");
    await iri.fill(EX + n);
    await page.locator("#records-edit-due-0").fill("2026-12-01T10:30");
    await page.locator("#records-edit-due-0").dispatchEvent("change");
    await page.click("#records-save");
  };
  /** The form of the next record is open with what was typed in it, and stays so. */
  const kept = async (text) => {
    await page.waitForTimeout(500);
    assert.equal(await iri.count(), 1, "the form is still there");
    assert.equal(await iri.inputValue(), text);
    assert.equal(await page.locator("#records-record-title").count(), 0, "no record is drawn over it");
  };

  // While the record just saved is read.
  const read = await hold((u) => u.pathname.endsWith("/describe"));
  await create("first");
  await read.asked;
  await page.click("#records-new");
  await iri.fill(EX + "second");
  let answer = page.waitForResponse((r) => r.url().includes("/describe"));
  read.release();
  await (await answer).finished();
  await kept(EX + "second");

  // While the save itself is on its way: its record is added to the grid.
  const write = await hold((u) => u.pathname.includes("/api/v1/Truck") && !u.searchParams.has("dry"));
  await page.click("#records-save");
  await write.asked;
  await page.click("#records-new");
  await iri.fill(EX + "third");
  answer = page.waitForResponse((r) => r.request().method() === "POST" && r.url().includes("/api/v1/Truck") && !r.url().includes("dry="));
  write.release();
  assert.ok((await answer).ok(), "the record is saved");
  await row("second").waitFor();
  await kept(EX + "third");
});

test("a grid cell saves whole minutes with its zone, and one left as it was is no change (#1716)", async (t) => {
  const base = await serve();
  const page = await visit(t, base, "/$/ui/records/ds?class=Truck");
  const cell = (id) => page.locator(".tabulator-row", { has: page.locator(`a[title="${EX + id}"]`) }).locator('.tabulator-cell[tabulator-field="due"]');
  await cell("t1").waitFor();
  await page.click("#records-edit-cells");
  await page.locator("#records-edit-cells[aria-pressed=true]").waitFor();
  // Opened and left: the fraction and the offset stay.
  await cell("t2").dblclick();
  // The editor's box takes the focus just after it is drawn; an Enter before that is the table's (#1953).
  await page.locator(".records-cell-editor input:focus").waitFor();
  await page.keyboard.press("Enter");
  await page.locator(".records-cell-editor").waitFor({ state: "detached" });
  assert.equal(await page.locator(".records-cell-changed").count(), 0);
  await cell("t1").dblclick();
  await page.locator(".records-cell-editor input").fill("2026-12-27T19:15");
  await page.keyboard.press("Enter");
  await page.locator(".records-pending-count", { hasText: "1 change in 1 record" }).waitFor();
  await page.click("#records-save-cells");
  await page.click("#records-diff-save");
  await page.locator(".records-pending-note", { hasText: "Saved 1 record" }).waitFor();
  assert.equal(await due(base, "t1"), "2026-12-27T19:15:00Z");
  assert.equal(await due(base, "t2"), "2026-12-28T08:00:00.250+05:30");
});
