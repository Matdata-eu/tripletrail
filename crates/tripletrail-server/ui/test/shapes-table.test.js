// The Shapes Table's pure parts (#1227): views and their columns, filtering, sorting, and
// switching a reader on or off.
"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const T = require("../admin/shapes-table.js");

test("every view starts with the shape, and a reader's view has whether it reads it", () => {
  for (const [view] of T.VIEWS) {
    const keys = T.columns(view).map((c) => c.key);
    assert.deepEqual(keys.slice(0, 3), ["shape", "layer", "instances"]);
    assert.equal(keys.includes("reads"), view !== "all", view);
  }
  assert.deepEqual(T.columns("map").map((c) => c.key), ["shape", "layer", "instances", "reads", "name", "color", "minZoom", "mergeBelow", "drawOrder"]);
  assert.deepEqual(T.columns("nope"), T.columns("all"));
  assert.equal(T.isView("search"), true);
  assert.equal(T.isView("nope"), false);
});

test("a value as text", () => {
  assert.equal(T.text(null), "");
  assert.equal(T.text(["map", "search"]), "map, search");
  assert.equal(T.text(true), "yes");
  assert.equal(T.text(false), "no");
  assert.equal(T.text(12), "12");
});

test("filters keep the rows whose cells hold every text, in any case", () => {
  const rows = [{ name: "Station", key: "st" }, { name: "Section", key: "sec" }, { name: "Signal", key: "" }];
  const textOf = (r, k) => T.text(r[k]);
  assert.deepEqual(T.filter(rows, { name: "s" }, textOf).length, 3);
  assert.deepEqual(T.filter(rows, { name: "SECT" }, textOf).map((r) => r.name), ["Section"]);
  assert.deepEqual(T.filter(rows, { name: "s", key: "st" }, textOf).map((r) => r.name), ["Station"]);
  assert.deepEqual(T.filter(rows, { name: "  " }, textOf), rows);
});

test("sorting: numbers as numbers, text with its numbers, nothing last both ways", () => {
  const rows = [{ v: 10 }, { v: null }, { v: 9 }, { v: 100 }];
  const valueOf = (r) => r.v;
  assert.deepEqual(T.sort(rows, "v", "asc", valueOf).map((r) => r.v), [9, 10, 100, null]);
  assert.deepEqual(T.sort(rows, "v", "desc", valueOf).map((r) => r.v), [100, 10, 9, null]);
  const names = [{ v: "Track 10" }, { v: "track 9" }, { v: "" }, { v: "Abc" }];
  assert.deepEqual(T.sort(names, "v", "asc", valueOf).map((r) => r.v), ["Abc", "track 9", "Track 10", ""]);
  assert.equal(T.sort(rows, null, "asc", valueOf), rows);
});

test("switching a reader off hides the shape from it; on shows it again", () => {
  assert.deepEqual(T.toggleReader([], [], "map", false), { hiddenFrom: ["map"], onlyFor: [] });
  assert.deepEqual(T.toggleReader(["map", "ai"], [], "map", true), { hiddenFrom: ["ai"], onlyFor: [] });
  // Only for some readers: on adds the reader there, off keeps the list (empty would be all).
  assert.deepEqual(T.toggleReader([], ["search"], "map", true), { hiddenFrom: [], onlyFor: ["search", "map"] });
  assert.deepEqual(T.toggleReader([], ["search"], "search", false), { hiddenFrom: ["search"], onlyFor: ["search"] });
});
