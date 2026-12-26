// A class whose geometry comes through a link (#1378): each mast stands on a section and is
// drawn with the section's geometry. The link is a reference like any other: a column and a
// + Filter entry on Records, a facet on Search; and Search has the Map view the Map page's layer
// gives. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).
import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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
// The guide's sample network and six masts: four on S02, two on S05.
const dir = mkdtempSync(join(tmpdir(), "ui-geometry-link-"));
const data = join(dir, "data.ttl");
writeFileSync(data, readFileSync(join(workspace, "docs", "guide", "data", "network.ttl"), "utf8") +
  ["S02", "S02", "S02", "S02", "S05", "S05"].map((s, i) =>
    `ex:M${i} a ex:Mast ; rdfs:label "Mast ${i}" ; ex:heightM ${i + 8} ; ex:onSection ex:${s} .`).join("\n") + `
ex:R1 a ex:Room ; rdfs:label "Room 1" ; geo:hasGeometry [ a geo:Geometry ; geo:asWKT "POINT(4.4 50.9)"^^geo:wktLiteral ] .
ex:P1 a ex:Pump ; rdfs:label "Pump 1" ; ex:hasLocation ex:R1 .
ex:B1 a ex:Boiler ; rdfs:label "Boiler 1" ; ex:hasLocation ex:R1 .
ex:W1 a ex:WorkOrder ; rdfs:label "Job 1" ; ex:onEquipment ex:P1 .
ex:W2 a ex:WorkOrder ; rdfs:label "Job 2" ; ex:onEquipment ex:B1 .
`);

let server;
let browser;
let base;
before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", data],
    { stdio: ["ignore", "pipe", "pipe"] });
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
  if (server) {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  }
  rmSync(dir, { recursive: true, force: true });
});

/** A page reaching only the test's server; errors thrown on it fail the test. */
async function open(t, path) {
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
  await page.goto(base + path);
  return page;
}

test("Records: the link to the section is a column and a filter (#1378)", async (t) => {
  const page = await open(t, "/$/ui/records/ds?class=Mast");
  await page.locator(".tabulator-row a[title$='#M0']").waitFor();
  await page.locator('#records-table .tabulator-col[tabulator-field="onSection"]').waitFor();
  await page.click("#records-add-filter-btn");
  const keys = await page.locator("#records-filter-key option").allInnerTexts();
  assert.ok(keys.includes("onSection"), `onSection in ${keys}`);
});

test("Search: the link is a facet, and the masts are drawn on the Map view (#1378)", async (t) => {
  const page = await open(t, "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify({ class: "Mast" })));
  await page.locator("#sb-count").filter({ hasText: "6 of 6 Mast" }).waitFor();
  const facet = page.locator('.sb-facet[data-key="onSection"]');
  await facet.waitFor();
  // Ticking a section keeps its masts.
  await facet.locator(".sb-fv", { hasText: "S02" }).getByRole("checkbox").check();
  await page.locator("#sb-count").filter({ hasText: "4 of 6 Mast" }).waitFor();
  assert.deepEqual(await page.getByRole("radio").allInnerTexts(), ["Table", "Cards", "Map"]);
  await page.getByRole("radio", { name: "Map" }).click();
  await page.locator(".sb-map[data-drawn='4']").waitFor();
  assert.equal(await page.locator(".sb-maplist li").count(), 4);
});

test("A link to records of several classes on the way to the geometry is a column, a facet and a field (#2208)", async (t) => {
  const page = await open(t, "/$/ui/records/ds?class=WorkOrder");
  const cell = (id) => page.locator(".tabulator-row", { has: page.locator(`a[title$='#${id}']`) }).locator('.tabulator-cell[tabulator-field="onEquipment"]');
  await cell("W1").getByText("Pump 1").waitFor();
  await cell("W2").getByText("Boiler 1").waitFor();
  // The form: the equipment by its name, and another found by name in any class.
  await page.goto(base + "/$/ui/records/ds?class=WorkOrder&iri=" + encodeURIComponent("https://example.org/rail#W1"));
  await page.click("#records-edit");
  const box = page.locator("#records-edit-onEquipment-0");
  await box.waitFor();
  assert.equal(await box.inputValue(), "Pump 1");
  await box.fill("Boiler 1");
  await box.blur();
  const sent = page.waitForRequest((r) => r.method() === "PATCH" && !r.url().includes("dry=true"));
  await page.click("#records-save");
  assert.match(JSON.stringify((await sent).postDataJSON()), /^\{"onEquipment":\[?"https:\/\/example\.org\/rail#B1"\]?\}$/);
  await page.goto(base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify({ class: "WorkOrder" })));
  await page.locator('.sb-facet[data-key="onEquipment"] .sb-fv', { hasText: "Boiler 1" }).waitFor();
  await page.getByRole("radio", { name: "Map" }).click();
  await page.locator(".sb-map[data-drawn='2']").waitFor();
});
