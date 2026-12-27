// A small Turtle reader for the UI's tests (enterprise#119): enough of Turtle for SHACL shapes
// (prefixes, IRIs, prefixed names, `a`, `;`, `,`, `[ … ]`, `( … )`, strings, numbers,
// booleans and `"…"^^type`), and a canonical text of the description of a node, so that two Turtle texts whose
// blank nodes form trees can be compared as graphs. Test-only: the server reads the real Turtle.
"use strict";

const RDF = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XSD = "http://www.w3.org/2001/XMLSchema#";

function tokens(text) {
  const re = /\s+|#[^\n]*|<([^>]*)>|"((?:[^"\\]|\\.)*)"|([+-]?\d+\.\d+|[+-]?\d+)(?![\w:])|(@prefix)|([A-Za-z][\w-]*)?:([\w.-]*[\w-])?|(true|false|a)(?![\w:])|([;,.\[\]()]|\^\^)/y;
  const out = [];
  let m;
  while (re.lastIndex < text.length) {
    const at = re.lastIndex;
    if (!(m = re.exec(text))) throw new Error(`Turtle: unexpected text at ${at}: ${text.slice(at, at + 20)}`);
    if (m[1] !== undefined) out.push({ iri: m[1] });
    else if (m[2] !== undefined) out.push({ lit: JSON.parse(`"${m[2]}"`), dt: XSD + "string" });
    else if (m[3] !== undefined) out.push({ lit: m[3], dt: XSD + (m[3].includes(".") ? "decimal" : "integer") });
    else if (m[4]) out.push({ kw: "@prefix" });
    else if (m[7] === "a") out.push({ iri: RDF + "type" });
    else if (m[7]) out.push({ lit: m[7], dt: XSD + "boolean" });
    else if (m[8]) out.push({ p: m[8] });
    else if (m[0].includes(":") && !/^\s|^#/.test(m[0])) out.push({ pname: [m[5] || "", m[6] || ""] });
  }
  return out;
}

/** The triples of a Turtle text: [{s, p, o}] with terms {iri} | {bnode} | {lit, dt}. */
function parse(text) {
  const ts = tokens(text);
  const prefixes = {};
  const triples = [];
  let i = 0;
  let blank = 0;
  const peek = () => ts[i];
  const take = (p) => {
    const t = ts[i++];
    if (p && (!t || t.p !== p)) throw new Error(`Turtle: expected ${p}`);
    return t;
  };
  const term = (t) => {
    if (t.pname) {
      if (!(t.pname[0] in prefixes)) throw new Error(`Turtle: unknown prefix ${t.pname[0]}`);
      return { iri: prefixes[t.pname[0]] + t.pname[1] };
    }
    return t.iri !== undefined ? { iri: t.iri } : { lit: t.lit, dt: t.dt };
  };
  function object() {
    const t = take();
    if (t.p === "[") {
      const b = { bnode: blank++ };
      if (peek().p !== "]") predicates(b);
      take("]");
      return b;
    }
    if (t.p === "(") {
      const items = [];
      while (peek().p !== ")") items.push(object());
      take(")");
      let list = { iri: RDF + "nil" };
      for (const item of items.reverse()) {
        const b = { bnode: blank++ };
        triples.push({ s: b, p: { iri: RDF + "first" }, o: item }, { s: b, p: { iri: RDF + "rest" }, o: list });
        list = b;
      }
      return list;
    }
    const value = term(t);
    if (t.lit !== undefined && peek() && peek().p === "^^") { take(); value.dt = term(take()).iri; }
    return value;
  }
  function predicates(s) {
    for (;;) {
      const p = term(take());
      for (;;) {
        triples.push({ s, p, o: object() });
        if (peek() && peek().p === ",") { take(); continue; }
        break;
      }
      if (peek() && peek().p === ";") {
        while (peek() && peek().p === ";") take();
        if (peek() && (peek().p === "." || peek().p === "]")) return;
        continue;
      }
      return;
    }
  }
  while (i < ts.length) {
    if (peek().kw === "@prefix") {
      take();
      const name = take().pname[0];
      prefixes[name] = take().iri;
      take(".");
      continue;
    }
    const s = peek().p === "[" ? object() : term(take());
    predicates(s);
    take(".");
  }
  return triples;
}

/** A canonical text of what a Turtle text says about `iri`, blank nodes followed as trees. */
function describe(text, iri) {
  const triples = parse(text);
  const key = (t) => (t.iri !== undefined ? `<${t.iri}>` : t.bnode !== undefined ? `_:${t.bnode}` : `${JSON.stringify(t.lit)}^^${t.dt}`);
  const of = (node, seen) => {
    if (node.bnode === undefined) return key(node);
    if (seen.has(node.bnode)) throw new Error("Turtle: a blank node cycle");
    seen = new Set(seen).add(node.bnode);
    const lines = triples.filter((t) => t.s.bnode === node.bnode).map((t) => `${key(t.p)} ${of(t.o, seen)}`);
    return `[ ${lines.sort().join(" ; ")} ]`;
  };
  const lines = triples.filter((t) => t.s.iri === iri).map((t) => `${key(t.p)} ${of(t.o, new Set())}`);
  return lines.sort().join(" ;\n");
}

module.exports = { parse, describe };
