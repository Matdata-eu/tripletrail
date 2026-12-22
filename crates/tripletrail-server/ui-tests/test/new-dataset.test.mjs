// The New dataset dialog (#1480): four tiles by what you want to do (Start empty, Restore a
// backup, Open a directory, Add an alias), then only the fields it needs, a sentence that says
// what will happen and a button that names it. Options the server cannot offer are greyed out with
// the reason. Each tile creates the dataset the API makes for the same parameters.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

import { test, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
// axe-core's rules of WCAG 2.0 and 2.1, levels A and AA (MPL-2.0, test-only, unmodified).
const axe = require("@axe-core/playwright");
const AxeBuilder = axe.AxeBuilder ?? axe.default;
const AXE_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"];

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

/** A server on the guide's network, with `--location` when `onDisk`; its base URL and folder. */
async function serve(onDisk) {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-new-dataset-"));
  const args = ["serve", "--bind", "127.0.0.1:0", "--load", network];
  if (onDisk) args.push("--location", join(dir, "store"));
  const server = spawn(bin, args, { stdio: ["ignore", "pipe", "pipe"] });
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

async function open(t, base) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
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
  await page.goto(base + "/$/ui/datasets");
  await page.locator("#ds-table, .grid").first().waitFor();
  return page;
}

/** Opens the dialog; the dialog's locator once it shows. */
async function newDialog(page) {
  await page.locator("#new-btn").click();
  const dialog = page.getByRole("dialog", { name: "New dataset" });
  await dialog.waitFor();
  return dialog;
}

/** Clicks the tile or card whose radio is named `name`, as a person would. */
const pick = (dialog, name) => dialog.locator("label", { has: dialog.page().getByRole("radio", { name }) }).click();

const dataset = async (base, name) => {
  const r = await fetch(`${base}/$/datasets/${name}`);
  return r.ok ? r.json() : null;
};

test("four tiles, each with only its fields, the sentence and the button that say what happens (#1480)", async (t) => {
  const { base, dir } = await serve(true);
  const page = await open(t, base);
  const dialog = await newDialog(page);
  const tiles = dialog.getByRole("radiogroup", { name: "What do you want to do?" }).getByRole("radio");
  assert.equal(await tiles.count(), 4);
  // Start empty first, focused; on disk, as the server has --location.
  const empty = dialog.getByRole("radio", { name: /Start empty/ });
  assert.equal(await empty.isChecked(), true);
  assert.equal(await empty.evaluate((e) => e === document.activeElement), true, "focus on the first tile");
  // No backups yet: Restore is greyed out with the reason and a link to Tasks & backups.
  const restore = dialog.getByRole("radio", { name: /Restore a backup/ });
  assert.equal(await restore.isDisabled(), true);
  assert.match(await dialog.locator("#new-why-restore").innerText(), /No backups yet/);
  assert.equal(await dialog.getByRole("link", { name: "Tasks & backups" }).isVisible(), true);
  assert.equal(await dialog.getByRole("radio", { name: /On disk/ }).isChecked(), true);
  const button = dialog.locator("#new-submit");
  const summary = dialog.locator("#new-summary");
  assert.equal(await button.innerText(), "Create dataset");
  assert.equal(await dialog.getByLabel("Backup", { exact: true }).isVisible(), false);
  assert.equal(await dialog.getByLabel("Directory on the server").isVisible(), false);
  assert.equal(await dialog.getByLabel("Points at").isVisible(), false);
  await dialog.getByLabel("Name", { exact: true }).fill("scratch");
  assert.match(await dialog.locator("#new-endpoints").innerText(), /\/scratch\/sparql.*\/scratch\/data/);
  const store = join(dir, "store");
  assert.equal(await summary.innerText(),
    `Creates an empty, read-write dataset scratch, on disk in ${store}/scratch, kept after a restart.`);
  // The axe check on the open dialog.
  const { violations } = await new AxeBuilder({ page }).include("#new-dialog").withTags(AXE_TAGS).analyze();
  assert.deepEqual(violations.map((v) => `${v.id}: ${v.help}`), [], "axe on the dialog");
  await button.click();
  await dialog.waitFor({ state: "hidden" });
  const scratch = await dataset(base, "scratch");
  assert.equal(scratch.location, join(store, "scratch"));
  // In memory, chosen by keyboard: the arrow keys move within the cards.
  await newDialog(page);
  await dialog.getByLabel("Name", { exact: true }).fill("mem1");
  await dialog.getByRole("radio", { name: /On disk/ }).focus();
  await page.keyboard.press("ArrowRight");
  assert.equal(await dialog.getByRole("radio", { name: /In memory/ }).isChecked(), true);
  assert.equal(await summary.innerText(), "Creates an empty, read-write dataset mem1, in memory, gone when the server stops.");
  await page.keyboard.press("Enter");
  await dialog.waitFor({ state: "hidden" });
  assert.equal((await dataset(base, "mem1")).location, null);

  // Add an alias.
  await newDialog(page);
  await pick(dialog, /Add an alias/);
  assert.equal(await button.innerText(), "Add alias");
  assert.equal(await dialog.getByRole("group", { name: "Where is it kept?" }).isVisible(), false);
  await dialog.getByLabel("Name", { exact: true }).fill("live");
  await dialog.getByLabel("Points at").selectOption("ds");
  assert.equal(await summary.innerText(), "Adds live as another name for ds. Queries to /live/sparql go to ds.");
  await button.click();
  await dialog.waitFor({ state: "hidden" });
  assert.equal((await dataset(base, "live")).target, "ds");

  // Open a directory: a snapshot of ds, read-only.
  const release = join(dir, "release");
  assert.ok((await fetch(`${base}/$/datasets/ds/snapshot?location=${encodeURIComponent(release)}`, { method: "POST" })).ok);
  await newDialog(page);
  await pick(dialog, /Open a directory/);
  assert.equal(await button.innerText(), "Open");
  assert.equal(await dialog.getByRole("radio", { name: /Read-only/ }).isChecked(), true);
  await dialog.getByLabel("Directory on the server").fill(release);
  await dialog.getByLabel("Name", { exact: true }).fill("rel");
  assert.equal(await summary.innerText(), `Serves ${release} as rel, read-only. Nothing is copied.`);
  await button.click();
  await dialog.waitFor({ state: "hidden" });
  const rel = await dataset(base, "rel");
  assert.equal(rel.mode, "read-only");
  assert.equal(rel.location, release);

  // Restore a backup, once there is one: named <dataset>_restored, kept on disk.
  const task = await (await fetch(`${base}/$/backup/ds`, { method: "POST" })).json();
  for (let i = 0; i < 200; i++) {
    const s = await (await fetch(`${base}/$/tasks/${task.taskId}`)).json();
    if (s.finished) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  const { backups } = await (await fetch(`${base}/$/backups-list`)).json();
  assert.equal(backups.length, 1);
  await newDialog(page);
  await pick(dialog, /Restore a backup/);
  assert.equal(await button.innerText(), "Restore");
  assert.equal(await dialog.getByLabel("Name", { exact: true }).inputValue(), "ds_restored");
  assert.ok((await dialog.getByLabel("Backup", { exact: true }).innerText()).includes(backups[0]));
  assert.equal(await summary.innerText(),
    `Creates ds_restored from ${backups[0]}, on disk in ${store}/ds_restored, kept after a restart.`);
  await button.click();
  await dialog.waitFor({ state: "hidden" });
  const restored = await dataset(base, "ds_restored");
  assert.equal(restored.location, join(store, "ds_restored"));
  assert.ok(restored.triples > 0);
  assert.equal(restored.triples, (await dataset(base, "ds")).triples);

  // A server error shows above the buttons and keeps the fields; Esc closes, focus goes back.
  await newDialog(page);
  await dialog.getByLabel("Name", { exact: true }).fill("ds");
  await button.click();
  const error = dialog.locator("#new-error");
  await error.filter({ hasText: /\S/ }).waitFor();
  assert.match(await error.innerText(), /exists/);
  assert.equal(await dialog.isVisible(), true);
  assert.equal(await dialog.getByLabel("Name", { exact: true }).inputValue(), "ds");
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  assert.equal(await page.locator("#new-btn").evaluate((e) => e === document.activeElement), true);
});

test("without --location On disk is greyed out with the reason and In memory is chosen (#1480)", async (t) => {
  const { base } = await serve(false);
  const page = await open(t, base);
  // No request fails and nothing is logged as an error while the dialog opens (#1501).
  const failed = [];
  const logged = [];
  page.on("response", (r) => { if (r.status() >= 400) failed.push(r.status() + " " + r.url()); });
  page.on("console", (m) => { if (m.type() === "error") logged.push(m.text()); });
  const dialog = await newDialog(page);
  const disk = dialog.getByRole("radio", { name: /On disk/ });
  assert.equal(await disk.isDisabled(), true);
  assert.match(await dialog.locator("#new-why-disk").innerText(), /Start the server with --location to keep datasets on disk/);
  assert.equal(await dialog.getByRole("radio", { name: /In memory/ }).isChecked(), true);
  // Restore a backup: no backup directory, so the reason is how to start the server (#1501),
  // not a link to Tasks & backups, which could not make one.
  assert.equal(await dialog.getByRole("radio", { name: /Restore a backup/ }).isDisabled(), true);
  assert.equal(await dialog.locator("#new-why-restore").innerText(), "Start the server with --location or --backup-dir to make backups.");
  assert.equal(await dialog.getByRole("link", { name: "Tasks & backups" }).isVisible(), false);
  // With no name yet, the sentence reads without one.
  assert.equal(await dialog.locator("#new-summary").innerText(), "Creates an empty, read-write dataset, in memory, gone when the server stops.");
  assert.deepEqual(failed, [], "failed requests");
  assert.deepEqual(logged, [], "console errors");
});

test("the link to Tasks & backups closes the dialog and opens that page (#1480)", async (t) => {
  const { base } = await serve(true);
  const page = await open(t, base);
  const dialog = await newDialog(page);
  await dialog.getByRole("link", { name: "Tasks & backups" }).click();
  await dialog.waitFor({ state: "hidden" });
  await page.waitForURL(/\/\$\/ui\/tasks/);
});

test("More options: only classes with shapes, then the empty pages and the Shapes page's switch (#1481)", async (t) => {
  const { base } = await serve(true);
  const page = await open(t, base);
  const dialog = await newDialog(page);
  // Closed by default, on Every class; Add an alias has no such option.
  const more = dialog.locator("#new-more");
  assert.equal(await more.evaluate((d) => d.open), false);
  await more.locator("summary").click();
  const classes = dialog.getByRole("group", { name: "Classes on the map, in Search and in the APIs" });
  assert.equal(await classes.getByRole("radio", { name: /Every class in the data/ }).isChecked(), true);
  await pick(dialog, /Only classes with shapes/);
  await dialog.getByLabel("Name", { exact: true }).fill("curated");
  assert.match(await dialog.locator("#new-summary").innerText(), /Only classes with shapes are shown\.$/);
  await dialog.locator("#new-submit").click();
  await dialog.waitFor({ state: "hidden" });
  assert.equal((await dataset(base, "curated")).generatedShapes, false);
  const turtle = await import("node:fs").then((fs) => fs.readFileSync(network, "utf8"));
  assert.ok((await fetch(`${base}/curated/data`, { method: "POST", headers: { "Content-Type": "text/turtle" }, body: turtle })).ok);

  // Search and Records say why they are empty, with the way to the Shapes page.
  await page.goto(base + "/$/ui/search/curated");
  await page.getByText("This dataset shows only the classes with shapes, and none has one yet.").waitFor();
  await page.goto(base + "/$/ui/records/curated");
  await page.getByText("Only classes with shapes are shown, and none has one yet.").waitFor();
  await page.getByRole("link", { name: "Add shapes or show every class" }).click();

  // The Shapes page: not shown, with the count of classes in the data, and Show them.
  const line = page.locator("#shapes-shown");
  await line.waitFor();
  assert.match(await line.innerText(), /^Classes without a shape: not shown \(\d+ in the data\)/);
  assert.match(await line.innerText(), /describe pages and SPARQL still have every class/);
  await page.getByRole("button", { name: "Show them" }).click();
  await page.getByRole("button", { name: "Show only classes with shapes" }).waitFor();
  assert.match(await line.innerText(), /^Classes without a shape: shown \(\d+\)/);
  assert.equal((await dataset(base, "curated")).generatedShapes, true);
  // Search lists the classes again, without a restart.
  await page.goto(base + "/$/ui/search/curated");
  await page.locator(".sb-searchbox").first().waitFor();

  // A backup of curated restores as it was, or with Every class when that is picked.
  assert.ok((await fetch(`${base}/$/datasets/curated/generated-shapes?generatedShapes=false`, { method: "POST" })).ok);
  const task = await (await fetch(`${base}/$/backup/curated?kind=store`, { method: "POST" })).json();
  for (let i = 0; i < 200; i++) {
    if ((await (await fetch(`${base}/$/tasks/${task.taskId}`)).json()).finished) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  await page.goto(base + "/$/ui/datasets");
  for (const [name, choice, shown] of [["kept", null, false], ["every", /Every class in the data/, true]]) {
    const again = await newDialog(page);
    await pick(again, /Restore a backup/);
    await again.locator("#new-more summary").click();
    assert.equal(await again.getByRole("radio", { name: /As it was/ }).isChecked(), true);
    if (choice) await pick(again, choice);
    await again.getByLabel("Name", { exact: true }).fill(name);
    await again.locator("#new-submit").click();
    await again.waitFor({ state: "hidden" });
    assert.equal((await dataset(base, name)).generatedShapes, shown, name);
  }
});
