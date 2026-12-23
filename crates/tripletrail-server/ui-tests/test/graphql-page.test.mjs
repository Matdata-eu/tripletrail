// The GraphQL page (#1493): a query editor over a dataset's GraphQL endpoint, as a tab of the
// admin UI (/$/ui/graphql/{ds}) and of the tools app (/~/{ds}/graphql), on the guide's sample
// network. The editor (CodeMirror with cm6-graphql) completes from the dataset's schema and
// marks what the schema does not have; every example written from the schema runs as it is.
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

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", join(data, "network.ttl")], {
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
});

/** A page that reaches only the test's server; page errors, console errors and failed
 *  requests fail the test. */
async function open(t, { theme } = {}) {
  const context = await browser.newContext({ viewport: { width: 1400, height: 950 }, colorScheme: theme });
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  // The admin UI's first-visit tour stays closed.
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (m.type() === "error" && !/Failed to load resource|AJAXError/.test(m.text())) errors.push(m.text()); });
  page.on("response", (r) => {
    if (r.status() >= 400 && r.url().startsWith(base)) errors.push(`${r.status()} ${new URL(r.url()).pathname}`);
  });
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

/** Waits until the examples are written (the schema and the first record are read). */
async function ready(page) {
  await page.locator("#gq-examples option").nth(1).waitFor({ state: "attached" });
  await page.locator("#page-graphql .cm-content").waitFor();
}

/** Runs the query in the editor and gives the answer's JSON. */
async function run(page) {
  await page.click("#gq-run");
  await page.waitForFunction(() => {
    const out = document.querySelector("#gq-out");
    return out && out.textContent.startsWith("{");
  });
  const answer = JSON.parse(await page.locator("#gq-out").textContent());
  await page.evaluate(() => { document.querySelector("#gq-out").textContent = ""; });
  return answer;
}

test("the admin UI's GraphQL tab: examples that run, completion and error marks", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/datasets");
  await page.click(".tabs >> text=GraphQL");
  await page.waitForURL(base + "/$/ui/graphql");
  await ready(page);
  assert.equal(await page.locator("#gq-ds").inputValue(), "ds");
  assert.match(await page.title(), /^GraphQL · /);
  assert.equal(await page.locator("#docs-link").getAttribute("href"), "https://docs.tripletrail.eu/guide/10-maps-and-apis#graphql");
  // A first visit starts from the first example; every example answers without errors.
  assert.match(await page.locator(".cm-content").innerText(), /stations\(first: 10\)/);
  // Its answer has a value for every key it asks for: the geometry, a blank node, is left out (#1582).
  const { nodes } = (await run(page)).data.stations;
  assert.equal(nodes.length, 10);
  assert.deepEqual(Object.keys(nodes[0]).filter((k) => nodes.every((n) => n[k] === null)), [], "keys that are always null");
  assert.ok("label" in nodes[0] && "code" in nodes[0], JSON.stringify(nodes[0]));
  assert.match(await page.locator('.gq-type[data-field="stations"] [data-key="hasGeometry"]').textContent(), /IRI of the record's geometry/);
  const titles = await page.locator("#gq-examples option").allTextContents();
  assert.ok(titles.includes("Filter stations on code"), titles.join(" | "));
  for (let i = 0; i < titles.length - 1; i++) {
    await page.selectOption("#gq-examples", String(i));
    const answer = await run(page);
    assert.equal(answer.errors, undefined, `${titles[i + 1]}: ${JSON.stringify(answer.errors)}`);
  }
  await page.selectOption("#gq-examples", String(titles.indexOf("Filter stations on code") - 1));
  assert.deepEqual((await run(page)).data.stations.nodes, [{ id: "https://example.org/rail#BXS", code: "BXS" }]);
  // Completion from the schema.
  await page.click(".cm-content");
  await page.keyboard.press("Control+a");
  await page.keyboard.type("{ stat");
  await page.keyboard.press("Control+Space");
  await page.locator(".cm-tooltip-autocomplete li").first().waitFor();
  const offered = await page.locator(".cm-tooltip-autocomplete li").allTextContents();
  assert.ok(offered.some((o) => o.startsWith("stations")), offered.join(" | "));
  await page.keyboard.press("Escape");
  // A key the schema does not have is marked.
  await page.keyboard.type("ions(first: 1) { nodes { nope } } }");
  await page.locator(".cm-lintRange-error").first().waitFor();
  assert.match((await run(page)).errors[0].message, /nope/);
  // The old address opens the same tab, on the dataset it names, and the query is kept.
  await page.goto(base + "/$/ui/graphql/ds");
  await ready(page);
  assert.match(await page.locator(".cm-content").innerText(), /nope/);
  // A browser that opens the endpoint is sent to the page.
  await page.goto(base + "/ds/graphql");
  await page.waitForURL(base + "/$/ui/graphql/ds");
});

test("the tools app's GraphQL tab, and Prettify", async (t) => {
  const page = await open(t, { theme: "dark" });
  await page.goto(base + "/~/ds/search");
  await page.locator("#sb-q").waitFor();
  await page.click("#tools-tabs >> text=GraphQL");
  await page.waitForURL(base + "/~/ds/graphql");
  await ready(page);
  // The header's picker is the dataset's: no second one in the page.
  assert.equal(await page.locator("#gq-ds").count(), 0);
  // The REST API link is the tools app's API page, nothing under /$/.
  assert.equal(await page.locator("#page-graphql a", { hasText: "REST API" }).getAttribute("href"), "/~/ds/api");
  await page.click(".cm-content");
  await page.keyboard.press("Control+a");
  await page.keyboard.type("{stations(first:1){nodes{id}}}");
  await page.click("#gq-prettify");
  assert.equal((await page.locator(".cm-content").innerText()).trim(), "{\n  stations(first: 1) {\n    nodes {\n      id\n    }\n  }\n}");
  assert.deepEqual((await run(page)).data.stations.nodes, [{ id: "https://example.org/rail#BXS" }]);
  // Ctrl+click on a key finds it in the schema list.
  await page.locator(".cm-content >> text=nodes").click();
  await page.locator(".cm-content >> text=stations").click({ modifiers: ["Control"] });
  await page.locator("#gq-schema details[open][data-field=stations]").waitFor();
});
