// The tools app at /~/ (#1334, #1335) as a reader sees it, on a server with the tools only
// (`--ui tools`): the start page finds a resource, and each tool opens from it, with the header's
// cross-links, on the guide's sample network, and nothing asked under /$/. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` of the workspace by default).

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

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--ui", "tools"], {
    stdio: ["ignore", "pipe", "pipe"],
  });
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
  let ready = false;
  for (let i = 0; i < 1200 && !ready; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    ready = !!(r && r.ok && (await r.json()).ready);
    if (!ready) await new Promise((r) => setTimeout(r, 100));
  }
  assert.ok(ready, "the server was not ready after 120 s");
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

/** A page of a fresh context that reaches only the test's server; errors on it, console errors (but the base map's refused tiles)
 *  and failed requests other than the ones a test expects fail the test. */
async function open(t, { allow = [] } = {}) {
  const context = await browser.newContext({ viewport: { width: 1400, height: 950 } });
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (m.type() === "error" && !/Failed to load resource|AJAXError/.test(m.text())) errors.push(m.text()); });
  // The app asks for nothing under /$/ but the sign-in (#1335), the describe page's frame too.
  page.on("request", (r) => {
    const u = new URL(r.url());
    if (r.url().startsWith(base) && u.pathname.startsWith("/$/") && !u.pathname.startsWith("/$/sso/")) errors.push(`asked ${u.pathname}`);
  });
  page.on("response", (r) => {
    const p = new URL(r.url()).pathname;
    if (r.status() >= 400 && r.url().startsWith(base) && !allow.includes(p)) errors.push(`${r.status()} ${p}`);
  });
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

test("with the tools only, / opens the tools app, the admin UI answers 404 and the app's files are its own", async () => {
  const root = await fetch(base + "/", { redirect: "manual" });
  assert.equal(root.status, 302);
  assert.equal(root.headers.get("location"), "/~/");
  assert.equal((await fetch(base + "/$/ui/")).status, 404);
  assert.equal((await fetch(base + "/$/ui/datasets")).status, 404);
  // The tools' files are the app's own, versioned and kept a year (#1335).
  assert.equal((await fetch(base + "/$/ui/tools/shell.js")).status, 404);
  const config = await (await fetch(base + "/~/config.json")).json();
  assert.deepEqual(config.datasets.map((d) => d.name), ["ds"]);
  const shell = await fetch(base + config.assets + "tools/shell.js");
  assert.equal(shell.status, 200);
  assert.equal(shell.headers.get("cache-control"), "public, max-age=31536000, immutable");
});

test("the start page: focus in the search box, a native dataset picker, a name finds its resource", async (t) => {
  const page = await open(t);
  await page.goto(base + "/");
  await page.waitForURL(base + "/~/");
  await page.locator("#start-q").waitFor();
  assert.equal(await page.evaluate(() => document.activeElement?.id), "start-q");
  assert.equal(await page.locator("#start-ds").evaluate((e) => e.tagName), "SELECT");
  assert.equal(await page.locator("#start-ds").inputValue(), "ds");
  await page.fill("#start-q", "Brussels-South");
  await page.press("#start-q", "Enter");
  const hit = page.locator("#start-results a", { hasText: "Brussels-South" }).first();
  await hit.waitFor();
  await hit.click();
  await page.waitForURL(base + "/~/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
  // The server's describe page of the resource, under the header.
  const frame = page.frameLocator("#describe-frame");
  await frame.getByText("Brussels-South").first().waitFor();
  assert.equal(await page.locator("#tools-tabs a[aria-current=page]").textContent(), "Describe");
  assert.match(await page.title(), /^Describe · ds · /);
  // The Documentation button opens the guide where it shows this page (#1464).
  assert.equal(await page.locator("#docs-link").getAttribute("href"), "https://docs.tripletrail.eu/guide/10-maps-and-apis#describe-pages");
});

test("each tool opens from /~/: describe's cross-links, then the header's tabs", async (t) => {
  const page = await open(t);
  await page.goto(base + "/~/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
  await page.frameLocator("#describe-frame").getByText("Brussels-South").first().waitFor();
  // Explore, from the describe page's cross-links.
  await page.click("#describe-cross >> text=Explore");
  await page.waitForURL(base + "/~/ds/explore?iri=" + encodeURIComponent(EX + "BXS"));
  await page.locator(".ex-node", { hasText: "S01" }).first().waitFor();
  // Map, from the header.
  await page.click("#tools-tabs >> text=Map");
  await page.waitForURL(base + "/~/ds/map");
  await page.locator("#map-layers").getByText("Station").waitFor();
  assert.ok(await page.locator("#map-canvas canvas").count(), "the map draws on a canvas");
  assert.equal(await page.locator("#docs-link").getAttribute("href"), "https://docs.tripletrail.eu/guide/10-maps-and-apis#the-map-page");
  // Search.
  await page.click("#tools-tabs >> text=Search");
  await page.waitForURL(base + "/~/ds/search");
  await page.locator("#sb-q").waitFor();
  await page.locator("#sb-results tbody tr").first().waitFor();
  assert.equal(await page.locator("#docs-link").getAttribute("href"), "https://docs.tripletrail.eu/guide/10-maps-and-apis#the-search-page");
  // Query: MatGUI on the dataset's endpoint, with the tools' own tabs.
  await page.click("#tools-tabs >> text=Query");
  await page.waitForURL(base + "/~/ds/query");
  await page.locator("#yasgui .CodeMirror").first().waitFor();
  assert.ok(await page.evaluate(() => Object.keys(localStorage).some((k) => k.includes("tripletrail-tools"))),
    "MatGUI keeps the tools app's tabs under their own name");
  // Back to the start page by the brand.
  await page.click(".topbar .brand");
  await page.waitForURL(base + "/~/");
  await page.locator("#start-q").waitFor();
  assert.equal(await page.locator("#docs-link").getAttribute("href"), "https://docs.tripletrail.eu/guide/10-maps-and-apis#the-tools-app-the-tools-without-the-admin-pages");
});

test("Explore's Open page opens the Describe tool in the same tab, and Back returns (#1502)", async (t) => {
  const page = await open(t);
  const iri = encodeURIComponent(EX + "LV");
  await page.goto(base + "/~/ds/explore?iri=" + iri);
  const open_ = page.locator(".ex-panel a", { hasText: "Open page" });
  await open_.waitFor();
  assert.equal(await open_.getAttribute("target"), null, "not a new tab");
  assert.equal(new URL(await open_.getAttribute("href"), base).pathname, "/~/ds/describe");
  await open_.click();
  await page.waitForURL(base + "/~/ds/describe?iri=" + iri);
  await page.frameLocator("#describe-frame").getByText("Leuven").first().waitFor();
  assert.equal(await page.locator("#tools-tabs a[aria-current=page]").textContent(), "Describe");
  assert.equal(page.context().pages().length, 1, "one tab");
  await page.goBack();
  await page.waitForURL(base + "/~/ds/explore?iri=" + iri);
  await page.locator(".ex-panel a", { hasText: "Open page" }).waitFor();
});

test("an unknown dataset, and an unknown tool, show the not-found page", async (t) => {
  const page = await open(t, { allow: ["/~/nope/map", "/~/ds/nothing"] });
  const r = await page.goto(base + "/~/nope/map");
  assert.equal(r.status(), 404);
  await page.getByRole("heading", { name: "Not found, or not for you" }).waitFor();
  const r2 = await page.goto(base + "/~/ds/nothing");
  assert.equal(r2.status(), 404);
  await page.getByRole("heading", { name: "Not found, or not for you" }).waitFor();
  await page.click("text=Back to the tools");
  await page.waitForURL(base + "/~/");
  await page.locator("#start-q").waitFor();
});

for (const width of [1440, 390]) {
  test(`each control once at ${width} px: the header's dataset picker on the Map, one Open-in set on Describe (#1418)`, async (t) => {
    const page = await open(t);
    await page.setViewportSize({ width, height: 900 });
    await page.goto(base + "/~/ds/map");
    await page.locator("#map-ogc-btn").waitFor();
    // The header's picker, and no second one in the Map's own bar.
    assert.equal(await page.locator("#tools-ds").count(), 1);
    assert.equal(await page.locator("#map-ds").count(), 0);
    assert.equal(await page.locator("#page-map select", { has: page.locator("option[value=ds]") }).count(), 0);
    // Describe: the tool's own row (Explore, Map, Query), not the card's buttons too.
    await page.goto(base + "/~/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
    const frame = page.frameLocator("#describe-frame");
    await frame.getByText("Brussels-South").first().waitFor();
    const cross = (await page.locator("#describe-cross a, #describe-cross button").allInnerTexts()).map((x) => x.trim());
    assert.deepEqual(cross, ["Explore", "Map", "Query"]);
    await frame.locator("details.menu summary", { hasText: "Export" }).waitFor();
    assert.equal(await frame.locator("[data-open-in]").count(), 0);
    assert.equal(await frame.locator("a.btn", { hasText: /^(Open in map|Explore)$/ }).count(), 0);
  });
}

test("the describe page on its own keeps its Open in map and Explore (#1418)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
  await page.getByText("Brussels-South").first().waitFor();
  assert.equal(await page.locator("[data-open-in]").count(), 2);
});

test("the describe card's Export menu saves each format under the resource's name (#1360)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/~/ds/describe?iri=" + encodeURIComponent("https://example.org/rail#BXS"));
  const frame = page.frameLocator("#describe-frame");
  await frame.getByText("Brussels-South").first().waitFor();
  await frame.locator("details.menu summary", { hasText: "Export" }).click();
  const [download] = await Promise.all([page.waitForEvent("download"),
    frame.locator(".menu-items a", { hasText: "Turtle" }).click()]);
  assert.equal(download.suggestedFilename(), "BXS.ttl");
});

test("the tools' Map offers no Configure with AI, a dead button without the admin UI (#1417)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/~/ds/map");
  await page.locator("#map-ogc-btn").waitFor();
  assert.equal(await page.getByText("Configure with AI").count(), 0);
  // No link of the page leads under /$/ (the open() helper fails on any request there too).
  const admin = await page.$$eval("a[href]", (as) => as.map((a) => new URL(a.href).pathname).filter((p) => p.startsWith("/$/")));
  assert.deepEqual(admin, []);
});

for (const width of [1440, 390]) {
  test(`one dataset picker, the header's, on every tool page at ${width} px (#1418, #1428)`, async (t) => {
    const page = await open(t);
    await page.setViewportSize({ width, height: 900 });
    const iri = encodeURIComponent(EX + "BXS");
    for (const [path, ready] of [["search", "#sb-tabs [role=tab]"], ["map", "#map-ogc-btn"], ["explore?iri=" + iri, ".ex-node"],
      ["describe?iri=" + iri, "#describe-frame"], ["query", "#yasgui .CodeMirror"]]) {
      await page.goto(base + "/~/ds/" + path);
      await page.locator(ready).first().waitFor();
      const pickers = await page.$$eval("select", (ss) => ss.filter((s) => s.offsetParent !== null && [...s.options].some((o) => o.value === "ds")).map((s) => s.id || s.getAttribute("aria-label")));
      assert.deepEqual(pickers, ["tools-ds"], `${path.split("?")[0]} at ${width} px`);
    }
  });
}
