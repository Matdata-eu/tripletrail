// The Shapes page's reader lens (#1226): which readers read each property shape and how,
// for the Properties tab's "Seen by" switch. "All readers" is a property × reader matrix, one
// reader shows that reader's columns, "Also read by" and a preview. Plain JavaScript, loaded
// before shapes.js; `node --test` reads it as a module. Every function takes `get(setting)`,
// the value as the draft makes it, so the lens follows unsaved changes.
"use strict";

(function (root, make) {
  if (typeof module === "object" && module.exports) module.exports = make();
  else root.TripleTrailShapesLens = make();
})(typeof self !== "undefined" ? self : this, function () {
  /** The readers, in the order of the switch and the matrix, with their short names. */
  const READERS = [
    ["validation", "Validation"], ["map", "Map"], ["describe", "Describe"], ["search", "Search"],
    ["ogc-features", "OGC"], ["rest-api", "REST"], ["graphql", "GraphQL"], ["ai", "AI"], ["forms", "Forms"],
  ];
  const label = (r) => (READERS.find(([k]) => k === r) || [r, r])[1];
  const isReader = (r) => READERS.some(([k]) => k === r);
  const tail = (iri) => String(iri || "").replace(/^.*[/#:]/, "");

  /**
   * The property settings each reader's part of the inspector edits. A setting no reader
   * claims (name, description, order, key, deactivated) belongs to every reader: the data part.
   */
  const SETTINGS = {
    validation: ["orderedPeriod"],
    map: ["facet", "colorBy", "colorClasses", "time"],
    describe: ["group", "viewer", "hidden"],
  };
  /** What a reader without settings of its own takes from the property, for its section. */
  const NOTES = {
    validation: "Checks the constraints of the data part.",
    search: "Filters with the facet set for the map; shows the name.",
    "ogc-features": "Names the field by the key.",
    "rest-api": "Names the field by the key.",
    graphql: "Names the field by the key.",
    ai: "Reads the name and the description.",
    forms: "Shows the field with the name, order, group and hidden of Describe.",
  };
  /** The node shape's settings the one-reader lens shows above its table. */
  const NODE_SETTINGS = {
    map: ["color", "minZoom", "labelPath", "drawOrder", "mergeBelow"],
    search: ["searchable"],
    "ogc-features": ["key", "iriTemplate"],
    "rest-api": ["key", "iriTemplate"],
    graphql: ["key"],
  };
  /** The columns of the one-reader lens: [heading, setting]. `values`, `count` and `severity` come from the constraints. */
  const COLUMNS = {
    validation: [["Values", "values"], ["Count", "count"], ["Severity", "severity"]],
    map: [["Facet", "facet"], ["Colour by", "colorBy"], ["Time", "time"]],
    describe: [["Group", "group"], ["Order", "order"], ["Viewer", "viewer"], ["Hidden", "hidden"]],
    search: [["Name", "name"], ["Facet", "facet"]],
    "ogc-features": [["Field", "key"], ["Values", "values"]],
    "rest-api": [["Field", "key"], ["Values", "values"]],
    graphql: [["Field", "key"], ["Values", "values"]],
    ai: [["Name", "name"], ["Description", "description"]],
    forms: [["Name", "name"], ["Order", "order"], ["Group", "group"], ["Values", "values"]],
  };

  /** The reader whose part of the inspector edits `setting`, or "" for the data part. */
  function owner(setting) {
    for (const [r, list] of Object.entries(SETTINGS)) if (list.includes(setting)) return r;
    return "";
  }

  /** Whether `reader` reads the property: the node shape is read by it, and the property is neither deactivated nor hidden from it. */
  function reads(reader, get, nodeReaders) {
    if (!nodeReaders.includes(reader)) return false;
    if (get("deactivated") === true) return false;
    const hidden = get("hiddenFrom");
    return !(Array.isArray(hidden) && hidden.includes(reader));
  }

  /** The readers of the property, of those the node shape has. */
  const readersOf = (get, nodeReaders) => READERS.map(([r]) => r).filter((r) => reads(r, get, nodeReaders));

  /** A value as words: a term object (`{iri}`, `{value}`) or a plain value. */
  const term = (t) => (t && typeof t === "object" ? (t.iri ? tail(t.iri) : String(t.value ?? "")) : String(t));
  /** The kinds of value, as words: datatype, class, kind or the list of allowed values. */
  function values(c) {
    if (Array.isArray(c.in) && c.in.length) return c.in.length > 4 ? c.in.slice(0, 3).map(term).join(", ") + ", …" : c.in.map(term).join(", ");
    if (c.datatype) return tail(c.datatype);
    if (c.class) return tail(c.class);
    if (c.node) return "→ " + tail(c.node);
    if (c.nodeKind) return tail(c.nodeKind);
    return "any";
  }
  /** How many values, as `min..max` (`*` for no maximum). */
  const count = (c) => (c.minCount ?? 0) + ".." + (c.maxCount ?? "*");

  /** The words of a setting's value, for a cell: IRIs by their tail, `Facet-Range` as "range". */
  function words(v) {
    if (v == null || v === "" || v === false) return "";
    if (v === true) return "yes";
    if (Array.isArray(v)) return v.map(words).join(", ");
    if (typeof v === "object") return "set";
    const s = String(v);
    return /^(https?:|urn:)/.test(s) ? tail(s).replace(/^(Facet|Time|Group)-/, "").replace(/^(\w)/, (m) => m.toLowerCase()) : s;
  }

  /**
   * One cell of the matrix: how `reader` uses the property, "–" when it leaves it out.
   * `get` gives settings and, for `severity`, `values` and `count`, the constraints' words.
   */
  function cell(reader, get, nodeReaders, groupLabel) {
    if (!reads(reader, get, nodeReaders)) return "–";
    switch (reader) {
      case "validation": { const s = words(get("severity")); return s && s !== "violation" ? s.toLowerCase() : "✓"; }
      case "map": return get("facet") ? words(get("facet")) + " facet" : "✓";
      case "describe": return get("hidden") === true ? "hidden" : get("group") ? groupLabel(get("group")) : "✓";
      case "search": return get("facet") ? "filter" : "✓";
      case "ogc-features": case "rest-api": case "graphql": return get("key") || "✓";
      case "forms": return get("hidden") === true ? "hidden" : "✓";
      default: return "✓";
    }
  }

  /** "Also read by": the property's other readers, said short. */
  function alsoReadBy(reader, readers) {
    const others = READERS.map(([r]) => r).filter((r) => r !== reader);
    const by = others.filter((r) => readers.includes(r));
    if (!by.length) return "no other reader";
    if (by.length === others.length) return `all ${others.length} others`;
    const not = others.filter((r) => !by.includes(r));
    return not.length <= 3 ? `${by.length} other${by.length > 1 ? "s" : ""}, not ${not.map(label).join(", ")}`
      : by.map(label).join(", ");
  }

  /** The properties as `reader` lists them: those it reads, by order then name. */
  function ordered(rows) {
    return [...rows].sort((a, b) => (a.order ?? Infinity) - (b.order ?? Infinity) || String(a.name).localeCompare(String(b.name)));
  }

  return { READERS, SETTINGS, NOTES, NODE_SETTINGS, COLUMNS, label, isReader, owner, reads, readersOf, values, count, words, cell, alsoReadBy, ordered };
});
