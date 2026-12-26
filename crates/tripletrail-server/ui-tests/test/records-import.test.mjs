// Records' CSV import in three steps (#1155, #1494): File shows what was read, Columns maps the
// file's columns to the class's keys, Review checks every row by itself and writes nothing, and
// Import writes them in one transaction. Rows that need a fix can be skipped and downloaded;
// Show them in the grid keeps the grid to the imported records. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
// axe-core's rules of WCAG 2.0 and 2.1, levels A and AA (MPL-2.0, test-only, unmodified).
const axe = require("@axe-core/playwright");
const AxeBuilder = axe.AxeBuilder ?? axe.default;
const AXE_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"];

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

/** A server on the guide's network in a store of its own; its base URL and folder. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-import-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
    { stdio: ["ignore", "pipe", "pipe"] });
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
  return { base, dir };
}

async function labels(base) {
  const q = "SELECT ?l WHERE { ?s a <https://example.org/rail#Station> ; <http://www.w3.org/2000/01/rdf-schema#label> ?l } ORDER BY ?l";
  const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(q), { headers: { Accept: "application/sparql-results+json" } });
  return (await r.json()).results.bindings.map((b) => b.l.value);
}

async function open(t, base, cls, viewport = { width: 1440, height: 900 }) {
  const context = await browser.newContext({ viewport, acceptDownloads: true });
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
  await page.goto(base + "/$/ui/records/ds?class=" + cls);
  return page;
}

/** Opens Import CSV… with `csv` as the file; the dialog. */
async function importFile(page, dir, csv) {
  await page.click(".records-more summary");
  await page.click("#records-import");
  const file = join(dir, "rows.csv");
  writeFileSync(file, csv);
  await page.setInputFiles("#records-import-file", file);
  await page.locator("#records-import-read").waitFor();
  return page.getByRole("dialog", { name: /Import records into/ });
}

const axeOn = async (page) => {
  const { violations } = await new AxeBuilder({ page }).include(".records-import").withTags(AXE_TAGS).analyze();
  assert.deepEqual(violations.map((v) => `${v.id}: ${v.help} ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`), [], "axe on the import");
};

test("a CSV is read, matched, reviewed by itself, then imported into the class shown (#1494)", async (t) => {
  const { base, dir } = await serve();
  const page = await open(t, base, "Station");
  const before = await labels(base);
  // `Label` and `ID` match by name; `Short` is matched by hand to code.
  const dialog = await importFile(page, dir, "ID;Label;Short\nhttps://example.org/rail#LV;;LVN\nhttps://example.org/rail#HAL;Halle;HAL\n;Vilvoorde;VV\n");
  assert.equal(await page.textContent("#records-import-read"), "3 rows · 3 columns · separated by semicolons · 101 B");
  assert.equal(await page.locator("#records-import-preview tbody tr").count(), 3);
  await axeOn(page);
  await page.click("#records-import-next");
  assert.equal(await page.inputValue("#records-import-col-0"), "id");
  assert.equal(await page.inputValue("#records-import-col-1"), "label");
  assert.equal(await page.inputValue("#records-import-col-2"), "");
  assert.equal(await page.inputValue("#records-import-by"), "id");
  const short = page.locator("#records-import-columns tbody tr").nth(2);
  assert.equal(await short.locator("td").nth(1).innerText(), "LVN, HAL, VV");
  assert.equal(await short.locator("td").nth(3).innerText(), "No key in the shapes");
  await page.selectOption("#records-import-col-2", "code");
  assert.equal(await page.locator("#records-import-columns tbody tr").nth(2).locator("td").nth(3).innerText(), "Chosen by you");
  assert.match(await page.locator("#records-import-columns tbody tr").nth(2).innerText(), /text/);
  await axeOn(page);
  // Review checks by itself: no Check button, nothing written.
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
  assert.deepEqual(await labels(base), before, "the review writes nothing");
  const chips = await dialog.getByRole("group", { name: "Show rows" }).getByRole("button").allInnerTexts();
  assert.deepEqual(chips, ["All 3", "New 2", "Changed 1", "Needs a fix 0", "Breaks a shape 0"]);
  const lv = page.locator('#records-import-rows tr[data-line="2"]');
  assert.match(await lv.innerText(), /Change\s+LV\s+Leuven\s+LV → LVN/);
  assert.match(await page.locator('#records-import-rows tr[data-line="4"]').innerText(), /New\s+new\s+Vilvoorde\s+VV/);
  await dialog.getByRole("button", { name: /^Changed/ }).click();
  assert.equal(await page.locator("#records-import-rows tr.ri-row").count(), 1);
  await axeOn(page);
  assert.equal(await page.textContent("#records-import-next"), "Import 3 records");
  await page.click("#records-import-next");
  await page.locator("#records-import-done").waitFor();
  assert.equal(await page.textContent("#records-import-done"), "3 records imported");
  const after = await labels(base);
  assert.deepEqual(after, [...before, "Halle", "Vilvoorde"].sort());
  const leuven = await (await fetch(base + "/ds/api/v1/Station/" + encodeURIComponent("https://example.org/rail#LV"))).json();
  assert.equal(leuven.code, "LVN");
  assert.equal(leuven.label, "Leuven", "an empty cell leaves the key as it was");
  // Show them in the grid: the grid keeps to the three, until the chip is removed.
  await page.click("#records-import-show");
  await page.locator("#records-imported-chip").waitFor();
  // The grid draws its rows again while it fits their columns, so count and read them in one step.
  await page.waitForFunction((names) => {
    const rows = [...document.querySelectorAll("#records-grid .tabulator-row")].map((r) => r.innerText);
    return rows.length === 3 && names.every((name) => rows.some((text) => text.includes(name)));
  }, ["Leuven", "Halle", "Vilvoorde"]);
  await page.click("#records-imported-chip .records-chip-x");
  await page.waitForFunction(() => document.querySelectorAll("#records-grid .tabulator-row").length > 3);
});

test("a row that needs a fix is explained, can be skipped and downloaded, or holds back the others (#1494)", async (t) => {
  const { base, dir } = await serve();
  const page = await open(t, base, "Section");
  const csv = "line,maxSpeed,electrified\nX1,160,true\nX2,fast,true\nX3,120,maybe\nX4,100,false\n";
  await importFile(page, dir, csv);
  await page.click("#records-import-next");
  // No column goes to the id: every row is new.
  assert.equal(await page.inputValue("#records-import-by"), "new");
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
  const fast = page.locator('#records-import-rows tr[data-line="3"]');
  assert.equal(await fast.locator(".ri-bad").innerText(), "fast");
  const reasons = await page.locator("#records-import-rows .ri-why-bad").allInnerTexts();
  assert.deepEqual(reasons, [
    "maxSpeed: “fast” is not a whole number. It takes one such as 120.",
    "electrified: “maybe” is not yes or no. Write true or false.",
  ]);
  // The good rows are not marked: they are new.
  assert.match(await page.locator('#records-import-rows tr[data-line="2"]').innerText(), /New/);
  assert.match(await page.locator('#records-import-rows tr[data-line="5"]').innerText(), /New/);
  // Skipping (the default) imports the others; without it Import waits for a fix.
  await axeOn(page);
  assert.equal(await page.isChecked("#records-import-skip"), true);
  assert.match(await page.textContent("label[for=records-import-skip]"), /Skip the rows that need a fix \(lines 3, 4\)/);
  assert.equal(await page.textContent("#records-import-next"), "Import 2 records");
  await page.uncheck("#records-import-skip");
  assert.equal(await page.textContent("#records-import-next"), "Fix line 3 first");
  assert.ok(await page.isDisabled("#records-import-next"));
  assert.match(await page.textContent("#records-import-note"), /holds back the others/);
  await page.check("#records-import-skip");
  await page.click("#records-import-next");
  await page.locator("#records-import-done").waitFor();
  assert.equal(await page.textContent("#records-import-done"), "2 records imported");
  await axeOn(page);
  assert.match(await page.textContent(".ri-done"), /2 new and 0 changed, in one transaction\. Lines 3, 4 were skipped\./);
  const lines = async () => {
    const q = "SELECT ?l WHERE { ?s <https://example.org/rail#line> ?l } ORDER BY ?l";
    const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(q), { headers: { Accept: "application/sparql-results+json" } });
    return (await r.json()).results.bindings.map((b) => b.l.value);
  };
  const written = await lines();
  assert.ok(written.includes("X1") && written.includes("X4") && !written.includes("X2") && !written.includes("X3"), written.join(","));
  const [download] = await Promise.all([page.waitForEvent("download"), page.click("#records-import-skipped")]);
  assert.equal(download.suggestedFilename(), "rows-skipped.csv");
  assert.equal(readFileSync(await download.path(), "utf8"), "line,maxSpeed,electrified\nX2,fast,true\nX3,120,maybe\n");
});

test("numbers with a decimal comma are named in the review (#2014)", async (t) => {
  const { base, dir } = await serve();
  const page = await open(t, base, "Section");
  await importFile(page, dir, "line;maxSpeed\n1,5;160\n2;120\n");
  await page.click("#records-import-next");
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
  assert.equal(await page.locator("#records-import-warnings").innerText(),
    "Numbers with a decimal comma in line: they stay text. Write them with a point in the file (1.5 for 1,5).");
  await axeOn(page);
});

test("a decimal comma is read as one for a key of numbers, and the review shows the number (#2100)", async (t) => {
  const { base, dir } = await serve();
  const page = await open(t, base, "Section");
  await importFile(page, dir, "line;maxSpeed\nX1;160,0\nX2;fast\nX3;120\n");
  const review = async () => {
    await page.click("#records-import-next");
    await page.click("#records-import-next");
    await page.locator("#records-import-rows").waitFor();
  };
  await page.selectOption("#records-import-decimal", "comma");
  await review();
  assert.match(await page.locator("#records-import-warnings").innerText(), /in maxSpeed: they are read as numbers, 160,0 as 160\.0/);
  assert.match(await page.locator('#records-import-rows tr[data-line="2"]').innerText(), /160\.0/);
  await axeOn(page);
});

test("hundreds of rows: old values for every changed record, and the grid keeps to them, with short addresses (#1494)", async (t) => {
  const { base, dir } = await serve();
  const page = await open(t, base, "Station");
  const urls = [];
  page.on("request", (r) => urls.push(r.url()));
  const n = 300;
  const id = (i) => "https://example.org/rail#T" + String(i).padStart(3, "0");
  const rows = (code) => Array.from({ length: n }, (_, i) => `${id(i)},Town ${i},${code}${i}`).join("\n");
  await importFile(page, dir, "id,label,code\n" + rows("A") + "\n");
  await page.click("#records-import-next");
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
  assert.equal(await page.textContent("#records-import-next"), "Import 300 records");
  await page.click("#records-import-next");
  await page.locator("#records-import-done").waitFor();
  await page.click("#records-import-show");
  await page.locator("#records-imported-chip").waitFor();
  await page.waitForFunction(() => /^300 of 310 records$/.test(document.getElementById("records-count")?.textContent || ""));
  // The same records again, each with a new code: every row past the first 200 shows its old code.
  await importFile(page, dir, "id,label,code\n" + rows("B") + "\n");
  await page.click("#records-import-next");
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
  const chips = await page.getByRole("group", { name: "Show rows" }).getByRole("button").allInnerTexts();
  assert.equal(chips[2], "Changed 300");
  for (const line of [2, 250, 301]) {
    const i = line - 2;
    assert.match(await page.locator(`#records-import-rows tr[data-line="${line}"]`).innerText(), new RegExp(`Town ${i}\\s+A${i} → B${i}$`));
  }
  const long = urls.filter((u) => u.length > 4000);
  assert.deepEqual(long, [], "no address longer than a proxy takes");
});

test("link columns are matched by a key of their records: a code, a label, or the IRI (#1495)", async (t) => {
  const { base, dir } = await serve();
  const page = await open(t, base, "Section");
  await importFile(page, dir, "line,From,To\nL1,BXN,Mechelen\nL2,XYZ,Leuven\n");
  await page.click("#records-import-next");
  // Codes, not IRIs: matched by the Station's code at first; To is switched to the label.
  assert.equal(await page.inputValue("#records-import-match-1"), "code");
  assert.equal(await page.inputValue("#records-import-match-2"), "code");
  await page.selectOption("#records-import-match-2", "label");
  await axeOn(page);
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
  assert.deepEqual(await page.locator("#records-import-rows .ri-why-bad").allInnerTexts(), ["from: no Station has code XYZ."]);
  assert.match(await page.locator('#records-import-rows tr[data-line="2"]').innerText(), /New/);
  await page.click("#records-import-next");
  await page.locator("#records-import-done").waitFor();
  const q = "SELECT ?f ?t WHERE { ?s <https://example.org/rail#line> \"L1\" ; <https://example.org/rail#from> ?f ; <https://example.org/rail#to> ?t }";
  const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(q), { headers: { Accept: "application/sparql-results+json" } });
  const [b] = (await r.json()).results.bindings;
  assert.equal(b.f.value, "https://example.org/rail#BXN");
  assert.equal(b.t.value, "https://example.org/rail#MEC");
});

test("the geometry comes from Lat/Lon, X/Y in a coordinate system, or WKT columns (#1496)", async (t) => {
  const { base, dir } = await serve();
  const page = await open(t, base, "Station");
  const where = async (code) => {
    const q = `SELECT ?w WHERE { ?s <https://example.org/rail#code> "${code}" ; <http://www.opengis.net/ont/geosparql#hasGeometry>/<http://www.opengis.net/ont/geosparql#asWKT> ?w }`;
    const r = await fetch(base + "/ds/query?query=" + encodeURIComponent(q), { headers: { Accept: "application/sparql-results+json" } });
    const [b] = (await r.json()).results.bindings;
    return b ? b.w.value : null;
  };

  // Lat and Lon with decimal commas: guessed from their names, shown as a point, written.
  let dialog = await importFile(page, dir, "label;code;Lat;Lon\nGhent;GNT2;51,0357;3,7106\nNowhere;NWH;95;4\n");
  await page.click("#records-import-next");
  assert.equal(await page.inputValue("#records-import-geo-form"), "latlon");
  assert.equal(await page.locator("#records-import-col-2").innerText(), "Geometry: latitude");
  assert.equal(await page.locator("#records-import-col-3").innerText(), "Geometry: longitude");
  await axeOn(page);
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
  assert.match(await page.locator('#records-import-rows tr[data-line="2"]').innerText(), /51\.03570, 3\.71060/);
  assert.deepEqual(await page.locator("#records-import-rows .ri-why-bad").allInnerTexts(), ["Geometry: Lat 95 is not between -90 and 90."]);
  await axeOn(page);
  await page.click("#records-import-next");
  await page.locator("#records-import-done").waitFor();
  assert.equal(await where("GNT2"), "POINT(3.7106 51.0357)");
  await dialog.getByRole("button", { name: "Close" }).first().click();

  // X and Y in Belgian Lambert 72: the coordinate system is asked for, then the point is in Brussels.
  dialog = await importFile(page, dir, "label,code,X,Y\nAt the palace,PAL,149000,170000\n");
  await page.click("#records-import-next");
  assert.equal(await page.inputValue("#records-import-geo-form"), "xy");
  assert.match(await page.locator("#records-import-geo-missing").innerText(), /coordinate system/);
  assert.equal(await page.locator("#records-import-next").isDisabled(), true);
  // Typing the code is enough: the field has the focus still, and clearing it asks again (#1764).
  const crs = page.locator("#records-import-geo-crs");
  await crs.pressSequentially("EPSG:31370");
  await page.locator("#records-import-geo-missing").waitFor({ state: "detached" });
  assert.equal(await page.locator("#records-import-next").isDisabled(), false);
  assert.equal(await crs.evaluate((x) => x === document.activeElement), true);
  await crs.fill("");
  await page.locator("#records-import-geo-missing").waitFor();
  assert.equal(await page.locator("#records-import-next").isDisabled(), true);
  await crs.pressSequentially("EPSG:31370");
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
  assert.match(await page.locator('#records-import-rows tr[data-line="2"]').innerText(), /50\.8\d+, 4\.3\d+/);
  await page.click("#records-import-next");
  await page.locator("#records-import-done").waitFor();
  assert.match(await where("PAL"), /^POINT\(4\.3\d+ 50\.8\d+\)$/);
  await dialog.getByRole("button", { name: "Close" }).first().click();

  // WKT changes an existing station's geometry; a row without one keeps its own.
  dialog = await importFile(page, dir, "id,Geometry\nhttps://example.org/rail#BXS,POINT(4.336 50.836)\nhttps://example.org/rail#BXC,\n");
  await page.click("#records-import-next");
  assert.equal(await page.inputValue("#records-import-geo-form"), "wkt");
  await page.click("#records-import-next");
  await page.locator("#records-import-rows").waitFor();
  assert.match(await page.locator('#records-import-rows tr[data-line="3"]').innerText(), /\(kept\)/);
  await page.click("#records-import-next");
  await page.locator("#records-import-done").waitFor();
  assert.equal(await where("BXS"), "POINT(4.336 50.836)");
  assert.equal(await where("BXC"), "POINT(4.3571 50.8456)");
});

// On a phone the dialog's body scrolls as a whole: the table of columns keeps its height, and the
// footer's sentence has a line of its own above the buttons (#1577).
for (const [width, height] of [[390, 844], [360, 640]]) {
  test(`at ${width} × ${height} every column is matched and the file imported (#1577)`, async (t) => {
    const { base, dir } = await serve();
    const page = await open(t, base, "Station", { width, height });
    const shot = (name) => process.env.SHOTS && page.screenshot({ path: join(process.env.SHOTS, `${width}-${name}.png`) });
    const inWindow = (sel) => page.locator(sel).evaluate((e) => {
      const b = e.getBoundingClientRect(), at = document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2);
      return b.left >= 0 && b.right <= innerWidth && b.top >= 0 && b.bottom <= innerHeight && (e.contains(at) || at?.contains(e));
    });
    const dialog = await importFile(page, dir, "Name,Code,X,Y\nPalace,PAL,149000,170000\nNowhere,NWH,abc,170000\n");
    await shot("1-file");
    await page.click("#records-import-next");
    await page.locator("#records-import-columns").waitFor();
    await shot("2-columns");
    // The geometry is made from X and Y, also before the coordinate system is known.
    assert.equal(await page.inputValue("#records-import-geo-form"), "xy");
    assert.doesNotMatch(await dialog.innerText(), /Not in the file:[^.]*hasGeometry/);
    const note = page.locator(".ri-foot .ri-note");
    assert.match(await note.innerText(), /^3 of 4 columns/);
    const foot = await page.evaluate(() => {
      const box = (e) => e.getBoundingClientRect();
      const n = box(document.querySelector(".ri-foot .ri-note"));
      return { left: n.left, right: n.right, bottom: n.bottom, buttons: Math.min(...[...document.querySelectorAll(".ri-foot button")].map((b) => box(b).top)), width: innerWidth };
    });
    assert.ok(foot.left >= 0 && foot.right <= foot.width && foot.right - foot.left > foot.width * 0.7, `the sentence has its own line: ${JSON.stringify(foot)}`);
    assert.ok(foot.bottom <= foot.buttons + 0.5, `the sentence ends above the buttons: ${JSON.stringify(foot)}`);
    // Every list is reached by keyboard focus, in view.
    for (const i of [0, 1]) {
      await page.locator(`#records-import-col-${i}`).focus();
      assert.ok(await inWindow(`#records-import-col-${i}`), `the list of column ${i} is in view`);
    }
    await page.selectOption("#records-import-col-0", "label");
    await page.selectOption("#records-import-col-1", "code");
    await page.fill("#records-import-geo-crs", "EPSG:31370");
    await page.locator("#records-import-geo-crs").dispatchEvent("change");
    await page.locator("#records-import-geo-missing").waitFor({ state: "detached" });
    await shot("3-matched");
    await axeOn(page);
    await page.click("#records-import-next");
    await page.locator("#records-import-rows").waitFor();
    await shot("4-review");
    await dialog.getByText(/^Skip the row/).scrollIntoViewIfNeeded();
    await shot("5-skip");
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, "the page doesn't scroll sideways");
    assert.ok(await inWindow("#records-import-next"), "the import button is in view");
    await page.click("#records-import-next");
    await page.locator("#records-import-done").waitFor();
    await shot("6-done");
    assert.ok((await labels(base)).includes("Palace"));
  });
}
