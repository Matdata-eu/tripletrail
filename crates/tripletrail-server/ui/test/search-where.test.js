// The Search page's Where facet (#1669): an area from a link, what is sent, and its sentence.
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const W = require("../tools/search-where.js");
const { mapQuery } = require("../tools/search-map.js");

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
