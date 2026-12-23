// The Records page on a phone (#803) and the edit form's reference boxes (#1053): a record picked in the grid, which the one-column layout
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
 *  scrolled as far as it goes; on a phone it covers the window. */
function inView(m, what) {
  // On a phone (760 px and less) the record's drawer covers the window (#1260).
  if (m.innerWidth <= 760) {
    assert.ok(m.top === 0 && Math.abs(m.bottom - m.innerHeight) <= 1, `${what} is at ${m.top}..${m.bottom} px of ${m.innerHeight}`);
    return;
  }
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

// The reference boxes of a record's edit form (#1053): `from` and `to` of a section end inside
// their Values fieldset and the card at 390, 1024 and 1440 px, as the text and number boxes do.
for (const width of [390, 1024, 1440]) {
  test(`Records at ${width} px: the edit form's reference boxes fit their fieldset`, async (t) => {
    const s02 = encodeURIComponent("https://example.org/rail#S02");
    const { context, page, errors } = await open(width, `/$/ui/records/ds?class=Section&iri=${s02}`);
    t.after(async () => {
      await context.close();
      assert.deepEqual(errors, [], "errors on the page");
    });
    await page.locator(".records-record-head h2").first().waitFor();
    await page.click("#records-edit");
    await page.locator("#records-edit-from-0").waitFor();
    const boxes = await page.evaluate(() => {
      const card = document.querySelector("#records-record").getBoundingClientRect();
      return [...document.querySelectorAll("#records-record input, #records-record select")]
        .filter((e) => e.offsetParent && e.closest("fieldset"))
        .map((e) => ({
          what: e.id || e.getAttribute("aria-label"),
          left: e.getBoundingClientRect().left,
          right: e.getBoundingClientRect().right,
          fieldset: e.closest("fieldset").getBoundingClientRect().right,
          card: card.right,
        }));
    });
    for (const id of ["records-edit-from-0", "records-edit-to-0"]) {
      assert.ok(boxes.some((b) => b.what === id), `no box ${id}`);
    }
    for (const b of boxes) {
      assert.ok(b.right <= b.fieldset + 0.5, `${b.what} ends at ${b.right} px, past its fieldset's ${b.fieldset}`);
      assert.ok(b.right <= b.card + 0.5, `${b.what} ends at ${b.right} px, past the card's ${b.card}`);
      // A reference box is not squeezed to nothing either.
      if (/^records-edit-(from|to)-/.test(b.what)) assert.ok(b.right - b.left >= 120, `${b.what} is ${b.right - b.left} px wide`);
    }
    const scroll = await page.evaluate(() => [document.documentElement.scrollWidth, innerWidth]);
    assert.ok(scroll[0] <= scroll[1], `the page is ${scroll[0]} px wide at ${scroll[1]}`);
  });
}

// The + Filter form is inside the window, on more lines when it must be, wherever its button is
// on the toolbar (#1578).
for (const width of [360, 390]) {
  test(`Records at ${width} px: the whole + Filter form is in the window, and it filters`, async (t) => {
    const { context, page, errors } = await open(width, "/$/ui/records/ds?class=Section");
    t.after(async () => {
      await context.close();
      assert.deepEqual(errors, [], "errors on the page");
    });
    const form = page.locator(".records-add-filter-form");
    const fits = async (what) => {
      const boxes = await form.evaluate((f) => [f, ...f.querySelectorAll("select, input, button")]
        .filter((e) => e.offsetParent).map((e) => ({ what: e.id || e.className, left: e.getBoundingClientRect().left, right: e.getBoundingClientRect().right })));
      for (const b of boxes) assert.ok(b.left >= 0 && b.right <= width, `${what}: ${b.what} is at ${b.left}..${b.right} px of ${width}`);
    };
    await page.locator(".tabulator-row").first().waitFor();
    await page.click("#records-add-filter-btn");
    for (const key of ["line", "from", "maxSpeed"]) { // a text, a link and a number
      await page.selectOption("#records-filter-key", key);
      await fits(key);
    }
    await page.fill("#records-filter-value", "fast");
    await page.click("#records-filter-add");
    assert.match(await form.innerText(), /maxSpeed takes/);
    await fits("the message");
    await page.selectOption("#records-filter-op", { label: "≥" });
    await page.fill("#records-filter-value", "120");
    // Tab goes on in the order of reading.
    await page.focus("#records-filter-key");
    const order = [];
    for (let i = 0; i < 3; i++) {
      await page.keyboard.press("Tab");
      order.push(await page.evaluate(() => document.activeElement.id));
    }
    assert.deepEqual(order, ["records-filter-op", "records-filter-value", "records-filter-add"]);
    if (process.env.SHOTS) await page.screenshot({ path: join(process.env.SHOTS, `${width}-filter.png`) });
    await page.click("#records-filter-add");
    await page.locator("#records-chips .records-chip").waitFor();
    assert.match(await page.locator("#records-chips .records-chip").innerText(), /maxSpeed ≥ 120/);
    // With a chip in front of it the button is elsewhere, and the form still fits.
    await page.click("#records-add-filter-btn");
    await page.selectOption("#records-filter-key", "maxSpeed");
    await fits("after a chip");
  });
}
