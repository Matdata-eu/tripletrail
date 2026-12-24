// The Shapes pages' draft (#1224): every unsaved change to a dataset's shapes (settings,
// constraints, groups, the set's settings, new groups and profiles, node shapes and property
// shapes made or deleted) in one object that every
// Shapes sub-page reads, kept in the browser's local storage per dataset and user so that it
// survives a reload, and cleared on Save or Discard. Its `body` is what `POST …/shapes/edit`
// takes. Plain JavaScript, loaded before shapes.js; `node --test` reads it as a module.
"use strict";

(function (root, make) {
  if (typeof module === "object" && module.exports) module.exports = make();
  else root.TripleTrailShapesDraft = make();
})(typeof self !== "undefined" ? self : this, function () {
  const PREFIX = "tripletrail-shapes-draft:";

  /** The storage key of a dataset's draft for one user ("" when nobody is signed in). */
  const storageKey = (ds, who) => PREFIX + encodeURIComponent(who || "") + ":" + encodeURIComponent(ds);

  /** A draft with no changes. */
  const empty = () => ({ changes: [], groups: [], set: {}, added: [], newGroups: [], newProfiles: [], shapes: [], properties: [], toOwn: [] });

  /**
   * How many changes are not saved yet: settings and constraints, groups, set settings, and
   * node shapes and property shapes made or deleted (#1229).
   */
  const count = (d) => (d ? d.changes.length + d.groups.length + Object.keys(d.set || {}).length
    + (d.shapes || []).length + (d.properties || []).length : 0);

  /** The body of `POST …/shapes/edit` for the draft. */
  function body(d) {
    return {
      changes: d.changes.map(([, c]) => c),
      profiles: d.newProfiles,
      groups: d.groups.map(([, g]) => g),
      ...(Object.keys(d.set || {}).length ? { set: d.set } : {}),
      ...((d.shapes || []).length ? { shapes: d.shapes } : {}),
      ...((d.properties || []).length ? { properties: d.properties } : {}),
    };
  }

  /**
   * The draft in two (#1512): the changes of shapes that `inGraph(iri)` says are changed in
   * their graph of the data, by shape, and the rest, which goes to the own set. A property
   * shape the draft makes is the own set's, and so is what the draft sets on it.
   */
  function split(d, inGraph) {
    const made = new Set((d.properties || []).map((p) => JSON.stringify([p.shape, p.path])));
    const graph = new Map();
    const rest = [];
    for (const [k, c] of d.changes) {
      if (!inGraph(c.shape) || (c.path && made.has(JSON.stringify([c.shape, c.path])))) { rest.push([k, c]); continue; }
      if (!graph.has(c.shape)) graph.set(c.shape, []);
      graph.get(c.shape).push(c);
    }
    return { graph, rest: { ...d, changes: rest } };
  }

  const tail = (iri) => String(iri || "").replace(/^.*[/#:]/, "");
  /**
   * The outline as the draft makes it (#1229): the node shapes and property shapes it makes,
   * marked `drafted`, and without those it deletes. The outline given is left as it is.
   */
  function apply(outline, d) {
    if (!outline || !d || (!(d.shapes || []).length && !(d.properties || []).length)) return outline;
    let shapes = outline.shapes.map((s) => ({ ...s, properties: [...(s.properties || [])] }));
    for (const x of d.shapes || []) {
      if (x.delete) { shapes = shapes.filter((s) => s.iri !== x.iri); continue; }
      if (shapes.some((s) => s.iri === x.iri)) continue;
      shapes.push({ iri: x.iri, key: tail(x.iri), name: x.name || tail(x.iri), classes: x.targetClass ? [x.targetClass] : [],
        layer: "own", constraints: {}, properties: [], instances: 0, refines: false, overrides: false, drafted: true });
    }
    for (const x of d.properties || []) {
      const s = shapes.find((n) => n.iri === x.shape);
      if (!s) continue;
      if (x.delete) { s.properties = s.properties.filter((p) => p.path !== x.path); continue; }
      if (s.properties.some((p) => p.path === x.path)) continue;
      const constraints = {};
      for (const k of ["datatype", "class", "node"]) if (x[k]) constraints[k] = x[k];
      s.properties.push({ iri: x.shape + " " + x.path, key: tail(x.path), name: x.name || tail(x.path), path: x.path,
        constraints, order: s.properties.length, drafted: true });
    }
    return { ...outline, shapes };
  }

  /** Whether a stored value is a draft this page can use: anything else is dropped. */
  function valid(d) {
    const pairs = (a) => Array.isArray(a) && a.every((p) => Array.isArray(p) && p.length === 2 && typeof p[0] === "string" && p[1] && typeof p[1] === "object");
    return !!d && typeof d === "object" && pairs(d.changes) && pairs(d.groups)
      && d.set && typeof d.set === "object" && !Array.isArray(d.set)
      && Array.isArray(d.added) && Array.isArray(d.newGroups) && Array.isArray(d.newProfiles)
      && (d.shapes == null || Array.isArray(d.shapes)) && (d.properties == null || Array.isArray(d.properties)) && (d.toOwn == null || Array.isArray(d.toOwn));
  }

  /**
   * The draft kept for a dataset and user, with the version of the shapes it was started on,
   * or null. A draft that can't be read is removed.
   */
  function read(storage, ds, who) {
    let raw = null;
    try { raw = storage.getItem(storageKey(ds, who)); } catch (e) { return null; }
    if (!raw) return null;
    try {
      const d = JSON.parse(raw);
      if (valid(d)) return { ...d, shapes: d.shapes || [], properties: d.properties || [], toOwn: d.toOwn || [] };
    } catch (e) { /* dropped below */ }
    try { storage.removeItem(storageKey(ds, who)); } catch (e) { /* storage off */ }
    return null;
  }

  /**
   * Keeps the draft for a dataset and user, with the version it was started on; a draft
   * without changes is removed. False when the browser keeps nothing (a private window, full
   * storage): the page still holds the draft until it is left.
   */
  function keep(storage, ds, who, d, version) {
    try {
      if (!count(d) && !(d && (d.newGroups.length || d.newProfiles.length))) storage.removeItem(storageKey(ds, who));
      else storage.setItem(storageKey(ds, who), JSON.stringify({ ...d, version: version ?? null, kept: Date.now() }));
      return true;
    } catch (e) { return false; }
  }

  /** Removes the draft of a dataset and user (Save, Discard). */
  function drop(storage, ds, who) {
    try { storage.removeItem(storageKey(ds, who)); } catch (e) { /* storage off */ }
  }

  return { storageKey, empty, count, body, split, apply, read, keep, drop };
});
