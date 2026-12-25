// The web UI for an anonymous caller under the example limits of docs/server.md (#1805), in
// Chromium: a first visit loads every page completely, without a 429. `TRIPLETRAIL_BIN` names
// the `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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

const dir = mkdtempSync(join(tmpdir(), "tt-limits-anonymous-"));
let browser;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  // The example of the reference itself, so that it stays one that works.
  const docs = readFileSync(join(workspace, "docs", "server.md"), "utf8");
  const example = docs.match(/```json\n(\s*\{\s*"callers": [\s\S]*?)```/)[1];
  assert.ok(JSON.parse(example).callers.anonymous.requestsPerMinute);
  writeFileSync(join(dir, "limits.json"), example);
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  rmSync(dir, { recursive: true, force: true });
});

/** A server whose callers have asked nothing yet. */
async function start() {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--ui", "admin,tools", "--limits", join(dir, "limits.json")],
    { stdio: ["ignore", "pipe", "pipe"] });
  const base = await new Promise((resolve, reject) => {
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
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  return { child, base };
}

for (const [path, shown] of [
  ["/$/ui/", "#datasets-table tbody tr"],
  ["/$/ui/map", "#page-map canvas"],
  ["/$/ui/search", "#page-search table tbody tr"],
  ["/~/ds/", "table tbody tr"],
  ["/~/ds/map", "canvas"],
]) {
  test(`a first anonymous visit of ${path} gets no 429`, async () => {
    const { child, base } = await start();
    const context = await browser.newContext();
    try {
      await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
      await context.route((url) => !url.href.startsWith(base), (route) => route.abort());
      const page = await context.newPage();
      const refused = [];
      let asked = 0;
      page.on("response", (r) => { asked++; if (r.status() === 429) refused.push(r.url()); });
      await page.goto(base + path);
      await page.waitForSelector(shown);
      await page.waitForLoadState("networkidle");
      assert.deepEqual(refused, []);
      assert.ok(asked > 20, `${asked} requests`);
    } finally {
      await context.close();
      child.kill();
    }
  });
}
