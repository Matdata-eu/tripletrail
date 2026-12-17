// The Map page's overview (#1214): its box, WKT, CSV and summary. `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const m = require("../tools/map-overview.js");

test("the view is a bbox widened to 5 decimals and clamped, none for the whole world", () => {
  assert.strictEqual(m.bboxOf(4.300001, 50.8, 4.4, 50.880001), "4.3,50.8,4.4,50.88001");
  assert.strictEqual(m.bboxOf(-200, -95, 200, 95), null);
  assert.strictEqual(m.bboxOf(-190, 10, 20, 30), "-180,10,20,30");
  assert.strictEqual(m.bboxOf(170, 10, 190, 30), "170,10,180,30");
});

test("every GeoJSON geometry has its WKT", () => {
  assert.strictEqual(m.wkt({ type: "Point", coordinates: [4.3357, 50.8355] }), "POINT(4.3357 50.8355)");
  assert.strictEqual(m.wkt({ type: "LineString", coordinates: [[0, 0], [1, 1]] }), "LINESTRING(0 0, 1 1)");
  assert.strictEqual(m.wkt({ type: "MultiPolygon", coordinates: [[[[0, 0], [1, 0], [1, 1], [0, 0]]]] }), "MULTIPOLYGON(((0 0, 1 0, 1 1, 0 0)))");
  assert.strictEqual(m.wkt({ type: "GeometryCollection", geometries: [{ type: "MultiPoint", coordinates: [[1, 2]] }] }), "GEOMETRYCOLLECTION(MULTIPOINT((1 2)))");
  assert.strictEqual(m.wkt(null), "");
});

test("the CSV has a column per property, quotes what it must and defuses formulas", () => {
  const rows = [
    { layer: "Station", feature: { id: "ex:A", geometry: { type: "Point", coordinates: [1, 2] }, properties: { label: "A, \"one\"", code: "=1+1" } } },
    { layer: "Section", feature: { id: "ex:S", geometry: null, properties: { label: "S", km: -3.5, tags: ["x", "y"] } } },
  ];
  assert.strictEqual(m.toCsv(rows),
    "layer,id,label,code,km,tags,geometry\r\n" +
    "Station,ex:A,\"A, \"\"one\"\"\",'=1+1,,,POINT(1 2)\r\n" +
    "Section,ex:S,S,,-3.5,x | y,\r\n");
  const fc = m.toGeoJson(rows);
  assert.strictEqual(fc.type, "FeatureCollection");
  assert.deepStrictEqual(fc.features[1].properties, { layer: "Section", label: "S", km: -3.5, tags: ["x", "y"] });
});

test("a layer's summary keeps value and number facets, not text ones", () => {
  const s = m.summary({ features: 3, facets: [
    { key: "label", text: true },
    { key: "etcs", title: "ETCS level", more: false, values: [{ value: "1", label: null, count: 2 }, { value: "2", label: null, count: 1 }, { value: "3", count: 0 }] },
    { key: "speed", range: true, min: 120, max: 160 },
  ] });
  assert.strictEqual(s.features, 3);
  assert.deepStrictEqual(s.facets.map((f) => f.key), ["etcs", "speed"]);
  assert.deepStrictEqual(s.facets[0].values, [{ value: "1", label: "1", count: 2 }, { value: "2", label: "2", count: 1 }]);
  assert.strictEqual(s.facets[0].more, 0);
  assert.deepStrictEqual(m.summary({ counted: false, error: "too big", facets: [] }), { features: null, error: "too big", facets: [] });
});
