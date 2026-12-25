// The API page (#1489): the REST API's OpenAPI definition in Swagger UI, as a tab of the admin
// UI (/$/ui/api/{ds}) and of the tools app (/~/{ds}/api), on the guide's sample network with
// its shapes. Swagger UI loads from the server's own files, reads the definition, takes the
// dark theme while the page is shown and gives it back when another page opens.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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
const data = join(workspace, "docs", "guide", "data");

let server;
let browser;
let base;

/** Starts a server on the sample network with these options too: its process and address. */
async function serve(...options) {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", join(data, "network.ttl"), ...options], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  const at = await new Promise((resolve, reject) => {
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
  let ready = false;
  for (let i = 0; i < 1200 && !ready; i++) {
    const r = await fetch(at + "/$/ready").catch(() => null);
    ready = !!(r && r.ok && (await r.json()).ready);
    if (!ready) await new Promise((r) => setTimeout(r, 100));
  }
  assert.ok(ready, "the server was not ready after 120 s");
  return [child, at];
}

before(async () => {
  [server, base] = await serve();
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

/** A page that reaches only the test's server; page errors, console errors and failed
 *  requests fail the test. */
async function open(t, { theme, at = base } = {}) {
  const context = await browser.newContext({ viewport: { width: 1400, height: 950 }, colorScheme: theme });
  await context.route("**/*", (route) =>
    route.request().url().startsWith(at) ? route.continue() : route.abort());
  // The admin UI's first-visit tour stays closed.
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (m.type() === "error" && !/Failed to load resource|AJAXError/.test(m.text())) errors.push(m.text()); });
  page.on("response", (r) => {
    if (r.status() >= 400 && r.url().startsWith(at)) errors.push(`${r.status()} ${new URL(r.url()).pathname}`);
  });
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

test("the admin UI's API tab shows the dataset's definition in Swagger UI", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/datasets");
  await page.click(".tabs >> text=API");
  await page.waitForURL(base + "/$/ui/api");
  await page.locator("#page-api .swagger-ui .info .title").waitFor();
  assert.match(await page.locator("#page-api .swagger-ui .info .title").innerText(), /ds/);
  assert.equal(await page.locator("#api-ds").inputValue(), "ds");
  assert.equal(await page.locator(".tabs a[aria-current=page]").first().textContent(), "API");
  assert.equal(await page.locator("#page-api .query-bar a", { hasText: "openapi.yaml" }).getAttribute("href"), "/ds/api/openapi.yaml");
  assert.match(await page.title(), /^API · /);
  assert.equal(await page.locator("#docs-link").getAttribute("href"), "https://docs.tripletrail.eu/guide/10-maps-and-apis#the-api-page");
  // The old address of the docs page opens the same tab, on the dataset it names.
  await page.goto(base + "/$/ui/api/ds");
  await page.locator("#page-api .swagger-ui .info .title").waitFor();
});

test("the tools app's API tab, and Swagger UI's dark theme only while it is shown", async (t) => {
  const page = await open(t, { theme: "dark" });
  await page.goto(base + "/~/ds/search");
  await page.locator("#sb-q").waitFor();
  await page.click("#tools-tabs >> text=API");
  await page.waitForURL(base + "/~/ds/api");
  await page.locator("#page-api .swagger-ui .info .title").waitFor();
  // The header's picker is the dataset's: no second one in the page.
  assert.equal(await page.locator("#api-ds").count(), 0);
  // The GraphQL page it links to is the tools app's own (#1493), nothing under /$/.
  assert.equal(await page.locator("#page-api a", { hasText: "GraphQL" }).getAttribute("href"), "/~/ds/graphql");
  assert.equal(await page.evaluate(() => document.documentElement.classList.contains("dark-mode")), true);
  await page.click("#tools-tabs >> text=Search");
  await page.waitForURL(base + "/~/ds/search");
  assert.equal(await page.evaluate(() => document.documentElement.classList.contains("dark-mode")), false);
});

test("a token entered under Authorize goes out with a write (#1734)", async (t) => {
  const [child, at] = await serve("--update-token", "u1");
  t.after(() => child.kill());
  const page = await open(t, { at });
  await page.goto(at + "/$/ui/api/ds");
  await page.locator(".swagger-ui .auth-wrapper .authorize").click();
  await page.locator(".swagger-ui .modal-ux input").fill("u1");
  await page.locator(".swagger-ui .modal-ux button.authorize").click();
  await page.locator(".swagger-ui .modal-ux button.btn-done").click();
  const batch = page.locator("#operations-Datasets-batch");
  await batch.locator(".opblock-summary-control").click();
  await batch.locator(".try-out__btn").click();
  await batch.locator("textarea").fill('{"operations": [{"method": "POST", "dataset": "Station", "record": {"id": "https://example.org/rail#new"}}]}');
  const sent = page.waitForRequest((r) => r.method() === "POST" && r.url().includes("/api/batch"));
  await batch.locator(".execute").click();
  assert.equal((await sent).headers().authorization, "Bearer u1");
  await batch.locator(".live-responses-table .response-col_status").first().waitFor();
});
