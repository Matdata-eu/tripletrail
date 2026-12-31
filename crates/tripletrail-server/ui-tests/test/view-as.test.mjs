// Records and Search while an admin views as someone else (#2629), in Chromium: both pages show
// what that caller sees, as Explore does, and offer no change.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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

const PUBLISHED = "https://example.org/graphs/published";
const RAIL = "https://example.org/rail#";
const dir = mkdtempSync(join(tmpdir(), "tt-view-as-"));
let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  // Twelve sections, two of them published. Anyone reads those; the editors read and write all.
  const section = (i) => `<${RAIL}S${i}> a rail:Section ; rdfs:label "S${i}" ; rail:line "${i < 3 ? 25 : 36}" ;
    geo:hasGeometry [ geo:asWKT "POINT(4.${i} 50.${i})"^^geo:wktLiteral ] .`;
  const all = Array.from({ length: 12 }, (_, i) => i + 1);
  writeFileSync(join(dir, "data.trig"), `@prefix rail: <${RAIL}> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
${all.filter((i) => i > 2).map(section).join("\n")}
<${PUBLISHED}> { ${all.filter((i) => i < 3).map(section).join("\n")} }
`);
  writeFileSync(join(dir, "policies.ttl"), `@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
<urn:p:open> a sg:Policy ; sg:agent sg:Anyone ; sg:readGraph <${PUBLISHED}> .
<urn:p:editors> a sg:Policy ; sg:group "editors" ; sg:readAllGraphs true ; sg:writeAllGraphs true .
`);
  writeFileSync(join(dir, "auth.json"), JSON.stringify({
    auth: { anonymous: true, apiKeys: [{ sha256: createHash("sha256").update("ops-key").digest("hex"), agent: "https://example.org/ops", groups: ["tripletrail:admin"] }] },
    datasets: { ds: { policies: ["policies.ttl"] } },
  }));
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--dataset", "ds", "--load", join(dir, "data.trig"), "--union-default-graph", "ds",
    "--auth-config", join(dir, "auth.json")], { stdio: ["ignore", "pipe", "pipe"] });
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
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  if (server) {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  }
  rmSync(dir, { recursive: true, force: true });
});

/** The page at `path` for the admin, viewing as `as` (`{agent, groups}`) when given. */
async function open(path, as) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript((as) => {
    localStorage.setItem("tripletrail-tour", "9999");
    localStorage.setItem("tripletrail-admin-token", "ops-key");
    // Once: a page may stop viewing as someone.
    if (as && !sessionStorage.getItem("set")) sessionStorage.setItem("tripletrail-view-as", JSON.stringify(as));
    sessionStorage.setItem("set", "yes");
  }, as);
  await context.route((url) => !url.href.startsWith(base), (route) => route.abort());
  const page = await context.newPage();
  await page.goto(base + "/$/ui/" + path);
  return page;
}

const ANYONE = { agent: null, groups: [] };
const EDITOR = { agent: "https://example.org/people/eva", groups: ["editors"] };
/** The names of the sections that the grid of Records shows. */
const rows = (page, n) => page.waitForFunction((n) => document.querySelectorAll("#page-records .tabulator-row").length === n, n);
const CHANGES = "#records-new, #records-edit-cells, #records-import, #records-add-column, #records-edit";

test("Records shows what the caller viewed sees, and offers no change", async () => {
  const page = await open("records/ds?class=Section", ANYONE);
  await rows(page, 2);
  assert.equal(await page.locator(CHANGES).count(), 0);
  // One record, from its address: the caller reads this one, and not the other.
  await page.goto(`${base}/$/ui/records/ds?class=Section&iri=${encodeURIComponent(RAIL + "S1")}`);
  await page.locator("#page-records").getByText("25").first().waitFor();
  assert.equal(await page.locator(CHANGES).count(), 0);
  await page.context().close();
});

test("viewing as someone who may write offers no change either", async () => {
  const page = await open("records/ds?class=Section", EDITOR);
  await rows(page, 12);
  assert.equal(await page.locator(CHANGES).count(), 0);
  // Stopped, the page is the admin's own again.
  await page.getByRole("button", { name: "Stop viewing as" }).click();
  await page.locator("#records-new").waitFor();
  await page.context().close();
});

test("stopping shows the admin's own records", async () => {
  const page = await open("records/ds?class=Section", ANYONE);
  await rows(page, 2);
  await page.getByRole("button", { name: "Stop viewing as" }).click();
  await rows(page, 12);
  await page.locator("#records-new").waitFor();
  await page.context().close();
});

test("Search shows what the caller viewed sees, in its counts, facets and on its map", async () => {
  const page = await open("search/ds", ANYONE);
  const sent = [];
  page.on("request", (r) => {
    const { pathname } = new URL(r.url());
    if (pathname.startsWith("/ds/")) sent.push([pathname, r.headers()["x-tripletrail-view-as"]]);
  });
  const results = page.locator("#page-search");
  await results.getByText("S1", { exact: true }).first().waitFor();
  assert.equal(await results.getByText("S7", { exact: true }).count(), 0);
  await results.getByRole("radio", { name: "Map" }).click();
  await page.locator("#page-search [data-ready=true]").waitFor();
  assert.deepEqual(sent.filter(([, as]) => as !== "anonymous"), []);
  assert.ok(sent.some(([path]) => path.startsWith("/ds/ogc/")), "the map read no geometry");
  await page.getByRole("button", { name: "Stop viewing as" }).click();
  await results.getByText("S7", { exact: true }).first().waitFor();
  await page.context().close();
});

test("a class has one count on Explore, Records and Search", async () => {
  const classes = (page, path) => page.waitForResponse((r) => new URL(r.url()).pathname === "/ds/search/classes" && r.ok()).then((r) => r.json());
  for (const [as, n] of [[ANYONE, 2], [undefined, 12]]) {
    for (const path of ["explore/ds", "records/ds", "search/ds"]) {
      const page = await open("server", as);
      const [answer] = await Promise.all([classes(page), page.goto(base + "/$/ui/" + path)]);
      assert.equal(answer.classes.find((c) => c.id === "Section").count, n, path);
      await page.context().close();
    }
  }
});
