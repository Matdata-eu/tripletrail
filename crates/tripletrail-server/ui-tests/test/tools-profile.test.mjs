// A shapes profile in `--tools-config` (#1401): every request the tools make to a dataset with a
// profile carries `profile=`, in Search, Map, Describe and Explore; a dataset without one, none. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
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
const EX = "https://example.org/rail#";
const PROFILE = EX + "Public";
const network = join(workspace, "docs", "guide", "data", "network.ttl");

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "tt-tools-profile-"));
  writeFileSync(join(dir, "tools.yaml"), `datasets:
  - name: rail
    profile: "${PROFILE}"
  - plain
`);
  server = spawn(bin, [
    "serve", "--bind", "127.0.0.1:0", "--location", join(dir, "data"), "--dataset", "rail", "--dataset", "plain",
    "--load", network, "--ui", "tools", "--tools-config", join(dir, "tools.yaml"),
  ], { stdio: ["ignore", "pipe", "pipe"] });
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
  // The profile is one the dataset's shapes declare, so a server that checks it knows it.
  const shapes = `@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
@prefix ex: <${EX}> .
ex:Public a tts:Profile .
ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:inProfile ex:Public .
`;
  const put = await fetch(base + "/$/datasets/rail/shapes/files/profiles.ttl", {
    method: "PUT", headers: { "Content-Type": "text/turtle" }, body: shapes,
  });
  assert.ok(put.ok, `shapes: ${put.status} ${await put.text()}`);
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page that reaches only the test's server, and the requests it makes to datasets. */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1400, height: 950 } });
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  const asked = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("request", (r) => {
    const u = new URL(r.url());
    if (r.url().startsWith(base) && /^\/(rail|plain)\//.test(u.pathname)) asked.push(u);
  });
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return { page, asked };
}

test("config.json gives each dataset its profile (#1401)", async () => {
  const config = await (await fetch(base + "/~/config.json")).json();
  const profiles = Object.fromEntries(config.datasets.map((d) => [d.name, d.profile]));
  assert.deepEqual(profiles, { rail: PROFILE, plain: null });
});

test("every request of the tools to a dataset with a profile carries it (#1401)", async (t) => {
  const { page, asked } = await open(t);
  const iri = EX + "BXS";
  for (const path of ["search", "map", "describe?iri=" + encodeURIComponent(iri), "explore?iri=" + encodeURIComponent(iri)]) {
    await page.goto(`${base}/~/rail/${path}`);
    await page.waitForLoadState("networkidle");
  }
  // Search's classes, the map's style, the describe page and Explore's queries, at least.
  const paths = asked.map((u) => u.pathname);
  for (const want of ["/rail/search/classes", "/rail/tiles/style.json", "/rail/describe", "/rail/sparql"]) {
    assert.ok(paths.includes(want), `${want} was not asked: ${[...new Set(paths)].join(", ")}`);
  }
  // The readers get the profile; the other services (SPARQL) none.
  for (const u of asked) {
    const reader = /^\/rail\/(search|describe|tiles|ogc)(\/|$)/.test(u.pathname);
    assert.equal(u.searchParams.get("profile"), reader ? PROFILE : null, u.pathname + u.search);
  }
});

test("a dataset without a profile is asked without one (#1401)", async (t) => {
  const { page, asked } = await open(t);
  await page.goto(`${base}/~/plain/search`);
  await page.waitForLoadState("networkidle");
  assert.ok(asked.some((u) => u.pathname === "/plain/search/classes"));
  for (const u of asked) assert.equal(u.searchParams.get("profile"), null, u.pathname + u.search);
});
