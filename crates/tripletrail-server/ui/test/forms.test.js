// The shared form module (#80): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const forms = require("../core/forms.js");

/** An element maker like the page's, building plain objects. */
const el = (tag, attrs = {}, ...children) => ({ tag, attrs, children: children.flat().filter((c) => c != null) });
/** Every element under `node` with tag `tag`. */
const all = (node, tag) => (node && typeof node === "object"
  ? [...(node.tag === tag ? [node] : []), ...node.children.flatMap((c) => all(c, tag))] : []);

test("only web IRIs become links and images", () => {
  const bad = ["javascript:alert(1)", "JaVaScRiPt:alert(1)", "data:text/html,<script>alert(1)</script>", "urn:x:1", "vbscript:x"];
  for (const viewer of ["URIViewer", "LabelViewer"]) {
    const out = forms.viewer({ viewer }, { el, value: [...bad, "https://example.org/a#b", "http://example.org/c"] });
    const hrefs = all(out, "a").map((a) => a.attrs.href);
    assert.deepStrictEqual(hrefs, ["https://example.org/a#b", "http://example.org/c"], viewer);
  }
  const images = forms.viewer({ viewer: "ImageViewer" }, { el, value: [...bad, "https://example.org/i.png"] });
  const img = all(images, "img");
  assert.deepStrictEqual(img.map((i) => i.attrs.src), ["https://example.org/i.png"]);
  assert.strictEqual(img[0].attrs.referrerpolicy, "no-referrer");
  // The others are shown as text.
  assert.strictEqual(all(images, "span").filter((s) => s.children[0] === "javascript:alert(1)").length, 1);
});

test("a field's editor follows dash:editor, else its values", () => {
  assert.strictEqual(forms.editorName({ editor: "TextAreaEditor" }), "TextAreaEditor");
  assert.strictEqual(forms.editorName({ datatype: "boolean" }), "BooleanSelectEditor");
  assert.strictEqual(forms.editorName({ in: [{ value: "a", label: "A" }] }), "EnumSelectEditor");
  assert.strictEqual(forms.editorName({ datatype: "date" }), "DatePickerEditor");
  assert.strictEqual(forms.editorName({ class: "https://example.org/C" }), "URIEditor");
  assert.strictEqual(forms.editorName({ editor: "NoSuchEditor" }), "TextFieldEditor");
  assert.strictEqual(forms.viewerName({ class: "https://example.org/C" }), "LabelViewer");
  assert.strictEqual(forms.viewerName({}), "LiteralViewer");
});

test("a value that is not of the field's datatype is shown as text, to be corrected (#2243)", () => {
  const got = [];
  const said = [];
  const box = (f, value) => forms.editor(f, { el, id: "f", value, set: (v) => got.push(v), misread: (m) => said.push(m) });
  for (const [datatype, value] of [["decimal", "large"], ["date", "last year"], ["dateTime", "soon"]]) {
    const input = box({ datatype }, value);
    assert.strictEqual(input.attrs.type, "text", datatype);
    assert.strictEqual(input.attrs.value, value);
  }
  // A correction is read as any number is, with a comma too; another text is not stored.
  const change = (value) => box({ datatype: "decimal" }, "large").attrs.onchange({ target: { value, setCustomValidity: () => {} } });
  change("8,5");
  assert.deepStrictEqual([got, said.length], [[8.5], 0]);
  change("larger");
  assert.deepStrictEqual([got, said.length], [[8.5], 1]);
  assert.strictEqual(box({ datatype: "date" }, "2026-01-02").attrs.type, "date");
  assert.strictEqual(box({ datatype: "date" }, "").attrs.type, "date");
});

test("a number box reads a decimal comma, and says what it takes (#2226)", () => {
  const decimal = { label: "area", datatype: "decimal" };
  for (const [typed, value] of [["22,5", 22.5], [" 22.5 ", 22.5], ["-0,25", -0.25], [".5", 0.5], ["1e3", 1000], ["", ""], ["1,234", 1.234]]) {
    assert.deepStrictEqual(forms.readNumber(decimal, typed), { value }, typed);
  }
  for (const typed of ["1.234,5", "1,234,5", "22,5 m", "ten", "0x10", "Infinity", "1e999"]) {
    assert.match(forms.readNumber(decimal, typed).error, /^area takes a number, such as 22\.5 or 22,5: “/, typed);
  }
  const whole = { label: "rooms", datatype: "integer", min: 0, max: 9 };
  assert.deepStrictEqual(forms.readNumber(whole, "3"), { value: 3 });
  assert.match(forms.readNumber(whole, "2,5").error, /whole number/);
  assert.strictEqual(forms.readNumber(whole, "-1").error, "rooms takes 0 or more.");
  assert.strictEqual(forms.readNumber(whole, "10").error, "rooms takes 9 or less.");
  // The box is no number box, which would drop the comma, and shows the number as read.
  const got = [];
  const said = [];
  const box = forms.editor(decimal, { el, value: 18.5, set: (v) => got.push(v), misread: (m) => said.push(m) });
  assert.strictEqual(box.attrs.type, "text");
  const target = { value: "22,5", setCustomValidity: () => {} };
  box.attrs.onchange({ target });
  assert.deepStrictEqual([target.value, got, said.length], ["22.5", [22.5], 0]);
  box.attrs.onchange({ target: { ...target, value: "1.234,5" } });
  assert.deepStrictEqual([got, said.length], [[22.5], 1]);
});
