// A shapes profile in `--tools-config` (#1401): every request the tools make to a dataset's
// readers carries `profile=`, in Search, Map, Describe and Explore, so Search shows only the
// profile's classes; a dataset without one asks with none; an unknown one shows the server's 400. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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
  - name: odd
    profile: "${EX}Nope"
`);
  server = spawn(bin, [
    "serve", "--bind", "127.0.0.1:0", "--location", join(dir, "data"), "--dataset", "rail", "--dataset", "plain", "--dataset", "odd",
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
ex:Ops a tts:Profile .
ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; sh:name "Station" ; tts:inProfile ex:Public .
ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ; sh:name "Section" ; tts:inProfile ex:Ops .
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
  assert.deepEqual(profiles, { rail: PROFILE, plain: null, odd: EX + "Nope" });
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

test("Search under the app's profile shows fewer classes than without it (#1401)", async (t) => {
  const ids = async (q) => (await (await fetch(`${base}/rail/search/classes${q}`)).json()).classes.map((c) => c.id);
  const all = await ids("");
  const inProfile = await ids("?profile=" + encodeURIComponent(PROFILE));
  // The dataset's search without a profile has both classes; the profile leaves Section out.
  // A shape that only puts its class in a profile keeps the class's id (#1419).
  assert.ok(all.includes("Station") && all.includes("Section"), all.join(", "));
  assert.ok(inProfile.includes("Station") && !inProfile.includes("Section"), inProfile.join(", "));
  const { page } = await open(t);
  await page.goto(`${base}/~/rail/search`);
  await page.locator("#sb-tabs [role=tab]").first().waitFor();
  const tabs = (await page.locator("#sb-tabs [role=tab]").allInnerTexts()).map((x) => x.trim());
  assert.equal(tabs.length, inProfile.length, tabs.join(" | "));
  assert.ok(tabs.length < all.length, `${tabs.length} tabs, ${all.length} classes without the profile`);
  assert.ok(tabs.some((x) => /Station/.test(x)), tabs.join(" | "));
  assert.ok(!tabs.some((x) => /Section/.test(x)), tabs.join(" | "));
});

test("an unknown profile shows the server's 400 in the tools' error box (#1401)", async (t) => {
  const r = await fetch(`${base}/odd/search/classes?profile=` + encodeURIComponent(EX + "Nope"));
  assert.equal(r.status, 400);
  const { page } = await open(t);
  await page.goto(`${base}/~/odd/search`);
  const box = page.locator("#page-search p.error");
  await box.waitFor();
  assert.match(await box.innerText(), /Unknown profile/i);
  assert.equal(await box.locator("button", { hasText: "Retry" }).count(), 1);
});
