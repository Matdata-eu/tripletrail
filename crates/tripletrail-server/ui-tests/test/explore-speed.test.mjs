// The Explore page stays quick and calm as the graph grows (#1107): opening a node costs a few
// requests however many kinds of links it has, a shared link reopens the same view, and the
// nodes already drawn stay where they are when another opens. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync, rmSync } from "node:fs";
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
const EX = "https://example.org/explore#";

/**
 * A hub with 20 kinds of links, 3 neighbours each, every neighbour with a label and a class;
 * and a root whose 8 children each have 20 kinds of links again, the first child's
 * neighbours too, so a link with 15 opened nodes reopens over two levels.
 */
export function sample() {
  const lines = ["@prefix ex: <" + EX + "> .", "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> ."];
  const fan = (node, kinds, per) => {
    for (let p = 1; p <= kinds; p++) {
      for (let j = 1; j <= per; j++) {
        const o = node + "_" + p + "_" + j;
        lines.push(`ex:${node} ex:p${p} ex:${o} .`, `ex:${o} a ex:Thing ; rdfs:label "${o}" .`);
      }
    }
  };
  lines.push('ex:H a ex:Hub ; rdfs:label "Hub" .');
  fan("H", 20, 3);
  lines.push('ex:R a ex:Hub ; rdfs:label "Root" .');
  for (let i = 1; i <= 8; i++) {
    lines.push(`ex:R ex:child${i} ex:A${i} .`, `ex:A${i} a ex:Hub ; rdfs:label "A${i}" .`);
    fan("A" + i, 20, 3);
  }
  return lines.join("\n") + "\n";
}
/** The 15 nodes the shared link opens: the 8 children, then 7 nodes the first one reaches. */
export const OPENED = [
  ...Array.from({ length: 8 }, (_, i) => EX + "A" + (i + 1)),
  ...Array.from({ length: 7 }, (_, i) => EX + "A1_" + (i + 1) + "_1"),
];

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "tt-explore-"));
  writeFileSync(join(dir, "explore.ttl"), sample());
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", join(dir, "explore.ttl")], { stdio: ["ignore", "pipe", "pipe"] });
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
  for (let i = 0; i < 1200; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  // Wait for the server to exit before removing its store, which it may still be writing (#1303).
  if (server) {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  }
  if (dir) rmSync(dir, { recursive: true, force: true });
});

async function open(t) {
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
  return page;
}

/** The SPARQL requests the page makes from now on. */
function counter(page) {
  const seen = [];
  page.on("request", (r) => { if (r.url().endsWith("/ds/sparql")) seen.push(r.postData()); });
  return seen;
}
/** Waits until the layout has settled (no animation frame pending for a while). */
async function settled(page) {
  await page.waitForFunction(() => {
    const now = [...document.querySelectorAll(".ex-node")].map((g) => g.getAttribute("transform")).join();
    const same = window.__exLast === now;
    window.__exLast = now;
    return same && now.length > 0;
  }, null, { polling: 300, timeout: 30000 });
}
/** Opens the node `iri` as a keyboard user does: focus it and press Enter. */
async function activate(page, iri) {
  const node = page.locator('.ex-node[data-node="' + iri + '"]');
  await node.focus();
  await node.press("Enter");
}
/** The drawn position of each node, by id. */
const positions = (page) => page.evaluate(() => Object.fromEntries([...document.querySelectorAll(".ex-node")].map((g) => {
  const m = g.getAttribute("transform").match(/translate\(([-\d.e]+),([-\d.e]+)\)/);
  return [g.dataset.node, [Number(m[1]), Number(m[2])]];
})));

test("Explore: opening a node with 20 kinds of links takes at most 3 requests", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds?iri=" + encodeURIComponent(EX + "R"));
  await page.locator(".ex-node", { hasText: "A1" }).first().waitFor();
  await settled(page);
  const requests = counter(page);
  await activate(page, EX + "A1");
  await page.locator(".ex-node", { hasText: "A1_20_3" }).first().waitFor();
  await settled(page);
  assert.ok(requests.length <= 3, requests.length + " requests:\n" + requests.join("\n\n"));
  // Its 60 neighbours are drawn, with their labels and a class colour.
  await page.locator(".ex-node", { hasText: "A1_20_3" + EX }).first().waitFor();
  const labels = await page.locator(".ex-node").allTextContents();
  for (let p = 1; p <= 20; p++) assert.ok(labels.some((l) => l.startsWith("A1_" + p + "_3" + EX)), "A1_" + p + "_3 in " + labels.join(" | "));
  const fill = await page.locator('.ex-node[data-node="' + EX + 'A1_1_1"] circle').first().getAttribute("fill");
  assert.match(fill, /^#/);
});

test("Explore: the nodes already drawn stay where they are when another opens", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/explore/ds?iri=" + encodeURIComponent(EX + "R"));
  await page.locator(".ex-node", { hasText: "A8" }).first().waitFor();
  await settled(page);
  const before = await positions(page);
  await activate(page, EX + "A3");
  await page.locator(".ex-node", { hasText: "A3_20_3" }).first().waitFor();
  await settled(page);
  const after = await positions(page);
  for (const [id, [x, y]] of Object.entries(before)) {
    assert.ok(after[id], id + " is still drawn");
    const moved = Math.hypot(after[id][0] - x, after[id][1] - y);
    assert.ok(moved <= 3, id + " moved " + moved.toFixed(1) + " px");
  }
  assert.ok(Object.keys(after).length >= Object.keys(before).length + 60);
});

test("Explore: a shared link with 15 opened nodes reopens the same view", async (t) => {
  const page = await open(t);
  const url = base + "/$/ui/explore/ds?iri=" + encodeURIComponent(EX + "R") + "&open=" + encodeURIComponent(OPENED.join(" "));
  await page.goto(url);
  await page.locator(".ex-node", { hasText: "A8_20_3" }).first().waitFor({ timeout: 60000 });
  await settled(page);
  // The root, its 8 children and their 8 × 60 neighbours (the opened leaves add none).
  assert.equal(await page.locator(".ex-node").count(), 1 + 8 + 8 * 60);
  // The link keeps the opened nodes in their order.
  const open_ = new URL(page.url()).searchParams.get("open").split(" ");
  assert.deepEqual(open_, OPENED);
});
