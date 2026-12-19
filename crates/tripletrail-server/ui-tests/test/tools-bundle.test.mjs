// The static tools bundle (#47): `tripletrail tools-bundle` writes the tools app as files, a
// plain web server (here a small one of the test's, with 404.html for the deep links) serves
// them on another origin, and they read from a TripleTrail server that allows that origin with
// `--cors`. The pages, files and address stay on the bundle's site; the data comes from the
// server; a bundle of another tools API, or a server that does not answer, says so.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve, extname, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const { chromium } = createRequire(import.meta.url)("playwright");

const here = dirname(fileURLToPath(import.meta.url));
const workspace = join(here, "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");
const network = join(workspace, "docs", "guide", "data", "network.ttl");
const EX = "https://example.org/rail#";
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".css": "text/css", ".json": "application/json", ".svg": "image/svg+xml" };

let server;
let browser;
let base;
let dir;
let files;
let site;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "ui-tools-bundle-"));
  // A static web server: a file, else 404.html with a 404, as static hosts answer.
  files = createServer((req, res) => {
    const path = normalize(decodeURIComponent(new URL(req.url, "http://x").pathname));
    let file = join(dir, path.endsWith("/") ? path + "index.html" : path);
    let status = 200;
    if (!file.startsWith(dir) || !existsSync(file) || !statSync(file).isFile()) { file = join(dir, "404.html"); status = 404; }
    res.writeHead(status, { "Content-Type": TYPES[extname(file)] || "application/octet-stream" });
    res.end(readFileSync(file));
  });
  await new Promise((r) => files.listen(0, "127.0.0.1", r));
  site = "http://localhost:" + files.address().port;
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--ui", "tools", "--cors", site, "--frame-ancestors", site], {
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
  execFileSync(bin, ["tools-bundle", dir, "--endpoint", base + "/"], { stdio: "pipe" });
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  files?.close();
  server?.kill();
  if (server) await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page on the bundle's site; `change` (`{file, edit(text)}`) rewrites a file of the bundle on
 *  the way. */
async function open(t, change) {
  const context = await browser.newContext({ viewport: { width: 1400, height: 950 } });
  const elsewhere = [];
  await context.route("**/*", async (route) => {
    const url = route.request().url();
    if (change && url.startsWith(site + change.file)) {
      const r = await route.fetch();
      return route.fulfill({ response: r, body: change.edit(await r.text()) });
    }
    if (url.startsWith(site + "/") || url.startsWith(base + "/")) return route.continue();
    elsewhere.push(url);
    return route.abort();
  });
  const page = await context.newPage();
  const errors = [];
  const asked = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("request", (r) => asked.push(r.url()));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return { page, asked, elsewhere };
}

test("the bundle's start page reads the server's datasets and finds a resource", async (t) => {
  const { page, asked } = await open(t);
  await page.goto(site + "/");
  await page.locator("#start-q").waitFor();
  await page.locator("#start-ds option[value=ds]").waitFor({ state: "attached" });
  await page.fill("#start-q", "Brussels-South");
  await page.press("#start-q", "Enter");
  const hit = page.locator("#start-results a", { hasText: "Brussels-South" }).first();
  await hit.waitFor();
  await hit.click();
  // The address stays on the bundle's site, without /~/; the description comes from the server.
  await page.waitForURL(site + "/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
  const frame = page.frameLocator("#describe-frame");
  await frame.getByText("Brussels-South").first().waitFor();
  // The frame is of the server's origin, not the bundle's: the tool's own Open-in row stands
  // for the page's Open in map and Explore all the same (#1418), also after a link in the frame.
  await frame.locator("details.menu summary", { hasText: "Export" }).waitFor();
  assert.equal(await frame.locator("[data-open-in]").count(), 0);
  await frame.getByText("Incoming links").first().click();
  await frame.locator(`a[href*="${encodeURIComponent(EX + "S01")}"]:visible`).first().click();
  await frame.getByText("S01").first().waitFor();
  await frame.locator("details.menu summary", { hasText: "Export" }).waitFor();
  assert.equal(await frame.locator("[data-open-in]").count(), 0);
  assert.ok(asked.includes(base + "/~/config.json"), "the datasets come from the server");
  assert.ok(!asked.some((u) => u.startsWith(site + "/~")), "nothing asked of the bundle under /~/");
  assert.equal(await page.locator(".tools-bundle-note").count(), 0);
});

test("a deep link opens the tool (404.html), and the query editor asks the server", async (t) => {
  const { page, asked } = await open(t);
  await page.goto(site + "/ds/explore?iri=" + encodeURIComponent(EX + "BXS"));
  await page.locator(".ex-node", { hasText: "S01" }).first().waitFor();
  // The map: its layers and tiles from the server, past MapLibre's workers too.
  await page.click("#tools-tabs >> text=Map");
  await page.waitForURL(site + "/ds/map");
  await page.locator("#map-layers").getByText("Station").waitFor();
  await page.waitForFunction(() => document.querySelector("#map-canvas canvas"));
  // No admin action for the bundle's readers (#1417).
  assert.equal(await page.getByText("Configure with AI").count(), 0);
  await page.click("#tools-tabs >> text=Query");
  await page.waitForURL(site + "/ds/query");
  await page.locator("#yasgui .CodeMirror").first().waitFor();
  // MatGUI's endpoint is the server's, which it asks (with the bundle's page as the origin).
  const endpoint = await page.evaluate(async () =>
    (await import(document.documentElement.dataset.assets + "tools/query.js")).matgui().getTab().getEndpoint());
  assert.equal(endpoint, base + "/ds/sparql");
  await page.click(".topbar .brand");
  await page.waitForURL(site + "/");
  assert.ok(!asked.some((u) => u.startsWith(site + "/ds/") && !u.startsWith(site + "/ds/explore") && !/\/ds\/(map|query)$/.test(u)),
    "no data asked of the bundle's site: " + asked.filter((u) => u.startsWith(site + "/ds/")).join(" "));
});

test("a bundle of another tools API says it does not match the server", async (t) => {
  const { page } = await open(t, { file: "/boot.js", edit: (text) => text.replace("const TOOLS_API = 1;", "const TOOLS_API = 99;") });
  await page.goto(site + "/");
  await page.locator(".tools-bundle-note", { hasText: "do not match" }).waitFor();
  assert.match(await page.locator(".tools-bundle-note").textContent(), /tools API 99.*tools API 1\b/s);
});

test("a server that does not answer is named, with what to check", async (t) => {
  const { page } = await open(t, { file: "/config.json", edit: () => JSON.stringify({ endpoint: "http://127.0.0.1:9" }) });
  await page.goto(site + "/");
  const note = page.locator(".tools-bundle-note", { hasText: "did not answer" });
  await note.waitFor();
  assert.match(await note.textContent(), /--cors http:\/\/localhost:\d+/);
});
