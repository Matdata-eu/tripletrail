// No console errors on a clean page load of the web UI (#369). `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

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

let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network], { stdio: ["ignore", "pipe", "pipe"] });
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
  // Pages are opened once the server is ready (#420): on a loaded runner a debug build can take
  // longer than a few seconds, and the pages are then checked as a user finds them.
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

// The routes of the web UI that load without a dataset chosen, and the dataset's own pages:
// its dialog too, on this server without --limits (#805).
const pages = ["/$/ui/", "/$/ui/datasets", "/$/ui/datasets/ds", "/$/ui/server", "/$/ui/query", "/$/ui/search", "/$/ui/explore"];

// A server still starting is shown as such, without a failed request in the console (#420):
// the page reads /$/ready?report, which answers 200 whether ready or not.
test("a server not ready yet shows it without a console error", async (t) => {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) => {
    const url = new URL(route.request().url());
    if (!route.request().url().startsWith(base)) return route.abort();
    if (url.pathname === "/$/ready") {
      // The answer of a server whose spatial indexes are still being built.
      const body = { ready: false, starting: false, stopping: false, damaged: [], copying: [], datasets: { network: { spatial_index: false } } };
      return route.fulfill({ status: url.searchParams.has("report") ? 200 : 503, contentType: "application/json", body: JSON.stringify(body) });
    }
    return route.continue();
  });
  const page = await context.newPage();
  t.after(() => context.close());
  const errors = [];
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  page.on("response", (r) => { if (r.status() >= 400) errors.push(`${r.status()} ${new URL(r.url()).pathname}`); });
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(base + "/$/ui/server", { waitUntil: "networkidle" });
  assert.equal(await page.textContent("#status-text"), "building indexes");
  assert.match(await page.textContent("#server-kv"), /no \(building spatial indexes\)/);
  assert.deepEqual(errors.filter((e) => !/ERR_FAILED|net::/.test(e)), [], "console errors");
});

// Signing out of a single sign-on session (enterprise#202). The open edition has none, so the test
// plays the server's part, and the provider's: it sends the browser back to the page.
for (const atProvider of [true, false]) {
  test(`Sign out ${atProvider ? "goes by the provider and comes back" : "loads the page again"}`, async (t) => {
    const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    t.after(() => context.close());
    await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
    const provider = "https://login.example.org/logout";
    const visits = [];
    let session = true;
    await context.route("**/*", (route) => {
      const url = new URL(route.request().url());
      const back = url.searchParams.get("return");
      if (url.origin + url.pathname === provider) {
        visits.push(back);
        return route.fulfill({ contentType: "text/html", body: `<script>location.replace(${JSON.stringify(base + back)})</script>` });
      }
      if (url.origin !== base) return route.abort();
      if (url.pathname === "/$/sso") {
        return route.fulfill({ json: {
          signIn: [{ name: "Example Rail", login: "/$/sso/login?issuer=0" }],
          signedIn: session ? { agent: "https://example.org/people/dana", groups: [] } : null,
        } });
      }
      if (url.pathname === "/$/sso/logout") {
        session = false;
        if (!atProvider) return route.fulfill({ status: 204 });
        return route.fulfill({ json: { signOutAtProvider: provider + "?return=" + encodeURIComponent(back) } });
      }
      return route.continue();
    });
    const page = await context.newPage();
    await page.goto(base + "/$/ui/server");
    await page.locator("#token-btn").click();
    await page.locator("#sso-buttons").getByRole("button", { name: "Sign out" }).click();
    await page.locator("#sso-buttons a", { hasText: "Example Rail" }).waitFor({ state: "attached" });
    assert.equal(page.url(), base + "/$/ui/server");
    assert.deepEqual(visits, atProvider ? ["/$/ui/server"] : []);
  });
}

// A clean page load logs no error in the console (#369): the open edition has no browser
// sign-in, and asking for it must not show up as a failed request.
for (const path of pages) {
  test(`${path} loads without a console error`, async (t) => {
    const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
    await context.route("**/*", (route) =>
      route.request().url().startsWith(base) ? route.continue() : route.abort());
    const page = await context.newPage();
    t.after(() => context.close());
    const errors = [];
    page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
    page.on("response", (r) => { if (r.status() >= 400) errors.push(`${r.status()} ${new URL(r.url()).pathname}`); });
    page.on("pageerror", (e) => errors.push(String(e)));
    await page.goto(base + path, { waitUntil: "networkidle" });
    // Failures of the requests refused above (other hosts) are not the page's.
    const ours = errors.filter((e) => !/ERR_FAILED|net::/.test(e));
    assert.deepEqual(ours, [], `console errors on ${path}`);
  });
}
