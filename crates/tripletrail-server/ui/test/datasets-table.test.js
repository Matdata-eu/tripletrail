// The Datasets page's table (#1210): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const T = require("../admin/datasets-table.js");

const rows = [
  { d: { name: "rail", title: "Rail", description: "Lines and stations", mode: "read-only" }, s: { triples: 900, lastWrite: "2026-12-01T10:00:00Z" } },
  { d: { name: "Atlas", mode: "read-write" }, s: { triples: 20 } },
  { d: { name: "rinf", alias: true, target: "rail", mode: "read-only" }, s: { triples: 900 } },
  { d: { name: "net10", title: "Power", description: "Substations", mode: "read-write", aliases: ["grid"] }, s: { triples: 5, lastWrite: "2026-12-10T10:00:00Z" } },
];
const names = (list) => list.map((r) => r.d.name);

test("the search finds names, titles, descriptions, aliases and alias targets, every word", () => {
  assert.deepStrictEqual(names(T.filter(rows, "lines", "all")), ["rail"]);
  assert.deepStrictEqual(names(T.filter(rows, "GRID", "all")), ["net10"]);
  assert.deepStrictEqual(names(T.filter(rows, "rail", "all")), ["rail", "rinf"]);
  assert.deepStrictEqual(names(T.filter(rows, "power substations", "all")), ["net10"]);
  assert.deepStrictEqual(names(T.filter(rows, "power rail", "all")), []);
  assert.deepStrictEqual(names(T.filter(rows, "  ", "all")).length, 4);
});

test("the mode filter keeps aliases apart", () => {
  assert.deepStrictEqual(names(T.filter(rows, "", "read-only")), ["rail"]);
  assert.deepStrictEqual(names(T.filter(rows, "", "read-write")), ["Atlas", "net10"]);
  assert.deepStrictEqual(names(T.filter(rows, "", "alias")), ["rinf"]);
});

test("sorting: names naturally and without case, numbers and times, empty values last", () => {
  assert.deepStrictEqual(names(T.sort(rows, "name", 1)), ["Atlas", "net10", "rail", "rinf"]);
  assert.deepStrictEqual(names(T.sort(rows, "triples", 1)), ["net10", "Atlas", "rail", "rinf"]);
  assert.deepStrictEqual(names(T.sort(rows, "triples", -1)), ["rail", "rinf", "Atlas", "net10"]);
  assert.deepStrictEqual(names(T.sort(rows, "lastWrite", -1)), ["net10", "rail", "Atlas", "rinf"]);
  assert.deepStrictEqual(names(T.sort(rows, "description", 1)), ["rail", "net10", "Atlas", "rinf"]);
  assert.deepStrictEqual(names(T.sort(rows, "description", -1)), ["net10", "rail", "Atlas", "rinf"], "empty stays last");
  assert.deepStrictEqual(names(T.sort(rows, "sizeOnDisk", 1)), ["rail", "Atlas", "rinf", "net10"], "all empty: the order given");
});

test("the columns kept in the browser, or the defaults", () => {
  assert.deepStrictEqual(T.shownColumns(null), T.defaults());
  assert.deepStrictEqual(T.shownColumns("not json"), T.defaults());
  assert.deepStrictEqual(T.shownColumns('["location","nope","title"]'), ["title", "location"]);
  assert.deepStrictEqual(T.shownColumns("[]"), []);
  assert.ok(T.defaults().includes("description"));
});
