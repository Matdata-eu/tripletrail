// The Search page's facets (#1266): which conditions of a search's model (`where`) each facet
// shows, and the conditions a facet's ticks or range write back. The model is the one the page
// keeps in its link, so old links keep their meaning: a condition no facet can show stays as it
// is, a chip with its own editor. An ES module, which builder.js imports; `node --test`
// reads it as a module.

import { pointed } from "../core/kit.js";

/** The tick that stands for "has no value". */
const MISSING = "\u0000missing";

/** What a class's geometries are (#1680), filtered as its properties are: the type, with "no
 *  geometry" for its missing value, and the measures the server takes on the ellipsoid. */
const GEOMETRY = { key: "@geometry", title: "Geometry", kind: "text", description: "The type of the geometry, or no geometry" };
const LENGTH = { key: "@length", title: "Length (m)", kind: "number", description: "The length of each line, in metres" };
const AREA = { key: "@area", title: "Area (m²)", kind: "number", description: "The area of each polygon, in square metres" };

/** What a class can be filtered by: its geometry, when it has one, and its properties. */
const filters = (c) => (c.geometry ? [GEOMETRY, LENGTH, AREA] : []).concat(c.properties.filter((p) => facetKind(p)));

/** The measures that geometries of these types have: lines a length, polygons an area. */
const measuresOf = (types) => [
  ...(types.some((t) => /Line|Curve/.test(t)) ? [LENGTH] : []),
  ...(types.some((t) => /Polygon|Surface|Triangle|TIN/i.test(t)) ? [AREA] : []),
];

/** Whether a property's values compare as numbers: a year (#1777) does too. */
const numeric = (p) => p.kind === "number" || p.kind === "year";

/** What a duration or a clock time looks like, for a property that holds them (#2266): they compare
 *  by value, as numbers do. Else null. */
function measured(p) {
  const type = p.kind === "text" && /#(time|duration|dayTimeDuration|yearMonthDuration)$/.exec(p.datatype || "");
  return !type ? null : type[1] === "time" ? "07:30" : type[1] === "yearMonthDuration" ? "P1Y6M" : "PT1H30M";
}

/** Whether a date property's values may have a time of day. */
const timed = (p) => p.kind === "date" && [p.datatype, ...(p.datatypes || [])].some((d) => /#dateTime(Stamp)?$/.test(d || ""));

/** How a property is filtered: by ticking its values, by a from/to range, or not at all. */
function facetKind(p) {
  if (numeric(p) || measured(p) || p.kind === "date") return "range";
  if (p.kind === "text" || p.kind === "reference" || p.kind === "iri" || p.kind === "boolean") return "values";
  return null;
}

/** The ticks a single condition stands for, or null when it is not a tick of `p`. */
function tickOf(p, w) {
  if (!w || Array.isArray(w.any) || w.key !== p.key) return null;
  if (w.op === "missing") return MISSING;
  if (p.kind === "boolean") return w.op === "true" || w.op === "false" ? w.op : null;
  return w.op === "is" && String(w.value ?? "") !== "" ? String(w.value) : null;
}

/** Whether condition `w` is one the facet of `p` shows (and so writes). */
function owns(p, w) {
  const kind = facetKind(p);
  if (kind === "values") {
    if (Array.isArray(w.any)) return w.any.length > 0 && w.any.every((a) => tickOf(p, a) != null);
    return tickOf(p, w) != null;
  }
  if (kind === "range" && !Array.isArray(w.any) && w.key === p.key && String(w.value ?? "").trim() !== "") {
    return p.kind !== "date" ? ["between", "ge", "le"].includes(w.op) : ["from", "until"].includes(w.op);
  }
  return false;
}

/** The indices of the model's conditions the facet of `p` shows. A values facet shows one
 *  condition (a value, or an `any` group of them), a number one range, a date one bound each. */
function owned(model, p) {
  const found = [];
  const seen = new Set();
  model.where.forEach((w, i) => {
    if (!owns(p, w)) return;
    const slot = facetKind(p) === "range" && p.kind === "date" ? w.op : "one";
    if (seen.has(slot)) return; // a second one of a kind stays an "other" condition
    seen.add(slot);
    found.push(i);
  });
  return found;
}

/** The ticked values of a values facet, each with its label when the link kept one. */
function ticked(model, p) {
  const out = new Map();
  for (const i of owned(model, p)) {
    const w = model.where[i];
    for (const a of Array.isArray(w.any) ? w.any : [w]) out.set(tickOf(p, a), a.label || null);
  }
  return out;
}

/** Puts `made` (conditions, maybe none) where the facet's conditions were, else at the end. */
function replace(model, p, made) {
  const mine = owned(model, p);
  const kept = model.where.filter((_, i) => !mine.includes(i));
  // Every condition before the facet's first one is kept, so it goes back at that index.
  kept.splice(mine.length ? mine[0] : kept.length, 0, ...made);
  model.where = kept;
}

/** Writes the ticks of a values facet: `ticks` maps each value (or MISSING) to its label. */
function setTicked(model, p, ticks) {
  const one = (v, label) => v === MISSING ? { key: p.key, op: "missing" }
    : p.kind === "boolean" ? { key: p.key, op: v }
    : label ? { key: p.key, op: "is", value: v, label } : { key: p.key, op: "is", value: v };
  const list = [...ticks].map(([v, label]) => one(v, label));
  replace(model, p, list.length > 1 ? [{ any: list }] : list);
}

/** The range a range facet shows: `{ from, to }`, each "" when open. */
function range(model, p) {
  let from = "";
  let to = "";
  for (const i of owned(model, p)) {
    const w = model.where[i];
    const v = String(w.value).trim();
    if (w.op === "between") [from, to] = v.split("..").map((x) => x.trim());
    else if (w.op === "ge" || w.op === "from") from = v;
    else to = v;
  }
  return { from, to };
}

/** Writes a range facet: numbers as `between`, `ge` or `le` (ends included); dates as `from`
 *  and `until`, the days themselves included (#2215). An empty end is open. */
function setRange(model, p, from, to) {
  // A number may have a decimal comma (#2226).
  const f = pointed(from);
  const t = pointed(to);
  let made;
  if (p.kind !== "date") {
    made = f && t ? [{ key: p.key, op: "between", value: f + ".." + t }]
      : f ? [{ key: p.key, op: "ge", value: f }] : t ? [{ key: p.key, op: "le", value: t }] : [];
  } else {
    made = [...(f ? [{ key: p.key, op: "from", value: f }] : []), ...(t ? [{ key: p.key, op: "until", value: t }] : [])];
  }
  replace(model, p, made);
}

/** Whether condition `i` of the model is shown by some facet of class `c`. */
function shownByFacet(model, c, i) {
  return filters(c).some((p) => owned(model, p).includes(i));
}

export { MISSING, GEOMETRY, LENGTH, AREA, filters, measuresOf, numeric, measured, timed, facetKind, owns, owned, ticked, setTicked, range, setRange, shownByFacet };
