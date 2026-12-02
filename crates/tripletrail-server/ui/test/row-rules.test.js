// The row rule builder's shapes (enterprise#8): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const rows = require("../row-rules.js");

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

// enterprise#120: the terms only TripleTrail enforces, from the list the server shares.
const NATIVE = require("../native-terms.json").terms;
const labels = (text) => rows.nativeTerms(text, NATIVE).map((t) => t.label);

test("write terms and transitive paths are marked, wherever the Turtle names them", () => {
  assert.deepStrictEqual(labels(`@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <${EX}> .
    ex:S a sh:NodeShape ; sh:targetClass ex:C ;
      sh:property [ sh:path [ sh:zeroOrMorePath ex:partOf ] ; sh:hasValue ex:a ] ,
        [ sh:path ( ex:a [ <http://www.w3.org/ns/shacl#oneOrMorePath> ex:b ] ) ; sh:minCount 1 ] .`),
  ["sh:zeroOrMorePath", "sh:oneOrMorePath"]);
  assert.deepStrictEqual(labels(`PREFIX g: <https://matdata.eu/ns/sparql-guard#>
    <${EX}P> a g:Policy ; g:agent g:Anyone ; g:writeGraph <${EX}g> ; g:editableIf <${EX}S> .`),
  ["sg:editableIf", "sg:writeGraph"]);
  // Not in a string or a comment, nor under a prefix that names another namespace.
  assert.deepStrictEqual(labels(`@prefix sh: <http://example.org/not-shacl#> .
    # sh:zeroOrMorePath
    <${EX}S> <${EX}note> "sh:oneOrMorePath sg:editableIf" ; sh:zeroOrMorePath <${EX}x> .`), []);
  assert.strictEqual(rows.nativeRule("editableIf", NATIVE).label, "sg:editableIf");
  assert.strictEqual(rows.nativeRule("visibleIf", NATIVE), undefined);
  assert.strictEqual(rows.nativeRule("hideProperties", NATIVE), undefined);
});

test("the read-only examples, as the builder writes them, have no mark", () => {
  for (const example of EXAMPLES) {
    assert.notStrictEqual(example.kind, "editableIf");
    assert.strictEqual(rows.nativeRule(example.kind, NATIVE), undefined, example.name);
    assert.deepStrictEqual(labels(example.turtle), [], example.name);
    assert.deepStrictEqual(labels(rows.turtle({ ...example.form, kind: example.kind, id: example.id })), [], example.name);
  }
});
