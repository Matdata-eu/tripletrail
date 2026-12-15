// The Shapes page's Table (#1227): every node shape in one table, a view per reader whose
// columns are the settings that reader reads, sorted and filtered on any column. The pure parts
// (the views, their columns, the text of a value, filtering and sorting) live here; shapes.js
// draws the table and edits its cells into the draft. Plain JavaScript, loaded before
// shapes.js; `node --test` reads it as a module.
"use strict";

(function (root, make) {
  if (typeof module === "object" && module.exports) module.exports = make();
  else root.TripleTrailShapesTable = make();
})(typeof self !== "undefined" ? self : this, function () {
  /** The views: all readers, or one reader's settings. */
  const VIEWS = [
    ["all", "All readers"], ["validation", "Validation"], ["map", "Map"], ["describe", "Describe pages"],
    ["search", "Search"], ["ogc-features", "OGC API Features"], ["rest-api", "REST API"],
    ["graphql", "GraphQL API"], ["ai", "AI assistant"], ["forms", "Forms"],
  ];

  // The columns every view starts with: which shape, where it comes from, how many instances.
  const SHAPE = [
    { key: "shape", label: "Node shape", kind: "shape" },
    { key: "layer", label: "From", kind: "layer" },
    { key: "instances", label: "Instances", kind: "count" },
  ];
  const col = (setting, label, kind) => ({ key: setting, setting, label, kind });
  const READS = { key: "reads", label: "Reads it", kind: "reads" };
  const NAME = col("name", "Name", "text");
  const KEY = col("key", "Key", "text");
  const DESCRIPTION = col("description", "Description", "text");
  const IRI_TEMPLATE = col("iriTemplate", "IRI template", "text");
  const DEACTIVATED = col("deactivated", "Deactivated", "flag");
  /** Per view, the settings of a node shape that its reader reads. */
  const BY_VIEW = {
    all: [NAME, KEY, col("hiddenFrom", "Hidden from", "readers"), col("onlyFor", "Only for", "readers"),
      col("profiles", "Profiles", "profiles"), DEACTIVATED, { key: "properties", label: "Property shapes", kind: "count" }],
    validation: [READS, DEACTIVATED],
    map: [READS, NAME, col("color", "Map colour", "color"), col("minZoom", "Shown from zoom", "number"),
      col("mergeBelow", "Merge small features below zoom", "number"), col("drawOrder", "Draw order", "number")],
    describe: [READS, NAME, DESCRIPTION],
    search: [READS, NAME, col("searchable", "Searchable", "boolean")],
    "ogc-features": [READS, NAME, KEY],
    "rest-api": [READS, KEY, IRI_TEMPLATE],
    graphql: [READS, KEY],
    ai: [READS, NAME, DESCRIPTION],
    forms: [READS, NAME, IRI_TEMPLATE],
  };

  /** The columns of a view (an unknown view is "all"). */
  const columns = (view) => [...SHAPE, ...(BY_VIEW[view] || BY_VIEW.all)];

  /** Whether `view` is one of the views. */
  const isView = (view) => VIEWS.some(([k]) => k === view);

  /** A cell's value as text, for its filter and as it reads. */
  function text(v) {
    if (v == null || v === "") return "";
    if (Array.isArray(v)) return v.map(text).filter(Boolean).join(", ");
    if (v === true) return "yes";
    if (v === false) return "no";
    return String(v);
  }

  /** The rows whose cells hold every filter's text (any case), by `textOf(row, key)`. */
  function filter(rows, filters, textOf) {
    const on = Object.entries(filters || {}).map(([k, q]) => [k, (q || "").trim().toLowerCase()]).filter(([, q]) => q);
    return on.length ? rows.filter((r) => on.every(([k, q]) => textOf(r, k).toLowerCase().includes(q))) : rows;
  }

  /** Two values in order: numbers as numbers, text as text with its numbers, nothing last. */
  function compare(a, b) {
    const none = (v) => v == null || v === "" || (Array.isArray(v) && !v.length);
    if (none(a) || none(b)) return none(a) - none(b);
    if (typeof a === "number" && typeof b === "number") return a - b;
    return text(a).localeCompare(text(b), undefined, { numeric: true, sensitivity: "base" });
  }

  /** The rows sorted on `key` by `valueOf(row, key)`, `dir` "asc" or "desc"; nothing stays last. */
  function sort(rows, key, dir, valueOf) {
    if (!key) return rows;
    const sign = dir === "desc" ? -1 : 1;
    const none = (v) => v == null || v === "" || (Array.isArray(v) && !v.length);
    return rows.map((r, i) => [r, valueOf(r, key), i]).sort(([, a, i], [, b, j]) => {
      if (none(a) !== none(b)) return none(a) - none(b);
      return sign * compare(a, b) || i - j;
    }).map(([r]) => r);
  }

  /**
   * The readers' lists after a reader is switched on or off for a shape: off adds it to
   * `hiddenFrom` (`onlyFor` stays, as an empty one would mean all readers); on takes it out of
   * `hiddenFrom`, and adds it to `onlyFor` when that list is not empty.
   */
  function toggleReader(hiddenFrom, onlyFor, reader, on) {
    const hidden = new Set(hiddenFrom || []);
    const only = new Set(onlyFor || []);
    if (on) {
      hidden.delete(reader);
      if (only.size) only.add(reader);
    } else {
      hidden.add(reader);
    }
    return { hiddenFrom: [...hidden], onlyFor: [...only] };
  }

  return { VIEWS, columns, isView, text, filter, compare, sort, toggleReader };
});
