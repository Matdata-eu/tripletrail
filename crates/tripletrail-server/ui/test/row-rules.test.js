// The row rule builder's shapes (enterprise#8): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const rows = require("../admin/row-rules.js");

const EX = "http://example.org/";

test("a rule's conditions become property shapes of the subset sparql-guard reads", () => {
  const t = rows.turtle({
    kind: "visibleIf", id: EX + "OwnArea", target: EX + "Project",
    conditions: [
      { path: [EX + "assignedTo", EX + "area"], op: "agent" },
      { path: [EX + "status"], op: "in", value: "open, planned" },
      { path: [EX + "level"], op: "equals", value: "3" },
      { path: [EX + "owner"], op: "equals", value: EX + "team" },
      { path: [EX + "closed"], op: "absent" },
      { path: [EX + "name"], op: "exists" },
    ],
  });
  assert.match(t, /^@prefix sh: <http:\/\/www\.w3\.org\/ns\/shacl#> \.\n@prefix sg: /);
  assert.match(t, /<http:\/\/example\.org\/OwnArea> a sh:NodeShape ;\n    sh:targetClass <http:\/\/example\.org\/Project> ;/);
  assert.ok(t.includes("sh:path ( <http://example.org/assignedTo> <http://example.org/area> ) ; sh:hasValue sg:requestingAgent"), t);
  assert.ok(t.includes('sh:in ( "open" "planned" )'), t);
  assert.ok(t.includes("sh:hasValue 3 ]"), t);
  assert.ok(t.includes("sh:hasValue <http://example.org/team> ]"), t);
  assert.ok(t.includes("sh:maxCount 0"), t);
  assert.ok(t.includes("sh:minCount 1"), t);
  assert.ok(t.trimEnd().endsWith("] ."), t);
});

test("the data says whether a value is an IRI or text", () => {
  const kinds = (p) => (p[0] === EX + "code" ? "literal" : "iri");
  const t = rows.turtle({ kind: "editableIf", id: EX + "S", target: EX + "C",
    conditions: [{ path: [EX + "code"], op: "equals", value: "http://x" }, { path: [EX + "area"], op: "in", value: "urn:a\nurn:b" }] }, kinds);
  assert.ok(t.includes('sh:hasValue "http://x"'), t);
  assert.ok(t.includes("sh:in ( <urn:a> <urn:b> )"), t);
});

test("a code the data keeps as text stays text, a number stays a number (#901)", () => {
  const XSD = "http://www.w3.org/2001/XMLSchema#";
  const props = [
    { path: EX + "line", kind: "literal", datatype: XSD + "string" },
    { path: EX + "speed", kind: "literal", datatype: XSD + "integer" },
    { path: EX + "mixed", kind: "literal" },
    { path: EX + "owner", kind: "iri" },
  ];
  const kinds = (p) => rows.valueKind(props.find((x) => x.path === p[p.length - 1]));
  assert.strictEqual(kinds([EX + "line"]), "string");
  assert.strictEqual(kinds([EX + "speed"]), "literal");
  assert.strictEqual(kinds([EX + "mixed"]), "literal");
  assert.strictEqual(kinds([EX + "owner"]), "iri");
  assert.strictEqual(kinds([EX + "unknown"]), undefined);
  const t = rows.turtle({ kind: "visibleIf", id: EX + "S", target: EX + "Section",
    conditions: [
      { path: [EX + "line"], op: "equals", value: "25" },
      { path: [EX + "line"], op: "in", value: "25, 36, true" },
      { path: [EX + "speed"], op: "equals", value: "120" },
    ] }, kinds);
  assert.ok(t.includes('sh:path <http://example.org/line> ; sh:hasValue "25" ]'), t);
  assert.ok(t.includes('sh:in ( "25" "36" "true" )'), t);
  assert.ok(t.includes("sh:path <http://example.org/speed> ; sh:hasValue 120 ]"), t);
  // As the server reads a saved shape back: "string" wins over the data's word.
  const back = rows.turtle({ kind: "visibleIf", id: EX + "S", target: EX + "Section",
    conditions: [{ path: [EX + "speed"], op: "equals", value: "25", valueKind: "string" }] }, kinds);
  assert.ok(back.includes('sh:hasValue "25" ]'), back);
});

test("hidden properties, on a class or everywhere", () => {
  const t = rows.turtle({ kind: "hideProperties", id: EX + "NoPhones", target: "", properties: [EX + "phone", EX + "email"] });
  assert.ok(!t.includes("targetClass"), t);
  assert.ok(t.includes("sh:property [ sh:path <http://example.org/phone> ] ;\n    sh:property [ sh:path <http://example.org/email> ] ."), t);
});

test("an incomplete or unsafe rule is refused, never written", () => {
  assert.throws(() => rows.turtle({ kind: "visibleIf", id: EX + "S", target: "", conditions: [{ path: [EX + "a"], op: "exists" }] }), /class/);
  assert.throws(() => rows.turtle({ kind: "visibleIf", id: EX + "S", target: EX + "C", conditions: [] }), /condition/);
  assert.throws(() => rows.turtle({ kind: "visibleIf", id: EX + "S", target: EX + "C", conditions: [{ path: [EX + "a"], op: "equals", value: "" }] }), /value/);
  assert.throws(() => rows.turtle({ kind: "hideProperties", id: EX + "S", properties: [] }), /properties/);
  // No IRI can close the brackets and write Turtle of its own.
  assert.throws(() => rows.turtle({ kind: "visibleIf", id: EX + "S> a <x", target: EX + "C", conditions: [{ path: [EX + "a"], op: "exists" }] }), /Not an IRI/);
  assert.throws(() => rows.turtle({ kind: "visibleIf", id: EX + "S", target: EX + "C", conditions: [{ path: [EX + "a> ; sh:x <y"], op: "exists" }] }), /Not an IRI/);
  // A string with quotes stays one string.
  const t = rows.turtle({ kind: "visibleIf", id: EX + "S", target: EX + "C", conditions: [{ path: [EX + "a"], op: "equals", value: 'a" ] . <x> <y> "z' }] });
  assert.ok(t.includes('sh:hasValue "a\\" ] . <x> <y> \\"z" ]'), t);
});

test("shape IRIs are new, and a policy's rules change one at a time", () => {
  const id = rows.shapeId("assets", "visibleIf", EX + "Project", []);
  assert.strictEqual(id, "urn:tripletrail:access:assets:shape:visibleIf-Project");
  assert.strictEqual(rows.shapeId("assets", "visibleIf", EX + "Project", [id]), id + "-2");
  const rule = { rule: "sg:visibleIf", shape: id };
  const rules = rows.withRule(rows.withRule([], rule), rule);
  assert.deepStrictEqual(rules, [rule]);
  assert.deepStrictEqual(rows.withoutRule(rules, rule), []);
});

// enterprise#119: every row rule of sparql-guard's examples can be built, and gives the same
// graph as the example. The server's tests read each example back into the same form.
const { describe: described } = require("./turtle-graph.js");
const EXAMPLES = require("./policy-examples.json").examples;

test("the test reader compares Turtle as graphs", () => {
  const a = '@prefix ex: <http://e/> .\nex:s ex:p [ ex:q 1 ; ex:r "x" ], ex:o ; ex:l ( ex:a [ ex:b true ] ) .';
  const b = "<http://e/s> <http://e/l> ( <http://e/a> [ <http://e/b> true ] ) ;\n  <http://e/p> <http://e/o>, [ <http://e/r> \"x\" ; <http://e/q> 1 ] .";
  assert.strictEqual(described(a, "http://e/s"), described(b, "http://e/s"));
  assert.notStrictEqual(described(a, "http://e/s"), described(b.replace("true", "false"), "http://e/s"));
  assert.notStrictEqual(described(a, "http://e/s"), described(b.replace("1 ]", '"1" ]'), "http://e/s"));
});

for (const example of EXAMPLES) {
  test(`the builder writes ${example.name} as sparql-guard's example does`, () => {
    const built = rows.turtle({ ...example.form, kind: example.kind, id: example.id });
    const want = described(example.turtle, example.id);
    assert.ok(want.includes("NodeShape"), want);
    assert.strictEqual(described(built, example.id), want);
  });
}

// enterprise#332: the constructs that only the Turtle view took before.
for (const example of require("./policy-forms.json").examples) {
  test(`the builder writes "${example.name}" as Turtle`, () => {
    const built = rows.turtle({ ...example.form, kind: example.kind, id: example.id });
    assert.strictEqual(described(built, example.id), described(example.turtle, example.id));
  });
}

test("what is not filled in yet is said, and never makes a wider rule", () => {
  const rule = { kind: "visibleIf", id: EX + "S", target: EX + "C", conditions: [{ path: [EX + "p"], op: "exists" }], anyOf: [] };
  assert.throws(() => rows.turtle({ ...rule, nodes: [""] }), /Choose the shape/);
  assert.throws(() => rows.turtle({ ...rule, noneOf: [{ path: [EX + "p"], op: "pattern", value: " " }] }), /needs a pattern/);
  assert.throws(() => rows.turtle({ ...rule, conditions: [{ path: [EX + "p"], op: "node", value: "" }] }), /Choose the shape/);
  assert.throws(() => rows.turtle({ kind: "hideProperties", id: EX + "S", target: "", byNodes: true, targetNodes: [], properties: [EX + "p"] }), /Name the resources/);
});

test("a day as a bound of dates and times goes by its first or its last moment", () => {
  const at = (op) => rows.turtle({ kind: "visibleIf", id: EX + "S", target: EX + "C", conditions: [{ path: [EX + "p"], op, value: "2027-01-31" }] }, () => "dateTime").match(/sh:(\w+) "([^"]+)"/).slice(1).join(" ");
  assert.strictEqual(at("from"), "minInclusive 2027-01-31T00:00:00Z");
  assert.strictEqual(at("below"), "maxExclusive 2027-01-31T00:00:00Z");
  assert.strictEqual(at("above"), "minExclusive 2027-01-31T23:59:59.999999Z");
  assert.strictEqual(at("upTo"), "maxInclusive 2027-01-31T23:59:59.999999Z");
});

test('"none of" with a test that a missing value passes is told', () => {
  const none = (op) => rows.failsWithoutValue({ noneOf: [{ path: [EX + "p"], op, value: "x" }] });
  assert.ok(none("pattern") && none("upTo") && none("node"));
  assert.strictEqual(none("equals"), undefined);
  assert.strictEqual(none("exists"), undefined);
});

test('an "any of" group needs a condition, and is a sh:or next to the other conditions', () => {
  const rule = { kind: "visibleIf", id: EX + "S", target: EX + "C", conditions: [], anyOf: [[]] };
  assert.throws(() => rows.turtle(rule), /"any of" group needs a condition/);
  const t = rows.turtle({ ...rule,
    conditions: [{ path: [EX + "open"], op: "exists" }],
    anyOf: [[{ path: [EX + "team"], op: "equals", value: EX + "north" }, { path: [EX + "account"], op: "agent" }]] });
  assert.strictEqual(described(t, EX + "S"), described(`@prefix sh: <http://www.w3.org/ns/shacl#> .
    @prefix sg: <https://matdata.eu/ns/sparql-guard#> .
    <${EX}S> a sh:NodeShape ; sh:targetClass <${EX}C> ;
      sh:property [ sh:path <${EX}open> ; sh:minCount 1 ] ;
      sh:or ( [ sh:property [ sh:path <${EX}team> ; sh:hasValue <${EX}north> ] ]
              [ sh:property [ sh:path <${EX}account> ; sh:hasValue sg:requestingAgent ] ] ) .`, EX + "S"));
});

test("a value read from a saved shape keeps its kind", () => {
  const t = rows.turtle({ kind: "visibleIf", id: EX + "S", target: EX + "C",
    conditions: [{ path: [EX + "code"], op: "equals", value: "12", valueKind: "literal" }, { path: [EX + "zone"], op: "equals", value: "x:y", valueKind: "iri" }] }, () => "iri");
  assert.ok(t.includes("sh:hasValue 12 ]") && t.includes("sh:hasValue <x:y> ]"), t);
});

// enterprise#120: the policy terms only TripleTrail enforces, from the list the server shares.
const NATIVE = require("../native-terms.json").terms;

test("the edit rule is marked, and the read-only rules of the examples are not", () => {
  assert.deepStrictEqual(NATIVE.map((t) => t.label), ["sg:editableIf", "sg:writeAllGraphs", "sg:writeGraph", "sg:appendAllGraphs", "sg:appendGraph"]);
  assert.strictEqual(rows.nativeRule("editableIf", NATIVE).label, "sg:editableIf");
  assert.strictEqual(rows.nativeRule("visibleIf", NATIVE), undefined);
  assert.strictEqual(rows.nativeRule("hideProperties", NATIVE), undefined);
  for (const example of EXAMPLES) assert.strictEqual(rows.nativeRule(example.kind, NATIVE), undefined, example.name);
});

// enterprise#329: templates. The same cases as tripletrail-enterprise applies to their data.
const TEMPLATES = require("./policy-templates.json");
const kindsOf = (path) => rows.valueKind(TEMPLATES.properties.find((p) => p.path === path[path.length - 1]));

for (const c of TEMPLATES.cases) {
  test(`the template ${c.template} fills in the builder: ${c.name}`, () => {
    const rule = rows.fromTemplate(c.template, c.given);
    assert.strictEqual(rule.kind, c.kind);
    const built = rows.turtle({ ...rule, id: TEMPLATES.shape }, kindsOf);
    assert.strictEqual(described(built, TEMPLATES.shape), described(c.turtle, TEMPLATES.shape), built);
    if (c.suggests) assert.deepStrictEqual(rows.suggested(c.template, TEMPLATES.properties).map((p) => p.path.replace(EX, "")), c.suggests);
  });
}

test("every template has a case, and says what it hides", () => {
  assert.deepStrictEqual([...new Set(TEMPLATES.cases.map((c) => c.template))].sort(), rows.TEMPLATES.map((t) => t.id).sort());
  for (const t of rows.TEMPLATES) assert.match(t.about, /hidden|without the properties/, t.id);
});

test("a template that is not filled in makes no rule", () => {
  const target = EX + "Project";
  const path = [EX + "status"];
  assert.throws(() => rows.fromTemplate("own", { path }), /class/);
  assert.throws(() => rows.fromTemplate("own", { target, path: [] }), /property/);
  assert.throws(() => rows.fromTemplate("status", { target, path, values: [" "] }), /value/);
  assert.throws(() => rows.fromTemplate("embargo", { target, path, date: "" }), /date/);
  assert.throws(() => rows.fromTemplate("personal", { target, properties: [] }), /properties/);
});

test("a date is written as the data has it, and nothing else passes for one", () => {
  const XSD = "http://www.w3.org/2001/XMLSchema#";
  const upTo = (value, kind, valueKind) => rows.turtle({ kind: "visibleIf", id: EX + "S", target: EX + "C",
    conditions: [{ path: [EX + "d"], op: "upTo", value, ...(valueKind ? { valueKind } : {}) }] }, () => kind);
  assert.ok(upTo("2027-01-31", "date").includes(`sh:maxInclusive "2027-01-31"^^<${XSD}date> ]`));
  assert.ok(upTo("2027-01-31", "dateTime").includes(`"2027-01-31T23:59:59.999999Z"^^<${XSD}dateTime> ]`));
  assert.ok(upTo("2027-01-31T10:00:00.5+01:00", "dateTime").includes(`"2027-01-31T10:00:00.5+01:00"^^<${XSD}dateTime> ]`));
  // The data does not say: what looks like a date is one. Text in the data stays text.
  assert.ok(upTo("2027-01-31").includes(`^^<${XSD}date>`));
  assert.ok(upTo("2027-01-31", "string").includes('sh:maxInclusive "2027-01-31" ]'));
  assert.ok(upTo("2027-01-31", undefined, "literal").includes('sh:maxInclusive "2027-01-31" ]'));
  assert.ok(upTo("120", "literal").includes("sh:maxInclusive 120 ]"));
  assert.throws(() => upTo("tomorrow", "date"), /Not a date/);
  assert.throws(() => upTo('2027-01-31" ; sh:x "', "date"), /Not a date/);
  assert.throws(() => upTo("x", "iri"), /Only a date/);
  assert.strictEqual(rows.valueKind({ kind: "literal", datatype: XSD + "date" }), "date");
});

test("the builder says when a resource without a value passes too", () => {
  const status = { path: [EX + "status"], op: "in", value: "open" };
  const has = (op, path = EX + "status") => ({ path: [path], op, value: "x" });
  const note = (conditions, anyOf = []) => rows.passesWithoutValue({ conditions, anyOf });
  assert.strictEqual(note([status]), status);
  assert.strictEqual(note([has("upTo")]).op, "upTo");
  assert.strictEqual(note([has("exists", EX + "other")], [[status]]), status);
  assert.strictEqual(note([status, has("exists")]), undefined);
  assert.strictEqual(note([has("equals"), has("agent"), has("absent")]), undefined);
  for (const c of TEMPLATES.cases) assert.strictEqual(rows.passesWithoutValue(rows.fromTemplate(c.template, c.given)), undefined, c.name);
});
