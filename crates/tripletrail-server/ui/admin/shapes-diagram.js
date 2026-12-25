// The Shapes page's Diagram (#1106): the dataset's node shapes as a class diagram. The model
// and its Mermaid text are those of `GET …/shapes/diagram` (src/shapes/diagram.rs), built here
// from the outline as the draft makes it, so the diagram follows unsaved changes; the layout
// places the boxes. Plain JavaScript, loaded before shapes.js; `node --test` reads it as a module.
"use strict";

(function (root, make) {
  if (typeof module === "object" && module.exports) module.exports = make();
  else root.TripleTrailShapesDiagram = make();
})(typeof self !== "undefined" ? self : this, function () {
  const tail = (iri) => String(iri || "").split(/[/#:]/).pop();
  /** A shape's label or name, else its IRI's last part; a generated shape's IRI is its class's (#2089). */
  const title = (s) => s.label || s.name || (s.classes && s.classes[0] && (!s.iri || s.iri.startsWith("urn:tripletrail:shape:")) ? tail(s.classes[0]) : tail(s.iri));

  /** `min..max`, or one number when they are the same; `*` for no maximum. */
  function multiplicity(c) {
    const min = c.minCount ?? 0;
    if (c.maxCount == null) return min + "..*";
    return c.maxCount === min ? String(min) : min + ".." + c.maxCount;
  }

  /**
   * The model of `shapes` (the outline's, as the draft makes them) in `layers` (all when
   * empty): per shape its name, classes, layer, instances, `parents` (shape IRIs, from
   * `parentsOf(iri)`), attributes and links to the other shapes drawn.
   */
  function model(shapes, layers = [], parentsOf = () => []) {
    const kept = shapes.filter((s) => !layers.length || layers.includes(s.layer));
    const byClass = (c) => (kept.find((s) => (s.classes || []).includes(c)) || {}).iri;
    const byIri = (i) => (kept.some((s) => s.iri === i) ? i : undefined);
    return {
      shapes: kept.map((s) => {
        const attributes = [];
        const links = [];
        for (const p of s.properties || []) {
          const c = p.constraints || {};
          const name = p.name || tail(p.path);
          const cls = p.class || c.class;
          const target = (c.node && byIri(c.node)) || (cls && byClass(cls));
          const m = multiplicity(c);
          if (target) links.push({ path: p.path, name, target, multiplicity: m });
          else attributes.push({ path: p.path, name, kind: tail(c.datatype || p.datatype || cls || c.nodeKind || ""), multiplicity: m });
        }
        const parents = [...new Set(parentsOf(s.iri).filter((p) => p !== s.iri && byIri(p)))];
        return { iri: s.iri, name: title(s), classes: s.classes || [], layer: s.layer, instances: s.instances ?? null, parents, attributes, links };
      }),
    };
  }

  /** A Mermaid class name: letters, digits and `_` only, not starting with a digit. */
  function mermaidName(text) {
    const s = String(text || "").replace(/[^A-Za-z0-9_]/g, "_");
    return !s || /^[0-9]/.test(s) ? "C" + s : s;
  }

  /** The model as a Mermaid `classDiagram`, as `GET …/shapes/diagram?format=mermaid` writes it. */
  function mermaid(m) {
    const names = new Map();
    const used = new Set();
    for (const s of m.shapes) {
      const base = mermaidName(s.name);
      let name = base;
      for (let n = 2; used.has(name); n++) name = base + "_" + n;
      used.add(name);
      names.set(s.iri, name);
    }
    let out = "classDiagram\n";
    for (const s of m.shapes) {
      out += `  class ${names.get(s.iri)} {\n`;
      for (const a of s.attributes) out += `    +${a.kind ? mermaidName(a.kind) + " " : ""}${mermaidName(a.name)} [${a.multiplicity}]\n`;
      out += "  }\n";
    }
    for (const s of m.shapes) {
      for (const p of s.parents) if (names.has(p)) out += `  ${names.get(p)} <|-- ${names.get(s.iri)}\n`;
      for (const l of s.links) if (names.has(l.target)) out += `  ${names.get(s.iri)} --> "${l.multiplicity}" ${names.get(l.target)} : ${mermaidName(l.name)}\n`;
    }
    return out;
  }

  // ---------- layout ----------
  const LINE = 16;
  const HEAD = 40;
  const MAX_LINES = 12;
  /** The lines a box shows: its attributes, the first MAX_LINES, then "+ n more". */
  function lines(s, withAttributes = true) {
    if (!withAttributes) return [];
    const all = s.attributes.map((a) => `${a.name}${a.kind ? " : " + a.kind : ""} [${a.multiplicity}]`);
    return all.length > MAX_LINES ? [...all.slice(0, MAX_LINES - 1), `+ ${all.length - MAX_LINES + 1} more`] : all;
  }
  /** A box's size for its name and lines, at about 7 px a character. */
  function size(s, withAttributes = true) {
    const ls = lines(s, withAttributes);
    const chars = Math.max(s.name.length + 4, ...ls.map((l) => l.length));
    return { w: Math.min(300, Math.max(150, chars * 7 + 24)), h: HEAD + ls.length * LINE + (ls.length ? 8 : 0) };
  }

  /**
   * Places the boxes on a grid, linked boxes near each other: a walk through the links and
   * superclasses from the best-linked box, row by row. `kept` positions ({iri: {x, y}}) stay.
   */
  function layout(m, { kept = {}, withAttributes = true, gap = 60 } = {}) {
    const near = new Map(m.shapes.map((s) => [s.iri, new Set()]));
    for (const s of m.shapes) {
      for (const t of [...s.parents, ...s.links.map((l) => l.target)]) {
        if (!near.has(t) || t === s.iri) continue;
        near.get(s.iri).add(t);
        near.get(t).add(s.iri);
      }
    }
    const order = [];
    const seen = new Set();
    const byDegree = [...m.shapes].sort((a, b) => near.get(b.iri).size - near.get(a.iri).size || a.name.localeCompare(b.name));
    for (const start of byDegree) {
      if (seen.has(start.iri)) continue;
      const queue = [start.iri];
      seen.add(start.iri);
      while (queue.length) {
        const i = queue.shift();
        order.push(i);
        for (const n of [...near.get(i)].sort()) if (!seen.has(n)) { seen.add(n); queue.push(n); }
      }
    }
    const sizes = new Map(m.shapes.map((s) => [s.iri, size(s, withAttributes)]));
    const cols = Math.max(1, Math.ceil(Math.sqrt(order.length * 1.6)));
    const pos = {};
    let x = gap / 2;
    let y = gap / 2;
    let rowH = 0;
    order.forEach((iri, i) => {
      if (i && i % cols === 0) { x = gap / 2; y += rowH + gap; rowH = 0; }
      const z = sizes.get(iri);
      pos[iri] = kept[iri] ? { ...kept[iri], ...z } : { x, y, ...z };
      x += z.w + gap;
      rowH = Math.max(rowH, z.h);
    });
    return pos;
  }

  /** The bounds of the placed boxes, with a margin. */
  function bounds(pos, margin = 30) {
    const all = Object.values(pos);
    if (!all.length) return { x: 0, y: 0, w: 400, h: 200 };
    const x0 = Math.min(...all.map((p) => p.x)) - margin;
    const y0 = Math.min(...all.map((p) => p.y)) - margin;
    const x1 = Math.max(...all.map((p) => p.x + p.w)) + margin;
    const y1 = Math.max(...all.map((p) => p.y + p.h)) + margin;
    return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
  }

  /** Where the line from the centre of box `a` towards the centre of box `b` leaves `a`. */
  function edgePoint(a, b) {
    const ax = a.x + a.w / 2, ay = a.y + a.h / 2;
    const dx = b.x + b.w / 2 - ax, dy = b.y + b.h / 2 - ay;
    if (!dx && !dy) return { x: ax, y: ay };
    const t = Math.min(dx ? a.w / 2 / Math.abs(dx) : Infinity, dy ? a.h / 2 / Math.abs(dy) : Infinity);
    return { x: ax + dx * t, y: ay + dy * t };
  }

  return { multiplicity, model, mermaid, mermaidName, lines, size, layout, bounds, edgePoint, LINE, HEAD };
});
