// The Shapes pages' draft (#1224): every unsaved change to a dataset's shapes (settings,
// constraints, groups, the set's settings, new groups and profiles) in one object that every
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
  const empty = () => ({ changes: [], groups: [], set: {}, added: [], newGroups: [], newProfiles: [] });

  /** How many changes are not saved yet: settings and constraints, groups, and set settings. */
  const count = (d) => (d ? d.changes.length + d.groups.length + Object.keys(d.set || {}).length : 0);

  /** The body of `POST …/shapes/edit` for the draft. */
  function body(d) {
    return {
      changes: d.changes.map(([, c]) => c),
      profiles: d.newProfiles,
      groups: d.groups.map(([, g]) => g),
      ...(Object.keys(d.set || {}).length ? { set: d.set } : {}),
    };
  }

  /** Whether a stored value is a draft this page can use: anything else is dropped. */
  function valid(d) {
    const pairs = (a) => Array.isArray(a) && a.every((p) => Array.isArray(p) && p.length === 2 && typeof p[0] === "string" && p[1] && typeof p[1] === "object");
    return !!d && typeof d === "object" && pairs(d.changes) && pairs(d.groups)
      && d.set && typeof d.set === "object" && !Array.isArray(d.set)
      && Array.isArray(d.added) && Array.isArray(d.newGroups) && Array.isArray(d.newProfiles);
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
      if (valid(d)) return d;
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

  return { storageKey, empty, count, body, read, keep, drop };
});
