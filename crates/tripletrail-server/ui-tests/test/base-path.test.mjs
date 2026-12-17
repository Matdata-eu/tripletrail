// `serve --base-path /tt` (#588), in Chromium, behind a proxy that serves the server under /tt,
// takes the path off, and answers 404 to anything else, as RINF Atlas's nginx does. A describe
// page, its links and its Explore button, the web UI's tabs and a query from its scripts all
// stay under /tt: nothing is asked for at the proxy's root. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import http from "node:http";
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

let browser, server, proxy, origin;
const missed = [];

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--dataset", "net", "--load", network, "--base-path", "/tt"], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  const address = await new Promise((resolve, reject) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on https?:\/\/([^/\s]+)\//);
      if (m) resolve(m[1]);
    };
    server.stdout.on("data", look);
    server.stderr.on("data", look);
    server.on("exit", (code) => reject(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  const [host, port] = address.split(":");
  proxy = http.createServer((req, res) => {
    if (!req.url.startsWith("/tt/")) {
      missed.push(req.url);
      res.writeHead(404);
      return res.end("not under /tt");
    }
    const up = http.request({ host, port, path: req.url.slice("/tt".length), method: req.method, headers: req.headers }, (r) => {
      res.writeHead(r.statusCode, r.headers);
      r.pipe(res);
    });
    up.on("error", (e) => { res.writeHead(502); res.end(String(e)); });
    req.pipe(up);
  });
  await new Promise((resolve) => proxy.listen(0, "127.0.0.1", resolve));
  origin = `http://127.0.0.1:${proxy.address().port}`;
  for (let i = 0; i < 200; i++) {
    const r = await fetch(origin + "/tt/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  proxy?.close();
  server?.kill();
});

async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1300, height: 1000 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  // Nothing from elsewhere (the base map's tiles).
  await context.route("**/*", (route) => (route.request().url().startsWith(origin) ? route.continue() : route.abort()));
  const page = await context.newPage();
  const errors = [], failed = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("response", (r) => { if (r.status() >= 400) failed.push(r.status() + " " + r.url()); });
  const from = missed.length;
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
    assert.deepEqual(failed, [], "failed requests");
    assert.deepEqual(missed.slice(from), [], "requests outside /tt");
  });
  return page;
}

const station = encodeURIComponent("https://example.org/rail#BXC");

test("a describe page, its links and its Explore button stay under the base path", async (t) => {
  const page = await open(t);
  await page.goto(`${origin}/tt/net/describe?iri=${station}`, { waitUntil: "networkidle" });
  assert.equal(await page.title(), "Brussels-Central");
  // describe.js ran: the sections are tabs.
  await page.waitForSelector("#mg-live-map:not([hidden])");
  const link = page.locator("a[href*='/describe?iri=']:not([href*='BXC'])").first();
  assert.match(await link.getAttribute("href"), /^\/tt\/net\/describe\?iri=/);
  await Promise.all([page.waitForURL(/\/tt\/net\/describe\?iri=/), link.click()]);
  await page.goto(`${origin}/tt/net/describe?iri=${station}`, { waitUntil: "networkidle" });
  // The tools app is served too (the --ui default, #46): Explore opens there, under the path.
  await Promise.all([page.waitForURL(/\/tt\/~\/net\/explore\?iri=/), page.locator("a.btn[href*='/explore']").click()]);
  await page.waitForLoadState("networkidle");
  assert.equal(await page.evaluate(() => document.body.dataset.page), "explore");
});

test("the web UI's tabs and its scripts' requests stay under the base path", async (t) => {
  const page = await open(t);
  await page.goto(`${origin}/tt/$/ui/query/net`, { waitUntil: "networkidle" });
  // A root path from a script reaches the server under /tt.
  const n = await page.evaluate(async () => {
    const r = await fetch("/net/sparql?query=" + encodeURIComponent("SELECT (COUNT(*) AS ?n) { ?s ?p ?o }"),
      { headers: { Accept: "application/sparql-results+json" } });
    return (await r.json()).results.bindings[0].n.value;
  });
  assert.ok(Number(n) > 100, n);
  for (const name of ["datasets", "map", "search"]) {
    const tab = page.locator(`a[data-route][href$='/${name}']`).first();
    assert.match(await tab.getAttribute("href"), /^\/tt\/\$\/ui\//);
    await tab.evaluate((a) => a.click());
    await page.waitForFunction((n) => document.body.dataset.page === n, name);
    assert.match(new URL(page.url()).pathname, new RegExp("^/tt/\\$/ui/" + name));
  }
  await page.waitForLoadState("networkidle");
});

test("the Map page's OGC API panel shows URLs under the base path", async (t) => {
  const page = await open(t);
  await page.goto(`${origin}/tt/$/ui/map/net`, { waitUntil: "networkidle" });
  await page.click("#map-ogc-btn");
  await page.waitForSelector("#map-ogc-url");
  assert.equal((await page.textContent("#map-ogc-url")).trim(), `${origin}/tt/net/ogc`);
  await page.waitForSelector(".map-ogc-layer code.map-ogc-url");
  for (const url of await page.locator(".map-ogc-layer code.map-ogc-url").allTextContents()) {
    assert.ok(url.startsWith(`${origin}/tt/net/ogc/collections/`), url);
  }
  assert.match(await page.getAttribute("#map-ogc-browse", "href"), /^http:\/\/127\.0\.0\.1:\d+\/tt\/net\/ogc\/collections/);
  await page.waitForSelector(".map-ogc-edit:not(:empty)");
  await page.waitForLoadState("networkidle");
});
