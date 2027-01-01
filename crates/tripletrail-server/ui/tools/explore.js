// The Explore page (#226): start at a resource and walk out from it, as a node-link graph.
// An ES module: the shell calls its render(ui, args). No library: the
// graph is SVG, laid out by a small force simulation.
//
// /$/ui/explore/{dataset}?iri=IRI[&open=IRI,…][&groups=IRI|DIR|PREDICATE|PAGES,…][&hide=IRI,…]
//
// Everything is read through the dataset's SPARQL endpoint with the caller's credentials, so
// access control applies as it does to any query. A node's links are grouped by predicate
// and direction: a group of at most INLINE neighbours is drawn at once, a larger one as one
// group node with its count, which opens a page of PAGE neighbours at a time. The link holds
// the start, the opened nodes and groups and the hidden nodes, so it reopens the same view.

import { elsewhere } from "../core/kit.js";

const RDF_TYPE = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const SUBCLASS = "http://www.w3.org/2000/01/rdf-schema#subClassOf";
const RDF_FIRST = "http://www.w3.org/1999/02/22-rdf-syntax-ns#first";
const RDF_REST = "http://www.w3.org/1999/02/22-rdf-syntax-ns#rest";
const RDF_NIL = "http://www.w3.org/1999/02/22-rdf-syntax-ns#nil";
/** The most list cells read for the lists of a group: past it, they stay blank nodes. */
const MAX_LIST_CELLS = 5000;
const AS_WKT = "http://www.opengis.net/ont/geosparql#asWKT";
/** WKT geometry types as a label writes them. */
const WKT_TYPES = ["Point", "LineString", "Polygon", "MultiPoint", "MultiLineString", "MultiPolygon", "GeometryCollection",
  "CircularString", "CompoundCurve", "CurvePolygon", "MultiCurve", "MultiSurface", "PolyhedralSurface", "Triangle", "TIN"];
const LABELS = [
  "http://www.w3.org/2000/01/rdf-schema#label",
  "http://www.w3.org/2004/02/skos/core#prefLabel",
  "http://schema.org/name",
  "https://schema.org/name",
  "http://purl.org/dc/terms/title",
];
/** Neighbours of a group drawn at once, without a group node. */
const INLINE = 8;
/** Neighbours a group node opens per page. */
const PAGE = 50;
/** Nodes on the page at most: expanding past it asks to hide or collapse first. */
const MAX_NODES = 1500;
/** Literals listed in the side panel. */
const MAX_LITERALS = 200;
/** The longest path the path search looks for, in links. */
const MAX_PATH = 8;
/** Colours of the classes, by first class (Tableau 10). */
const COLOURS = ["#4e79a7", "#f28e2b", "#e15759", "#76b7b2", "#59a14f", "#edc948", "#b07aa1", "#ff9da7", "#9c755f", "#bab0ac"];
const SVG = "http://www.w3.org/2000/svg";
/**
 * How the graph is drawn (#1219), as the Query page's graph view offers it, kept in the
 * browser: edges straight or curved; edge labels as names, symbols or none; node labels;
 * node size.
 */
const VIEW_KEY = "tripletrail-explore-view";
const VIEW_DEFAULT = { edges: "straight", edgeLabels: "name", nodeLabels: true, size: "m" };
const SIZES = { s: 0.7, m: 1, l: 1.4 };
function viewOptions() {
  let v = {};
  try { v = JSON.parse(localStorage.getItem(VIEW_KEY) || "{}") || {}; } catch (e) { v = {}; }
  const o = { ...VIEW_DEFAULT, ...v };
  if (!["straight", "curved"].includes(o.edges)) o.edges = "straight";
  if (!["name", "symbol", "none"].includes(o.edgeLabels)) o.edgeLabels = "name";
  if (!(o.size in SIZES)) o.size = "m";
  o.nodeLabels = o.nodeLabels !== false;
  return o;
}
function keepViewOptions(o) {
  try { localStorage.setItem(VIEW_KEY, JSON.stringify(o)); } catch (e) { /* storage off */ }
}
/** Short symbols of common predicates, for edge labels as symbols (the Query page's graph view's). */
const SYMBOLS = {
  "http://www.w3.org/1999/02/22-rdf-syntax-ns#type": "a",
  "http://www.w3.org/2000/01/rdf-schema#label": "lbl",
  "http://www.w3.org/2000/01/rdf-schema#comment": "cmt",
  "http://www.w3.org/2000/01/rdf-schema#subClassOf": "⊂",
  "http://www.w3.org/2000/01/rdf-schema#subPropertyOf": "⊆",
  "http://www.w3.org/2000/01/rdf-schema#seeAlso": "see",
  "http://www.w3.org/2002/07/owl#sameAs": "≡",
  "http://www.w3.org/2002/07/owl#equivalentClass": "≅",
  "http://www.w3.org/2002/07/owl#inverseOf": "⇄",
  "http://www.w3.org/2004/02/skos/core#prefLabel": "★",
  "http://www.w3.org/2004/02/skos/core#altLabel": "☆",
  "http://www.w3.org/2004/02/skos/core#broader": "↑",
  "http://www.w3.org/2004/02/skos/core#narrower": "↓",
  "http://www.w3.org/2004/02/skos/core#related": "↔",
  "http://www.w3.org/2004/02/skos/core#exactMatch": "≡",
  "http://www.w3.org/2004/02/skos/core#closeMatch": "≈",
  "http://purl.org/dc/terms/title": "ttl",
  "http://purl.org/dc/terms/creator": "by",
  "http://purl.org/dc/terms/subject": "sbj",
  "http://xmlns.com/foaf/0.1/knows": "⟷",
  "http://www.opengis.net/ont/geosparql#hasGeometry": "geo",
  "http://www.opengis.net/ont/geosparql#asWKT": "wkt",
};
/** An edge's path: a line, or a bend to the right of its direction; and its label's point. */
function edgeShape(a, b, curved) {
  if (!curved) return { d: "M" + a.x + " " + a.y + " L" + b.x + " " + b.y, x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 - 3 };
  const dx = b.x - a.x, dy = b.y - a.y;
  const cx = (a.x + b.x) / 2 - dy * 0.2, cy = (a.y + b.y) / 2 + dx * 0.2;
  return { d: "M" + a.x + " " + a.y + " Q" + cx + " " + cy + " " + b.x + " " + b.y,
    x: 0.25 * a.x + 0.5 * cx + 0.25 * b.x, y: 0.25 * a.y + 0.5 * cy + 0.25 * b.y - 3 };
}

let ui = null;
let state = null;
/** The shapes profiles the page reads with (`profile=`, #1367), from its link. */
let profiles = [];
/** The query of the Explore page that starts at `iri`, with the page's profiles. */
const startAt = (iri) => withProfiles({ iri }).toString();
/** `params` with the page's profiles. */
function withProfiles(params) {
  const q = new URLSearchParams(params || {});
  for (const p of profiles) q.append("profile", p);
  return q;
}
/** Open page (#1502): in the tools app its Describe tool, in the same tab (Back returns
 *  here); in the admin UI, which has no describe page of its own, the server's describe page
 *  in a new tab. */
function openPage(iri) {
  const { el } = ui;
  const q = withProfiles({ iri }).toString();
  if (ui.ctx.app === "tools") {
    return el("a", { class: "btn small", href: ui.ctx.link("describe", state.ds, q),
      onclick: (e) => { if (e.ctrlKey || e.metaKey || e.shiftKey || e.button) return; e.preventDefault(); ui.go("describe/" + encodeURIComponent(state.ds) + "?" + q); } }, "Open page");
  }
  return el("a", { class: "btn small", href: "/" + encodeURIComponent(state.ds) + "/describe?" + q, target: "_blank", rel: "noopener" }, "Open page");
}
const page = () => document.getElementById("page-explore");

// ---------- SPARQL ----------
/** The caller's headers: the admin token, and whom to run as ("view as", #205). */
const headers = () => ui.viewAs.headers();
/** An IRI as SPARQL, or null when it cannot be written as one. */
const iriRef = (iri) => (/[\s<>"{}|^`\\]/.test(iri) ? null : "<" + iri + ">");
async function select(query, ds = state.ds, signal) {
  const r = await ui.fetch("/" + encodeURIComponent(ds) + "/sparql", {
    method: "POST", signal,
    headers: { "Content-Type": "application/sparql-query", Accept: "application/sparql-results+json", ...headers() },
    body: query,
  });
  const text = await r.text();
  if (!r.ok) throw new ui.ApiError(r.status, text.trim() || r.statusText);
  return JSON.parse(text).results.bindings;
}
/** A GET of the dataset's search API as JSON, as the caller. */
async function search(ds, what, params) {
  const r = await ui.fetch("/" + encodeURIComponent(ds) + "/search/" + what + "?" + withProfiles(params), { headers: headers() });
  const text = await r.text();
  if (!r.ok) throw new ui.ApiError(r.status, text.trim() || r.statusText);
  return JSON.parse(text);
}

// ---------- names ----------
/** The last part of an IRI, for a node without a label. */
function shortName(iri) {
  const tail = iri.replace(/[/#:]+$/, "").replace(/^.*[/#:]/, "");
  try { return decodeURIComponent(tail) || iri; } catch (e) { return tail || iri; }
}
const nodeId = (term) => (term.type === "bnode" ? "_:" + term.value : term.value);

// ---------- state ----------
/** A fresh view of `ds` from `start`. */
function fresh(ds, start) {
  return {
    ds, start,
    nodes: new Map(), // id -> node
    paths: [], // [from IRI, to IRI] of the paths shown, in order
    pathEdges: new Set(), // keys of the edges on a shown path
    nearest: null, // the last "Find nearest…" search (#1346): { spec, ends }
    nearestEdges: new Set(), // keys of the edges on the paths to its ends
    nearestFrom: null, // the node whose "Find nearest…" form is open
    pathFrom: null, // the node a path is to start from, once "Path from here" is picked
    look: viewOptions(), // how the graph is drawn (#1219)
    edges: new Map(), // "from|pred|to" -> edge
    groups: new Map(), // "iri|dir|pred" -> group
    open: new Set(), // expanded IRIs, in order
    openGroups: new Map(), // group key -> pages shown
    hidden: new Set(),
    hiddenPredicates: new Set(),
    hiddenClasses: new Set(),
    selected: null,
    classColour: new Map(),
    highlight: null, // the class whose nodes the legend highlights ("" for those without)
    view: { x: 0, y: 0, k: 1 },
    ticks: 0,
  };
}
/** A geometry's WKT type (`Point`), from its literal. */
function wktType(wkt) {
  const m = wkt.replace(/^\s*<[^>]*>\s*/, "").match(/^[A-Za-z]+/);
  if (!m) return null;
  return WKT_TYPES.find((t) => t.toUpperCase() === m[0].toUpperCase()) || m[0];
}
/**
 * Adds the node of `term` (near the node `near`). A blank node is named by the predicate
 * `via` that reaches it until it is described (#1056).
 */
function addNode(term, near, via) {
  const id = nodeId(term);
  let n = state.nodes.get(id);
  if (n) return n;
  // New neighbours go on a ring around the node they came from, spread by the golden angle,
  // so that only they need to settle (#1107).
  const k = near ? (near.children = (near.children || 0) + 1) : 0;
  const angle = near ? (near.ring ??= Math.random() * 2 * Math.PI) + k * 2.39996 : 0;
  const r = near ? 80 + 12 * Math.sqrt(k) : 0;
  n = {
    id, iri: term.type === "uri" ? term.value : null, blank: term.type === "bnode",
    label: term.value === RDF_NIL && term.type === "uri" ? "empty list" : term.type === "uri" ? shortName(term.value) : via ? shortName(via) : "blank node",
    classes: [], x: (near ? near.x : 0) + r * Math.cos(angle), y: (near ? near.y : 0) + r * Math.sin(angle),
    vx: 0, vy: 0, pinned: false, fresh: true,
  };
  state.nodes.set(id, n);
  return n;
}
function addEdge(from, pred, to) {
  const key = from.id + "|" + pred + "|" + to.id;
  if (!state.edges.has(key)) state.edges.set(key, { key, from, to, pred });
}

/** The links of `node` grouped by predicate and direction, with their counts. */
async function summary(node) {
  const x = iriRef(node.iri);
  if (!x) return [];
  const rows = await select(
    "SELECT ?p ?dir (COUNT(*) AS ?n) WHERE { { " + x + " ?p ?o FILTER(!isLiteral(?o)) BIND(\"out\" AS ?dir) } UNION { ?s ?p " + x +
    " BIND(\"in\" AS ?dir) } FILTER(?p != <" + RDF_TYPE + ">) } GROUP BY ?p ?dir ORDER BY ?dir ?p");
  return rows.map((b) => ({ pred: b.p.value, dir: b.dir.value, count: Number(b.n.value) }));
}
/** Page `k` (from 0) of the neighbours of `node` through `pred` in `dir`. */
async function neighbours(node, dir, pred, k, size) {
  const x = iriRef(node.iri);
  const p = iriRef(pred);
  if (!x || !p) return [];
  const pattern = dir === "out" ? x + " " + p + " ?o FILTER(!isLiteral(?o))" : "?o " + p + " " + x;
  const rows = await select("SELECT DISTINCT ?o WHERE { " + pattern + " } ORDER BY ?o LIMIT " + size + " OFFSET " + k * size);
  return rows.map((b) => b.o);
}
/**
 * Labels and classes of the blank nodes `node` reaches through `pred` in `dir` (a blank
 * node has no IRI to look it up by): its label, or the predicate with its class or its
 * geometry's WKT type, such as `hasGeometry · Point` (#1056).
 */
async function describeBlanks(node, dir, pred) {
  const blanks = [...state.nodes.values()].filter((n) => n.blank && !n.described);
  const x = iriRef(node.iri);
  const p = iriRef(pred);
  if (!blanks.length || !x || !p) return;
  const pattern = dir === "out" ? x + " " + p + " ?o" : "?o " + p + " " + x;
  const rows = await select("SELECT ?o ?c ?l ?w WHERE { " + pattern + " FILTER(isBlank(?o)) " +
    "OPTIONAL { ?o <" + RDF_TYPE + "> ?c FILTER(isIRI(?c)) } " +
    "OPTIONAL { VALUES ?lp { " + LABELS.map((l) => "<" + l + ">").join(" ") + " } ?o ?lp ?l } " +
    "OPTIONAL { ?o <" + AS_WKT + "> ?w } } LIMIT " + (MAX_NODES * 4));
  const byId = new Map(blanks.map((n) => [n.id, n]));
  const seen = new Map();
  for (const b of rows) {
    const n = byId.get(nodeId(b.o));
    if (!n) continue;
    const d = seen.get(n) || { classes: new Set(), label: null, wkt: null };
    seen.set(n, d);
    if (b.c) d.classes.add(b.c.value);
    if (b.l && !d.label) d.label = b.l.value;
    if (b.w && !d.wkt) d.wkt = wktType(b.w.value);
  }
  await learnSuperclasses([...seen.values()].map((d) => [...d.classes]));
  for (const [n, d] of seen) describe(n, d.label, [...d.classes], d.wkt, pred);
}
/**
 * The superclasses of each class met on a node of several, by dataset: `rdfs:subClassOf` in the
 * data, any number of steps up. A node takes its colour and its place in the legend from its
 * most specific class (#2037), as its describe page does.
 */
const superclasses = new Map();
const superclassesOf = () => {
  if (!superclasses.has(state.ds)) superclasses.set(state.ds, new Map());
  return superclasses.get(state.ds);
};
/** Looks up the superclasses of the classes in `lists`, one list per node, not known yet. */
async function learnSuperclasses(lists) {
  const known = superclassesOf();
  const todo = [...new Set(lists.filter((l) => new Set(l).size > 1).flat())].filter((c) => !known.has(c) && iriRef(c));
  if (!todo.length) return;
  // Without an answer the classes stay by name.
  const rows = await select("SELECT ?c ?s WHERE { VALUES ?c { " + todo.map(iriRef).join(" ") + " } ?c <" + SUBCLASS + ">+ ?s FILTER(isIRI(?s)) }").catch(() => null);
  if (!rows) return;
  for (const c of todo) known.set(c, new Set());
  for (const b of rows) known.get(b.c.value)?.add(b.s.value);
}
/** `classes` with those that have none of the others below them first, and else by IRI. */
function mostSpecificFirst(classes) {
  const known = superclassesOf();
  const below = new Map(classes.map((c) => [c, classes.filter((o) => o !== c && known.get(o)?.has(c)).length]));
  return classes.sort((a, b) => below.get(a) - below.get(b) || (a < b ? -1 : 1));
}
const classList = (b) => (b.cs && b.cs.value ? b.cs.value.split(" ") : []);
/**
 * Gives `n` its label and classes. A blank node without a label is named by the predicate
 * `via` with its first class or its geometry's WKT type (#1056).
 */
function describe(n, label, classes, wkt, via) {
  n.classes = mostSpecificFirst([...new Set(classes)]);
  if (n.list) {
    // A list keeps the name of its members.
  } else if (n.blank) {
    const kind = n.classes.length ? shortName(n.classes[0]) : wkt;
    n.label = label || (kind ? shortName(via) + " · " + kind : shortName(via));
  } else if (label) {
    n.label = label;
  }
  n.described = true;
}
/**
 * Finds the blank nodes `pattern` binds to ?o that start an rdf:List and draws each as one
 * node with its members in order (#1275), instead of a chain of blank nodes. A chain with a
 * cell of two firsts or rests, one that loops or does not end in rdf:nil stays a blank node.
 */
async function readLists(pattern) {
  // A list is a nicer name only: when its query fails, the blank nodes stay as they are.
  const rows = await select("SELECT ?o ?c ?f ?r WHERE { { " + pattern + " } FILTER(isBlank(?o)) ?o <" + RDF_REST + ">* ?c . ?c <" +
    RDF_FIRST + "> ?f ; <" + RDF_REST + "> ?r } LIMIT " + (MAX_LIST_CELLS + 1)).catch(() => null);
  if (!rows || rows.length > MAX_LIST_CELLS) return;
  const cells = new Map(); // head -> cell -> { f, r } (null for a cell read twice)
  for (const b of rows) {
    const head = nodeId(b.o), id = nodeId(b.c);
    const chain = cells.get(head) || new Map();
    cells.set(head, chain);
    chain.set(id, chain.has(id) ? null : { f: b.f, r: b.r });
  }
  for (const [head, chain] of cells) {
    const n = state.nodes.get(head);
    if (!n || !n.blank) continue;
    const members = [], seen = new Set();
    let id = head, ok = false;
    while (!seen.has(id)) {
      seen.add(id);
      const cell = chain.get(id);
      if (!cell) break;
      members.push(cell.f);
      if (cell.r.type === "uri" && cell.r.value === RDF_NIL) { ok = true; break; }
      if (cell.r.type !== "bnode") break;
      id = nodeId(cell.r);
    }
    if (!ok) continue;
    n.list = members;
    n.label = "(" + members.map(memberName).join(" ") + ")";
    n.described = true;
  }
}
/** A member of a list as the node's name writes it. */
const memberName = (t) => (t.type === "uri" ? shortName(t.value) : t.type === "bnode" ? "[…]" : t.value);
/**
 * SPARQL that picks of a group's labels (?l) the one that suits this browser best, as the server
 * does for the other pages (#2211): its languages in their order, then English, then no language,
 * then any, and of several as good the least. The rank is written before each label, so that the
 * least of all is the one.
 */
function bestLabel(languages = navigator.languages && navigator.languages.length ? navigator.languages : [navigator.language || "en"]) {
  const wanted = [...new Set(languages.map((l) => String(l).toLowerCase()).filter((l) => /^[a-z]{1,8}(-[a-z0-9]{1,8})*$/.test(l)))].slice(0, 8);
  const primary = (l) => l.split("-")[0];
  const digit = (n) => "\"" + n.toString(36) + "\"";
  const after = 2 * wanted.length;
  let rank = "IF(LANG(?l) = \"\", " + digit(after + 1) + ", " + digit(after + 2) + ")";
  if (!wanted.some((l) => primary(l) === "en")) rank = "IF(LANGMATCHES(LANG(?l), \"en\"), " + digit(after) + ", " + rank + ")";
  // Each language itself first, then any of the same primary language: `fr-BE` takes `fr`.
  for (let i = wanted.length - 1; i >= 0; i--) {
    rank = "IF(LCASE(LANG(?l)) = \"" + wanted[i] + "\", " + digit(2 * i) + ", IF(LANGMATCHES(LANG(?l), \"" + primary(wanted[i]) + "\"), " + digit(2 * i + 1) + ", " + rank + "))";
  }
  return "SUBSTR(MIN(CONCAT(COALESCE(" + rank + ", \"z\"), STR(?l))), 2)";
}

/** The optional patterns that give `?o` a label (?l), its classes (?c) and a WKT (?w). */
const DESCRIBE_O = "OPTIONAL { VALUES ?lp { " + LABELS.map((l) => "<" + l + ">").join(" ") + " } ?o ?lp ?l } " +
  "OPTIONAL { ?o <" + RDF_TYPE + "> ?c FILTER(isIRI(?c)) } OPTIONAL { FILTER(isBlank(?o)) ?o <" + AS_WKT + "> ?w } ";
/**
 * Draws all the neighbours of the small `groups` of `node` (each of at most INLINE) from one
 * query, which also names them, instead of a query or two per group (#1107).
 */
async function openSmall(node, groups) {
  const x = iriRef(node.iri);
  const byKey = new Map();
  const preds = { out: [], in: [] };
  for (const g of groups) {
    const p = iriRef(g.pred);
    if (!x || !p) continue;
    byKey.set(g.dir + "|" + g.pred, g);
    preds[g.dir].push(p);
  }
  if (!byKey.size) return;
  const branches = [];
  if (preds.out.length) branches.push("{ VALUES ?p { " + preds.out.join(" ") + " } " + x + " ?p ?o FILTER(!isLiteral(?o)) BIND(\"out\" AS ?dir) }");
  if (preds.in.length) branches.push("{ VALUES ?p { " + preds.in.join(" ") + " } ?o ?p " + x + " BIND(\"in\" AS ?dir) }");
  const rows = await select("SELECT ?dir ?p ?o (" + bestLabel() + " AS ?label) (GROUP_CONCAT(DISTINCT STR(?c); separator=\" \") AS ?cs) (SAMPLE(?w) AS ?wkt) " +
    "WHERE { " + branches.join(" UNION ") + " " + DESCRIBE_O + "} GROUP BY ?dir ?p ?o ORDER BY ?dir ?p ?o");
  await learnSuperclasses(rows.map(classList));
  const names = await shapeNames(rows.filter((b) => b.o.type === "uri").map((b) => [b.o.value, classList(b)]));
  for (const b of rows) {
    const g = byKey.get(b.dir.value + "|" + b.p.value);
    if (!g) continue;
    const other = addNode(b.o, node, g.pred);
    if (g.dir === "out") addEdge(node, g.pred, other);
    else addEdge(other, g.pred, node);
    if (!other.described) {
      describe(other, names.get(b.o.value) || (b.label ? b.label.value : null), classList(b),
        b.wkt ? wktType(b.wkt.value) : null, g.pred);
    }
  }
  for (const g of byKey.values()) g.shown = g.count;
  if (rows.some((b) => b.o.type === "bnode" && !state.nodes.get(nodeId(b.o))?.list)) await readLists(branches.join(" UNION "));
}

/** Expands `node`: its groups, small ones drawn at once. */
async function expand(node, quiet) {
  if (!node.iri || state.open.has(node.iri)) return;
  const had = new Set(state.nodes.keys());
  state.open.add(node.iri);
  const groups = await summary(node);
  // The small groups come in one query, the opened pages of large ones beside it (#1107).
  const small = [], paged = [];
  let room = MAX_NODES - state.nodes.size, full = false;
  for (const g of groups) {
    const key = node.iri + "|" + g.dir + "|" + g.pred;
    const group = { key, node, dir: g.dir, pred: g.pred, count: g.count, shown: 0 };
    state.groups.set(key, group);
    if (g.count <= INLINE) {
      if (g.count > room) { full = true; continue; }
      room -= g.count;
      small.push(group);
    } else if (state.openGroups.has(key)) {
      paged.push(group);
    }
  }
  if (full) ui.toast("At most " + MAX_NODES.toLocaleString() + " nodes: hide or collapse some first.", "bad");
  await Promise.all([openSmall(node, small), ...paged.map((g) => openGroup(g, state.openGroups.get(g.key), true))]);
  if (quiet) return;
  await describeNodes();
  restart();
  // What it opened, with the node itself (#2627).
  const opened = [...[...state.nodes.keys()].filter((id) => !had.has(id)), ...[...state.groups.values()].filter((g) => g.node === node).map((g) => g.key)];
  if (opened.length) show([node.id, ...opened], true);
  save();
}
/** Shows `pages` pages of `group`'s neighbours. */
async function openGroup(group, pages, quiet) {
  const size = group.count <= INLINE ? INLINE : PAGE;
  const want = Math.min(group.count, pages * size);
  if (state.nodes.size + (want - group.shown) > MAX_NODES) {
    ui.toast("At most " + MAX_NODES.toLocaleString() + " nodes: hide or collapse some first.", "bad");
    return;
  }
  const requests = [];
  for (let k = Math.floor(group.shown / size); k * size < want; k++) requests.push(neighbours(group.node, group.dir, group.pred, k, size));
  let blanks = false;
  for (const terms of await Promise.all(requests)) {
    for (const term of terms) {
      const other = addNode(term, group.node, group.pred);
      if (other.blank && !other.list) blanks = true;
      if (group.dir === "out") addEdge(group.node, group.pred, other);
      else addEdge(other, group.pred, group.node);
    }
  }
  await describeBlanks(group.node, group.dir, group.pred);
  const x = iriRef(group.node.iri), p = iriRef(group.pred);
  // Only when this page drew a blank node that is not a list yet: the query reads the group.
  if (blanks && x && p) await readLists(group.dir === "out" ? x + " " + p + " ?o" : "?o " + p + " " + x);
  group.shown = want;
  if (group.count > INLINE) state.openGroups.set(group.key, Math.ceil(want / size));
  if (!quiet) { await describeNodes(); restart(); save(); }
}
/** Collapses `node`: the nodes only it led to go, with their own expansions. */
function collapse(node) {
  if (!node.iri) return;
  state.open.delete(node.iri);
  for (const [key, g] of state.groups) if (g.node === node) { state.groups.delete(key); state.openGroups.delete(key); }
  prune();
  restart(); save();
}
/** Drops the edges of groups that are no longer open, and the nodes nothing reaches. */
function prune() {
  const startId = state.start;
  for (const [key, e] of state.edges) {
    const owner = (n, dir) => n.iri && state.open.has(n.iri) && state.groups.has(n.iri + "|" + dir + "|" + e.pred) &&
      state.groups.get(n.iri + "|" + dir + "|" + e.pred).shown > 0;
    if (!owner(e.from, "out") && !owner(e.to, "in") && !onPath(key)) state.edges.delete(key);
  }
  // What the start reaches over the remaining edges.
  const reach = new Set([startId]);
  let grown = true;
  while (grown) {
    grown = false;
    for (const e of state.edges.values()) {
      if (reach.has(e.from.id) !== reach.has(e.to.id)) { reach.add(e.from.id); reach.add(e.to.id); grown = true; }
    }
  }
  for (const id of [...state.nodes.keys()]) {
    if (!reach.has(id)) {
      const n = state.nodes.get(id);
      state.nodes.delete(id);
      if (n.iri) state.open.delete(n.iri);
    }
  }
  for (const [key, e] of state.edges) if (!state.nodes.has(e.from.id) || !state.nodes.has(e.to.id)) state.edges.delete(key);
  for (const [key, g] of state.groups) if (!state.nodes.has(g.node.id)) { state.groups.delete(key); state.openGroups.delete(key); }
}

/** The paths by which the dataset's shapes name the records of each class (`tts:labelPath`, a
 *  superclass's too), in SPARQL, but for the usual label properties, which are read anyway (#2253). */
async function labelPaths(ds = state.ds) {
  const list = await classesOf(ds).catch(() => []);
  return new Map(list.filter((c) => c.label && !LABELS.includes(c.label.replace(/^<|>$/g, ""))).map((c) => [c.class, c.label]));
}
/** The names that the shapes give the resources of `rows` ([IRI, its classes]), by IRI. */
async function shapeNames(rows) {
  const paths = await labelPaths();
  const names = new Map();
  if (!paths.size) return names;
  const byPath = new Map();
  for (const [iri, classes] of rows) {
    const c = iriRef(iri) && mostSpecificFirst([...new Set(classes)]).find((x) => paths.has(x));
    if (!c) continue;
    if (!byPath.has(paths.get(c))) byPath.set(paths.get(c), new Set());
    byPath.get(paths.get(c)).add(iriRef(iri));
  }
  await Promise.all([...byPath].map(async ([path, iris]) => {
    // Without an answer the nodes keep the names they have.
    const found = await select("SELECT ?o (SAMPLE(?l) AS ?label) WHERE { VALUES ?o { " + [...iris].join(" ") + " } ?o " + path +
      " ?l FILTER(isLiteral(?l)) } GROUP BY ?o").catch(() => []);
    for (const b of found) if (b.label) names.set(b.o.value, b.label.value);
  }));
  return names;
}

/** Labels and classes of the nodes that have none yet. */
async function describeNodes() {
  const todo = [...state.nodes.values()].filter((n) => n.iri && !n.described && iriRef(n.iri));
  const parts = [];
  for (let i = 0; i < todo.length; i += 200) parts.push(todo.slice(i, i + 200));
  // A label and the classes of each in one query per 200 nodes, the parts side by side.
  await Promise.all(parts.map(async (part) => {
    const rows = await select("SELECT ?o (" + bestLabel() + " AS ?label) (GROUP_CONCAT(DISTINCT STR(?c); separator=\" \") AS ?cs) WHERE { VALUES ?o { " +
      part.map((n) => iriRef(n.iri)).join(" ") + " } " + DESCRIBE_O + "} GROUP BY ?o");
    await learnSuperclasses(rows.map(classList));
    const names = await shapeNames(rows.map((b) => [b.o.value, classList(b)]));
    const byIri = new Map(part.map((n) => [n.iri, n]));
    for (const b of rows) {
      const n = byIri.get(b.o.value);
      if (n) describe(n, names.get(b.o.value) || (b.label ? b.label.value : null), classList(b), null);
    }
    for (const n of part) n.described = true;
  }));
}
/** Whether a triple starts or ends at `iri`. */
async function inData(iri) {
  const x = iriRef(iri);
  return (await select("SELECT ?p WHERE { { " + x + " ?p ?o } UNION { ?s ?p " + x + " } } LIMIT 1")).length > 0;
}
/**
 * Adds a shortest path from `a` to `b` (IRIs), over links of any predicate followed either
 * way (TripleTrail's path search, at most MAX_PATH links), leaving out rdf:type, hidden
 * predicates and blank nodes. Answers whether there was one.
 */
async function addPath(a, b, quiet) {
  const [x, y] = [iriRef(a), iriRef(b)];
  if (!x || !y || a === b) return false;
  const hidden = [...state.hiddenPredicates].map(iriRef).filter(Boolean);
  // Over every predicate but these, searched on the indexes from both ends (#819).
  const except = ["<" + RDF_TYPE + ">", ...hidden].join(" ");
  const rows = await select("PREFIX path: <http://w3id.org/tripletrail/path#> SELECT ?step ?from ?edge ?to WHERE { SERVICE <http://w3id.org/tripletrail/path> { " +
    "[] path:source " + x + " ; path:target " + y + " ; path:exceptPredicate (" + except + ") ; path:direction \"both\" ; path:maxLength " + MAX_PATH +
    " ; path:step ?step ; path:from ?from ; path:edge ?edge ; path:to ?to } } ORDER BY ?step");
  if (!rows.length) return false;
  const steps = rows.map((r) => [r.from.value, r.edge.value, r.to.value]);
  if (!(await drawPaths(a, [steps]))) return false;
  if (!state.paths.some(([f, t]) => f === a && t === b)) state.paths.push([a, b]);
  if (!quiet) { await describeNodes(); restart(); show([a, ...steps.map(([, , to]) => to)]); save(); }
  return true;
}
/**
 * Draws `paths` from the IRI `a`, each a list of [from, predicate, to] steps as the path
 * search walks them, highlighted. The search walks links either way: one query asks which
 * way each goes in the data. A path through a blank node is left out (no IRI to ask by).
 * Answers whether any was drawn.
 */
async function drawPaths(a, paths, signal, keys = state.pathEdges) {
  paths = paths.filter((steps) => steps.length && steps.every((st) => st.every((iri) => iriRef(iri))));
  if (!paths.length) return false;
  const both = new Set(paths.flat().flatMap(([f, p, t]) => ["(" + iriRef(f) + " " + iriRef(p) + " " + iriRef(t) + ")", "(" + iriRef(t) + " " + iriRef(p) + " " + iriRef(f) + ")"]));
  const found = await select("SELECT ?s ?p ?o WHERE { VALUES (?s ?p ?o) { " + [...both].join(" ") + " } ?s ?p ?o }", state.ds, signal);
  const there = new Set(found.map((r) => r.s.value + "|" + r.p.value + "|" + r.o.value));
  for (const steps of paths) {
    let prev = state.nodes.get(a) || addNode({ type: "uri", value: a });
    for (const [f, p, t] of steps) {
      const next = addNode({ type: "uri", value: t }, prev);
      const [s, o] = there.has(f + "|" + p + "|" + t) ? [prev, next] : [next, prev];
      addEdge(s, p, o);
      keys.add(s.id + "|" + p + "|" + o.id);
      prev = next;
    }
  }
  return true;
}
/** Whether the edge `key` is on a path shown: one asked for, or one to a nearest end. */
const onPath = (key) => state.pathEdges.has(key) || state.nearestEdges.has(key);
function clearPaths() {
  state.paths = [];
  state.pathEdges.clear();
  state.nearest = null;
  state.nearestEdges.clear();
  state.nearestBox = null;
  prune();
  restart(); save();
  const n = state.nodes.get(state.selected);
  select_(n || null);
}
// ---------- the nearest ends that meet a condition (#1346) ----------
/** The most matches the form asks for. */
const MAX_NEAREST = 50;
/** The kinds of condition, as the form names them. */
const CONDITIONS = { class: "Of the class", has: "That have the link", text: "Whose text matches", pattern: "That match a pattern" };
/** The form's fields when it first opens. */
const NEAREST_DEFAULT = { kind: "class", value: "", k: 5, max: MAX_PATH, follow: "all", preds: "" };
/** The IRIs written in `text`, bare or in `<>`, separated by spaces or commas. */
function iriList(text) {
  return String(text || "").split(/[\s,]+/).filter(Boolean).map((w) => {
    const iri = w.replace(/^<(.*)>$/, "$1");
    if (!isIri(iri) || !iriRef(iri)) throw new Error(w + " is not a full IRI.");
    return iri;
  });
}
/** A whole number from `low` to `high`, or an error that says so. */
function whole(v, low, high, what) {
  const n = Number(v);
  if (!Number.isInteger(n) || n < low || n > high) throw new Error(what + " takes a whole number from " + low + " to " + high + ".");
  return n;
}
/**
 * The query of the `spec.k` ends nearest to `spec.from` that meet the condition, with their
 * paths: TripleTrail's path search with `path:nearest` (#1345). The condition is a sub-select
 * of ?target alone, so a pattern can never bind the source or the path variables; it comes
 * before the SERVICE, where full-text search is allowed and gives the target its values. Links are
 * followed either way; rdf:type and the hidden links are left out unless only some are followed.
 */
function nearestQuery(spec) {
  const from = iriRef(spec.from);
  if (!from) throw new Error("This node has no IRI to start from.");
  const k = whole(spec.k, 1, MAX_NEAREST, "How many");
  const max = whole(spec.max, 1, MAX_PATH, "At most … links away");
  const value = String(spec.value || "").trim();
  let condition;
  if (spec.kind === "class" || spec.kind === "has") {
    const iris = iriList(value);
    if (iris.length !== 1) throw new Error(spec.kind === "class" ? "Pick a class." : "Give the link's IRI.");
    condition = spec.kind === "class" ? "?target a " + iriRef(iris[0]) + " ." : "?target " + iriRef(iris[0]) + " [] .";
  } else if (spec.kind === "text") {
    if (!value) throw new Error("Give the words to search for.");
    condition = "?target tt:search " + JSON.stringify(value) + " .";
  } else if (spec.kind === "pattern") {
    if (!/\?target\b/.test(value)) throw new Error("The pattern must use ?target, the end to find.");
    condition = value.split("\n").join("\n      ");
  } else {
    throw new Error("Pick a condition.");
  }
  const preds = spec.follow === "all" ? [] : iriList(spec.preds);
  if (spec.follow === "only" && !preds.length) throw new Error("Give the links to follow.");
  const left = [RDF_TYPE, ...state.hiddenPredicates, ...preds].filter((p, i, all) => iriRef(p) && all.indexOf(p) === i);
  const links = spec.follow === "only" ? "path:predicate (" + preds.map(iriRef).join(" ") + ")" : "path:exceptPredicate (" + left.map(iriRef).join(" ") + ")";
  return "# The " + k + " nearest " + (k === 1 ? "end" : "ends") + " from " + spec.from + " that meet a condition, as the Explore page asks for them\n" +
    "PREFIX path: <http://w3id.org/tripletrail/path#>\n" +
    (spec.kind === "text" ? "PREFIX tt: <http://w3id.org/tripletrail/fn#>\n" : "") +
    "PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>\n" +
    "PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>\n" +
    "SELECT ?target ?length ?step ?from ?edge ?to WHERE {\n" +
    "  {\n    SELECT DISTINCT ?target WHERE {\n      " + condition + "\n    }\n  }\n" +
    "  SERVICE <http://w3id.org/tripletrail/path> {\n" +
    "    [] path:source " + from + " ;\n" +
    "       path:target ?target ;\n" +
    "       path:nearest " + k + " ;\n" +
    "       path:minLength 1 ;\n" +
    "       path:maxLength " + max + " ;\n" +
    "       path:direction \"both\" ;\n" +
    "       " + links + " ;\n" +
    "       path:length ?length ;\n" +
    "       path:step ?step ; path:from ?from ; path:edge ?edge ; path:to ?to .\n" +
    "  }\n" +
    "}\nORDER BY ?length ?target ?step\n";
}
/**
 * Finds the ends `spec` asks for and draws them with their paths, highlighted. Answers them,
 * nearest first: `{ id, iri, length, drawn }`, `drawn` false for a path through a blank node.
 */
async function findNearest(spec, signal, quiet) {
  const rows = await select(nearestQuery(spec), state.ds, signal);
  const ends = new Map();
  for (const r of rows) {
    if (!r.target) continue;
    const id = nodeId(r.target);
    let e = ends.get(id);
    if (!e) ends.set(id, e = { id, iri: r.target.type === "uri" ? r.target.value : null, length: Number(r.length ? r.length.value : 0), steps: new Map(), drawn: true });
    if (r.step && r.from && r.edge && r.to) {
      if (r.from.type !== "uri" || r.to.type !== "uri") e.drawn = false;
      e.steps.set(Number(r.step.value), [r.from.value, r.edge.value, r.to.value]);
    }
  }
  const list = [...ends.values()].sort((a, b) => a.length - b.length);
  for (const e of list) if (!e.iri) e.drawn = false;
  const paths = list.filter((e) => e.drawn).map((e) => [...e.steps].sort((a, b) => a[0] - b[0]).map(([, st]) => st));
  state.nearestEdges = new Set();
  if (paths.length) await drawPaths(spec.from, paths, signal, state.nearestEdges);
  state.nearest = { spec: { ...spec }, ends: list.map(({ id, iri, length, drawn }) => ({ id, iri, length, drawn })) };
  if (!quiet) { await describeNodes(); restart(); show([spec.from, ...paths.flat().map(([, , to]) => to)]); save(); }
  return state.nearest.ends;
}
/** Whether the dataset's store answers full-text search (TripleTrail's store does, Oxigraph's not); yes when unsure. */
const textSearch = new Map();
function hasTextSearch(ds) {
  if (!textSearch.has(ds)) {
    // The tools app has no admin dataset page (the context gives none): then unsure, so yes.
    const info = ui.ctx.dataset(ds);
    textSearch.set(ds, !info ? Promise.resolve(true) : fetch(info, { headers: headers() })
      .then((r) => (r.ok ? r.json() : null)).then((d) => !d || !d.store || d.store === "tripletrail").catch(() => true));
  }
  return textSearch.get(ds);
}
/** The run of the form, while one runs: its AbortController. */
let nearestRun = null;
/**
 * The "Find nearest…" form of node `n`, kept while it is open so that its fields, status and
 * results stay as the panel redraws. Enter finds, Esc closes.
 */
function nearestForm(n) {
  if (state.nearestBox && state.nearestBox.dataset.node === n.id) return state.nearestBox;
  const { el } = ui;
  const spec = state.nearest && state.nearest.spec.from === n.iri ? state.nearest.spec : { ...NEAREST_DEFAULT, from: n.iri };
  const field = (label, input, hint) => (label && input.setAttribute("aria-label", label), el("label", { class: "ex-near-field small" }, el("span", {}, label), input, hint ? el("span", { class: "muted small" }, hint) : null));
  const kind = el("select", { name: "kind" }, ...Object.entries(CONDITIONS).map(([v, l]) => el("option", { value: v, selected: spec.kind === v }, l)));
  const cls = el("select", { name: "class" }, el("option", { value: "" }, "Loading classes…"));
  const value = el("input", { name: "value", autocomplete: "off", spellcheck: "false", value: spec.kind === "has" || spec.kind === "text" ? spec.value : "" });
  const pattern = el("textarea", { name: "pattern", rows: "3", spellcheck: "false", placeholder: "?target <https://example.org/rail#operatedBy> ?operator ." });
  if (spec.kind === "pattern") pattern.value = spec.value;
  const k = el("input", { name: "k", type: "number", min: "1", max: String(MAX_NEAREST), value: String(spec.k), required: true });
  const max = el("input", { name: "max", type: "number", min: "1", max: String(MAX_PATH), value: String(spec.max), required: true });
  const follow = el("select", { name: "follow" }, el("option", { value: "all", selected: spec.follow === "all" }, "Every link"),
    el("option", { value: "only", selected: spec.follow === "only" }, "Only these links"), el("option", { value: "except", selected: spec.follow === "except" }, "Every link but these"));
  const preds = el("input", { name: "preds", autocomplete: "off", spellcheck: "false", value: spec.preds || "", placeholder: "IRIs, separated by spaces" });
  const status = el("p", { class: "ex-near-status small", role: "status", "aria-live": "polite" });
  const results = el("ol", { class: "ex-near-results" });
  const find = el("button", { class: "btn small primary", type: "submit" }, "Find");
  const cancel = el("button", { class: "btn small", type: "button", hidden: true, onclick: () => nearestRun && nearestRun.abort() }, "Cancel");
  const asSparql = el("button", { class: "btn small", type: "button", onclick: () => {
    let q;
    try { q = nearestQuery(read()); } catch (e) { say(e.message, "error"); return; }
    try { sessionStorage.setItem("tripletrail-open-query", q); } catch (e) { /* the query page opens empty */ }
    ui.go("query/" + encodeURIComponent(state.ds));
  } }, "Open as SPARQL");
  const close = () => {
    if (nearestRun) nearestRun.abort();
    state.nearestFrom = null; state.nearestBox = null;
    select_(state.nodes.get(state.selected) || null).then(() => page().querySelector(".ex-near-open")?.focus());
  };
  const valueField = field("", value);
  const classField = field("Class", cls);
  const patternField = field("Pattern over ?target", pattern, "Write full IRIs; rdf: and rdfs: are known.");
  const predsField = field("Links to follow or leave out", preds);
  const shown = () => {
    classField.hidden = kind.value !== "class";
    valueField.hidden = kind.value !== "has" && kind.value !== "text";
    valueField.firstChild.textContent = kind.value === "has" ? "Link (IRI)" : "Words";
    value.setAttribute("aria-label", valueField.firstChild.textContent);
    value.placeholder = kind.value === "has" ? "https://example.org/rail#operatedBy" : "brussel*";
    patternField.hidden = kind.value !== "pattern";
    predsField.hidden = follow.value === "all";
  };
  kind.addEventListener("change", shown);
  follow.addEventListener("change", shown);
  const read = () => ({ from: n.iri, kind: kind.value, value: kind.value === "class" ? cls.value : kind.value === "pattern" ? pattern.value : value.value,
    k: Number(k.value), max: Number(max.value), follow: follow.value, preds: follow.value === "all" ? "" : preds.value });
  function say(text, kind) { status.textContent = text; status.className = "ex-near-status small" + (kind ? " " + kind : ""); }
  const list = (ends) => results.replaceChildren(...ends.map((e) => {
    const node = state.nodes.get(e.id);
    const name = node ? node.label : e.iri ? shortName(e.iri) : "a blank node";
    const away = e.length + (e.length === 1 ? " link" : " links") + " away";
    return el("li", {}, node && e.drawn
      ? el("button", { class: "link-btn", type: "button", title: e.iri || "", onclick: () => select_(node) }, name)
      : el("span", { title: e.iri || "" }, name),
    el("span", { class: "muted small" }, " · " + away + (e.drawn ? "" : ", through a blank node: not drawn")));
  }));
  const form = el("form", { class: "ex-near card", "aria-label": "Find the nearest nodes from " + n.label, onsubmit: async (ev) => {
    ev.preventDefault();
    if (nearestRun) return;
    let spec;
    try { spec = read(); nearestQuery(spec); } catch (e) { say(e.message, "error"); return; }
    const run = nearestRun = new AbortController();
    find.disabled = true; cancel.hidden = false; results.replaceChildren();
    say("Searching…");
    try {
      // A new search replaces the last one's matches.
      if (state.nearest) { state.nearest = null; state.nearestEdges.clear(); prune(); }
      const ends = await findNearest(spec, run.signal);
      say(ends.length ? "Found " + ends.length + (ends.length === 1 ? " match" : " matches") + ", nearest first."
        : "None found within " + spec.max + (Number(spec.max) === 1 ? " link." : " links."));
      list(ends);
    } catch (e) {
      if (run.signal.aborted) say("Cancelled.");
      else say(e.message || String(e), "error");
    } finally {
      if (nearestRun === run) nearestRun = null;
      find.disabled = false; cancel.hidden = true;
    }
  } },
    el("h3", {}, "Find nearest from " + n.label),
    el("p", { class: "muted small" }, "The nodes nearest to " + n.label + " that meet a condition, over links followed either way."),
    field("Condition", kind), classField, valueField, patternField,
    el("div", { class: "ex-near-row" }, field("How many", k), field("At most … links away", max)),
    field("Follow", follow), predsField,
    el("div", { class: "toolbar" }, find, cancel, asSparql, el("button", { class: "btn small", type: "button", onclick: close }, "Close")),
    status, results);
  form.dataset.node = n.id;
  form.addEventListener("keydown", (ev) => { if (ev.key === "Escape") { ev.preventDefault(); ev.stopPropagation(); close(); } });
  pattern.addEventListener("keydown", (ev) => { if (ev.key === "Enter" && (ev.ctrlKey || ev.metaKey)) { ev.preventDefault(); form.requestSubmit(); } });
  classesOf(state.ds).then((all) => {
    cls.replaceChildren(el("option", { value: "" }, "Pick a class"), ...all.map((c) => el("option", { value: c.class, title: c.class, selected: spec.kind === "class" && spec.value === c.class },
      c.title + (c.count != null ? " (" + Number(c.count).toLocaleString() + ")" : ""))));
  }).catch(() => cls.replaceChildren(el("option", { value: "" }, "No classes listed: use a pattern")));
  hasTextSearch(state.ds).then((yes) => {
    if (yes) return;
    kind.querySelector("option[value=text]")?.remove();
    if (kind.value === "text") kind.value = "class";
    shown();
  });
  if (state.nearest && state.nearest.spec.from === n.iri) {
    list(state.nearest.ends);
    say(state.nearest.ends.length ? state.nearest.ends.length + (state.nearest.ends.length === 1 ? " match" : " matches") + ", nearest first." : "None found.");
  }
  shown();
  state.nearestBox = form;
  return form;
}
const colourOf = (n) => {
  const c = n.classes[0];
  if (!c) return "var(--muted)";
  if (!state.classColour.has(c)) state.classColour.set(c, COLOURS[state.classColour.size % COLOURS.length]);
  return state.classColour.get(c);
};

// ---------- what is shown ----------
function visibleNode(n) {
  if (state.hidden.has(n.id)) return false;
  if (n.classes.length && n.classes.every((c) => state.hiddenClasses.has(c))) return false;
  return true;
}
function visibleEdges() {
  return [...state.edges.values()].filter((e) => !state.hiddenPredicates.has(e.pred) && visibleNode(e.from) && visibleNode(e.to));
}
/** The visible nodes: the start, and those a visible edge reaches. */
function visibleNodes(edges) {
  const ids = new Set([state.start]);
  for (const e of edges) { ids.add(e.from.id); ids.add(e.to.id); }
  return [...state.nodes.values()].filter((n) => ids.has(n.id) && visibleNode(n));
}
/** The group nodes: groups too large to draw at once, not fully shown yet. */
function visibleGroups() {
  return [...state.groups.values()].filter((g) => g.count > INLINE && g.shown < g.count && !state.hiddenPredicates.has(g.pred) &&
    visibleNode(g.node));
}

// ---------- layout ----------
/** Gives new group boxes a place next to their node. */
function placeGroups(groups) {
  for (const g of groups) {
    if (g.x == null) {
      const a = Math.random() * 2 * Math.PI;
      Object.assign(g, { x: g.node.x + 80 * Math.cos(a), y: g.node.y + 80 * Math.sin(a), vx: 0, vy: 0, fresh: true });
    }
  }
  return groups;
}

let frame = null;
/** Whether the user moved or zoomed the view since the layout last started. */
let userView = false;
/** Whether the view follows the layout while it settles: when a link is opened, not on expands. */
let following = false;
/** The nodes and group boxes to have in view while the layout settles: a found path, the nearest
 *  ends (#2036), or what a node opened. */
let toShow = null;
/** Whether they only have to be in view where they settle: a new node may leave it on its way. */
let whenStill = false;
/** Moves the view to the bodies of `ids` once one of them is outside it, until the layout settles.
 *  With `still` it waits until they hardly move, so that the view moves once, or not at all. */
function show(ids, still) {
  toShow = new Set(ids);
  whenStill = !!still;
}
/** Whether the body `b` is inside the canvas, whose rectangle is `r`. */
function inView(b, r) {
  const { k, x, y } = state.view;
  const [px, py] = [b.x * k + x, b.y * k + y];
  return px >= 12 && py >= 12 && px <= r.width - 12 && py <= r.height - 12;
}
/** Repulsion reaches this far. */
const REACH = 500;
/** The side of the grid's squares the layout buckets bodies in. */
const CELL = 125;
/**
 * Lets the new bodies settle (#1107): those added since the last layout, around the nodes
 * they came from. Bodies already placed stay where they are, so the picture keeps its shape.
 */
function restart(follow) {
  state.ticks = 0;
  userView = false;
  toShow = null;
  following = !!follow;
  if (!frame) frame = requestAnimationFrame(tick);
  draw();
  updateMap();
  updateToQuery();
}
function tick() {
  frame = null;
  if (!state) return;
  const edges = visibleEdges();
  const nodes = visibleNodes(edges);
  const groups = placeGroups(visibleGroups());
  const bodies = [...nodes, ...groups];
  const moving = new Set(bodies.filter((b) => b.fresh && !b.pinned && b !== dragging && b.id !== state.start));
  const alpha = Math.max(0.02, 1 - state.ticks / 300);
  // Repulsion on the moving bodies from those within REACH, through a grid of CELL squares:
  // exact from the bodies in the squares next to it, and from each farther square as one
  // body of its weight at its centre, so a frame costs about (moving × squares), not
  // (bodies²) (#1107).
  const grid = new Map();
  const cell = (v) => Math.floor(v / CELL);
  // A number for each square: strings would cost more than the forces.
  const at = (i, j) => i * 1048576 + j;
  for (const b of bodies) {
    const key = at(cell(b.x), cell(b.y));
    let c = grid.get(key);
    if (!c) grid.set(key, (c = { bodies: [], x: 0, y: 0 }));
    c.bodies.push(b); c.x += b.x; c.y += b.y;
  }
  const push = (a, dx, dy, weight) => {
    let d2 = dx * dx + dy * dy;
    if (d2 < 1) { dx = Math.random() - 0.5; dy = Math.random() - 0.5; d2 = 1; }
    if (d2 > REACH * REACH) return;
    const f = (1600 / d2) * alpha * weight;
    a.vx += dx * f; a.vy += dy * f;
  };
  const span = Math.ceil(REACH / CELL);
  for (const a of moving) {
    const cx = cell(a.x), cy = cell(a.y);
    for (let i = cx - span; i <= cx + span; i++) {
      for (let j = cy - span; j <= cy + span; j++) {
        const c = grid.get(at(i, j));
        if (!c) continue;
        if (Math.abs(i - cx) <= 1 && Math.abs(j - cy) <= 1) {
          for (const b of c.bodies) if (b !== a) push(a, a.x - b.x, a.y - b.y, 1);
        } else {
          const n = c.bodies.length;
          push(a, a.x - c.x / n, a.y - c.y / n, n);
        }
      }
    }
  }
  const spring = (a, b, len) => {
    if (!a.fresh && !b.fresh) return;
    const dx = b.x - a.x, dy = b.y - a.y;
    const d = Math.sqrt(dx * dx + dy * dy) || 1;
    const f = ((d - len) / d) * 0.06 * alpha;
    if (a.fresh) { a.vx += dx * f; a.vy += dy * f; }
    if (b.fresh) { b.vx -= dx * f; b.vy -= dy * f; }
  };
  for (const e of edges) spring(e.from, e.to, 90);
  for (const g of groups) spring(g.node, g, 70);
  let most = 0;
  for (const b of moving) {
    b.vx -= b.x * 0.002 * alpha; b.vy -= b.y * 0.002 * alpha;
    b.vx *= 0.6; b.vy *= 0.6;
    // At most 30 px a frame: a node pulled by many links at once does not overshoot.
    const speed = Math.hypot(b.vx, b.vy);
    if (speed > 30) { b.vx *= 30 / speed; b.vy *= 30 / speed; }
    b.x += b.vx; b.y += b.vy;
    most = Math.max(most, Math.abs(b.vx) + Math.abs(b.vy));
  }
  for (const b of bodies) if (!moving.has(b)) { b.vx = 0; b.vy = 0; }
  state.ticks++;
  // Settled: nothing moves more than a tenth of a pixel, or 300 frames.
  const done = !moving.size || state.ticks >= 300 || (state.ticks > 20 && most < 0.1);
  if (done) for (const b of bodies) b.fresh = false;
  // While a link opens, the view follows the layout unless the user took over.
  if (following && !userView && (state.ticks % 30 === 0 || done)) fit(true);
  if (toShow && !userView && (done || (whenStill ? state.ticks > 20 && most < 1 : state.ticks % 30 === 0))) {
    const found = [...nodes.filter((n) => toShow.has(n.id)), ...groups.filter((g) => toShow.has(g.key))];
    const r = svg && svg.getBoundingClientRect();
    if (r && r.width && found.some((n) => !inView(n, r))) fit(true, found);
  }
  if (done) toShow = null;
  move();
  if (!done) frame = requestAnimationFrame(tick);
}

/** Fits the view to `some` bodies, or all that is shown (at most 1.5 times), drawing it unless `quiet`. */
function fit(quiet, some) {
  if (!svg || !state) return;
  const bodies = (some || [...visibleNodes(visibleEdges()), ...visibleGroups()]).filter((b) => b.x != null);
  if (!bodies.length) return;
  const r = svg.getBoundingClientRect();
  if (!r.width || !r.height) return;
  const xs = bodies.map((b) => b.x), ys = bodies.map((b) => b.y);
  const [x0, x1, y0, y1] = [Math.min(...xs) - 110, Math.max(...xs) + 160, Math.min(...ys) - 30, Math.max(...ys) + 30];
  const k = Math.min(1.5, r.width / (x1 - x0), r.height / (y1 - y0));
  state.view = { k, x: r.width / 2 - ((x0 + x1) / 2) * k, y: r.height / 2 - ((y0 + y1) / 2) * k };
  if (!quiet) draw();
}

// ---------- drawing ----------
let svg = null, layer = null, dragging = null;
const svgEl = (tag, attrs = {}) => {
  const e = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs)) if (v != null) e.setAttribute(k, v);
  return e;
};
const predName = (p) => shortName(p);
/** The elements the last draw made, to move them while the layout settles. */
let drawn = null;
/** Sets the view's transform and the zoom classes. */
function view() {
  const v = state.view;
  layer.setAttribute("transform", "translate(" + v.x + "," + v.y + ") scale(" + v.k + ")");
  // Zoomed out, labels keep about 9 px on screen; edge labels go, and so do all below 0.2.
  layer.style.setProperty("--ex-label", Math.max(11, 9 / v.k).toFixed(1) + "px");
  layer.classList.toggle("ex-far", v.k < 0.6);
  layer.classList.toggle("ex-very-far", v.k < 0.2);
}
/**
 * Moves what the last draw made to where the bodies are now, without making the elements
 * again: a frame of the layout or a drag stays cheap with many nodes (#1107).
 */
function move() {
  if (!svg || !state) return;
  if (!drawn) { draw(); return; }
  view();
  const curved = state.look.edges === "curved";
  for (const [e, line, t] of drawn.edges) {
    const sh = edgeShape(e.from, e.to, curved);
    line.setAttribute("d", sh.d);
    if (t) { t.setAttribute("x", sh.x); t.setAttribute("y", sh.y); }
  }
  for (const [g, box, link] of drawn.groups) {
    box.setAttribute("transform", "translate(" + g.x + "," + g.y + ")");
    link.setAttribute("x1", g.node.x); link.setAttribute("y1", g.node.y);
    link.setAttribute("x2", g.x); link.setAttribute("y2", g.y);
  }
  for (const [n, g] of drawn.nodes) g.setAttribute("transform", "translate(" + n.x + "," + n.y + ")");
}
function draw() {
  if (!svg || !state) return;
  view();
  const edges = visibleEdges();
  const nodes = visibleNodes(edges);
  const groups = visibleGroups();
  const out = [];
  drawn = { edges: [], groups: [], nodes: [] };
  const look = state.look;
  const scale = SIZES[look.size];
  layer.classList.toggle("ex-no-labels", !look.nodeLabels);
  for (const e of edges) {
    const sh = edgeShape(e.from, e.to, look.edges === "curved");
    const line = svgEl("path", { d: sh.d, class: "ex-edge" + (onPath(e.key) ? " ex-path" : ""), "marker-end": "url(#ex-arrow)" });
    const title = svgEl("title");
    title.textContent = predName(e.pred) + " (" + e.pred + ")";
    line.append(title);
    out.push(line);
    let t = null;
    if (edges.length <= 150 && look.edgeLabels !== "none") {
      t = svgEl("text", { x: sh.x, y: sh.y, class: "ex-edge-label" });
      t.textContent = look.edgeLabels === "symbol" ? SYMBOLS[e.pred] || predName(e.pred) : predName(e.pred);
      out.push(t);
    }
    drawn.edges.push([e, line, t]);
  }
  for (const g of placeGroups(groups)) {
    const link = svgEl("line", { x1: g.node.x, y1: g.node.y, x2: g.x, y2: g.y, class: "ex-edge ex-group-edge" });
    out.push(link);
    const box = svgEl("g", { class: "ex-group", transform: "translate(" + g.x + "," + g.y + ")", tabindex: "0", role: "button" });
    box.dataset.group = g.key;
    const text = (g.dir === "in" ? "← " : "") + predName(g.pred) + " (" + (g.count - g.shown).toLocaleString() + (g.shown ? " more" : "") + ")";
    const f = Math.max(1, 9 / 11 / state.view.k); // the label's scale when zoomed out
    box.append(svgEl("rect", { x: (-4 - text.length * 3.3) * f, y: -11 * f, width: (8 + text.length * 6.6) * f, height: 22 * f, rx: 11 * f }));
    const t = svgEl("text", { y: 4 * f, "text-anchor": "middle" });
    t.textContent = text;
    box.append(t);
    const title = svgEl("title");
    title.textContent = "Show " + Math.min(PAGE, g.count - g.shown) + " more of " + g.pred + (g.dir === "in" ? " (incoming)" : "");
    box.append(title);
    out.push(box);
    drawn.groups.push([g, box, link]);
  }
  for (const n of nodes) {
    const open = n.iri && state.open.has(n.iri);
    const g = svgEl("g", {
      class: "ex-node" + (n.id === state.selected ? " selected" : "") + (n.pinned ? " pinned" : "") + (n.id === state.start ? " start" : "") +
        (state.highlight !== null && (n.classes[0] || "") !== state.highlight ? " ex-dim" : ""),
      transform: "translate(" + n.x + "," + n.y + ")", tabindex: "0", role: "button",
      "aria-label": n.label + (n.classes.length ? ", " + n.classes.map(className).join(", ") : ""),
    });
    g.dataset.node = n.id;
    g.append(svgEl("circle", { r: (n.id === state.start ? 11 : 8) * scale, fill: colourOf(n), "stroke-dasharray": n.blank ? "2 2" : null }));
    if (n.iri && !open) g.append(svgEl("circle", { r: 3 * scale, class: "ex-more" }));
    const t = svgEl("text", { x: 5 + 8 * scale, y: 4 });
    t.textContent = n.label.length > 40 ? n.label.slice(0, 39) + "…" : n.label;
    g.append(t);
    const title = svgEl("title");
    title.textContent = (n.iri || n.label) + (n.classes.length ? "\n" + n.classes.map(className).join(", ") : "");
    g.append(title);
    out.push(g);
    drawn.nodes.push([n, g]);
  }
  layer.replaceChildren(...out);
  const status = page().querySelector(".ex-status");
  if (status) status.textContent = nodes.length.toLocaleString() + " nodes, " + edges.length.toLocaleString() + " links shown";
  legend(nodes);
  listed = { nodes, edges };
  const first = state.nodes.get(state.start);
  svg.setAttribute("aria-label", "The graph around " + (first ? first.label : shortName(state.start)));
  if (page().querySelector(".ex-as-list")?.open) listView();
}

// ---------- the graph as a list (#46) ----------
let listed = { nodes: [], edges: [] };
/** Lists the nodes drawn, each with its links out, in the open "The graph as a list". */
function listView() {
  const list = page().querySelector(".ex-as-list-nodes");
  if (!list) return;
  const { el } = ui;
  const { nodes, edges } = listed;
  list.replaceChildren(...nodes.map((n) => {
    const out = edges.filter((e) => e.from.id === n.id);
    const into = edges.filter((e) => e.to.id === n.id);
    const open = () => {
      select_(n);
      if (n.iri && !state.open.has(n.iri)) expand(n).then(() => { if (state.selected === n.id) select_(n); }).catch(ui.fail);
    };
    return el("li", {},
      el("button", { type: "button", class: "link-btn", "aria-pressed": String(n.id === state.selected), onclick: open }, n.label),
      n.classes.length ? el("span", { class: "muted small" }, " " + n.classes.map(className).join(", ")) : null,
      out.length || into.length ? el("ul", {},
        out.map((e) => el("li", {}, el("span", { class: "muted" }, shortName(e.pred) + " → "), e.to.label)),
        into.map((e) => el("li", {}, el("span", { class: "muted" }, "← " + shortName(e.pred) + " of "), e.from.label))) : null);
  }));
}

// ---------- link ----------
function save() {
  if (!state) return;
  const q = new URLSearchParams({ iri: state.start });
  const opened = [...state.open].filter((i) => i !== state.start);
  if (opened.length) q.set("open", opened.join(" "));
  const groups = [...state.openGroups].map(([key, pages]) => key + "|" + pages);
  if (groups.length) q.set("groups", groups.join(" "));
  if (state.hidden.size) q.set("hide", [...state.hidden].join(" "));
  if (state.hiddenPredicates.size) q.set("hidePredicates", [...state.hiddenPredicates].join(" "));
  if (state.hiddenClasses.size) q.set("hideClasses", [...state.hiddenClasses].join(" "));
  if (state.showMap) q.set("map", "1");
  if (state.paths.length) q.set("paths", state.paths.map(([a, b]) => a + "|" + b).join(" "));
  // The condition and k, so the link finds the same list again (#1346).
  if (state.nearest) q.set("nearest", JSON.stringify(state.nearest.spec));
  for (const p of profiles) q.append("profile", p);
  const url = ui.ctx.link("explore", state.ds, q);
  if (url !== location.pathname + location.search) history.replaceState(null, "", url);
}
const words = (q, k) => (q.get(k) || "").split(" ").filter(Boolean);

/** Opens what the link holds: the start, then the opened nodes in order, then the groups. */
async function restore(q) {
  const start = addNode({ type: "uri", value: state.start });
  start.x = 0; start.y = 0;
  for (const [key, pages] of words(q, "groups").map((g) => { const i = g.lastIndexOf("|"); return [g.slice(0, i), Number(g.slice(i + 1)) || 1]; })) {
    state.openGroups.set(key, pages);
  }
  for (const id of words(q, "hide")) state.hidden.add(id);
  for (const p of words(q, "hidePredicates")) state.hiddenPredicates.add(p);
  for (const c of words(q, "hideClasses")) state.hiddenClasses.add(c);
  await expand(start, true);
  // The opened nodes level by level: those the graph reaches so far, a few at a time (#1107).
  const opened = words(q, "open");
  let todo = opened;
  while (todo.length) {
    const ready = todo.filter((iri) => state.nodes.has(iri));
    if (!ready.length) break;
    todo = todo.filter((iri) => !state.nodes.has(iri));
    await inParallel(ready, 6, (iri) => expand(state.nodes.get(iri), true));
  }
  // The link keeps them in its order.
  state.open = new Set([...[state.start, ...opened].filter((i) => state.open.has(i)), ...state.open]);
  for (const p of words(q, "paths").slice(0, 10)) {
    const i = p.indexOf("|");
    if (i > 0) await addPath(p.slice(0, i), p.slice(i + 1), true);
  }
  if (q.get("nearest")) {
    try {
      const spec = { ...NEAREST_DEFAULT, ...JSON.parse(q.get("nearest")) };
      await findNearest(spec, undefined, true);
      if (state.nodes.has(spec.from)) state.nearestFrom = spec.from;
    } catch (e) { ui.toast("The link's nearest search did not run: " + (e.message || e), "bad"); }
  }
  await describeNodes();
  select_(state.nearestFrom ? state.nodes.get(state.nearestFrom) : start);
  restart(true);
  save();
}
/** Runs `f` on each of `items`, at most `n` at a time. */
async function inParallel(items, n, f) {
  let next = 0;
  const worker = async () => { while (next < items.length) await f(items[next++]); };
  await Promise.all(Array.from({ length: Math.min(n, items.length) }, worker));
}

// ---------- side panel ----------
async function select_(n) {
  state.selected = n ? n.id : null;
  draw();
  updateMap();
  if (n && n.geometry !== undefined) followSelection(n);
  const panel = page().querySelector(".ex-panel");
  if (!n) { panel.replaceChildren(ui.el("p", { class: "muted" }, "Select a node.")); return; }
  const { el } = ui;
  const head = [
    el("h3", {}, n.label),
    n.iri ? el("p", { class: "mono small ex-iri with-copy" }, el("span", {}, n.iri), ui.copyButton(n.iri))
      : n.list ? el("p", { class: "muted small" }, "A list of " + n.list.length.toLocaleString() + (n.list.length === 1 ? " member" : " members") + ", in order:")
      : el("p", { class: "muted small" }, "A blank node: it can be shown, not expanded."),
    n.list ? el("ol", { class: "ex-list" }, n.list.map((t) => el("li", {}, t.type === "uri"
      ? el("a", { href: ui.ctx.link("explore", state.ds, startAt(t.value)), title: t.value,
        onclick: (e) => { e.preventDefault(); ui.go("explore/" + encodeURIComponent(state.ds) + "?" + startAt(t.value)); } }, shortName(t.value))
      : t.type === "bnode" ? el("span", { class: "muted" }, "a blank node")
      : el("span", {}, t.value, t["xml:lang"] ? el("span", { class: "muted small" }, " @" + t["xml:lang"]) : null)))) : null,
    n.classes.length ? el("p", { class: "small" }, "Type: ", ...n.classes.flatMap((c, i) => [i ? ", " : "", el("span", { title: c }, shortName(c))])) : null,
    // How To query writes the node (#1110).
    el("div", { class: "ex-query-node small" },
      n.iri && iriRef(n.iri) ? el("label", { title: "To query writes this node as its IRI, not as a variable" },
        el("input", { type: "checkbox", class: "ex-keep-iri", checked: !!n.keep, onchange: (ev) => { n.keep = ev.target.checked; } }), " Keep this IRI in To query") : null,
      n.classes.length ? el("label", { title: "To query adds this node's classes to the pattern" },
        el("input", { type: "checkbox", class: "ex-add-class", checked: !!n.typed, onchange: (ev) => { n.typed = ev.target.checked; } }), " Add its class in To query") : null),
    el("div", { class: "toolbar" },
      n.iri ? (state.open.has(n.iri)
        ? el("button", { class: "btn small", onclick: () => collapse(n) }, "Collapse")
        : el("button", { class: "btn small", onclick: () => expand(n).then(() => select_(n)).catch(ui.fail) }, "Expand")) : null,
      el("button", { class: "btn small", onclick: () => { n.pinned = !n.pinned; n.fresh = !n.pinned; select_(n); restart(); } }, n.pinned ? "Unpin" : "Pin"),
      n.id !== state.start ? el("button", { class: "btn small", onclick: () => { state.hidden.add(n.id); select_(null); restart(); save(); } }, "Hide") : null,
      n.iri ? openPage(n.iri) : null,
      n.iri && n.id !== state.start ? el("button", { class: "btn small", onclick: () => ui.go("explore/" + encodeURIComponent(state.ds) + "?" + startAt(n.iri)) }, "Start here") : null,
      n.iri ? el("button", { class: "btn small", title: "Then select another node to find the shortest path between them", onclick: () => { state.pathFrom = n.id; select_(n); } },
        state.pathFrom === n.id ? "Path from here: select another node" : "Path from here") : null,
      n.iri && state.pathFrom && state.pathFrom !== n.id && state.nodes.has(state.pathFrom) ? el("button", { class: "btn small primary", onclick: async () => {
        const from = state.nodes.get(state.pathFrom);
        try {
          if (await addPath(from.iri, n.iri)) { state.pathFrom = null; select_(n); }
          else ui.toast("No path of at most " + MAX_PATH + " links between " + from.label + " and " + n.label + " (rdf:type, hidden links and blank nodes left out).");
        } catch (e) { ui.fail(e); }
      } }, "Shortest path from " + state.nodes.get(state.pathFrom).label) : null,
      n.iri ? el("button", { class: "btn small ex-near-open", "aria-expanded": String(state.nearestFrom === n.id), title: "The nodes nearest to this one that meet a condition: a class, a link, words or a pattern",
        onclick: () => { state.nearestFrom = state.nearestFrom === n.id ? null : n.id; select_(n).then(() => page().querySelector(".ex-near select")?.focus()); } }, "Find nearest…") : null,
      state.paths.length || state.nearest ? el("button", { class: "btn small", onclick: clearPaths }, "Clear paths") : null),
    n.iri && state.pathFrom === n.id ? el("form", { class: "toolbar ex-path-to", onsubmit: async (ev) => {
      ev.preventDefault();
      const form = ev.target;
      const typed = form.elements.to.value.trim();
      const to = typed.replace(/^<(.*)>$/, "$1");
      /** Says beside the box why there is no path, and leaves what was typed (#2628). */
      const say = (text, wrong) => {
        form.querySelector(".ex-path-note").textContent = text;
        form.elements.to.setAttribute("aria-invalid", String(!!wrong));
      };
      say("");
      if (!to) return;
      if (!isIri(to) || !iriRef(to)) { say(typed + " is not an IRI. Select the node, or paste its IRI.", true); return; }
      try {
        if (await addPath(n.iri, to)) { state.pathFrom = null; const t = state.nodes.get(to); select_(t || n); }
        else if (to === n.iri) say("That is " + n.label + " itself.", true);
        else if (!(await inData(to))) say("Nothing in the data has the IRI " + to + ".", true);
        else say("No path of at most " + MAX_PATH + " links from " + n.label + " to " + to + " (rdf:type, hidden links and blank nodes left out).");
      } catch (e) { ui.fail(e); }
    } }, el("input", { name: "to", class: "small", placeholder: "or to the IRI…", "aria-label": "Path to the IRI", "aria-describedby": "ex-path-note" }), el("button", { class: "btn small", type: "submit" }, "Find"),
      el("p", { class: "ex-path-note small", id: "ex-path-note", role: "status", "aria-live": "polite" })) : null,
    // The form stays open as its matches are selected, until it is closed.
    state.nearestFrom && state.nodes.has(state.nearestFrom) ? nearestForm(state.nodes.get(state.nearestFrom)) : null,
  ];
  const show = (...parts) => panel.replaceChildren(...parts.flat().filter((x) => x != null));
  show(head, el("p", { class: "muted small" }, "Loading values…"));
  if (!n.iri || !iriRef(n.iri)) { show(head); return; }
  try {
    // Read once per node: selecting it again, or after it opens, asks nothing (#1107).
    const rows = n.values || (n.values = await select("SELECT ?p ?o WHERE { " + iriRef(n.iri) + " ?p ?o FILTER(isLiteral(?o)) } ORDER BY ?p ?o LIMIT " + (MAX_LITERALS + 1)));
    if (state.selected !== n.id) return;
    const table = el("dl", { class: "kv ex-values" });
    for (const b of rows.slice(0, MAX_LITERALS)) {
      table.append(el("dt", { title: b.p.value }, predName(b.p.value)), el("dd", {}, b.o.value + (b.o["xml:lang"] ? " @" + b.o["xml:lang"] : "")));
    }
    const groups = [...state.groups.values()].filter((g) => g.node === n);
    const links = groups.length ? el("table", { class: "ex-groups" },
      ...groups.map((g) => el("tr", {},
        el("td", { title: g.pred }, (g.dir === "in" ? "← " : "") + predName(g.pred)),
        el("td", { class: "num" }, g.shown.toLocaleString() + " / " + g.count.toLocaleString()),
        el("td", {}, g.shown < g.count ? el("button", { class: "btn small", onclick: () => openGroup(g, (state.openGroups.get(g.key) || 0) + 1).then(() => select_(n)).catch(ui.fail) }, "More") : null)))) : null;
    show(head,
      rows.length ? el("h3", {}, "Values") : null, rows.length ? table : null,
      rows.length > MAX_LITERALS ? el("p", { class: "muted small" }, "The first " + MAX_LITERALS + "; the page has them all.") : null,
      links ? el("h3", {}, "Links") : null, links);
  } catch (e) { ui.fail(e); }
}

// ---------- filters and export ----------
/** The View menu (#1219): how the graph is drawn, kept in the browser. */
function viewMenu() {
  const { el } = ui;
  const set = (k, v) => { state.look = { ...state.look, [k]: v }; keepViewOptions(state.look); draw(); };
  const choice = (legend, k, options) => el("fieldset", { class: "ex-view-set" }, el("legend", {}, legend),
    ...options.map(([v, label]) => el("label", { class: "small" },
      el("input", { type: "radio", name: "ex-view-" + k, value: v, checked: state.look[k] === v, onchange: () => set(k, v) }), " ", label)));
  const dialog = el("dialog", { class: "ex-filters ex-view", "aria-label": "View" },
    el("h3", {}, "View"),
    choice("Edges", "edges", [["straight", "Straight"], ["curved", "Curved"]]),
    choice("Edge labels", "edgeLabels", [["name", "Names"], ["symbol", "Symbols"], ["none", "None"]]),
    choice("Node size", "size", [["s", "Small"], ["m", "Medium"], ["l", "Large"]]),
    el("label", { class: "small" }, el("input", { type: "checkbox", id: "ex-view-node-labels", checked: state.look.nodeLabels, onchange: (ev) => set("nodeLabels", ev.target.checked) }), " Node labels"),
    el("p", { class: "muted small" }, "Ctrl+click (⌘ on a Mac) a node, or Ctrl+Enter, to describe it in the panel without opening its links."),
    el("div", { class: "toolbar" },
      el("button", { class: "btn", onclick: () => { state.look = { ...VIEW_DEFAULT }; keepViewOptions(state.look); draw(); dialog.close(); dialog.remove(); } }, "Reset"),
      el("button", { class: "btn", onclick: () => { dialog.close(); dialog.remove(); } }, "Close")));
  dialog.addEventListener("close", () => { dialog.remove(); document.getElementById("ex-view-btn")?.focus(); });
  document.body.append(dialog);
  dialog.showModal();
}
function filters() {
  const { el } = ui;
  const preds = [...new Set([...state.edges.values()].map((e) => e.pred).concat([...state.groups.values()].map((g) => g.pred)))].sort();
  const classes = [...new Set([...state.nodes.values()].flatMap((n) => n.classes))].sort();
  const box = (set, value) => el("label", { class: "small", title: value },
    el("input", { type: "checkbox", checked: !set.has(value), onchange: (ev) => { if (ev.target.checked) set.delete(value); else set.add(value); restart(); save(); } }),
    " ", shortName(value));
  const dialog = el("dialog", { class: "ex-filters" },
    el("h3", {}, "Links"), el("div", { class: "ex-checks" }, ...preds.map((p) => box(state.hiddenPredicates, p))),
    el("h3", {}, "Classes"), classes.length ? el("div", { class: "ex-checks" }, ...classes.map((c) => box(state.hiddenClasses, c))) : el("p", { class: "muted small" }, "No typed nodes yet."),
    state.hidden.size ? el("p", {}, el("button", { class: "btn small", onclick: () => { state.hidden.clear(); restart(); save(); } }, "Show the " + state.hidden.size + " hidden nodes")) : null,
    el("div", { class: "toolbar" }, el("button", { class: "btn", onclick: () => { dialog.close(); dialog.remove(); } }, "Close")));
  document.body.append(dialog);
  dialog.showModal();
}
/**
 * The CONSTRUCT query of the links shown: the triples, as long as the data still has them.
 * A blank node has no name to give, so its links are a pattern of their own, `?b1`
 * standing for the blank nodes the shown nodes reach that way (#1056).
 */
function constructQuery() {
  const edges = visibleEdges().filter((e) => iriRef(e.pred) && (!e.from.iri || iriRef(e.from.iri)) && (!e.to.iri || iriRef(e.to.iri)));
  const named = edges.filter((e) => e.from.iri && e.to.iri);
  const blanks = new Map(); // blank node id -> its edges
  for (const e of edges) {
    if (e.from.iri && e.to.iri) continue;
    if (!e.from.iri && !e.to.iri) continue; // two blank nodes are never linked here
    const b = e.from.iri ? e.to : e.from;
    if (!blanks.has(b.id)) blanks.set(b.id, []);
    blanks.get(b.id).push(e);
  }
  // Blank nodes reached by the same links are one pattern.
  const patterns = new Map();
  for (const list of blanks.values()) {
    const triples = list.map((e) => e.from.iri ? [iriRef(e.from.iri), iriRef(e.pred), "?b"] : ["?b", iriRef(e.pred), iriRef(e.to.iri)])
      .map((t) => t.join(" ")).sort();
    patterns.set(triples.join(" . "), triples);
  }
  const head = ["?s ?p ?o"];
  const branches = [];
  if (named.length) {
    const values = named.map((e) => "      (" + iriRef(e.from.iri) + " " + iriRef(e.pred) + " " + iriRef(e.to.iri) + ")").join("\n");
    branches.push("  {\n    VALUES (?s ?p ?o) {\n" + values + "\n    }\n    ?s ?p ?o\n  }");
  }
  let i = 0;
  for (const triples of patterns.values()) {
    const v = "?b" + ++i;
    const t = triples.map((x) => x.replace(/\?b\b/g, v));
    head.push(...t);
    branches.push("  {\n    " + t.join(" .\n    ") + " .\n    FILTER(isBlank(" + v + "))\n  }");
  }
  return "# The links shown on the Explore page of " + state.ds + ", from " + state.start + "\n" +
    "CONSTRUCT {\n  " + head.join(" .\n  ") + " .\n}\nWHERE {\n" + (branches.join("\n  UNION\n") || "  FILTER(false)") + "\n}\n";
}
function download(name, type, text) {
  const a = ui.el("a", { href: URL.createObjectURL(new Blob([text], { type })), download: name });
  document.body.append(a); a.click(); a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}
function exportSvg() {
  const copy = svg.cloneNode(true);
  const css = getComputedStyle(page());
  const colour = (v) => css.getPropertyValue(v).trim() || "#888";
  const style = document.createElementNS(SVG, "style");
  style.textContent = ".ex-edge{fill:none;stroke:" + colour("--muted") + ";stroke-width:1}.ex-no-labels .ex-node text{display:none}.ex-edge-label,.ex-node text,.ex-group text{font:11px sans-serif;fill:" + colour("--text") +
    "}.ex-edge-label{fill:" + colour("--muted") + ";font-size:9px}.ex-group rect{fill:" + colour("--surface-2") + ";stroke:" + colour("--border") + "}.ex-more{fill:#fff}.ex-node circle{stroke:#fff;stroke-width:1.5}";
  copy.prepend(style);
  copy.setAttribute("xmlns", SVG);
  download("explore.svg", "image/svg+xml", new XMLSerializer().serializeToString(copy));
}

// ---------- the start: a search or a class (#1108) ----------
/** Class chips shown before the filter asks to narrow them. */
const MAX_CHIPS = 60;
/** Instances of a class the type-ahead lists. */
const CLASS_PAGE = 50;
/** The classes of each dataset (`/search/classes`: the shapes' names, counts from the profile), asked once a visit. */
const classLists = new Map();
function classesOf(ds) {
  if (!classLists.has(ds)) {
    const p = search(ds, "classes").then((r) => (r.classes || []).slice().sort((a, b) => (b.count ?? -1) - (a.count ?? -1) || a.title.localeCompare(b.title)));
    p.catch(() => classLists.delete(ds));
    classLists.set(ds, p);
  }
  return classLists.get(ds);
}
/** Text that names a resource rather than words to search for: a full IRI. */
const isIri = (text) => /^[a-z][a-z0-9+.-]*:(\/\/|[^\s/]*:)[^\s<>"{}|^`\\]*$/i.test(text) || /^urn:[^\s<>"{}|^`\\]+$/i.test(text);
let boxes = 0;

/** The records of class `c` that have no label and whose IRI's last part (the name the class's
 *  list shows for them) holds `text`, case aside: at most 20, by name. */
async function namedOnly(c, text, ds) {
  const ref = iriRef(c.class);
  if (!ref) return [];
  const lower = text.toLowerCase();
  const path = (await labelPaths(ds)).get(c.class);
  const rows = await select("SELECT ?s WHERE { ?s a " + ref + " FILTER(isIRI(?s)) FILTER(CONTAINS(LCASE(STR(?s)), " + JSON.stringify(lower) + "))" +
    " FILTER NOT EXISTS { VALUES ?lp { " + LABELS.map((l) => "<" + l + ">").join(" ") + " } ?s ?lp ?l }" +
    (path ? " FILTER NOT EXISTS { ?s " + path + " ?name }" : "") + " } LIMIT 200", ds);
  return rows.map((r) => r.s.value).filter((iri) => shortName(iri).toLowerCase().includes(lower))
    .sort((a, b) => shortName(a).localeCompare(shortName(b))).slice(0, 20);
}

/**
 * A search box with type-ahead: words search the labels (of `cls` when one is chosen), a full
 * IRI is offered as itself, and a chosen class with no words lists its instances. `dataset()`
 * names the dataset; `pick(iri)` starts there.
 */
function pickBox(dataset, pick) {
  const { el } = ui;
  const id = "ex-pick-" + ++boxes;
  let items = [], active = -1, timer = null, asked = 0, cls = null;
  const input = el("input", { type: "search", placeholder: "Search by name or paste an IRI", "aria-label": "Search by name or paste an IRI",
    autocomplete: "off", spellcheck: "false", role: "combobox", "aria-autocomplete": "list", "aria-expanded": "false", "aria-controls": id });
  const list = el("div", { class: "top-search-list ex-pick-list", id, role: "listbox", "aria-label": "Where to start", hidden: true });
  const status = el("span", { class: "visually-hidden", role: "status", "aria-live": "polite" });
  const close = () => { list.hidden = true; input.setAttribute("aria-expanded", "false"); input.removeAttribute("aria-activedescendant"); };
  function show(message) {
    const out = [];
    if (message) out.push(el("div", { class: "top-search-msg" }, message));
    let group = null;
    items.forEach((it, i) => {
      if (it.group !== group) { group = it.group; out.push(el("div", { class: "ex-pick-group", role: "presentation" }, group)); }
      out.push(el("div", { id: id + "-" + i, role: "option", class: "top-search-item" + (i === active ? " active" : ""), "aria-selected": i === active ? "true" : "false", title: it.iri,
        onclick: () => choose(i) }, el("span", { class: "top-search-label" }, it.label), el("span", { class: "top-search-class" }, it.note || "")));
    });
    list.replaceChildren(...out);
    list.hidden = false;
    input.setAttribute("aria-expanded", "true");
    if (active >= 0) input.setAttribute("aria-activedescendant", id + "-" + active); else input.removeAttribute("aria-activedescendant");
    status.textContent = message || items.length + (items.length === 1 ? " result" : " results");
  }
  function choose(i) {
    const it = items[i];
    if (it) { close(); pick(it.iri); }
  }
  async function find() {
    const text = input.value.trim(), ds = dataset();
    if ((!text && !cls) || !ds) { items = []; close(); return; }
    const n = ++asked;
    const found = isIri(text) ? [{ iri: text, label: text, note: "IRI", group: "Start at this IRI" }] : [];
    try {
      if (text) {
        const params = { q: text, limit: "20" };
        if (cls) params.class = cls.id;
        // A class's records without a label are listed by their IRI's last part, so that
        // name finds them too (#1187). That query reads the whole class when few match: when
        // it fails or runs out of time, the labels found are still shown.
        const [r, unlabelled] = await Promise.all([search(ds, "labels", params), cls ? namedOnly(cls, text, ds).catch(() => []) : []]);
        for (const x of r.results) found.push({ iri: x.iri, label: x.label, note: shortName(x.iri), group: x.classTitle || x.class });
        for (const iri of unlabelled) if (!found.some((f) => f.iri === iri)) found.push({ iri, label: shortName(iri), note: "no label", group: cls.title });
      } else {
        const ref = iriRef(cls.class);
        const path = ref && (await labelPaths(ds)).get(cls.class);
        const rows = ref ? await select("SELECT ?s (COALESCE(" + (path ? "SAMPLE(?name), " : "") + bestLabel() + ") AS ?label) WHERE { { SELECT ?s WHERE { ?s a " + ref + " FILTER(isIRI(?s)) } LIMIT " + CLASS_PAGE +
          " } OPTIONAL { VALUES ?lp { " + LABELS.map((l) => "<" + l + ">").join(" ") + " } ?s ?lp ?l }" +
          (path ? " OPTIONAL { ?s " + path + " ?name FILTER(isLiteral(?name)) }" : "") + " } GROUP BY ?s", ds) : [];
        for (const r of rows) found.push({ iri: r.s.value, label: r.label ? r.label.value : shortName(r.s.value), note: shortName(r.s.value), group: cls.title });
        found.sort((a, b) => a.label.localeCompare(b.label));
      }
      if (n !== asked) return; // an answer to older text
      items = found; active = items.length ? 0 : -1;
      show(items.length ? null : text ? "Nothing found" + (cls ? " among the " + cls.title : "") : "No " + cls.title + " to show");
    } catch (e) {
      if (n !== asked) return;
      items = found; active = items.length ? 0 : -1;
      show(e.status === 401 || e.status === 403 ? "Not allowed to search " + ds : "The search failed: " + (e.message || e));
    }
  }
  input.addEventListener("input", () => { clearTimeout(timer); timer = setTimeout(find, 150); });
  // A press on a class chip takes the focus out of the box and gives it back: the list that the
  // click then shows stays (#1955).
  let leaving = null;
  input.addEventListener("focus", () => { clearTimeout(leaving); if (items.length) show(); });
  input.addEventListener("blur", () => { clearTimeout(leaving); leaving = setTimeout(close, 150); });
  input.addEventListener("keydown", (e) => {
    if ((e.key === "ArrowDown" || e.key === "ArrowUp") && items.length) {
      e.preventDefault();
      if (list.hidden) { show(); return; }
      active = (active + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length;
      show();
      const o = document.getElementById(id + "-" + active);
      if (o) o.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter") {
      e.preventDefault();
      const text = input.value.trim();
      if (!list.hidden && active >= 0) choose(active);
      else if (isIri(text)) { close(); pick(text); }
      else { clearTimeout(timer); find(); }
    } else if (e.key === "Escape" && !list.hidden) {
      e.preventDefault();
      close();
    } else if (e.key === "Backspace" && !input.value && cls) {
      box.setClass(null);
    }
  });
  // A press inside the list keeps the focus in the box.
  list.addEventListener("mousedown", (e) => e.preventDefault());
  const box = {
    element: el("div", { class: "ex-pick" }, input, list, status),
    input,
    /** Narrows the search to `c` (an entry of `/search/classes`) and lists its instances. */
    setClass(c) {
      cls = c;
      input.placeholder = c ? "Search the " + c.title + " by name" : "Search by name or paste an IRI";
      if (box.onclass) box.onclass(c);
      input.focus();
      find();
    },
    onclass: null,
  };
  return box;
}

/** The dataset picker and the search box, as on the start page and above the graph. */
function startForm(ds) {
  const { el } = ui;
  // In the tools app the header's picker is the dataset's (#1428): this one only holds it.
  const picker = el("select", { "aria-label": "Dataset", hidden: ui.ctx.app === "tools", onchange: () => ui.go("explore/" + encodeURIComponent(picker.value)) });
  // The profiles stay with the dataset they were asked for.
  const go = (iri) => ui.go("explore/" + encodeURIComponent(picker.value) + "?"
    + (picker.value === ds ? startAt(iri) : new URLSearchParams({ iri })));
  const box = pickBox(() => picker.value, go);
  const form = el("form", { class: "toolbar ex-start", role: "search", onsubmit: (ev) => {
    ev.preventDefault();
    const text = box.input.value.trim();
    if (isIri(text)) go(text);
    else box.input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
  } }, picker, box.element, el("button", { class: "btn primary", type: "submit" }, "Explore"));
  const datasets = ui.api("GET", ui.ctx.datasets).then((r) => {
    const names = r.datasets.map((d) => d.name).filter((n) => !n.startsWith("$"));
    ui.unknownDataset?.(ds, names);
    const chosen = ds && names.includes(ds) ? ds : ui.preferred(names);
    picker.replaceChildren(...names.map((n) => el("option", { value: n, selected: n === chosen }, n)));
    return names;
  });
  // Where the list is awaited, a refusal shows; here it is no unhandled error (a 401 asks for a key, #44).
  datasets.catch(() => {});
  return { form, box, picker, datasets };
}

/** The page without a start: the search box and the dataset's classes. */
function startPage(ds) {
  const { el } = ui;
  const { form, box, picker, datasets } = startForm(ds);
  const chips = el("div", { class: "ex-classes", role: "group", "aria-label": "Classes" });
  const note = el("p", { class: "muted small", role: "status" }, "Reading the classes…");
  const filter = el("input", { type: "search", class: "ex-class-filter", placeholder: "Filter the classes", "aria-label": "Filter the classes", hidden: true });
  let classes = [];
  function drawChips() {
    const words = filter.value.trim().toLowerCase();
    const shown = classes.filter((c) => !words || c.title.toLowerCase().includes(words) || c.class.toLowerCase().includes(words));
    chips.replaceChildren(...shown.slice(0, MAX_CHIPS).map((c) => el("button", {
      type: "button", class: "ex-class-chip", "aria-pressed": "false", title: c.class + (c.description ? "\n" + c.description : ""),
      onclick: (ev) => box.setClass(ev.currentTarget.getAttribute("aria-pressed") === "true" ? null : c),
    }, el("span", {}, c.title), c.count != null ? el("span", { class: "ex-class-count" }, c.count.toLocaleString()) : null)));
    chips.dataset.ids = shown.slice(0, MAX_CHIPS).map((c) => c.id).join(" ");
    note.textContent = shown.length > MAX_CHIPS ? "The " + MAX_CHIPS + " largest of " + shown.length.toLocaleString() + " classes: filter to find the others."
      : words && !shown.length ? "No class matches “" + filter.value.trim() + "”."
        : !classes.some((c) => c.count) && elsewhere(classes, picker.value) || "";
  }
  box.onclass = (c) => {
    const ids = (chips.dataset.ids || "").split(" ");
    [...chips.children].forEach((b, i) => b.setAttribute("aria-pressed", String(!!c && ids[i] === c.id)));
    if (c && c.graphs) note.textContent = elsewhere([c], picker.value);
  };
  filter.addEventListener("input", drawChips);
  page().replaceChildren(el("div", { class: "card ex-home" }, el("h1", {}, "Explore"),
    el("p", { class: "muted" }, "Walk out from a resource: search for it by name, paste its IRI, or start from one of the dataset's classes. Explore on a search result or a map feature starts here too."),
    form,
    el("h2", { class: "ex-home-h" }, "Start from a class"), filter, chips, note));
  datasets.then(async (names) => {
    if (!names.length) { note.textContent = "There are no datasets to explore yet: import some data first."; form.hidden = true; return; }
    const d = picker.value;
    try { classes = await classesOf(d); } catch (e) {
      note.className = "error small";
      note.textContent = "The classes of " + d + " could not be read: " + (e.message || e);
      return;
    }
    if (!classes.length) { note.textContent = d + " has no typed resources yet: search by name or paste an IRI."; return; }
    filter.hidden = classes.length <= 12;
    drawChips();
  }).catch((e) => { note.className = "error small"; note.textContent = "The datasets could not be read: " + (e.message || e); });
  box.input.focus();
}

// ---------- the legend: the classes drawn ----------
/** A class as the shapes name it, else its IRI's last part. */
const className = (c) => (state.classTitles && state.classTitles.get(c)) || shortName(c);
/** The legend's last content, so a redraw that changes nothing leaves it (and its focus) alone. */
let legendKey = null;
function legend(nodes) {
  const box = page().querySelector(".ex-legend");
  if (!box) return;
  const counts = new Map(); // first class ("" for none) -> nodes drawn
  for (const n of nodes) { const c = n.classes[0] || ""; counts.set(c, (counts.get(c) || 0) + 1); }
  const name = (c) => (c ? className(c) : "No class");
  const drawnClasses = [...counts].sort((a, b) => b[1] - a[1] || name(a[0]).localeCompare(name(b[0])));
  const hidden = [...state.hiddenClasses].sort();
  const key = JSON.stringify([drawnClasses, hidden, state.highlight, state.classTitles ? state.classTitles.size : 0]);
  if (key === legendKey) return;
  legendKey = key;
  const { el } = ui;
  const items = drawnClasses.map(([c, n]) => el("span", { class: "ex-legend-item" },
    el("button", { type: "button", class: "ex-legend-chip", "aria-pressed": String(state.highlight === c), title: (c || "Nodes without a class") + "\nHighlight these nodes",
      onclick: () => { state.highlight = state.highlight === c ? null : c; draw(); } },
    el("span", { class: "ex-swatch", style: "background:" + (c ? colourOf({ classes: [c] }) : "var(--muted)") }), name(c), el("span", { class: "ex-class-count" }, n.toLocaleString())),
    c ? el("button", { type: "button", class: "ex-legend-hide", "aria-label": "Hide " + name(c), title: "Hide " + name(c),
      onclick: () => { state.hiddenClasses.add(c); if (state.highlight === c) state.highlight = null; restart(); save(); } }, "×") : null));
  const back = hidden.map((c) => el("button", { type: "button", class: "ex-legend-chip ex-legend-hidden", title: c + "\nShow these nodes again",
    onclick: () => { state.hiddenClasses.delete(c); restart(); save(); } }, el("span", { class: "ex-swatch", style: "background:" + colourOf({ classes: [c] }) }), name(c), " (hidden)"));
  box.replaceChildren(el("span", { class: "muted small" }, "Classes on the canvas"), ...items, ...back);
}

// ---------- page ----------
/**
 * A SELECT whose pattern is the links shown (#1110): each node a variable named after its
 * label, unless it is marked "keep this IRI", and each edge a triple pattern with its
 * predicate; a node marked "add its class" gets `?x a <Class>` too. For the user to edit
 * and run: the answers are the drawn combination and every other that fits.
 * `nodes` are `{ id, iri, label, classes, keep, typed }`, `edges` `{ from, pred, to }` (ids).
 */
function patternQuery(nodes, edges, ds, start) {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const names = new Map(); // node id -> its term in the query
  const taken = new Set();
  const vars = [];
  const term = (n) => {
    if (names.has(n.id)) return names.get(n.id);
    let t = n.keep && n.iri ? iriRef(n.iri) : null;
    if (!t) {
      // A SPARQL variable name: ASCII letters, digits and _, never empty, never twice.
      const base = (n.label || "").normalize("NFKD").replace(/[\u0300-\u036f]/g, "")
        .replace(/[^A-Za-z0-9_]+/g, "_").replace(/^_+|_+$/g, "") || (n.iri ? "node" : "blank");
      let name = base, i = 1;
      while (taken.has(name.toLowerCase())) name = base + "_" + ++i;
      taken.add(name.toLowerCase());
      t = "?" + name;
      vars.push(t);
    }
    names.set(n.id, t);
    return t;
  };
  const lines = [];
  const seen = new Set();
  const add = (line) => { if (!seen.has(line)) { seen.add(line); lines.push(line); } };
  for (const e of edges) {
    const from = byId.get(e.from), to = byId.get(e.to), p = iriRef(e.pred);
    if (!from || !to || !p) continue;
    add(term(from) + " " + (e.pred === RDF_TYPE ? "a" : p) + " " + term(to) + " .");
  }
  for (const n of nodes) {
    if (!n.typed || !names.has(n.id)) continue;
    for (const c of n.classes || []) if (iriRef(c)) add(term(n) + " a " + iriRef(c) + " .");
  }
  return "# The links shown on the Explore page of " + ds + ", from " + start + ", as a pattern:\n" +
    "# each node a variable, unless kept as its IRI.\n" +
    "SELECT DISTINCT " + (vars.length ? vars.join(" ") : "*") + " WHERE {\n" +
    lines.map((l) => "  " + l).join("\n") + "\n}\nLIMIT 100\n";
}
/** The pattern of the links shown, as `patternQuery` writes it. */
function shownPattern() {
  const edges = visibleEdges();
  const nodes = visibleNodes(edges).map((n) => ({ id: n.id, iri: n.iri, label: n.label, classes: n.classes, keep: !!n.keep, typed: !!n.typed }));
  return patternQuery(nodes, edges.map((e) => ({ from: e.from.id, pred: e.pred, to: e.to.id })), state.ds, state.start);
}
/** Opens the pattern of the links shown in a new tab of the Query page (#1110). */
function toQuery() {
  if (!visibleEdges().length) return;
  try { sessionStorage.setItem("tripletrail-open-query", shownPattern()); } catch (e) { /* the query page opens empty */ }
  ui.go("query/" + encodeURIComponent(state.ds));
}
/** The To query button: off while no link is shown. */
function updateToQuery() {
  const b = page() && page().querySelector(".ex-to-query");
  if (!b || !state) return;
  const none = !visibleEdges().length;
  b.disabled = none;
  b.title = none ? "Expand a node first: the query is made from the links shown"
    : "Open the links shown as a query pattern on the Query page: each node a variable, unless you keep its IRI";
}
function render(shared, args) {
  ui = shared;
  const { el } = ui;
  const ds = args[0] ? decodeURIComponent(args[0]) : null;
  const q = new URLSearchParams(location.search);
  const start = q.get("iri");
  const asked = q.getAll("profile").filter(Boolean);
  if (asked.join(" ") !== profiles.join(" ")) {
    profiles = asked;
    classLists.clear(); // the classes are those of the profiles' shapes
    state = null;
  }
  if (!ds || !start) {
    state = null;
    classLists.clear(); // the counts as they are now
    startPage(ds);
    return;
  }
  if (state && state.ds === ds && state.start === start && svg && page().contains(svg)) { save(); return; }
  state = fresh(ds, start);
  if (map) { try { map.remove(); } catch (e) { /* gone */ } }
  map = null; mapReady = null;
  state.showMap = q.get("map") === "1";
  drawn = null;
  legendKey = null;
  // The classes' names as the shapes give them, for the legend.
  classesOf(ds).then((list) => { if (state && state.ds === ds) { state.classTitles = new Map(list.map((c) => [c.class, c.title])); draw(); } }).catch(() => {});
  const { form } = startForm(ds);
  // A group, not an image: its nodes are buttons that a screen reader reaches (#46).
  svg = svgEl("svg", { class: "ex-graph", role: "group", "aria-label": "The graph" });
  const defs = svgEl("defs");
  const marker = svgEl("marker", { id: "ex-arrow", viewBox: "0 0 10 10", refX: "18", refY: "5", markerWidth: "6", markerHeight: "6", orient: "auto-start-reverse" });
  marker.append(svgEl("path", { d: "M 0 0 L 10 5 L 0 10 z", class: "ex-arrow" }));
  defs.append(marker);
  layer = svgEl("g");
  svg.append(defs, layer);
  const panel = el("aside", { class: "ex-panel card" });
  page().replaceChildren(
    el("div", { class: "toolbar ex-bar" }, form,
      el("button", { class: "btn", onclick: () => fit(false) }, "Fit"),
      el("button", { class: "btn", onclick: filters }, "Filter"),
      el("button", { class: "btn", id: "ex-view-btn", onclick: viewMenu, title: "How the graph is drawn: edges, labels, node size" }, "View"),
      el("button", { class: "btn ex-map-btn", "aria-pressed": "false", onclick: toggleMap, title: "Show the nodes that have a geometry on a map beside the graph" }, "Map"),
      el("button", { class: "btn", onclick: exportSvg }, "SVG"),
      el("button", { class: "btn", onclick: () => download("explore.rq", "application/sparql-query", constructQuery()) }, "CONSTRUCT"),
      el("button", { class: "btn ex-to-query", disabled: true, onclick: toQuery }, "To query"),
      el("span", { class: "muted small ex-status" })),
    el("div", { class: "ex-body" }, el("div", { class: "ex-canvas card" }, svg),
      el("div", { class: "ex-map card", hidden: true }), panel),
    el("div", { class: "ex-legend", role: "group", "aria-label": "Classes on the canvas" }),
    // The graph as text (#46): the nodes shown and their links, for a screen reader and the
    // keyboard; a node opens as a click on it does.
    el("details", { class: "ex-as-list", ontoggle: (e) => { if (e.target.open) listView(); } },
      el("summary", {}, "The graph as a list"), el("ul", { class: "ex-as-list-nodes" })),
    el("p", { class: "muted small ex-map-status" }));
  interact();
  const box = svg.getBoundingClientRect();
  state.view = { x: box.width / 2 || 400, y: box.height / 2 || 300, k: 1 };
  if (state.showMap) showMap();
  restore(q).catch((e) => {
    ui.fail(e);
    panel.replaceChildren(el("p", { class: "error" }, e.message || String(e)));
  });
}

// ---------- the map beside the graph ----------
// Nodes with a GeoSPARQL geometry (geo:asWKT, or geo:hasGeometry/geo:asWKT) are also drawn on a
// map over the dataset's base map; selecting in one selects in the other.
const GEO = "http://www.opengis.net/ont/geosparql#";
let map = null, mapReady = null, mapTimer = null;
function toggleMap() {
  // The map takes room from the graph: what was in view stays in view (#2036).
  const before = svg && svg.getBoundingClientRect();
  const seen = before ? visibleNodes(visibleEdges()).filter((n) => inView(n, before)) : [];
  state.showMap = !state.showMap;
  showMap();
  const after = svg && svg.getBoundingClientRect();
  if (state.showMap && after && after.width && seen.some((n) => !inView(n, after))) fit(false, seen);
  save();
}
function showMap() {
  const box = page().querySelector(".ex-map");
  const btn = page().querySelector(".ex-map-btn");
  if (btn) btn.setAttribute("aria-pressed", String(!!state.showMap));
  if (!box) return;
  box.hidden = !state.showMap;
  if (!state.showMap) return;
  if (!map) mapReady = startMap(box).catch((e) => { box.replaceChildren(ui.el("p", { class: "error loading" }, "The map could not start: " + (e.message || e))); });
  else map.resize();
  updateMap();
}
async function startMap(box) {
  const VENDOR = ui.ctx.vendor("maplibre/");
  if (!document.querySelector('link[href="' + VENDOR + 'maplibre-gl.css"]')) {
    document.head.append(Object.assign(document.createElement("link"), { rel: "stylesheet", href: VENDOR + "maplibre-gl.css" }));
  }
  const m = await import(VENDOR + "maplibre-gl.mjs");
  const lib = m.Map ? m : m.default;
  // The dataset's map style for its base map only: the graph's nodes are the features here.
  let style;
  try {
    const r = await ui.fetch("/" + encodeURIComponent(state.ds) + "/tiles/style.json?" + withProfiles(), { headers: headers() });
    style = r.ok ? await r.json() : null;
  } catch (e) { style = null; }
  const bg = getComputedStyle(document.body).backgroundColor || "#fff";
  if (style && style.sources) {
    style.layers = style.layers.filter((l) => l.source !== "tripletrail");
    delete style.sources.tripletrail;
    for (const l of style.layers) if (l.type === "background") l.paint = { "background-color": bg };
  } else {
    style = { version: 8, sources: {}, layers: [{ id: "background", type: "background", paint: { "background-color": bg } }] };
  }
  const container = ui.el("div", { class: "ex-map-canvas" });
  box.replaceChildren(container);
  map = new lib.Map({ container, style, center: [4.4, 50.8], zoom: 3, attributionControl: { compact: true } });
  map.addControl(new lib.NavigationControl({ showCompass: false }), "top-right");
  // The box gets its size from the page's layout after the map starts, and again on resizes.
  new ResizeObserver(() => { if (!map) return; map.resize(); if (!map.userMoved && map.shown) fitMap(map.shown); }).observe(container);
  // Until the user moves the map, it follows what the graph shows.
  for (const ev of ["dragstart", "zoomstart", "rotatestart"]) map.on(ev, (e) => { if (e.originalEvent) map.userMoved = true; });
  await new Promise((resolve) => map.on("load", resolve));
  map.addSource("explore", { type: "geojson", data: { type: "FeatureCollection", features: [] } });
  const colour = ["case", ["get", "selected"], "#d6336c", ["get", "colour"]];
  const of = (...types) => ["in", ["geometry-type"], ["literal", types]];
  map.addLayer({ id: "ex-fill", type: "fill", source: "explore", filter: of("Polygon", "MultiPolygon"), paint: { "fill-color": colour, "fill-opacity": 0.2 } });
  map.addLayer({ id: "ex-line", type: "line", source: "explore", filter: of("LineString", "MultiLineString", "Polygon", "MultiPolygon"),
    paint: { "line-color": colour, "line-width": ["case", ["get", "selected"], 5, 3] } });
  map.addLayer({ id: "ex-point", type: "circle", source: "explore", filter: of("Point", "MultiPoint"),
    paint: { "circle-color": colour, "circle-radius": ["case", ["get", "selected"], 8, 6], "circle-stroke-color": "#fff", "circle-stroke-width": 2 } });
  for (const id of ["ex-fill", "ex-line", "ex-point"]) {
    map.on("click", id, (ev) => {
      const n = ev.features[0] && state.nodes.get(ev.features[0].properties.id);
      if (n) select_(n);
    });
    map.on("mouseenter", id, () => { map.getCanvas().style.cursor = "pointer"; });
    map.on("mouseleave", id, () => { map.getCanvas().style.cursor = ""; });
  }
}
/** Geometries of the nodes that have none looked up yet, as GeoJSON (the first of each). */
async function geometries() {
  const todo = [...state.nodes.values()].filter((n) => n.iri && n.geometry === undefined && iriRef(n.iri));
  for (let i = 0; i < todo.length; i += 200) {
    const part = todo.slice(i, i + 200);
    const rows = await select("PREFIX geo: <" + GEO + "> PREFIX geof: <http://www.opengis.net/def/function/geosparql/> " +
      "SELECT ?s (SAMPLE(geof:asGeoJSON(?w)) AS ?g) WHERE { VALUES ?s { " + part.map((n) => iriRef(n.iri)).join(" ") + " } " +
      "{ ?s geo:asWKT ?w } UNION { ?s geo:hasGeometry/geo:asWKT ?w } } GROUP BY ?s");
    for (const n of part) n.geometry = null;
    for (const r of rows) {
      const n = state.nodes.get(r.s.value);
      if (n && r.g) try { n.geometry = JSON.parse(r.g.value); } catch (e) { /* not drawn */ }
    }
  }
}
/** Redraws the map's features soon (after a burst of changes, once). */
function updateMap() {
  if (!state || !state.showMap) return;
  clearTimeout(mapTimer);
  mapTimer = setTimeout(async () => {
    try {
      await mapReady;
      if (!map || !map.getSource("explore")) return;
      await geometries();
      const nodes = visibleNodes(visibleEdges()).filter((n) => n.geometry);
      const features = nodes.map((n) => ({ type: "Feature", geometry: n.geometry,
        properties: { id: n.id, label: n.label, colour: colourOf(n), selected: n.id === state.selected } }));
      map.getSource("explore").setData({ type: "FeatureCollection", features });
      const status = page().querySelector(".ex-map-status");
      if (status) status.textContent = features.length ? "" : "No node shown has a geometry.";
      map.shown = features;
      if (features.length && !map.userMoved) fitMap(features);
    } catch (e) { ui.fail(e); }
  }, 150);
}
function fitMap(features) {
  const box = [Infinity, Infinity, -Infinity, -Infinity];
  const walk = (c) => { if (typeof c[0] === "number") { box[0] = Math.min(box[0], c[0]); box[1] = Math.min(box[1], c[1]); box[2] = Math.max(box[2], c[0]); box[3] = Math.max(box[3], c[1]); } else c.forEach(walk); };
  for (const f of features) if (f.geometry && f.geometry.coordinates) walk(f.geometry.coordinates);
  if (box[0] <= box[2]) map.fitBounds([[box[0], box[1]], [box[2], box[3]]], { padding: 40, maxZoom: 15, duration: 0 });
}
/** Moves the map to the selected node when it has a geometry off screen. */
function followSelection(n) {
  if (!map || !state.showMap || !n || !n.geometry) return;
  const c = [];
  const walk = (x) => { if (typeof x[0] === "number") c.push(x); else x.forEach(walk); };
  walk(n.geometry.coordinates || []);
  if (!c.length) return;
  const b = map.getBounds();
  if (!c.some(([x, y]) => b.contains([x, y]))) map.easeTo({ center: c[0], duration: 400 });
}

/** Clicks, drags, pan and zoom on the graph. */
function interact() {
  let pan = null, moved = false, down = null;
  const point = (ev) => {
    const r = svg.getBoundingClientRect();
    const v = state.view;
    return { x: (ev.clientX - r.left - v.x) / v.k, y: (ev.clientY - r.top - v.y) / v.k };
  };
  svg.addEventListener("pointerdown", (ev) => {
    moved = false;
    // Pointer capture makes the svg the target of the click that follows: what was pressed.
    down = ev.target;
    const node = ev.target.closest("[data-node]");
    if (node) { dragging = state.nodes.get(node.dataset.node); svg.setPointerCapture(ev.pointerId); return; }
    if (!ev.target.closest("[data-group]")) { pan = { x: ev.clientX - state.view.x, y: ev.clientY - state.view.y }; svg.setPointerCapture(ev.pointerId); }
  });
  svg.addEventListener("pointermove", (ev) => {
    if (dragging) { const p = point(ev); dragging.x = p.x; dragging.y = p.y; moved = true; move(); }
    else if (pan) { state.view.x = ev.clientX - pan.x; state.view.y = ev.clientY - pan.y; moved = true; userView = true; move(); }
  });
  svg.addEventListener("pointerup", () => {
    if (dragging && moved) { dragging.pinned = true; restart(); }
    dragging = null; pan = null;
  });
  svg.addEventListener("wheel", (ev) => {
    ev.preventDefault();
    const r = svg.getBoundingClientRect();
    const v = state.view;
    const k = Math.min(4, Math.max(0.15, v.k * Math.exp(-ev.deltaY * 0.0015)));
    const cx = ev.clientX - r.left, cy = ev.clientY - r.top;
    v.x = cx - ((cx - v.x) * k) / v.k; v.y = cy - ((cy - v.y) * k) / v.k; v.k = k;
    userView = true;
    draw();
  }, { passive: false });
  const activate = (target, describeOnly) => {
    const group = target.closest("[data-group]");
    if (group) { const g = state.groups.get(group.dataset.group); if (g) openGroup(g, (state.openGroups.get(g.key) || 0) + 1).then(() => { const n = state.nodes.get(state.selected); if (n) select_(n); }).catch(ui.fail); return; }
    const node = target.closest("[data-node]");
    if (!node) return;
    const n = state.nodes.get(node.dataset.node);
    if (!n) return;
    select_(n);
    // Ctrl+click (⌘) describes the node in the panel without opening its links (#1219).
    if (describeOnly) return;
    if (n.iri && !state.open.has(n.iri)) expand(n).then(() => { if (state.selected === n.id) select_(n); }).catch(ui.fail);
  };
  svg.addEventListener("click", (ev) => { if (!moved) activate(down && svg.contains(down) ? down : ev.target, ev.ctrlKey || ev.metaKey); down = null; });
  svg.addEventListener("keydown", (ev) => { if (ev.key === "Enter" || ev.key === " ") { ev.preventDefault(); activate(ev.target, ev.ctrlKey || ev.metaKey); } });
}

/** Called when another page opens. */
function leave() {
  if (frame) cancelAnimationFrame(frame);
  frame = null;
}

/** The CONSTRUCT query of what is shown, or null before anything is. */
const shownQuery = () => (state ? constructQuery() : null);
/** The pattern query of the links shown, or null before anything is. */
const shownLinks = () => (state ? shownPattern() : null);

export { render, leave, bestLabel, shownQuery as constructQuery, patternQuery, shownLinks as shownPattern };
