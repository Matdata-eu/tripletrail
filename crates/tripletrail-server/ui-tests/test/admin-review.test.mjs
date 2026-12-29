// What an administrator checks on a server with `--auth-config`, in Chromium: the Access page
// has the password users and each dataset's admins (#1812), the Server page doesn't call the
// server open (#1811), a monitor key sees every dataset's figures (#1808), and the Search page
// sends the key with each request (#1821). `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const here = dirname(fileURLToPath(import.meta.url));
const workspace = join(here, "..", "..", "..", "..");
const bin =
  process.env.TRIPLETRAIL_BIN ??
  join(resolve(workspace, process.env.CARGO_TARGET_DIR ?? "target"), "debug", "tripletrail");
const network = join(workspace, "docs", "guide", "data", "network.ttl");

const dir = mkdtempSync(join(tmpdir(), "tt-admin-review-"));
let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  writeFileSync(join(dir, "team.ttl"), `@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
<https://example.org/policies/Team> a sg:Policy ; sg:group "track-team" ; sg:readAllGraphs true ; sg:writeAllGraphs true .
`);
  writeFileSync(join(dir, "part.ttl"), `@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
<https://example.org/policies/Part> a sg:Policy ; sg:agent sg:Anyone ; sg:readGraph <urn:x-arq:DefaultGraph> .
`);
  const key = (text, agent, group) => ({ sha256: createHash("sha256").update(text).digest("hex"), agent: "https://example.org/people/" + agent, groups: [group] });
  writeFileSync(join(dir, "auth.json"), JSON.stringify({
    auth: { anonymous: true,
      apiKeys: [key("admin-secret", "admin", "tripletrail:admin"), key("monitor-secret", "prometheus", "tripletrail:monitor")],
      users: [{ name: "greta", groups: ["track-team"], expires: "2099-12-31",
        password: "$pbkdf2-sha256$1000$bWF0Z3JhcGgtdGVzdC0wMQ$M07duW59Qqi6AOSwVVdusumZxtaFzyCjlgYz1r8x5ps" }] },
    datasets: { ds: { policies: ["team.ttl"] }, part: { policies: ["part.ttl"] }, "net*": { policies: ["team.ttl"], admins: ["net-builders", "https://example.org/people/nora"] } },
  }));
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--auth-config", join(dir, "auth.json")], { stdio: ["ignore", "pipe", "pipe"] });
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
  for (let i = 0; i < 200; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  // Of this one, anyone reads the default graph alone, so it is listed without its counts.
  const admin = { Authorization: "Bearer admin-secret" };
  let r = await fetch(`${base}/$/datasets?name=part&dbType=mem`, { method: "POST", headers: admin });
  assert.ok(r.ok, `creating part: ${r.status}`);
  r = await fetch(base + "/part/data?default", { method: "POST", headers: { ...admin, "Content-Type": "text/turtle" }, body: readFileSync(network) });
  assert.ok(r.ok, `loading part: ${r.status}`);
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

/** A page signed in with `token`, and the addresses of its requests that were refused. */
async function open(t, token) {
  const context = await browser.newContext({ viewport: { width: 1300, height: 1000 } });
  await context.addInitScript((token) => {
    localStorage.setItem("tripletrail-tour", "9999");
    localStorage.setItem("tripletrail-admin-token", token);
  }, token);
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  const refused = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("response", (r) => { if (r.status() === 401 || r.status() === 403) refused.push(r.url()); });
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return { page, refused };
}
const table = (page, caption) => page.locator("#page-access table").filter({ has: page.locator("caption", { hasText: caption }) });

test("the Access page shows the password users and the admins of each dataset (#1812)", async (t) => {
  const { page } = await open(t, "admin-secret");
  await page.goto(base + "/$/ui/access");
  const greta = table(page, "Users").getByRole("row").filter({ hasText: "greta" });
  await greta.waitFor();
  assert.match(await greta.textContent(), /track-team.*2099-12-31/);
  assert.doesNotMatch(await page.locator("#page-access").textContent(), /pbkdf2/);
  assert.deepEqual(await table(page, "Groups").getByRole("row").filter({ hasText: "track-team" }).locator("td").allTextContents(),
    ["0", "1", "https://example.org/policies/Team"]);
  const pattern = table(page, "Datasets").getByRole("row").filter({ hasText: "net*" });
  assert.equal(await pattern.locator("td").nth(1).textContent(), "net-builders, nora");
  assert.match(await pattern.textContent(), /reads and writes all/);
  // When a key was last used, as other pages show a time.
  const used = table(page, "API keys").getByRole("row").filter({ hasText: "people/admin" }).locator("time");
  const iso = await used.getAttribute("datetime");
  assert.equal(await used.textContent(), await page.evaluate((t) => new Date(t).toLocaleString(), iso));
  await pattern.getByRole("link", { name: "Edit access" }).click();
  assert.match(await page.locator("#access-admins").textContent(), /^Admins: net-builders, nora\. They may create/);
});

test("the Server page says who may change datasets (#1811)", async (t) => {
  const { page } = await open(t, "admin-secret");
  await page.goto(base + "/$/ui/server");
  const row = page.locator("#server-kv dt", { hasText: "Changing datasets" }).locator("xpath=following-sibling::dd[1]");
  await row.waitFor();
  assert.match(await row.textContent(), /^needs the group tripletrail:admin/);
  assert.doesNotMatch(await page.locator("#server-kv").textContent(), /anyone/);
});

test("a monitor key sees the figures of a dataset it may not read (#1808)", async (t) => {
  const { page } = await open(t, "monitor-secret");
  await page.goto(base + "/$/ui/datasets");
  const row = page.locator("#datasets-table tbody tr").filter({ hasText: "part" });
  await row.waitFor();
  assert.match(await row.textContent(), /158/);
});

test("on a dataset closed to anonymous callers the Search page is answered in full (#1821)", async (t) => {
  const { page, refused } = await open(t, "admin-secret");
  const m = { class: "Section", where: [{ key: "maxSpeed", op: "is", value: "160" }], view: "map" };
  await page.goto(base + "/$/ui/search/ds?m=" + encodeURIComponent(JSON.stringify(m)));
  await page.locator(".sb-map[data-drawn]").waitFor();
  const rows = await page.locator(".sb-maplist li").count();
  assert.ok(rows > 0);
  assert.equal(await page.locator(".sb-map").getAttribute("data-drawn"), String(rows));
  await page.waitForFunction(() => /maxSpeed/.test(document.querySelector("#sb-map-page").getAttribute("href")));
  assert.deepEqual(refused, []);
});

test("on a phone, the Access page's tables scroll by themselves, by touch and by keyboard (#2621)", async (t) => {
  const { page } = await open(t, "admin-secret");
  const wider = () => page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
  for (const width of [360, 390]) {
    await page.setViewportSize({ width, height: 844 });
    await page.goto(base + "/$/ui/access");
    await table(page, "Groups").waitFor();
    assert.equal(await wider(), 0, `at ${width} px`);
    for (const [name, role, button] of [["API keys", "button", /^Revoke/], ["Datasets", "link", "Edit access"]]) {
      const frame = page.getByRole("region", { name, exact: true });
      const last = frame.getByRole(role, { name: button }).last();
      const inside = () => last.evaluate((b) => { const r = b.getBoundingClientRect(); return r.left >= 0 && r.right <= innerWidth; });
      assert.equal(await inside(), false, `${name} fits ${width} px: this test needs a wider table`);
      await frame.focus();
      await page.keyboard.press("ArrowRight");
      await page.waitForFunction((n) => document.querySelector(`#page-access [aria-label="${n}"]`).scrollLeft > 0, name);
      await frame.evaluate((f) => { f.scrollLeft = f.scrollWidth; });
      assert.equal(await inside(), true, `${name}: the row's button at ${width} px`);
      assert.equal(await wider(), 0, `at ${width} px`);
    }
  }
});
