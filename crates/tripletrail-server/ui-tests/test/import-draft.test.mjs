// What the Import page says of a drafted lift before anything is written: keys that repeat (#2046),
// arrays it does not keep (#2048), and a file without records (#2028).
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` of the workspace
// by default).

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
  ({ child: server, address: base } = await start([]));
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

async function open(name, text) {
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + "/$/ui/import/ds");
  await page.setInputFiles("#imp-file", { name, mimeType: "text/plain", buffer: Buffer.from(text) });
  await page.locator("#imp-query").waitFor();
  return { page, errors };
}

const warnings = (page) => page.locator("#imp-warnings p").allTextContents();

test("a chosen key that rows share is named, until another is chosen", async () => {
  const { page, errors } = await open("sites.csv", "id,name\ns1,A\ns1,B\ns2,C\n");
  const key = page.locator("#imp-kinds select");
  assert.equal(await key.inputValue(), "");
  assert.deepEqual(await warnings(page), []);
  await key.selectOption("id");
  await page.click("#imp-redraft");
  await page.locator("#imp-warnings p").waitFor();
  assert.match((await warnings(page))[0], /^sites: id is no key: 2 rows have a value that another has too/);
  await key.selectOption("name");
  await page.click("#imp-redraft");
  await page.waitForFunction(() => !document.querySelector("#imp-warnings p"));
  assert.match(await page.locator("#imp-query").inputValue(), /xyz:name \?__sites_key/);
  assert.deepEqual(errors, []);
  await page.close();
});

test("a file without records, and arrays that are left out, say so", async () => {
  const { page } = await open("list.json", "[[1, 2], [3, 4]]");
  assert.match((await warnings(page))[0], /^No records were found in list\.json/);
  await page.close();
  const { page: other } = await open("obs.json", '[{"id": "a", "bbox": [[1, 2]]}]');
  assert.deepEqual(await warnings(other), ["obs: bbox has arrays inside arrays, which the draft leaves out"]);
  await other.close();
});
