// The Records page on a phone (#803): a record picked in the grid, which the one-column layout
// draws under it, is scrolled into view, and its edit form's boxes end inside their card, at
// 320, 390 and 800 px, below the top bar; at 1440 px the record opens beside the grid as before. `TRIPLETRAIL_BIN`
// names the `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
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
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network], { stdio: ["ignore", "pipe", "pipe"] });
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
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

async function open(width, path) {
  const context = await browser.newContext({ viewport: { width, height: 844 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  return { context, page, errors };
}

/** Where the record card is in the window, and the right edges of the form's boxes and fieldsets. */
const measure = (page) => page.evaluate(() => {
  const card = document.querySelector("#records-record");
  const c = card.getBoundingClientRect();
  const boxes = [...card.querySelectorAll("input, select, textarea, fieldset")]
    .filter((e) => e.offsetParent)
    .map((e) => ({ what: e.id || e.tagName.toLowerCase(), right: e.getBoundingClientRect().right }));
  return {
    top: c.top, bottom: c.bottom, cardRight: c.right, innerHeight, innerWidth,
    atEnd: scrollY + innerHeight >= document.documentElement.scrollHeight - 1,
    // The top bar's bottom edge while it covers the window's top (sticky), else 0.
    bar: Math.max(0, document.querySelector(".topbar").getBoundingClientRect().bottom),
    scrollWidth: document.documentElement.scrollWidth, boxes,
  };
});

/** The card starts in the upper half of the window, or it ends in the window with the page
 *  scrolled as far as it goes. */
function inView(m, what) {
  const whole = m.top >= m.bar && m.bottom <= m.innerHeight + 1 && m.atEnd;
  assert.ok((m.top >= m.bar && m.top < m.innerHeight / 2) || whole,
    `${what} starts at ${m.top} px (top bar to ${m.bar}) and ends at ${m.bottom} px of ${m.innerHeight}`);
}

for (const width of [320, 390, 800, 1440]) {
  test(`Records at ${width} px: a picked record is in view, and its edit form fits its card`, async (t) => {
    const { context, page, errors } = await open(width, "/$/ui/records/ds?class=Station");
    t.after(async () => {
      await context.close();
      assert.deepEqual(errors, [], "errors on the page");
    });
    await page.locator("#records-count", { hasText: "10 records" }).waitFor();
    await page.locator("#records-table .tabulator-row a", { hasText: "Antwerp-Central" }).click();
    await page.locator(".records-record-head h2", { hasText: "Antwerp-Central" }).waitFor();
    let m = await measure(page);
    inView(m, "the record's card");
    await page.click("#records-edit");
    await page.locator(".records-record-head h2", { hasText: "Edit Antwerp-Central" }).waitFor();
    m = await measure(page);
    inView(m, "the edit form");
    assert.ok(m.boxes.length > 2, "the form's boxes");
    for (const b of m.boxes) {
      assert.ok(b.right <= m.cardRight + 0.5, `${b.what} ends at ${b.right} px, past the card's ${m.cardRight}`);
    }
    assert.ok(m.scrollWidth <= m.innerWidth, `the page is ${m.scrollWidth} px wide at ${m.innerWidth}`);
  });
}
