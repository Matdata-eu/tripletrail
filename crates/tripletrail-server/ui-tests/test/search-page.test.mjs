// The Search page's search-first layout (#1265): class tabs with counts, the search box, live
// results and filter chips, in Chromium, on the guide's sample network. `TRIPLETRAIL_BIN` names
// the `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

// require() also finds a Playwright installed globally (NODE_PATH), which import does not.
const { chromium } = createRequire(import.meta.url)("playwright");

const here = dirname(fileURLToPath(import.meta.url));
const workspace = join(here, "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");
const network = join(workspace, "docs", "guide", "data", "network.ttl");
const EX = "https://example.org/rail#";

let server;
let browser;
let base;

/** Starts `tripletrail serve` with a file (the sample network) on a free port, and waits until it is ready. */
async function start(file = network) {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", file], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  const address = await new Promise((resolve, reject) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) resolve(m[1]);
    };
    child.stdout.on("data", look);
    child.stderr.on("data", look);
    child.on("exit", (code) => reject(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 200; i++) {
    const r = await fetch(address + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  return { child, address };
}

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  ({ child: server, address: base } = await start());
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

/**
 * A page of a fresh browser context: wide enough for the top bar's search box, without the
 * first-visit tour, and reaching only the test's server (the map's base tiles are refused, so
 * the tests need no network). Errors thrown on the page fail the test.
 */
async function open(t, at = base) {
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(at) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

const count = (page) => page.locator("#sb-count");
const flat = async (loc) => (await loc.innerText()).replace(/\s+/g, " ").trim();
/** A link as today's page makes it: the model as JSON in `m`. */
const link = (m) => base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify(m));

test("Search: the page opens with the largest class's results, without a click", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/search/ds");
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  assert.equal(await page.locator("#sb-results tbody tr").count(), 12);
  // The classes are tabs with their counts, the largest first and selected.
  const tabs = page.locator("#sb-tabs [role=tab]");
  assert.deepEqual(await tabs.allInnerTexts().then((x) => x.map((s) => s.replace(/\s+/g, " "))), ["Section 12", "Station 10"]);
  assert.equal(await tabs.first().getAttribute("aria-selected"), "true");
  assert.equal(await count(page).getAttribute("aria-live"), "polite");
  // The search box has the focus, and no Search button or second dataset picker is left.
  assert.equal(await page.evaluate(() => document.activeElement.id), "sb-q");
  assert.equal(await page.locator("#sb-run, #search-ds").count(), 0);
  assert.match(await flat(page.locator(".sb-ds")), /in ds/);
  // Arrow keys move between the tabs, and the other class's results follow.
  await tabs.first().focus();
  await page.keyboard.press("ArrowRight");
  await count(page).filter({ hasText: "10 of 10 Station" }).waitFor();
  assert.equal(await tabs.nth(1).getAttribute("aria-selected"), "true");
  assert.equal(await page.evaluate(() => document.activeElement.textContent.replace(/\s+/g, " ")), "Station 10");
});

test("Search: typing narrows the results, and chips remove conditions", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station", where: [], show: [] }));
  await count(page).filter({ hasText: "10 of 10 Station" }).waitFor();
  await page.fill("#sb-q", "brussels");
  await count(page).filter({ hasText: "3 of 10 Station" }).waitFor();
  assert.equal(await flat(page.locator("#sb-chips")), "Name: “brussels” ×");
  assert.match(decodeURIComponent(page.url()), /"q":"brussels"/);
  // A ticked value of a facet shows as a chip too, with Clear all.
  await page.locator('.sb-facet[data-key="code"] .sb-fv', { hasText: "BXN" }).locator("input").check();
  await count(page).filter({ hasText: "1 of 10 Station" }).waitFor();
  await page.getByRole("button", { name: "Remove code is BXN" }).waitFor();
  // × on the text's chip: the box empties, the condition stays.
  await page.getByRole("button", { name: "Remove the search text" }).click();
  await count(page).filter({ hasText: "1 of 10 Station" }).waitFor();
  assert.equal(await page.inputValue("#sb-q"), "");
  await page.fill("#sb-q", "north");
  await page.getByRole("button", { name: "Clear all" }).click();
  await count(page).filter({ hasText: "10 of 10 Station" }).waitFor();
  assert.equal(await page.locator("#sb-chips .sb-chip").count(), 0);
  // Text no station has: said so, the chip stays.
  await page.fill("#sb-q", "zzz");
  await page.locator("#sb-results", { hasText: "No Station matches" }).waitFor();
  assert.equal(await page.locator("#sb-chips .sb-chip").count(), 1);
});

test("Search: a link made by the earlier page opens with the same results", async (t) => {
  const page = await open(t);
  // Today's page wrote the class, the conditions and the columns; maxSpeed > 200 is one section.
  await page.goto(link({ class: "Section", where: [{ key: "maxSpeed", op: "gt", value: "200" }], show: ["lengthKm"] }));
  await count(page).filter({ hasText: "1 of 12 Section" }).waitFor();
  assert.equal(await page.locator("#sb-results tbody tr").count(), 1);
  assert.match(await flat(page.locator("#sb-results tbody")), /S07/);
  assert.match(await flat(page.locator("#sb-chips")), /maxSpeed > 200/);
  assert.match(await flat(page.locator("#sb-results thead")), /lengthKm/i);
  // An "or" group reads as one chip.
  await page.goto(link({ class: "Station", where: [{ any: [{ key: "code", op: "is", value: "MEC" }, { key: "code", op: "is", value: "LV" }] }], show: [] }));
  await count(page).filter({ hasText: "2 of 10 Station" }).waitFor();
  assert.match(await flat(page.locator("#sb-chips")), /code is MEC or code is LV/);
});

test("Search: More (n) holds the smaller classes", async (t) => {
  const page = await open(t);
  const classes = ["A", "B", "C", "D", "E", "F"].map((id, i) => ({ id, title: "Class " + id, class: EX + id, count: 60 - i * 10, geometry: false, properties: [] }));
  await page.route(/\/ds\/search\/classes/, (route) => route.fulfill({ contentType: "application/json", body: JSON.stringify({ classes }) }));
  await page.route(/\/ds\/search\/results/, (route) => {
    const m = JSON.parse(new URL(route.request().url()).searchParams.get("m"));
    route.fulfill({ contentType: "application/json", body: JSON.stringify({ class: m.class, title: "Class " + m.class, count: 0, offset: 0, more: false, columns: [], sparql: "", rows: [] }) });
  });
  await page.goto(base + "/$/ui/search/ds");
  await count(page).filter({ hasText: "0 of 60 Class A" }).waitFor();
  assert.equal(await page.locator("#sb-tabs [role=tab]").count(), 4);
  await page.getByRole("button", { name: "More (2)" }).click();
  await page.getByRole("menuitem", { name: /Class F/ }).click();
  await count(page).filter({ hasText: "0 of 10 Class F" }).waitFor();
  // The class picked from More shows as a tab of its own.
  assert.equal(await page.locator("#sb-tabs [role=tab][aria-selected=true]").innerText().then((s) => s.replace(/\s+/g, " ")), "Class F 10");
  assert.match(await flat(page.locator("#sb-results")), /There is no Class F to show/);
});

test("Search: a later search wins over an older, slower answer", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station", where: [], show: [] }));
  await count(page).filter({ hasText: "10 of 10 Station" }).waitFor();
  let slow = null;
  await page.route(/\/ds\/search\/results/, async (route) => {
    if (decodeURIComponent(route.request().url()).includes('"q":"leu"')) {
      slow = new Promise((r) => setTimeout(r, 1500));
      await slow;
    }
    await route.continue().catch(() => {});
  });
  const first = page.waitForRequest((r) => decodeURIComponent(r.url()).includes('"q":"leu"'));
  await page.fill("#sb-q", "leu");
  await first;
  await page.fill("#sb-q", "mech");
  await count(page).filter({ hasText: "1 of 10 Station" }).waitFor();
  await slow;
  await page.waitForTimeout(300);
  assert.match(await flat(page.locator("#sb-results tbody")), /Mechelen/);
  assert.doesNotMatch(await flat(page.locator("#sb-results tbody")), /Leuven/);
});

test("Search: a dataset with no classes says so and links to the Datasets page", async (t) => {
  const page = await open(t);
  await page.route(/\/ds\/search\/classes/, (route) => route.fulfill({ contentType: "application/json", body: JSON.stringify({ classes: [] }) }));
  await page.goto(base + "/$/ui/search/ds");
  await page.locator("#sb-results", { hasText: "This dataset has no classes to search yet" }).waitFor();
  assert.equal(await page.getByRole("link", { name: "Add data on the Datasets page" }).getAttribute("href"), "/$/ui/datasets/ds");
});

test("Search: Download CSV has all matching rows, and says so when it cannot (#1789)", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "tt-search-csv-"));
  const file = join(dir, "many.ttl");
  const some = (cls, n) => Array.from({ length: n }, (_, i) => `<urn:${cls}${i}> a <${EX}${cls}> .`).join("\n");
  writeFileSync(file, some("Lamp", 300) + "\n" + some("Post", 10050) + "\n");
  const { child, address } = await start(file);
  t.after(() => { child.kill(); rmSync(dir, { recursive: true, force: true }); });
  const page = await open(t, address);
  const rows = async (cls, matches) => {
    await page.goto(address + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify({ class: cls, where: [], show: [] })));
    await count(page).filter({ hasText: matches }).waitFor();
    await page.locator("#sb-download summary").click();
    const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("menuitem", { name: "CSV" }).click()]);
    return readFileSync(await file.path(), "utf8").trim().split(/\r?\n/).length - 1;
  };
  assert.equal(await rows("Lamp", "300 of 300"), 300);
  assert.equal(await page.locator("#toasts .toast").count(), 0);
  assert.equal(await rows("Post", "10,050 of 10,050"), 10000);
  await page.locator("#toasts .toast", { hasText: "The file has the first 10,000 of 10,050 rows." }).waitFor();
});

test("Search: a server error shows with Retry", async (t) => {
  const page = await open(t);
  let fail = true;
  await page.route(/\/ds\/search\/results/, (route) => fail
    ? route.fulfill({ status: 500, contentType: "application/json", body: JSON.stringify({ error: "Something broke" }) })
    : route.continue());
  await page.goto(base + "/$/ui/search/ds");
  await page.locator("#sb-results [role=alert]").waitFor();
  fail = false;
  await page.getByRole("button", { name: "Retry" }).click();
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
});

test("Search: the Download and SPARQL menus open inside the results, also at the start of a line", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Station", where: [{ key: "label", op: "starts", value: "B" }], show: [] }));
  await count(page).filter({ hasText: "of 10 Station" }).waitFor();
  const first = [];
  for (let width = 900; width <= 1600; width += 20) {
    await page.setViewportSize({ width, height: 900 });
    for (const [id, item] of [["#sb-download", "CSV"], ["#sb-sparql-menu", "Open in Query"]]) {
      await page.locator(id + " summary").click();
      // Placed once the menu is open; every corner of the item can then be clicked.
      await page.waitForFunction(([id, item]) => {
        const b = [...document.querySelectorAll(id + " [role=menuitem]")].find((x) => x.textContent === item);
        const r = b.getBoundingClientRect();
        return [r.left + 2, (r.left + r.right) / 2, r.right - 2].every((x) => document.elementFromPoint(x, (r.top + r.bottom) / 2) === b);
      }, [id, item], { timeout: 3000 }).catch(() => assert.fail(`${item} is covered at ${width} px`));
      await page.keyboard.press("Escape");
    }
    if (await page.evaluate(() => {
      const left = (q) => document.querySelector(q).getBoundingClientRect().left;
      return left("#sb-download") - left("#sb-results") < 30;
    })) first.push(width);
  }
  assert.ok(first.length, "Download starts a line at some width");
  await page.setViewportSize({ width: first[0], height: 900 });
  await page.locator("#sb-download summary").click();
  const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("menuitem", { name: "CSV" }).click()]);
  assert.match(file.suggestedFilename(), /^Station\.csv$/);
});
