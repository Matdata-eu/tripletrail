// The Records edit form's helpers (#82): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const edit = require("../admin/records-edit.js");

test("language maps are rows and back, empty texts left out", () => {
  const rows = edit.langRows({ en: "Line", fr: ["Ligne", "Voie"] });
  assert.deepStrictEqual(rows, [{ lang: "en", text: "Line" }, { lang: "fr", text: "Ligne" }, { lang: "fr", text: "Voie" }]);
  assert.deepStrictEqual(edit.langMap([...rows, { lang: "de", text: "" }]), { en: "Line", fr: ["Ligne", "Voie"] });
});

test("a key's body value: one value or null when single, references by IRI", () => {
  const name = edit.formField({ key: "name", kind: "text", single: true });
  assert.strictEqual(edit.bodyValue(name, ["A"]), "A");
  assert.strictEqual(edit.bodyValue(name, [""]), null);
  const line = edit.formField({ key: "line", kind: "reference", target: "Line", single: false });
  assert.deepStrictEqual(edit.bodyValue(line, [{ id: "http://x/l1", label: "L1" }, "http://x/l2", ""]), ["http://x/l1", "http://x/l2"]);
});

test("only the keys that changed are sent", () => {
  assert.deepStrictEqual(edit.changes({ a: "1", b: ["x"], c: null }, { a: "1", b: ["x", "y"], c: null }), { b: ["x", "y"] });
  assert.deepStrictEqual(edit.changes({ a: "1" }, { a: "1" }), {});
});

test("a 422's problems by key", () => {
  const byKey = edit.problemsByKey({ errors: [{ key: "name", message: "Required" }, { message: "Closed shape" }, { key: "name", constraint: "sh:pattern" }] });
  assert.deepStrictEqual(byKey, { name: ["Required", "sh:pattern"], "": ["Closed shape"] });
});

test("a dry run's violations by key", () => {
  const byKey = edit.problemsByKey({ dry: true, violations: [{ key: "lengthKm", constraint: "sh:minCount", message: "Fails sh:minCount" }] });
  assert.deepStrictEqual(byKey, { lengthKm: ["Fails sh:minCount"] });
  assert.deepStrictEqual(edit.problemsByKey({ dry: true, violations: [] }), {});
});

test("what a delete leaves: the record in another class, nested objects (#2412)", () => {
  assert.strictEqual(edit.staysText(undefined), "");
  assert.strictEqual(edit.recordStays(undefined), false);
  const nested = { classes: [], values: 0, nested: 1 };
  assert.strictEqual(edit.recordStays(nested), false);
  assert.strictEqual(edit.staysText(nested),
    "1 nested object of the record is not deleted: something else links to it, or you may not change all of it.");
  const both = { classes: [{ class: "http://example.com/Space", title: "Space" }], values: 2, nested: 2 };
  assert.strictEqual(edit.recordStays(both), true);
  assert.strictEqual(edit.staysText(both),
    "Part of the record is not deleted: it stays in Space, with 2 values that this form does not show. "
    + "2 nested objects of the record are not deleted: something else links to them, or you may not change all of them.");
});

test("a property of /search/classes as a form field", () => {
  const f = edit.formField({ key: "opened", title: "Opened", kind: "date", datatype: "http://www.w3.org/2001/XMLSchema#date", single: true, required: true });
  assert.strictEqual(f.label, "Opened");
  assert.strictEqual(f.datatype, "date");
  assert.ok(f.required && f.single);
  assert.ok(edit.formField({ key: "n", kind: "text", datatype: "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString" }).lang);
  // #1839: a key with dates and dates with a time gets a text box, which takes both.
  const both = { key: "seen", kind: "date", datatype: "http://www.w3.org/2001/XMLSchema#dateTime", single: true };
  assert.strictEqual(edit.formField(both).editor, null);
  assert.strictEqual(edit.formField({ ...both, datatypes: ["http://www.w3.org/2001/XMLSchema#date", both.datatype] }).editor, "TextFieldEditor");
});

test("a key whose values a shape lists is edited with that list (#2019)", () => {
  const list = [{ value: 80, label: "80" }, { value: 120, label: "120" }];
  const f = edit.formField({ key: "speed", kind: "number", datatypes: ["http://www.w3.org/2001/XMLSchema#integer", "http://www.w3.org/2001/XMLSchema#decimal"], single: true, in: list });
  assert.strictEqual(f.editor, null);
  assert.deepStrictEqual(f.in, list);
  assert.strictEqual(edit.unlisted(f).in, null);
  assert.strictEqual(edit.formField({ key: "speed", kind: "number", single: true }).in, null);
});

test("a saved record's violations as marks by key (#1054)", () => {
  const flags = edit.flagsByKey({ dry: true, violations: [
    { key: "maxSpeed", constraint: "sh:maxInclusive", message: "At most 250 km/h" },
    { key: "maxSpeed", constraint: "sh:maxInclusive", message: "At most 250 km/h" },
    { key: "line", constraint: "sh:pattern" },
    { constraint: "sh:closed", message: "Closed shape" },
  ] });
  assert.deepStrictEqual(flags, { maxSpeed: ["At most 250 km/h"], line: ["Breaks the shapes"], "": ["Closed shape"] });
  assert.deepStrictEqual(edit.flagsByKey({ dry: true, violations: [] }), {});
  assert.deepStrictEqual(edit.flagsByKey(null), {});
});

test("shapes that can't be used are told apart from violations (#1723)", () => {
  const violations = [{ constraint: "notChecked", message: "Not checked against the shapes" }];
  assert.strictEqual(edit.notChecked(violations), "Not checked against the shapes");
  assert.strictEqual(edit.notChecked([{ key: "line", constraint: "sh:pattern", message: "No" }]), null);
  assert.strictEqual(edit.notChecked(undefined), null);
  assert.deepStrictEqual(edit.flagsByKey({ violations }), { [edit.NOT_CHECKED]: ["Not checked against the shapes"] });
});
