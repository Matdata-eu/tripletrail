// The Shapes page tells shapes apart: shapes inside another one are not listed (#2018), several
// shapes of one class have their own names and a deactivated one says so (#2089), and validation
// results show the message of the shape's author (#2026).
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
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

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on `turtle` in a store of its own; its base URL. */
async function serve(turtle, ...args) {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-names-"));
  writeFileSync(join(dir, "data.ttl"), turtle);
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", join(dir, "data.ttl"), ...args],
    { stdio: ["ignore", "pipe", "pipe"] });
  // Wait for the server to exit before removing its store, which it may still be writing.
  cleanup.push(async () => {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
    rmSync(dir, { recursive: true, force: true });
  });
  const base = await new Promise((done, fail) => {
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
  for (let i = 0; i < 200; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  browser ??= await chromium.launch();
  return base;
}

async function open(base, path) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  return { context, page, errors };
}

const EX = "https://example.org/rail#";
const DATA = `@prefix ex: <${EX}> . @prefix sh: <http://www.w3.org/ns/shacl#> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:t1 a ex:Track ; rdfs:label "T1" ; ex:gauge 1435 .
ex:t2 a ex:Track ; rdfs:label "S2" ; ex:gauge 1000 .
ex:GaugeShape a sh:NodeShape ; sh:targetClass ex:Track ;
  sh:property [ sh:path ex:gauge ; sh:in (1435) ; sh:message "Alleen normaalspoor"@nl , "Only standard gauge is allowed"@en-GB ] ;
  sh:or ( [ sh:property [ sh:path ex:gauge ; sh:minCount 1 ] ] [ sh:property [ sh:path ex:width ; sh:minCount 1 ] ] ) ;
  sh:not [ a sh:NodeShape ; sh:property [ sh:path ex:nothing ; sh:minCount 1 ] ] .
ex:NameShape a sh:NodeShape ; sh:targetClass ex:Track ;
  sh:sparql [ sh:message "This track needs a name with S" ;
    sh:select "SELECT $this WHERE { $this <http://www.w3.org/2000/01/rdf-schema#label> ?l FILTER(!CONTAINS(?l, \\"S\\")) }" ] .
ex:OldShape a sh:NodeShape ; sh:targetClass ex:Track ; sh:deactivated true ; sh:property [ sh:path ex:nothing ; sh:minCount 5 ] .
[] a sh:NodeShape ; sh:targetClass ex:Track ; sh:property [ sh:path ex:gauge ; sh:maxCount 1 ] .
`;

test("shapes have names of their own, and members of sh:or are not listed (#2018, #2089)", async (t) => {
  const base = await serve(DATA);
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator(".shapes-tree").waitFor();
  const area = page.locator('.shapes-area[data-area="data"]');
  if ((await area.getAttribute("aria-expanded")) === "false") await area.locator(".shapes-area-label").click();
  const items = (await area.locator(".shapes-item-title").allTextContents()).sort();
  assert.deepEqual(items, ["GaugeShape · Track", "NameShape · Track", "OldShape · Track"]);
  assert.match(await area.locator('[data-shape$="OldShape"]').textContent(), /deactivated/);
  assert.doesNotMatch(await area.locator('[data-shape$="NameShape"]').textContent(), /deactivated/);
  assert.match(await page.locator("#shapes-unaddressed").textContent(), /^1 shape without an IRI is not listed/);
  assert.equal(await page.locator('.shapes-tree [aria-selected="true"]').count(), 1);
  assert.equal(await page.getByText("(unnamed shape)").count(), 0);
  assert.equal(await page.locator('[title*="null"]').count(), 0);
});

test("validation results show the message of the shape (#2026)", async (t) => {
  const base = await serve(DATA);
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator(".shapes-tree").waitFor();
  await page.locator("#shapes-review").waitFor();
  const answer = await page.evaluate(async () => (await fetch("/$/datasets/ds/shapes/edit?dry=true&validate=true", { method: "POST", headers: { "Content-Type": "application/json" }, body: '{"changes":[]}' })).json());
  const messages = answer.validation.newResults.flatMap((r) => r.messages || []);
  assert.deepEqual(messages.map((m) => [m.text, m.language ?? null]).sort(), [
    ["Alleen normaalspoor", "nl"], ["Only standard gauge is allowed", "en-gb"], ["This track needs a name with S", null]]);
  await page.goto(base + "/$/ui/shapes/ds?mode=changes");
  await page.getByRole("button", { name: /Validate/ }).first().click();
  const table = page.locator(".shapes-validation table").filter({ hasText: "Message" });
  await table.waitFor();
  assert.match(await table.textContent(), /Only standard gauge is allowed/);
  assert.match(await table.textContent(), /This track needs a name with S/);
});
