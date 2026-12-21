// Records' "Add a column" helpers (#1487): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const r = require("../admin/records-column.js");

const station = {
  id: "Station", class: "https://example.org/rail#Station", shape: "urn:tripletrail:shape:Station",
  properties: [{ key: "code", path: "<https://example.org/rail#code>" }],
};

test("the property is made from the column's name, in the class's namespace", () => {
  assert.strictEqual(r.namespaceOf(station.class), "https://example.org/rail#");
  assert.strictEqual(r.namespaceOf("https://example.org/ns/Track"), "https://example.org/ns/");
  assert.strictEqual(r.localName("Platform count"), "platformCount");
  assert.strictEqual(r.localName("Année d'ouverture"), "anneeDOuverture");
  assert.strictEqual(r.localName("2nd track"), "p2ndTrack");
  assert.strictEqual(r.localName("  "), "");
});

test("the edit adds a property shape to the class's node shape, with one value when asked", () => {
  const body = r.editBody(station, { path: "https://example.org/rail#platforms", name: "Platforms", value: "datatype " + r.XSD + "integer", single: true });
  assert.deepStrictEqual(body, {
    properties: [{ shape: station.shape, path: "https://example.org/rail#platforms", name: "Platforms", datatype: r.XSD + "integer" }],
    changes: [{ shape: station.shape, path: "https://example.org/rail#platforms", constraint: "maxCount", value: 1 }],
  });
  const link = r.editBody(station, { path: "https://example.org/rail#operator", name: "", value: "class https://example.org/rail#Operator", single: false });
  assert.deepStrictEqual(link, { properties: [{ shape: station.shape, path: "https://example.org/rail#operator", class: "https://example.org/rail#Operator" }] });
});

test("a property the class has, or no IRI, is refused before anything is sent", () => {
  assert.match(r.problem(station, { path: "https://example.org/rail#code", value: "datatype x" }), /already/);
  assert.match(r.problem(station, { path: "platforms", value: "datatype x" }), /full IRI/);
  assert.match(r.problem({ ...station, shape: undefined }, { path: "https://x#a", value: "datatype x" }), /no node shape/);
  assert.strictEqual(r.problem(station, { path: "https://example.org/rail#platforms", value: "datatype x" }), null);
});

test("the values offered are the Shapes page's, so both pages add the same kinds of property", () => {
  const shapes = fs.readFileSync(path.join(__dirname, "../admin/shapes.js"), "utf8");
  const m = shapes.match(/const DATATYPES = (\[[\s\S]*?\]\]);/);
  assert.ok(m, "shapes.js has DATATYPES");
  assert.deepStrictEqual(JSON.parse(m[1]), r.DATATYPES);
});
