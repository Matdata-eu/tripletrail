// Between records and their shapes (#1157): a class's Edit form link opens its shape on the
// Shapes page; a link with `field` opens a record's form at that field, and after the save the
// page offers to check the record again. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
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

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on the guide's network in a store of its own; its base URL. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-links-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
    { stdio: ["ignore", "pipe", "pipe"] });
  // Wait for the server to exit before removing its store, which it may still be writing.
  cleanup.push(async () => {
    server.kill();
    await new Promise((r) => (server.exitCode === null ? server.on("exit", r) : r()));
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
const SPEED = `@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <https://example.org/rail#> .
ex:SpeedShape a sh:NodeShape ; sh:targetClass ex:Section ;
  sh:property [ sh:path ex:maxSpeed ; sh:maxInclusive 250 ;
    sh:message "A section's maximum speed is at most 250 km/h" ] .
`;

test("a class's Edit form link opens its shape on the Shapes page", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Station");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const link = page.locator("#records-shape");
  await link.waitFor();
  assert.equal(await link.textContent(), "Edit form");
  await link.click();
  await page.waitForURL(/\/\$\/ui\/shapes\/ds\?shape=/);
  await page.locator(".shapes-main h3", { hasText: "Station" }).waitFor();
  assert.match(decodeURIComponent(page.url()), /Station/);
});

test("a link to a field opens the record's form there, and offers a check after the save", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const put = await fetch(base + "/$/datasets/ds/shapes/files/speed.ttl",
    { method: "PUT", headers: { "Content-Type": "text/turtle" }, body: SPEED });
  assert.ok(put.ok, `the shape file: ${put.status}`);
  // The field by its path, as a validation result names it. S07 has 300 km/h.
  const link = "/$/ui/records/ds?class=Section&iri=" + encodeURIComponent(EX + "S07") + "&field=" + encodeURIComponent(EX + "maxSpeed");
  const { context, page, errors } = await open(base, link);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const box = page.locator("#records-edit-maxSpeed-0");
  await box.waitFor();
  await page.waitForFunction(() => document.activeElement && document.activeElement.id === "records-edit-maxSpeed-0");
  assert.equal(await page.locator('.records-edit-field[data-key="maxSpeed"]').evaluate((n) => n.classList.contains("records-edit-linked")), true);
  await box.fill("200");
  await box.blur();
  await page.locator(".records-edit-status", { hasText: "Ready to save" }).waitFor();
  await page.click("#records-save");
  const again = page.locator("#records-recheck");
  await again.waitFor();
  await again.click();
  await page.locator(".records-recheck", { hasText: "It conforms to its shapes now." }).waitFor();
});

test("a link to a field of a record that cannot be edited marks its row", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/records/ds?class=Section&iri=" + encodeURIComponent(EX + "S07") + "&field=maxSpeed");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // Read-only: the server's datasets are writable here, so the class's flag is taken away.
  await page.route("**/ds/search/classes", async (route) => {
    const r = await route.fetch();
    const body = await r.json();
    for (const c of body.classes) delete c.writable;
    await route.fulfill({ response: r, json: body });
  });
  await page.reload();
  await page.locator(".records-field-linked").waitFor();
  assert.match(await page.locator(".records-field-linked").textContent(), /maxSpeed/);
  assert.equal(await page.locator("#records-edit").count(), 0);
});
