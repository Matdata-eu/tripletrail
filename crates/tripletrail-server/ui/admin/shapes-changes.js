// The Shapes page's Changes (#1228): what the draft changes, item by item, against the saved
// shapes, for the summary of the Changes page. Plain JavaScript, loaded before shapes.js;
// `node --test` reads it as a module.
"use strict";

(function (root, make) {
  if (typeof module === "object" && module.exports) module.exports = make();
  else root.TripleTrailShapesChanges = make();
})(typeof self !== "undefined" ? self : this, function () {
  const tail = (iri) => String(iri || "").replace(/^.*[/#:]/, "");
  const BY_LANGUAGE = new Set(["name", "description", "message"]);
  const given = (v) => v != null && v !== "" && !(Array.isArray(v) && !v.length);

  /** A value as words: IRIs by their tail, terms by their value, lists joined. */
  function words(v) {
    if (!given(v)) return "none";
    if (v === true) return "yes";
    if (v === false) return "no";
    if (Array.isArray(v)) return v.map(words).join(", ");
    if (typeof v === "object") return v.iri ? tail(v.iri) : v.value != null ? String(v.value) + (v.lang ? "@" + v.lang : "") : "set";
    const s = String(v);
    // The vocabulary's terms by their word: `tts:Facet-Range` as "range".
    if (!/^(https?:|urn:)/.test(s)) return s;
    const t = tail(s);
    const term = /^(?:Facet|Time|Reader)-(\w+)$/.exec(t) || /^(Violation|Warning|Info)$/.exec(t);
    return term ? term[1].toLowerCase() : t;
  }

  /** A setting's or constraint's value as saved on `row`, in `lang` for those given per language. */
  function saved(row, name, constraint, lang) {
    const from = constraint ? row.constraints || {} : row;
    if (BY_LANGUAGE.has(name)) {
      const by = from[name + "ByLanguage"];
      if (by && lang in by) return by[lang];
      return lang ? null : from[name];
    }
    return from[name];
  }

  const same = (a, b) => JSON.stringify(given(a) ? a : null) === JSON.stringify(given(b) ? b : null);

  /**
   * The draft's changes as rows: `{ kind, shape, path, item, what, before, after }`, kind
   * Added, Changed or Removed. `draft` is the page's draft (shapes-draft.js), `shapes` the
   * outline's shapes, `label(kind, name)` the form's name of a setting or constraint, `title(s)`
   * a shape's name and `groupName(iri)` a group's. A change back to the saved value is no row.
   */
  function summarize(draft, shapes, { label = (k, n) => n, title = (s) => tail(s.iri), groupName = tail, newGroups = [] } = {}) {
    const rows = [];
    const kindOf = (before, after) => (!given(before) ? "Added" : !given(after) ? "Removed" : "Changed");
    // Node shapes and property shapes made or deleted (#1229); a delete names what it deleted.
    const nameOf = (iri, fallback) => { const s = shapes.find((x) => x.iri === iri); return s ? title(s) : fallback || tail(iri); };
    for (const x of draft.shapes || []) {
      rows.push(x.delete
        ? { kind: "Removed", shape: x.iri, path: null, item: x.name || tail(x.iri), what: "Node shape", before: x.name || tail(x.iri), after: "" }
        : { kind: "Added", shape: x.iri, path: null, item: nameOf(x.iri, x.name), what: "Node shape", before: "none",
          after: x.targetClass ? "for " + tail(x.targetClass) : "no target class" });
    }
    for (const x of draft.properties || []) {
      const item = nameOf(x.shape) + " › " + (x.name || tail(x.path));
      const kind = x.datatype ? tail(x.datatype) : x.class ? "a " + tail(x.class) : x.node ? "→ " + nameOf(x.node) : "any value";
      rows.push(x.delete
        ? { kind: "Removed", shape: x.shape, path: x.path, item, what: "Property shape", before: tail(x.path), after: "" }
        : { kind: "Added", shape: x.shape, path: x.path, item, what: "Property shape", before: "none", after: kind });
    }
    for (const [, c] of draft.changes || []) {
      const shape = shapes.find((s) => s.iri === c.shape);
      const prop = shape && c.path ? (shape.properties || []).find((p) => p.path === c.path) : null;
      const row = prop || (c.path ? null : shape);
      const name = c.constraint || c.setting;
      const before = row ? saved(row, name, !!c.constraint, c.lang || "") : null;
      if (same(before, c.value)) continue;
      const of = shape ? title(shape) : tail(c.shape);
      rows.push({
        kind: kindOf(before, c.value), shape: c.shape, path: c.path || null,
        item: c.path ? of + " › " + ((prop && prop.name) || tail(c.path)) : of,
        what: label(c.constraint ? "constraint" : "setting", name) + (c.lang ? " (" + c.lang + ")" : ""),
        before: words(before), after: words(c.value),
      });
    }
    const made = new Set(newGroups.map((g) => g.iri));
    for (const [iri, g] of draft.groups || []) {
      for (const k of ["label", "order"]) {
        if (!(k in g)) continue;
        rows.push({ kind: made.has(iri) ? "Added" : "Changed", shape: null, path: null, group: iri,
          item: "Group " + groupName(iri), what: k === "label" ? "Name" + (g.lang ? " (" + g.lang + ")" : "") : "Order",
          before: made.has(iri) ? "none" : "", after: words(g[k]) });
      }
    }
    for (const g of newGroups) {
      if ((draft.groups || []).some(([iri]) => iri === g.iri)) continue;
      rows.push({ kind: "Added", shape: null, path: null, group: g.iri, item: "Group " + groupName(g.iri), what: "New group", before: "none", after: words(g.label) });
    }
    for (const p of draft.newProfiles || []) {
      rows.push({ kind: "Added", shape: null, path: null, item: "Profile " + (p.label || tail(p.iri)), what: "New profile", before: "none", after: words(p.label || p.iri) });
    }
    for (const [k, v] of Object.entries(draft.set || {})) {
      rows.push({ kind: given(v) ? "Changed" : "Removed", shape: null, path: null, item: "The set", what: label("set", k), before: "", after: words(v) });
    }
    return rows;
  }

  /** How many shapes the rows touch, for the summary's first line. */
  const shapesTouched = (rows) => new Set(rows.filter((r) => r.shape).map((r) => r.shape)).size;

  // ---------- the saved changes (#1349): GET …/shapes/history ----------
  const KIND = { added: "Added", removed: "Removed", changed: "Changed" };
  /** A property shape's path as written in the history (a SPARQL path) in short words. */
  const pathWords = (path) => String(path || "").replace(/<([^>]*)>/g, (_, iri) => tail(iri));

  /**
   * One saved change's shapes as rows: `{ kind, shape, path, item, what, before, after }`, a
   * row per field changed, or one for a shape added or removed. `title(iri)` is a shape's name
   * and `label(iri)` a field's (a setting's or constraint's predicate).
   */
  function historyRows(entry, { title = tail, label = tail } = {}) {
    const rows = [];
    for (const s of (entry && entry.shapes) || []) {
      const shape = s.of || s.shape || null;
      const item = s.of ? title(s.of) + " › " + pathWords(s.path || s.shape) : title(s.shape);
      const what = s.of ? "Property shape" : "Node shape";
      if (!s.fields || !s.fields.length) {
        // A shape added or removed whole: its Turtle, as saved then.
        rows.push({ kind: KIND[s.change] || "Changed", shape, path: s.path || null, item, what,
          before: s.change === "removed" ? "set" : "none", after: s.change === "removed" ? "none" : "set", turtle: s.turtle || null });
        continue;
      }
      for (const f of s.fields) {
        rows.push({ kind: KIND[f.change] || "Changed", shape, path: s.path || null, item, what: label(f.field),
          before: words(f.old), after: words(f.new) });
      }
    }
    return rows;
  }

  /** What a saved change was, in words: "Edited on this page", "Rolled back to version 3"… */
  function historyWhat(e) {
    switch (e.kind) {
      case "edit": return "Edited on this page";
      case "files": return "Files replaced";
      case "file": return "File saved";
      case "customise": return "Customised";
      case "rollback": return e.restored != null ? "Rolled back to version " + e.restored : "Rolled back";
      case "git": return "Pulled from git";
      case "pack": return e.pack ? "Pack " + e.pack + (e.removed ? " removed" : " installed") : "Pack";
      default: return e.kind || "Saved";
    }
  }

  return { words, saved, summarize, shapesTouched, historyRows, historyWhat };
});
