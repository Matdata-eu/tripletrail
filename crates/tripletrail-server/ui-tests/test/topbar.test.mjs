// The top bar's tabs at common screen widths (#365, #549): every tab is in the bar, whole and
// clickable, or in the More menu, and none lies under the search box. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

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
  const context = await browser.newContext({ viewport: { width, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  await page.goto(base + path);
  await page.locator('.topbar .tabs a[aria-current="page"]').waitFor({ state: "attached" });
  await page.evaluate(() => document.fonts.ready);
  return { context, page };
}

for (const width of [1280, 1366, 1440, 1536, 1600, 1920]) {
  test(`every top-bar tab can be reached at ${width} px`, async (t) => {
    const { context, page } = await open(width, "/$/ui/datasets");
    t.after(() => context.close());
    const r = await page.evaluate(() => {
      const box = (e) => e.getBoundingClientRect();
      const all = [...document.querySelectorAll(".topbar .tabs > a")];
      const inBar = all.filter((a) => getComputedStyle(a).display !== "none");
      const nav = document.querySelector(".topbar .tabs");
      const search = document.querySelector("#top-search");
      const more = [...document.querySelectorAll("#tabs-more-list a")].map((a) => a.textContent.trim());
      const blocked = inBar.flatMap((a) => {
        const b = box(a), x = b.left + b.width / 2, y = b.top + b.height / 2;
        const hit = document.elementFromPoint(x, y);
        const whole = b.left >= box(nav).left - 0.5 && b.right <= box(nav).right + 0.5;
        const clear = search.hidden || b.right <= box(search).left;
        return a.contains(hit) && whole && clear ? [] : [a.textContent.trim()];
      });
      return {
        names: all.map((a) => a.textContent.trim()),
        reach: [...inBar.map((a) => a.textContent.trim()), ...more],
        blocked,
        overflow: nav.scrollWidth > nav.clientWidth + 0.5,
        moreShown: !document.querySelector("#tabs-more").hidden,
        moreCount: more.length,
        pageWide: document.documentElement.scrollWidth > window.innerWidth,
      };
    });
    assert.ok(r.names.length >= 8, `the top bar has its tabs (${r.names.join(", ")})`);
    assert.deepEqual(r.blocked, [], `tabs cut off or under something at ${width} px`);
    assert.equal(r.overflow, false, "no tab is cut off at the end of the row");
    assert.deepEqual(r.reach, r.names, "each tab once, in the bar or in the More menu, in order");
    assert.equal(r.moreShown, r.moreCount > 0, "More shows only when tabs are in it");
    assert.equal(r.pageWide, false, "no sideways scroll of the page");
  });
}

test("the More menu opens, names the current page and goes to a page", async (t) => {
  const { context, page } = await open(1280, "/$/ui/server");
  t.after(() => context.close());
  const btn = page.locator("#tabs-more-btn");
  await btn.waitFor();
  assert.equal((await btn.textContent()).trim(), "Server", "the button names the current page in the menu");
  assert.equal(await btn.getAttribute("aria-expanded"), "false");
  await btn.click();
  const list = page.locator("#tabs-more-list");
  assert.equal(await list.isVisible(), true);
  assert.equal(await btn.getAttribute("aria-expanded"), "true");
  await page.keyboard.press("Escape");
  assert.equal(await list.isVisible(), false, "Escape closes it");
  await btn.press("ArrowDown");
  assert.equal(await list.isVisible(), true, "ArrowDown opens it");
  await list.locator("a").first().click();
  await page.waitForFunction(() => location.pathname !== "/$/ui/server");
  assert.equal(await list.isVisible(), false, "a pick closes it");
  assert.equal((await btn.textContent()).trim() === "Server", false, "the button follows the page");
});

test("narrow screens keep a row of tabs that scrolls, without the menu", async (t) => {
  const { context, page } = await open(600, "/$/ui/datasets");
  t.after(() => context.close());
  assert.equal(await page.locator("#tabs-more").isVisible(), false);
  assert.equal(await page.locator(".topbar .tabs > a.in-more").count(), 0);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);
});
