// The split of the web UI into core/, tools/ and admin/ (#41): the tools and the core never
// reach into the admin UI, and the tools take the server's paths from the context
// (core/context.js), never from a `/$/…` of their own, so they can run under another path.
// `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const Context = require("../core/context.js");

const UI = path.join(__dirname, "..");
const files = (dir) =>
  fs.readdirSync(path.join(UI, dir))
    .filter((f) => /\.(js|mjs|html)$/.test(f))
    .map((f) => ({ name: dir + "/" + f, text: fs.readFileSync(path.join(UI, dir, f), "utf8") }));
/** `text` without its comments (`// …` to the end of a line, `/* … *\/`), roughly: enough
 *  that a path named in a comment does not count. */
const code = (text) => text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:\\"'])\/\/.*$/gm, "$1");

const admin = files("admin");
// The names the admin scripts define (`window.TripleTrailShapes = …`, `root.… = …`).
const adminGlobals = [...new Set(admin.flatMap((f) =>
  [...f.text.matchAll(/\b(?:window|root)\.(TripleTrail[A-Za-z]*)\s*=/g)].map((m) => m[1])))];
const adminFiles = admin.map((f) => path.basename(f.name));

test("the admin UI defines the globals this test looks for", () => {
  assert.ok(adminGlobals.includes("TripleTrailShapes"), adminGlobals.join(", "));
  assert.ok(adminGlobals.includes("TripleTrailWorkbench"), adminGlobals.join(", "));
});

for (const dir of ["core", "tools"]) {
  test(`nothing in ${dir}/ uses the admin UI`, () => {
    for (const f of files(dir)) {
      const c = code(f.text);
      assert.doesNotMatch(c, /\.\.\/admin\/|["'/]admin\//, `${f.name} names a file of admin/`);
      for (const g of adminGlobals) {
        assert.ok(!new RegExp("\\b" + g + "\\b").test(c), `${f.name} uses ${g} of the admin UI`);
      }
      for (const a of adminFiles) {
        assert.ok(!c.includes("/$/ui/" + a), `${f.name} loads ${a} of the admin UI`);
      }
    }
  });
}

test("no tool names a /$/ path: they come from the context", () => {
  for (const f of files("tools")) {
    const lines = code(f.text).split("\n");
    lines.forEach((line, i) => {
      assert.ok(!line.includes("/$/"), `${f.name}:${i + 1} names a /$/ path: ${line.trim()}`);
    });
  }
});

// The page scripts that are no modules: base.js runs first on every page (boot.js in its
// place in a static bundle of the tools, #47), and the API docs, GraphQL and describe pages
// load their own.
const CLASSIC = ["core/base.js", "tools/boot.js", "tools/theme.js", "tools/api-docs.js", "tools/graphql.js", "tools/describe.js", "tools/describe-map.js"];

test("the core and the tools are ES modules: they export, and put nothing on window", () => {
  for (const dir of ["core", "tools"]) {
    for (const f of files(dir).filter((f) => f.name.endsWith(".js") && !CLASSIC.includes(f.name))) {
      const c = code(f.text);
      assert.match(c, /^export \{/m, `${f.name} exports nothing`);
      assert.doesNotMatch(c, /\b(window|root)\.\w+\s*=[^=]/, `${f.name} puts something on window`);
      assert.doesNotMatch(c, /module\.exports/, `${f.name} is CommonJS`);
    }
  }
});

test("the context gives the admin UI's paths by default", () => {
  const c = Context.create();
  assert.strictEqual(c.base, "");
  assert.strictEqual(c.datasets, "/$/datasets");
  assert.strictEqual(c.dataset("my ds", "profile"), "/$/datasets/my%20ds/profile");
  assert.strictEqual(c.dataset("kg"), "/$/datasets/kg");
  assert.strictEqual(c.vendor("maplibre/maplibre-gl.mjs"), "/$/ui/vendor/maplibre/maplibre-gl.mjs");
  assert.strictEqual(c.link("map", "a/b"), "/$/ui/map/a%2Fb");
  assert.strictEqual(c.link("explore", "kg", "iri=x"), "/$/ui/explore/kg?iri=x");
  assert.strictEqual(c.link("workbench", null, "configure=kg"), "/$/ui/workbench?configure=kg");
  assert.strictEqual(c.link("workbench"), "/$/ui/workbench");
  assert.strictEqual(c.workspace("ab 1", "sparql"), "/$/workspaces/ab%201/sparql");
  assert.strictEqual(c.matgui, "/$/ui/vendor/matgui/");
  assert.strictEqual(c.queryStore, "tripletrail-ui");
});

test("a context under another path: the tools app, behind a base path", () => {
  const c = Context.create({ base: "/tt", ui: "/~/", server: "/$/", queryStore: "tripletrail-tools" });
  // MatGUI keeps the tools app's query tabs apart from the admin UI's.
  assert.strictEqual(c.queryStore, "tripletrail-tools");
  // Module imports and style sheets skip base.js, so the vendor path carries the base path.
  assert.strictEqual(c.vendor("maplibre/"), "/tt/~/vendor/maplibre/");
  // The tools app's page gives its files' path with the base path in front already: the
  // base path goes in front once (it went twice, /tt/tt/~/assets/…).
  const page = Context.create({ base: "/tt", app: "tools", ui: "/~/", assets: "/tt/~/assets/0.6.0-ab/" });
  assert.strictEqual(page.vendor("maplibre/maplibre-gl.mjs"), "/tt/~/assets/0.6.0-ab/vendor/maplibre/maplibre-gl.mjs");
  // A base path that is only the start of the first segment is not the base path.
  const other = Context.create({ base: "/tt", ui: "/~/", assets: "/ttx/" });
  assert.strictEqual(other.vendor("m/"), "/tt/ttx/vendor/m/");
  // Links and fetches get the base path from base.js.
  assert.strictEqual(c.link("search", "kg"), "/~/search/kg");
  assert.strictEqual(c.datasets, "/$/datasets");
});

test("the tools app's context (#1334): a tool at /~/{ds}/{tool}, admin pages only with the admin UI", () => {
  const c = Context.create({ app: "tools", ui: "/~/", assets: "/$/ui/", admin: "/$/ui/", queryStore: "tripletrail-tools" });
  assert.strictEqual(c.link("search", "kg"), "/~/kg/search");
  assert.strictEqual(c.link("explore", "a/b", "iri=x"), "/~/a%2Fb/explore?iri=x");
  assert.strictEqual(c.link("describe", "kg", "iri=x"), "/~/kg/describe?iri=x");
  assert.strictEqual(c.link("map"), "/~/");
  assert.strictEqual(c.link("workbench", null, "configure=kg"), "/$/ui/workbench?configure=kg");
  assert.strictEqual(c.link("datasets", "kg"), "/$/ui/datasets/kg");
  // The vendor files stay with the UI's files until they move under /~/ (#1335).
  assert.strictEqual(c.vendor("maplibre/"), "/$/ui/vendor/maplibre/");
  const toolsOnly = Context.create({ app: "tools", ui: "/~/", admin: "" });
  assert.strictEqual(toolsOnly.link("workbench"), null);
  assert.deepStrictEqual(Context.TOOLS, ["search", "map", "explore", "describe", "query"]);
});

test("an embedded tools app (#47) keeps embed=1 on its own pages only", () => {
  const c = Context.create({ app: "tools", ui: "/~/", admin: "/$/ui/", embed: true });
  assert.strictEqual(c.link("search", "kg"), "/~/kg/search?embed=1");
  assert.strictEqual(c.link("explore", "kg", new URLSearchParams("iri=x")), "/~/kg/explore?iri=x&embed=1");
  assert.strictEqual(c.link("map", "kg", "embed=1&x=1"), "/~/kg/map?embed=1&x=1");
  assert.strictEqual(c.link("map"), "/~/?embed=1");
  assert.strictEqual(c.link("workbench", null, "configure=kg"), "/$/ui/workbench?configure=kg");
});

test("the text table has every key the tools ask for, and no other", () => {
  const { EN, t } = require("../core/text.js");
  const asked = new Set();
  for (const dir of ["core", "tools"]) {
    for (const f of files(dir)) {
      for (const m of code(f.text).matchAll(/\bt\("([^"]+)"/g)) {
        asked.add(m[1]);
        assert.ok(Object.hasOwn(EN, m[1]), `${f.name} asks for "${m[1]}", which the table lacks`);
      }
    }
  }
  for (const key of Object.keys(EN)) assert.ok(asked.has(key), `"${key}" is asked for by no tool`);
  assert.strictEqual(t("query.workspace", { id: "ab12" }), "Workbench workspace ab12");
  assert.strictEqual(t("no.such.key"), "no.such.key");
  assert.strictEqual(t("query.matguiFailed"), "MatGUI could not be loaded from {url}");
});

test("the tools never name the admin token's key or the view-as header (#44)", () => {
  for (const dir of ["core", "tools"]) {
    for (const f of files(dir)) {
      const c = code(f.text);
      assert.ok(!c.includes("tripletrail-admin-token"), `${f.name} names the admin token's key`);
      assert.ok(!/X-TripleTrail-View-As/i.test(c), `${f.name} names the view-as header`);
    }
  }
  // The tools app keeps its key for the tab only.
  const signIn = files("tools").find((f) => f.name === "tools/sign-in.js");
  assert.match(code(signIn.text), /sessionStorage/);
  assert.doesNotMatch(code(signIn.text), /localStorage/);
});
