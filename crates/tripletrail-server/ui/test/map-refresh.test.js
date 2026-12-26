// The parts of the Map page's refresh that need no browser (ui/tools/map-refresh.js, #2070).
const test = require("node:test");
const assert = require("node:assert/strict");
const m = require("../tools/map-refresh.js");

test("a link's interval is one of those offered, else off", () => {
  assert.deepEqual(["5", "30", "60", "0", "7", "-5", "x", "", null].map(m.readEvery), [5, 30, 60, 0, 0, 0, 0, 0, 0]);
});

test("the intervals read as words", () => {
  assert.deepEqual(m.CHOICES.map(m.word), ["Off", "Every 5 seconds", "Every 30 seconds", "Every minute"]);
});

test("the line says when the data is from, and when the counts are older than the tiles", () => {
  const clock = (d) => d.toISOString().slice(11, 19);
  const all = new Date("2026-12-25T10:00:00Z");
  const later = new Date("2026-12-25T10:00:30Z");
  assert.equal(m.asOf({ all, every: 0 }, clock), "Data as of 10:00:00");
  assert.equal(m.asOf({ all, every: 5 }, clock), "Data as of 10:00:00 · every 5 seconds");
  assert.equal(m.asOf({ all, tiles: later, every: 0 }, clock), "Map as of 10:00:30, counts of 10:00:00");
  assert.equal(m.asOf({ all: later, tiles: all, every: 0 }, clock), "Data as of 10:00:30");
  assert.equal(m.asOf({ all, every: 5, failed: new Error("x") }, clock), "Data as of 10:00:00, refresh failed");
});
