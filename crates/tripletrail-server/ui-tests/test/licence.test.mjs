// The enterprise licence in the web UI (enterprise #263), in Chromium: a card on the Server
// page and a warning over every page. The open core has no licence, so its server's answers get
// one here, as the enterprise server gives them to admins (its test, `licence_state_is_shown_to_admins_only` in
// `tests/auth.rs`, checks those). `TRIPLETRAIL_BIN` names the `tripletrail` binary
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

const own = { v: 1, id: "2026-042", kid: "test", customer: "Example Rail AS", issued: "2025-12-01", expires: "2026-12-31",
  features: ["sso", "audit", "row-policies"], max_nodes: 3, max_cores: 16 };
const STANDINGS = {
  valid: { status: "valid", active: true, license: own },
  expiring: { status: "expiring", active: true, daysLeft: 20, license: own, warning: "the licence expires on 2026-12-31 (20 days left): renew it" },
  grace: { status: "grace", active: true, daysLeft: 1, license: own, warning: "the licence expired on 2026-12-31; the features turn off in 1 days" },
  lapsed: { status: "lapsed", active: false, license: own, warning: "the licence expired on 2026-12-31: the enterprise features are off",
    rowPolicies: { inUse: true, enforced: true, editable: false, reason: "Row-level policies stay enforced, but changing them needs a licence" },
    auditLog: { running: true, licensed: false, message: "the audit log keeps running" } },
  missing: { status: "missing", active: false, reason: "no licence", warning: "no licence" },
  invalid: { status: "invalid", active: false, reason: "the signature does not match", warning: "licence refused" },
};

/** The page answered as by an enterprise server whose licence stands as `l()`. */
async function licensed(page, l) {
  const add = (path, value) => page.route(base + path, async (route) => {
    const r = await route.fetch();
    await route.fulfill({ response: r, json: { ...(await r.json()), ...value() } });
  });
  await add("/$/server", () => ({ edition: "enterprise", license: l() }));
  await add("/$/ui/config.json", () => (l().warning && l().status !== "missing"
    ? { license: { status: l().status, expires: l().license?.expires, warning: l().warning } } : {}));
}
const card = (page) => page.locator("#server-licence");
const banner = (page) => page.locator("#licence-banner");
async function openServer(page) {
  await page.goto(base + "/$/ui/server");
  await page.locator("#server-updated").filter({ hasText: "Updated" }).waitFor();
}

test("Licence: the Server page shows each standing, and what stops", async (t) => {
  const page = await open(t);
  let now = STANDINGS.valid;
  await licensed(page, () => now);
  const shown = {};
  for (const name of Object.keys(STANDINGS)) {
    now = STANDINGS[name];
    await openServer(page);
    await card(page).waitFor();
    shown[name] = await card(page).innerText();
  }
  assert.match(shown.valid, /Valid\n/);
  for (const part of ["Example Rail AS", "2026-042", "2026-12-31", "single sign-on, audit log, row-level policies", "3 servers, 16 CPU cores per server"]) {
    assert.ok(shown.valid.includes(part), `${part} in ${shown.valid}`);
  }
  assert.match(shown.valid, /Stops when it lapses\s+Signing in with single sign-on\s+Starting a new audit log/);
  assert.match(shown.expiring, /Ends in 20 days/);
  assert.match(shown.grace, /Ended on 2026-12-31\. Everything keeps working for 1 day more/);
  assert.match(shown.lapsed, /Lapsed: it ended on 2026-12-31/);
  assert.match(shown.lapsed, /Stopped\s+Signing in/);
  assert.match(shown.lapsed, /stay enforced, but changing them needs a licence/);
  assert.match(shown.lapsed, /The audit log keeps running/);
  assert.match(shown.missing, /No licence: the enterprise features are off/);
  assert.doesNotMatch(shown.missing, /Holder|Stopped/);
  assert.match(shown.invalid, /Refused: the signature does not match/);
});

test("Licence: a warning over every page, closed for the session until the standing changes", async (t) => {
  const page = await open(t);
  let now = STANDINGS.valid;
  await licensed(page, () => now);
  await openServer(page);
  assert.ok(await banner(page).isHidden(), "a valid licence has no warning");
  now = STANDINGS.missing;
  await openServer(page);
  assert.ok(await banner(page).isHidden(), "nor has a server without one");

  now = STANDINGS.expiring;
  await page.goto(base + "/$/ui/datasets");
  await banner(page).filter({ hasText: "The licence expires on 2026-12-31 (20 days left)" }).waitFor();
  assert.equal(await banner(page).getAttribute("role"), "status");
  await banner(page).getByRole("link", { name: "Licence details" }).click();
  await card(page).filter({ hasText: "Ends in 20 days" }).waitFor();
  await page.getByRole("button", { name: "Dismiss the licence warning" }).click();
  assert.ok(await banner(page).isHidden());
  await openServer(page);
  assert.ok(await banner(page).isHidden(), "closed for the session");

  now = STANDINGS.grace;
  await openServer(page);
  await banner(page).filter({ hasText: "The licence expired" }).waitFor();
});

test("Licence: the open core, and a caller who gets none, see nothing of it", async (t) => {
  const page = await open(t);
  await openServer(page);
  assert.ok(await card(page).isHidden());
  assert.ok(await banner(page).isHidden());
  assert.doesNotMatch(await page.locator("#page-server").innerText(), /licence/i);
});
