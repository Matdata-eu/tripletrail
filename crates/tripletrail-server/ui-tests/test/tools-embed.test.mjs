// An embedded view of the tools app (#47): another site that `--frame-ancestors` names frames
// `/~/…?embed=1`. The view has no header or footer, keeps `embed=1` as it moves between tools,
// shows the describe page inside it, and asks for no key. A site the option does not name
// cannot frame it. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail`
// by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { existsSync } from "node:fs";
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
const EX = "https://example.org/rail#";
// The framing sites: a page of this test's own, on loopback like the server (a public site may
// not frame a loopback one at all), and named as `localhost` (HOST) or `127.0.0.1` (OTHER), two
// origins other than the server's.
let sites;
let HOST;
let OTHER;

let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  sites = createServer((req, res) => {
    const src = new URL(req.url, "http://x").searchParams.get("src");
    res.setHeader("Content-Type", "text/html");
    res.end(`<!doctype html><title>Intranet</title><h1>Our network</h1><iframe id="tt" src="${src.replace(/"/g, "&quot;")}" style="width:1100px;height:760px"></iframe>`);
  });
  await new Promise((r) => sites.listen(0, "127.0.0.1", r));
  HOST = "http://localhost:" + sites.address().port;
  OTHER = "http://127.0.0.1:" + sites.address().port;
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--ui", "tools", "--frame-ancestors", HOST + "/"], {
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
  sites?.close();
  server?.kill();
  if (server) await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
});

/** A page of `site` that frames `src` of the test's server; its errors fail the test. */
async function framed(t, site, src) {
  const context = await browser.newContext({ viewport: { width: 1200, height: 900 } });
  await context.route("**/*", (route) => {
    const url = route.request().url();
    return url.startsWith(base) || url.startsWith(site + "/") ? route.continue() : route.abort();
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.goto(site + "/?src=" + encodeURIComponent(src));
  return page;
}

test("a site that --frame-ancestors names shows an embedded view, which stays embedded", async (t) => {
  const iri = EX + "BXS";
  const page = await framed(t, HOST, base + "/~/ds/describe?embed=1&iri=" + encodeURIComponent(iri));
  const app = page.frameLocator("#tt");
  // The view: the describe tool, with the resource, and no header, footer or sign-in.
  await app.locator("#page-describe").waitFor();
  assert.equal(await app.locator(".topbar").isVisible(), false);
  assert.equal(await app.locator("#tools-sign-in").isVisible(), false);
  assert.equal(await app.locator(".sign-in").count(), 0);
  // The resource's page shows in the view's own frame: the server lets the site frame it too.
  const described = app.frameLocator("#describe-frame");
  await described.locator("h1").first().waitFor();
  // Another tool, by a link of the view's: still embedded.
  await app.locator("#describe-cross a", { hasText: "Explore" }).click();
  let url = null;
  for (let i = 0; i < 100 && !url; i++) {
    const f = page.frames().find((f) => /\/~\/ds\/explore/.test(f.url()));
    if (f) url = new URL(f.url()); else await page.waitForTimeout(50);
  }
  assert.ok(url, "the view went to Explore");
  assert.equal(url.searchParams.get("embed"), "1", url.href);
  assert.equal(url.searchParams.get("iri"), iri, url.href);
  assert.equal(await app.locator(".topbar").isVisible(), false);
});

test("a page of the app followed from the description stays in the view, not the framing site", async (t) => {
  const iri = EX + "BXS";
  const page = await framed(t, HOST, base + "/~/ds/describe?embed=1&iri=" + encodeURIComponent(iri));
  const app = page.frameLocator("#tt");
  const described = app.frameLocator("#describe-frame");
  await described.locator("h1").first().waitFor();
  // A link of the description to a page of the app (as a resource's own IRI is, #43).
  await described.locator("body").evaluate((b) => {
    const a = document.createElement("a");
    a.id = "to-map";
    a.href = "/~/ds/map";
    a.textContent = "On the map";
    b.prepend(a);
  });
  await described.locator("#to-map").click();
  let url = null;
  for (let i = 0; i < 100 && !url; i++) {
    const f = page.frames().find((f) => /\/~\/ds\/map/.test(f.url()));
    if (f) url = new URL(f.url()); else await page.waitForTimeout(50);
  }
  assert.ok(url, "the view went to the map");
  assert.equal(url.searchParams.get("embed"), "1", url.href);
  // The framing site is still there, around the view.
  assert.ok(page.url().startsWith(HOST + "/"), page.url());
  await page.locator("h1", { hasText: "Our network" }).waitFor();
  await app.locator("#page-map").waitFor();
  assert.equal(await app.locator(".topbar").isVisible(), false);
});

test("a site that --frame-ancestors does not name cannot frame the app", async (t) => {
  const page = await framed(t, OTHER, base + "/~/ds/search?embed=1");
  await page.waitForTimeout(500);
  const inner = page.frames().find((f) => f !== page.mainFrame());
  // Refused by the policy: the frame holds the browser's error page, not the app.
  assert.ok(!inner.url().startsWith(base), inner.url());
  assert.equal(await inner.locator("#page-search").count(), 0);
});
