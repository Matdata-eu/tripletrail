// The Records CSV import's helpers (#1155, #1494): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const r = require("../admin/records-import.js");

test("a CSV's header is read as the server reads it", () => {
  assert.deepStrictEqual(r.headerOf("id,Name,Code\n1,2,3\n"), ["id", "Name", "Code"]);
  assert.deepStrictEqual(r.headerOf("\uFEFFid;Name;\"Code; short\"\r\n1;2;3"), ["id", "Name", "Code; short"]);
  assert.deepStrictEqual(r.headerOf('"a ""b""",c'), ['a "b"', "c"]);
  assert.deepStrictEqual(r.headerOf(""), [""]);
});

test("a file that is not UTF-8 is read as Windows-1252", () => {
  assert.deepStrictEqual(r.decode(Buffer.from("Li\u00e8ge \u20ac")), { text: "Li\u00e8ge \u20ac", encoding: "UTF-8" });
  assert.deepStrictEqual(r.decode(Buffer.from([0x4c, 0x69, 0xe8, 0x67, 0x65, 0x20, 0x80])), { text: "Li\u00e8ge \u20ac", encoding: "Windows-1252" });
});

test("numbers with a decimal comma show as the server reads them (#2100)", () => {
  assert.deepStrictEqual(["23,689", " -0,5", "4,0|4,5", "1.234,56|2.000", "1,234,567", "a,b", "7", ""].map(r.pointed), ["23.689", " -0.5", "4.0|4.5", "1234.56|2000", "1,234,567", "a,b", "7", ""]);
});

test("rows keep the line they start on and their text, and empty rows are left out as the server leaves them", () => {
  const p = r.parse('id;label;note\r\n;Halle;\r\n\r\n;;\r\n;"Two\nlines";x\n;Mons\n');
  assert.strictEqual(p.sep, ";");
  assert.deepStrictEqual(p.rows.map((x) => x.line), [2, 5, 7]);
  assert.deepStrictEqual(p.rows[1].cells, ["", "Two\nlines", "x"]);
  assert.deepStrictEqual(p.rows[2].cells, ["", "Mons", ""], "a short row is padded");
  assert.strictEqual(r.csvOf(p, [p.rows[1]]), 'id;label;note\n;"Two\nlines";x\n');
  assert.deepStrictEqual(r.parse("a,b\n1,2,3\n").wide, [2]);
});

test("columns are matched by key or title, case, spaces and signs aside, and sent with null for none", () => {
  const keys = [{ key: "label" }, { key: "lengthKm" }, { key: "maxSpeed", title: "Top speed" }];
  assert.deepStrictEqual(["ID", "Label", "Length km", "top_speed", "Note"].map((c) => r.guess(c, keys)), ["id", "label", "lengthKm", "maxSpeed", ""]);
  assert.deepStrictEqual(r.match("Note", keys), { key: "", how: "none" });
  assert.deepStrictEqual(r.guess("code", ["code"]), "code", "plain key names still work");
  assert.deepStrictEqual(r.columnsBody(["ID", "Note"], ["id", ""]), { ID: "id", Note: null });
});

test("an empty CSV for a class has id and a column per writable key", () => {
  assert.strictEqual(r.template([{ key: "label", writable: true }, { key: "hasGeometry", kind: "geometry", writable: true }, { key: "made", writable: false }]), "id,label\n");
});

test("keys and values read as a person reads them", () => {
  assert.strictEqual(r.kindText({ kind: "number", datatype: "http://www.w3.org/2001/XMLSchema#integer", unit: "km/h", required: true }), "whole number · km/h · required");
  assert.strictEqual(r.kindText({ kind: "reference", target: "Station" }), "link to Station");
  // #1839: dates with and without a time in one key.
  const seen = { key: "seen", title: "Seen", kind: "date", datatype: "http://www.w3.org/2001/XMLSchema#dateTime", datatypes: ["d", "t"] };
  assert.strictEqual(r.kindText(seen), "date, with or without a time");
  assert.strictEqual(r.plain({ key: "seen", value: "soon", message: "soon is not a date (2026-12-24) or a date and time (2026-12-24T08:00:00Z)" }, seen),
    "Seen: “soon” is not a date. Write it as 2026-12-31 or 2026-12-31T08:00:00Z.");
  assert.strictEqual(r.readable("true", { kind: "boolean" }), "Yes");
  assert.strictEqual(r.readable("140", { kind: "number", unit: "km/h" }), "140 km/h");
  assert.strictEqual(r.readable("https://e.org/r#BXN|https://e.org/r#X", { kind: "reference" }, { "https://e.org/r#BXN": "Brussels-North" }), "Brussels-North, X");
});

test("a cell changes a key only when it holds something else", () => {
  const n = { kind: "number" }, b = { kind: "boolean" };
  assert.strictEqual(r.changes("140", 160, n), true);
  assert.strictEqual(r.changes("160.0", 160, n), false);
  assert.strictEqual(r.changes("", 160, n), false, "an empty cell leaves the key as it is");
  assert.strictEqual(r.changes("TRUE", true, b), false);
  assert.strictEqual(r.changes("https://e.org/r#A", { id: "https://e.org/r#A", label: "A" }, { kind: "reference" }), false);
});

test("a row changes the keys whose values it replaces, as the server has them all (#2419)", () => {
  const prop = (k) => ({ road: { kind: "text" }, count: { kind: "number" } })[k];
  const row = { cells: ["urn:c1", "N1 | N2", "160.0"] }, chosen = ["id", "road", "count"];
  assert.deepStrictEqual(r.changed({ before: { road: ["N1", "N2", "N3"], count: ["160"] } }, row, chosen, prop), ["road"]);
  assert.deepStrictEqual(r.changed({ before: {} }, row, chosen, prop), []);
  assert.deepStrictEqual(r.changed({}, row, chosen, prop), []);
});

test("the server's reasons are plain sentences", () => {
  const speed = { key: "maxSpeed", title: "Max speed", unit: "km/h" };
  assert.strictEqual(r.plain({ key: "maxSpeed", value: "fast", message: "fast is not a valid http://www.w3.org/2001/XMLSchema#integer" }, speed),
    "Max speed: “fast” is not a whole number of km/h. It takes one such as 120.");
  assert.strictEqual(r.plain({ key: "electrified", value: "maybe", message: "maybe is not a valid http://www.w3.org/2001/XMLSchema#boolean" }, { key: "electrified" }),
    "electrified: “maybe” is not yes or no. Write true or false.");
  assert.match(r.plain({ key: "from", value: "BXN", message: "BXN is not an absolute IRI: No scheme found" }, { key: "from", kind: "reference", target: "Station" }),
    /^from: “BXN” is not a link to a Station/);
  assert.strictEqual(r.plain({ key: "x", message: "Something else" }, null), "x: Something else");
  assert.strictEqual(r.plain({ key: "km", value: "23,689", message: "23,689 is not a valid http://www.w3.org/2001/XMLSchema#decimal" }, { key: "km" }),
    "km: “23,689” has a decimal comma. Write it with a point: 23.689, or choose the comma as the decimal sign."); // #2014
});

test("a link column is matched by its records' IRIs, or by a key of theirs at first (#1495)", () => {
  const from = { kind: "reference", target: "Station", match: ["label", "code"] };
  assert.strictEqual(r.linkBy(["https://e.org/r#BXN", "https://e.org/r#A|https://e.org/r#B"], from), "");
  assert.strictEqual(r.linkBy(["BXN", "MEC"], from), "code");
  assert.strictEqual(r.linkBy(["BXN"], { ...from, match: ["label"] }), "label");
  assert.strictEqual(r.linkBy(["BXN"], { kind: "reference" }), "", "a target without match keys: IRIs");
  assert.deepStrictEqual(r.columnsBody(["From", "To", "x"], ["from", "to", ""], ["code", "", ""]),
    { From: { key: "from", match: "code" }, To: "to", x: null });
  assert.strictEqual(r.plain({ key: "from", value: "XYZ", message: "no Station has code XYZ" }, { key: "from", title: "From" }), "From: no Station has code XYZ.");
});

test("the geometry's columns are guessed by name and sent as the import's geometry (#1496)", () => {
  const g = r.geometryGuess(["Name", "Latitude", "Lng", "WKT"]);
  assert.equal(g.form, "latlon");
  assert.deepEqual(r.geometryColumns(g), [1, 2]);
  assert.deepEqual(r.geometryBody(g, ["Name", "Latitude", "Lng", "WKT"]), { lat: "Latitude", lon: "Lng" });
  assert.equal(r.geometryGuess(["id", "geometry"]).form, "wkt");
  assert.equal(r.geometryGuess(["X", "Y"]).form, "xy");
  assert.equal(r.geometryGuess(["Name", "Code"]).form, "");
  // X and Y need the coordinate system; WKT does not.
  assert.equal(r.geometryBody({ form: "xy", x: 0, y: 1, crs: "" }, ["X", "Y"]), null);
  assert.deepEqual(r.geometryBody({ form: "xy", x: 0, y: 1, crs: " EPSG:31370 " }, ["X", "Y"]), { x: "X", y: "Y", crs: "EPSG:31370" });
  assert.deepEqual(r.geometryBody({ form: "wkt", wkt: 0, crs: "" }, ["G"]), { wkt: "G" });
  assert.equal(r.geometryBody({ form: "latlon", lat: 0, lon: -1 }, ["Lat"]), null);
});

test("a row's geometry reads as latitude, longitude, or its kind and points (#1496)", () => {
  assert.equal(r.placeText("POINT(4.357 50.845)"), "50.84500, 4.35700");
  assert.equal(r.placeText("LINESTRING(4 50,5 51,6 52)"), "Linestring (3 points)");
  assert.equal(r.plain({ key: "geometry", value: "95", message: "Lat 95 is not between -90 and 90" }, null), "Geometry: Lat 95 is not between -90 and 90.");
});
