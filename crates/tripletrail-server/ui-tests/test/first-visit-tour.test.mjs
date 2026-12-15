// The first-visit tour (#806), in a fresh browser: it is about the Datasets page, so it shows
// there and nowhere else, and MatGUI's own does not open over the Query page (#899). The guide's drop → Add → Add to the graph flow and pages opened by a
// link (Records, Explore, Import, Query) show none; a visit that starts on another page has it
// when it reaches Datasets, once. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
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

let browser;
let server;
let base;

async function start(args, env = {}) {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--dataset", "ds", ...args], {
    stdio: ["ignore", "pipe", "pipe"],
    env: { ...process.env, ...env },
  });
  const address = await new Promise((resolve, reject) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) resolve(m[1]);
    };
    child.stdout.on("data", look);
    child.stderr.on("data", look);
    child.on("exit", (code) => reject(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 200; i++) {
    const r = await fetch(address + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  return { child, address };
}

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  ({ child: server, address: base } = await start(["--load", network]));
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

/** A page of a fresh browser, as on a first visit: no `tripletrail-tour` in its storage. */
async function fresh(t, width) {
  const context = await browser.newContext({ viewport: { width, height: 900 } });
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

const tourOpen = (page) => page.evaluate(() => !!document.querySelector("dialog.tour-dialog[open]"));

/** Waits a moment for a tour that would show late, and says whether one shows. */
async function tourShows(page) {
  await page.waitForTimeout(400);
  return tourOpen(page);
}

const CSV = "id,name\nBE1,Brussels\nBE2,Leuven\n";

for (const width of [390, 1440]) {
  test(`a first visit at ${width} px: the drop, Add and Add to the graph show no tour`, async (t) => {
    const page = await fresh(t, width);
    await page.goto(base + "/$/ui/datasets/ds?section=add");
    await page.locator("#ds-upload").waitFor();
    await page.setInputFiles("#upload-file", [{ name: "stations.csv", mimeType: "text/csv", buffer: Buffer.from(CSV) }]);
    await page.locator("#upload-files select").first().waitFor();
    await page.click("#upload-btn");
    await page.waitForURL(/\/\$\/ui\/import\/ds$/);
    await page.locator("#imp-query").waitFor();
    assert.equal(await tourShows(page), false, "a tour over the Import page");
    await page.click("#imp-run", { timeout: 5000 });
    await page.locator("#imp-out", { hasText: "Added to urn:import:stations" }).waitFor();
  });

  test(`a first visit at ${width} px: a page opened by a link shows no tour about Datasets`, async (t) => {
    const page = await fresh(t, width);
    for (const path of ["/$/ui/records/ds?class=Station", "/$/ui/explore/ds", "/$/ui/import/ds", "/$/ui/query/ds"]) {
      await page.goto(base + path);
      await page.locator("body[data-page]").waitFor({ state: "attached" });
      assert.equal(await tourShows(page), false, path);
    }
    // Nor MatGUI's own tour over the query editor (#899): the Run button takes the first click.
    await page.locator(".yasgui-runButton").waitFor();
    await page.waitForTimeout(1000);
    assert.equal(await page.locator(".yasgui-quickStart:visible").count(), 0, "MatGUI's tour");
    await page.click(".yasgui-runButton", { timeout: 5000 });
    await page.locator(".yasr .tabulator-row").first().waitFor();
  });

  test(`a first visit at ${width} px: the tour shows on the Datasets page, once`, async (t) => {
    const page = await fresh(t, width);
    // Started on Records, it shows when the visitor reaches Datasets.
    await page.goto(base + "/$/ui/records/ds?class=Station");
    await page.locator("#records-count").waitFor();
    assert.equal(await tourShows(page), false, "on Records");
    // The Datasets tab (in the More menu on a phone), as a click on it routes.
    await page.evaluate(() => document.querySelector('.tabs a[data-page="datasets"]').click());
    await page.locator("dialog.tour-dialog[open]").waitFor();
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => !document.querySelector("dialog.tour-dialog[open]"));
    // Seen: not again on the next load.
    await page.goto(base + "/$/ui/datasets");
    await page.locator("#page-datasets").waitFor();
    assert.equal(await tourShows(page), false, "a second time");
  });
}
