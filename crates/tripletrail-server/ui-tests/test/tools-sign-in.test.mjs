// Sign-in for the tools app at /~/ (#44), on a server that reads nothing anonymously: the
// "Sign in with a key" dialog, the key kept for the tab and sent only to this server, no query
// history in MatGUI once signed in, a refused key asking again where the page is, and sign-out.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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
const EX = "https://example.org/rail#";
const KEY = "reader-key-0123456789";

let server;
let browser;
let base;
let dir;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  dir = mkdtempSync(join(tmpdir(), "ui-tools-sign-in-"));
  const auth = join(dir, "auth.json");
  const sha256 = createHash("sha256").update(KEY).digest("hex");
  writeFileSync(auth, JSON.stringify({ auth: { apiKeys: [{ sha256, agent: "https://example.org/people/reader" }], anonymous: false } }));
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--ui", "tools", "--auth-config", auth], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  base = await new Promise((done, fail) => {
    let seen = "";
    const look = (chunk) => {
      seen += chunk;
      const m = seen.match(/listening on (https?:\/\/[^/\s]+)\//);
      if (m) done(m[1]);
    };
    server.stdout.on("data", look);
    server.stderr.on("data", look);
    server.on("exit", (code) => fail(new Error(`tripletrail exited (${code}): ${seen}`)));
  });
  for (let i = 0; i < 600; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
  if (server) await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A page that reaches only the test's server; the requests to it, with their headers. */
async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1400, height: 950 } });
  // A test may end while the page still loads: a route's answer then fails, and nobody waits
  // for it (#1905). Before the end, a failure of a route fails the test.
  let over = false;
  const guarded = (answer) => async (route) => {
    try { await answer(route); } catch (e) { if (!over) throw e; }
  };
  await context.route("**/*", guarded((route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort()));
  const page = await context.newPage();
  const add = page.route.bind(page);
  page.route = (url, answer) => add(url, guarded(answer));
  const errors = [];
  const requests = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("request", (r) => { if (r.url().startsWith(base)) requests.push(r); });
  t.after(async () => {
    over = true;
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return { page, requests };
}
const dialog = (page) => page.getByRole("dialog", { name: "Sign in with a key" });
async function signIn(page) {
  await page.goto(base + "/~/");
  await dialog(page).waitFor();
  await dialog(page).getByLabel("API key").fill(KEY);
  await dialog(page).getByRole("button", { name: "Sign in" }).click();
  await page.locator("#tools-sign-in", { hasText: "Sign out" }).waitFor();
}

test("without anonymous reading, the tools ask for a key, refuse a wrong one and read with the right one (#44)", async (t) => {
  const { page, requests } = await open(t);
  await page.goto(base + "/~/");
  const d = dialog(page);
  await d.waitFor();
  assert.match(await d.textContent(), /nothing here to read without a key/);
  await d.getByLabel("API key").fill("not-a-key");
  await d.getByRole("button", { name: "Sign in" }).click();
  await d.locator(".sign-in-status.error", { hasText: "does not know that key" }).waitFor();
  await d.getByLabel("API key").fill(KEY);
  await d.getByRole("button", { name: "Sign in" }).click();
  // Signed in, the page loads again where it was and lists what the key may read.
  await page.locator("#tools-sign-in", { hasText: "Sign out" }).waitFor();
  assert.equal(page.url(), base + "/~/");
  await page.locator("#start-ds option[value=ds]").waitFor({ state: "attached" });
  // The key is kept for the tab only, never beside the admin token.
  assert.equal(await page.evaluate(() => sessionStorage.getItem("tripletrail-tools-key")), KEY);
  assert.deepEqual(await page.evaluate(() => Object.keys(localStorage).filter((k) => /token|key/i.test(k))), []);
  const listed = requests.filter((r) => new URL(r.url()).pathname === "/~/config.json").at(-1);
  const h = await listed.allHeaders();
  assert.equal(h["authorization"], "Bearer " + KEY);
  assert.equal(h["x-tripletrail-client"], "tools");
  assert.ok(!Object.keys(h).some((k) => k.startsWith("x-tripletrail-view-as")), Object.keys(h).join(", "));
  // Sign out: anonymous again, and asked again.
  await page.locator("#tools-sign-in").click();
  await dialog(page).waitFor();
  assert.equal(await page.evaluate(() => sessionStorage.getItem("tripletrail-tools-key")), null);
});

test("signed in, MatGUI keeps no query history and sends the key to this server only (#44)", async (t) => {
  const { page, requests } = await open(t);
  // Another endpoint typed in a tab gets the query without the key.
  const elsewhere = [];
  await page.route("http://other.example/**", async (route) => {
    elsewhere.push(await route.request().allHeaders());
    await route.fulfill({ status: 200, contentType: "application/sparql-results+json", body: '{"head":{"vars":[]},"results":{"bindings":[]}}' });
  });
  await signIn(page);
  await page.goto(base + "/~/ds/query");
  await page.locator("#yasgui .CodeMirror").first().waitFor();
  await page.evaluate(() => {
    const cm = [...document.querySelectorAll("#yasgui .CodeMirror")].at(-1).CodeMirror;
    cm.setValue("SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }");
  });
  const skip = page.getByRole("button", { name: "Skip" });
  await page.locator(".yasgui-runButton").waitFor();
  await skip.first().waitFor({ timeout: 2000 }).then(() => skip.first().click(), () => {});
  await page.click(".yasgui-runButton");
  await page.waitForFunction(() => document.querySelectorAll(".yasr .tabulator-row").length === 1);
  const asked = requests.filter((r) => new URL(r.url()).pathname === "/ds/sparql" && r.method() === "POST").at(-1);
  assert.equal((await asked.allHeaders())["authorization"], "Bearer " + KEY);
  assert.deepEqual(await page.evaluate(() => Object.keys(localStorage).filter((k) => localStorage.getItem(k).includes("COUNT(*)"))), [],
    "no tabs or history kept");
  // An address of this server other than the one MatGUI started with gets the key too: MatGUI
  // alone sends headers only to the endpoint of its configuration (6.19).
  await page.evaluate(async (endpoint) => { (await import(document.documentElement.dataset.assets + "tools/query.js")).matgui().getTab().setEndpoint(endpoint); }, base + "/ds/query");
  const [again] = await Promise.all([
    page.waitForRequest((r) => new URL(r.url()).pathname === "/ds/query" && r.method() === "POST"),
    page.click(".yasgui-runButton"),
  ]);
  assert.equal((await again.allHeaders())["authorization"], "Bearer " + KEY);
  assert.equal((await again.response()).status(), 200);
  await page.evaluate(async () => { (await import(document.documentElement.dataset.assets + "tools/query.js")).matgui().getTab().setEndpoint("http://other.example/sparql"); });
  await page.click(".yasgui-runButton");
  for (let i = 0; i < 50 && !elsewhere.length; i++) await page.waitForTimeout(100);
  // The app's CSP (connect-src 'self', #1335) stops the request before it leaves; were it let
  // through, it would carry no credentials.
  for (const h of elsewhere) {
    assert.equal(h["authorization"], undefined);
    assert.equal(h["x-tripletrail-client"], undefined);
  }
  assert.equal(await page.evaluate(async () => {
    const { matgui } = await import(document.documentElement.dataset.assets + "tools/query.js");
    return JSON.stringify(matgui().config.requestConfig.headers(matgui()));
  }), "{}", "no headers for another origin's endpoint");
});

test("a refused key asks again where the page is, and describe reads with the key (#44)", async (t) => {
  const { page } = await open(t);
  await signIn(page);
  // The describe tool shows the description asked for with the key, and follows its links.
  await page.goto(base + "/~/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
  const frame = page.frameLocator("#describe-frame");
  await frame.getByText("Brussels-South").first().waitFor();
  await frame.getByText("Incoming links").first().click();
  await frame.locator(`a[href*="${encodeURIComponent(EX + "S01")}"]:visible`).first().click();
  await page.waitForURL(base + "/~/ds/describe?iri=" + encodeURIComponent(EX + "S01"));
  await frame.getByText("S01").first().waitFor();
  // The key stops working: the next data call asks for one again, and the address stays.
  await page.evaluate(() => sessionStorage.setItem("tripletrail-tools-key", "expired-key"));
  await page.click("#describe-cross >> text=Explore");
  const url = base + "/~/ds/explore?iri=" + encodeURIComponent(EX + "S01");
  await page.waitForURL(url);
  await dialog(page).waitFor();
  assert.match(await dialog(page).textContent(), /refused your key/);
  assert.equal(page.url(), url);
  await dialog(page).getByLabel("API key").fill(KEY);
  await dialog(page).getByRole("button", { name: "Sign in" }).click();
  await page.locator(".ex-node", { hasText: "BXS" }).first().waitFor();
  assert.equal(page.url(), url);
});

test("signed in, the describe page's map draws and its formats and download carry the key (#1360)", async (t) => {
  const { page, requests } = await open(t);
  await signIn(page);
  await page.goto(base + "/~/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
  const frame = page.frameLocator("#describe-frame");
  await frame.getByText("Brussels-South").first().waitFor();
  // The map draws the resource.
  await frame.locator("#mg-live-map canvas").waitFor();
  // Another format is asked for with the key, and shows.
  await frame.getByRole("tab", { name: "RDF" }).click();
  await frame.locator('.seg-btn[data-format="nt"]').click();
  await frame.locator("#mg-rdf", { hasText: "<" + EX + "BXS>" }).first().waitFor();
  // The download is asked for with the key too, and saved as a file.
  const [download] = await Promise.all([page.waitForEvent("download"), frame.locator("#mg-rdf-download").click()]);
  const { readFileSync } = await import("node:fs");
  const saved = readFileSync(await download.path(), "utf8");
  assert.match(saved, /Brussels-South/);
  assert.match(download.suggestedFilename(), /\.nt$/);
  const formats = requests.filter((r) => /\/describe\?/.test(r.url()) && /format=nt|\.nt\b/.test(r.url()));
  assert.ok(formats.length, "the format was asked for");
  for (const r of formats) assert.equal((await r.allHeaders())["authorization"], "Bearer " + KEY, r.url());
});

test("signed in, the describe card's Export menu downloads each format with the key (#1360)", async (t) => {
  const { page, requests } = await open(t);
  await signIn(page);
  await page.goto(base + "/~/ds/describe?iri=" + encodeURIComponent(EX + "BXS"));
  const frame = page.frameLocator("#describe-frame");
  await frame.getByText("Brussels-South").first().waitFor();
  const { readFileSync } = await import("node:fs");
  for (const [label, ext] of [["Turtle", "ttl"], ["JSON-LD", "jsonld"], ["N-Triples", "nt"], ["RDF/XML", "rdf"]]) {
    await frame.locator("details.menu summary", { hasText: "Export" }).click();
    const [download] = await Promise.all([page.waitForEvent("download"),
      frame.locator(".menu-items a", { hasText: label }).click()]);
    assert.equal(download.suggestedFilename(), "BXS." + ext);
    assert.match(readFileSync(await download.path(), "utf8"), /Brussels-South/, label);
    const asked = requests.filter((r) => /\/describe\?/.test(r.url()) && r.url().includes("format=" + ext));
    assert.ok(asked.length, `${label} was asked for`);
    for (const r of asked) assert.equal((await r.allHeaders())["authorization"], "Bearer " + KEY, r.url());
  }
});

const PROVIDER = "https://login.example.org/logout";
/** The provider's end of a sign-out (enterprise#202): sends the browser back, as the server would. */
async function playProvider(page) {
  const visits = [];
  await page.route("https://login.example.org/**", (route) => {
    const u = new URL(route.request().url());
    visits.push(u.searchParams.get("back"));
    return route.fulfill({ contentType: "text/html", body: `<script>location.replace(${JSON.stringify(base + u.searchParams.get("back"))})</script>` });
  });
  return visits;
}

/** A page signed in "with single sign-on" (enterprise#15): the open build has none, so the test
 *  plays the server's part. Its requests carry the key as a session cookie would, the config says
 *  so, and `/$/sso/logout` and `/$/sso/login` end and start the "session". `anonymous` is what
 *  the config says about reading without credentials: with it, a signed-out page still reads.
 *  `atProvider`: signing out goes by the provider too (enterprise#202), which is played as well. */
async function withSession(t, { anonymous, atProvider }) {
  const { page, requests } = await open(t);
  const state = { session: true };
  const asked = [];
  await page.route(base + "/**", async (route) => {
    const r = route.request();
    const u = new URL(r.url());
    if (u.pathname.startsWith("/$/sso/")) asked.push(r.method() + " " + u.pathname + u.search);
    if (u.pathname === "/$/sso/logout" && r.method() === "POST") {
      state.session = false;
      if (!atProvider) return route.fulfill({ status: 204 });
      return route.fulfill({ json: { signOutAtProvider: PROVIDER + "?back=" + encodeURIComponent(u.searchParams.get("return")) } });
    }
    if (u.pathname === "/$/sso/login") {
      state.session = true;
      return route.fulfill({ status: 302, headers: { Location: u.searchParams.get("return") } });
    }
    const reads = state.session || anonymous;
    const headers = reads ? { ...r.headers(), authorization: "Bearer " + KEY } : r.headers();
    if (u.pathname !== "/~/config.json") return route.continue({ headers });
    const answer = await route.fetch({ headers });
    const config = await answer.json();
    Object.assign(config, {
      signIn: [{ name: "Example Rail", login: "/$/sso/login?issuer=0" }],
      signOut: "/$/sso/logout",
      session: state.session,
      anonymous,
    });
    return route.fulfill({ response: answer, json: config });
  });
  return { page, requests, asked, state };
}

test("without anonymous reading, Sign out of a single sign-on session shows a signed-out page that stays (enterprise#200)", async (t) => {
  const { page, asked } = await withSession(t, { anonymous: false });
  const out = "POST /$/sso/logout?return=" + encodeURIComponent("/~/?signed-out&return=%2F~%2Fds%2Fsearch");
  await page.goto(base + "/~/ds/search");
  await page.locator("#tools-sign-in", { hasText: "Sign out" }).waitFor();
  await page.locator("#tools-sign-in").click();
  // Not loaded again (that would sign in again at once): the signed-out page, with no data.
  await page.getByRole("heading", { name: "You are signed out" }).waitFor();
  assert.equal(new URL(page.url()).pathname, "/~/");
  assert.ok(await page.locator("#signed-out-elsewhere").isVisible(), "the provider may still know the browser");
  assert.equal(await page.title(), "Signed out · TripleTrail");
  await page.waitForTimeout(1500);
  assert.deepEqual(asked, [out], "nothing but the sign-out went to the sign-in");
  assert.ok(await page.getByRole("heading", { name: "You are signed out" }).isVisible());
  assert.equal(await page.locator("#tools-ds option").count(), 0, "no dataset is listed");
  assert.equal(await page.locator("#tools-sign-in").textContent(), "Sign in");
  // Loading it again stays signed out too.
  await page.reload();
  await page.getByRole("heading", { name: "You are signed out" }).waitFor();
  await page.waitForTimeout(1000);
  assert.deepEqual(asked, [out]);
  // Signing in again leads back to the page signed out from.
  const again = page.getByRole("link", { name: "Sign in with Example Rail" });
  assert.match(await again.getAttribute("href"), /^\/\$\/sso\/login\?issuer=0&return=%2F~%2Fds%2Fsearch$/);
  await again.click();
  await page.waitForURL(base + "/~/ds/search");
  await page.locator("#tools-sign-in", { hasText: "Sign out" }).waitFor();
});

test("a request still under way when the session ends doesn't sign in again (#1905)", async (t) => {
  for (const atProvider of [false, true]) {
    const { page, asked } = await withSession(t, { anonymous: false, atProvider });
    const visits = await playProvider(page);
    let ended;
    const signedOut = new Promise((r) => { ended = r; });
    let refused;
    const answered = new Promise((r) => { refused = r; });
    // The page's list of classes is answered after the sign-out, before the page has heard of it.
    await page.route(base + "/ds/search/classes**", async (route) => {
      await signedOut;
      await route.fulfill({ status: 401, body: "Sign in" });
      refused();
    });
    await page.route(base + "/$/sso/logout**", async (route) => {
      ended();
      await answered;
      await new Promise((r) => setTimeout(r, 300));
      await route.fallback();
    });
    await page.goto(base + "/~/ds/search");
    await page.locator("#tools-sign-in", { hasText: "Sign out" }).click();
    await page.getByRole("heading", { name: "You are signed out" }).waitFor();
    assert.equal(asked.length, 1, asked.join(", "));
    assert.equal(visits.length, atProvider ? 1 : 0);
  }
});

test("Sign out goes by the provider when the server says so, and comes back (enterprise#202)", async (t) => {
  for (const anonymous of [false, true]) {
    const { page, asked } = await withSession(t, { anonymous, atProvider: true });
    const visits = await playProvider(page);
    await page.goto(base + "/~/ds/search");
    const back = anonymous ? "/~/ds/search" : "/~/?signed-out&return=%2F~%2Fds%2Fsearch";
    // Back from the provider, not still on the page signed out from: with anonymous reading that
    // one has the same address (#1905).
    await page.locator("#tools-sign-in", { hasText: "Sign out" }).waitFor();
    const returned = page.waitForEvent("framenavigated", (f) => f === page.mainFrame() && f.url() === base + back);
    await page.locator("#tools-sign-in", { hasText: "Sign out" }).click();
    await returned;
    await page.locator("#tools-sign-in", { hasText: "Sign in" }).waitFor();
    assert.equal(page.url(), base + back);
    // The button says "Sign in" from the page's start; the heading comes with the server's answer.
    const heading = page.getByRole("heading", { name: "You are signed out" });
    if (!anonymous) await heading.waitFor();
    assert.equal(await heading.isVisible(), !anonymous);
    assert.deepEqual(visits, [back]);
    // Nothing left to do at the provider, so the page does not ask for it.
    if (!anonymous) assert.equal(await page.locator("#signed-out-elsewhere").isVisible(), false);
    assert.deepEqual(asked, ["POST /$/sso/logout?return=" + encodeURIComponent(back)]);
    // For that one visit: a later session in this tab may end in another way.
    if (!anonymous) {
      await page.reload();
      await page.locator("#signed-out-elsewhere").waitFor();
    }
  }
});

test("the signed-out page signs in with a key too, and goes back only to this server's pages (enterprise#200)", async (t) => {
  const { page } = await open(t);
  await page.goto(base + "/~/?signed-out&return=" + encodeURIComponent("/\t/elsewhere.example/x"));
  await page.getByRole("heading", { name: "You are signed out" }).waitFor();
  // No browser sign-in on this server: a key is the way in, and the dialog does not open by itself.
  assert.equal(await dialog(page).count(), 0);
  await page.locator("#signed-out-actions").getByRole("button", { name: "Sign in" }).click();
  await dialog(page).getByLabel("API key").fill(KEY);
  await dialog(page).getByRole("button", { name: "Sign in" }).click();
  // A return that is not a path of this server leads to the app's start.
  await page.waitForURL(base + "/~/");
  await page.locator("#tools-sign-in", { hasText: "Sign out" }).waitFor();
  await page.locator("#start-ds option[value=ds]").waitFor({ state: "attached" });
});

test("with anonymous reading, Sign out of a single sign-on session loads the page again (enterprise#200)", async (t) => {
  const { page, asked } = await withSession(t, { anonymous: true });
  const out = "POST /$/sso/logout?return=%2F~%2Fds%2Fsearch";
  await page.goto(base + "/~/ds/search");
  await page.locator("#tools-sign-in", { hasText: "Sign out" }).waitFor();
  await Promise.all([page.waitForEvent("load"), page.locator("#tools-sign-in").click()]);
  await page.locator("#tools-sign-in", { hasText: "Sign in" }).waitFor();
  assert.equal(page.url(), base + "/~/ds/search");
  assert.equal(await page.getByRole("heading", { name: "You are signed out" }).isVisible(), false);
  assert.deepEqual(asked, [out]);
});
