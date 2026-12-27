// The row rule builder's "any of" groups (enterprise#119), in Chromium: a saved shape with
// `sh:or`, sparql-guard's NorthStaffOrMyself example, opens in the builder with its group, and
// the builder writes it back as it was. Row rules need TripleTrail Enterprise, whose server says
// so in `/$/license`; this open build only reads and writes the shape, so the test says the
// rules are enforced in that answer, and saves no rule. `TRIPLETRAIL_BIN` names the
// `tripletrail` binary (`target/debug/tripletrail` of the workspace by default).

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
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
const ui = join(workspace, "crates", "tripletrail-server", "ui");
const { examples } = JSON.parse(readFileSync(join(ui, "test", "policy-examples.json"), "utf8"));
const { describe } = require(join(ui, "test", "turtle-graph.js"));
const north = examples.find((e) => e.name === "NorthStaffOrMyself");

const RAIL = "https://example.org/rail#";
const SHAPES = "https://example.org/rail/shapes#";
const dir = mkdtempSync(join(tmpdir(), "tt-row-rules-"));
const policies = join(dir, "policies.ttl");
let server;
let browser;
let base;

before(async () => {
  assert.ok(existsSync(bin), `no tripletrail binary at ${bin}: cargo build -p tripletrail-server`);
  // A policy, the example's shape, which no rule uses yet, and a shape with a transitive path
  // (which the proxy supports too).
  writeFileSync(policies, `${north.turtle}
pol:Planners a sg:Policy ; sg:group "planners" ; sg:readAllGraphs true .
pol:InNorth a sh:NodeShape ; sh:targetClass rv:Asset ;
  sh:property [ sh:path [ sh:zeroOrMorePath rv:partOf ] ; sh:hasValue rd:region-north ] .
`);
  writeFileSync(join(dir, "auth.json"), JSON.stringify({
    auth: { anonymous: true, apiKeys: [{ sha256: "16175223c8ddce5ace0493c948569c211b03c4c6bb3d3e484434999448cffe01", agent: "https://example.org/people/admin", groups: ["tripletrail:admin"] }] },
    datasets: { ds: { policies: ["policies.ttl"] } },
  }));
  // Shapes in the data, written to validate it (enterprise#330).
  const shapes = join(dir, "shapes.ttl");
  writeFileSync(shapes, `@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix rail: <${RAIL}> . @prefix ex: <${SHAPES}> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:KnownLines a sh:NodeShape ; rdfs:label "Sections of a known line" ; sh:targetClass rail:Section ;
  sh:property ex:line .
ex:line a sh:PropertyShape ; sh:path rail:line ; sh:in ( "25" "36" ) ; sh:message "An unknown line" .
ex:Resting a sh:NodeShape ; sh:targetClass rail:Section ; sh:deactivated true ;
  sh:property [ sh:path rail:line ; sh:minCount 1 ] .
`);
  server = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--load", network, "--load", shapes, "--auth-config", join(dir, "auth.json")], { stdio: ["ignore", "pipe", "pipe"] });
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
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.kill();
});

async function open(t) {
  const context = await browser.newContext({ viewport: { width: 1300, height: 1000 } });
  await context.addInitScript(() => {
    localStorage.setItem("tripletrail-tour", "9999");
    localStorage.setItem("tripletrail-admin-token", "admin-secret");
  });
  await context.route("**/*", async (route) => {
    const url = route.request().url();
    if (!url.startsWith(base)) return route.abort();
    if (new URL(url).pathname !== "/$/license") return route.continue();
    // As an enterprise server with a licence that covers row-policies answers (the open
    // build has no /$/license).
    return route.fulfill({ json: { rowPolicies: { inUse: false, enforced: true, editable: true, reason: null } } });
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  t.after(async () => {
    await context.close();
    assert.deepEqual(errors, [], "errors on the page");
  });
  return page;
}

/** Chooses a shape by its name in "Use an existing shape". */
async function useShape(rows, name) {
  const summary = rows.locator(".access-pick summary");
  if (!(await rows.getByLabel("Search the shapes by name").isVisible())) await summary.click();
  await rows.locator(".access-shapes").getByRole("button", { name, exact: true }).click();
}

test("a saved shape with sh:or opens in the builder with its \"any of\" group", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/access/ds");
  const rows = page.locator(".access-rows");
  await rows.getByText("Add or change a row rule").click();
  await useShape(rows, "NorthStaffOrMyself");
  await rows.getByRole("button", { name: "Open in the builder" }).click();

  // The class, no "all of" condition, and one group of two conditions.
  assert.equal(await rows.getByLabel("Class").inputValue(), "https://example.org/rail/vocab#Staff");
  const group = rows.getByRole("group", { name: "Any of these (group 1)" });
  assert.equal(await group.getByLabel("group 1 condition 1: property").inputValue(), "https://example.org/rail/vocab#team");
  assert.equal(await group.getByLabel("group 1 condition 1: test").inputValue(), "equals");
  assert.equal(await group.getByLabel("group 1 condition 1: value").inputValue(), "https://example.org/rail/data/region-north");
  assert.equal(await group.getByLabel("group 1 condition 2: property").inputValue(), "https://example.org/rail/vocab#account");
  assert.equal(await group.getByLabel("group 1 condition 2: test").inputValue(), "agent");
  assert.equal(await rows.getByRole("group", { name: "All of these" }).getByRole("textbox").count(), 0);
  await rows.getByText("Saving rewrites the shape NorthStaffOrMyself for every rule that uses it (0).").waitFor();

  // The Turtle it would save is the example's graph.
  await rows.locator("summary", { hasText: "Turtle" }).click();
  const turtle = await rows.getByLabel("The shape's Turtle").inputValue();
  assert.equal(describe(turtle, north.id), describe(north.turtle, north.id), turtle);

  // A group with no condition cannot be saved.
  await group.getByRole("button", { name: "Remove group 1 condition 2" }).click();
  await group.getByRole("button", { name: "Remove group 1 condition 1" }).click();
  await group.getByText('An "any of" group needs a condition.').first().waitFor();
  assert.equal(await rows.getByRole("button", { name: "Save rule" }).isDisabled(), true);
  // Another condition, in an "all of" place this time, and the group removed: savable again.
  await rows.getByRole("button", { name: "Remove group" }).click();
  await rows.getByRole("button", { name: "Add condition", exact: true }).click();
  await rows.getByLabel("condition 1: property", { exact: true }).fill("https://example.org/rail/vocab#account");
  await rows.getByLabel("condition 1: property", { exact: true }).press("Tab");
  assert.match(await rows.getByLabel("The shape's Turtle").inputValue(), /sh:property \[ sh:path <https:\/\/example\.org\/rail\/vocab#account> ; sh:hasValue sg:requestingAgent \]/);
  assert.doesNotMatch(await rows.getByLabel("The shape's Turtle").inputValue(), /sh:or/);
  assert.equal(await rows.getByRole("button", { name: "Save rule" }).isDisabled(), false);

  // And a new group from the button.
  await rows.getByRole("button", { name: 'Add an "any of" group' }).click();
  await rows.getByRole("group", { name: "Any of these (group 1)" }).waitFor();
});

test("terms only TripleTrail enforces are marked, and read-only rules are not", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/access/ds");
  const rows = page.locator(".access-rows");
  await rows.getByText("Add or change a row rule").click();
  const marks = rows.locator(".access-native");

  // A read-only rule built from sparql-guard's example: no mark.
  await useShape(rows, "NorthStaffOrMyself");
  await rows.getByRole("button", { name: "Open in the builder" }).click();
  await rows.getByRole("group", { name: "Any of these (group 1)" }).waitFor();
  assert.equal(await marks.count(), 0);

  // An edit rule: marked in the list of kinds and beside the builder, with its reason.
  const kinds = await rows.getByLabel("Rule", { exact: true }).locator("option").allTextContents();
  assert.ok(kinds.includes("Edit only when (TripleTrail only)"), kinds.join(", "));
  assert.ok(kinds.includes("Show only when"), kinds.join(", "));
  await rows.getByLabel("Rule", { exact: true }).selectOption("editableIf");
  assert.equal(await marks.count(), 1);
  const mark = marks.first();
  assert.equal((await mark.locator("summary").innerText()).trim(), "TripleTrail only: sg:editableIf");
  // The reason opens from the keyboard.
  await mark.locator("summary").focus();
  await page.keyboard.press("Enter");
  assert.match(await mark.locator("p").innerText(), /proxy only reads/);
  await rows.getByLabel("Rule", { exact: true }).selectOption("visibleIf");
  assert.equal(await marks.count(), 0);

  // A saved shape with a transitive path is plain sparql-guard too: no mark.
  await useShape(rows, "InNorth");
  await rows.locator("pre", { hasText: "sh:zeroOrMorePath" }).waitFor();
  assert.equal(await marks.count(), 0);
});

test("a template asks for the class and the values, and makes an ordinary rule (enterprise#329)", async (t) => {
  const page = await open(t);
  // The open build refuses row rules: what the page would save is kept here instead.
  const sent = [];
  await page.route("**/$/access/datasets/ds/{shapes,policies}", async (route) => {
    if (route.request().method() !== "PUT") return route.fallback();
    sent.push([new URL(route.request().url()).pathname.split("/").pop(), route.request().postDataJSON()]);
    return route.fulfill({ json: {} });
  });
  await page.goto(base + "/$/ui/access/ds");
  const rows = page.locator(".access-rows");

  // From the row that adds a policy.
  await page.getByLabel("Who the new column is for").fill("contractors");
  await page.getByLabel("Row rule to start with").selectOption("status");
  await page.getByRole("button", { name: "Add column" }).click();
  await rows.getByText("Callers see the resources with one of the statuses that you choose, whichever others they also have.").waitFor();
  assert.equal(await rows.getByLabel("Policy", { exact: true }).locator("option:checked").innerText(), "group contractors");
  assert.equal(await page.evaluate(() => document.activeElement.getAttribute("aria-label")), "Class");

  // Nothing is made until the questions have an answer.
  await rows.getByRole("button", { name: "Fill in the rule" }).click();
  await rows.getByRole("alert").getByText("Choose the class the rule is about.").waitFor();

  // The class, a property of the data, and values of the data to tick.
  await rows.getByLabel("Class", { exact: true }).selectOption(RAIL + "Section");
  await rows.locator(`#access-row-props option[value="${RAIL}line"]`).waitFor({ state: "attached" });
  const property = rows.getByLabel("Property with the status");
  await property.fill(RAIL + "line");
  await property.press("Tab");
  const values = rows.getByRole("group", { name: "Values in the data" });
  await values.getByRole("checkbox", { name: /^25 \(/ }).check();
  await values.getByRole("checkbox", { name: /^36 \(/ }).focus();
  await page.keyboard.press("Space");
  await rows.getByRole("button", { name: "Fill in the rule" }).click();

  // The ordinary builder, filled in, with the shape's Turtle.
  await rows.getByText('Filled in from "By status".').waitFor();
  await rows.getByText("The policy reads no graph yet").waitFor();
  assert.equal(await rows.getByLabel("Rule", { exact: true }).inputValue(), "visibleIf");
  for (const [i, line] of ["25", "36"].entries()) {
    assert.equal(await rows.getByLabel(`group 1 condition ${i + 1}: property`, { exact: true }).inputValue(), RAIL + "line");
    assert.equal(await rows.getByLabel(`group 1 condition ${i + 1}: test`, { exact: true }).inputValue(), "equals");
    assert.equal(await rows.getByLabel(`group 1 condition ${i + 1}: value`, { exact: true }).inputValue(), line);
  }
  // "Is one of" also shows sections with no line: the page says so, until "has a value" is asked.
  const loose = rows.getByText('A resource with no line at all also meets "is one of".');
  assert.equal(await loose.count(), 0);
  const condition = async (n, test) => {
    await rows.getByRole("button", { name: "Add condition", exact: true }).click();
    await rows.getByLabel(`condition ${n}: property`, { exact: true }).fill(RAIL + "line");
    await rows.getByLabel(`condition ${n}: property`, { exact: true }).press("Tab");
    await rows.getByLabel(`condition ${n}: test`, { exact: true }).selectOption(test);
  };
  await condition(1, "in");
  await loose.waitFor();
  await condition(2, "exists");
  assert.equal(await loose.count(), 0);
  await rows.getByRole("button", { name: "Remove condition 2" }).click();
  await rows.getByRole("button", { name: "Remove condition 1" }).click();
  const either = /sh:or \( \[ sh:property \[ [^\]]*sh:hasValue "25" \] \] \[ sh:property \[ [^\]]*sh:hasValue "36" \] \] \)/;
  assert.match(await rows.getByLabel("The shape's Turtle").inputValue(), either);

  await rows.getByRole("button", { name: "Save rule" }).click();
  await page.getByText("Row rule saved.").waitFor();
  assert.deepEqual(sent.map(([what]) => what), ["shapes", "policies"]);
  assert.match(sent[0][1].turtle, either);
  assert.deepEqual(sent[1][1].groups, ["contractors"]);
  assert.deepEqual(sent[1][1].rowRules, [{ rule: "sg:visibleIf", shape: sent[0][1].id }]);
});

test("a template says when no property of the class fits, and works on a phone", async (t) => {
  const page = await open(t);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(base + "/$/ui/access/ds");
  const rows = page.locator(".access-rows");
  await rows.getByText("Add or change a row rule").click();
  await rows.getByLabel("Start from").selectOption("embargo");
  await rows.getByLabel("Class", { exact: true }).selectOption(RAIL + "Section");
  await rows.getByText("No property of this class in the data fits.").waitFor();
  await rows.getByLabel("Property with the release date").fill(RAIL + "openTo");
  await rows.getByLabel("Released up to and including").fill("2027-01-31");
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), "the page scrolls sideways");
  await rows.getByRole("button", { name: "Fill in the rule" }).click();
  assert.match(await rows.getByLabel("The shape's Turtle").inputValue(), /sh:minCount 1 \][^]*sh:maxInclusive "2027-01-31"\^\^/);
  // Back to a rule of one's own.
  await rows.getByLabel("Start from").selectOption("own");
  await rows.getByRole("button", { name: "Cancel" }).click();
  await rows.getByLabel("Rule", { exact: true }).waitFor();
});

/** The shapes answer as an enterprise server gives it: the open build has no rules, so it says of
 *  every shape that it needs one. Its other reasons stay. */
async function enterpriseShapes(page) {
  await page.route("**/$/access/datasets/ds/shapes*", async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const response = await route.fetch();
    const body = await response.json();
    const clear = (refused) => Object.fromEntries(Object.entries(refused || {}).filter(([, why]) => !/Enterprise/.test(why)));
    for (const s of body.datasetShapes || []) s.refused = clear(s.refused);
    for (const s of body.shapes || []) if (s.copyOf) s.copyOf.refused = clear(s.copyOf.refused);
    return route.fulfill({ response, json: body });
  });
}
const update = async (text) => {
  const r = await fetch(`${base}/ds/update`, { method: "POST", body: `PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX ex: <${SHAPES}> ${text}`,
    headers: { "Content-Type": "application/sparql-update", Authorization: "Bearer admin-secret" } });
  assert.ok(r.ok, await r.text());
};

test("a shape of the dataset is found by name, copied, and compared with its source (enterprise#330)", async (t) => {
  const page = await open(t);
  await enterpriseShapes(page);
  const sent = [];
  // The policy's rule, which the open build would refuse to load.
  const rules = [];
  await page.route("**/$/access", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    for (const d of body.datasets) for (const p of d.policies) if (/Planners$/.test(p.id || "")) p.rowRules = [...rules];
    return route.fulfill({ response, json: body });
  });
  await page.route("**/$/access/datasets/ds/policies", (route) => {
    const body = route.request().postDataJSON();
    sent.push(body);
    rules.splice(0, rules.length, ...body.rowRules);
    return route.fulfill({ json: { policy: body } });
  });
  await page.goto(base + "/$/ui/access/ds");
  const rows = page.locator(".access-rows");
  await rows.getByText("Add or change a row rule").click();

  // With the keyboard: open the list, search, and choose.
  await rows.locator(".access-pick summary").focus();
  await page.keyboard.press("Enter");
  const theirs = rows.locator(".access-shapes section", { has: page.getByRole("heading", { name: "The dataset's shapes" }) });
  const own = rows.locator(".access-shapes section", { has: page.getByRole("heading", { name: "In the policy file" }) });
  await own.getByRole("button", { name: "InNorth" }).waitFor();
  // One that cannot be a rule is there with the reason, and nothing to press.
  await theirs.getByText("Not for this rule: It is deactivated.").waitFor();
  assert.equal(await theirs.getByRole("button", { name: "Resting" }).count(), 0);
  await rows.getByLabel("Search the shapes by name").focus();
  await page.keyboard.type("known li");
  assert.equal(await theirs.getByRole("listitem").count(), 1);
  await own.getByText("No shape here has that in its name.").waitFor();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");

  // The page says that it is a copy, and what validation lets pass.
  await rows.getByText("a copy of Sections of a known line", { exact: true }).waitFor();
  await rows.getByText("Later changes to the dataset's shape do not change the rule.").waitFor();
  await rows.getByText("A resource with no line at all also meets this shape").waitFor();
  assert.equal(await rows.locator(".access-pick summary").evaluate((e) => e === document.activeElement), true, "the focus stays in the builder");
  await rows.getByRole("button", { name: "Save rule" }).click();
  await page.getByText("Row rule saved.").waitFor();
  const [rule] = sent[0].rowRules;
  assert.equal(rule.rule, "sg:visibleIf");
  const file = () => readFileSync(policies, "utf8");
  assert.ok(file().includes(`wasDerivedFrom> <${SHAPES}KnownLines>`), file());

  // The rule is listed as a copy that is the same, then the source changes.
  await rows.getByText("the same as it is now.").waitFor();
  const before = file();
  await update("DELETE { ?l <http://www.w3.org/1999/02/22-rdf-syntax-ns#first> \"36\" } INSERT { ?l <http://www.w3.org/1999/02/22-rdf-syntax-ns#first> \"99\" } WHERE { ?l <http://www.w3.org/1999/02/22-rdf-syntax-ns#first> \"36\" }");
  await page.reload();
  await rows.getByText("The dataset's shape and the copy now differ; the rule uses the copy.").waitFor();
  await rows.getByText("Show the difference").click();
  assert.match(await rows.locator(".access-diff .add").textContent(), /"25" "99"/);
  assert.match(await rows.locator(".access-diff .del").textContent(), /"25" "36"/);
  assert.equal(file(), before, "nothing changes by itself");

  // Taking it over is a change to preview and save.
  let previewed;
  await page.route("**/$/access/datasets/ds/preview", (route) => {
    previewed = route.request().postDataJSON();
    return route.fulfill({ json: { read: true, classes: [] } });
  });
  await rows.getByRole("button", { name: "Take the dataset's version over" }).click();
  await rows.getByText(/^Saving rewrites the shape/).waitFor();
  assert.equal(file(), before);
  await rows.getByRole("button", { name: "Preview" }).click();
  await rows.getByText("Nothing this caller sees would change.").waitFor();
  assert.match(previewed.shapes[0].turtle, /"99"/);
  await rows.getByRole("button", { name: "Save rule" }).click();
  await rows.getByText("the same as it is now.").waitFor();
  assert.match(file(), /"25" "99"/);
  assert.deepEqual(rules, [rule], "the same rule, with the shape's new version");

  // And without the source, the rule goes on.
  await update("DELETE WHERE { ex:KnownLines ?p ?o }");
  await page.reload();
  await rows.getByText("which the dataset's shapes no longer have. The rule goes on with the copy.").waitFor();
});

test("the list of shapes says when the dataset has none, on a phone", async (t) => {
  const page = await open(t);
  await page.route("**/$/access/datasets/ds/shapes*", async (route) => {
    const response = await route.fetch();
    return route.fulfill({ response, json: { ...(await response.json()), datasetShapes: [] } });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(base + "/$/ui/access/ds");
  const rows = page.locator(".access-rows");
  await rows.getByText("Add or change a row rule").click();
  await rows.locator(".access-pick summary").click();
  await rows.getByText("The dataset has no shapes of its own.").waitFor();
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), "the page scrolls sideways");
});

test("the Access pages say what they are for, with the guide's chapter (#1222)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/access");
  const intro = page.locator("#access-intro");
  await intro.waitFor();
  assert.match(await intro.textContent(), /Who may read and write each dataset/);
  assert.equal(await intro.getByRole("link", { name: "Access control, in the guide" }).getAttribute("href"),
    "https://docs.tripletrail.eu/guide/12-access-control");
  await page.goto(base + "/$/ui/access/ds");
  await page.locator("h2", { hasText: "Access to ds" }).waitFor();
  assert.match(await page.locator("#access-intro").textContent(), /this dataset's graphs/);
  assert.equal(await page.locator("#access-intro a").getAttribute("href"), "https://docs.tripletrail.eu/guide/12-access-control");
});

/** The Turtle view, open. */
async function openTurtle(rows) {
  const area = rows.getByLabel("The shape's Turtle");
  if (!(await area.isVisible())) await rows.locator("summary", { hasText: "Turtle" }).click();
  return area;
}

test("what cannot be saved is marked on its line in the Turtle view while typing (enterprise#332)", async (t) => {
  const page = await open(t);
  // The open build refuses every row rule without saying where, so the refusal of a term is
  // answered here as an enterprise server does (tests/auth.rs has it for real).
  await page.route("**/$/access/datasets/ds/check", async (route) => {
    const { turtle, kind } = route.request().postDataJSON();
    assert.equal(kind, "visibleIf");
    const line = turtle.split("\n").findIndex((l) => l.includes("sh:closed")) + 1;
    if (line) return route.fulfill({ json: { form: null, problems: [{ line, message: "sh:closed is not in the SHACL subset of row rules" }] } });
    const response = await route.fetch();
    const answer = await response.json();
    return route.fulfill({ json: { ...answer, problems: answer.problems.filter((p) => p.line) } });
  });
  await page.goto(base + "/$/ui/access/ds");
  const rows = page.locator(".access-rows");
  await rows.getByText("Add or change a row rule").click();
  await useShape(rows, "NorthStaffOrMyself");
  await rows.getByRole("button", { name: "Open in the builder" }).click();
  const area = await openTurtle(rows);
  const mark = rows.locator(".access-mark");
  const said = rows.locator(".access-problems");
  assert.equal(await mark.count(), 0);

  // A term that row rules do not support.
  const good = await area.inputValue();
  const lines = good.trimEnd().replace(/\.$/, ";\n    sh:closed true .");
  await area.fill(lines);
  await mark.waitFor();
  const n = lines.split("\n").findIndex((l) => l.includes("sh:closed")) + 1;
  assert.match(await mark.innerText(), /sh:closed is not in the SHACL subset/);
  await said.getByRole("button", { name: `Line ${n}` }).waitFor();
  assert.equal(await area.getAttribute("aria-invalid"), "true");
  // The mark is beside that line, after its text.
  const at = await rows.evaluate((el, line) => {
    const box = el.querySelector(".access-editor textarea").getBoundingClientRect();
    const mark = el.querySelector(".access-mark").getBoundingClientRect();
    return Math.round(mark.top - (box.top + 1 + 8 + (line - 1) * 18));
  }, n);
  assert.ok(Math.abs(at) <= 1, `off by ${at}px`);
  await said.getByRole("button", { name: `Line ${n}` }).click();
  assert.equal(await area.evaluate((a) => a.value.slice(a.selectionStart, a.selectionEnd).trim()), "sh:closed true .");

  // Text that does not parse, with the server's own answer: the line as typed.
  await area.fill(good.replace("sh:targetClass", "sh:targetClass ;;"));
  const broken = good.split("\n").findIndex((l) => l.includes("sh:targetClass")) + 1;
  await said.getByText("The Turtle does not parse:").waitFor();
  await said.getByRole("button", { name: `Line ${broken}`, exact: true }).waitFor();

  // Repaired: no mark is left.
  await area.fill(good);
  await page.waitForFunction(() => !document.querySelector(".access-problems").textContent && !document.querySelector(".access-mark"));
  await page.waitForFunction(() => document.querySelector(".access-editor textarea").getAttribute("aria-invalid") === "false");
});

test("typing in a policy of 1,000 lines stays smooth (enterprise#332)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/access/ds");
  const rows = page.locator(".access-rows");
  await rows.getByText("Add or change a row rule").click();
  await useShape(rows, "NorthStaffOrMyself");
  await rows.getByRole("button", { name: "Open in the builder" }).click();
  const area = await openTurtle(rows);
  const many = Array.from({ length: 1000 }, (_, i) => `    sh:property [ sh:path <http://example.org/p${i}> ; sh:minCount 1 ] ;`).join("\n");
  await area.fill((await area.inputValue()).replace(/(a sh:NodeShape ;)/, `$1\n${many}`) + "\n# ");
  await area.press("Control+End");
  // What the page adds to a key, next to a plain text field of the same text: the median of 40.
  const [ours, plain] = await area.evaluate((a) => {
    const key = (field) => {
      const times = [];
      for (let i = 0; i < 40; i++) {
        const from = performance.now();
        field.setRangeText("x", field.value.length, field.value.length, "end");
        field.dispatchEvent(new InputEvent("input", { bubbles: true }));
        field.getBoundingClientRect();
        times.push(performance.now() - from);
      }
      return times.sort((x, y) => x - y)[20];
    };
    const other = a.cloneNode();
    other.value = a.value;
    a.closest(".access-builder").append(other);
    const both = [key(a), key(other)];
    other.remove();
    return both;
  });
  assert.ok(ours < plain + 8, `${ours} ms for a key, ${plain} ms in a plain field`);
});

test("the constructs that only the Turtle view took have forms (enterprise#332)", async (t) => {
  const page = await open(t);
  await page.goto(base + "/$/ui/access/ds");
  const rows = page.locator(".access-rows");
  await rows.getByText("Add or change a row rule").click();
  const set = async (label, value) => { const f = rows.getByLabel(label, { exact: true }); await f.fill(value); await f.press("Tab"); };
  await rows.getByLabel("Class").selectOption({ label: "only the resources I name" });
  assert.equal(await rows.getByRole("button", { name: "Save rule" }).isDisabled(), true);
  await set("Resources the rule is about", "http://example.org/id/1\nhttp://example.org/id/2");
  await rows.getByRole("button", { name: "Add condition", exact: true }).click();
  await set("condition 1: property", "^http://example.org/manages");
  await rows.getByLabel("condition 1: test").selectOption("agent");
  await rows.getByRole("button", { name: "Add condition", exact: true }).click();
  await set("condition 2: property", "http://example.org/level");
  await rows.getByLabel("condition 2: test").selectOption("from");
  await set("condition 2: value", "2");
  await rows.getByRole("button", { name: 'Add a "none of" group' }).click();
  await set("none of condition 1: property", "http://example.org/code");
  await rows.getByLabel("none of condition 1: test").selectOption("pattern");
  await set("none of condition 1: value", "^BE\\d+");
  await rows.getByText("leaves those out too").waitFor();
  await rows.getByRole("button", { name: "Add another shape to meet" }).click();
  await rows.getByText("Choose the shape that a resource must also meet").waitFor();
  await rows.getByLabel("shape 1", { exact: true }).selectOption({ label: "NorthStaffOrMyself" });
  await openTurtle(rows);
  const built = await rows.getByLabel("The shape's Turtle").inputValue();
  for (const part of ["sh:targetNode <http://example.org/id/1>, <http://example.org/id/2>", "[ sh:inversePath <http://example.org/manages> ]", "sh:minInclusive 2", 'sh:pattern "^BE\\\\d+"', "sh:not [ sh:property [", `sh:node <${north.id}>`]) assert.ok(built.includes(part), `${part} in ${built}`);

  // Saved in the policy file, and opened again: the same fields. The open build saves the
  // shape alone, and no rule with it.
  const id = built.match(/<([^>]+)> a sh:NodeShape/)[1];
  const saved = await page.request.put(`${base}/$/access/datasets/ds/shapes`, { headers: { Authorization: "Bearer admin-secret" }, data: { id, turtle: built } });
  assert.ok(saved.ok(), await saved.text());
  await page.reload();
  await rows.getByText("Add or change a row rule").click();
  await useShape(rows, id.replace(/^.*[/#:]/, ""));
  await rows.getByRole("button", { name: "Open in the builder" }).click();
  assert.equal(await rows.getByLabel("Resources the rule is about").inputValue(), "http://example.org/id/1\nhttp://example.org/id/2");
  assert.equal(await rows.getByLabel("condition 1: property", { exact: true }).inputValue(), "^http://example.org/manages");
  assert.equal(await rows.getByLabel("none of condition 1: value").inputValue(), "^BE\\d+");
  await openTurtle(rows);
  assert.equal(describe(await rows.getByLabel("The shape's Turtle").inputValue(), id), describe(built, id));
  // Changed, without the Turtle view.
  await set("condition 2: value", "3");
  assert.match(await rows.getByLabel("The shape's Turtle").inputValue(), /sh:minInclusive 3/);
});

test("a rule with a construct the builder does not know opens as Turtle, unchanged (enterprise#332)", async (t) => {
  const page = await open(t);
  // The open build takes no policy with a row rule: the answer has one.
  const rule = { rule: "sg:visibleIf", shape: "https://example.org/rail/policy/InNorth" };
  await page.route("**/$/access", async (route) => {
    const response = await route.fetch();
    const json = await response.json();
    for (const d of json.datasets) for (const p of d.policies) p.rowRules = [rule];
    return route.fulfill({ response, json });
  });
  await page.goto(base + "/$/ui/access/ds");
  const rows = page.locator(".access-rows");
  await rows.locator("tr", { hasText: "InNorth" }).getByRole("button", { name: "Edit" }).click();
  await rows.getByText("The builder has no form for all of this shape").waitFor();
  const area = rows.getByLabel("The shape's Turtle");
  const { shapes } = await (await page.request.get(`${base}/$/access/datasets/ds/shapes`, { headers: { Authorization: "Bearer admin-secret" } })).json();
  const kept = shapes.find((s) => s.id === rule.shape);
  assert.equal(kept.form, null);
  assert.equal(await area.inputValue(), kept.turtle);
  // No field of the builder that could write over it, also after another choice.
  assert.equal(await rows.getByLabel("Class").count(), 0);
  await rows.getByLabel("Rule", { exact: true }).selectOption("editableIf");
  assert.equal(await area.inputValue(), kept.turtle);
  assert.equal(await rows.getByLabel("Class").count(), 0);
});
