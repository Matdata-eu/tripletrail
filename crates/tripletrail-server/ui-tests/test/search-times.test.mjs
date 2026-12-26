// Dates, durations and clock times on the Search and Records pages: the from and until boxes take
// whole days and a time of day (#2214, #2215), and durations and clock times have a range (#2266).
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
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

const CALLS = `@prefix ex: <http://example.org/> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:a a ex:Call ; rdfs:label "A" ; ex:eta "2026-12-26T20:00:00Z"^^xsd:dateTime ; ex:booked "2026-12-01"^^xsd:date ;
  ex:stay "PT25H10M"^^xsd:dayTimeDuration ; ex:gate "06:30:00"^^xsd:time .
ex:b a ex:Call ; rdfs:label "B" ; ex:eta "2026-12-27T05:00:00Z"^^xsd:dateTime ; ex:booked "2026-12-02"^^xsd:date ;
  ex:stay "PT9H"^^xsd:dayTimeDuration ; ex:gate "07:30:00"^^xsd:time .
ex:c a ex:Call ; rdfs:label "C" ; ex:eta "2026-12-27T13:00:00Z"^^xsd:dateTime ; ex:booked "2026-12-02"^^xsd:date ;
  ex:stay "PT90M"^^xsd:dayTimeDuration ; ex:gate "18:00:00"^^xsd:time .
ex:d a ex:Call ; rdfs:label "D" ; ex:eta "2026-12-28T00:00:00Z"^^xsd:dateTime ; ex:booked "2026-12-03"^^xsd:date ;
  ex:stay "P1D"^^xsd:dayTimeDuration ; ex:gate "23:15:00"^^xsd:time .
`;

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "ui-search-times-"));
  const data = join(dir, "calls.ttl");
  writeFileSync(data, CALLS);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", data], { stdio: ["ignore", "pipe", "pipe"] });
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
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
  rmSync(dir, { recursive: true, force: true });
});

async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

const search = (m) => base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify(m));
const facet = (page, key) => page.locator(`.sb-facet[data-key="${key}"]`);
const flat = async (loc) => (await loc.innerText()).replace(/\s+/g, " ").trim();
const found = (page, n) => page.locator("#sb-count").filter({ hasText: `${n} of 4 Call` }).waitFor();
const where = (page) => JSON.parse(new URL(page.url()).searchParams.get("m")).where;
/** The facet of `key`, unfolded. */
async function unfolded(page, key) {
  const f = facet(page, key);
  await f.waitFor();
  if (!(await f.evaluate((d) => d.open))) await f.locator("summary").click();
  return f;
}

test("Search: the same day in both boxes finds that day, and a time of day narrows it", async (t) => {
  const page = await open(t);
  await page.goto(search({ class: "Call", where: [], show: ["eta"] }));
  await found(page, 4);
  const eta = await unfolded(page, "eta");
  await eta.getByLabel("eta from", { exact: true }).fill("2026-12-27");
  await found(page, 3);
  await eta.getByLabel("eta until", { exact: true }).fill("2026-12-27");
  await found(page, 2);
  assert.deepEqual(where(page), [{ key: "eta", op: "from", value: "2026-12-27" }, { key: "eta", op: "until", value: "2026-12-27" }]);
  assert.match(await flat(page.locator("#sb-chips")), /eta from 2026-12-27.*eta until 2026-12-27/);
  await eta.getByLabel("eta from, time").fill("06:00");
  await found(page, 1);
  assert.equal(where(page)[0].value, "2026-12-27T06:00");
  // The boxes show what the link says.
  await page.reload();
  await found(page, 1);
  assert.equal(await (await unfolded(page, "eta")).getByLabel("eta from, time").inputValue(), "06:00");
  // A property of days alone has no box for a time.
  const booked = await unfolded(page, "booked");
  assert.equal(await booked.locator("input").count(), 2);
});

test("Search: durations and clock times have from and to, and sort by value", async (t) => {
  const page = await open(t);
  await page.goto(search({ class: "Call", where: [], show: ["stay", "gate"], sort: { key: "stay", desc: false } }));
  await found(page, 4);
  assert.deepEqual(await page.locator("#sb-results tbody .sb-row-first").allInnerTexts(), ["C", "B", "D", "A"]);
  const stay = await unfolded(page, "stay");
  await stay.getByLabel("stay from").fill("PT24H");
  await stay.getByLabel("stay from").press("Tab");
  await found(page, 2);
  const gate = await unfolded(page, "gate");
  await gate.getByLabel("gate to").fill("07:30");
  await gate.getByLabel("gate to").press("Tab");
  await found(page, 1);
  assert.deepEqual(where(page), [{ key: "stay", op: "ge", value: "PT24H" }, { key: "gate", op: "le", value: "07:30" }]);
});

test("Records: the filter's list says whether the day itself is included", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/records?ds=ds&class=Call");
  await page.locator(".tabulator-row").first().waitFor();
  assert.equal(await page.locator(".tabulator-row").count(), 4);
  await page.click("#records-add-filter-btn");
  await page.selectOption("#records-filter-key", "eta");
  assert.deepEqual((await page.locator("#records-filter-op option").allInnerTexts()).slice(0, 5),
    ["on", "from (included)", "until (included)", "before (not included)", "after (not included)"]);
  await page.selectOption("#records-filter-op", "until");
  await page.fill("#records-filter-value", "2026-12-27");
  await page.click("#records-filter-add");
  await page.waitForFunction(() => document.querySelectorAll(".tabulator-row").length === 3);
});
