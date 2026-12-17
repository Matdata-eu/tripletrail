// The Shapes page's Constraints block and property groups (#1137): constraints are added from a
// menu that the editor shapes fill, changed, removed and saved; the datatype is a pick list with a
// line on each type; an invalid value shows the server's 400 next to its field; groups are made,
// named and ordered; all of it by keyboard, and still there after a reload.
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
  const dir = mkdtempSync(join(tmpdir(), "ui-shapes-constraints-"));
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

async function open(base, path) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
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
const SECTION = "urn:tripletrail:shape:" + encodeURIComponent(EX + "Section");
const STATION = "urn:tripletrail:shape:" + encodeURIComponent(EX + "Station");

async function outline(base) {
  return (await fetch(base + "/$/datasets/ds/shapes/outline")).json();
}
const shapeOf = (o, iri) => o.shapes.find((s) => s.iri === iri);
const propOf = (o, iri, path) => shapeOf(o, iri).properties.find((p) => p.path === path);
const focused = (page) => page.evaluate(() => document.activeElement && document.activeElement.id);

test("constraints are added, changed and removed, and groups made and ordered, by keyboard", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(STATION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  // The node shape's form: no node constraints yet, so one line and the menu.
  await page.getByRole("button", { name: "All settings…" }).click();
  const nodeBlock = page.locator("fieldset.shapes-constraints").first();
  await nodeBlock.getByText("No severity, message or closed set").waitFor();
  const nodeMenu = page.getByLabel("Add a constraint to Station");
  const offered = await nodeMenu.locator("option").allTextContents();
  assert.deepEqual(offered, ["+ Constraint", "Severity", "Message", "Closed", "Ignored properties"]);
  // By keyboard: the menu, then the field it adds has the focus.
  await nodeMenu.focus();
  await nodeMenu.selectOption("severity");
  assert.equal(await focused(page), "shapes-c-n-severity");
  await page.locator("#shapes-c-n-severity").selectOption("Warning");
  await nodeMenu.selectOption("closed");
  assert.equal(await page.locator("#shapes-c-n-closed").isChecked(), true);

  // A property's form: its constraints, the menu, the datatype pick list.
  await page.getByRole("button", { name: "code", exact: true }).click();
  const code = EX + "code";
  const block = page.locator("fieldset.shapes-constraints", { hasText: "Constraints of code" });
  await block.waitFor();
  const id = (name) => "#shapes-c-p-" + code.replace(/[^A-Za-z0-9]+/g, "_") + "-" + name;
  assert.equal(await page.locator(id("minCount")).inputValue(), "1");
  const datatypes = await page.locator(id("datatype") + " option").allTextContents();
  assert.ok(datatypes.some((d) => /^Geometry as WKT \(geo:wktLiteral\): .+/.test(d)), datatypes.join("|"));
  assert.ok(datatypes.some((d) => /^Text \(xsd:string\): .+/.test(d)));
  await page.locator(id("datatype")).selectOption("+");
  await page.locator(id("datatype") + "-other").fill("http://www.w3.org/2001/XMLSchema#token");
  await page.locator(id("datatype") + "-other").press("Tab");
  // minLength from the menu, then a pattern that is no regular expression.
  const menu = page.getByLabel("Add a constraint to code");
  await menu.selectOption("minLength");
  assert.equal(await focused(page), id("minLength").slice(1));
  await page.keyboard.type("3");
  await page.keyboard.press("Tab");
  await menu.selectOption("pattern");
  await page.locator(id("pattern")).fill("([A-Z");
  await page.locator(id("pattern")).press("Tab");
  // maxCount is the data's (customising copies no profile, #1196): nothing to remove.
  assert.equal(await page.locator(id("maxCount") + "-profiled").count(), 1);
  assert.equal(await page.getByRole("button", { name: "Remove At most" }).count(), 0);
  await page.locator("#shapes-save").click();
  // The 400 next to the pattern, which has the focus; nothing saved.
  const error = page.locator(id("pattern") + "-error");
  await error.waitFor();
  assert.match(await error.textContent(), /pattern/);
  assert.equal(await page.locator(id("pattern")).getAttribute("aria-invalid"), "true");
  assert.equal(await focused(page), id("pattern").slice(1));
  assert.equal((await outline(base)).version, 1);
  await page.locator(id("pattern")).fill("^[A-Z]{3}$");
  await page.locator(id("pattern")).press("Tab");
  assert.equal(await error.count(), 0);

  // Groups: two new ones, the second moved up, and code put in it.
  await page.locator("#shapes-g-new").fill("Identity");
  await page.locator("#shapes-g-new").press("Enter");
  await page.locator("#shapes-g-new").fill("Codes");
  await page.locator("#shapes-g-new").press("Enter");
  const codes = EX + "Group-Codes";
  await page.getByRole("button", { name: "Move Codes up" }).click();
  await page.getByRole("button", { name: "Move Codes up" }).click();
  await page.getByRole("button", { name: "Move Codes up" }).click();
  assert.equal(await page.getByRole("button", { name: "Move Codes up" }).isDisabled(), true);
  await page.getByLabel("group of code").first().selectOption(codes);
  await page.getByLabel("Name of the group Attributes").fill("Details");
  await page.getByLabel("Name of the group Attributes").press("Tab");
  await page.locator(id("minLength")).focus();
  await page.locator(id("minLength")).fill("2");
  await page.locator(id("minLength")).press("Tab");
  await page.locator("#shapes-save").click();
  await page.getByText(/Saved as version 2/).waitFor();
  // The focus is back on the field edited last.
  assert.equal(await focused(page), id("minLength").slice(1));

  // What was saved, and what a reload shows.
  const o = await outline(base);
  assert.equal(o.version, 2);
  const node = shapeOf(o, STATION).constraints;
  assert.equal(node.severity, "Warning");
  assert.equal(node.closed, true);
  const c = propOf(o, STATION, code);
  assert.equal(c.constraints.minLength, 2);
  assert.equal(c.constraints.pattern, "^[A-Z]{3}$");
  assert.equal(c.constraints.datatype, "http://www.w3.org/2001/XMLSchema#token");
  assert.equal(c.constraints.maxCount, 1);
  assert.ok(c.profiled.includes("maxCount"), JSON.stringify(c));
  assert.equal(c.group, codes);
  assert.deepEqual(o.groups.map((g) => g.label), ["Codes", "Details", "Links", "Identity"]);
  await page.reload();
  await page.getByRole("button", { name: "code", exact: true }).click();
  await block.waitFor();
  assert.equal(await page.locator(id("pattern")).inputValue(), "^[A-Z]{3}$");
  assert.equal(await page.locator(id("maxCount") + "-profiled").count(), 1);
  assert.equal(await page.locator(id("datatype") + "-other").inputValue(), "http://www.w3.org/2001/XMLSchema#token");
  const names = await page.locator(".shapes-groups li input[type=text]").evaluateAll((l) => l.map((i) => i.value));
  assert.deepEqual(names, ["Codes", "Details", "Links", "Identity"]);
  // "Export Turtle", on Changes (#1228), shows the files a save writes.
  await page.locator(id("minCount")).fill("0");
  await page.locator(id("minCount")).press("Tab");
  await page.locator("#shapes-mode-changes").click();
  await page.getByRole("button", { name: "Export Turtle" }).click();
  await page.locator("#shapes-out pre").first().waitFor();
  assert.match(await page.locator("#shapes-out pre").first().textContent(), /minCount 0/);
});

test("a constraint the page cannot show reads as set in the Turtle, not as none", async (t) => {
  const base = await serve();
  assert.equal((await fetch(base + "/$/datasets/ds/shapes/customise", { method: "POST" })).status, 200);
  const shape = `@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix ex: <${EX}> .
ex:OperatorShape a sh:NodeShape ; sh:targetClass ex:Operator ;
  sh:property [ sh:path ex:name ; sh:or ( [ sh:datatype xsd:string ] [ sh:datatype rdf:langString ] ) ] .
`;
  const put = await fetch(base + "/$/datasets/ds/shapes/files/operator.ttl",
    { method: "PUT", headers: { "Content-Type": "text/turtle" }, body: shape });
  assert.ok(put.ok, `the shape file: ${put.status}`);
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(EX + "OperatorShape") + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  await page.getByRole("button", { name: "name", exact: true }).click();
  const block = page.locator("fieldset.shapes-constraints", { hasText: "Constraints of name" });
  await block.waitFor();
  assert.equal(await block.getByText("No constraints").count(), 0);
  const row = block.locator('[data-constraint="or"]');
  assert.match(await row.textContent(), /Set, with a value this page cannot show.*operator\.ttl/);
  assert.equal(await row.locator("input, textarea, select, button").count(), 0);
  const offered = await page.getByLabel("Add a constraint to name").locator("option").allTextContents();
  assert.ok(!offered.includes("Conforms to one or more of"), offered.join("|"));
});

test("a generated property's value list and counts are marked as not checked, and a change leaves them out (#1186)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(SECTION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const speed = EX + "maxSpeed";
  await page.getByTitle("All settings of " + speed).click();
  const block = page.locator("fieldset.shapes-constraints", { hasText: "Constraints of maxSpeed" });
  await block.waitFor();
  const marked = await block.locator(".shapes-constraint[data-profiled]").evaluateAll((ns) => ns.map((n) => n.dataset.constraint));
  assert.deepEqual(marked.sort(), ["in", "maxCount", "minCount"]);
  assert.match(await block.locator(".shapes-profiled").first().textContent(), /Found in the data/);
  await page.getByLabel("Add a constraint to maxSpeed").selectOption("minInclusive");
  await page.locator("#shapes-c-p-" + speed.replace(/[^A-Za-z0-9]+/g, "_") + "-minInclusive").fill("100");
  await page.locator("#shapes-c-p-" + speed.replace(/[^A-Za-z0-9]+/g, "_") + "-minInclusive").press("Tab");
  await page.locator("#shapes-save").click();
  await page.getByText(/Saved as version/).waitFor();
  const o = await outline(base);
  const row = propOf(o, SECTION, speed);
  assert.equal(row.constraints.minInclusive, 100);
  // The readers keep the profile (one value, the choice list); the own file does not say it.
  assert.deepEqual([...row.profiled].sort(), ["in", "maxCount", "minCount"], JSON.stringify(row));
  const file = shapeOf(o, SECTION).file;
  const text = await (await fetch(base + "/$/datasets/ds/shapes/files/" + encodeURIComponent(file))).text();
  assert.match(text, /minInclusive/);
  for (const c of ["sh:in", "minCount", "maxCount"]) assert.ok(!text.includes(c), c + " in " + text);
  await page.locator(".shapes-constraint[data-constraint=in][data-profiled]").waitFor();
});

test("a range bound that is no value of the property's datatype is shown by its box and kept out of the draft (#1304)", async (t) => {
  const base = await serve();
  const { context, page, errors } = await open(base, "/$/ui/shapes/ds?shape=" + encodeURIComponent(SECTION) + "&tab=properties");
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  const speed = EX + "maxSpeed";
  const box = "#shapes-c-p-" + speed.replace(/[^A-Za-z0-9]+/g, "_") + "-maxInclusive";
  await page.getByTitle("All settings of " + speed).click();
  await page.locator("fieldset.shapes-constraints", { hasText: "Constraints of maxSpeed" }).waitFor();
  await page.getByLabel("Add a constraint to maxSpeed").selectOption("maxInclusive");
  await page.locator(box).fill("12x");
  await page.locator(box).press("Enter");
  const error = page.locator(box + "-error");
  await error.waitFor();
  assert.match(await error.textContent(), /^maxInclusive is a value of the property's datatype \(xsd:integer\), not/);
  assert.equal(await page.locator(box).getAttribute("aria-invalid"), "true");
  assert.equal(await page.locator(box).inputValue(), "12x");
  assert.equal(await focused(page), box.slice(1));
  // Nothing in the draft: Save stays off.
  assert.equal(await page.locator("#shapes-save").isDisabled(), true);
  // A good value takes the message away and goes in the draft.
  await page.locator(box).fill("200");
  await page.locator(box).press("Tab");
  await page.locator("#shapes-save:not([disabled])").waitFor();
  assert.equal(await error.count(), 0);
  await page.locator("#shapes-save").click();
  await page.getByText(/Saved as version/).waitFor();
  assert.equal(propOf(await outline(base), SECTION, speed).constraints.maxInclusive, 200);
});
