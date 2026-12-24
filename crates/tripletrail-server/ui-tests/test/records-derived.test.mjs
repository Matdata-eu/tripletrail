// Values that the dataset's kept entailment infers (#1774) are shown as derived in the Records
// form, with the key they follow from, and are not edited there. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` by default).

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

const DATA = `@prefix ex: <http://example.org/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:title rdfs:subPropertyOf rdfs:label ; rdfs:label "Title" .
ex:painter rdfs:subPropertyOf ex:creator .
ex:anna a ex:Person ; rdfs:label "Anna" .
ex:p1 a ex:Painting ; ex:title "Sunset" ; ex:painter ex:anna .
ex:p2 a ex:Painting ; ex:title "Dawn" ; rdfs:label "Morning" ; ex:painter ex:anna .
`;

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on the paintings, with their RDFS entailment kept; its base URL. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-derived-"));
  const file = join(dir, "data.ttl");
  writeFileSync(file, DATA);
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", file, "--rdfs", "ds"],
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

const record = (id) => `/$/ui/records/ds?class=Painting&iri=${encodeURIComponent("http://example.org/" + id)}`;

test("Records: an inferred value is shown as derived, and follows the key it comes from", async () => {
  const base = await serve();
  const { context, page, errors } = await open(base, record("p1"));
  await page.click("#records-edit");
  const label = page.locator('.records-edit-field[data-key="label"]');
  await label.waitFor();
  assert.match(await label.innerText(), /Sunset/);
  assert.match(await label.innerText(), /Derived from title: change it there\./i);
  assert.equal(await label.locator("input, button").count(), 0);
  const creator = page.locator('.records-edit-field[data-key="creator"]');
  assert.match(await creator.innerText(), /Anna[^]*Derived from painter/i);
  await page.locator('.records-edit-field[data-key="title"] input').first().fill("Dusk");
  await page.click("#records-save");
  await page.locator("#toasts .toast", { hasText: "Saved" }).waitFor();
  const r = await (await fetch(base + "/ds/api/v1/Painting/" + encodeURIComponent("http://example.org/p1") + "?f=json")).json();
  assert.deepEqual([r.title, r.label], ["Dusk", undefined], "the label is inferred, not written");
  const q = await fetch(base + "/ds/sparql?query=" + encodeURIComponent("SELECT ?l { GRAPH <urn:tripletrail:inferred> { <http://example.org/p1> <http://www.w3.org/2000/01/rdf-schema#label> ?l } }"), { headers: { Accept: "text/csv" } });
  assert.equal((await q.text()).trim().split(/\r?\n/)[1], "Dusk");
  await context.close();
  assert.deepEqual(errors, []);
});

test("Records: a key with a value of its own stays editable beside an inferred one", async () => {
  const base = await serve();
  const { context, page, errors } = await open(base, record("p2"));
  await page.click("#records-edit");
  const label = page.locator('.records-edit-field[data-key="label"]');
  await label.waitFor();
  assert.ok(await label.locator("input").count() >= 1);
  assert.match(await label.innerText(), /“Dawn”: derived from title/i);
  await context.close();
  assert.deepEqual(errors, []);
});
