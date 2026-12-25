// The Records grid loads more records as it scrolls (#1263): a light footer says which are
// loaded, a sort or a filter starts again from the top, the drawer's ↓ loads the next block,
// edits survive more rows loading, and "Pages instead of scrolling" in the ⋯ menu pages it,
// kept in the browser. `TRIPLETRAIL_BIN` names the `tripletrail` binary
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
  const dir = mkdtempSync(join(tmpdir(), "ui-records-scroll-"));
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
const rows = (page) => page.locator("#records-table .tabulator-row");
const footer = (page, text) => page.waitForFunction((t) => document.querySelector("#records-loaded")?.textContent === t, text);
/** Scrolls the grid to its end until the footer says `text`. */
async function scrollUntil(page, text) {
  for (let i = 0; i < 100; i++) {
    if ((await page.locator("#records-loaded").textContent()) === text) return;
    await page.evaluate(() => { const h = document.querySelector("#records-table .tabulator-tableholder"); h.scrollTop = h.scrollHeight; });
    await page.waitForTimeout(50);
  }
  assert.equal(await page.locator("#records-loaded").textContent(), text);
}

/** 150 more sections, S1000 to S1149 at 80 km/h: two blocks of the grid with the 12. At most 200
 *  in all, so the generated shapes still read one value per key and the grid sorts. */
async function more(base) {
  let data = "PREFIX ex: <" + EX + ">\nINSERT DATA {\n";
  for (let i = 1000; i < 1150; i++) data += `ex:S${i} a ex:Section ; ex:line "X" ; ex:lengthKm ${i - 990} ; ex:maxSpeed 80 .\n`;
  const r = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body: data + "}" });
  assert.ok(r.ok, await r.text());
}

test("the grid loads more as it scrolls; a sort or a filter starts at the top; ↓ loads the next block", async (t) => {
  const base = await serve();
  await more(base);
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  await footer(page, "1–100 of 162");
  assert.equal(await page.locator("#records-table .tabulator-paginator").count(), 0, "no paging bar");
  await scrollUntil(page, "1–162 of 162");

  // A sort starts again from the top, in the server's order.
  const header = page.locator('#records-table .tabulator-col[tabulator-field="lengthKm"] .tabulator-col-title');
  await header.click();
  await header.click();
  await footer(page, "1–100 of 162");
  const m = { class: "Section", show: ["lengthKm"], sort: { key: "lengthKm", desc: true } };
  const order = (await (await fetch(base + "/ds/search/results?limit=200&m=" + encodeURIComponent(JSON.stringify(m)))).json()).rows.map((r) => r.iri);
  await page.waitForFunction((iri) => document.querySelector("#records-table .tabulator-row a[data-iri]")?.dataset.iri === iri, order[0]);
  assert.equal(await page.locator("#records-table .tabulator-tableholder").evaluate((h) => h.scrollTop), 0);

  // The drawer's ↓ walks the loaded records, and past the last loaded one it loads the next
  // block and opens the 101st.
  await rows(page).first().locator("a[data-iri]").click();
  await page.locator("#records-position", { hasText: "1 of 162" }).waitFor();
  for (let n = 2; n <= 101; n++) {
    await page.click("#records-next");
    await page.locator("#records-position", { hasText: new RegExp("^" + n + " of 162$") }).waitFor();
  }
  assert.equal(new URL(page.url()).searchParams.get("iri"), order[100]);
  await footer(page, "1–162 of 162");
  await page.keyboard.press("Escape");

  // A filter starts again from the top too.
  await page.click("#records-add-filter-btn");
  await page.selectOption("#records-filter-key", { label: "maxSpeed" });
  await page.selectOption("#records-filter-op", { label: "=" });
  await page.fill("#records-filter-value", "80");
  await page.click("#records-filter-add");
  await footer(page, "1–100 of 150");
  assert.equal(await page.locator("#records-table .tabulator-tableholder").evaluate((h) => h.scrollTop), 0);
});

test("a press on ↓ or ↑ counts when the record arrives before the release (#1952)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).nth(1).locator("a[data-iri]").first().click();
  await page.locator("#records-tab-details").waitFor();
  const position = (n) => page.locator("#records-position", { hasText: new RegExp("^" + n + " of 12$") }).waitFor();
  await position(2);
  // Each record is read only once `arrive` is called.
  let arrive;
  await page.route("**/ds/describe?**", async (route) => {
    await new Promise((r) => { arrive = r; });
    await route.continue();
  });
  for (const [button, first, second] of [["#records-next", 3, 4], ["#records-prev", 3, 2]]) {
    arrive = null;
    await page.click(button);
    await position(first);
    while (!arrive) await page.waitForTimeout(10);
    const box = await page.locator(button).boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    arrive();
    await page.locator("#records-tab-details").waitFor();
    arrive = null;
    await page.mouse.up();
    await position(second);
    assert.equal(await page.evaluate(() => document.activeElement.id), button.slice(1), "the focus stays on the button");
    while (!arrive) await page.waitForTimeout(10);
    arrive();
    await page.locator("#records-tab-details").waitFor();
  }
});

test("an edit survives more rows loading, and is saved", async (t) => {
  const base = await serve();
  await more(base);
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator(".tabulator-row a[title$='#S01']").waitFor();
  await page.click("#records-edit-cells");
  await page.locator("#records-edit-cells[aria-pressed=true]").waitFor();
  const cell = () => page.locator(".tabulator-row", { has: page.locator(`a[title="${EX}S01"]`) }).locator('.tabulator-cell[tabulator-field="maxSpeed"]');
  await cell().dblclick();
  // A list or a single value, as the generated shapes see the key after the insert.
  await page.locator(".records-cell-editor input, .records-cell-editor textarea").first().fill("60");
  await page.keyboard.press("Enter");
  await page.locator(".records-pending-count", { hasText: "1 change in 1 record" }).waitFor();
  await scrollUntil(page, "1–162 of 162");
  await page.locator(".records-pending-count", { hasText: "1 change in 1 record" }).waitFor();
  await page.evaluate(() => { document.querySelector("#records-table .tabulator-tableholder").scrollTop = 0; });
  await page.waitForFunction(() => /Changed: 60/.test(document.querySelector('.tabulator-row .records-cell-changed')?.textContent || ""));
  await page.click("#records-save-cells");
  await page.click("#records-diff-save");
  await page.locator(".records-pending-note", { hasText: "Saved 1 record." }).waitFor();
  const r = await (await fetch(base + "/ds/api/v1/Section/" + encodeURIComponent(EX + "S01") + "?f=json")).json();
  assert.deepEqual([r.maxSpeed].flat(), [60]);
});

test("Pages instead of scrolling is a choice in the ⋯ menu, kept in the browser", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Section");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await rows(page).first().waitFor();
  await footer(page, "1–12 of 12");
  await page.click(".records-more summary");
  assert.equal(await page.isChecked("#records-paging"), false);
  await page.check("#records-paging");
  await page.locator("#records-table .tabulator-paginator").waitFor();
  assert.equal(await page.locator("#records-loaded").count(), 0);
  await page.reload();
  await page.locator("#records-table .tabulator-paginator").waitFor();
  await page.click(".records-more summary");
  assert.equal(await page.isChecked("#records-paging"), true);
  await page.uncheck("#records-paging");
  await footer(page, "1–12 of 12");
  assert.equal(await page.evaluate(() => localStorage.getItem("tripletrail-records-paging")), null);
});
