// Modelling in the Shapes page's Diagram (#1229): a node shape and properties added by dragging
// from the palette, two shapes linked by dragging from a box's dot, the same by the keys, renamed,
// a property edited in the inspector, deleted, undone, reviewed on Changes and saved.
// `TRIPLETRAIL_BIN` names the `tripletrail` binary (`target/debug/tripletrail` by default).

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

/** A server on the guide's network in a store of its own; its base URL. */
async function serve() {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-model-"));
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--location", join(dir, "store"), "--load", network],
    { stdio: ["ignore", "pipe", "pipe"] });
  // Wait for the server to exit before removing its store, which it may still be writing.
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
  return base;
}

async function open(base, path, width) {
  const context = await browser.newContext({ viewport: { width, height: 800 } });
  await context.addInitScript(() => localStorage.setItem("tripletrail-tour", "9999"));
  await context.route("**/*", (route) =>
    route.request().url().startsWith(base) ? route.continue() : route.abort());
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + path);
  return { context, page, errors };
}
const EX = "https://example.org/rail#";

/** Drags from the centre of one element to a point on another, with the mouse. */
async function dragLine(page, from, to) {
  const a = await from.boundingBox(), b = await to.boundingBox();
  await page.mouse.move(a.x + a.width / 2, a.y + a.height / 2);
  await page.mouse.down();
  await page.mouse.move(b.x + b.width / 2, b.y + 20, { steps: 8 });
  await page.mouse.up();
}

test("modelling in the Diagram: add, link, rename, edit, delete, undo, review and save (#1229)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?mode=diagram", 1440);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const boxes = page.locator(".sdg-box");
  await boxes.first().waitFor();
  assert.equal(await boxes.count(), 2);

  // A node shape dragged from the palette onto the diagram.
  await page.locator("#shapes-dgm-add-shape").dragTo(page.locator(".shapes-dgm-wrap"), { targetPosition: { x: 60, y: 60 } });
  const form = page.getByRole("form", { name: "Add a node shape" });
  await form.getByLabel("Class it describes").fill(EX + "Signal");
  assert.equal(await form.getByLabel(/^Node shape IRI/).inputValue(), EX + "SignalShape");
  await form.getByLabel("Name").fill("Signal");
  await form.getByRole("button", { name: "Add" }).click();
  const signal = page.getByRole("button", { name: /^Signal, own/ });
  await signal.waitFor();
  assert.equal(await boxes.count(), 3);
  assert.equal(await page.locator("#shapes-changes-count").textContent(), "1");
  assert.match(await page.locator("#shapes-dgm-note").textContent(), /Signal added to the draft/);

  // A property dragged onto the box: the inspector opens on it.
  await page.locator("#shapes-dgm-add-prop").dragTo(signal);
  const pform = page.getByRole("form", { name: "Add a property to Signal" });
  await pform.getByLabel("Property (its IRI)").fill(EX + "aspect");
  await pform.getByLabel("Values").selectOption({ label: "Text" });
  await pform.getByRole("button", { name: "Add" }).click();
  assert.match(await signal.textContent(), /aspect : string \[0\.\.\*\]/);
  await page.locator(".shapes-dgm-picked .shapes-inspector").waitFor();

  // Linked to Section by dragging from the box's dot.
  const section = page.getByRole("button", { name: /^Section, generated/ });
  await dragLine(page, signal.locator(".sdg-port"), section);
  const lform = page.getByRole("form", { name: "Link Signal to Section" });
  await lform.getByLabel("Property (its IRI)").fill(EX + "on");
  await lform.getByRole("button", { name: "Link" }).click();
  await page.getByRole("img", { name: "Signal to Section, on, 0..*" }).waitFor();
  // Edited in the inspector beside the diagram, as on the Properties tab: at most one.
  await page.locator(".shapes-dgm-picked").getByLabel("Add a constraint to on").selectOption("maxCount");
  await page.keyboard.type("1");
  await page.keyboard.press("Tab");
  await page.getByRole("img", { name: "Signal to Section, on, 0..1" }).waitFor();

  // The same with the keys: Station picked with Enter, then Add a property.
  const station = page.getByRole("button", { name: /^Station, generated/ });
  await station.focus();
  await page.keyboard.press("Enter");
  await page.locator("#shapes-dgm-prop").click();
  const kform = page.getByRole("form", { name: "Add a property to Station" });
  await kform.getByLabel("Property (its IRI)").fill(EX + "platforms");
  await kform.getByLabel("Values").selectOption({ label: "Whole number" });
  await kform.getByLabel("Property (its IRI)").press("Enter");
  assert.match(await station.textContent(), /platforms : integer \[0\.\.\*\]/);

  // Renamed from the side panel.
  await signal.click();
  await page.locator("#shapes-dgm-name").fill("Signal head");
  await page.locator("#shapes-dgm-name").press("Enter");
  await page.getByRole("button", { name: /^Signal head, own/ }).waitFor();

  // Deleted, then undone.
  await page.locator("#shapes-dgm-delete").click();
  assert.equal(await boxes.count(), 2);
  assert.match(await page.locator("#shapes-dgm-note").textContent(), /Signal head deleted in the draft/);
  await page.locator("#shapes-undo").click();
  assert.equal(await boxes.count(), 3);
  // A generated shape can't be deleted here.
  await section.click();
  assert.equal(await page.locator("#shapes-dgm-delete").isDisabled(), true);

  // Changes lists each, then Save makes them the own set's.
  await page.locator("#shapes-mode-changes").click();
  const rows = page.locator(".shapes-changes-table tbody tr");
  const text = (await rows.allTextContents()).join("\n");
  assert.match(text, /Added\s*Signal head\s*Node shape/);
  assert.match(text, /Added\s*Signal head › aspect\s*Property shape/);
  assert.match(text, /Added\s*Signal head › on\s*Property shape/);
  assert.match(text, /Added\s*Signal head › on\s*At most/);
  assert.match(text, /Added\s*Station › platforms\s*Property shape/);
  await page.locator("#shapes-save").click();
  await page.locator(".toast", { hasText: /Saved as version 1/ }).waitFor();
  // The link says the class of its values, so that text does not conform (#2207).
  const own = await (await fetch(base + "/$/datasets/ds/shapes?reader=rest-api")).text();
  assert.match(own, new RegExp("sh:class <" + EX + "Section>"));
  const mermaid = await (await fetch(base + "/$/datasets/ds/shapes/diagram?format=mermaid")).text();
  assert.match(mermaid, /class Signal_head \{\n    \+string aspect \[0\.\.\*\]\n  \}/);
  assert.match(mermaid, /Signal_head --> "0\.\.1" Section : on/);
  assert.match(mermaid, /\+integer platforms \[0\.\.\*\]/);

  // Saved, it is the own set's, and can be deleted: a property, then the shape.
  await page.locator("#shapes-mode-diagram").click();
  const saved = page.getByRole("button", { name: /^Signal head, own/ });
  await saved.click();
  await page.getByRole("button", { name: "Delete the property aspect" }).click();
  assert.doesNotMatch(await saved.textContent(), /aspect/);
  await page.locator("#shapes-dgm-delete").click();
  await page.locator("#shapes-save").click();
  await page.locator(".toast", { hasText: /Saved as version 2/ }).waitFor();
  const after = await (await fetch(base + "/$/datasets/ds/shapes/diagram?format=mermaid")).text();
  assert.doesNotMatch(after, /Signal/);
  assert.match(after, /\+integer platforms/);
});

test("superclasses that arrive late take no drag and no typed form away (#2177)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/", 1440);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  let release;
  await page.route("**/shapes/diagram", async (route) => {
    await new Promise((r) => { release = r; });
    const body = await (await route.fetch()).json();
    // Section as a kind of Station, so that the drawing shows that the answer came.
    const [section, station] = ["Section", "Station"].map((c) => body.shapes.find((s) => s.classes.includes(EX + c)));
    section.parents = [station.iri];
    await route.fulfill({ json: body });
  });
  const boxes = page.locator(".sdg-box");
  const arrow = page.locator('.shapes-dgm-wrap [marker-end="url(#sdg-up)"]');
  const show = async () => {
    release = null;
    await page.goto(base + "/$/ui/shapes/ds?mode=diagram");
    await boxes.first().waitFor();
    assert.equal(await arrow.count(), 0);
  };
  const arrive = async () => { release(); await arrow.first().waitFor({ state: "attached" }); };
  const centre = async (locator) => { const b = await locator.boundingBox(); return [b.x + b.width / 2, b.y + b.height / 2]; };

  // During a drag from the palette: the part arrives.
  await show();
  const wrap = await page.locator(".shapes-dgm-wrap").boundingBox();
  await page.mouse.move(...(await centre(page.locator("#shapes-dgm-add-shape"))));
  await page.mouse.down();
  await page.mouse.move(wrap.x + 80, wrap.y + 80, { steps: 4 });
  await arrive();
  await page.mouse.move(wrap.x + 60, wrap.y + 60, { steps: 2 });
  await page.mouse.up();
  await page.getByRole("form", { name: "Add a node shape" }).waitFor();

  // While a form is typed in: its values and the cursor stay.
  await show();
  await page.click("#shapes-dgm-add-shape");
  const cls = page.getByRole("form", { name: "Add a node shape" }).getByLabel("Class it describes");
  await cls.fill(EX + "Sig");
  await arrive();
  await page.keyboard.type("nal");
  assert.equal(await cls.inputValue(), EX + "Signal");

  // With a box picked: the panel names the superclass.
  await show();
  const section = page.getByRole("button", { name: /^Section, generated/ });
  await section.click();
  assert.equal(await page.locator("#shapes-dgm-parents").isVisible(), false);
  await arrive();
  assert.equal(await page.locator("#shapes-dgm-parents").textContent(), "Is a Station");
  await page.click("#shapes-dgm-mermaid");
  assert.match(await page.locator("#shapes-dgm-mermaid-text").textContent(), /Station <\|-- Section/);
  await page.locator("#shapes-dgm-out summary").click({ position: { x: 5, y: 5 } });

  // While a box is dragged: it stays where it is dropped, and the drawing follows after.
  await show();
  // From the other box: the drawing as a whole moves with its leftmost box.
  const station = page.getByRole("button", { name: /^Station, generated/ });
  const apart = async () => { const [a, b] = [await centre(section), await centre(station)]; return [a[0] - b[0], a[1] - b[1]]; };
  const before = await apart();
  const [x, y] = await centre(section);
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 30, y + 40, { steps: 3 });
  const answered = page.waitForResponse("**/shapes/diagram");
  release();
  await (await answered).finished();
  await page.mouse.move(x + 60, y + 90, { steps: 3 });
  // How often the page is drawn from the drop on.
  await page.evaluate(() => {
    window.drawn = 0;
    new MutationObserver((l) => { window.drawn += l.flatMap((m) => [...m.addedNodes]).filter((n) => n.querySelector?.(".sdg-box")).length; })
      .observe(document.body, { childList: true, subtree: true });
  });
  await page.mouse.up();
  await arrow.first().waitFor({ state: "attached" });
  await page.waitForTimeout(100);
  assert.equal(await page.evaluate(() => window.drawn), 1, "drawn once after the drop");
  const now = await apart();
  const moved = [now[0] - before[0], now[1] - before[1]];
  assert.ok(Math.abs(moved[0] - 60) < 3 && Math.abs(moved[1] - 90) < 3, `moved by ${moved}`);
});

test("positions are kept per user, and nothing can be added on the saved version (#1229)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?mode=diagram", 1440);
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const station = page.getByRole("button", { name: /^Station, generated/ });
  await station.waitFor();
  await station.focus();
  await page.keyboard.press("Enter");
  await page.locator(".shapes-dgm-picked").waitFor();
  await page.getByRole("button", { name: /^Station, generated/ }).press("ArrowDown");
  await page.waitForFunction(() => Object.keys(localStorage).some((k) => k.startsWith("tripletrail-shapes-diagram:")));
  const keys = await page.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith("tripletrail-shapes-diagram:")));
  assert.deepEqual(keys, ["tripletrail-shapes-diagram::ds"]);
  // A click on the palette's Property with no box picked says what to do.
  await page.locator(".shapes-dgm-picked").getByRole("button", { name: "Close" }).click();
  await page.locator("#shapes-dgm-add-prop").click();
  assert.match(await page.locator("#shapes-dgm-note").textContent(), /Pick a box first/);
  // With a draft, the saved version shows no palette.
  await page.locator("#shapes-dgm-add-shape").click();
  await page.getByRole("form", { name: "Add a node shape" }).getByLabel("Class it describes").fill("https://example.org/rail#Signal");
  await page.getByRole("form", { name: "Add a node shape" }).getByRole("button", { name: "Add" }).click();
  await page.getByRole("button", { name: "Saved version" }).click();
  assert.equal(await page.locator("#shapes-dgm-add-shape").count(), 0);
  assert.equal(await page.locator(".sdg-box").count(), 2);
});
