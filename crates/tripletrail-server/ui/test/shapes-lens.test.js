// The Shapes page's reader lens (#1226): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const Lens = require("../admin/shapes-lens.js");

const ALL = Lens.READERS.map(([r]) => r);
const of = (settings) => (k) => settings[k];

test("a property is read unless the node shape, Deactivated or Hidden from leave it out", () => {
  assert.equal(Lens.reads("map", of({}), ALL), true);
  assert.equal(Lens.reads("map", of({ hiddenFrom: ["map"] }), ALL), false);
  assert.equal(Lens.reads("search", of({ hiddenFrom: ["map"] }), ALL), true);
  assert.equal(Lens.reads("map", of({ deactivated: true }), ALL), false);
  assert.equal(Lens.reads("map", of({}), ["validation"]), false);
  assert.deepEqual(Lens.readersOf(of({ hiddenFrom: ["ai", "forms"] }), ALL), ALL.filter((r) => r !== "ai" && r !== "forms"));
});

test("each cell says how its reader uses the property", () => {
  const p = of({ facet: "http://w3id.org/tripletrail/shapes#Facet-Range", key: "max_speed", group: "urn:g", hidden: true,
    severity: "http://www.w3.org/ns/shacl#Warning", hiddenFrom: ["ai"] });
  const group = () => "Characteristics";
  assert.equal(Lens.cell("map", p, ALL, group), "range facet");
  assert.equal(Lens.cell("search", p, ALL, group), "filter");
  assert.equal(Lens.cell("rest-api", p, ALL, group), "max_speed");
  assert.equal(Lens.cell("describe", p, ALL, group), "hidden");
  assert.equal(Lens.cell("validation", p, ALL, group), "warning");
  assert.equal(Lens.cell("ai", p, ALL, group), "–");
  assert.equal(Lens.cell("describe", of({ group: "urn:g" }), ALL, group), "Characteristics");
  assert.equal(Lens.cell("validation", of({ severity: "http://www.w3.org/ns/shacl#Violation" }), ALL, group), "✓");
});

test("Also read by names the other readers short", () => {
  assert.equal(Lens.alsoReadBy("map", ALL), "all 8 others");
  assert.equal(Lens.alsoReadBy("map", ALL.filter((r) => r !== "ai")), "7 others, not AI");
  assert.equal(Lens.alsoReadBy("map", ["map"]), "no other reader");
  assert.equal(Lens.alsoReadBy("map", ["map", "search", "describe"]), "Describe, Search");
});

test("the values and the count as words", () => {
  assert.equal(Lens.values({ datatype: "http://www.w3.org/2001/XMLSchema#decimal" }), "decimal");
  assert.equal(Lens.values({ in: [1435, 1000] }), "1435, 1000");
  assert.equal(Lens.values({ in: [{ iri: "https://x/a" }, { value: "b" }] }), "a, b");
  assert.equal(Lens.values({ in: [1, 2, 3, 4, 5] }), "1, 2, 3, …");
  assert.equal(Lens.values({ class: "https://x#Station" }), "Station");
  assert.equal(Lens.values({}), "any");
  assert.equal(Lens.count({ minCount: 1 }), "1..*");
  assert.equal(Lens.count({ maxCount: 1 }), "0..1");
});

test("every property setting has one part of the inspector", () => {
  assert.equal(Lens.owner("facet"), "map");
  assert.equal(Lens.owner("group"), "describe");
  assert.equal(Lens.owner("orderedPeriod"), "validation");
  assert.equal(Lens.owner("name"), "");
  const all = Object.values(Lens.SETTINGS).flat();
  assert.equal(new Set(all).size, all.length, "a setting in two parts");
  for (const r of ALL) assert.ok(Lens.COLUMNS[r] && Lens.COLUMNS[r].length, "no columns for " + r);
});
