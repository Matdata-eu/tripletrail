// Explore's "Find nearest…" form (#1346): the nodes nearest to one that meet a condition (a class,
// a link, words or a pattern), drawn with their paths over TripleTrail's `path:nearest`; the
// link keeps the search, errors show in the form, and the query opens on the Query page.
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
  const dir = mkdtempSync(join(tmpdir(), "ui-explore-nearest-"));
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
const ANT = EX + "ANT";

/** Opens Explore at Antwerp-Central with the "Find nearest…" form open. */
async function openForm(t) {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/explore/ds?iri=" + encodeURIComponent(ANT));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.locator(".ex-node", { hasText: "S04" }).first().waitFor();
  await page.getByRole("button", { name: "Find nearest…" }).click();
  const form = page.getByRole("form", { name: /Find the nearest nodes from Antwerp-Central/ });
  await form.waitFor();
  return { base, page, form };
}

test("Find nearest draws the nearest nodes of a class with their paths, and the link keeps them (#1346)", async (t) => {
  const { page, form } = await openForm(t);
  await form.locator("select[name=class] option[value='" + EX + "Station']").waitFor({ state: "attached" });
  await form.getByLabel("Class", { exact: true }).selectOption(EX + "Station");
  await form.getByLabel("How many").fill("2");
  await form.getByRole("button", { name: "Find", exact: true }).click();
  await form.getByRole("status").filter({ hasText: "Found 2 matches" }).waitFor();
  const items = (await form.locator(".ex-near-results li").allTextContents()).map((s) => s.replace(/\s+/g, " ")).sort();
  assert.deepEqual(items, ["Ghent-Sint-Pieters · 2 links away", "Mechelen · 2 links away"]);
  // The paths are drawn and highlighted: ANT–S04–MEC and ANT–S12–GNT.
  await page.locator(".ex-node", { hasText: "Ghent-Sint-Pieters" }).first().waitFor();
  assert.equal(await page.locator("path.ex-edge.ex-path").count(), 4);
  // A match selects its node, and the form stays open.
  await form.getByRole("button", { name: "Mechelen" }).click();
  await page.locator(".ex-node.selected", { hasText: "Mechelen" }).waitFor();
  await form.waitFor();
  // The link holds the condition and k, and finds the same list again.
  assert.match(decodeURIComponent(page.url()), /nearest=\{.*"k":2/);
  await page.reload();
  const again = page.getByRole("form", { name: /Find the nearest nodes from Antwerp-Central/ });
  await again.locator(".ex-near-results li").nth(1).waitFor();
  assert.equal(await again.locator(".ex-near-results li").count(), 2);
  assert.equal(await page.locator("path.ex-edge.ex-path").count(), 4);
  // Clear paths takes them away.
  await page.getByRole("button", { name: "Clear paths" }).click();
  await page.waitForFunction(() => !document.querySelector("path.ex-edge.ex-path"));
  assert.doesNotMatch(page.url(), /nearest=/);
});

test("Find nearest by words or a pattern, says when none is found, and shows errors (#1346)", async (t) => {
  const { form } = await openForm(t);
  const find = form.getByRole("button", { name: "Find", exact: true });
  const status = form.getByRole("status");
  // Words, from the full-text index.
  await form.getByLabel("Condition").selectOption("text");
  await form.getByLabel("Words").fill("leuven");
  await form.getByLabel("How many").fill("1");
  await form.getByLabel("Words").press("Enter");
  await status.filter({ hasText: "Found 1 match" }).waitFor();
  assert.match(await form.locator(".ex-near-results li").first().textContent(), /Leuven · 4 links away/);
  // A pattern that nothing meets.
  await form.getByLabel("Condition").selectOption("pattern");
  await form.getByLabel("Pattern over ?target").fill('?target rdfs:label "Nowhere" .');
  await find.click();
  await status.filter({ hasText: "None found within 8 links." }).waitFor();
  assert.equal(await form.locator(".ex-near-results li").count(), 0);
  // A mistake the form sees, and one the server answers.
  await form.getByLabel("Pattern over ?target").fill("?x a ?y .");
  await find.click();
  await form.locator(".ex-near-status.error", { hasText: "must use ?target" }).waitFor();
  await form.getByLabel("Pattern over ?target").fill("?target nope:x ?y .");
  await find.click();
  await form.locator(".ex-near-status.error", { hasText: "nope" }).waitFor();
  // Only some links: none of them reaches a station.
  await form.getByLabel("Condition").selectOption("text");
  await form.getByLabel("Follow", { exact: true }).selectOption("only");
  await form.getByLabel("Links to follow or leave out").fill(EX + "to");
  await find.click();
  await status.filter({ hasText: "None found" }).waitFor();
});

test("Find nearest opens its query on the Query page, and Esc closes it (#1346)", async (t) => {
  const { page, form } = await openForm(t);
  await form.getByLabel("Condition").selectOption("has");
  await form.getByLabel("Link (IRI)").fill(EX + "code");
  await form.getByLabel("How many").fill("2");
  // Esc closes the form and gives the focus back to its button.
  await form.getByLabel("How many").press("Escape");
  await form.waitFor({ state: "detached" });
  assert.equal(await page.evaluate(() => document.activeElement?.textContent), "Find nearest…");
  await page.getByRole("button", { name: "Find nearest…" }).click();
  const again = page.getByRole("form", { name: /Find the nearest nodes/ });
  await again.getByLabel("Condition").selectOption("has");
  await again.getByLabel("Link (IRI)").fill(EX + "code");
  await again.getByLabel("How many").fill("2");
  await again.getByRole("button", { name: "Open as SPARQL" }).click();
  await page.waitForURL(/\/query\/ds/);
  await page.waitForFunction(() => [...document.querySelectorAll(".CodeMirror")].some((c) => c.CodeMirror.getValue().includes("path:nearest 2")));
  const q = await page.evaluate(() => [...document.querySelectorAll(".CodeMirror")].map((c) => c.CodeMirror.getValue()).find((v) => v.includes("path:nearest")));
  assert.match(q, /path:source <https:\/\/example\.org\/rail#ANT>/);
  assert.match(q, /\?target <https:\/\/example\.org\/rail#code> \[\] \./);
});
