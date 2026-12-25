// Every request the tools app makes to the server outside /~/ says `X-TripleTrail-Client: tools`
// (#1431), the hint the audit log names as `app`. `TRIPLETRAIL_BIN` names the `tripletrail` binary.

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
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

let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--ui", "tools"], { stdio: ["ignore", "pipe", "pipe"] });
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

test("every request of the tools to the server outside /~/ says X-TripleTrail-Client: tools (#1431)", async () => {
  const context = await browser.newContext({ viewport: { width: 1400, height: 950 } });
  await context.route("**/*", (route) => (route.request().url().startsWith(base) ? route.continue() : route.abort()));
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  const seen = [];
  const missing = [];
  page.on("request", async (r) => {
    const u = new URL(r.url());
    if (!r.url().startsWith(base) || u.pathname.startsWith("/~/") || u.pathname.startsWith("/$/sso/")) return;
    seen.push(u.pathname);
    // Tile images MapLibre asks for itself come through transformRequest, with the headers too.
    if ((await r.allHeaders())["x-tripletrail-client"] !== "tools") missing.push(`${r.resourceType()} ${r.method()} ${u.pathname}`);
  });
  const iri = encodeURIComponent(EX + "BXS");
  for (const [path, ready] of [["search", "#sb-tabs [role=tab]"], ["map", "#map-canvas canvas"], ["explore?iri=" + iri, ".ex-node"],
    ["describe?iri=" + iri, "#describe-frame"], ["query", "#yasgui .CodeMirror"]]) {
    await page.goto(base + "/~/ds/" + path);
    await page.locator(ready).first().waitFor();
    await page.waitForLoadState("networkidle");
  }
  // The description shows, and a link in it opens the next one in the tool.
  const frame = page.frameLocator("#describe-frame");
  await page.goto(base + "/~/ds/describe?iri=" + iri);
  await frame.getByText("Brussels-South").first().waitFor();
  await frame.getByText("Incoming links").first().click();
  await frame.locator(`a[href*="${encodeURIComponent(EX + "S01")}"]:visible`).first().click();
  await page.waitForURL(base + "/~/ds/describe?iri=" + encodeURIComponent(EX + "S01"));
  await frame.getByText("S01").first().waitFor();
  await page.waitForLoadState("networkidle");
  await context.close();
  for (const want of ["/ds/describe", "/ds/ogc/collections", "/ds/search/classes", "/ds/tiles/style.json"]) {
    assert.ok(seen.includes(want), `${want} was not asked: ${[...new Set(seen)].join(", ")}`);
  }
  // The Map page's counts. Search asks a layer's own facets only for a search with conditions (#1728).
  assert.ok(seen.includes("/ds/tiles/facets"), "the layers' facets were not asked");
  assert.deepEqual([...new Set(missing)], [], "requests without the client hint");
  assert.deepEqual(errors, [], "errors on the page");
});
