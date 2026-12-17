// The Shapes page's Diagram (#1106): `node --test "crates/tripletrail-server/ui/test/*.test.js"`.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const Dgm = require("../admin/shapes-diagram.js");

// The same outline as the server's test in src/shapes/diagram.rs: the same model and Mermaid.
const shapes = [
  { iri: "urn:a", name: "Asset", classes: ["https://x#Asset"], layer: "pack",
    properties: [{ path: "https://x#name", name: "name", constraints: { datatype: "http://www.w3.org/2001/XMLSchema#string", minCount: 1, maxCount: 1 } }] },
  { iri: "urn:s", name: "Signal", classes: ["https://x#Signal"], layer: "own",
    properties: [
      { path: "https://x#onTrack", name: "onTrack", constraints: { class: "https://x#Track", minCount: 1 } },
      { path: "https://x#height", name: "height", constraints: { datatype: "http://www.w3.org/2001/XMLSchema#decimal", maxCount: 1 } }] },
  { iri: "urn:t", name: "Track", classes: ["https://x#Track"], layer: "generated", properties: [] },
];
const parents = (iri) => (iri === "urn:s" ? ["urn:a"] : []);

test("the model and its Mermaid are the server's", () => {
  const m = Dgm.model(shapes, [], parents);
  assert.deepEqual(m.shapes[1].parents, ["urn:a"]);
  assert.equal(m.shapes[1].links[0].target, "urn:t");
  assert.equal(Dgm.mermaid(m),
    "classDiagram\n  class Asset {\n    +string name [1]\n  }\n  class Signal {\n    +decimal height [0..1]\n  }\n  class Track {\n  }\n  Asset <|-- Signal\n  Signal --> \"1..*\" Track : onTrack\n");
});

test("a layer left out turns its links into attributes", () => {
  const m = Dgm.model(shapes, ["pack", "own"], parents);
  assert.equal(m.shapes.length, 2);
  assert.equal(m.shapes[1].attributes[0].kind, "Track");
  assert.deepEqual(Dgm.model(shapes, ["own"], parents).shapes[0].parents, []);
});

test("names used twice get a number in Mermaid", () => {
  const twice = [{ iri: "urn:1", name: "Track", properties: [] }, { iri: "urn:2", name: "Track", properties: [] }, { iri: "urn:3", name: "1 way", properties: [] }];
  const text = Dgm.mermaid(Dgm.model(twice));
  assert.match(text, /class Track \{/);
  assert.match(text, /class Track_2 \{/);
  assert.match(text, /class C1_way \{/);
});

test("the layout keeps boxes apart and dragged ones where they were put", () => {
  const many = Array.from({ length: 200 }, (_, i) => ({ iri: "urn:" + i, name: "Shape " + i, layer: "own",
    properties: [{ path: "https://x#p", name: "p", constraints: { class: "C" + ((i + 1) % 200) } }], classes: ["C" + i] }));
  const t0 = Date.now();
  const m = Dgm.model(many);
  const pos = Dgm.layout(m, { kept: { "urn:7": { x: 5000, y: 5000 } } });
  assert.ok(Date.now() - t0 < 500, "200 shapes laid out in " + (Date.now() - t0) + " ms");
  assert.deepEqual([pos["urn:7"].x, pos["urn:7"].y], [5000, 5000]);
  const boxes = Object.values(pos);
  for (let i = 0; i < boxes.length; i++) for (let j = i + 1; j < boxes.length; j++) {
    const a = boxes[i], b = boxes[j];
    const apart = a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
    assert.ok(apart, `boxes ${i} and ${j} overlap`);
  }
  const b = Dgm.bounds(pos);
  assert.ok(b.w > 0 && b.h > 0);
});

test("a line leaves a box at its border", () => {
  const a = { x: 0, y: 0, w: 100, h: 50 }, b = { x: 300, y: 0, w: 100, h: 50 };
  assert.deepEqual(Dgm.edgePoint(a, b), { x: 100, y: 25 });
  assert.equal(Dgm.multiplicity({ minCount: 2, maxCount: 2 }), "2");
  assert.equal(Dgm.multiplicity({}), "0..*");
});
