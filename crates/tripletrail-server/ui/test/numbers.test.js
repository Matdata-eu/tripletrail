// Numbers with more digits than a number of the browser keeps (#2270):
// `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const kit = require("../core/kit.js");
const { readNumber } = require("../core/forms.js");
const grid = require("../admin/records-grid.js");
const bulk = require("../admin/records-bulk.js");
const records = require("../admin/records-import.js");

test("JSON keeps the numbers the browser would round as text", () => {
  assert.deepStrictEqual(kit.parseJson('{"a":9007199254740993,"b":[12345678901234567890,1.5],"c":-0.12345678901234567890}'),
    { a: "9007199254740993", b: ["12345678901234567890", 1.5], c: "-0.12345678901234567890" });
  // The ones it keeps stay numbers, however they are written; text stays text.
  assert.deepStrictEqual(kit.parseJson('{"a":9007199254740992,"b":12345678901234567000,"c":0.30000000000000004,"d":1.2345678901234567e+19,"e":1000000000000000000.0}'),
    { a: 9007199254740992, b: 12345678901234567000, c: 0.30000000000000004, d: 12345678901234567000, e: 1e18 });
  const text = { s: 'a "quoted" 9007199254740993, \\', t: "9007199254740993" };
  assert.deepStrictEqual(kit.parseJson(JSON.stringify(text)), text);
  // A geometry keeps numbers.
  assert.deepStrictEqual(kit.parseJson('{"coordinates":[[4.12345678901234567890,50]]}'), { coordinates: [[Number("4.12345678901234567890"), 50]] });
  assert.throws(() => kit.parseJson("9007199254740993 x"));
});

test("a long number is written as it was typed", () => {
  const whole = { label: "serial", datatype: "integer" };
  assert.deepStrictEqual(readNumber(whole, "9007199254740993"), { value: "9007199254740993" });
  assert.deepStrictEqual(readNumber(whole, "120"), { value: 120 });
  assert.ok(readNumber(whole, "9007199254740993.5").error);
  assert.deepStrictEqual(readNumber({ datatype: "decimal" }, "123456789012345678,123456789"), { value: "123456789012345678.123456789" });
  const p = { key: "serial", kind: "number", single: true };
  assert.strictEqual(grid.body(p, "9007199254740993"), "9007199254740993");
  assert.strictEqual(grid.body(p, "22,5"), 22.5);
  assert.strictEqual(bulk.valueOf(p, "9007199254740993"), "9007199254740993");
  assert.strictEqual(records.changes("9007199254740993", "9007199254740992", p), true);
});
