// Set value and Find and replace in the Records grid (#1154):
// `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const bulk = require("../admin/records-bulk.js");

test("find as typed is a has condition and replaces every occurrence literally", () => {
  const f = bulk.finder("line", "L.1", false);
  assert.deepStrictEqual(f.where, { key: "line", op: "has", value: "L.1" });
  assert.strictEqual(bulk.replaced("L.1 and L.1, not Lx1", f.re, "L$1", false), "L$1 and L$1, not Lx1");
  // Spaces are part of the text; an empty one is refused.
  assert.deepStrictEqual(bulk.finder("line", " ", false).where.value, " ");
  assert.throws(() => bulk.finder("line", "", false), /Give the text/);
});

test("a regular expression is a matches condition, with groups and (?i)", () => {
  const f = bulk.finder("line", "^L(\\d+)$", true);
  assert.deepStrictEqual(f.where, { key: "line", op: "matches", value: "^L(\\d+)$" });
  assert.strictEqual(bulk.replaced("L36", f.re, "Line $1", true), "Line 36");
  assert.strictEqual(bulk.replaced("L36N", f.re, "Line $1", true), "L36N");
  const i = bulk.finder("line", "(?i)track", true);
  assert.strictEqual(i.where.value, "(?i)track", "the server reads (?i) itself");
  assert.strictEqual(bulk.replaced("TRACK 1, track 2", i.re, "T", true), "T 1, T 2");
  // The same expression twice in a row: a global expression keeps no position between rows.
  assert.strictEqual(bulk.replaced("track", i.re, "T", true), "T");
  assert.throws(() => bulk.finder("line", "L(", true), /Not a regular expression/);
  assert.strictEqual(bulk.replaced(null, i.re, "T", true), null);
});

test("Set value reads what was typed as the key's kind", () => {
  const number = { key: "maxSpeed", kind: "number", single: true };
  assert.strictEqual(bulk.valueOf(number, " 120 "), 120);
  assert.strictEqual(bulk.valueOf(number, "22,5"), 22.5);
  assert.throws(() => bulk.valueOf(number, "1.234,5"), /takes a number/);
  assert.strictEqual(bulk.valueOf(number, ""), null, "an empty box removes the value");
  assert.throws(() => bulk.valueOf(number, "fast"), /takes a number/);
  const flag = { key: "electrified", kind: "boolean", single: true };
  assert.strictEqual(bulk.valueOf(flag, "yes"), true);
  assert.strictEqual(bulk.valueOf(flag, "no"), false);
  assert.throws(() => bulk.valueOf(flag, "maybe"), /yes or no/);
  const ref = { key: "from", kind: "reference", single: true };
  assert.deepStrictEqual(bulk.valueOf(ref, "https://example.org/rail#BXS"), { id: "https://example.org/rail#BXS", label: null });
  assert.throws(() => bulk.valueOf(ref, "Brussels"), /takes an IRI/);
  assert.strictEqual(bulk.valueOf({ key: "line", kind: "text", single: true }, " L36 "), "L36");
});

test("the change's search keeps the grid's filter, not its sort, and shows the key", () => {
  const grid = { class: "Section", where: [{ key: "maxSpeed", op: "gt", value: "120" }], show: ["a", "b"], q: "bru", sort: { key: "label" } };
  assert.deepStrictEqual(bulk.search(grid, "line", [{ key: "line", op: "has", value: "L" }]), {
    class: "Section", q: "bru", show: ["line"],
    where: [{ key: "maxSpeed", op: "gt", value: "120" }, { key: "line", op: "has", value: "L" }],
  });
  assert.deepStrictEqual(grid.where.length, 1, "the grid's own search is left as it was");
});

test("one save holds at most a batch's records, the pending ones included", () => {
  assert.ok(bulk.fits(0, 1000));
  assert.ok(!bulk.fits(1, 1000));
  assert.ok(bulk.fits(400, 600));
  assert.ok(bulk.settable({ single: true, kind: "number" }));
  assert.ok(!bulk.settable({ single: false, kind: "text" }));
  assert.ok(bulk.replaceable({ single: true, kind: "text" }));
  assert.ok(!bulk.replaceable({ single: true, kind: "number" }));
});
