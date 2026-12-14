// The Shapes pages' draft (#1224): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const Draft = require("../shapes-draft.js");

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
