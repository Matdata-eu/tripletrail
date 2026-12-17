// The Records CSV import's helpers (#1155): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const r = require("../admin/records-import.js");

test("a CSV's header is read as the server reads it", () => {
  assert.deepStrictEqual(r.headerOf("id,Name,Code\n1,2,3\n"), ["id", "Name", "Code"]);
  assert.deepStrictEqual(r.headerOf("﻿id;Name;\"Code; short\"\r\n1;2;3"), ["id", "Name", "Code; short"]);
  assert.deepStrictEqual(r.headerOf('"a ""b""",c'), ['a "b"', "c"]);
  assert.deepStrictEqual(r.headerOf(""), [""]);
});

test("columns are mapped to the key of their name at first, and sent with null for none", () => {
  const keys = ["label", "code", "maxSpeed"];
  assert.deepStrictEqual(["ID", "Label", "MAXSPEED", "Note"].map((c) => r.guess(c, keys)), ["id", "label", "maxSpeed", ""]);
  assert.deepStrictEqual(r.columnsBody(["ID", "Note"], ["id", ""]), { ID: "id", Note: null });
});

test("the report's totals are one line", () => {
  assert.strictEqual(r.summary({ created: 2, updated: 1, rejected: 0 }), "2 to create, 1 to change, 0 rejected");
  assert.strictEqual(r.summary({ created: 1, updated: 0, rejected: 1, flagged: 1 }), "1 to create, 0 to change, 1 rejected, 1 shape flag");
});
