// The Shapes page's Changes (#1228): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const Changes = require("../admin/shapes-changes.js");

const S = "urn:s";
const shapes = [{
  iri: S, name: "Section", nameByLanguage: { en: "Section" }, minZoom: 12,
  properties: [{ path: "https://x#maxSpeed", name: "maxSpeed", facet: "http://w3id.org/tripletrail/shapes#Facet-Values",
    constraints: { maxInclusive: 300, datatype: "http://www.w3.org/2001/XMLSchema#integer" } }],
}];
const change = (c) => [JSON.stringify([c.shape, c.path || null, c.setting || "c:" + c.constraint, c.lang || ""]), c];

test("each change is a row: added, changed or removed against the saved value", () => {
  const draft = { changes: [
    change({ shape: S, path: "https://x#maxSpeed", constraint: "maxInclusive", value: 350, lang: null }),
    change({ shape: S, path: "https://x#maxSpeed", setting: "facet", value: "http://w3id.org/tripletrail/shapes#Facet-Range", lang: null }),
    change({ shape: S, path: null, setting: "minZoom", value: null, lang: null }),
    change({ shape: S, path: null, setting: "name", value: "Sectie", lang: "nl" }),
    change({ shape: S, path: "https://x#maxSpeed", constraint: "minInclusive", value: 0, lang: null }),
  ] };
  const rows = Changes.summarize(draft, shapes, { label: (k, n) => k + ":" + n, title: (s) => s.name });
  assert.deepEqual(rows.map((r) => [r.kind, r.item, r.what, r.before, r.after]), [
    ["Changed", "Section › maxSpeed", "constraint:maxInclusive", "300", "350"],
    ["Changed", "Section › maxSpeed", "setting:facet", "values", "range"],
    ["Removed", "Section", "setting:minZoom", "12", "none"],
    ["Added", "Section", "setting:name (nl)", "none", "Sectie"],
    ["Added", "Section › maxSpeed", "constraint:minInclusive", "none", "0"],
  ]);
  assert.equal(Changes.shapesTouched(rows), 1);
});

test("a change back to the saved value is no row", () => {
  const draft = { changes: [change({ shape: S, path: null, setting: "minZoom", value: 12, lang: null })] };
  assert.deepEqual(Changes.summarize(draft, shapes), []);
});

test("groups, profiles and the set's settings are rows too", () => {
  const draft = {
    groups: [["urn:g1", { iri: "urn:g1", label: "Identity", lang: "" }], ["urn:g2", { iri: "urn:g2", order: 2 }]],
    newGroups: [{ iri: "urn:g1", label: "Identity" }],
    newProfiles: [{ iri: "urn:p", label: "Planning" }],
    set: { mostSpecificOnly: true },
  };
  const rows = Changes.summarize(draft, shapes, { groupName: (iri) => iri.slice(4), newGroups: draft.newGroups });
  assert.deepEqual(rows.map((r) => [r.kind, r.item, r.what, r.after]), [
    ["Added", "Group g1", "Name", "Identity"],
    ["Changed", "Group g2", "Order", "2"],
    ["Added", "Profile Planning", "New profile", "Planning"],
    ["Changed", "The set", "mostSpecificOnly", "yes"],
  ]);
});

test("values as words", () => {
  assert.equal(Changes.words(["map", "search"]), "map, search");
  assert.equal(Changes.words({ iri: "https://x#a" }), "a");
  assert.equal(Changes.words({ value: "Naam", lang: "nl" }), "Naam@nl");
  assert.equal(Changes.words("http://www.w3.org/ns/shacl#Warning"), "warning");
  assert.equal(Changes.words(false), "no");
  assert.equal(Changes.words(""), "none");
});

test("node shapes and property shapes made or deleted are rows of their own (#1229)", () => {
  const draft = { changes: [], groups: [], set: {},
    shapes: [{ iri: "urn:new", targetClass: "https://x#Signal", name: "Signal" }, { iri: "urn:old", delete: true, name: "Old" }],
    properties: [{ shape: "urn:new", path: "https://x#on", node: S }, { shape: S, path: "https://x#maxSpeed", delete: true }] };
  const all = [...shapes, { iri: "urn:new", name: "Signal", properties: [] }];
  const rows = Changes.summarize(draft, all, { title: (s) => s.name });
  assert.deepStrictEqual(rows.map((r) => [r.kind, r.item, r.what, r.before, r.after]), [
    ["Added", "Signal", "Node shape", "none", "for Signal"],
    ["Removed", "Old", "Node shape", "Old", ""],
    ["Added", "Signal › on", "Property shape", "none", "→ Section"],
    ["Removed", "Section › maxSpeed", "Property shape", "maxSpeed", ""],
  ]);
  assert.strictEqual(Changes.shapesTouched(rows), 3);
});

test("a saved change's shapes are rows: a row per field, one for a shape added or removed (#1349)", () => {
  const SH = "http://www.w3.org/ns/shacl#";
  const entry = { seq: 4, kind: "edit", shapes: [
    { shape: "urn:s", change: "changed", fields: [
      { field: SH + "name", change: "changed", old: "Section", new: "Track section" },
      { field: SH + "targetClass", change: "added", new: "https://x#Line" },
    ] },
    { of: "urn:s", path: "<https://x#maxSpeed>", change: "changed", fields: [{ field: SH + "minCount", change: "removed", old: "1" }] },
    { of: "urn:s", path: "<https://x#gauge>", change: "removed", turtle: "[ sh:path <https://x#gauge> ]" },
  ] };
  const rows = Changes.historyRows(entry, { title: (iri) => (iri === "urn:s" ? "Section" : iri), label: (f) => f.replace(/^.*#/, "") });
  assert.deepEqual(rows.map((r) => [r.kind, r.shape, r.item, r.what, r.before, r.after]), [
    ["Changed", "urn:s", "Section", "name", "Section", "Track section"],
    ["Added", "urn:s", "Section", "targetClass", "none", "Line"],
    ["Removed", "urn:s", "Section › maxSpeed", "minCount", "1", "none"],
    ["Removed", "urn:s", "Section › gauge", "Property shape", "set", "none"],
  ]);
  assert.deepEqual(Changes.historyRows({ shapes: [] }), []);
});

test("what a saved change was, in words (#1349)", () => {
  assert.equal(Changes.historyWhat({ kind: "edit" }), "Edited on this page");
  assert.equal(Changes.historyWhat({ kind: "rollback", restored: 3 }), "Rolled back to version 3");
  assert.equal(Changes.historyWhat({ kind: "pack", pack: "rail@1.1" }), "Pack rail@1.1 installed");
  assert.equal(Changes.historyWhat({ kind: "pack", pack: "rail@1.1", removed: true }), "Pack rail@1.1 removed");
  assert.equal(Changes.historyWhat({ kind: "git" }), "Pulled from git");
});
