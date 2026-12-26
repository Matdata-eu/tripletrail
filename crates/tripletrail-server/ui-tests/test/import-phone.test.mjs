// The Import page on a phone (#802): with a file dropped, it fits 320 and 390 px instead of
// scrolling sideways (its namespace and graph boxes were wider than the screen), and keeps its
// boxes' widths at 1440 px. `TRIPLETRAIL_BIN` names the `tripletrail` binary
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

async function open(t, width) {
  const context = await browser.newContext({ viewport: { width, height: 900 } });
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

const CSV = "id,name,km\nBE1,Brussels,0.0\nBE2,Leuven,30\n";

test("a CSV file's separator is shown and can be changed", async (t) => {
  const page = await open(t, 1440);
  await page.goto(base + "/$/ui/import/ds");
  const kind = (name) => page.locator("#imp-kinds select option", { hasText: "IRIs from " + name });
  await page.setInputFiles("#imp-file", { name: "semi.csv", mimeType: "text/csv", buffer: Buffer.from("Code;Naam;Km, m\nS1;Ulberg;1,5\n") });
  const separator = page.locator("#imp-separator");
  await separator.waitFor();
  assert.equal(await separator.evaluate((s) => s.selectedOptions[0].textContent), "semicolon");
  assert.equal(await kind("Naam").count(), 1);
  assert.match(await page.inputValue("#imp-query"), /csv\.delimiter=;/);
  await page.fill("#imp-ns", "https://example.org/semi/");
  await separator.selectOption({ label: "comma" });
  await kind("Code;Naam;Km").waitFor({ state: "attached" });
  assert.match(await page.inputValue("#imp-query"), /csv\.delimiter=%2C/);
  assert.equal(await page.inputValue("#imp-ns"), "https://example.org/semi/");
  await separator.selectOption({ label: "semicolon" });
  await kind("Naam").waitFor({ state: "attached" });
  await page.click("#imp-run");
  await page.locator("#imp-out h2", { hasText: "Added to the dataset" }).waitFor();
});

test("a CSV file that is not UTF-8 is read as Windows-1252, and the encoding can be changed", async (t) => {
  const page = await open(t, 1440);
  await page.goto(base + "/$/ui/import/ds");
  await page.setInputFiles("#imp-file", { name: "win.csv", mimeType: "text/csv", buffer: Buffer.from("id,name\n1,Li\u00e8ge\n", "latin1") });
  const encoding = page.locator("#imp-encoding");
  await encoding.waitFor();
  assert.equal(await encoding.inputValue(), "windows-1252");
  assert.match(await page.textContent("#imp-tree"), /"Li\u00e8ge"/);
  assert.match(await page.inputValue("#imp-query"), /charset=windows-1252/);
  // It cannot be read as UTF-8: the page says so, and keeps what it had.
  await encoding.selectOption("utf-8");
  await page.getByText("the file is not in UTF-8").first().waitFor();
  assert.equal(await encoding.inputValue(), "windows-1252");
  await page.setInputFiles("#imp-file", { name: "utf.csv", mimeType: "text/csv", buffer: Buffer.from("id,name\n1,K\u00f6ln\n") });
  await page.locator("#imp-work h2", { hasText: "utf.csv" }).waitFor();
  assert.equal(await encoding.inputValue(), "utf-8");
  assert.match(await page.textContent("#imp-tree"), /"K\u00f6ln"/);
});

for (const width of [320, 390, 1440]) {
  test(`the Import page fits ${width} px with a file dropped`, async (t) => {
    const page = await open(t, width);
    await page.goto(base + "/$/ui/datasets/ds?section=add");
    await page.locator("#ds-upload").waitFor();
    await page.setInputFiles("#upload-file", [{ name: "stations.csv", mimeType: "text/csv", buffer: Buffer.from(CSV) }]);
    await page.locator("#upload-files select").first().waitFor();
    await page.click("#upload-btn");
    await page.waitForURL(/\/\$\/ui\/import\/ds$/);
    await page.locator("#imp-query").waitFor();
    // The AI box is closed at first: open it, so that its question box is measured too.
    await page.locator("#imp-ai summary").click();
    // As is the graph's, which shows for a graph of its own.
    await page.selectOption("#imp-into", "graph");
    const r = await page.evaluate(() => ({
      width: document.documentElement.scrollWidth,
      inner: innerWidth,
      // Every box of the page and where it ends.
      past: [...document.querySelectorAll("#page-import input, #page-import select, #page-import button, #page-import textarea")]
        .filter((e) => e.offsetParent && e.getBoundingClientRect().right > innerWidth + 0.5)
        .map((e) => `${e.id || e.tagName.toLowerCase() + " " + e.textContent.trim().slice(0, 30)} ends at ${Math.round(e.getBoundingClientRect().right)}`),
      ns: document.querySelector("#imp-ns").getBoundingClientRect().width,
      graph: document.querySelector("#imp-graph").getBoundingClientRect().width,
    }));
    assert.deepEqual(r.past, [], `past the ${r.inner} px window`);
    assert.ok(r.width <= r.inner, `the page is ${r.width} px wide at ${r.inner}`);
    if (width >= 1440) {
      // A desktop keeps the boxes as wide as their size asks.
      assert.ok(r.ns > 300 && r.graph > 250, `the boxes are ${r.ns} and ${r.graph} px wide`);
    }
  });
}

test("the page says which values stay text, and that a long file was sampled (#1758, #1759)", async () => {
  const page = await browser.newPage();
  await page.goto(`${base}/$/ui/import/ds`);
  const rows = Array.from({ length: 1500 }, (_, i) => `V${i},${i === 1400 ? "unknown" : i}`);
  await page.setInputFiles("#imp-file", { name: "valves.csv", mimeType: "text/csv", buffer: Buffer.from("id,depth\n" + rows.join("\n")) });
  const kinds = page.locator("#imp-kinds");
  await kinds.getByText("first 1,000 rows").waitFor();
  await kinds.getByText("depth: 1 value is no xsd:integer and stays text").waitFor();
  // Drafted again, it still says so.
  await page.getByRole("button", { name: "Draft again" }).click();
  await kinds.getByText("depth: 1 value is no xsd:integer and stays text").waitFor();
  assert.match(await page.locator("#imp-query").inputValue(), /COALESCE\(xsd:integer/);
  await page.close();
});
