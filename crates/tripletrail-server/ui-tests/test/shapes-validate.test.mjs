// Validation from the Shapes page, saving nothing (#1166): a stricter minCount previewed shows
// the new results by shape, linked to describe pages; one shape validated with and without the
// unsaved changes; a data choice the dataset can't give is refused in words; nothing is saved.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-validate-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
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
const STATION = "urn:tripletrail:shape:" + encodeURIComponent(EX + "Station");
const code = EX + "code";
const id = (name) => "#shapes-c-p-" + code.replace(/[^A-Za-z0-9]+/g, "_") + "-" + name;

test("unsaved changes and one shape are validated, results link to describe pages, nothing is saved", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const version = async () => (await (await fetch(base + "/$/datasets/ds/shapes/outline")).json()).version;
  const saved = await version();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(STATION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // Validation is on Changes (#1228): before and after, or the shape picked on Browse only.
  const preview = page.getByRole("button", { name: "Validate before and after" });
  const one = page.getByRole("button", { name: "Only Station" });
  const changes = page.locator("#shapes-mode-changes");
  const browse = page.locator("#shapes-mode-browse");
  await changes.click();
  await one.waitFor();
  const out = page.locator("#shapes-out");

  // One shape as it is: the guide's stations conform.
  await one.click();
  await out.getByRole("status").filter({ hasText: /No results: the data conforms\./ }).waitFor();
  assert.match(await out.locator("h3").textContent(), /^Validation of /);

  // Two codes on every station: ten new results, by shape and each linked to its describe page.
  await browse.click();
  await page.getByRole("button", { name: "code", exact: true }).click();
  await page.locator(id("minCount")).fill("2");
  await page.locator(id("minCount")).press("Tab");
  await changes.click();
  await preview.click();
  const status = out.getByRole("status").filter({ hasText: /new result/ });
  await status.waitFor();
  assert.match(await status.textContent(), /^10 new results and 0 gone results \(\d+ now, \d+ with the changes\)\. Nothing was saved\.$/);
  // The heading takes the focus, so the keyboard and screen readers land on the results.
  assert.equal(await page.evaluate(() => document.activeElement && document.activeElement.tagName), "H3");
  const byShape = out.locator("table", { has: page.locator("caption", { hasText: "New results by shape" }) });
  assert.equal(await byShape.locator("tbody tr td").nth(1).textContent(), "10");
  const link = out.locator("table", { has: page.locator("caption", { hasText: /^New results(, the first \d+)?$/ }) }).locator("a").first();
  const href = await link.getAttribute("href");
  assert.match(href, /^\/ds\/describe\?iri=https%3A%2F%2Fexample\.org%2Frail%23/);
  assert.equal((await fetch(base + href)).status, 200);

  // The same for this shape only.
  await one.click();
  await out.getByRole("status").filter({ hasText: /^10 new results/ }).waitFor();
  assert.match(await out.locator("h3").textContent(), /^Preview of validation of /);

  // Inferred triples the dataset does not keep: refused, said in words.
  await page.getByText("Data to validate").click();
  await page.getByLabel(/With the inferred triples/).check();
  await preview.click();
  const refused = out.getByRole("alert");
  await refused.waitFor();
  assert.match(await refused.textContent(), /keeps none/);
  await page.getByLabel(/With the inferred triples/).uncheck();

  // Discarded: the set is as it was, and the shape validates as before.
  await page.getByRole("button", { name: "Discard the draft" }).click();
  assert.equal(await version(), saved);
  await one.click();
  await out.getByRole("status").filter({ hasText: /No results: the data conforms\./ }).waitFor();
});

test("current results too many to list are shown as counts by shape (#1166)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(STATION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // More distinct results than the server compares: an answer as it gives one then.
  await page.route("**/shapes/edit?*validate=true*", (route) => route.fulfill({
    status: 200, contentType: "application/json",
    body: JSON.stringify({ changed: [], current: true, validation: {
      status: "done", compared: false, before: 0, after: 150000,
      moreByShape: [{ shape: STATION, before: 0, after: 150000 }] } }),
  }));
  await page.locator("#shapes-mode-changes").click();
  await page.getByRole("button", { name: "Only Station" }).click();
  const out = page.locator("#shapes-out");
  await out.getByRole("status").filter({ hasText: "150000 results: too many to list them." }).waitFor();
  const cells = await out.locator("table tbody td").allTextContents();
  assert.equal(cells[1], "150000", cells.join("|"));
  assert.equal(await out.locator("table caption").textContent(), "Results by shape");
});

test("results are in the page's own words: shape and property names, constraint labels, plain values (#1185)", async (t) => {
  const base = await serve();
  const SECTION = "urn:tripletrail:shape:" + encodeURIComponent(EX + "Section");
  const speed = EX + "maxSpeed";
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(SECTION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.getByTitle("All settings of " + speed).click();
  await page.getByLabel("Add a constraint to maxSpeed").selectOption("minInclusive");
  const field = page.locator("#shapes-c-p-" + speed.replace(/[^A-Za-z0-9]+/g, "_") + "-minInclusive");
  await field.fill("100");
  await field.press("Tab");
  const label = await page.locator(".shapes-constraint[data-constraint=minInclusive] > label").first().textContent();
  await page.locator("#shapes-mode-changes").click();
  await page.getByRole("button", { name: "Validate before and after" }).click();
  const out = page.locator("#shapes-out");
  await out.getByRole("status").filter({ hasText: /new result/ }).waitFor();
  const byShape = out.locator("table", { has: page.locator("caption", { hasText: "New results by shape" }) });
  const shapeCell = byShape.locator("tbody tr td").first();
  assert.match(await shapeCell.textContent(), /^Section › maxSpeed$/i);
  assert.ok((await shapeCell.getAttribute("title")).startsWith("urn:tripletrail:shape:"));
  const rows = out.locator("table", { has: page.locator("caption", { hasText: /^New results(, the first \d+)?$/ }) }).locator("tbody tr");
  const cells = await rows.first().locator("td").allTextContents();
  // Focus node, path, constraint, value, severity.
  assert.equal(cells[1], "maxSpeed");
  assert.equal(cells[2], label.trim());
  assert.match(cells[3], /^\d+$/, cells.join(" | "));
  assert.match(await rows.first().locator("td").nth(3).getAttribute("title"), /integer/);
  assert.equal(cells[4], "Violation");
  assert.doesNotMatch(cells.join(" "), /%3A|ConstraintComponent|\^\^/);
});
