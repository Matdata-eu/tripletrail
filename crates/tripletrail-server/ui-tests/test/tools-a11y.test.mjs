// Accessibility of the tools app at /~/ (#46), against WCAG 2.1 AA: each tool and its main
// states, in the light and the dark theme, pass the checks of ../a11y.mjs (names, labels,
// contrast, visible focus, language) and axe-core's WCAG 2.0 and 2.1 A and AA rules, as do the
// items of the OGC API as HTML and the admin UI's Server and Records pages under axe; the map
// and the Explore graph have text alternatives (the features in view, the graph as a list)
// that the keyboard works; and the pages work by keyboard alone. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { check } from "../a11y.mjs";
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
const EX = "https://example.org/rail#";

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "ui-tools-a11y-"));
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--ui", "admin,tools"], {
    stdio: ["ignore", "pipe", "pipe"],
  });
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
  for (let i = 0; i < 600; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
  if (server) await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page in `theme` that reaches only the test's server; errors on it fail the test. */
async function open(t, theme = "light", viewport = { width: 1400, height: 950 }) {
  const context = await browser.newContext({ viewport, colorScheme: theme });
  await context.addInitScript((th) => {
    try {
      localStorage.setItem("tripletrail-theme", th);
      localStorage.setItem("tripletrail-tour", "9999");
    } catch (e) { /* a page without storage (about:blank) */ }
  }, theme);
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

/** Waits until nothing on the page has been read for 400 ms. Search reads its facets again 250 ms
 * after a change and dims them meanwhile, which lowers their contrast (#1948). */
async function settled(page) {
  await page.waitForFunction(() => {
    const now = performance.now();
    if (window.quietSince === undefined || document.querySelector("[aria-busy=true]")) window.quietSince = now;
    return now - window.quietSince >= 400;
  });
  await page.evaluate(() => { delete window.quietSince; });
}

/** Fails with every problem the check and axe find on the page as it is (a frame: the check only,
 * since axe takes the page's frames along). */
async function passes(page, where, options = {}) {
  const { axeKnown = [], axeOnly = false, ...rest } = options;
  await settled(page);
  const problems = axeOnly ? [] : [...new Set(await check(page, rest))];
  if (typeof page.mainFrame === "function") {
    const { violations } = await new AxeBuilder({ page }).withTags(AXE_TAGS).disableRules(axeKnown).analyze();
    for (const v of violations) {
      problems.push(`axe ${v.id}: ${v.help}: ` + v.nodes.slice(0, 3).map((n) => n.target.join(" ")).join(", "));
    }
  }
  assert.deepEqual(problems, [], where + ":\n  " + problems.join("\n  "));
}

const BXS = encodeURIComponent(EX + "BXS");

for (const theme of ["light", "dark"]) {
  test(`every tool and its main states pass the checks (${theme})`, async (t) => {
    const page = await open(t, theme);
    // The start page, and its results.
    await page.goto(base + "/~/");
    await page.locator("#start-q").waitFor();
    await passes(page, "start");
    await page.fill("#start-q", "Brussels");
    await page.press("#start-q", "Enter");
    await page.locator("#start-results a").first().waitFor();
    await passes(page, "start, results");
    // Search: the table of a class.
    await page.goto(base + "/~/ds/search");
    await page.locator("#sb-results tbody tr").first().waitFor();
    await passes(page, "search");
    await page.locator("#sb-facet-where > summary").click();
    await page.locator("#sb-where-rel").selectOption("dwithin");
    await page.fill("#sb-where-place", "Brussels");
    await page.locator("#sb-where-list [role=option]").first().waitFor();
    await passes(page, "search, a place");
    for (const way of ["point", "geometry"]) {
      await page.locator("#sb-where-way").selectOption(way);
      await page.locator(".sb-where-way:not([hidden]) button").click();
      if (way === "geometry") await page.locator("#sb-where-wrong:not(:empty)").waitFor();
      await passes(page, "search, a " + way);
    }
    // Near another class, with one of its own facets open.
    await page.locator("#sb-near-class").selectOption({ label: "Station" });
    await page.locator("#sb-near .sb-facet > summary", { hasText: "code" }).click();
    await page.locator("#sb-near .sb-fv").first().waitFor();
    await passes(page, "search, near another class");
    // The results on a map, with its drawing tools and one of them on.
    await page.getByRole("radio", { name: "Map" }).click();
    await page.locator(".sb-map[data-ready]").waitFor();
    await page.getByRole("button", { name: "Map tools" }).click();
    await page.locator("#sb-map-tools").getByRole("button", { name: "Polygon" }).click();
    await passes(page, "search, drawing on the map");
    // The map, a feature open beside it, and the features in view.
    await page.goto(base + "/~/ds/map");
    await page.locator("#map-layers").getByText("Station").waitFor();
    await page.locator("#map-inview summary").click();
    await page.locator("#map-inview-list li, .map-inview-list li").first().waitFor();
    await passes(page, "map");
    await page.locator(".map-inview-list button").first().click();
    await page.locator("#map-detail:not([hidden])").waitFor();
    await passes(page, "map, a feature");
    // A layer switched off (#1820): its name stays readable.
    await page.locator("#map-layers .map-eye").first().click();
    await page.locator("#map-layers .map-layer.map-hidden").first().waitFor();
    await passes(page, "map, a layer off");
    // Explore, with the graph as a list.
    await page.goto(base + "/~/ds/explore?iri=" + BXS);
    await page.locator(".ex-node", { hasText: "S01" }).first().waitFor();
    await page.locator(".ex-as-list summary").click();
    await page.locator(".ex-as-list-nodes > li").first().waitFor();
    await passes(page, "explore");
    // Describe, and the description in its frame.
    await page.goto(base + "/~/ds/describe?iri=" + BXS);
    await page.frameLocator("#describe-frame").getByText("Brussels-South").first().waitFor();
    await passes(page, "describe");
    // The frame holds the page as srcdoc (about:srcdoc), so it is found by its element (#1431).
    await passes(await page.locator("#describe-frame").elementHandle().then((h) => h.contentFrame()), "describe, the frame", { focus: false });
    // Query: MatGUI on the dataset.
    await page.goto(base + "/~/ds/query");
    await page.locator("#yasgui .CodeMirror").first().waitFor();
    // MatGUI's own finding: its editor's resize bar has no aria-valuenow (Matdata-eu/MatGUI#348).
    await passes(page, "query", { axeKnown: ["aria-required-attr"] });
    // The API page: Swagger UI over the REST API's definition (#1489).
    await page.goto(base + "/~/ds/api");
    await page.locator("#page-api .swagger-ui .info .title").waitFor();
    // Swagger UI puts a link inside each operation's summary button: its own structure.
    await passes(page, "api", { axeKnown: ["nested-interactive"] });
    // The GraphQL page (#1493): the schema, the editor with an example, and an answer.
    await page.goto(base + "/~/ds/graphql");
    await page.locator("#gq-examples option").nth(1).waitFor({ state: "attached" });
    await page.locator("#page-graphql .gq-type").first().waitFor();
    await page.click("#gq-run");
    await page.locator("#gq-out", { hasText: '"data"' }).waitFor();
    await passes(page, "graphql");
    // Not found, and the sign-in dialog.
    await page.goto(base + "/~/nope/map");
    await page.locator("#page-missing").waitFor();
    await passes(page, "not found");
    await page.click("#tools-sign-in");
    await page.getByRole("dialog").waitFor();
    await passes(page, "sign in");
  });
}

/** Loads `url` and runs axe on it once `ready` shows, in both themes (#1820), and again after
 *  each of `more`: what the page does then, and its name. */
function axePasses(where, url, ready, more = [], viewport) {
  for (const theme of ["light", "dark"]) {
    test(`${where} passes axe (${theme})`, async (t) => {
      const page = await open(t, theme, viewport);
      await page.goto(base + url);
      await page.locator(ready).first().waitFor();
      await passes(page, where, { axeOnly: true });
      for (const [state, act] of more) {
        await act(page);
        await page.locator(ready).first().waitFor();
        await passes(page, `${where}, ${state}`, { axeOnly: true });
      }
    });
  }
}

axePasses("the OGC items page", "/ds/ogc/collections/Station/items?f=html", "svg.sketch a");
axePasses("the Server page", "/$/ui/server", "#server-stats dd");
axePasses("the Records grid", "/$/ui/records/ds/Station", "#records-table .tabulator-row .tabulator-cell", [
  ["in pages", async (page) => {
    await page.evaluate(() => localStorage.setItem("tripletrail-records-paging", "pages"));
    await page.reload();
    await page.locator("#records-table .tabulator-paginator").waitFor();
  }],
  ["edited", async (page) => {
    await page.click("#records-edit-cells");
    await page.locator("#records-table .tabulator-range-overlay").waitFor({ state: "attached" });
  }],
]);

test("the features in view list the map as text, and open one by keyboard", async (t) => {
  const page = await open(t);
  await page.goto(base + "/~/ds/map");
  await page.locator("#map-layers").getByText("Station").waitFor();
  const summary = page.locator("#map-inview summary");
  await summary.focus();
  await page.keyboard.press("Enter");
  const item = page.locator(".map-inview-list button", { hasText: "Brussels-South" });
  await item.waitFor();
  assert.match(await page.locator(".map-inview-status").textContent(), /features? in view/);
  await item.focus();
  await page.keyboard.press("Enter");
  await page.locator("#map-detail:not([hidden])").waitFor();
  await page.frameLocator("#map-detail iframe").getByText("Brussels-South").first().waitFor();
});

test("Search with its More menu, and a long GraphQL query, pass axe (#2105)", async (t) => {
  const page = await open(t);
  const classes = [...Array(14)].map((_, i) => ({ id: "C" + i, title: "Class " + i, class: EX + "C" + i, count: 60 - i, geometry: false, properties: [] }));
  await page.route(/\/ds\/search\/classes/, (route) => route.fulfill({ contentType: "application/json", body: JSON.stringify({ classes }) }));
  await page.route(/\/ds\/search\/results/, (route) => route.fulfill({ contentType: "application/json",
    body: JSON.stringify({ class: "C0", title: "Class 0", count: 0, offset: 0, more: false, columns: [], sparql: "", rows: [] }) }));
  await page.goto(base + "/~/ds/search");
  await page.getByRole("button", { name: "More (10)" }).waitFor();
  await passes(page, "search with More", { axeOnly: true });
  await page.getByRole("button", { name: "More (10)" }).click();
  await passes(page, "search with More open", { axeOnly: true });
  await page.goto(base + "/~/ds/graphql");
  await page.locator(".cm-content").click();
  await page.keyboard.insertText("{\n" + "  # a line\n".repeat(120) + "}");
  await page.waitForFunction(() => { const s = document.querySelector(".cm-scroller"); return s.scrollHeight > s.clientHeight + 20; });
  await passes(page, "a long GraphQL query", { axeOnly: true });
});

test("the graph as a list names each node and its links, and opens a node by keyboard", async (t) => {
  const page = await open(t);
  await page.goto(base + "/~/ds/explore?iri=" + BXS);
  await page.locator(".ex-node", { hasText: "S01" }).first().waitFor();
  // The graph is a group of buttons for a screen reader, not one image.
  assert.equal(await page.locator("svg.ex-graph").getAttribute("role"), "group");
  assert.equal(await page.locator("svg.ex-graph").getAttribute("aria-label"), "The graph around Brussels-South");
  await page.locator(".ex-as-list summary").focus();
  await page.keyboard.press("Enter");
  const start = page.locator(".ex-as-list-nodes > li", { hasText: "Brussels-South" }).first();
  await start.waitFor();
  assert.match(await start.textContent(), /hasGeometry → /);
  assert.match(await start.textContent(), /← \w+ of S01/);
  const s01 = page.locator(".ex-as-list-nodes > li > button", { hasText: /^S01$/ });
  await s01.focus();
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelector(".ex-node.selected")?.textContent.includes("S01"));
  assert.equal(await s01.getAttribute("aria-pressed"), "true");
});

test("the start page works by keyboard alone: a dataset, a search, a result", async (t) => {
  const page = await open(t);
  await page.goto(base + "/~/");
  await page.locator("#start-q").waitFor();
  // The cursor starts in the search box; the skip link is the page's first stop, to the content.
  assert.equal(await page.evaluate(() => document.activeElement?.id), "start-q");
  assert.equal(await page.evaluate(() => document.querySelector("a[href], button, input, select")?.className), "skip-link");
  assert.equal(await page.locator(".skip-link").getAttribute("href"), "#main");
  await page.keyboard.type("Brussels-South");
  await page.keyboard.press("Enter");
  const hit = page.locator("#start-results a", { hasText: "Brussels-South" }).first();
  await hit.waitFor();
  await hit.focus();
  await page.keyboard.press("Enter");
  await page.waitForURL(base + "/~/ds/describe?iri=" + BXS);
});

test("the check finds what it checks for", async (t) => {
  const page = await open(t);
  await page.setContent(`<!doctype html><html><head><style>
      body { background: #fff; color: #222; } .faint { color: #aaa; } .bare:focus { outline: none; }
    </style></head><body>
    <button><svg width="10" height="10"></svg></button>
    <input placeholder="Name">
    <img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">
    <p class="faint">Hard to read</p>
    <a href="#x" class="bare">Plain link</a>
    <iframe srcdoc="x"></iframe>
    <span id="twice"></span><span id="twice"></span>
  </body></html>`);
  const problems = await check(page);
  const has = (re) => assert.ok(problems.some((p) => re.test(p)), re + " in:\n" + problems.join("\n"));
  has(/^3\.1\.1:/);
  has(/^4\.1\.2: no accessible name: <button>/);
  has(/^1\.3\.1: field named by its placeholder alone/);
  has(/^1\.1\.1: no accessible name: <img>/);
  has(/^1\.4\.3: contrast 2\.\d+:1 .*Hard to read/);
  has(/^2\.4\.7: no visible focus: <a> "Plain link"/);
  has(/^4\.1\.2: frame without a title/);
  has(/^4\.1\.1: id "twice"/);
});
axePasses("the Search page", "/$/ui/search/ds", ".sb-tab[aria-selected=true] .sb-tab-count");

// The admin pages at phone width (#2271), where their tables scroll sideways.
for (const [name, path, ready] of [
  ["Datasets", "datasets", "#datasets-table tbody tr"],
  ["Search", "search/ds", ".sb-tab[aria-selected=true] .sb-tab-count"],
  ["Records", "records/ds/Station", "#records-table .tabulator-row .tabulator-cell"],
  ["Workbench", "workbench", "#page-workbench .table-wrap"],
  ["Tasks and backups", "tasks", "#page-tasks .table-wrap"],
  ["Server", "server", "#server-stats dd"],
]) axePasses(`the ${name} page on a phone`, "/$/ui/" + path, ready, [], { width: 390, height: 844 });
