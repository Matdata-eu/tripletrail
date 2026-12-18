// The Map and Explore pages with a shapes profile in their link (#1367): the map asks for the
// profile's collections, draws only those, and its describe links keep the profile. In
// Chromium, on the guide's sample network with stations in one profile and sections in another.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync } from "node:fs";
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
const network = join(workspace, "docs", "guide", "data", "network.ttl");
const EX = "https://example.org/rail#";

const SHAPES = `@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix ex: <https://example.org/rail#> .
ex:Riders a tts:Profile .
ex:Works a tts:Profile .
ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:inProfile ex:Riders ;
  tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .
ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ; tts:inProfile ex:Works ;
  tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .
`;

let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const location = mkdtempSync(join(tmpdir(), "tt-map-profile-"));
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", location, "--load", network], {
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
  for (let i = 0; i < 200; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  const put = await fetch(base + "/$/datasets/ds/shapes/files/profiles.ttl", {
    method: "PUT", headers: { "Content-Type": "text/turtle" }, body: SHAPES,
  });
  assert.ok(put.ok, await put.text());
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

test("the Map page draws the collections of the profile in its link", async (t) => {
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const riders = encodeURIComponent(EX + "Riders");
  const tiles = [];
  page.on("request", (r) => { if (r.url().includes("/ds/tiles/")) tiles.push(r.url()); });
  const tile = page.waitForResponse((r) => /\/ds\/tiles\/all\/\d+\/\d+\/\d+\.mvt/.test(r.url()) && r.status() === 200);
  await page.goto(base + "/$/ui/map/ds?profile=" + riders);
  await page.locator("#map-layers").getByText("Station").first().waitFor();
  const drawn = await tile;
  assert.ok(drawn.url().includes("profile=" + riders), drawn.url());
  assert.equal(await page.locator("#map-layers").getByText("Section").count(), 0);
  assert.ok(tiles.some((u) => u.includes("/style.json?profile=" + riders)), tiles.join("\n"));
  // The link keeps the profile as the page writes its state.
  assert.ok(new URL(page.url()).searchParams.getAll("profile").includes(EX + "Riders"), page.url());
  // A feature's Explore link keeps the profile, beside the feature's IRI.
  const find = page.getByPlaceholder("Find a feature by name…");
  await find.fill("Leuven");
  await page.locator("#map-found li").first().waitFor();
  await find.press("Enter");
  const explore = page.locator("#map-detail a", { hasText: "Explore" });
  await explore.waitFor();
  await explore.click();
  await page.waitForURL((u) => u.pathname.includes("/explore/"));
  const at = new URL(page.url()).searchParams;
  assert.equal(at.get("iri"), EX + "LV", page.url());
  assert.deepEqual(at.getAll("profile"), [EX + "Riders"], page.url());
});

test("Explore asks for the classes of the profile in its link", async (t) => {
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  t.after(() => context.close());
  const works = encodeURIComponent(EX + "Works");
  const asked = page.waitForRequest((r) => r.url().includes("/ds/search/") && r.url().includes("profile=" + works));
  await page.goto(base + "/$/ui/explore/ds?iri=" + encodeURIComponent(EX + "BXS") + "&profile=" + works);
  await asked;
  // Starting again from another node keeps the profile.
  await page.locator(".ex-node").nth(1).waitFor();
  await page.locator(".ex-node").nth(1).click();
  await page.getByRole("button", { name: "Start here" }).click();
  await page.waitForURL((u) => u.searchParams.get("iri") !== EX + "BXS");
  assert.deepEqual(new URL(page.url()).searchParams.getAll("profile"), [EX + "Works"], page.url());
  const links = await page.locator("a[href*='/explore/']").evaluateAll((as) => as.map((a) => a.href));
  for (const href of links) assert.ok(new URL(href).searchParams.getAll("profile").includes(EX + "Works"), href);
});
