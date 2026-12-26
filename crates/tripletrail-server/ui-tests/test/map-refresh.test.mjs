// The Map page's refresh (#2070): after a write that moves a station, the button shows it at its
// new place, and no longer at the old one, with the view, the filters and the open card as they
// were; at an interval it does so by itself, and rests while the page is hidden. In Chromium, on
// the guide's sample network. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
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

let server;
let browser;
let base;

/** Starts `tripletrail serve` with the sample network on a free port, and waits until it is ready. */
async function start() {
  const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network], {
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
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  // Wait for the server to exit before removing its store, which it may still be writing (#1303).
  if (server) {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  }
});

/** A page reaching only the test's server, without the first-visit tour; errors on it fail the test. */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 } });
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

const RAIL = "https://example.org/rail#";
// In the North Sea, where the network has nothing.
const SEA = "#12/51.6000/2.6000";

/** Puts a new station `code`, called `label`, at `lon lat`, or moves it there. */
async function put(code, label, lon, lat) {
  const s = `<${RAIL}${code}>`;
  const g = `<${RAIL}${code}-place>`;
  const r = await fetch(base + "/ds/update", { method: "POST", headers: { "Content-Type": "application/sparql-update" }, body:
    `PREFIX geo: <http://www.opengis.net/ont/geosparql#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
     DELETE WHERE { ${g} geo:asWKT ?w } ;
     DELETE WHERE { ${s} rdfs:label ?l } ;
     INSERT DATA { ${s} a <${RAIL}Station> ; rdfs:label "${label}" ; geo:hasGeometry ${g} . ${g} geo:asWKT "POINT(${lon} ${lat})"^^geo:wktLiteral }` });
  assert.ok(r.ok, `${r.status} ${await r.text()}`);
}

/** The map at `link` (query and hash), its list of the features in view open. */
async function openMap(page, link) {
  await page.goto(base + "/$/ui/map/ds" + link);
  await page.locator('#map-layers .map-entry[data-id="Station"] .map-count:not(.map-counting)').waitFor();
  await page.locator("#map-inview summary").click();
}
const inView = (page) => page.locator("#map-inview .map-inview-list button");
/** Waits until the list of the features in view is `names`. */
async function shows(page, names, timeout = 15000) {
  await page.waitForFunction((want) => {
    const list = [...document.querySelectorAll("#map-inview .map-inview-list button")].map((b) => b.textContent).sort();
    return document.querySelector(".map-inview-status").textContent && JSON.stringify(list) === want;
  }, JSON.stringify([...names].sort()), { timeout }).catch(async (e) => {
    throw new Error(`${e.message}: in view ${JSON.stringify(await inView(page).allInnerTexts())}, wanted ${JSON.stringify(names)}`);
  });
}

test("Map refresh: the button shows a moved station at its new place only", async (t) => {
  await put("M1", "Mover", 2.6, 51.6);
  await put("M2", "Anchor", 2.601, 51.601);
  const page = await open(t);
  await openMap(page, "?hide=Section" + SEA);
  await shows(page, ["Mover", "Anchor"]);
  const asOf = await page.locator("#map-asof").innerText();
  assert.match(asOf, /^Data as of /);

  // A card open beside the map, read down to its end.
  await inView(page).getByText("Anchor").click();
  const frame = page.frameLocator("#map-detail iframe");
  await frame.getByText("Anchor").first().waitFor();
  const link = page.url();

  // Away, out of view; and the other one's name changes.
  await put("M1", "Mover", 2.9, 51.9);
  await put("M2", "Anchor renamed", 2.601, 51.601);
  await page.locator("#map-refresh").focus();
  await page.keyboard.press("Enter");
  await shows(page, ["Anchor renamed"]);
  await frame.getByText("Anchor renamed").first().waitFor();
  assert.equal(page.url(), link, "the view, the hidden layer and the open feature stay");
  assert.notEqual(await page.locator("#map-asof").innerText(), asOf, "the time of the data");
  assert.equal(await page.evaluate(() => document.activeElement.id), "map-refresh", "the focus stays");

  // And back: at the new place.
  await put("M1", "Mover", 2.602, 51.602);
  await page.getByRole("button", { name: "Refresh the map" }).click();
  await shows(page, ["Anchor renamed", "Mover"]);
});

test("Map refresh: the counts beside the layers follow", async (t) => {
  const page = await open(t);
  await openMap(page, SEA);
  const count = page.locator('#map-layers .map-entry[data-id="Station"] .map-count:not(.map-counting)');
  const before = Number(await count.innerText());
  await put("M3", "Third", 2.603, 51.603);
  await page.locator("#map-refresh").click();
  await page.locator('#map-layers .map-entry[data-id="Station"] .map-count:not(.map-counting)', { hasText: String(before + 1) }).waitFor({ timeout: 40000 });
});

test("Map refresh: at an interval the page follows by itself, and rests while it is hidden", async (t) => {
  await put("M4", "Patrol", 2.4, 51.4);
  const page = await open(t);
  await openMap(page, "#12/51.4000/2.4000");
  await shows(page, ["Patrol"]);
  // By the keyboard: from Off to every 5 seconds. The link keeps it.
  await page.getByRole("button", { name: "Refresh by itself" }).focus();
  await page.keyboard.press("Enter");
  assert.equal(await page.getByRole("menuitemradio", { name: "Off" }).getAttribute("aria-checked"), "true");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  assert.equal(new URL(page.url()).searchParams.get("refresh"), "5");
  assert.match(await page.locator("#map-asof").innerText(), /every 5 seconds/);

  await put("M4", "Patrol", 2.5, 51.5);
  await shows(page, [], 9000);

  // Hidden: nothing is asked. Shown again: at once.
  let asked = 0;
  page.on("request", (r) => { if (r.url().endsWith("/ds/tiles/version")) asked++; });
  const visible = (state) => page.evaluate((state) => {
    Object.defineProperty(document, "visibilityState", { value: state, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
  }, state);
  await page.waitForTimeout(500);
  await visible("hidden");
  asked = 0;
  await put("M4", "Patrol", 2.4, 51.4);
  await page.waitForTimeout(6000);
  assert.equal(asked, 0, "requests while the page is hidden");
  await visible("visible");
  await shows(page, ["Patrol"], 4000);

  // The link opens with the interval on.
  await page.reload();
  await page.locator("#map-refresh-every.on").waitFor();
});

test("Map refresh: a refresh that fails says so, and keeps the open card", async (t) => {
  const page = await open(t);
  await openMap(page, "?feature=" + encodeURIComponent(RAIL + "M4") + SEA);
  const frame = page.frameLocator("#map-detail iframe");
  await frame.getByText("Patrol").first().waitFor();
  const context = page.context();
  await context.setOffline(true);
  await page.locator("#map-refresh").click();
  await page.locator("#map-asof.bad", { hasText: "refresh failed" }).waitFor();
  assert.ok(await frame.getByText("Patrol").first().isVisible());
  await context.setOffline(false);
  await page.locator("#map-refresh").click();
  await page.locator("#map-asof:not(.bad)").waitFor();
});
