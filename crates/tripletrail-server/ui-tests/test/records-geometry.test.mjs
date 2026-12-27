// A record's geometry in the Records edit form (#1156): its WKT with a map, an unreadable WKT
// named next to it, a polygon drawn on the map and saved, read back after a reload, and the
// CRS of the literal kept. `TRIPLETRAIL_BIN` names the `tripletrail` binary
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
  const dir = mkdtempSync(join(tmpdir(), "ui-records-geometry-"));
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
const station = (id) => "/$/ui/records/ds?class=Station&iri=" + encodeURIComponent(EX + id);

/** The WKT literal of a station's geometry, as stored. */
async function stored(base, id) {
  const q = `SELECT ?w WHERE { <${EX}${id}> <http://www.opengis.net/ont/geosparql#hasGeometry>/<http://www.opengis.net/ont/geosparql#asWKT> ?w }`;
  const r = await fetch(base + "/ds/sparql?query=" + encodeURIComponent(q), { headers: { Accept: "application/sparql-results+json" } });
  return (await r.json()).results.bindings.map((b) => b.w.value);
}

/** Opens the edit form of a station; its WKT box once the map is up. */
async function edit(page, base, id) {
  await page.goto(base + station(id));
  await page.locator(".records-record-head h2").waitFor();
  await page.click("#records-edit");
  const wkt = page.locator("#records-edit-hasGeometry");
  await wkt.waitFor();
  await page.locator(".records-geometry-tools button:not([disabled])", { hasText: "Polygon" }).waitFor();
  return wkt;
}

test("a polygon is drawn on the map, saved, and read back as WKT", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, station("BXS"));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const wkt = await edit(page, base, "BXS");
  assert.equal(await wkt.inputValue(), "POINT (4.3357 50.8355)");

  // A WKT that cannot be read: named next to it, and Save writes nothing.
  await wkt.fill("POLYGON ((4 50, 5 50))");
  const error = page.locator("#records-edit-hasGeometry-error");
  await error.waitFor();
  assert.match(await error.textContent(), /4 positions or more/);
  assert.equal(await wkt.getAttribute("aria-invalid"), "true");
  await page.click("#records-save");
  await page.locator(".records-edit-status", { hasText: "fix the geometry" }).waitFor();
  assert.deepEqual(await stored(base, "BXS"), ["POINT(4.3357 50.8355)"]);

  // Cleared, then a polygon drawn: four clicks and a click on the first corner to close it.
  await page.getByRole("button", { name: "Clear the geometry" }).click();
  assert.equal(await wkt.inputValue(), "");
  assert.equal(await error.isHidden(), true);
  await page.getByRole("button", { name: "Draw a polygon" }).click();
  const map = page.locator("#records-edit-hasGeometry-map");
  const box = await map.boundingBox();
  const at = (x, y) => [box.x + box.width * x, box.y + box.height * y];
  for (const [x, y] of [[0.3, 0.3], [0.7, 0.3], [0.7, 0.7], [0.3, 0.7], [0.3, 0.3]]) {
    await page.mouse.click(...at(x, y));
    await page.waitForTimeout(150);
  }
  await page.waitForFunction(() => /^POLYGON \(\(/.test(document.getElementById("records-edit-hasGeometry").value));
  const drawn = await wkt.inputValue();
  assert.equal(drawn.match(/,/g).length, 4, drawn);
  await page.locator(".records-edit-status", { hasText: "Ready to save" }).waitFor();
  await page.click("#records-save");
  await page.locator(".toast", { hasText: "Saved" }).waitFor();
  const [literal] = await stored(base, "BXS");
  assert.match(literal, /^POLYGON/, literal);

  // Read back after a reload.
  const again = await edit(page, base, "BXS");
  assert.equal(await again.inputValue(), drawn);
});

test("a typed WKT is drawn and saved in the CRS of the literal it replaces", async (t) => {
  const base = await serve();
  // BXC's geometry in Belgian Lambert 72.
  const update = `PREFIX geo: <http://www.opengis.net/ont/geosparql#>
DELETE { ?g geo:asWKT ?w } INSERT { ?g geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149500 170500)"^^geo:wktLiteral }
WHERE { <${EX}BXC> geo:hasGeometry ?g . ?g geo:asWKT ?w }`;
  const u = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body: update });
  assert.ok(u.ok, `update: ${u.status}`);
  const { context, page, errors } = await open(base, station("BXC"));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const wkt = await edit(page, base, "BXC");
  // Shown in WGS 84, near Brussels.
  assert.match(await wkt.inputValue(), /^POINT \(4\.3\d* 50\.8\d*\)$/);
  await wkt.fill("LINESTRING (4.35 50.84, 4.36 50.85)");
  await page.locator(".records-edit-status", { hasText: "Ready to save" }).waitFor();
  await page.click("#records-save");
  await page.locator(".toast", { hasText: "Saved" }).waitFor();
  const [literal] = await stored(base, "BXC");
  assert.match(literal, /^<http:\/\/www\.opengis\.net\/def\/crs\/EPSG\/0\/31370> LINESTRING/, literal);
});

test("a geometry is typed in the CRS it is stored in, and saved digit for digit (#2220)", async (t) => {
  const base = await serve();
  const GRID = "<http://www.opengis.net/def/crs/EPSG/0/31370>";
  const update = `PREFIX geo: <http://www.opengis.net/ont/geosparql#>
DELETE { ?g geo:asWKT ?w } INSERT { ?g geo:asWKT "${GRID} LINESTRING(148105.501 170012.123456, 148205.75 170112.25)"^^geo:wktLiteral }
WHERE { <${EX}BXC> geo:hasGeometry ?g . ?g geo:asWKT ?w }`;
  const u = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body: update });
  assert.ok(u.ok, `update: ${u.status}`);
  const { context, page, errors } = await open(base, station("BXC"));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  let wkt = await edit(page, base, "BXC");
  const system = page.getByLabel("Coordinate system of");
  const ready = page.locator(".records-edit-status", { hasText: "Ready to save" });
  const save = async () => {
    await ready.waitFor();
    await page.click("#records-save");
    await page.locator(".toast", { hasText: "Saved" }).first().waitFor();
  };
  assert.equal(await system.inputValue(), "wgs84");
  assert.match(await wkt.inputValue(), /^LINESTRING \(4\.\d+ 50\.\d+, /);
  // The stored coordinates, as they are.
  await system.selectOption({ label: "EPSG:31370 (as stored)" });
  assert.equal(await wkt.inputValue(), "LINESTRING (148105.501 170012.123456, 148205.75 170112.25)");
  // Another CRS is refused, with the two that are taken.
  await wkt.fill("SRID=28992;POINT(1 2)");
  assert.match(await page.locator("#records-edit-hasGeometry-error").textContent(), /EPSG:31370.*WGS 84.*not in EPSG:28992/);
  // Longitude and latitude are no place in the grid.
  await wkt.fill("POINT (4.33 51.28)");
  await page.locator(".records-edit-problem", { hasText: "outside the area of EPSG:31370" }).waitFor();
  // Typed in the grid: seen in WGS 84 on the map's side, and stored as typed.
  await wkt.fill("LINESTRING (148105.501 170012.123456, 148300.0005 170200.1)");
  await system.selectOption("wgs84");
  await page.waitForFunction(() => /^LINESTRING \(4\.\d+ 50\.\d+, 4\./.test(document.getElementById("records-edit-hasGeometry").value));
  await save();
  assert.deepEqual(await stored(base, "BXC"), [GRID + " LINESTRING(148105.501 170012.123456,148300.0005 170200.1)"]);

  // The choice is kept for the next record; a WKT that names the CRS chooses it too.
  wkt = await edit(page, base, "BXC");
  assert.equal(await system.inputValue(), "wgs84");
  await wkt.fill(GRID + " POINT(149500.5 170500.25)");
  assert.equal(await system.inputValue(), "stored");
  await save();
  assert.deepEqual(await stored(base, "BXC"), [GRID + " POINT(149500.5 170500.25)"]);

  // Drawn on the map: the box says it in the grid, to the millimetre, and that is stored.
  wkt = await edit(page, base, "BXC");
  await system.selectOption("stored");
  assert.equal(await wkt.inputValue(), "POINT (149500.5 170500.25)");
  await page.getByRole("button", { name: "Draw a point" }).click();
  const box = await page.locator("#records-edit-hasGeometry-map").boundingBox();
  await page.mouse.click(box.x + box.width / 4, box.y + box.height / 4);
  await page.waitForFunction(() => /^MULTIPOINT \(\(\d{6}/.test(document.getElementById("records-edit-hasGeometry").value));
  const drawn = await wkt.inputValue();
  assert.match(drawn, /^MULTIPOINT \(\(\d{6}(\.\d{1,3})? \d{6}(\.\d{1,3})?\), \(/);
  // The point that was there keeps its digits.
  assert.ok(drawn.includes("(149500.5 170500.25)"), drawn);
  await page.waitForTimeout(700); // the check of what the box says now
  await save();
  const [literal] = await stored(base, "BXC");
  const digits = (s) => s.replace(GRID, "").match(/[\d.]+/g);
  assert.ok(literal.startsWith(GRID + " MULTIPOINT"), literal);
  assert.deepEqual(digits(literal), digits(drawn));
  // The next record starts with the grid.
  wkt = await edit(page, base, "BXC");
  assert.equal(await system.inputValue(), "stored");
});

test("a new geometry is typed in the CRS its class is kept in (#2517)", async (t) => {
  const base = await serve();
  const GRID = "<http://www.opengis.net/def/crs/EPSG/0/31370>";
  // Every station in the grid; a station without a geometry.
  const update = `PREFIX geo: <http://www.opengis.net/ont/geosparql#> PREFIX ex: <${EX}>
DELETE { ?g geo:asWKT ?w } INSERT { ?g geo:asWKT "${GRID} POINT(148105.501 170012.123456)"^^geo:wktLiteral }
WHERE { ?s a ex:Station ; geo:hasGeometry ?g . ?g geo:asWKT ?w }`;
  const u = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body: update });
  assert.ok(u.ok, `update: ${u.status}`);
  const made = await fetch(base + "/ds/api/v1/Station", {
    method: "POST", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ id: EX + "NONE", label: "No geometry", code: "NON" }),
  });
  assert.equal(made.status, 201, await made.text());
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Station");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const system = page.getByLabel("Coordinate system of");
  const outside = page.locator(".records-edit-problem", { hasText: "outside the area of EPSG:31370" });

  // A new record.
  await page.click("#records-new");
  const wkt = page.locator("#records-edit-hasGeometry");
  await wkt.waitFor();
  assert.equal(await system.inputValue(), "wgs84");
  await system.selectOption({ label: "EPSG:31370 (as stored)" });
  assert.equal(await wkt.inputValue(), "");
  await page.fill("#records-edit-iri", EX + "NEW");
  await page.fill("#records-edit-label-0", "New station");
  await page.fill("#records-edit-code-0", "NEW");
  // Longitude and latitude are no place in the grid: said at the field, and nothing is made.
  await wkt.fill("POINT (4.33 51.28)");
  await page.click("#records-save");
  await outside.waitFor();
  assert.equal((await fetch(base + "/ds/api/v1/Station/" + encodeURIComponent(EX + "NEW"))).status, 404);
  await wkt.fill("POINT(147500 219010)");
  await page.locator(".records-edit-status", { hasText: "Ready to save" }).waitFor();
  await page.click("#records-save");
  await page.locator(".toast", { hasText: "Created" }).waitFor();
  assert.deepEqual(await stored(base, "NEW"), [GRID + " POINT(147500 219010)"]);

  // A record without a geometry; the page remembered the grid.
  const box = await edit(page, base, "NONE");
  assert.equal(await system.inputValue(), "stored");
  await box.fill("POINT(147500 219010)");
  await page.locator(".records-edit-status", { hasText: "Ready to save" }).waitFor();
  await page.click("#records-save");
  await page.locator(".toast", { hasText: "Saved" }).waitFor();
  assert.deepEqual(await stored(base, "NONE"), [GRID + " POINT(147500 219010)"]);

  // One station in WGS 84: the class is in two systems, and a new one has no list.
  const mixed = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" },
    body: `PREFIX geo: <http://www.opengis.net/ont/geosparql#> INSERT DATA { <${EX}W> a <${EX}Station> ; geo:hasGeometry [ geo:asWKT "POINT(4.4 50.9)"^^geo:wktLiteral ] }` });
  assert.ok(mixed.ok, `update: ${mixed.status}`);
  await page.goto(base + "/$/ui/records/ds?class=Station");
  await page.click("#records-new");
  await wkt.waitFor();
  assert.equal(await system.count(), 0);
});

test("a new record is saved with a geometry, and a record without one is given one", async (t) => {
  const base = await serve();
  // A station without a geometry, made through the REST API.
  const made = await fetch(base + "/ds/api/v1/Station", {
    method: "POST", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ id: EX + "NONE", label: "No geometry", code: "NON" }),
  });
  assert.equal(made.status, 201, await made.text());
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Station");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });

  // New: the keys and the geometry, written one after the other.
  await page.click("#records-new");
  await page.locator("#records-edit-hasGeometry").waitFor();
  await page.fill("#records-edit-iri", EX + "NEW");
  await page.fill("#records-edit-label-0", "New station");
  await page.fill("#records-edit-code-0", "NEW");
  await page.fill("#records-edit-hasGeometry", "POINT (4.4 50.9)");
  await page.click("#records-save");
  await page.locator(".toast", { hasText: "Created" }).waitFor();
  assert.deepEqual(await stored(base, "NEW"), ["POINT(4.4 50.9)"]);

  // A record with no geometry: the box is empty, and a point is drawn on the map.
  const wkt = await edit(page, base, "NONE");
  assert.equal(await wkt.inputValue(), "");
  await page.getByRole("button", { name: "Draw a point" }).click();
  const box = await page.locator("#records-edit-hasGeometry-map").boundingBox();
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await page.waitForFunction(() => /^POINT \(/.test(document.getElementById("records-edit-hasGeometry").value));
  await page.locator(".records-edit-status", { hasText: "Ready to save" }).waitFor();
  await page.click("#records-save");
  await page.locator(".toast", { hasText: "Saved" }).waitFor();
  const [literal] = await stored(base, "NONE");
  assert.match(literal ?? "", /^POINT/, String(literal));
});
