// The Search page's link to the Map page (#1288): which conditions the Map page's filters can say.
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const { mapQuery, leftNote, layersNote, typesQuery, featureId, viewBox, boxWkt } = require("../tools/search-map.js");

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
  ] }, [{ id: "Section", facets }], ["Section", "Station"]);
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
    area: [4.3, 50.9, 4.6, 51.3] }, [{ id: "Section", facets }], []);
  assert.deepEqual(params(r), [["Section.lengthKm.min", "30"], ["Section.maxSpeed", "300"],
    ["area", "POLYGON((4.3 50.9, 4.6 50.9, 4.6 51.3, 4.3 51.3, 4.3 50.9))"]]);
});

test("mapQuery: what the Map page cannot say is named, not dropped silently", () => {
  const r = mapQuery({ q: "S0", where: [
    { key: "from", op: "is", value: "https://example.org/rail#BXN", label: "Brussels-North" },
    { key: "lengthKm", op: "gt", value: "5" },
    { key: "line", op: "starts", value: "1" },
    { any: [{ key: "maxSpeed", op: "is", value: "300" }, { key: "electrified", op: "true" }] },
  ] }, [{ id: "Section", facets }], ["Section"]);
  assert.equal(r.query, "");
  assert.deepEqual(r.left, ["from is Brussels-North", "lengthKm gt 5", "line starts 1",
    "maxSpeed is 300 or electrified true", 'the name search "S0"']);
});

test("featureId: the OGC API's feature path of an IRI", () => {
  assert.equal(featureId("https://example.org/rail#S01"), "https%3A%2F%2Fexample.org%2Frail%2523S01");
  assert.equal(featureId("https://x.org/a?b=1%"), "https%3A%2F%2Fx.org%2Fa%253Fb%3D1%2525");
});

test("leftNote: says the Map page shows more, then what it can't filter by (#1380)", () => {
  assert.equal(leftNote([]), "");
  assert.equal(leftNote(["from is Brussels-South or from is Mechelen"]),
    "The Map page can't filter by this, so it shows more: from is Brussels-South or from is Mechelen");
  assert.equal(leftNote(["from is Mechelen", 'the name search "S0"']),
    `The Map page can't filter by these, so it shows more: from is Mechelen; the name search "S0"`);
  assert.doesNotMatch(leftNote(["x is 1"]), /^Without/);
});

test("viewBox: the view as a box, across the antimeridian and past a whole turn", () => {
  assert.deepEqual(viewBox([4.1234567, 50, 5, 51]), [4.12346, 50, 5, 51]);
  assert.deepEqual(viewBox([179.5, -18, 181, -16]), [179.5, -18, -179, -16]);
  assert.deepEqual(viewBox([-181, -18, -179.5, -16]), [179, -18, -179.5, -16]);
  assert.deepEqual(viewBox([170, 0, 180, 1]), [170, 0, 180, 1]);
  assert.deepEqual(viewBox([364, 50, 365, 51]), [4, 50, 5, 51]);
  assert.deepEqual(viewBox([-300, -95, 300, 95]), [-180, -90, 180, 90]);
});

test("a box across the antimeridian: two polygons for the Map page, one to draw", () => {
  const { query } = mapQuery({ where: [], area: [179, -18, -179, -16] }, "Buoy", [], []);
  assert.equal(new URLSearchParams(query).get("area"),
    "MULTIPOLYGON(((179 -18, 180 -18, 180 -16, 179 -16, 179 -18)), ((-180 -18, -179 -18, -179 -16, -180 -16, -180 -18)))");
  assert.equal(boxWkt([179, -18, -179, -16]), "POLYGON((179 -18, 181 -18, 181 -16, 179 -16, 179 -18))");
});

test("mapQuery: a class shown by the layers of its narrower classes (#1728)", () => {
  const r = mapQuery({ where: [{ key: "maxSpeed", op: "is", value: "160" }, { key: "lengthKm", op: "ge", value: "30" }] },
    [{ id: "Main", facets }, { id: "Local", facets: [{ key: "maxSpeed", values: [] }] }], ["Local", "Main", "Station"]);
  // Each layer gets the filters it has; a condition that one of them lacks is named.
  assert.deepEqual(params(r), [["Main.maxSpeed", "160"], ["Local.maxSpeed", "160"], ["Main.lengthKm.min", "30"], ["hide", "Station"]]);
  assert.deepEqual(r.left, ["lengthKm ge 30"]);
});

test("layersNote and typesQuery: which layers show a class without its own (#1728)", () => {
  assert.equal(layersNote("Road", []), "The Map page has no layer for Road.");
  assert.equal(layersNote("Road", ["Motorway"]), "The Map page shows Road as Motorway.");
  assert.equal(layersNote("Road", ["A", "B", "C"]), "The Map page shows Road as A, B and C.");
  assert.equal(layersNote("Road", ["A", "B", "C", "D"]), "The Map page shows Road as A, B and 2 more.");
  assert.equal(typesQuery("https://x.org/Road"), "SELECT DISTINCT ?type WHERE { ?s a <https://x.org/Road> ; a ?type }");
  assert.equal(typesQuery("https://x.org/a> b"), null);
});
