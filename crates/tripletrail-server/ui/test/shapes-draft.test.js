// The Shapes pages' draft (#1224): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const Draft = require("../admin/shapes-draft.js");

/** A storage like the browser's local storage. */
function memory() {
  const m = new Map();
  return { getItem: (k) => (m.has(k) ? m.get(k) : null), setItem: (k, v) => m.set(k, String(v)), removeItem: (k) => m.delete(k), size: () => m.size };
}

const change = (shape, setting, value) => [JSON.stringify([shape, null, setting, ""]), { shape, path: null, setting, value, lang: null }];

test("a draft is kept per dataset and user, and read back", () => {
  const s = memory();
  const d = { ...Draft.empty(), changes: [change("urn:a", "name", "A")], set: { name: "Set" } };
  assert.ok(Draft.keep(s, "rail", "ann", d, 3));
  assert.strictEqual(Draft.read(s, "rail", "bob"), null);
  assert.strictEqual(Draft.read(s, "roads", "ann"), null);
  const back = Draft.read(s, "rail", "ann");
  assert.deepStrictEqual(back.changes, d.changes);
  assert.strictEqual(back.version, 3);
  assert.strictEqual(Draft.count(back), 2);
});

test("a draft without changes is removed, and so is one dropped", () => {
  const s = memory();
  Draft.keep(s, "rail", "", { ...Draft.empty(), changes: [change("urn:a", "name", "A")] }, 1);
  assert.strictEqual(s.size(), 1);
  Draft.keep(s, "rail", "", Draft.empty(), 1);
  assert.strictEqual(s.size(), 0);
  Draft.keep(s, "rail", "", { ...Draft.empty(), newGroups: [{ iri: "urn:g", label: "G" }] }, 1);
  assert.strictEqual(s.size(), 1, "a new group alone is kept");
  Draft.drop(s, "rail", "");
  assert.strictEqual(Draft.read(s, "rail", ""), null);
});

test("the edit body holds every change record", () => {
  const group = ["urn:g", { group: "urn:g", label: "Ids", order: 1 }];
  const d = { ...Draft.empty(), changes: [change("urn:a", "order", 2)], groups: [group], newProfiles: [{ iri: "urn:p", label: "P" }] };
  assert.deepStrictEqual(Draft.body(d), { changes: [change("urn:a", "order", 2)[1]], profiles: [{ iri: "urn:p", label: "P" }], groups: [group[1]] });
  assert.deepStrictEqual(Draft.body({ ...d, set: { name: "S" } }).set, { name: "S" });
});

test("a stored value that is not a draft is dropped", () => {
  const s = memory();
  for (const bad of ["{", "null", '{"changes": "x"}', JSON.stringify({ ...Draft.empty(), set: [] })]) {
    s.setItem(Draft.storageKey("rail", ""), bad);
    assert.strictEqual(Draft.read(s, "rail", ""), null, bad);
    assert.strictEqual(s.getItem(Draft.storageKey("rail", "")), null, bad);
  }
});

test("storage that refuses writes keeps nothing and says so", () => {
  const s = { getItem: () => null, setItem: () => { throw new Error("full"); }, removeItem: () => {} };
  assert.strictEqual(Draft.keep(s, "rail", "", { ...Draft.empty(), changes: [change("urn:a", "name", "A")] }, 1), false);
});

test("node shapes and property shapes made or deleted: counted, in the body, and on the outline (#1229)", () => {
  const outline = { version: 2, shapes: [
    { iri: "urn:a", name: "A", classes: ["https://x#A"], layer: "own", properties: [{ path: "https://x#p", name: "p", constraints: {} }] },
    { iri: "urn:b", name: "B", classes: ["https://x#B"], layer: "generated", properties: [] },
  ] };
  const d = { ...Draft.empty(),
    shapes: [{ iri: "urn:c", targetClass: "https://x#C", name: "C" }, { iri: "urn:a", delete: true, name: "A" }],
    properties: [{ shape: "urn:b", path: "https://x#to", node: "urn:c" }, { shape: "urn:c", path: "https://x#n", datatype: "http://www.w3.org/2001/XMLSchema#integer" }] };
  assert.strictEqual(Draft.count(d), 4);
  const body = Draft.body(d);
  assert.deepStrictEqual(body.shapes, d.shapes);
  assert.deepStrictEqual(body.properties, d.properties);
  assert.strictEqual("shapes" in Draft.body(Draft.empty()), false);
  const o = Draft.apply(outline, d);
  assert.deepStrictEqual(o.shapes.map((s) => s.iri), ["urn:b", "urn:c"]);
  const c = o.shapes[1];
  assert.deepStrictEqual([c.name, c.classes, c.layer, c.drafted], ["C", ["https://x#C"], "own", true]);
  assert.deepStrictEqual(c.properties.map((p) => [p.name, p.constraints]), [["n", { datatype: "http://www.w3.org/2001/XMLSchema#integer" }]]);
  assert.deepStrictEqual(o.shapes[0].properties.map((p) => p.constraints), [{ node: "urn:c" }]);
  // The outline given is left as it is, and a draft without them gives it back.
  assert.strictEqual(outline.shapes.length, 2);
  assert.strictEqual(outline.shapes[1].properties.length, 0);
  assert.strictEqual(Draft.apply(outline, Draft.empty()), outline);
  // A property deleted goes from its shape.
  const gone = Draft.apply(outline, { ...Draft.empty(), properties: [{ shape: "urn:a", path: "https://x#p", delete: true }] });
  assert.strictEqual(gone.shapes[0].properties.length, 0);
});

test("a draft kept before shapes could be made reads with none (#1229)", () => {
  const s = memory();
  const old = { changes: [change("urn:a", "name", "A")], groups: [], set: {}, added: [], newGroups: [], newProfiles: [] };
  s.setItem(Draft.storageKey("rail", ""), JSON.stringify(old));
  const back = Draft.read(s, "rail", "");
  assert.deepStrictEqual([back.shapes, back.properties], [[], []]);
});

test("the changes of shapes in the data are told from those of the own set (#1512)", () => {
  const speed = { shape: "urn:data", path: "urn:speed", setting: "name", value: "Speed" };
  const made = { shape: "urn:data", path: "urn:made", setting: "name", value: "Made" };
  const d = { ...Draft.empty(), changes: [change("urn:own", "name", "A"), change("urn:data", "name", "B"), ["s", speed], ["m", made]],
    properties: [{ shape: "urn:data", path: "urn:made" }] };
  const data = (iri) => iri === "urn:data";
  // A property shape the draft makes goes to the graph with what is set on it (#1647)…
  let { graph, rest } = Draft.split(d, data, data);
  assert.deepStrictEqual([...graph.keys()], ["urn:data"]);
  assert.deepStrictEqual(graph.get("urn:data"), { changes: [d.changes[1][1], speed, made], properties: d.properties });
  assert.deepStrictEqual([rest.changes, rest.properties], [[d.changes[0]], []]);
  // …or, where the shape can't be changed there, to the own set. Deletions are the own set's.
  ({ graph, rest } = Draft.split(d, data, () => false));
  assert.deepStrictEqual(graph.get("urn:data"), { changes: [d.changes[1][1], speed], properties: [] });
  assert.deepStrictEqual([rest.changes, rest.properties], [[d.changes[0], ["m", made]], d.properties]);
  const gone = { ...Draft.empty(), properties: [{ shape: "urn:data", path: "urn:x", delete: true }] };
  assert.strictEqual(Draft.split(gone, data, data).graph.size, 0);
});
