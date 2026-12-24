// The Search page's Map view (#1288): the results on a map beside their list, only for classes
// with geometry, and Open on the Map page with the same filters, in Chromium. `TRIPLETRAIL_BIN`
// names the `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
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
// The guide's sample network and 120 made-up poles, enough to page through.
const network = join(mkdtempSync(join(tmpdir(), "tt-map-")), "data.ttl");
writeFileSync(network, readFileSync(join(workspace, "docs", "guide", "data", "network.ttl"), "utf8") +
  Array.from({ length: 120 }, (_, i) => `ex:P${String(i).padStart(3, "0")} a ex:Pole ; rdfs:label "Pole ${String(i).padStart(3, "0")}" ; ex:height ${i % 7} .`).join("\n") +
  // Roads that each also have a narrower class: the map draws those, not Road (#1728).
  Array.from({ length: 12 }, (_, i) => `\nex:road${i} a ex:Road, ex:${i % 2 ? "Motorway" : "LocalRoad"} ; rdfs:label "Road ${i}" ; ex:lanes ${1 + (i % 4)} ;
    geo:hasGeometry [ geo:asWKT "LINESTRING(${4 + i / 100} 50.8, ${4 + i / 100} 50.9)"^^geo:wktLiteral ] .`).join("") + "\n");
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
/** A link as today's page makes it: the model as JSON in `m`. */
const link = (m) => base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify(m));


const model = async (page) => JSON.parse(new URL(page.url()).searchParams.get("m"));

test("Map view: only for classes with geometry, and the link keeps it", async (t) => {
  const page = await open(t);
  await page.goto(link({ class: "Pole" }));
  await count(page).filter({ hasText: "120 of 120 Pole" }).waitFor();
  assert.deepEqual(await page.getByRole("radio").allInnerTexts(), ["Table", "Cards"]);
  assert.equal(await page.locator("#sb-map-page").count(), 0);
  // A link asking for the map of a class without geometry shows the table.
  await page.goto(link({ class: "Pole", view: "map" }));
  await page.locator("#sb-results tbody tr").first().waitFor();
  await page.goto(link({ class: "Section" }));
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  await page.getByRole("radio", { name: "Map" }).click();
  await page.locator(".sb-map[data-drawn='12']").waitFor();
  assert.equal(await page.locator(".sb-maplist li").count(), 12);
  assert.equal((await model(page)).view, "map");
  // Hovering a result lights up its feature.
  await page.locator(".sb-maplist li").nth(3).hover();
  await page.locator(".sb-map[data-lit='3']").waitFor();
  await page.reload();
  await page.locator(".sb-map[data-drawn='12']").waitFor();
  assert.equal(await page.getByRole("radio", { name: "Map" }).getAttribute("aria-checked"), "true");
  // The table's Open in has the Map page's view of each result.
  await page.getByRole("radio", { name: "Table" }).click();
  assert.match(await page.locator("#sb-results tbody tr .sb-open a", { hasText: "Map" }).first().getAttribute("href"), /\/map\/ds\?feature=https%3A/);
});

test("Map view: the same rows as the table, and Open on the Map page carries the filters", async (t) => {
  const page = await open(t);
  const where = [
    { any: [{ key: "maxSpeed", op: "is", value: "160" }, { key: "maxSpeed", op: "is", value: "120" }] },
    { key: "lengthKm", op: "between", value: "20..60" },
  ];
  await page.goto(link({ class: "Section", where, view: "map" }));
  await count(page).filter({ hasText: "9 of 12 Section" }).waitFor();
  await page.locator(".sb-map[data-drawn='9']").waitFor();
  const onMap = await page.locator(".sb-maplist li").allInnerTexts();
  await page.getByRole("radio", { name: "Table" }).click();
  assert.deepEqual(await page.locator("#sb-results tbody th.name a").allInnerTexts(), onMap);
  const to = page.locator("#sb-map-page");
  await page.waitForFunction(() => document.getElementById("sb-map-page").getAttribute("href").includes("?"));
  const q = new URL(await to.getAttribute("href"), base).searchParams;
  assert.deepEqual(q.getAll("Section.maxSpeed"), ["160", "120"]);
  assert.equal(q.get("Section.lengthKm.min"), "20");
  assert.equal(q.get("Section.lengthKm.max"), "60");
  assert.equal(q.get("hide"), "LocalRoad,Motorway,Station");
  assert.equal(await page.locator(".sb-map-left").innerText(), "");
  // The Map page opens with those filters: the same 9 sections.
  await to.click();
  await page.waitForURL(/\/map\/ds\?/);
  assert.equal(new URL(page.url()).searchParams.get("Section.lengthKm.min"), "20");
  // A condition the Map page cannot say is named beside the link.
  await page.goto(link({ class: "Section", q: "S0" }));
  await count(page).filter({ hasText: "9 of 12 Section" }).waitFor();
  await page.locator(".sb-map-left", { hasText: `The Map page can't filter by this, so it shows more: the name search "S0"` }).waitFor();
  // Two values of a link the Map page has no filter for: what happens, then what it can't say,
  // and the note describes the link (#1380).
  await page.goto(link({ class: "Section", where: [{ any: [
    { key: "from", op: "is", value: EX + "BXS", label: "Brussels-South" },
    { key: "from", op: "is", value: EX + "MEC", label: "Mechelen" }] }] }));
  const note = page.locator(".sb-map-left", { hasText: "The Map page" });
  await note.waitFor();
  assert.equal(await note.innerText(), "The Map page can't filter by this, so it shows more: from is Brussels-South or from is Mechelen");
  assert.equal(await page.locator("#sb-map-page").getAttribute("aria-describedby"), await note.getAttribute("id"));
});

test("Open on the Map page: a class drawn under its narrower classes shows their layers (#1728)", async (t) => {
  const page = await open(t);
  const refused = [];
  page.on("response", (r) => { if (r.status() >= 400) refused.push(r.status() + " " + new URL(r.url()).pathname); });
  await page.goto(link({ class: "Road", where: [{ key: "lanes", op: "is", value: "2" }] }));
  await count(page).filter({ hasText: "3 of 12 Road" }).waitFor();
  const note = page.locator(".sb-map-left", { hasText: "The Map page shows Road as" });
  await note.waitFor();
  assert.equal(await note.innerText(), "The Map page shows Road as LocalRoad and Motorway.");
  assert.deepEqual(refused, []);
  await page.click("#sb-map-page");
  await page.waitForURL(/\/map\/ds\?/);
  const q = new URL(page.url()).searchParams;
  assert.equal(q.get("hide"), "Section,Station");
  assert.deepEqual([q.get("LocalRoad.lanes"), q.get("Motorway.lanes")], ["2", "2"]);
});
