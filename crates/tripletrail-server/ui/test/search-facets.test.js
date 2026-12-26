// The Search page's facets (#1266): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const F = require("../tools/search-facets.js");

const from = { key: "from", kind: "reference" };
const line = { key: "line", kind: "text" };
const speed = { key: "maxSpeed", kind: "number" };
const year = { key: "year", kind: "year" };
const opened = { key: "opened", kind: "date" };
const elec = { key: "electrified", kind: "boolean" };
const geom = { key: "geometry", kind: "geometry" };

test("each kind of property gets its kind of facet", () => {
  assert.deepStrictEqual([from, line, speed, year, opened, elec, geom].map(F.facetKind), ["values", "values", "range", "range", "range", "values", null]);
});

test("ticks become an `is`, an `any` group of them, or `missing`, in the place of the facet's condition", () => {
  const m = { class: "Section", where: [{ key: "line", op: "contains", value: "2" }, { key: "from", op: "is", value: "urn:a", label: "A" }] };
  assert.deepStrictEqual([...F.ticked(m, from)], [["urn:a", "A"]]);
  F.setTicked(m, from, new Map([["urn:a", "A"], ["urn:b", "B"], [F.MISSING, null]]));
  assert.deepStrictEqual(m.where[1], { any: [{ key: "from", op: "is", value: "urn:a", label: "A" }, { key: "from", op: "is", value: "urn:b", label: "B" }, { key: "from", op: "missing" }] });
  assert.deepStrictEqual(m.where[0], { key: "line", op: "contains", value: "2" }, "a condition no facet shows stays");
  assert.deepStrictEqual(F.owned(m, line), []);
  F.setTicked(m, from, new Map());
  assert.deepStrictEqual(m.where, [{ key: "line", op: "contains", value: "2" }]);
  F.setTicked(m, elec, new Map([["true", null]]));
  assert.deepStrictEqual(m.where[1], { key: "electrified", op: "true" });
});

test("durations and clock times are filtered from and to, as numbers are (#2266)", () => {
  const xsd = "http://www.w3.org/2001/XMLSchema#";
  const at = { key: "at", title: "At", kind: "text", datatype: xsd + "dayTimeDuration" };
  const opens = { key: "opens", title: "Opens", kind: "text", datatype: xsd + "time" };
  assert.strictEqual(F.facetKind(at), "range");
  assert.strictEqual(F.measured(opens), "07:30");
  assert.strictEqual(F.measured({ key: "name", kind: "text", datatype: xsd + "string" }), null);
  const m = { class: "Dep", where: [] };
  F.setRange(m, at, "PT24H", "");
  F.setRange(m, opens, "07:30", "09:00");
  assert.deepStrictEqual(m.where, [{ key: "at", op: "ge", value: "PT24H" }, { key: "opens", op: "between", value: "07:30..09:00" }]);
  assert.deepStrictEqual(F.range(m, opens), { from: "07:30", to: "09:00" });
});

test("number ranges are between, ge or le; date ranges are from and until (#2215)", () => {
  const m = { class: "Section", where: [] };
  F.setRange(m, speed, "120", "250");
  assert.deepStrictEqual(m.where, [{ key: "maxSpeed", op: "between", value: "120..250" }]);
  assert.deepStrictEqual(F.range(m, speed), { from: "120", to: "250" });
  F.setRange(m, speed, "", "200");
  assert.deepStrictEqual(m.where, [{ key: "maxSpeed", op: "le", value: "200" }]);
  F.setRange(m, opened, "2020-01-01", "2024-01-01");
  assert.deepStrictEqual(m.where.slice(1), [{ key: "opened", op: "from", value: "2020-01-01" }, { key: "opened", op: "until", value: "2024-01-01" }]);
  assert.deepStrictEqual(F.range(m, opened), { from: "2020-01-01", to: "2024-01-01" });
  F.setRange(m, speed, "", "");
  F.setRange(m, opened, "", "");
  assert.deepStrictEqual(m.where, []);
});

test("conditions of an old link no facet can show stay other conditions", () => {
  const m = { class: "Section", where: [
    { key: "maxSpeed", op: "gt", value: "200" },
    { any: [{ key: "from", op: "is", value: "urn:a" }, { key: "maxSpeed", op: "eq", value: "300" }] },
    { key: "from", op: "is", value: "urn:b" },
    { key: "from", op: "is", value: "urn:c" },
  ] };
  const c = { properties: [from, speed] };
  assert.deepStrictEqual(m.where.map((_, i) => F.shownByFacet(m, c, i)), [false, false, true, false]);
  // The facet writes its own condition and leaves the second one of the same key alone.
  F.setTicked(m, from, new Map([["urn:d", null]]));
  assert.deepStrictEqual(m.where.slice(2), [{ key: "from", op: "is", value: "urn:d" }, { key: "from", op: "is", value: "urn:c" }]);
});

test("a class with a geometry is filtered by its type, length and area too", () => {
  const c = { geometry: true, properties: [from, geom] };
  assert.deepStrictEqual(F.filters(c).map((p) => p.key), ["@geometry", "@length", "@area", "from"]);
  assert.deepStrictEqual(F.filters({ properties: [from] }), [from]);
  const m = { class: "Section", where: [{ key: "@geometry", op: "missing" }, { key: "@length", op: "ge", value: "100" }, { key: "@area", op: "gt", value: "5" }] };
  assert.deepStrictEqual(m.where.map((_, i) => F.shownByFacet(m, c, i)), [true, true, false]);
  assert.deepStrictEqual([...F.ticked(m, F.GEOMETRY)], [[F.MISSING, null]]);
  assert.deepStrictEqual(F.range(m, F.LENGTH), { from: "100", to: "" });
});

test("only lines have a length and only polygons an area", () => {
  const keys = (...types) => F.measuresOf(types).map((p) => p.key);
  assert.deepStrictEqual(keys("Point", "MultiPoint"), []);
  assert.deepStrictEqual(keys("Point", "MultiLineString"), ["@length"]);
  assert.deepStrictEqual(keys("Polygon"), ["@area"]);
  assert.deepStrictEqual(keys("LineString", "MultiPolygon"), ["@length", "@area"]);
});
