// What a dataset holds, on the Datasets page (#1083), in Chromium: the title and description
// the `--catalog` file gives the dataset show in its columns (#1210) and in its dialog.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync } from "node:fs";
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

let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "tt-about-"));
  const catalog = join(dir, "catalog.ttl");
  writeFileSync(catalog, `@prefix dct: <http://purl.org/dc/terms/> .
<ds/void#dataset> dct:title "Sample network" ; dct:description "Stations and sections of a small rail network." .
`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--catalog", catalog], {
    stdio: ["ignore", "pipe", "pipe"],
  });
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
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

test("the Datasets page shows what each dataset holds", async (t) => {
  const context = await browser.newContext({ viewport: { width: 1300, height: 900 } });
  t.after(() => context.close());
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + "/$/ui/datasets");
  // The title and the description have columns of their own (#1210).
  const title = page.locator("#datasets-table td.ds-title");
  await title.waitFor();
  assert.equal(await title.innerText(), "Sample network");
  assert.equal(await page.locator("#datasets-table td.ds-desc").innerText(), "Stations and sections of a small rail network.");
  await page.locator("#datasets-table tbody tr").first().click();
  const dialog = page.locator("#ds-about");
  await dialog.waitFor();
  assert.equal(await dialog.locator(".ds-about-title").innerText(), "Sample network");
  assert.equal(await dialog.locator("p").innerText(), "Stations and sections of a small rail network.");
  assert.deepEqual(errors, [], "errors on the page");
});
