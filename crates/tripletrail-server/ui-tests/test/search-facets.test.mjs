// The Search page's facets (#1266): values with counts, ranges, other conditions and the
// narrow-screen Filters button, in Chromium, on the guide's sample network. `TRIPLETRAIL_BIN` names
// the `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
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

/** Starts `tripletrail serve` with the sample network on a free port, and waits until it is ready. */
async function start() {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network], {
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

const count = (page) => page.locator("#sb-count");
const flat = async (loc) => (await loc.innerText()).replace(/\s+/g, " ").trim();
const link = (m) => base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify(m));
const facet = (page, key) => page.locator(`.sb-facet[data-key="${key}"]`);
/** A facet's value row: its checkbox and its count. */
const value = (page, key, text) => facet(page, key).locator(".sb-fv", { hasText: text });
const n = async (row) => Number((await row.locator(".sb-fv-n").innerText()).replace(/\D/g, ""));
/** The model in the page's link. */
const model = (page) => JSON.parse(new URL(page.url()).searchParams.get("m"));

test("Facets: a tick narrows the results to its count, and the other facets' counts follow", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/search/ds");
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  const bxs = value(page, "from", "Brussels-South");
  await bxs.waitFor();
  const first = await n(bxs);
  assert.equal(first, 3);
  await bxs.locator("input").check();
  await count(page).filter({ hasText: `${first} of 12 Section` }).waitFor();
  // A second value of the same facet: either of them, and its count was what it adds.
  const mec = value(page, "from", "Mechelen");
  const second = await n(mec);
  await mec.locator("input").check();
  await count(page).filter({ hasText: `${first + second} of 12 Section` }).waitFor();
  assert.deepEqual(model(page).where, [{ any: [
    { key: "from", op: "is", value: "https://example.org/rail#BXS", label: "Brussels-South" },
    { key: "from", op: "is", value: "https://example.org/rail#MEC", label: "Mechelen" }] }]);
  // The from facet keeps every value (its own condition is left out of its counts); the line
  // facet counts only the five sections found.
  await page.waitForFunction(() => {
    const rows = [...document.querySelectorAll('.sb-facet[data-key="line"] .sb-fv-n')];
    return rows.length && rows.reduce((a, r) => a + Number(r.textContent || 0), 0) === 5;
  });
  assert.ok(await value(page, "from", "Namur").count(), "the from facet still lists the others");
  assert.match(await flat(page.locator("#sb-chips")), /from is Brussels-South or from is Mechelen/);
  // Unticking both gives every section again.
  await bxs.locator("input").uncheck();
  await mec.locator("input").uncheck();
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  assert.deepEqual(model(page).where, []);
});

test("Facets: a number range, yes or no, and the keyboard", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/search/ds");
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  // The fifth facet is folded at first.
  await facet(page, "maxSpeed").locator("summary").click();
  await page.fill('[aria-label="maxSpeed from"]', "200");
  await page.locator('[aria-label="maxSpeed from"]').press("Enter");
  await count(page).filter({ hasText: "1 of 12 Section" }).waitFor();
  assert.deepEqual(model(page).where, [{ key: "maxSpeed", op: "ge", value: "200" }]);
  await page.fill('[aria-label="maxSpeed from"]', "100");
  await page.fill('[aria-label="maxSpeed to"]', "130");
  await page.locator('[aria-label="maxSpeed to"]').press("Tab");
  await count(page).filter({ hasText: "3 of 12 Section" }).waitFor();
  assert.deepEqual(model(page).where, [{ key: "maxSpeed", op: "between", value: "100..130" }]);
  // Yes or no, ticked with the keyboard; the count is read with the value.
  const no = facet(page, "electrified").getByRole("checkbox", { name: /^no, 1 results$/ });
  await no.focus();
  await page.keyboard.press("Space");
  await count(page).filter({ hasText: "1 of 12 Section" }).waitFor();
  assert.deepEqual(model(page).where[1], { key: "electrified", op: "false" });
});

test("Facets: text that is no number is flagged at its box, and the results stay (#2268)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/search/ds");
  await facet(page, "maxSpeed").locator("summary").click();
  await page.fill('[aria-label="maxSpeed from"]', "200,0");
  await page.locator('[aria-label="maxSpeed from"]').press("Enter");
  await count(page).filter({ hasText: "1 of 12 Section" }).waitFor();
  assert.match(await flat(page.locator("#sb-chips")), /200\.0/);
  const to = page.locator('[aria-label="maxSpeed to"]');
  await to.fill("fast");
  await to.press("Enter");
  await facet(page, "maxSpeed").getByText("“fast” is not one").waitFor();
  assert.equal(await to.getAttribute("aria-invalid"), "true");
  await page.waitForTimeout(400);
  assert.match(await flat(count(page)), /^1 of 12 Section/);
  assert.equal(await page.locator("#sb-results .error, .sb-facet-values .error").count(), 0);
  assert.deepEqual(model(page).where, [{ key: "maxSpeed", op: "ge", value: "200.0" }]);
  await to.fill("350");
  await to.press("Enter");
  await page.locator(".sb-misread").waitFor({ state: "detached" });
  // A condition: flagged once it is left, and asked when it is a number.
  await page.goto(link({ class: "Section", where: [{ key: "maxSpeed", op: "gt", value: "x" }] }));
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  const value = page.locator("#sb-builder .sb-row input.sb-value");
  await page.locator("#sb-builder .sb-misread", { hasText: "“x” is not one" }).waitFor();
  await value.fill("160,5");
  await page.locator(".sb-misread").waitFor({ state: "detached" });
  await count(page).filter({ hasText: "1 of 12 Section" }).waitFor();
});

test("Facets: an old link round-trips; what no facet shows stays an editable condition", async (t) => {
  const page = await open(t);
  const where = [
    { key: "line", op: "contains", value: "2" },
    { any: [{ key: "from", op: "is", value: "https://example.org/rail#BXN" }, { key: "maxSpeed", op: "eq", value: "300" }] },
    { key: "maxSpeed", op: "between", value: "100..200" },
  ];
  await page.goto(link({ class: "Section", where, show: ["lengthKm"] }));
  await count(page).filter({ hasText: "1 of 12 Section" }).waitFor();
  assert.deepEqual(model(page).where, where);
  // The range is in its facet; the other two are rows under Other conditions.
  assert.equal(await page.inputValue('[aria-label="maxSpeed from"]'), "100");
  assert.equal(await page.inputValue('[aria-label="maxSpeed to"]'), "200");
  assert.equal(await page.locator("#sb-builder .sb-row").count(), 3);
  // Editing one of them still works.
  await page.locator("#sb-builder .sb-row input.sb-value").first().fill("x");
  await count(page).filter({ hasText: "0 of 12 Section" }).waitFor();
  assert.equal(model(page).where[0].value, "x");
  // The column a link shows is kept by the results.
  assert.deepEqual(model(page).show, ["lengthKm"]);
  assert.match(await flat(page.locator("#sb-results .sb-columns summary")), /Columns \(1\)/);
});

test("Facets: Filter properties finds a facet, and a folded facet asks nothing until it opens", async (t) => {
  const page = await open(t);
  const asked = [];
  page.on("request", (r) => { if (r.url().includes("/search/values")) asked.push(new URL(r.url()).searchParams.get("key")); });
  await page.goto(base + "/$/ui/search/ds");
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  await value(page, "from", "Brussels-South").waitFor();
  assert.equal(await facet(page, "to").getAttribute("open"), null);
  assert.ok(!asked.includes("to"), "the folded facet was not asked");
  await page.fill("#sb-facet-find", "to");
  assert.deepEqual(await page.locator("#sb-facet-list .sb-facet").evaluateAll((x) => x.map((d) => d.dataset.key)), ["to"]);
  await facet(page, "to").locator("summary").click();
  await value(page, "to", "Antwerp-Central").waitFor();
  assert.ok(asked.includes("to"));
});

test("Facets: on a narrow screen they fold into a Filters (n) button", async (t) => {
  const page = await open(t);
  await page.setViewportSize({ width: 600, height: 900 });
  await page.goto(link({ class: "Section", where: [{ key: "maxSpeed", op: "ge", value: "200" }], show: [] }));
  await count(page).filter({ hasText: "1 of 12 Section" }).waitFor();
  const btn = page.locator("#sb-filters-btn");
  assert.equal(await btn.innerText(), "Filters (1)");
  assert.equal(await page.locator("#sb-facets").isVisible(), false);
  await btn.click();
  assert.equal(await page.locator("#sb-facets").isVisible(), true);
  assert.equal(await btn.getAttribute("aria-expanded"), "true");
});

test("Facets: a number facet's bar chart counts the values, follows the other filters and sets the range (#1270)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/search/ds");
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  await facet(page, "maxSpeed").locator("summary").click();
  const bars = facet(page, "maxSpeed").locator(".sb-bar");
  await bars.first().waitFor();
  assert.equal(await bars.count(), 12);
  const counts = async () => (await bars.evaluateAll((x) => x.map((b) => b.getAttribute("aria-label")))).map((l) => Number(/: (\d+) results$/.exec(l)[1]));
  assert.equal((await counts()).reduce((a, b) => a + b, 0), 12);
  assert.match(await facet(page, "maxSpeed").locator(".sb-bars-axis").innerText(), /50\s+300/);
  // The other filters narrow the bars: only the section that is not electrified.
  await facet(page, "electrified").getByRole("checkbox", { name: /^no, 1 results$/ }).check();
  await count(page).filter({ hasText: "1 of 12 Section" }).waitFor();
  await page.waitForFunction(() => [...document.querySelectorAll('.sb-facet[data-key="maxSpeed"] .sb-bar')]
    .reduce((a, b) => a + Number(/: (\d+) results$/.exec(b.getAttribute("aria-label"))[1]), 0) === 1);
  await facet(page, "electrified").getByRole("checkbox", { name: /^no/ }).uncheck();
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  await page.waitForFunction(() => [...document.querySelectorAll('.sb-facet[data-key="maxSpeed"] .sb-bar')]
    .reduce((a, b) => a + Number(/: (\d+) results$/.exec(b.getAttribute("aria-label"))[1]), 0) === 12);
  // A bar by keyboard: its range, between its ends, and it is highlighted.
  const fourth = bars.nth(4);
  const [from, to] = /^([\d.,]+)–([\d.,]+):/.exec(await fourth.getAttribute("aria-label")).slice(1).map((x) => x.replace(/,/g, ""));
  await fourth.focus();
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelector('.sb-facet[data-key="maxSpeed"] .sb-bar.on'));
  assert.deepEqual(model(page).where, [{ key: "maxSpeed", op: "between", value: `${Number(from)}..${Number(to)}` }]);
  assert.equal(await page.inputValue('[aria-label="maxSpeed from"]'), String(Number(from)));
  assert.equal(await facet(page, "maxSpeed").locator(".sb-bar.on").count(), 1);
  // Dragging from a middle bar to the last: from that bar up, the top left open.
  const box = async (i) => bars.nth(i).boundingBox();
  const a = await box(6), z = await box(11);
  await page.mouse.move(a.x + a.width / 2, a.y + a.height - 2);
  await page.mouse.down();
  await page.mouse.move(z.x + z.width / 2, z.y + z.height - 2, { steps: 6 });
  await page.mouse.up();
  const start = Number(/^([\d.,]+)–/.exec(await bars.nth(6).getAttribute("aria-label"))[1].replace(/,/g, ""));
  await page.waitForFunction((v) => JSON.parse(new URL(location.href).searchParams.get("m")).where[0]?.value === v, String(start));
  assert.deepEqual(model(page).where, [{ key: "maxSpeed", op: "ge", value: String(start) }]);
  assert.equal(await page.inputValue('[aria-label="maxSpeed to"]'), "");
});

// Last: it adds a class to the dataset the other tests count.
test("Facets: a year has a range with bars, and Records filters it as a number (#1777)", async (t) => {
  const r = await fetch(base + "/ds/update", {
    method: "POST",
    headers: { "Content-Type": "application/sparql-update" },
    body: `PREFIX ex: <http://example.org/> PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
      INSERT DATA { ex:p1 a ex:Painting ; ex:year "1650"^^xsd:gYear . ex:p2 a ex:Painting ; ex:year "1920"^^xsd:gYear .
                    ex:p3 a ex:Painting ; ex:year "1921"^^xsd:gYear . }`,
  });
  assert.ok(r.ok, await r.text());
  const page = await open(t);
  await page.goto(link({ class: "Painting", where: [], show: ["year"] }));
  await count(page).filter({ hasText: "3 of 3 Painting" }).waitFor();
  const bars = facet(page, "year").locator(".sb-bar");
  await bars.first().waitFor();
  // Years without a thousands separator.
  assert.match(await facet(page, "year").locator(".sb-bars-axis").innerText(), /1650\s+1921/);
  await page.fill('[aria-label="year from"]', "1900");
  await page.locator('[aria-label="year from"]').press("Enter");
  await count(page).filter({ hasText: "2 of 3 Painting" }).waitFor();
  assert.deepEqual(model(page).where, [{ key: "year", op: "ge", value: "1900" }]);
  await page.fill('[aria-label="year to"]', "1920");
  await page.locator('[aria-label="year to"]').press("Enter");
  await count(page).filter({ hasText: "1 of 3 Painting" }).waitFor();
  await page.goto(base + "/$/ui/records/ds?class=Painting&f=" + encodeURIComponent("year gt 1900"));
  await page.locator("#records-chips", { hasText: "year > 1900" }).waitFor();
  await page.locator("#records-count", { hasText: "2 of 3 records" }).waitFor();
});
