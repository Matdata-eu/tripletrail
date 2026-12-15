// The Datasets page's table (#1210): its columns, the search, the mode filter and the sort,
// on rows of `{ d, s }` (a dataset of /$/datasets and its numbers from /$/stats, those of the
// target for an alias). Only fields both answers already carry: nothing extra is read.
// Plain JavaScript, loaded before app.js; `node --test` reads it as a module.
"use strict";

(function (root, make) {
  if (typeof module === "object" && module.exports) module.exports = make();
  else root.TripleTrailDatasetsTable = make();
})(typeof self !== "undefined" ? self : this, function () {
  const time = (v) => (v ? Date.parse(v) || 0 : null);
  /**
   * The columns after Name, in order. `value` is what sorts (a number, a text, or null for
   * none, which sorts last); `num` right-aligns; `def` is shown until the columns are chosen.
   * Numbers of an alias are its target's, as the row says where it points.
   */
  const COLUMNS = [
    { key: "title", label: "Title", def: true, wide: true, value: ({ d }) => d.title || null },
    { key: "description", label: "Description", def: true, wide: true, value: ({ d }) => d.description || null },
    { key: "mode", label: "Mode", def: true, value: ({ d }) => (d.alias ? "alias" : d.mode) },
    { key: "triples", label: "Triples", def: true, num: true, value: ({ s }) => s.triples ?? null },
    { key: "graphs", label: "Graphs", num: true, value: ({ s }) => s.graphs ?? null },
    { key: "sizeOnDisk", label: "On disk", def: true, num: true, value: ({ d, s }) => (d.alias ? null : s.sizeOnDisk ?? null) },
    { key: "mappedBytes", label: "Mapped", num: true, value: ({ d, s }) => (d.alias ? null : s.mappedBytes ?? null) },
    { key: "lastWrite", label: "Last write", def: true, num: true, value: ({ s }) => time(s.lastWrite) },
    { key: "requests", label: "Requests", def: true, num: true, value: ({ d, s }) => (d.alias ? null : s.Requests ?? null) },
    { key: "queries", label: "Queries", num: true, value: ({ d, s }) => (d.alias ? null : s.queries ?? null) },
    { key: "updates", label: "Updates", num: true, value: ({ d, s }) => (d.alias ? null : s.updates ?? null) },
    { key: "failed", label: "Failed", num: true, value: ({ d, s }) => (d.alias ? null : s.RequestsBad ?? null) },
    { key: "spatialIndex", label: "Spatial index", value: ({ d, s }) => (d.alias ? null : (s.spatialIndexReady ?? d.spatialIndexReady) ? "ready" : "building") },
    { key: "store", label: "Store", value: ({ d, s }) => (d.alias ? null : s.store || d.store || null) },
    { key: "attached", label: "Attached", num: true, value: ({ d, s }) => (d.alias ? null : time(s.attached || d.attached)) },
    { key: "location", label: "Location / target", value: ({ d }) => (d.alias ? "→ " + d.target : d.location || null) },
  ];
  const byKey = Object.fromEntries(COLUMNS.map((c) => [c.key, c]));
  /** The columns shown at first. */
  const defaults = () => COLUMNS.filter((c) => c.def).map((c) => c.key);

  /** The columns kept in the browser (a JSON list of keys), or the defaults; unknown keys go. */
  function shownColumns(raw) {
    try {
      const list = JSON.parse(raw);
      if (Array.isArray(list)) return COLUMNS.map((c) => c.key).filter((k) => list.includes(k));
    } catch (e) { /* the defaults */ }
    return defaults();
  }

  /** The rows whose name, alias, title or description has the search text, of the mode chosen. */
  function filter(rows, q, mode) {
    const words = (q || "").trim().toLowerCase().split(/\s+/).filter(Boolean);
    return rows.filter(({ d }) => {
      if (mode === "alias" ? !d.alias : mode && mode !== "all" ? d.alias || d.mode !== mode : false) return false;
      const text = [d.name, d.title, d.description, d.alias ? d.target : null, ...(d.aliases || [])].filter(Boolean).join(" ").toLowerCase();
      return words.every((w) => text.includes(w));
    });
  }

  const collator = typeof Intl !== "undefined" ? new Intl.Collator(undefined, { numeric: true, sensitivity: "base" }) : null;
  /** The rows sorted on a column ("name" or a column's key), `dir` 1 or -1; empty values last. */
  function sort(rows, key, dir) {
    const col = byKey[key];
    const value = col ? col.value : ({ d }) => d.name;
    const d = dir < 0 ? -1 : 1;
    return rows
      .map((r, i) => ({ r, i, v: value(r) }))
      .sort((a, b) => {
        if (a.v == null || b.v == null) return a.v == null && b.v == null ? a.i - b.i : a.v == null ? 1 : -1;
        const c = typeof a.v === "number" && typeof b.v === "number" ? a.v - b.v
          : collator ? collator.compare(String(a.v), String(b.v)) : String(a.v).localeCompare(String(b.v));
        return c * d || a.r.d.name.localeCompare(b.r.d.name);
      })
      .map((x) => x.r);
  }

  return { COLUMNS, defaults, shownColumns, filter, sort };
});
