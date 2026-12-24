// What the Search page's results are sorted by (#1679): from a link, back when the area is gone,
// the menu's choices, and how a distance reads.
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const S = require("../tools/search-sort.js");

const AREA = [4.3, 50.8, 4.4, 50.9];
const KM = { key: "lengthKm", desc: true };
const NEAREST = { distance: "area", desc: false };

test("read: a key or a distance, and nothing the server would refuse", () => {
  assert.deepEqual(S.read({ key: "lengthKm", desc: true, other: 1 }), KM);
  assert.deepEqual(S.read({ distance: "area" }), NEAREST);
  assert.deepEqual(S.read({ distance: "near", desc: true }), { distance: "near", desc: true });
  for (const bad of [null, undefined, "lengthKm", {}, { key: 1 }, { distance: "place" }]) assert.equal(S.read(bad), undefined, JSON.stringify(bad));
});

test("fit: without what it measures to, the sort before it is back, if its column still is", () => {
  const model = { where: [], show: ["lengthKm"], sort: NEAREST };
  assert.equal(S.fit({ ...model, area: AREA }, KM), NEAREST);
  assert.equal(S.fit(model, KM), KM);
  assert.equal(S.fit({ ...model, near: { class: "Station", dist: 50 } }, KM), KM);
  assert.equal(S.fit({ ...model, show: [] }, KM), undefined);
  assert.equal(S.fit({ ...model, show: [], where: [{ any: [{ key: "lengthKm" }, { key: "x" }] }] }, KM), KM);
  assert.equal(S.fit(model, undefined), undefined);
  assert.equal(S.fit({ ...model, sort: KM }, undefined), KM);
});

test("choices: the name, the columns, and the nearest once there is a place or another class", () => {
  const columns = [{ key: "lengthKm", title: "Length" }];
  const say = (model) => S.choices(model, columns).map((x) => (x.on ? "*" : "") + x.title);
  assert.deepEqual(say({}), ["*Name", "Length"]);
  assert.deepEqual(say({ area: AREA }), ["*Name", "Length", "Nearest first"]);
  assert.deepEqual(say({ area: AREA, sort: NEAREST }), ["Name", "Length", "*Nearest first"]);
  assert.deepEqual(say({ area: AREA, sort: { ...NEAREST, desc: true } }), ["Name", "Length", "Nearest first", "*Farthest first"]);
  assert.deepEqual(say({ sort: KM }), ["Name", "Length", "*Length, descending"]);
  assert.deepEqual(say({ area: AREA, near: {}, sort: { distance: "near", desc: false } }),
    ["Name", "Length", "Nearest to the place first", "*Nearest to the other class first"]);
});

test("distance: metres below a kilometre, kilometres above", () => {
  assert.deepEqual([0, 0.4, 349.6, 999.4, 999.6, 1254, 12440, 124400, 1240000].map(S.distance),
    ["0 m", "0 m", "350 m", "999 m", "1 km", "1.25 km", "12.4 km", "124 km", "1,240 km"]);
});
