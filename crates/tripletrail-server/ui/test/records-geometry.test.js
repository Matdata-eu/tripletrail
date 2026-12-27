// The Records form's geometry helpers (#1156): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const g = require("../admin/records-geometry.js");

test("WKT is read as GeoJSON and written back", () => {
  for (const wkt of [
    "POINT (4.35 50.85)",
    "LINESTRING (4 50, 4.5 50.5, 5 51)",
    "POLYGON ((4 50, 5 50, 5 51, 4 50), (4.2 50.2, 4.4 50.2, 4.4 50.4, 4.2 50.2))",
    "MULTIPOINT ((4 50), (5 51))",
    "MULTILINESTRING ((4 50, 5 51), (6 52, 7 53))",
    "MULTIPOLYGON (((4 50, 5 50, 5 51, 4 50)), ((6 50, 7 50, 7 51, 6 50)))",
    "GEOMETRYCOLLECTION (POINT (4 50), LINESTRING (4 50, 5 51))",
  ]) assert.strictEqual(g.toWkt(g.parseWkt(wkt)), wkt);
  assert.deepStrictEqual(g.parseWkt("point(1 2)"), { type: "Point", coordinates: [1, 2] });
  assert.deepStrictEqual(g.parseWkt("MULTIPOINT (1 2, 3 4)").coordinates, [[1, 2], [3, 4]]);
  assert.deepStrictEqual(g.parseWkt("POINT Z (1 2 3)").coordinates, [1, 2, 3]);
  assert.deepStrictEqual(g.parseWkt("<http://www.opengis.net/def/crs/OGC/1.3/CRS84> POINT (1 2)").coordinates, [1, 2]);
  assert.strictEqual(g.parseWkt("  "), null);
  assert.strictEqual(g.parseWkt("POINT EMPTY"), null);
  assert.strictEqual(g.toWkt({ type: "Point", coordinates: [4.123456789, 50.1] }), "POINT (4.1234568 50.1)");
});

test("WKT that cannot be read says why", () => {
  const says = (wkt, re) => assert.throws(() => g.parseWkt(wkt), re);
  says("CIRCLE (1 2)", /CIRCLE is no geometry type/);
  says("POINT (1)", /Expected a number at character 9/);
  says("POINT (1 2", /Expected "\)"/);
  says("POINT (1 2) x", /Unexpected text/);
  says("POLYGON ((0 0, 1 0, 1 1, 0 1))", /end where it starts/);
  says("POLYGON ((0 0, 1 0, 0 0))", /4 positions or more/);
  says("LINESTRING (1 2)", /2 positions or more/);
  says("POINT (150000 170000)", /not a longitude and latitude/);
  says("<http://www.opengis.net/def/crs/EPSG/0/31370> POINT (1 2)", /WGS 84.*keeps the CRS/);
});

test("parts, joined again, and the bounding box", () => {
  const m = g.parseWkt("MULTIPOLYGON (((4 50, 5 50, 5 51, 4 50)), ((6 50, 7 50, 7 52, 6 50)))");
  const ps = g.parts(m);
  assert.strictEqual(ps.length, 2);
  assert.ok(g.same(g.joined(ps), m));
  assert.deepStrictEqual(g.joined([ps[0]]), ps[0]);
  assert.strictEqual(g.joined([]), null);
  assert.strictEqual(g.joined([ps[0], { type: "Point", coordinates: [1, 2] }]).type, "GeometryCollection");
  assert.deepStrictEqual(g.bbox(m), [4, 50, 7, 52]);
  assert.strictEqual(g.bbox(null), null);
});

test("the drawer's small map draws the geometries in their box, north up (#1260)", () => {
  // A line from south-west to north-east fills the picture's height, centred across.
  const [line] = g.outline([g.parseWkt("LINESTRING (4 50, 4.1 50.1)")], 400, 140, 10);
  assert.strictEqual(line.kind, "line");
  const pts = line.d.match(/-?[\d.]+ -?[\d.]+/g).map((p) => p.split(" ").map(Number));
  assert.strictEqual(pts[0][1], 130); // the south end at the bottom
  assert.strictEqual(pts[1][1], 10); // the north end at the top
  assert.ok(pts[0][0] < pts[1][0]);
  assert.ok(Math.abs((pts[0][0] + pts[1][0]) / 2 - 200) < 0.2, "centred across");
  // A point alone is in the middle; a polygon is a closed area; nothing is nothing.
  assert.deepStrictEqual(g.outline([g.parseWkt("POINT (4 50)")], 400, 140, 10), [{ kind: "point", x: 200, y: 70 }]);
  const parts = g.outline([g.parseWkt("POLYGON ((4 50, 5 50, 5 51, 4 50))"), g.parseWkt("POINT (4.5 50.5)")], 400, 140, 10);
  assert.deepStrictEqual(parts.map((p) => p.kind), ["area", "point"]);
  assert.match(parts[0].d, /^M.* Z$/);
  assert.deepStrictEqual(g.outline([], 400, 140, 10), []);
});

test("a WKT in the CRS the geometry is stored in, digit for digit (#2220)", () => {
  const grid = "http://www.opengis.net/def/crs/EPSG/0/31370";
  const point = { type: "Point", coordinates: [147500.123456789, 219010] };
  assert.deepStrictEqual(g.readIn("POINT (147500.123456789 219010)", grid, true), { stored: true, geometry: point });
  // A CRS before the text says which it is, whatever was chosen.
  assert.deepStrictEqual(g.readIn(`<${grid}> POINT(147500.123456789 219010)`, grid, false), { stored: true, geometry: point });
  assert.deepStrictEqual(g.readIn("SRID=31370;POINT(147500.123456789 219010)", grid, false), { stored: true, geometry: point });
  const lonLat = { type: "Point", coordinates: [4.33, 51.28] };
  for (const text of ["<http://www.opengis.net/def/crs/OGC/1.3/CRS84> POINT (4.33 51.28)", "SRID=4326;POINT(4.33 51.28)"]) {
    assert.deepStrictEqual(g.readIn(text, grid, true), { stored: false, geometry: lonLat });
  }
  assert.deepStrictEqual(g.readIn("POINT (4.33 51.28)", grid, false), { stored: false, geometry: lonLat });
  assert.deepStrictEqual(g.readIn("", grid, true), { stored: true, geometry: null });
  // Any other: the message names the two.
  assert.throws(() => g.readIn("SRID=28992;POINT(1 2)", grid, true), /EPSG:31370.*WGS 84.*not in EPSG:28992/);
  assert.throws(() => g.readIn("<http://www.opengis.net/def/crs/EPSG/0/28992> POINT(1 2)", grid, false), /not in EPSG:28992/);
  for (const wkt of [
    "POINT (147500.123456789 219010)",
    "LINESTRING (147295.55079254962 219015.4225752037, 1 2 3)",
    "POLYGON ((0 0, 10.5 0, 10.5 10, 0 0), (1 1, 2 1, 2 2, 1 1))",
    "GEOMETRYCOLLECTION (POINT (4 50), LINESTRING (4 50, 5 51))",
  ]) assert.strictEqual(g.exactWkt(g.readIn(wkt, grid, true).geometry), wkt);
  assert.strictEqual(g.exactWkt(null), "");
});
