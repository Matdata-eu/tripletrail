// The Search page's Meaning mode (#1269): the search box's Words · Meaning switch, shown when
// the dataset has `tt:vector` values, which finds the nearest resources by a text (made a vector
// by the user's AI service, in the browser) or an IRI, in Chromium. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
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
// The guide's sample network, with embeddings on three stations.
const network = join(mkdtempSync(join(tmpdir(), "tt-meaning-")), "data.ttl");
writeFileSync(network, readFileSync(join(workspace, "docs", "guide", "data", "network.ttl"), "utf8") + `
@prefix tt: <http://w3id.org/tripletrail/fn#> .
ex:BXS ex:embedding "[0.9, 0.1, 0.2]"^^tt:vector .
ex:ANT ex:embedding "[0.2, 0.9, 0.1]"^^tt:vector .
ex:GNT ex:embedding "[0.8, 0.3, 0.1]"^^tt:vector .
`);
const plain = join(workspace, "docs", "guide", "data", "network.ttl");
const AI_BASE = "https://ai.test/v1";

let server;
let other;
let browser;
let base;
let plainBase;

/** Starts `tripletrail serve` with the sample network on a free port, and waits until it is ready. */
async function start(data = network) {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", data, "--ui", "admin,tools"], {
    stdio: ["ignore", "pipe", "pipe"],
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
  ({ child: server, address: base } = await start());
  ({ child: other, address: plainBase } = await start(plain));
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
  other?.kill();
});

/**
 * A page of a fresh browser context: wide enough for the top bar's search box, without the
 * first-visit tour, and reaching only the test's server (the map's base tiles are refused, so
 * the tests need no network). Errors thrown on the page fail the test.
 */
async function open(t, embeddings) {
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) => {
    const url = route.request().url();
    if (url.startsWith(base) || url.startsWith(plainBase)) return route.continue();
    if (url === AI_BASE + "/embeddings" && embeddings) {
      embeddings.push({ body: JSON.parse(route.request().postData()), auth: route.request().headers().authorization });
      return route.fulfill({ contentType: "application/json", body: JSON.stringify({ data: [{ embedding: [0.85, 0.2, 0.15] }] }) });
    }
    return route.abort();
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

const count = (page) => page.locator("#sb-count");
const flat = async (loc) => (await loc.innerText()).replace(/\s+/g, " ").trim();
/** A link as today's page makes it: the model as JSON in `m`. */
const link = (m) => base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify(m));


const names = (page) => page.locator("#sb-results tbody th.sb-name a").allInnerTexts();
const model = async (page) => JSON.parse(new URL(page.url()).searchParams.get("m"));

test("Meaning: an IRI finds the nearest resources in the results card, and the filters step aside", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/search/ds");
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  const mode = page.getByRole("radiogroup", { name: "Search by" });
  await mode.waitFor();
  // No separate Find similar card any more.
  assert.equal(await page.locator("#sb-similar, .sb-similar").count(), 0);
  await mode.getByRole("radio", { name: "Meaning" }).click();
  assert.equal(await page.locator("#sb-facets").evaluate((x) => x.inert), true);
  assert.match(await page.locator("#sb-facets-note").innerText(), /whole dataset/);
  assert.match(await page.locator("#sb-results").innerText(), /press Enter/);
  await page.locator("#sb-q").fill("https://example.org/rail#BXS");
  await page.locator("#sb-q").press("Enter");
  await count(page).filter({ hasText: "3 nearest by meaning" }).waitFor();
  assert.deepEqual(await names(page), ["Brussels-South", "Ghent-Sint-Pieters", "Antwerp-Central"]);
  assert.equal(await page.locator("#sb-results tbody td.num").first().innerText(), "1.000");
  assert.equal((await model(page)).mode, "meaning");
  // The link reopens it by meaning.
  await page.reload();
  await count(page).filter({ hasText: "3 nearest by meaning" }).waitFor();
  assert.equal(await mode.getByRole("radio", { name: "Meaning" }).getAttribute("aria-checked"), "true");
  // Words again: the class's results and the filters are back.
  await mode.getByRole("radio", { name: "Words" }).click();
  await page.locator("#sb-q").fill("");
  await count(page).filter({ hasText: "12 of 12 Section" }).waitFor();
  assert.equal(await page.locator("#sb-facets").evaluate((x) => x.inert), false);
});

test("Meaning: a text becomes a vector in the browser, by the user's AI service; the key stays there", async (t) => {
  const embeddings = [];
  const page = await open(t, embeddings);
  await page.addInitScript((baseUrl) => localStorage.setItem("tripletrail-ui_ai", JSON.stringify({ namespace: "yasgui-ai",
    val: { services: [{ id: "own-1", name: "Test AI", baseUrl, apiKey: "sk-test-123" }], defaultService: "own-1" }, time: 0 })), AI_BASE);
  const sent = [];
  page.on("request", (r) => { if (r.url().startsWith(base)) sent.push(r.url() + " " + (r.postData() || "") + " " + JSON.stringify(r.headers())); });
  await page.goto(base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify({ class: "Station", where: [], show: [], mode: "meaning" })));
  await page.locator("#sb-results", { hasText: "press Enter" }).waitFor();
  await page.locator("#sb-meaning-set summary").click();
  await page.locator("#sb-meaning-model").fill("test-embed");
  await page.locator("#sb-q").fill("the capital's southern station");
  // Typing alone asks nothing.
  await page.waitForTimeout(400);
  assert.equal(embeddings.length, 0);
  await page.locator("#sb-q").press("Enter");
  await count(page).filter({ hasText: "3 nearest by meaning" }).waitFor();
  assert.deepEqual(await names(page), ["Brussels-South", "Ghent-Sint-Pieters", "Antwerp-Central"]);
  assert.deepEqual(embeddings, [{ body: { model: "test-embed", input: "the capital's southern station" }, auth: "Bearer sk-test-123" }]);
  assert.equal(sent.filter((s) => s.includes("sk-test-123")).length, 0, "the key reached the server");
});

test("Meaning: without vectors in the dataset, no switch", async (t) => {
  const page = await open(t);
  await page.goto(plainBase + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify({ class: "Section", where: [], show: [], mode: "meaning" })));
  await page.locator("#sb-count", { hasText: "12 of 12 Section" }).waitFor();
  await page.waitForTimeout(500);
  assert.equal(await page.locator("#sb-mode").isVisible(), false);
  assert.equal(await page.locator("#sb-facets").evaluate((x) => x.inert), false);
});

test("Meaning in the tools app: offered from the dataset's own search, with nothing asked under /$/ (#1354)", async (t) => {
  const page = await open(t);
  const asked = [];
  page.on("request", (r) => {
    const u = new URL(r.url());
    if (r.url().startsWith(base) && u.pathname.startsWith("/$/")) asked.push(u.pathname);
  });
  await page.goto(base + "/~/ds/search");
  const mode = page.getByRole("radiogroup", { name: "Search by" });
  await mode.waitFor();
  await mode.getByRole("radio", { name: "Meaning" }).click();
  await page.locator("#sb-q").fill("https://example.org/rail#BXS");
  await page.locator("#sb-q").press("Enter");
  await count(page).filter({ hasText: "3 nearest by meaning" }).waitFor();
  assert.deepEqual(await names(page), ["Brussels-South", "Ghent-Sint-Pieters", "Antwerp-Central"]);
  assert.equal(await page.locator("#sb-meaning-property").inputValue(), "https://example.org/rail#embedding");
  assert.deepEqual(asked, [], "the tools app asks for nothing under /$/");
});

test("Meaning stays hidden in the tools app for a dataset without vectors (#1354)", async (t) => {
  const page = await open(t);
  await page.goto(plainBase + "/~/ds/search");
  await count(page).filter({ hasText: "of 12 Section" }).waitFor();
  assert.equal(await page.getByRole("radiogroup", { name: "Search by" }).isVisible(), false);
});

test("on a phone, Words, Meaning and the settings are inside the window (#2620)", async (t) => {
  const page = await open(t);
  /** How far the page is wider than the window, and whether each of `of` is inside it. */
  const fits = (...of) => page.evaluate((of) => [document.documentElement.scrollWidth - innerWidth, ...of.map((s) => {
    const r = document.querySelector(s).getBoundingClientRect();
    return r.width > 0 && r.left >= 0 && r.right <= innerWidth;
  })], of);
  for (const width of [360, 390]) for (const path of ["/$/ui/search/ds", "/~/ds/search"]) {
    await page.setViewportSize({ width, height: 844 });
    await page.goto(base + path);
    await page.getByRole("radiogroup", { name: "Search by" }).waitFor();
    await count(page).filter({ hasText: "of 12 Section" }).waitFor();
    const where = `${path} at ${width} px`;
    const box = ["#sb-q", "#sb-mode [data-mode=words]", "#sb-mode [data-mode=meaning]", "#sb-meaning-set summary"];
    assert.deepEqual(await fits(...box), [0, true, true, true, true], where);
    await page.locator("#sb-meaning-set summary").click();
    assert.deepEqual(await fits(".sb-meaning-body"), [0, true], "the settings, " + where);
  }
});
