// The tools app with a configuration (`--tools-config`, #45): its title and footer, the tools a
// dataset has (the header and the links offer only those), and the map's base maps.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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
const EX = "https://example.org/rail#";

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "tt-tools-config-"));
  writeFileSync(join(dir, "tools.yaml"), `title: Rail <Atlas>
footer: Open data & friends
links:
  - {label: Privacy, url: "https://example.org/privacy"}
datasets:
  - name: ds
    tools: [search, map, describe]
basemaps:
  - {title: Example tiles, tiles: "https://tiles.example/{z}/{x}/{y}.png", attribution: "<i>Example</i>"}
`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--ui", "tools", "--tools-config", join(dir, "tools.yaml")], {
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
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page of a fresh context that reaches only the test's server; errors on it, console errors (but the base map's refused tiles)
 *  and failed requests other than the ones a test expects fail the test. */
async function open(t, { allow = [] } = {}) {
  const context = await browser.newContext({ viewport: { width: 1400, height: 950 } });
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (m.type() === "error" && !/Failed to load resource|AJAXError/.test(m.text())) errors.push(m.text()); });
  // The app asks for nothing under /$/ but the sign-in (#1335), the describe page's frame too.
  page.on("request", (r) => {
    const u = new URL(r.url());
    if (r.url().startsWith(base) && u.pathname.startsWith("/$/") && !u.pathname.startsWith("/$/sso/")) errors.push(`asked ${u.pathname}`);
  });
  page.on("response", (r) => {
    const p = new URL(r.url()).pathname;
    if (r.status() >= 400 && r.url().startsWith(base) && !allow.includes(p)) errors.push(`${r.status()} ${p}`);
  });
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

test("the configuration's title, footer, tools and base maps (#45)", async (t) => {
  const page = await open(t, { allow: ["/~/ds/query"] });
  await page.goto(base + "/~/");
  await page.locator("#start-q").waitFor();
  assert.match(await page.title(), /Rail <Atlas>/);
  assert.match(await page.locator("footer").innerText(), /Open data & friends/);
  assert.equal(await page.locator("footer a", { hasText: "Privacy" }).getAttribute("href"), "https://example.org/privacy");
  // A search's results link only to the tools the dataset has: describe and the map.
  await page.fill("#start-q", "Brussels-South");
  await page.press("#start-q", "Enter");
  const hit = page.locator("#start-results li", { hasText: "Brussels-South" }).first();
  await hit.waitFor();
  assert.equal(await hit.locator("a", { hasText: "Explore" }).count(), 0);
  assert.equal(await hit.locator("a", { hasText: "Map" }).count(), 1);
  await hit.locator("a", { hasText: "Brussels-South" }).click();
  await page.waitForURL(base + "/~/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
  // The header and the describe tool's links offer the same.
  const tabs = await page.locator("#tools-tabs a:visible").allInnerTexts();
  assert.deepEqual(tabs.map((x) => x.trim()), ["Search", "Map", "Describe"]);
  await page.locator("#describe-cross a", { hasText: "Map" }).waitFor();
  assert.equal(await page.locator("#describe-cross", { hasText: "Explore" }).count(), 0);
  assert.equal(await page.locator("#describe-cross", { hasText: "Query" }).count(), 0);
  // A tool that is off is not there.
  await page.goto(base + "/~/ds/query");
  await page.locator("#page-missing").waitFor();
  // The map offers the configuration's base maps; their credit is text.
  await page.goto(base + "/~/ds/map");
  await page.locator('button[aria-label="Base map"]').click();
  const items = await page.locator(".map-basemap").allInnerTexts();
  assert.ok(items.some((x) => x.includes("Example tiles")), items.join(" | "));
});

test("the describe page itself links to no tool the dataset lacks (#2155)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
  await page.locator("[data-open-in]", { hasText: "Open in map" }).waitFor();
  assert.deepEqual(await page.locator("[data-open-in]").allInnerTexts(), ["Open in map"]);
  // The page's own parts work as before: its map, its tabs and Copy.
  await page.locator(".maplibregl-canvas").first().waitFor();
  assert.ok(await page.getByRole("tab").count() > 1);
  assert.ok(await page.getByRole("button", { name: "Copy IRI" }).isVisible());
});
