// The Records grid's editing helpers (#1153): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const grid = require("../admin/records-grid.js");

const cls = {
  writable: true, rest: "Section",
  properties: [
    { key: "maxSpeed", kind: "number", single: true, writable: true },
    { key: "from", kind: "reference", single: true, writable: true, target: "Station" },
    { key: "tags", kind: "text", single: false, writable: true },
    { key: "name", kind: "text", single: true, writable: true, datatype: "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString" },
    { key: "geometry", kind: "geometry", single: true, writable: true },
    { key: "made", kind: "date", single: true, writable: false },
  ],
};
const key = (k) => cls.properties.find((p) => p.key === k);

test("the grid edits writable keys, not geometries, objects or texts with a language", () => {
  assert.deepStrictEqual(cls.properties.filter((p) => grid.editable(cls, p)).map((p) => p.key), ["maxSpeed", "from", "tags"]);
  assert.strictEqual(grid.editable(cls, { ...key("maxSpeed"), inferred: true }), false);
  assert.strictEqual(grid.editable({ ...cls, writable: false }, key("maxSpeed")), false);
  assert.strictEqual(grid.editable({ ...cls, rest: null }, key("maxSpeed")), false);
});

test("values compare as the grid shows them: a reference by IRI, a number by its text", () => {
  assert.ok(grid.same({ iri: "https://x/a", label: "A" }, { id: "https://x/a" }));
  assert.ok(!grid.same({ iri: "https://x/a" }, { id: "https://x/b" }));
  assert.ok(grid.same(50, "50"));
  assert.ok(grid.same("x", ["x"]));
  assert.ok(grid.same(null, []));
  assert.ok(grid.same("", null));
  assert.ok(!grid.same(null, 0));
  assert.ok(!grid.same(["a", "b"], ["b", "a"]));
});

test("pending changes are PATCH operations of the batch, under each record's ETag", () => {
  const changes = new Map([
    ["https://x/s1", { maxSpeed: "60", from: { id: "https://x/a", label: "A" } }],
    ["https://x/s2", { tags: ["p", "q"], maxSpeed: null }],
  ]);
  assert.deepStrictEqual(grid.operations(cls, changes, new Map([["https://x/s1", '"e1"']])), [
    { method: "PATCH", dataset: "Section", id: "https://x/s1", record: { maxSpeed: 60, from: "https://x/a" }, ifMatch: '"e1"' },
    { method: "PATCH", dataset: "Section", id: "https://x/s2", record: { tags: ["p", "q"], maxSpeed: null } },
  ]);
});

test("the undo of a save puts back the values it replaced, under the ETags it answered", () => {
  const saved = [{ method: "PATCH", dataset: "Section", id: "https://x/s1", record: { maxSpeed: 60, tags: [] } }];
  const before = new Map([["https://x/s1", { maxSpeed: 50, tags: ["p"], line: "0" }]]);
  const answer = { written: true, results: [{ index: 0, status: 200, id: "https://x/s1", etag: '"e2"' }] };
  assert.deepStrictEqual(grid.inverse(cls, saved, before, answer), [
    { method: "PATCH", dataset: "Section", id: "https://x/s1", record: { maxSpeed: 50, tags: ["p"] }, ifMatch: '"e2"' },
  ]);
});

test("a refused batch names its refused records, not the ones that only waited", () => {
  const ops = [{ id: "https://x/s1" }, { id: "https://x/s2" }];
  const answer = { written: false, results: [
    { index: 0, status: 424, message: "Not written: another operation failed" },
    { index: 1, status: 422, message: "Invalid", errors: [{ key: "maxSpeed", message: "Not a number" }] },
  ] };
  const out = grid.refusals(ops, answer);
  assert.deepStrictEqual([...out.keys()], ["https://x/s2"]);
  assert.deepStrictEqual(out.get("https://x/s2").keys, ["maxSpeed"]);
});

test("a list of references is edited by IRI and keeps the labels it had", () => {
  const stops = { key: "stops", kind: "reference", single: false, writable: true, target: "Station" };
  const before = [{ id: "https://x/a", label: "Aalst" }, { id: "https://x/b", label: "Brugge" }];
  assert.strictEqual(grid.listText(stops, before), "https://x/a\nhttps://x/b");
  const now = grid.listValues(stops, "https://x/b\n\n https://x/c ", before);
  assert.deepStrictEqual(now, [{ id: "https://x/b", label: "Brugge" }, { id: "https://x/c", label: null }]);
  // What a write gets is IRIs, never labels.
  assert.deepStrictEqual(grid.body(stops, now), ["https://x/b", "https://x/c"]);
  // Untouched lines are no change.
  assert.strictEqual(grid.same(grid.listValues(stops, grid.listText(stops, before), before), before), true);
  // Plain values stay text.
  assert.deepStrictEqual(grid.listValues(key("tags"), "a\nb", []), ["a", "b"]);
});

test("some of a record's values, or others that someone put there (#2419)", () => {
  assert.strictEqual(grid.some("N101", ["N100", "N101"]), true);
  assert.strictEqual(grid.some("N101", ["N101"]), false);
  assert.strictEqual(grid.some("N101", ["N100", "N102"]), false);
  assert.strictEqual(grid.some([{ iri: "urn:a", label: "A" }], [{ id: "urn:a" }, { id: "urn:b" }]), true);
});
