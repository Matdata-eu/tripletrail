// Datasets with an app of their own (`alone: true` in `--tools-config`, #1376): such a dataset's
// pages show its name instead of the dataset picker and lead nowhere else, and the shared app
// leaves it out. `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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
const network = join(workspace, "docs", "guide", "data", "network.ttl");

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "tt-tools-alone-"));
  writeFileSync(join(dir, "tools.yaml"), `datasets:
  - name: rail
    alone: true
  - name: roads
    alone: true
  - name: shared
`);
  server = spawn(bin, [
    "serve", "--bind", "127.0.0.1:0", "--dataset", "rail", "--dataset", "roads", "--dataset", "shared",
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
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page of a fresh context that reaches only the test's server; errors on it fail the test. */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1400, height: 950 } });
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (m.type() === "error" && !/Failed to load resource|AJAXError/.test(m.text())) errors.push(m.text()); });
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

/** Every link on the page that leads into the tools app, as paths. */
const toolLinks = (page) => page.$$eval("a[href]", (as) =>
  as.map((a) => new URL(a.href, location.href)).filter((u) => u.origin === location.origin && u.pathname.startsWith("/~/"))
    .map((u) => u.pathname));

test("config.json marks the datasets with an app of their own (#1376)", async () => {
  const config = await (await fetch(base + "/~/config.json")).json();
  const alone = Object.fromEntries(config.datasets.map((d) => [d.name, d.alone]));
  assert.deepEqual(alone, { rail: true, roads: true, shared: false });
  assert.notEqual(config.default, "rail");
  assert.notEqual(config.default, "roads");
});

for (const ds of ["rail", "roads"]) {
  test(`${ds}'s own app shows its name, no picker, and links only to itself (#1376)`, async (t) => {
    const page = await open(t);
    await page.goto(`${base}/~/${ds}/search`);
    await page.locator("#tools-ds-name").waitFor();
    assert.equal((await page.locator("#tools-ds-name").innerText()).trim(), ds);
    assert.ok(await page.locator("#tools-ds-box").isHidden(), "the dataset picker is hidden");
    await page.waitForLoadState("networkidle");
    const links = await toolLinks(page);
    assert.ok(links.length > 0);
    for (const p of links) assert.ok(p.startsWith(`/~/${ds}/`), `${p} leaves ${ds}'s app`);
    // The brand leads back to the dataset's own app, not to the shared one.
    assert.match(await page.locator("a.brand").getAttribute("href"), new RegExp(`/~/${ds}/`));
    // Focus goes from the brand to the tools.
    await page.locator("a.brand").focus();
    await page.keyboard.press("Tab");
    assert.equal(await page.evaluate(() => document.activeElement.closest("#tools-tabs") !== null), true);
    // The Map has no picker of its own either (#1418).
    await page.goto(`${base}/~/${ds}/map`);
    await page.locator("#map-ogc-btn").waitFor();
    assert.equal(await page.locator("#map-ds").count(), 0);
    // Another tool of the same dataset keeps it so.
    await page.goto(`${base}/~/${ds}/query`);
    await page.locator("#tools-ds-name").waitFor();
    assert.ok(await page.locator("#tools-ds-box").isHidden());
    for (const p of await toolLinks(page)) assert.ok(p.startsWith(`/~/${ds}/`), `${p} leaves ${ds}'s app`);
  });
}

test("the shared app leaves the datasets with an app of their own out (#1376)", async (t) => {
  const page = await open(t);
  await page.goto(`${base}/~/`);
  await page.locator("#start-ds").waitFor({ state: "attached" });
  const start = await page.locator("#start-ds option").evaluateAll((os) => os.map((o) => o.value));
  assert.deepEqual(start, ["shared"]);
  await page.goto(`${base}/~/shared/search`);
  await page.locator("#tools-ds-box").waitFor();
  assert.ok(await page.locator("#tools-ds-name").isHidden());
  const picker = await page.locator("#tools-ds option").evaluateAll((os) => os.map((o) => o.value));
  assert.deepEqual(picker, ["shared"]);
  for (const p of await toolLinks(page)) assert.ok(!/^\/~\/(rail|roads)\//.test(p), `${p} leads to an app of its own`);
  // The query tool's dataset list leaves them out too.
  await page.goto(`${base}/~/shared/query`);
  await page.waitForLoadState("networkidle");
  const offered = await page.$$eval("select option", (os) => os.map((o) => o.value));
  assert.ok(!offered.includes("rail") && !offered.includes("roads"), offered.join(", "));
});
