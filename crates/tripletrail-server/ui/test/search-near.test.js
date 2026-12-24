// The Search page's near another class (#1678): what a link may hold, its sentence and errors.
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const N = require("../tools/search-near.js");
const { mapQuery } = require("../tools/search-map.js");

test("read: a class, a distance and its conditions, and nothing the server would refuse", () => {
  const where = [{ key: "status", op: "is", value: "open" }];
  assert.deepEqual(N.read({ class: "Crossing", dist: 50, where, other: 1 }), { class: "Crossing", dist: 50, where });
  assert.deepEqual(N.read({ class: "Crossing", dist: "0" }), { class: "Crossing", dist: 0, where: [] });
  for (const bad of [null, undefined, "Crossing", [], {}, { class: "Crossing" }, { class: "", dist: 5 }, { class: "Crossing", dist: -1 },
    { class: "Crossing", dist: 2e6 }, { class: "Crossing", dist: "far" }, { class: 3, dist: 5 }]) {
    assert.equal(N.read(bad), undefined, JSON.stringify(bad));
  }
});

test("sentence: reads as one, with the other class's conditions", () => {
  const near = { class: "x", dist: 50, where: [] };
  assert.equal(N.sentence(near, "Level crossing", false, ["Status is open"]), "within 50 m of a level crossing whose status is open");
  assert.equal(N.sentence(near, "Level crossing", false, ["Status is open", "Tracks ≥ 2"]), "within 50 m of a level crossing whose status is open and tracks ≥ 2");
  assert.equal(N.sentence({ ...near, dist: 1500 }, "Operational point", false, []), "within 1.5 km of an operational point");
  assert.equal(N.sentence(near, "Station", true, []), "within 50 m of another station");
  assert.equal(N.sentence(near, "OP", false, []), "within 50 m of an OP");
  assert.equal(N.sentence(near, "LevelCrossing", false, []), "within 50 m of a LevelCrossing");
});

test("wrong: only the errors about the other class", () => {
  const near = { class: "x", dist: 50, where: [] };
  assert.match(N.wrong({ status: 400, message: "near: no class x to search" }, near, "Crossing"), /no Crossing to be near/);
  assert.match(N.wrong({ status: 503, message: "The search finds more resources near another than its memory holds (9): give a smaller dist, or an area" }, near, "Crossing"), /near a crossing to list them: give a smaller distance/);
  assert.equal(N.wrong({ status: 503, message: "timeout" }, near, "Crossing"), null);
  assert.equal(N.wrong({ status: 400, message: "near: no class x to search" }, undefined, ""), null);
});

test("the Map page's link names what it cannot filter by", () => {
  assert.deepEqual(mapQuery({ where: [], nearSaid: "within 50 m of a crossing" }, [{ id: "Station", facets: [] }], []).left, ["within 50 m of a crossing"]);
});
