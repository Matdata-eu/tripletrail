// Records' "Add a column" (#1487): a column is a property shape of the class's node shape. The
// ⋯ menu's form adds one through the Shapes page's edit, the grid then shows the column, and
// the Shapes page shows the same property on the same node shape. A property the class has is
// refused in the form. `TRIPLETRAIL_BIN` names the `tripletrail` binary
// (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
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

const cleanup = [];
let browser;
after(async () => {
  await browser?.close();
  for (const f of cleanup.reverse()) await f();
});

/** A server on the guide's network in a store of its own; its base URL and folder. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-records-column-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
    { stdio: ["ignore", "pipe", "pipe"] });
  cleanup.push(async () => {
    server.kill();
    await new Promise((r) => (server.exitCode === null && server.signalCode === null ? server.on("exit", r) : r()));
    rmSync(dir, { recursive: true, force: true });
  });
  const base = await new Promise((done, fail) => {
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
  for (let i = 0; i < 200; i++) {
    const r = await fetch(base + "/$/ready").catch(() => null);
    if (r && r.ok && (await r.json()).ready) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  browser ??= await chromium.launch();
  return { base, dir };
}

test("a column added on the Records page is a property on the Shapes page", async (t) => {
  const { base } = await serve();
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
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
  await page.goto(base + "/$/ui/records/ds?class=Station");
  await page.locator("#records-table .tabulator-col").first().waitFor();
  await page.click(".records-more summary");
  await page.click("#records-add-column");
  // The property is made from the name, in the class's namespace.
  await page.fill("#records-column-name", "Platforms");
  assert.equal(await page.inputValue("#records-column-path"), "https://example.org/rail#platforms");
  await page.selectOption("#records-column-values", { label: "Whole number" });
  await page.click("#records-column-add");
  await page.locator(".records-column").waitFor({ state: "detached" });
  await page.locator("#records-table .tabulator-col-title", { hasText: "Platforms" }).waitFor();

  // The same property on the class's node shape, for the Shapes page.
  const classes = await (await fetch(base + "/ds/search/classes")).json();
  const station = classes.classes.find((c) => c.id === "Station");
  const outline = await (await fetch(base + "/$/datasets/ds/shapes/outline")).json();
  const shape = outline.shapes.find((s) => s.iri === station.shape);
  assert.ok(shape.properties.some((p) => p.path === "https://example.org/rail#platforms"), JSON.stringify(shape.properties));
  await page.goto(base + "/$/ui/shapes/ds?shape=" + encodeURIComponent(station.shape) + "&tab=properties");
  await page.getByText("Platforms").first().waitFor();

  // A property the class has already is refused in the form, and nothing is sent.
  await page.goto(base + "/$/ui/records/ds?class=Station");
  await page.locator("#records-table .tabulator-col").first().waitFor();
  await page.click(".records-more summary");
  await page.click("#records-add-column");
  await page.fill("#records-column-name", "Code");
  await page.click("#records-column-add");
  assert.match(await page.textContent("#records-column-error"), /already/);
  assert.ok(await page.locator(".records-column").isVisible(), "the form stays open");
});
