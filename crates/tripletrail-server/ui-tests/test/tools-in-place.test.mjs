// A resource's IRI opened in a browser, on a server with the tools app and `--base-iri` (#43):
// the tools app's describe page answers in place, the address stays the IRI, and a resource
// followed in the description opens at its own IRI in the whole window. The browser reaches the
// server as https://data.example.org through a route that forwards the host, as a proxy would.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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
const SITE = "https://data.example.org";
const DATA = `
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix op: <${SITE}/op/> .
op:A a <http://example.com/Station> ; rdfs:label "Station Aalst" ; <http://example.com/next> op:B .
op:B a <http://example.com/Station> ; rdfs:label "Station Brugge" .
`;

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "tt-in-place-"));
  writeFileSync(join(dir, "ds.ttl"), DATA);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", join(dir, "ds.ttl"), "--ui", "tools",
    "--base-iri", `ds=${SITE}/`], { stdio: ["ignore", "pipe", "pipe"] });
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

/** A page whose requests to the site go to the test's server, as through a proxy; errors on it fail the test. */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1400, height: 950 } });
  let closed = false;
  await context.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== SITE) return route.abort();
    try {
      const response = await route.fetch({
        url: base + url.pathname + url.search,
        headers: { ...route.request().headers(), "x-forwarded-host": "data.example.org", "x-forwarded-proto": "https" },
        maxRedirects: 0,
      });
      await route.fulfill({ response });
    } catch (e) {
      // A request still in flight when the test closes its context: nothing is waiting for it.
      if (!closed) throw e;
    }
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (m.type() === "error" && !/Failed to load resource|AJAXError/.test(m.text())) errors.push(m.text()); });
  page.on("request", (r) => {
    const u = new URL(r.url());
    if (u.pathname.startsWith("/$/") && !u.pathname.startsWith("/$/sso/")) errors.push(`asked ${u.pathname}`);
  });
  page.on("response", (r) => { if (r.status() >= 400) errors.push(`${r.status()} ${new URL(r.url()).pathname}`); });
  t.after(async () => {
    closed = true;
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

test("a resource's IRI shows the tools' describe page with the IRI kept in the address", async (t) => {
  const page = await open(t);
  await page.goto(SITE + "/op/A");
  const frame = page.frameLocator("#describe-frame");
  await frame.getByText("Station Aalst").first().waitFor();
  assert.equal(page.url(), SITE + "/op/A");
  assert.equal(await page.locator("#describe-iri").inputValue(), SITE + "/op/A");
  assert.equal(await page.locator("#tools-tabs a[aria-current=page]").textContent(), "Describe");
  assert.match(await page.title(), /^Describe · ds · /);
  // A resource followed in the description opens at its own IRI, in the whole window.
  await frame.locator("a", { hasText: "Station Brugge" }).first().click();
  await page.waitForURL(SITE + "/op/B");
  await page.frameLocator("#describe-frame").getByText("Station Brugge").first().waitFor();
  assert.equal(await page.locator("#describe-iri").inputValue(), SITE + "/op/B");
  assert.equal(await page.locator("#describe-frame").count(), 1);
  assert.equal(await page.frameLocator("#describe-frame").locator("#describe-frame").count(), 0, "no shell in the frame");
  // Back is the first resource again.
  await page.goBack();
  await page.waitForURL(SITE + "/op/A");
  await page.frameLocator("#describe-frame").getByText("Station Aalst").first().waitFor();
  // The app's own tabs leave the IRI for the app's paths.
  await page.click("#tools-tabs >> text=Search");
  await page.waitForURL(SITE + "/~/ds/search");
});
