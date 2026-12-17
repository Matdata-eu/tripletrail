// The Search page's link to the Map page (#1288): which conditions the Map page's filters can say.
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const { mapQuery, featureId } = require("../tools/search-map.js");

const facets = [
  { key: "electrified", values: [] },
  { key: "lengthKm", range: true },
  { key: "line", text: true },
  { key: "maxSpeed", values: [] },
];
const params = (r) => [...new URLSearchParams(r.query)];

test("mapQuery: values, ranges and words become the Map page's filters", () => {
  const r = mapQuery({ where: [
    { any: [{ key: "maxSpeed", op: "is", value: "160" }, { key: "maxSpeed", op: "is", value: "120" }] },
    { key: "lengthKm", op: "between", value: "20..60" },
    { key: "electrified", op: "true" },
    { key: "line", op: "contains", value: "2" },
  ] }, "Section", facets, ["Section", "Station"]);
  assert.deepEqual(params(r), [
    ["Section.maxSpeed", "160"], ["Section.maxSpeed", "120"],
    ["Section.lengthKm.min", "20"], ["Section.lengthKm.max", "60"],
    ["Section.electrified", "true"], ["Section.line.text", "2"],
    ["hide", "Station"],
  ]);
  assert.deepEqual(r.left, []);
});

test("mapQuery: one end of a range, eq, and the map area", () => {
  const r = mapQuery({ where: [{ key: "lengthKm", op: "ge", value: "30" }, { key: "maxSpeed", op: "is", value: "300" }],
    area: [4.3, 50.9, 4.6, 51.3] }, "Section", facets, []);
  assert.deepEqual(params(r), [["Section.lengthKm.min", "30"], ["Section.maxSpeed", "300"],
    ["area", "POLYGON((4.3 50.9, 4.6 50.9, 4.6 51.3, 4.3 51.3, 4.3 50.9))"]]);
});

test("mapQuery: what the Map page cannot say is named, not dropped silently", () => {
  const r = mapQuery({ q: "S0", where: [
    { key: "from", op: "is", value: "https://example.org/rail#BXN", label: "Brussels-North" },
    { key: "lengthKm", op: "gt", value: "5" },
    { key: "line", op: "starts", value: "1" },
    { any: [{ key: "maxSpeed", op: "is", value: "300" }, { key: "electrified", op: "true" }] },
  ] }, "Section", facets, ["Section"]);
  assert.equal(r.query, "");
  assert.deepEqual(r.left, ["from is Brussels-North", "lengthKm gt 5", "line starts 1",
    "maxSpeed is 300 or electrified true", 'the name search "S0"']);
});

test("featureId: the OGC API's feature path of an IRI", () => {
  assert.equal(featureId("https://example.org/rail#S01"), "https%3A%2F%2Fexample.org%2Frail%2523S01");
  assert.equal(featureId("https://x.org/a?b=1%"), "https%3A%2F%2Fx.org%2Fa%253Fb%3D1%2525");
});
