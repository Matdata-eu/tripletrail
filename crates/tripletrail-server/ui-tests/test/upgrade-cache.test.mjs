// After an upgrade the pages load this version's editor, map and tables, also in a browser that
// still keeps the files of the version before (#2430). `TRIPLETRAIL_BIN` names the `tripletrail`
// binary (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const here = dirname(fileURLToPath(import.meta.url));
const workspace = join(here, "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");

/** What the version before kept in the browser, at the addresses it used. */
const OLD = [
  "matgui/yasgui.min.js", "matgui/yasgui.min.css", "codemirror/codemirror.min.js",
  "tabulator/tabulator.min.js", "tabulator/tabulator.min.css", "maplibre/maplibre-gl.mjs", "maplibre/maplibre-gl.css",
].map((f) => "/$/ui/vendor/" + f);

const cleanup = [];
after(async () => {
  for (const f of cleanup.reverse()) await f();
});

/** A server on a line with a name, and its port. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-upgrade-"));
  const data = join(dir, "data.ttl");
  writeFileSync(data, `@prefix geo: <http://www.opengis.net/ont/geosparql#> .
<http://example.com/a> a <http://example.com/Road> ; <http://www.w3.org/2000/01/rdf-schema#label> "A" ;
  geo:hasGeometry [ geo:asWKT "LINESTRING(4 50, 4.1 50.1)"^^geo:wktLiteral ] .`);
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", data],
    { stdio: ["ignore", "pipe", "pipe"] });
  cleanup.push(async () => {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
    rmSync(dir, { recursive: true, force: true });
  });
  const port = await new Promise((done, fail) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on https?:\/\/[^/\s]+:(\d+)\//);
      if (m) done(Number(m[1]));
    };
    server.stdout.on("data", look);
    server.stderr.on("data", look);
    server.on("exit", (code) => fail(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 200; i++) {
    const r = await fetch(`http://127.0.0.1:${port}/$/ready`).catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  return port;
}

test("a browser with the old version's files gets the new ones on its first visit (#2430)", async () => {
  const port = await serve();
  // One address before and after the upgrade: before it, the old version's files, with the
  // caching it sent them with.
  let upgraded = false;
  let oldAsked = 0;
  const front = http.createServer((q, r) => {
    if (!upgraded) {
      if (OLD.includes(q.url)) {
        oldAsked++;
        const css = q.url.endsWith(".css");
        r.writeHead(200, { "Content-Type": css ? "text/css" : "text/javascript", "Cache-Control": "public, max-age=86400" });
        return r.end(css ? ":root { --old-file: 1 }" : "globalThis.oldFile = true;");
      }
      r.writeHead(200, { "Content-Type": "text/html" });
      return r.end(OLD.map((f) => (f.endsWith(".css") ? `<link rel="stylesheet" href="${f}">`
        : `<script ${f.endsWith(".mjs") ? 'type="module"' : ""} src="${f}"></script>`)).join(""));
    }
    q.pipe(http.request({ port, host: "127.0.0.1", path: q.url, method: q.method, headers: q.headers }, (a) => {
      r.writeHead(a.statusCode, a.headers);
      a.pipe(r);
    }));
  });
  await new Promise((r) => front.listen(0, "127.0.0.1", r));
  cleanup.push(() => new Promise((r) => { front.closeAllConnections(); front.close(r); }));
  const base = `http://127.0.0.1:${front.address().port}`;
  const browser = await chromium.launch();
  cleanup.push(() => browser.close());
  const context = await browser.newContext({ viewport: { width: 1280, height: 850 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  const page = await context.newPage();
  const old = () => page.evaluate(() => !!globalThis.oldFile || !!getComputedStyle(document.documentElement).getPropertyValue("--old-file"));
  for (let i = 0; i < 2; i++) {
    await page.goto(base + "/", { waitUntil: "load" });
    assert.equal(await old(), true);
  }
  assert.equal(oldAsked, OLD.length, "the browser keeps the old files");

  upgraded = true;
  const files = new Set();
  page.on("response", (r) => {
    const path = new URL(r.url()).pathname;
    if (path.includes("/vendor/")) files.add(path);
  });
  for (const [path, ready] of [
    ["/$/ui/query/ds", ".yasgui .CodeMirror"],
    ["/$/ui/map/ds", ".maplibregl-canvas"],
    ["/$/ui/records/ds?class=Road", "#records-grid .tabulator-row"],
    ["/$/ui/graphql/ds", ".cm-editor"],
    ["/$/ui/api/ds", ".swagger-ui .info"],
    ["/ds/describe?iri=http://example.com/a", "#mg-live-map .maplibregl-canvas"],
  ]) {
    await page.goto(base + path);
    await page.locator(ready).first().waitFor({ state: "attached", timeout: 20000 });
    assert.equal(await old(), false, `${path} runs a file of the version before`);
  }
  for (const f of files) assert.match(f, /^\/(\$\/ui|~)\/assets\/\d[^/]*-[0-9a-f]{12}\/vendor\//);
  for (const f of OLD) {
    const name = f.replace("/$/ui", "");
    assert.ok([...files].some((x) => x.endsWith(name)), `${name} was not loaded: ${[...files]}`);
  }
});
