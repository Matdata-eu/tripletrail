// The Query page as a user works it (QA journeys 2 and 4): a query runs into a table, a syntax
// error shows the server's message, the results download as CSV, the share link opens the same
// query, and a route from the guide (chapter 5, "The route on a map") draws on the results'
// Geo tab. In Chromium, on the guide's sample network. `TRIPLETRAIL_BIN` names the `tripletrail`
// binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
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
 * A page of a fresh browser context without the first-visit tour, reaching only the test's
 * server (the map's base tiles are refused, so the tests need no network). Errors thrown on the
 * page fail the test.
 */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, acceptDownloads: true });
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

/** The Query page with `query` in its editor, past the editor's own first-visit tour. */
async function openQuery(t, query) {
  const page = await open(t);
  await page.goto(base + "/$/ui/query/ds?query=" + encodeURIComponent(query));
  // The tour can show a moment after the Run button, and then covers it: wait for it a little.
  const skip = page.getByRole("button", { name: "Skip" });
  await page.locator(".yasgui-runButton").waitFor();
  await skip.first().waitFor({ timeout: 2000 }).then(() => skip.first().click(), () => {});
  return page;
}

/** Runs the editor's query and waits until the results table holds `rows` rows. */
async function run(page, rows) {
  await page.click(".yasgui-runButton");
  await page.waitForFunction((n) => document.querySelectorAll(".yasr .tabulator-row").length === n, rows);
}

const STATIONS = `PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX ex: <${EX}>
SELECT ?s ?label WHERE { ?s a ex:Station ; rdfs:label ?label } ORDER BY ?label`;

test("Query: the results download as CSV, and the share link opens the same query", async (t) => {
  const page = await openQuery(t, STATIONS);
  await run(page, 10);
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    page.locator(".yasr a", { hasText: "Download" }).first().click(),
  ]);
  assert.match(download.suggestedFilename(), /\.csv$/);
  const csv = await readFile(await download.path(), "utf8");
  const lines = csv.trim().split(/\r?\n/);
  assert.equal(lines[0], "s,label");
  assert.equal(lines.length, 11, csv);
  assert.equal(lines[1], `${EX}ANT,Antwerp-Central`);

  await page.getByTitle("Share query").click();
  const link = await page.waitForFunction(() =>
    [...document.querySelectorAll("input")].map((i) => i.value).find((v) => v.includes("/$/ui/query/ds#query=")));
  const shared = await link.jsonValue();
  assert.ok(shared.startsWith(base), shared);

  // A new viewer opens the link: the same query is in the editor and runs to the same rows.
  const other = await open(t);
  await other.goto(shared);
  await other.locator(".yasgui-runButton").waitFor();
  const skip = other.getByRole("button", { name: "Skip" });
  await skip.first().waitFor({ timeout: 2000 }).then(() => skip.first().click(), () => {});
  assert.match(await other.locator(".CodeMirror").innerText(), /ex:Station/);
  await run(other, 10);
  assert.match(await other.locator(".yasr .tabulator-row").first().innerText(), /Antwerp-Central/);
});

test("Query: MatGUI's Explain shows TripleTrail's plan, the only Explain on the page (#1212)", async (t) => {
  const page = await openQuery(t, STATIONS);
  assert.equal(await page.locator("#explain-btn").count(), 0);
  await run(page, 10);
  await page.locator(".yasr").getByText("Explain", { exact: true }).first().click();
  await page.locator(".yasr").getByText("Execution plan").first().waitFor();
  assert.match(await page.locator(".yasr").innerText(), /TripleTrail/);
});

test("Query: a warning of the server stands above the results until the next run (#1763)", async (t) => {
  const near = (f) => `PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX st: <http://w3id.org/tripletrail/st#>
SELECT ?s WHERE { ?s geo:asWKT ?w FILTER(${f}) }`;
  const lambert = '"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(148097 176062)"^^geo:wktLiteral';
  const page = await openQuery(t, near(`st:ST_DWithin(?w, ${lambert}, 5000)`));
  await page.click(".yasgui-runButton");
  const warning = page.locator(".yasr .query-warning");
  await warning.waitFor();
  assert.match(await warning.innerText(), /EPSG:31370.*st:ST_Transform/s);
  assert.equal(await warning.count(), 1);

  // The next run compares geometries of one system: no warning is left.
  await page.evaluate((q) => document.querySelector(".CodeMirror").CodeMirror.setValue(q),
    near(`st:ST_DWithin(?w, st:ST_Transform(${lambert}, 4326), 0.0001)`));
  const answered = page.waitForResponse((r) => r.url().endsWith("/ds/sparql"));
  await page.click(".yasgui-runButton");
  assert.equal((await answered).headers()["tripletrail-warning"], undefined);
  await warning.waitFor({ state: "detached" });
});

test("Query: a blocked SERVICE says which rule blocked it, SILENT too (#2656)", async (t) => {
  const call = (silent) => `SELECT * WHERE { SERVICE ${silent}<https://example.org/sparql> { ?s ?p ?o } }`;
  const page = await openQuery(t, call("SILENT "));
  await page.click(".yasgui-runButton");
  const warning = page.locator(".yasr .query-warning");
  await warning.waitFor();
  assert.match(await warning.innerText(), /<https:\/\/example\.org\/sparql> was blocked: .*rule: not listed/s);

  await page.evaluate((q) => document.querySelector(".CodeMirror").CodeMirror.setValue(q), call(""));
  const answered = page.waitForResponse((r) => r.url().endsWith("/ds/sparql"));
  await page.click(".yasgui-runButton");
  assert.equal((await answered).status(), 403);
  await page.locator(".yasr").getByText(/was blocked: this endpoint is not on the server's list/).first().waitFor();
});

test("Query: a syntax error shows the server's message, not a table", async (t) => {
  const page = await openQuery(t, "SELECT ?s WHERE { ?s ?p }");
  await page.click(".yasgui-runButton");
  const yasr = page.locator(".yasr");
  await yasr.getByText("400").first().waitFor();
  assert.match(await yasr.innerText(), /error at \d+:\d+/);
  assert.equal(await page.locator(".yasr .tabulator-row").count(), 0);
});

test("Query: an update says it is done, and a failed one shows its error (#995)", async (t) => {
  for (const width of [1440, 390]) {
    // Deletes a triple the store does not hold: it succeeds and changes nothing.
    const page = await openQuery(t, "DELETE DATA { <urn:tt:none> <urn:tt:p> <urn:tt:o> }");
    await page.setViewportSize({ width, height: 900 });
    // The tab's endpoint is /ds/sparql, which takes queries only: the update goes to /ds/update.
    const sent = page.waitForRequest((r) => r.method() === "POST" && /\/ds\/(sparql|update)$/.test(r.url()));
    await page.click(".yasgui-runButton");
    assert.match((await sent).url(), /\/ds\/update$/, `${width}`);
    const status = page.locator('.yasr [role="status"]', { hasText: /^Update done/ });
    await status.waitFor();
    const yasr = await page.locator(".yasr").innerText();
    assert.doesNotMatch(yasr, /Could not render results/, `${width}`);
    assert.doesNotMatch(yasr, /<h1>|<html>/, `${width}`);
    assert.ok(await status.isVisible(), `${width}`);

    // A variable in DELETE DATA is not allowed: the server's error, as before.
    await page.locator(".CodeMirror").evaluate((cm) =>
      cm.CodeMirror.setValue("DELETE DATA { ?s <urn:tt:p> <urn:tt:o> }"));
    await page.click(".yasgui-runButton");
    await page.locator(".yasr").getByText("400").first().waitFor();
    assert.equal(await status.count(), 0, `${width}`);
  }
});

test("Query: a query is saved in a dataset, whose /sparql takes queries only", async (t) => {
  const page = await openQuery(t, STATIONS);
  // What MatGUI's settings keep for "a workspace in a SPARQL endpoint".
  await page.evaluate(async () => {
    const { matgui } = await import("/$/ui/tools/query.js");
    const yasgui = matgui();
    yasgui.persistentConfig.addOrUpdateWorkspace({
      id: "team", type: "sparql", label: "Team",
      endpoint: yasgui.getTab().getEndpoint(), workspaceIri: "https://example.org/ws",
    });
    yasgui.getTab().saveManagedQueryOrSaveAsManagedQuery();
  });
  await page.getByRole("textbox", { name: "Name", exact: true }).fill("All stations");
  const sent = page.waitForResponse((r) => (r.request().postData() ?? "").startsWith("update="));
  await page.getByRole("button", { name: "Save", exact: true }).last().click();
  const response = await sent;
  assert.match(response.url(), /\/ds$/); // the address that takes both
  assert.equal(response.status(), 200);
  const saved = await fetch(base + "/ds/sparql", {
    method: "POST",
    headers: { "Content-Type": "application/sparql-query", Accept: "application/sparql-results+json" },
    body: `ASK { ?q a <https://matdata.eu/ns/yasgui#ManagedQuery> ;
             <http://www.w3.org/2000/01/rdf-schema#label> "All stations" }`,
  });
  assert.equal((await saved.json()).boolean, true);
  // The saved query is no record: Search and Records list the classes they did before (#2295).
  const { classes } = await (await fetch(base + "/ds/search/classes")).json();
  const others = classes.map((c) => c.class).filter((c) => !c.startsWith(EX) && c.includes("yasgui"));
  assert.deepEqual(others, []);
});

test("Query: the selects of MatGUI's dialogs show their whole text (#2296)", async (t) => {
  const page = await openQuery(t, STATIONS);
  // How much room each select shown lacks for one line of its text, in pixels.
  const lacking = (selector) => page.locator(selector).evaluateAll((all) => all
    .filter((el) => el.getClientRects().length)
    .map((el) => {
      const s = getComputedStyle(el);
      const line = document.createElement("span");
      line.textContent = "Steward queries";
      line.style.cssText = `position: absolute; line-height: normal; font: ${s.font}`;
      document.body.append(line);
      const need = line.getBoundingClientRect().height;
      line.remove();
      const room = el.clientHeight - parseFloat(s.paddingTop) - parseFloat(s.paddingBottom);
      return { name: el.getAttribute("aria-label"), lacks: Math.max(0, need - room) };
    }));
  const sizes = await page.evaluate(() => ["#query-ds", "#query-examples"]
    .map((id) => getComputedStyle(document.querySelector(id)).fontSize));
  assert.equal(sizes[0], sizes[1], "Dataset and Examples… have one type size");
  await page.evaluate(async () => {
    const yasgui = (await import("/$/ui/tools/query.js")).matgui();
    yasgui.persistentConfig.addOrUpdateWorkspace({
      id: "team", type: "sparql", label: "Steward queries",
      endpoint: yasgui.getTab().getEndpoint(), workspaceIri: "https://example.org/ws",
    });
  });
  for (const theme of ["light", "dark"]) {
    await page.evaluate((theme) => { document.documentElement.dataset.theme = theme; }, theme);
    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.evaluate(async () => {
        (await import("/$/ui/tools/query.js")).matgui().getTab().saveManagedQueryOrSaveAsManagedQuery();
      });
      const save = page.locator(".saveManagedQueryModal");
      await save.waitFor();
      let found = await lacking(".saveManagedQueryModal select");
      assert.equal(found.length, 1);
      assert.ok(found.every((f) => f.lacks < 1), `${theme} ${width}: ${JSON.stringify(found)}`);
      await save.getByRole("button", { name: "Cancel" }).click();

      await page.evaluate(async () => {
        (await import("/$/ui/tools/query.js")).matgui().getTab().openSettings("workspaces");
      });
      await page.getByRole("button", { name: "Add new workspace" }).click();
      await page.locator(".workspaceConfigModal").waitFor();
      found = await lacking(".tabSettingsModalOverlay select");
      assert.ok(found.length >= 3, JSON.stringify(found));
      assert.ok(found.every((f) => f.lacks < 1), `${theme} ${width}: ${JSON.stringify(found)}`);
      await page.locator(".workspaceConfigModal").getByRole("button", { name: "Cancel" }).click();
      await page.getByRole("button", { name: "Close settings" }).click();
    }
  }
});

test("Query: the guide's route draws as one line on the Geo tab of the results", async (t) => {
  const route = `PREFIX ex:   <${EX}>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX pgr:  <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?km ?sections ?geometry WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstra ;
       pgr:start_vid ex:OTN ; pgr:end_vid ex:LG ; pgr:directed false ;
       pgr:agg_cost ?km ; tt:routeAsList ?sections ; tt:routeGeometry ?geometry .
    { SELECT ?id ?source ?target ?cost ?geom WHERE {
        ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:lengthKm ?cost ;
            geo:hasGeometry/geo:asWKT ?geom .
    } }
  }
}`;
  const page = await openQuery(t, route);
  await run(page, 1);
  const row = await page.locator(".yasr .tabulator-row").first().innerText();
  assert.match(row, /93/);
  assert.match(row, /LINESTRING\(4\.5694 50\.6735/);
  await page.locator(".yasr button", { hasText: "Geo" }).first().click();
  // One route, so one line on the results map.
  const lines = page.locator(".yasr .leaflet-overlay-pane path");
  await lines.first().waitFor();
  assert.equal(await lines.count(), 1);
});

test("Query: an answer without rows says so with the Geo tab selected (#1639)", async (t) => {
  const page = await openQuery(t, `PREFIX geo: <http://www.opengis.net/ont/geosparql#>
SELECT ?wkt WHERE { ?s geo:asWKT ?wkt }`);
  await page.click(".yasgui-runButton");
  await page.locator(".yasr .tabulator-row").first().waitFor();
  await page.locator(".yasr button", { hasText: "Geo" }).first().click();
  await page.locator(".yasr .leaflet-container").waitFor();
  await page.locator(".CodeMirror").evaluate((cm) =>
    cm.CodeMirror.setValue("SELECT ?wkt WHERE { ?wkt <urn:tt:none> <urn:tt:none> }"));
  await page.click(".yasgui-runButton");
  await page.locator(".yasr").getByText("No results returned by the query").first().waitFor();
  assert.doesNotMatch(await page.locator(".yasr").innerText(), /Could not render results/);
});

test("Query: the table shows a small number as it is, not as 0.00 (#1639)", async (t) => {
  const page = await openQuery(t, "SELECT ?n WHERE { VALUES ?n { 0.00012 1.5e-7 } }");
  await run(page, 2);
  const text = await page.locator(".yasr .tabulator-table").innerText();
  assert.doesNotMatch(text, /(^|\s)0\.0+(\s|$)/);
  assert.match(text, /0\.00012/);
});

/**
 * Where the query window ends against the page: the gap between MatGUI's tab panel and the
 * bottom of the page's content area (`main` less its padding), and whether the page scrolls.
 */
async function fill(page) {
  return page.evaluate(() => {
    const main = document.querySelector("main").getBoundingClientRect();
    const panel = document.querySelector("#yasgui .tabPanel.active").getBoundingClientRect();
    const host = document.querySelector("#yasgui").getBoundingClientRect();
    const padding = parseFloat(getComputedStyle(document.querySelector("main")).paddingBottom);
    return {
      host: Math.round(main.bottom - padding - host.bottom),
      panel: Math.round(main.bottom - padding - panel.bottom),
      scrolls: document.documentElement.scrollHeight > innerHeight + 1,
      orientation: document.querySelector("#yasgui .tabPanel.active").className,
    };
  });
}

/** Waits until the page has drawn two frames, so a size it was just given is laid out. */
function settled(page) {
  return page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
}

test("Query: the query window fills the page's height in both layouts (#1099)", async (t) => {
  const page = await openQuery(t, "SELECT * WHERE { ?s ?p ?o }");
  await page.click(".yasgui-runButton");
  await page.waitForFunction(() => document.querySelectorAll(".yasr .tabulator-row").length > 10);
  for (const [width, height] of [[1920, 1080], [2560, 1440]]) {
    await page.setViewportSize({ width, height });
    await page.waitForFunction((h) => innerHeight === h, height);
    await settled(page);
    const f = await fill(page);
    assert.equal(f.host, 0, `${width}x${height}: MatGUI ends at the bottom of the page: ${JSON.stringify(f)}`);
    assert.ok(f.panel >= 0 && f.panel <= 16, `${width}x${height}: the tab panel fills MatGUI: ${JSON.stringify(f)}`);
    assert.equal(f.scrolls, false, `${width}x${height}: no page scrollbar`);
  }
  // The many results scroll inside their pane, not the page.
  assert.ok(await page.evaluate(() => {
    const holder = document.querySelector(".yasr .tabulator-tableholder");
    return holder.scrollHeight > holder.clientHeight;
  }), "the results scroll inside their pane");

  // Switch once the page has drawn the last size. The click is dispatched on the button rather
  // than through the mouse (#1180): in CI the mouse's click once never came back after the page
  // had grown to 2560x1440, while the button was found, visible and stable. What is tested is
  // the layout the switch gives, not the pointer; a page that is really stuck still fails here.
  await settled(page);
  await page.getByTitle("Switch to side-by-side layout").dispatchEvent("click");
  await page.waitForFunction(() => document.querySelector("#yasgui .tabPanel.active.orientation-horizontal"));
  const f = await fill(page);
  assert.equal(f.host, 0, `side by side: ${JSON.stringify(f)}`);
  assert.ok(f.panel >= 0 && f.panel <= 16, `side by side: ${JSON.stringify(f)}`);
  assert.equal(f.scrolls, false, "side by side: no page scrollbar");
});
