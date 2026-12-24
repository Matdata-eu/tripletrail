// The Search page's Where facet (#1669): an area from a link, what is sent, and its sentence.
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const W = require("../tools/search-where.js");
const { mapQuery, boxWkt, boxOf } = require("../tools/search-map.js");

const BXS = "https://example.org/rail#BXS";
const BOX = [4.3, 50.8, 4.4, 50.9];

test("read: a box, a place with a relation, and nothing the server would refuse", () => {
  assert.deepEqual(W.read(BOX), BOX);
  assert.deepEqual(W.read({ geometry: BXS }), { geometry: BXS, rel: "intersects" });
  assert.deepEqual(W.read({ geometry: BXS, rel: "dwithin", dist: 50, label: "Brussels-South", other: 1 }),
    { geometry: BXS, rel: "dwithin", dist: 50, label: "Brussels-South" });
  // A box its results meet is written the way it always was.
  assert.deepEqual(W.read({ geometry: BOX, rel: "intersects" }), BOX);
  for (const bad of [null, undefined, "4,50,5,51", [1, 2, 3], [1, 2, 3, "x"], {}, { geometry: " " }, { geometry: BXS, rel: "near" },
    { geometry: BXS, rel: "dwithin" }, { geometry: BXS, rel: "dwithin", dist: -1 }, { geometry: BXS, rel: "dwithin", dist: 2e6 }]) {
    assert.equal(W.read(bad), undefined, JSON.stringify(bad));
  }
});

test("sent: the label stays on the page", () => {
  assert.deepEqual(W.sent({ geometry: BXS, rel: "within", label: "Brussels-South" }), { geometry: BXS, rel: "within" });
  assert.deepEqual(W.sent(BOX), BOX);
  assert.equal(W.sent(undefined), undefined);
});

test("sentence: every relation reads as one", () => {
  const say = (rel, dist) => W.sentence(W.make(BXS, rel, dist, "Brussels-South"));
  assert.deepEqual(W.RELATIONS.map(([r]) => say(r, 50)), ["meets Brussels-South", "inside Brussels-South", "within 50 m of Brussels-South",
    "contains Brussels-South", "touches Brussels-South", "crosses Brussels-South", "overlaps Brussels-South", "outside Brussels-South"]);
  assert.equal(say("dwithin", 1500), "within 1.5 km of Brussels-South");
  assert.equal(W.sentence({ geometry: BXS, rel: "intersects" }), "meets BXS");
  assert.equal(W.sentence(BOX), "In the map area");
  assert.equal(W.sentence(W.make(BOX, "disjoint")), "outside the map area");
});

test("the Map page's link carries the area, its relation and distance", () => {
  const q = (area) => Object.fromEntries(new URLSearchParams(mapQuery({ where: [], area }, "Station", [], []).query));
  assert.deepEqual(q({ geometry: BXS, rel: "dwithin", dist: 50 }), { area: BXS, rel: "dwithin", dist: "50" });
  assert.deepEqual(q({ geometry: BXS, rel: "intersects" }), { area: BXS });
  assert.deepEqual(q({ geometry: [1, 2, 3, 4], rel: "within" }), { area: "POLYGON((1 2, 3 2, 3 4, 1 4, 1 2))", rel: "within" });
});

test("a typed point becomes WKT, or says which number is wrong", () => {
  assert.equal(W.pointWkt("4.3357", " 50,8355 "), "POINT(4.3357 50.8355)");
  assert.throws(() => W.pointWkt("", "50"), /longitude from -180 to 180/);
  assert.throws(() => W.pointWkt("4", "91"), /latitude from -90 to 90/);
  assert.throws(() => W.pointWkt("east", "50"), /longitude/);
  assert.equal(W.sentence(W.make("POINT(-4.3 -50.8)", "dwithin", 250)), "within 250 m of 50.8° S, 4.3° W");
});

test("the way an area was given", () => {
  assert.equal(W.wayOf(BOX), "place");
  assert.equal(W.wayOf({ geometry: BXS, rel: "within" }), "place");
  assert.equal(W.wayOf({ geometry: "POINT(4 50)", rel: "dwithin", dist: 5 }), "point");
  assert.equal(W.wayOf({ geometry: W.pointWkt("1e-7", "50"), rel: "dwithin", dist: 5 }), "point");
  assert.equal(W.wayOf({ geometry: "POINT(4 50)", rel: "intersects" }), "geometry");
  assert.equal(W.wayOf({ geometry: "LINESTRING(4 50, 5 51)", rel: "dwithin", dist: 5 }), "geometry");
});

test("pasted: WKT as it is, GeoJSON as WKT, and what is wrong with neither", () => {
  assert.equal(W.pasted(" POINT(4 50) "), "POINT(4 50)");
  const lambert = "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)";
  assert.equal(W.pasted(lambert), lambert);
  const point = { type: "Point", coordinates: [4, 50] };
  const feature = { type: "Feature", properties: {}, geometry: point };
  assert.equal(W.pasted(JSON.stringify(point)), "POINT (4 50)");
  assert.equal(W.pasted(JSON.stringify(feature)), "POINT (4 50)");
  assert.equal(W.pasted(JSON.stringify({ type: "FeatureCollection", features: [feature, feature] })), "GEOMETRYCOLLECTION (POINT (4 50), POINT (4 50))");
  const says = (text, re) => assert.throws(() => W.pasted(text), re);
  says("", /Paste a geometry/);
  says("{oops", /no valid JSON/);
  says('{"type":"Topology"}', /no geometry/);
  says('{"type":"Point","coordinates":7}', /no coordinates to read/);
  says('{"type":"Point","coordinates":["a","b"]}', /Expected a number/);
  says('{"type":"FeatureCollection","features":[]}', /no geometry/);
  says('{"type":"Point","coordinates":[150000,170000]}', /not a longitude and latitude/);
  says("POINT EMPTY", /empty/);
  says("CIRCLE(1 2)", /CIRCLE is no geometry type/);
  says("LINESTRING(" + Array.from({ length: 30000 }, (_, i) => "4." + i + " 50").join(", ") + ")", /too long: at most 200,000 bytes/);
});

test("the map's tools: another relation keeps the box or the place, a drawing replaces it", () => {
  const box = W.toTools(BOX, boxWkt);
  assert.equal(box.area, "POLYGON((4.3 50.8, 4.4 50.8, 4.4 50.9, 4.3 50.9, 4.3 50.8))");
  assert.deepEqual(W.fromTools({ area: box.area, rel: "within" }, BOX, boxWkt), { geometry: BOX, rel: "within" });
  const place = { geometry: BXS, rel: "within", label: "Brussels-South" };
  assert.deepEqual(W.fromTools({ area: BXS, rel: "dwithin", dist: 50 }, place, boxWkt), { geometry: BXS, rel: "dwithin", dist: 50, label: "Brussels-South" });
  assert.deepEqual(W.fromTools({ area: "POINT(4 50)", rel: "dwithin", dist: 9 }, place, boxWkt), { geometry: "POINT(4 50)", rel: "dwithin", dist: 9 });
  assert.equal(W.fromTools(null, place, boxWkt), undefined);
  assert.equal(W.toTools(undefined, boxWkt), null);
});

test("to the Map page and back: each area comes back as it went", () => {
  const map = (area) => {
    const q = new URLSearchParams(mapQuery({ where: [], area: W.sent(area), areaLabel: area.label }, "Station", [], []).query);
    return { area: q.get("area"), rel: q.get("rel") || "intersects", dist: Number(q.get("dist")), label: q.get("area-label") || undefined };
  };
  for (const area of [BOX, [179, -18, -179, -16], { geometry: BOX, rel: "within" },
    { geometry: BXS, rel: "dwithin", dist: 50, label: "Brussels-South" }, { geometry: BXS, rel: "within" },
    { geometry: "POLYGON((4 50, 5 50, 5 51, 4 50))", rel: "disjoint" }, { geometry: "POINT(4 50)", rel: "dwithin", dist: 1000 }]) {
    assert.deepEqual(W.fromMap(map(area), boxOf), area);
  }
  assert.equal(W.fromMap({ area: "layer:Station", rel: "intersects" }, boxOf), undefined);
  assert.equal(W.fromMap(null, boxOf), undefined);
});
