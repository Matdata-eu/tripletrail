// The shapes editor (#145): browse a dataset's shapes by class, change the settings the
// readers read (names, order, groups, what each reader shows) in a table, edit the Turtle of
// the dataset's own files with live checks, and roll back to a kept version. The SHACL Core
// constraints of a shape (#1137) are set in its form's Constraints block, from a menu that the
// editor shapes (GET …/shapes/form) fill, and property groups are made, renamed and ordered.
// Unsaved changes are undone and redone (#1138) with the buttons, Ctrl+Z and Ctrl+Shift+Z. They are
// one draft for the whole dataset (#1224, shapes-draft.js), kept in the browser across reloads
// until Save or Discard, and the bar above the page shows either the draft or the saved
// version. Saving goes
// through the shapes admin API (/$/datasets/{ds}/shapes/…), which checks every version before
// it is kept. Plain JavaScript like app.js, which calls TripleTrailShapes.render(ui, args).
//
// /$/ui/shapes             the first dataset
// /$/ui/shapes/{dataset}   that dataset's shapes
"use strict";

window.TripleTrailShapes = (function () {
  const Table = typeof TripleTrailShapesTable !== "undefined" ? TripleTrailShapesTable : null;
  const READERS = ["validation", "map", "describe", "search", "ogc-features", "rest-api", "graphql", "ai", "forms"];
  /** A reader's name as Seen by gives it (Map, OGC, REST…), not its key (#1307). */
  const readerLabel = (r) => (window.TripleTrailShapesLens ? window.TripleTrailShapesLens.label(r) : r);
  let ui = null;
  let state = null;
  const el = (...a) => ui.el(...a);
  const page = () => document.getElementById("page-shapes");
  const fill = (node, ...children) => node.replaceChildren(...children.flat().filter((c) => c != null && c !== false));
  const base = (ds) => "/$/datasets/" + encodeURIComponent(ds) + "/shapes";
  const short = (iri) => { const n = (iri || "").replace(/^.*[/#:]/, ""); try { return decodeURIComponent(n) || iri; } catch (e) { return n || iri; } };
  /**
   * A shape's label or name, else the last part of its IRI: several shapes can target one class
   * (#2089). The IRI of a generated shape is made from its class, whose name it gets.
   */
  const title = (s) => s.label || s.name || (s.classes && s.classes[0] && s.iri.startsWith("urn:tripletrail:shape:") ? short(s.classes[0]) : short(s.iri));
  /** The classes a shape targets, when its name doesn't say them. */
  const targets = (s) => (s.classes || []).map(short).filter((c) => c !== title(s)).join(", ");
  const Draft = window.TripleTrailShapesDraft;
  const storage = () => { try { return window.localStorage; } catch (e) { return null; } };

  async function render(shared, args) {
    ui = shared;
    const list = await ui.api("GET", "/$/datasets").catch((e) => { ui.fail(e); return { datasets: [] }; });
    const names = list.datasets.map((d) => d.name).filter((n) => !n.startsWith("$"));
    const ds = args[0] ? decodeURIComponent(args[0]) : names[0];
    if (!ds) {
      fill(page(), el("h2", {}, "Shapes"), el("p", { class: "muted" }, "There is no dataset yet."));
      return;
    }
    // The link's shape (`?shape=IRI`), else the one picked before on this dataset.
    const link = new URLSearchParams(location.search);
    const linked = link.get("shape");
    const tab = TABS.some(([k]) => k === link.get("tab")) ? link.get("tab") : state && state.ds === ds ? state.tab : "overview";
    const who = ui.who ? await ui.who().catch(() => "") : "";
    const lens = link.get("lens") || (state && state.ds === ds ? state.lens : "all");
    // The Table (#1227): `?mode=table`, its reader's view (`?reader=`) and sort (`?sort=`, `?dir=`).
    const same = state && state.ds === ds;
    const mode = ["table", "diagram", "changes"].includes(link.get("mode")) ? link.get("mode") : link.has("shape") || !same ? "browse" : state.mode;
    const tview = Table && Table.isView(link.get("reader")) ? link.get("reader") : same ? state.tview : "all";
    const tsort = link.get("sort") || (same ? state.tsort : null);
    const tdir = link.get("dir") === "desc" ? "desc" : link.get("sort") ? "asc" : same ? state.tdir : "asc";
    state = { ds, names, who, view: "draft", tab, lens, sample: null, mode, tview, tsort, tdir, tfilters: same ? state.tfilters : {}, open: new Set(), outline: null, selected: linked || (state && state.ds === ds ? state.selected : null), changes: new Map(), groupChanges: new Map(), setChanges: {}, newGroups: [], added: new Set(), undo: [], redo: [], error: null, search: "", profile: "", newProfiles: [], newShapes: [], newProps: [], toOwn: new Set(), homes: new Map(), refused: null, formFor: null, form: state ? state.form : null };
    await load();
  }

  async function load() {
    state.dry = null;
    try {
      // Before the outline: a shape changed between the two is refused on Save, not overwritten.
      const homes = await ui.api("GET", dataShape()).then((r) => ({ shapes: r.shapes })).catch((e) => ({ reason: e.message }));
      state.savedOutline = await ui.api("GET", base(state.ds) + "/outline");
      // A shape without an IRI has no address to open or change it by (#2018).
      const addressed = state.savedOutline.shapes.filter((s) => s.iri);
      state.unaddressed = state.savedOutline.shapes.length - addressed.length;
      state.savedOutline.shapes = addressed;
      state.homes = new Map((homes.shapes || state.savedOutline.shapes.filter((s) => s.layer === "data" && s.iri)
        .map((s) => ({ shape: s.iri, graphs: s.graphs || [], editable: false, reason: homes.reason }))).map((h) => [h.shape, h]));
      state.outline = state.savedOutline;
      // Whether the readers show the classes without a shape (#1481).
      state.shown = await ui.api("GET", "/$/datasets/" + encodeURIComponent(state.ds))
        .then((d) => d.generatedShapes !== false).catch(() => true);
      if (!state.form) state.form = await ui.api("GET", base(state.ds) + "/form").catch(() => null);
      // Reviewed changes (TripleTrail Enterprise): proposals are pull requests on the bound
      // repository. The open build answers 501, and the page then offers the export only.
      state.review = state.outline.bound ? await ui.api("GET", base(state.ds) + "/proposals").catch(() => null) : null;
    } catch (e) {
      fill(page(), el("h2", {}, "Shapes"), el("p", { class: "error" }, e.message));
      return;
    }
    const shapes = state.outline.shapes;
    // `?class=IRI` (#1157): the shape that targets that class, the
    // dataset's own first.
    const forClass = new URLSearchParams(location.search).get("class");
    if (forClass) {
      const targeting = shapes.filter((s) => (s.classes || []).includes(forClass));
      const pick = targeting.find((s) => s.layer === "own") || targeting[0];
      if (pick) state.selected = pick.iri;
    }
    if (!shapes.some((s) => s.iri === state.selected)) state.selected = shapes.length ? shapes[0].iri : null;
    state.sample = null;
    state.dparents = null;
    state.dform = null;
    clearChanges();
    fromDraft();
    reshape();
    if (state.profile && !profiles().some((p) => p.iri === state.profile)) state.profile = "";
    draw();
  }

  // ---------- shapes in the data, changed in their graph (#1512, /{ds}/data-shape) ----------
  const dataShape = () => "/" + encodeURIComponent(state.ds) + "/data-shape";
  const ownEditable = () => !!(state.outline.editable || state.outline.bound);
  /** What the server says of a shape that the data holds and the own set doesn't change. */
  function homeOf(iri) {
    const s = state.savedOutline.shapes.find((x) => x.iri === iri);
    return s && s.layer === "data" ? state.homes.get(iri) || null : null;
  }
  /** Whether the changes of a shape go to its graph, not to the own set. */
  const inGraph = (iri) => !!homeOf(iri) && !state.toOwn.has(iri);
  /** Whether a property added to a shape goes to its graph (#1647); else it goes to the own set. */
  const addsTo = (iri) => inGraph(iri) && !!homeOf(iri).editable;
  /** The draft in what goes to graphs and what goes to the own set. */
  const split = () => Draft.split(toDraft(), inGraph, addsTo);
  /** Whether the page changes a shape, or its property shape of `path`, where its changes go. */
  function canEdit(iri = state.selected, path = null) {
    if (!inGraph(iri)) return ownEditable();
    const h = homeOf(iri);
    if (path && state.newProps.some((p) => p.shape === iri && p.path === path)) return h.editable || ownEditable();
    return h.editable && !(path && (h.shared || []).some((x) => x.path === path));
  }
  /** Whether Save has somewhere to write: the own set, or a graph. */
  const canSave = () => !!state.outline.editable || [...state.homes.keys()].some((iri) => canEdit(iri) && inGraph(iri));
  /** How many changes Save writes: with an own set that is kept elsewhere, those of graphs only. */
  const savable = () => (state.outline.editable ? pending()
    : [...split().graph.values()].reduce((n, g) => n + g.changes.length + g.properties.length, 0));

  /** The profiles: those the shapes name, and those made on the page but not saved yet. */
  const profiles = () => [...(state.outline.profiles || []), ...state.newProfiles];
  const profileName = (iri) => { const p = profiles().find((x) => x.iri === iri); return p && p.label ? p.label : short(iri); };
  /** The edit's body: the changes, the new profiles and the groups made, renamed or moved. */
  const editBody = () => JSON.stringify(Draft.body(toDraft()));
  /** How many changes are not saved yet. */
  const pending = () => state.changes.size + state.groupChanges.size + Object.keys(state.setChanges).length + state.newShapes.length + state.newProps.length;
  /**
   * The outline the pages show: the saved one with the node shapes and property shapes the
   * draft makes or deletes (#1229); the saved one as it is on **Saved version**.
   */
  function reshape(saved = state.view === "saved") {
    state.outline = saved ? state.savedOutline : Draft.apply(state.savedOutline, { shapes: state.newShapes, properties: state.newProps });
  }
  /** The unsaved changes as a draft (shapes-draft.js). */
  const toDraft = () => ({
    changes: [...state.changes], groups: [...state.groupChanges], set: { ...state.setChanges }, added: [...state.added],
    newGroups: state.newGroups.map((g) => ({ ...g })), newProfiles: state.newProfiles.map((p) => ({ ...p })),
    shapes: state.newShapes.map((x) => ({ ...x })), properties: state.newProps.map((x) => ({ ...x })), toOwn: [...state.toOwn],
  });
  /** The draft kept in the browser for this dataset (#1224), if any, as the unsaved changes. */
  function fromDraft() {
    const d = storage() && Draft.read(storage(), state.ds, state.who);
    if (!d) { state.draftVersion = null; return; }
    state.changes = new Map(d.changes);
    state.groupChanges = new Map(d.groups);
    state.setChanges = { ...d.set };
    state.added = new Set(d.added);
    state.newGroups = d.newGroups;
    state.newProfiles = d.newProfiles;
    state.newShapes = d.shapes || [];
    state.newProps = d.properties || [];
    state.toOwn = new Set(d.toOwn || []);
    state.draftVersion = d.version ?? null;
  }
  /** Keeps the unsaved changes in the browser, or removes them there once there are none. */
  function persist() {
    if (!state || !state.outline || !storage()) return;
    if (!pending() && !state.newGroups.length && !state.newProfiles.length) state.draftVersion = null;
    else if (state.draftVersion == null) state.draftVersion = state.outline.version ?? null;
    Draft.keep(storage(), state.ds, state.who, toDraft(), state.draftVersion);
  }
  /** Discard: the draft is gone, here and in the browser. */
  function discard() {
    clearChanges();
    if (storage()) Draft.drop(storage(), state.ds, state.who);
    state.view = "draft";
    draw();
  }
  function clearChanges() {
    state.undo = [];
    state.redo = [];
    state.changes.clear();
    state.groupChanges.clear();
    state.setChanges = {};
    state.added.clear();
    state.newProfiles = [];
    state.newGroups = [];
    state.newShapes = [];
    state.newProps = [];
    state.toOwn = new Set();
    state.refused = null;
    state.error = null;
    if (state.savedOutline) reshape(false);
  }

  // ---------- undo and redo of the unsaved changes (#1138) ----------
  /** The unsaved changes as they stand, and where the page was. */
  const snapshot = () => ({
    changes: [...state.changes], groups: [...state.groupChanges], set: { ...state.setChanges }, added: [...state.added],
    newGroups: state.newGroups.map((g) => ({ ...g })), newProfiles: state.newProfiles.map((p) => ({ ...p })),
    shapes: state.newShapes.map((x) => ({ ...x })), properties: state.newProps.map((x) => ({ ...x })), toOwn: [...state.toOwn],
    selected: state.selected, formFor: state.formFor,
  });
  /**
   * Keeps the changes as they stand before one is made: what Undo goes back to. The steps of
   * one action (a group moved renumbers them all) are one, as they come before the next task.
   */
  let remembering = false;
  function remember() {
    if (remembering) return;
    remembering = true;
    queueMicrotask(() => { remembering = false; });
    state.undo.push(snapshot());
    if (state.undo.length > 200) state.undo.shift();
    state.redo = [];
  }
  function restore(to) {
    state.changes = new Map(to.changes);
    state.groupChanges = new Map(to.groups);
    state.setChanges = { ...to.set };
    state.added = new Set(to.added);
    state.newGroups = to.newGroups;
    state.newProfiles = to.newProfiles;
    state.newShapes = to.shapes || [];
    state.newProps = to.properties || [];
    state.toOwn = new Set(to.toOwn || []);
    reshape();
    state.selected = to.selected;
    state.formFor = to.formFor;
    state.error = null;
    draw();
  }
  function undo() {
    if (!state || !state.undo.length) return;
    state.redo.push(snapshot());
    restore(state.undo.pop());
    state.focus = "shapes-undo";
    focusAfter();
  }
  function redo() {
    if (!state || !state.redo.length) return;
    state.undo.push(snapshot());
    restore(state.redo.pop());
    state.focus = "shapes-redo";
    focusAfter();
  }
  /** Back on the button pressed, or where it still can be pressed. */
  function focusAfter() {
    const b = document.getElementById(state.focus);
    state.focus = null;
    if (b && !b.disabled) b.focus();
    else document.getElementById(b && b.id === "shapes-undo" ? "shapes-redo" : "shapes-undo")?.focus();
  }
  /** Ctrl+Z and Ctrl+Shift+Z (or Ctrl+Y), ⌘ on a Mac; a text being typed keeps its own undo. */
  const typing = (t) => t && (t.isContentEditable || t.tagName === "TEXTAREA" ||
    (t.tagName === "INPUT" && !["checkbox", "radio", "button", "submit", "reset", "range", "color", "file"].includes(t.type)));
  document.addEventListener("keydown", (e) => {
    if (!state || document.body.dataset.page !== "shapes" || !(e.ctrlKey || e.metaKey) || e.altKey) return;
    const k = e.key.toLowerCase();
    if ((k !== "z" && k !== "y") || typing(e.target) || document.querySelector("dialog[open]")) return;
    e.preventDefault();
    if (k === "y" || e.shiftKey) redo(); else undo();
  });

  /** Whether a shape is in the profile shown: one of its profiles, or in none (so in all). */
  function inProfile(s) {
    if (!state.profile) return true;
    const v = state.changes.get(JSON.stringify([s.iri, null, "profiles", ""]));
    const list = v ? v.value : s.profiles || [];
    return !list.length || list.includes(state.profile);
  }

  /**
   * Where the shapes in use come from, in words (#1742): the outline's `source` names them for
   * programs ("local; version=1; dataShapes=4"), and its shapes say how many each has.
   */
  function sourceWords(o) {
    const said = Object.fromEntries((o.source || "").split("; ").map((p) => { const at = p.indexOf("="); return at < 0 ? [p, ""] : [p.slice(0, at), p.slice(at + 1)]; }));
    const pack = Object.keys(said).find((k) => k.startsWith("pack "));
    const count = (layer) => o.shapes.filter((s) => s.layer === layer).length;
    const shapes = (n) => `${ui.fmtNum(n)} ${n === 1 ? "shape" : "shapes"}`;
    const parts = [];
    if ("local" in said || "git" in said) parts.push("own set" + (said.version ? ", version " + said.version : "") + (said.commit ? ` (Git ${said.commit.slice(0, 7)})` : ""));
    if (pack) parts.push(pack);
    if (said.dataShapes) parts.push(`${shapes(Number(said.dataShapes))} from the data` + (said.cut ? `, the first ${ui.fmtNum(Number(said.cut))} read` : ""));
    const made = count("generated");
    if (said.generatedShapes === "false") parts.push("generated ones not shown");
    else if (made || !parts.length) parts.push(parts.length ? `${ui.fmtNum(made)} generated` : `${shapes(made)} generated from the data`);
    return parts.join(" · ");
  }

  /** The shape being shown. */
  const current = () => state.outline.shapes.find((s) => s.iri === state.selected);

  function header() {
    const o = state.outline;
    const picker = el("select", { "aria-label": "Dataset", onchange: (e) => ui.go("shapes/" + encodeURIComponent(e.target.value)) },
      state.names.map((n) => el("option", { value: n, selected: n === state.ds }, n)));
    const notes = [];
    if (o.bound) notes.push(el("p", { class: "access-warning", role: "note" }, "These shapes come from ", el("code", {}, o.bound),
      proposing() ? ": change them there. Here you can try changes and propose them as a pull request, or export them as Turtle files."
        : ": change them there. Here you can try changes and export them as Turtle files."));
    else if (!o.editable) notes.push(el("p", { class: "access-warning", role: "note" }, "This dataset can't keep shapes of its own (it is read-only, or in memory without --location): the shapes are shown, not changed."));
    return [
      el("div", { class: "shapes-head" },
        el("h2", {}, "Shapes"), picker, Table ? modeSwitch() : null,
        el("span", { class: "muted small" }, "In use: ", sourceWords(o)),
        o.version ? el("button", { type: "button", class: "btn small", onclick: versions }, `Versions (${o.versions.length})`) : null,
        state.review ? el("button", { type: "button", class: "btn small", onclick: proposalList }, `Proposals (${state.review.proposals.length})`) : null,
        el("a", { class: "btn small", href: base(state.ds) + "?format=text/turtle", target: "_blank", rel: "noopener" }, "All shapes as Turtle")),
      ...notes,
      shownLine(),
    ];
  }

  /**
   * Whether the classes that no shape of the pack or the own set targets are shown, and how
   * many there are (#1481): "Classes without a shape: shown (37)", or not shown, with the
   * button that switches it.
   */
  function shownLine() {
    const o = state.savedOutline || state.outline;
    const declared = new Set(o.shapes.filter((s) => s.layer !== "generated").flatMap((s) => s.classes || []));
    const without = o.shapes.filter((s) => s.layer === "generated" && (s.classes || []).length && !s.classes.some((c) => declared.has(c))).length;
    const turn = async (shown) => {
      try {
        await ui.api("POST", "/$/datasets/" + encodeURIComponent(state.ds) + "/generated-shapes", { params: { generatedShapes: String(shown) } });
        state.shown = shown;
        ui.toast(shown ? "Every class in the data is shown." : "Only classes with shapes are shown.", "ok");
        draw();
        document.getElementById("shapes-shown-switch")?.focus();
      } catch (e) {
        ui.fail(e);
      }
    };
    const can = !!(o.editable || o.bound);
    return el("p", { class: "shapes-shown small", id: "shapes-shown", role: "status" },
      "Classes without a shape: ",
      state.shown ? el("b", {}, `shown (${without})`) : el("b", {}, `not shown (${without} in the data)`),
      state.shown ? ". " : ". Map, Search, Records and the APIs show only the classes that have a shape; describe pages and SPARQL still have every class. ",
      el("button", { type: "button", class: "btn small", id: "shapes-shown-switch", disabled: !can, "aria-describedby": can ? null : "shapes-shown-why", onclick: () => turn(!state.shown) },
        state.shown ? "Show only classes with shapes" : "Show them"),
      can ? null : el("span", { class: "muted", id: "shapes-shown-why" }, " This dataset can't keep settings of its own (read-only, or in memory without --location)."));
  }

  // ---------- Browse: the tree of areas and shapes (#1225) ----------
  /** The area a node shape is in: its group, else its file in the own set, the own set, the pack, or the data. */
  function areaOf(s) {
    if (s.group) {
      const g = (state.outline.groups || []).find((x) => x.iri === s.group);
      return { key: "g:" + s.group, label: g ? groupLabel(g) : short(s.group), rank: 0 };
    }
    // A file of the own set is an area when it holds several shapes; one shape a file (as
    // customising writes them) would make an area of each shape.
    if (s.layer === "own" && s.file && state.outline.shapes.filter((x) => x.file === s.file && x.layer === "own").length > 1)
      return { key: "f:" + s.file, label: s.file.replace(/\.ttl$/, ""), rank: 1 };
    if (s.layer === "own") return { key: "own", label: "The own set", rank: 1 };
    if (s.layer === "data") return { key: "data", label: "From the data", rank: 2 };
    if (s.layer === "pack") return { key: "pack", label: "From the pack", rank: 3 };
    return { key: "generated", label: "Generated from the data", rank: 4 };
  }
  /** The shapes shown, by area: the profile and the search applied. */
  function areas() {
    const q = state.search.trim().toLowerCase();
    const match = (s) => !q || [title(s), s.iri, ...(s.classes || []), ...s.properties.map((p) => p.name || short(p.path))]
      .some((t) => (t || "").toLowerCase().includes(q));
    const byKey = new Map();
    for (const sh of state.outline.shapes.filter((x) => inProfile(x) && match(x))) {
      const a = areaOf(sh);
      if (!byKey.has(a.key)) byKey.set(a.key, { ...a, shapes: [] });
      byKey.get(a.key).shapes.push(sh);
    }
    return [...byKey.values()].sort((a, b) => a.rank - b.rank || a.label.localeCompare(b.label));
  }
  /** Whether a shape is switched off (#2089), with the unsaved changes. */
  const off = (s) => value(s, "deactivated", null, s.iri) === true;
  const treeId = (kind, key) => "shapes-t-" + kind + "-" + slug(key);
  /**
   * The tree (role tree): areas, their node shapes, and a shape's property shapes once it is
   * open. Arrow keys move, Right and Left open and close, Enter or a click opens the shape; the
   * tab shown stays, so shapes are looked at one after another.
   */
  function tree() {
    const list = areas();
    const searching = !!state.search.trim();
    const sel = current();
    if (sel && !searching) state.open.add(areaOf(sel).key);
    const pickShape = (sh, path) => {
      state.selected = sh.iri;
      state.formFor = path ?? null;
      if (path) state.tab = "properties";
      state.focus = treeId(path ? "p" : "s", path ? sh.iri + " " + path : sh.iri);
      draw();
    };
    const item = (attrs, label, ...rest) => el("li", { role: "treeitem", tabindex: "-1", ...attrs }, label, ...rest);
    const rows = list.map((a) => {
      const open = searching || state.open.has(a.key);
      return item({ id: treeId("a", a.key), class: "shapes-area", "aria-expanded": String(open), "data-area": a.key },
        el("span", { class: "shapes-area-label" }, el("span", { class: "shapes-twisty", "aria-hidden": "true" }, open ? "▾" : "▸"), a.label,
          el("span", { class: "muted small" }, " " + a.shapes.length)),
        open ? el("ul", { role: "group" }, a.shapes.map((sh) => {
          const active = sel && sh.iri === sel.iri;
          const shOpen = state.open.has(sh.iri);
          return item({ id: treeId("s", sh.iri), class: "shapes-item" + (active ? " active" : "") + (off(sh) ? " shapes-off" : ""), "aria-selected": String(!!active),
            "aria-expanded": sh.properties.length ? String(shOpen) : null, "data-shape": sh.iri },
          el("span", { class: "shapes-item-row" },
            el("span", { class: "shapes-twisty", "aria-hidden": "true" }, sh.properties.length ? (shOpen ? "▾" : "▸") : ""),
            el("span", { class: "shapes-item-title", title: sh.iri }, title(sh), targets(sh) ? el("span", { class: "muted small" }, " · " + targets(sh)) : null),
            el("span", { class: "shapes-badges" },
              sh.layer !== "generated" && a.rank < 2 ? el("span", { class: "shapes-layer " + sh.layer, title: layerText(sh) }, sh.layer) : null,
              sh.overrides ? el("span", { class: "shapes-layer overrides", title: sh.refines ? "Changes the shape of a lower layer; the rest still comes from it" : "Replaces the shape of a lower layer" }, sh.refines ? "refines" : "overrides") : null,
              off(sh) ? el("span", { class: "shapes-layer", title: "Not checked and not read: sh:deactivated is true" }, "deactivated")
                : sh.instances != null ? el("span", { class: "muted small", title: ui.fmtNum(sh.instances) + " instances" }, ui.fmtNum(sh.instances)) : null)),
          shOpen ? el("ul", { role: "group" }, sh.properties.map((p) => item({ id: treeId("p", sh.iri + " " + p.path), class: "shapes-prop" + (active && state.formFor === p.path ? " active" : ""),
            "aria-selected": String(!!(active && state.formFor === p.path)), "data-shape": sh.iri, "data-path": p.path, title: p.path },
          el("span", { class: "shapes-item-row" }, p.name || short(p.path))))) : null);
        })) : null);
    });
    const ul = el("ul", { role: "tree", class: "shapes-tree", "aria-label": "Shapes by area" }, rows);
    // One stop in the tab order: the shape shown, else the first item.
    const stop = ul.querySelector('[aria-selected="true"]') || ul.querySelector("[role=treeitem]");
    if (stop) stop.tabIndex = 0;
    const visible = () => [...ul.querySelectorAll("[role=treeitem]")].filter((n) => !n.closest('[aria-expanded="false"] > ul'));
    const toggle = (n, open) => {
      const k = n.dataset.area || (n.dataset.path ? null : n.dataset.shape);
      if (!k || n.getAttribute("aria-expanded") == null) return false;
      if (open === (n.getAttribute("aria-expanded") === "true")) return false;
      if (open) state.open.add(k); else state.open.delete(k);
      state.focus = n.id;
      draw();
      return true;
    };
    const activate = (n) => {
      if (n.dataset.area) { toggle(n, n.getAttribute("aria-expanded") !== "true"); return; }
      const sh = state.outline.shapes.find((x) => x.iri === n.dataset.shape);
      if (sh) pickShape(sh, n.dataset.path || null);
    };
    ul.addEventListener("click", (e) => {
      const n = e.target.closest("[role=treeitem]");
      if (!n) return;
      e.stopPropagation();
      if (e.target.closest(".shapes-twisty") && !n.dataset.area) { toggle(n, n.getAttribute("aria-expanded") !== "true"); return; }
      activate(n);
    });
    ul.addEventListener("keydown", (e) => {
      const n = e.target.closest("[role=treeitem]");
      if (!n) return;
      const all = visible();
      const i = all.indexOf(n);
      const go = (m) => { if (!m) return; for (const x of all) x.tabIndex = -1; m.tabIndex = 0; m.focus(); };
      const parent = n.parentElement.closest("[role=treeitem]");
      switch (e.key) {
        case "ArrowDown": go(all[i + 1]); break;
        case "ArrowUp": go(all[i - 1]); break;
        case "Home": go(all[0]); break;
        case "End": go(all[all.length - 1]); break;
        case "ArrowRight":
          if (n.getAttribute("aria-expanded") === "false") toggle(n, true);
          else if (n.getAttribute("aria-expanded") === "true") go(n.querySelector("[role=treeitem]"));
          break;
        case "ArrowLeft":
          if (n.getAttribute("aria-expanded") === "true" && !searching) toggle(n, false);
          else go(parent);
          break;
        case "Enter": case " ": activate(n); break;
        default: return;
      }
      e.preventDefault();
    });
    const search = el("input", { type: "search", placeholder: "Find a shape, class or property", "aria-label": "Find a shape, class or property", value: state.search, id: "shapes-find",
      oninput: (e) => { state.search = e.target.value; const pos = e.target.selectionStart; draw(); const box = page().querySelector("#shapes-find"); box.focus(); box.setSelectionRange(pos, pos); } });
    const profilePicker = profiles().length ? el("select", { "aria-label": "Profile", onchange: (e) => { state.profile = e.target.value; draw(); } },
      el("option", { value: "", selected: !state.profile }, "All profiles"),
      profiles().map((p) => el("option", { value: p.iri, selected: p.iri === state.profile, title: p.iri }, profileName(p.iri)))) : null;
    const shown = list.reduce((n, a) => n + a.shapes.length, 0);
    // On a phone the tree is a picker.
    const picker = el("select", { class: "shapes-picker", "aria-label": "Shape", onchange: (e) => { const sh = state.outline.shapes.find((x) => x.iri === e.target.value); if (sh) pickShape(sh); } },
      list.map((a) => el("optgroup", { label: a.label }, a.shapes.map((sh) => el("option", { value: sh.iri, selected: sel && sh.iri === sel.iri }, title(sh) + (targets(sh) ? " · " + targets(sh) : "") + (off(sh) ? " (deactivated)" : ""))))));
    return el("aside", { class: "shapes-side" }, search, profilePicker,
      el("p", { class: "muted small", role: "status" }, `${shown} of ${state.outline.shapes.length} node shapes`),
      state.unaddressed ? el("p", { class: "muted small", id: "shapes-unaddressed" }, state.unaddressed === 1 ? "1 shape without an IRI is not listed. It is checked, but can't be opened here." : `${state.unaddressed} shapes without an IRI are not listed. They are checked, but can't be opened here.`) : null,
      picker,
      list.length ? ul : el("p", { class: "muted small" }, state.outline.shapes.length ? "No shape matches." : "No node shapes yet."));
  }

  function layerText(s) {
    return s.layer === "own" ? "In the dataset's own set" + (s.file ? ", file " + s.file : "")
      : s.layer === "data" ? "In the data, " + homes(s)
      : s.layer === "pack" ? "From the installed shape pack" : "Generated from the data";
  }
  /** Where the data holds a shape (#1482): its graphs, `null` being the default graph. */
  function homes(s) {
    const graphs = (s.graphs || []).map((g) => g === null ? "the default graph" : "graph " + g);
    return graphs.length ? graphs.join(", ") : "its graphs";
  }

  // ---------- the table of settings ----------
  const key = (shape, path, setting, lang) => JSON.stringify([shape, path || null, setting, lang || ""]);
  /** The settings given per language: the language chosen above the table. */
  const BY_LANGUAGE = new Set(["name", "description"]);
  function value(row, setting, path, shape = state.selected) {
    const k = key(shape, path, setting, BY_LANGUAGE.has(setting) ? lang() : "");
    if (state.changes.has(k)) return state.changes.get(k).value;
    if (BY_LANGUAGE.has(setting)) {
      const by = row[setting + "ByLanguage"];
      return by ? (by[lang()] ?? (lang() === "" ? row[setting] : "")) : (lang() === "" ? row[setting] : "");
    }
    return row[setting];
  }
  const lang = () => state.lang ?? "";
  function set(path, setting, v, shape = state.selected) {
    remember();
    const l = BY_LANGUAGE.has(setting) ? lang() : "";
    state.changes.set(key(shape, path, setting, l), { shape, path: path || null, setting, value: v, lang: l || null });
    changed();
  }
  /** The buttons that act on the changes, once there is one. */
  function changed() {
    const save = page().querySelector("#shapes-save");
    if (save) { save.disabled = !savable(); save.textContent = saveText(); }
    const preview = page().querySelector("#shapes-preview");
    if (preview) preview.disabled = false;
    for (const b of page().querySelectorAll("#shapes-propose, #shapes-review, #shapes-discard")) b.disabled = false;
    const count = page().querySelector("#shapes-changes-count");
    if (count) { count.hidden = !pending(); count.textContent = String(pending()); }
    page().querySelector(".shapes-actions")?.setAttribute("data-pending", "");
    persist();
    showingBar();
    relens();
    if (state.mode === "diagram" && Dgm) redrawDiagram();
    const back = page().querySelector("#shapes-undo");
    if (back) back.disabled = !state.undo.length;
    const again = page().querySelector("#shapes-redo");
    if (again) again.disabled = !state.redo.length;
  }
  function input(row, path, setting, kind, shape = state.selected) {
    const editable = canEdit(shape, path);
    const v = value(row, setting, path, shape);
    const common = { disabled: !editable, "aria-label": `${setting} of ${path ? short(path) : "the node shape"}` };
    if (kind === "flag") {
      return el("input", { ...common, type: "checkbox", checked: v === true, onchange: (e) => set(path, setting, e.target.checked, shape) });
    }
    if (kind === "readers" || kind === "profiles") {
      const chosen = new Set(Array.isArray(v) ? v : []);
      const options = kind === "readers" ? READERS : profiles().map((p) => p.iri);
      const label = kind === "readers" ? (r) => r : profileName;
      const none = kind === "readers" ? "none" : "none (in all)";
      const text = (list) => (list.length ? list.map(label).join(", ") : el("span", { class: "muted" }, none));
      const summary = el("summary", {}, text(options.filter((x) => chosen.has(x))));
      return el("details", { class: "shapes-readers" }, summary,
        options.map((r) => el("label", { class: "small", title: kind === "profiles" ? r : null },
          el("input", { type: "checkbox", disabled: !editable, checked: chosen.has(r), onchange: (e) => {
            if (e.target.checked) chosen.add(r); else chosen.delete(r);
            const list = options.filter((x) => chosen.has(x));
            summary.replaceChildren(text(list));
            set(path, setting, list, shape);
          } }), " ", label(r))),
        kind === "profiles" && editable ? newProfileForm() : null);
    }
    return el("input", { ...common, type: kind === "number" ? "number" : "text", step: kind === "number" ? "any" : null, size: kind === "number" ? 4 : 14,
      value: v == null ? "" : v, onchange: (e) => set(path, setting, kind === "number" && e.target.value !== "" ? Number(e.target.value) : e.target.value, shape) });
  }

  // ---------- the diagram: the shape, the shapes it links to, and those linking to it ----------
  const SVG = "http://www.w3.org/2000/svg";
  function svg(tag, attrs, ...children) {
    const n = document.createElementNS(SVG, tag);
    for (const [k, v] of Object.entries(attrs || {})) if (v != null) n.setAttribute(k, v);
    for (const c of children.flat()) if (c != null) n.append(c);
    return n;
  }
  const clip = (t, n) => (t.length > n ? t.slice(0, n - 1) + "…" : t);
  /** The shapes whose class is `cls`. */
  const shapesOf = (cls) => state.outline.shapes.filter((n) => (n.classes || []).includes(cls));
  function diagram(s) {
    const W = 220, ROW = 18, HEAD = 26, GAP = 70, MAX_ROWS = 12, MAX_SIDE = 12;
    // The properties that link to another shape first, so that their rows have arrows.
    const ordered = [...s.properties.filter((p) => p.class), ...s.properties.filter((p) => !p.class)];
    const props = ordered.slice(0, MAX_ROWS);
    const hidden = ordered.length - props.length;
    // Out: per shape of an sh:class of a property (all of them, also past the rows shown), the
    // properties that link to it. In: the other shapes whose properties' sh:class is one of
    // this shape's classes. A link to itself is said in the caption.
    const out = [];
    let self = [];
    ordered.forEach((p, i) => {
      if (!p.class) return;
      for (const t of shapesOf(p.class)) {
        if (t.iri === s.iri) { self.push(short(p.path)); continue; }
        const o = out.find((x) => x.shape.iri === t.iri);
        if (o) o.labels.push(short(p.path)); else out.push({ shape: t, row: Math.min(i, MAX_ROWS), labels: [short(p.path)] });
      }
    });
    self = [...new Set(self)];
    const into = [];
    for (const n of state.outline.shapes) {
      if (n.iri === s.iri) continue;
      for (const p of n.properties) {
        if (!p.class || !(s.classes || []).includes(p.class)) continue;
        const o = into.find((x) => x.shape.iri === n.iri);
        if (o) o.labels.push(short(p.path)); else into.push({ shape: n, labels: [short(p.path)] });
      }
    }
    const centerH = HEAD + Math.max(props.length, 1) * ROW + (hidden ? ROW : 0) + 6;
    const sideH = (k) => Math.min(k, MAX_SIDE + 1) * (HEAD + 12) - 12;
    const height = Math.max(centerH, sideH(into.length), sideH(out.length), 60) + 20;
    const width = W * 3 + GAP * 2 + 20;
    const cx = 10 + W + GAP, cy = 10 + (height - 20 - centerH) / 2;
    const box = (x, y, n, h, main) => svg("g", { class: "sd-box" + (main ? " main" : ""), transform: `translate(${x},${y})`,
      tabindex: main ? null : 0, role: main ? null : "button", "aria-label": main ? null : "Show " + title(n) },
      svg("rect", { width: W, height: h, rx: 6 }),
      svg("text", { x: 10, y: 17, class: "sd-title" }, clip(title(n), 28)),
      main ? null : svg("text", { x: W - 10, y: 17, "text-anchor": "end", class: "sd-muted" }, n.instances != null ? ui.fmtNum(n.instances) : ""));
    const go = (g, n) => {
      const pick = () => { state.selected = n.iri; state.formFor = null; draw(); };
      g.addEventListener("click", pick);
      g.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); pick(); } });
      return g;
    };
    const parts = [];
    // The shape, with its properties.
    const main = box(cx, cy, s, centerH, true);
    main.append(svg("line", { x1: 0, x2: W, y1: HEAD, y2: HEAD, class: "sd-rule" }));
    props.forEach((p, i) => main.append(svg("text", { x: 10, y: HEAD + 13 + i * ROW, class: p.class ? "sd-link" : null },
      svg("title", {}, p.path), clip(short(p.path), 22),
      svg("tspan", { class: "sd-muted", x: W - 10, "text-anchor": "end" }, p.class ? short(p.class) : p.datatype ? short(p.datatype) : ""))));
    if (hidden) main.append(svg("text", { x: 10, y: HEAD + 13 + props.length * ROW, class: "sd-muted" }, `and ${hidden} more`));
    const column = (list, x, edge) => {
      const shown = list.slice(0, MAX_SIDE);
      const top = 10 + (height - 20 - sideH(list.length)) / 2;
      shown.forEach((o, i) => {
        const y = top + i * (HEAD + 12);
        parts.push(edge(o, y));
        parts.push(go(box(x, y, o.shape, HEAD, false), o.shape));
      });
      if (list.length > MAX_SIDE) {
        parts.push(svg("text", { x: x + 10, y: top + MAX_SIDE * (HEAD + 12) + 17, class: "sd-muted" }, `and ${list.length - MAX_SIDE} more shapes`));
      }
    };
    const label = (o) => clip(o.labels.join(", "), 18);
    const arrow = (x1, y1, x2, y2, text, full) => svg("g", { class: "sd-edge" },
      svg("title", {}, full),
      svg("path", { d: `M${x1},${y1} C${(x1 + x2) / 2},${y1} ${(x1 + x2) / 2},${y2} ${x2},${y2}`, "marker-end": "url(#sd-arrow)" }),
      // At the arrow's start, where arrows to one box are still apart.
      svg("text", { x: x1 + 6, y: y1 - 4, class: "sd-muted" }, text));
    column(into, 10, (o, y) => arrow(10 + W, y + HEAD / 2, cx, cy + HEAD / 2, label(o), o.labels.join(", ")));
    column(out, cx + W + GAP, (o, y) => arrow(cx + W, cy + HEAD + 9 + o.row * ROW, cx + W + GAP, y + HEAD / 2, label(o), o.labels.join(", ")));
    const drawing = svg("svg", { class: "shapes-diagram", viewBox: `0 0 ${width} ${height}`, role: "img",
      "aria-label": `${title(s)}: links to ${out.length} shape(s)${self.length ? " and to itself" : ""}, linked from ${into.length}` },
      svg("defs", {}, svg("marker", { id: "sd-arrow", viewBox: "0 0 10 10", refX: 9, refY: 5, markerWidth: 7, markerHeight: 7, orient: "auto-start-reverse" },
        svg("path", { d: "M0,0 L10,5 L0,10 z", class: "sd-head" }))),
      parts, main);
    const itself = self.length ? ` It also links to itself (${self.join(", ")}).` : "";
    return el("figure", { class: "shapes-diagram-wrap" }, drawing,
      el("figcaption", { class: "muted small" }, into.length || out.length
        ? "Left: shapes whose properties link to this one. Right: the shapes its properties link to (sh:class). Pick one to show it." + itself
        : self.length ? "No property links this shape to another." + itself : "No property links this shape to another (sh:class)."));
  }

  // ---------- forms from the editor shapes (GET …/shapes/form) ----------
  /** The key of a setting's error, as `state.error` holds it. */
  const sKey = (path, setting) => "s:" + (path || "") + ":" + setting;
  /** The fields of `spec`'s settings of `row` (the node shape when `path` is null); ids start with `prefix`. */
  function fieldsOf(row, path, spec, prefix = "shapes-f-") {
    const editable = canEdit(state.selected, path);
    const Forms = window.TripleTrailForms;
    // The settings that only this page knows how to pick; the rest come from the shared editors.
    const custom = (f) => {
      if (f.class === "http://w3id.org/tripletrail/shapes#Profile") return input(row, path, f.setting, "profiles");
      if (f.class === "http://www.w3.org/ns/shacl#PropertyGroup") return groupPicker(row);
      if (f.in && f.multiple) return input(row, path, f.setting, "readers");
      if (!path && f.setting === "labelPath" && !state.changes.has(key(state.selected, null, "labelPath", "")) && inTurtle(row, null, "labelPath")) return settingInTurtle("A path, set");
      if (!path && f.setting === "labelPath") return pathPicker(row, f, prefix + "n-labelPath", value(row, "labelPath", null), (v) => set(null, "labelPath", v));
      if (!path && f.setting === "validity") return validityPicker(row, f);
      if (path && f.setting === "colorClasses" && inTurtle(row, path, "colorClasses")) return settingInTurtle("Classes set");
      if (path && f.setting === "colorClasses") return classesEditor(row, path, f);
      return null;
    };
    return spec.map((f) => {
      const id = prefix + (path ? "p-" : "n-") + f.setting;
      const lang = BY_LANGUAGE.has(f.setting) && state.lang ? el("span", { class: "muted small" }, " (" + state.lang + ")") : null;
      const field = Forms.field(f, { el, id, value: value(row, f.setting, path), editable, custom,
        name: `${f.setting} of ${path ? short(path) : "the node shape"}`,
        set: (v) => {
          // A new value takes the refusal of the old one away.
          if (state.error && state.error.key === sKey(path, f.setting)) {
            state.error = null;
            document.getElementById(id + "-error")?.remove();
            const control = document.getElementById(id);
            control?.removeAttribute("aria-invalid");
            control?.removeAttribute("aria-describedby");
          }
          set(path, f.setting, v);
        } }, lang);
      // The server's 400 for this setting, next to it.
      if (state.error && state.error.key === sKey(path, f.setting)) {
        const control = field.querySelector("#" + CSS.escape(id));
        if (control) {
          control.setAttribute("aria-invalid", "true");
          control.setAttribute("aria-describedby", id + "-error");
        }
        field.append(el("span", { class: "error small shapes-field-error", id: id + "-error", role: "alert" }, state.error.message));
      }
      return field;
    });
  }
  /** The form of the node shape (`path` null) or of its property shape of `path`. */
  function form(row, path) {
    const spec = state.form && state.form[path ? "property" : "node"];
    if (!spec) return el("p", { class: "muted small" }, "Loading the form…");
    const fields = fieldsOf(row, path, spec);
    return el("div", {},
      el("fieldset", { class: "shapes-form" },
        el("legend", {}, path ? "Settings of " + short(path) : "Settings of " + title(row)),
        fields,
        el("p", { class: "muted small" }, "Anything else is edited in the Turtle of an own file.")),
      constraintBlock(row, path));
  }

  // ---------- path pickers (#1168): a setting that names one of the shape's properties ----------
  /** A list of the shape's property paths (IRIs), with "none"; `set` gets the IRI or null. */
  function pathPicker(row, f, id, current, onSet, label) {
    const editable = canEdit();
    const paths = (row.properties || []).map((p) => p.path).filter((p) => typeof p === "string" && /^[a-z][a-z0-9+.-]*:/i.test(p));
    const options = [...new Set(current && !paths.includes(current) ? [...paths, current] : paths)];
    return el("select", { id, disabled: !editable, "aria-label": label || null, onchange: (e) => onSet(e.target.value || null) },
      el("option", { value: "", selected: !current }, "none"),
      options.map((p) => el("option", { value: p, selected: p === current, title: p },
        (row.properties.find((q) => q.path === p) || {}).name || short(p))));
  }
  /** Whether a setting (or a validity side, "validity.start") is set in a way only the Turtle
   * shows, a sequence or inverse path (#1168): the page shows it read-only. */
  function inTurtle(row, path, name) {
    const r = path ? (row.properties || []).find((p) => p.path === path) || {} : row;
    return (r.settingsInTurtle || []).includes(name);
  }
  const settingInTurtle = (what) => el("span", { class: "muted small" }, what + " in the Turtle of the shape's file.");
  /** tts:validity as a start and an end path; a validity on one path is shown read-only. A
   * change sends only the side that changed: the server keeps the other as it is. */
  function validityPicker(row, f) {
    const k0 = key(state.selected, null, "validity", "");
    const pending = state.changes.has(k0) ? state.changes.get(k0).value : undefined;
    const saved = row.validity || {};
    if (pending === undefined && (saved.path || inTurtle(row, null, "validity"))) {
      return el("span", { class: "muted small" }, saved.path
        ? ["Read from ", el("code", { title: saved.path }, short(saved.path)), " (a period or date). "]
        : "Read from a path set in the Turtle of the shape's file. ",
        el("button", { type: "button", class: "btn small", onclick: () => set(null, "validity", null) }, "Remove"));
    }
    // What is shown: the saved sides, then the unsaved change over them.
    const v = pending === null ? { start: null, end: null }
      : { start: saved.path ? null : saved.start ?? null, end: saved.path ? null : saved.end ?? null, ...(pending || {}) };
    const side = (k, label) => {
      if (pending === undefined && inTurtle(row, null, "validity." + k)) return el("label", { class: "small" }, label, " ", settingInTurtle("A path, set"));
      return el("label", { class: "small" }, label, " ",
        pathPicker(row, f, "shapes-f-n-validity-" + k, v[k] || null, (p) => {
          // The change as it is now, which a change of the other side since the draw may have set.
          const now = state.changes.has(k0) ? state.changes.get(k0).value : undefined;
          // After a removal, or over a validity on one path, both sides are sent.
          const whole = now === null || (now === undefined && (saved.path || inTurtle(row, null, "validity")));
          const next = whole ? { start: null, end: null, [k]: p } : { ...(now || {}), [k]: p };
          set(null, "validity", whole && !next.start && !next.end ? null : next);
        }, label + " of the node shape's validity"));
    };
    return el("span", { class: "shapes-validity", id: "shapes-f-n-validity", role: "group", "aria-label": f.label }, side("start", "From"), " ", side("end", "Until"));
  }

  /** tts:colorClasses (#1168): a row per class, low to high, the last for every higher value. */
  function classesEditor(row, path, f) {
    const editable = canEdit(state.selected, path);
    const id = "shapes-f-p-colorClasses";
    let list = (value(row, "colorClasses", path) || []).map((k) => ({ upTo: k.upTo ?? null, label: k.label ?? "" }));
    const body = el("tbody");
    const send = () => set(path, "colorClasses", list.length ? list.map((k, i) => ({
      upTo: i === list.length - 1 ? null : k.upTo, label: k.label || null })) : null);
    const redraw = () => {
      fill(body, list.map((k, i) => {
        const last = i === list.length - 1;
        return el("tr", {},
          el("td", {}, last
            ? el("span", { class: "muted small" }, list.length > 1 ? "and above" : "every value")
            : el("input", { type: "number", step: "any", value: k.upTo ?? "", disabled: !editable, "aria-label": `Up to, class ${i + 1}`,
                onchange: (e) => { k.upTo = e.target.value === "" ? null : Number(e.target.value); send(); } })),
          el("td", {}, el("input", { type: "text", value: k.label, disabled: !editable, "aria-label": `Label, class ${i + 1}`,
            onchange: (e) => { k.label = e.target.value; send(); } })),
          el("td", {}, el("button", { type: "button", class: "btn small", disabled: !editable, "aria-label": `Remove class ${i + 1}`,
            onclick: () => { list.splice(i, 1); send(); redraw(); } }, "Remove")));
      }));
    };
    redraw();
    const add = el("button", { type: "button", class: "btn small", disabled: !editable || list.length >= 8, onclick: () => {
      // A new class goes before the last, which keeps every higher value.
      const before = list.length > 1 ? list[list.length - 2].upTo : null;
      if (!list.length) list.push({ upTo: null, label: "" });
      list.splice(list.length - 1, 0, { upTo: before == null ? null : before + 1, label: "" });
      send();
      redraw();
      add.disabled = list.length >= 8;
    } }, "+ Class");
    return el("div", { id, class: "shapes-classes", role: "group", "aria-label": f.label },
      el("table", { class: "grid small" }, el("thead", {}, el("tr", {}, ["Up to", "Label", ""].map((h) => el("th", { scope: "col" }, h)))), body),
      add);
  }

  // ---------- the constraints (#1137): what validation checks ----------
  // The fields come from the editor shapes (GET …/shapes/form: propertyConstraints and
  // nodeConstraints), each with its `form` (count, iri, terms…), which says how its value is
  // edited and sent to POST …/shapes/edit as {shape, path, constraint, value}.
  const cKey = (path, f) => key(state.selected, path, "c:" + f.constraint, f.form === "text" ? lang() : "");
  const slug = (t) => (t || "").replace(/[^A-Za-z0-9]+/g, "_");
  const fieldId = (path, name) => "shapes-c-" + (path ? "p-" + slug(path) : "n") + "-" + name;
  const menuId = (path) => "shapes-c-" + (path ? "p-" + slug(path) : "n") + "-add";
  /** The constraint's value: the unsaved one, else the shape's (a message in the language shown). */
  function cValue(row, path, f) {
    const k = cKey(path, f);
    return state.changes.has(k) ? state.changes.get(k).value : cSaved(row, f);
  }
  /** The constraint's value as saved. */
  function cSaved(row, f) {
    const c = row.constraints || {};
    if (f.form === "text") {
      const by = c[f.constraint + "ByLanguage"];
      return by ? (by[lang()] ?? null) : (lang() === "" ? c[f.constraint] ?? null : null);
    }
    return c[f.constraint] ?? null;
  }
  const given = (v) => v != null && v !== false && v !== "" && !(Array.isArray(v) && !v.length);
  /** Whether the block shows the constraint: set, or just added from the menu. */
  const shown = (row, path, f) => given(cValue(row, path, f)) || state.added.has(cKey(path, f));
  function setConstraint(path, f, v, id) {
    remember();
    const l = f.form === "text" ? lang() : "";
    state.changes.set(cKey(path, f), { shape: state.selected, path: path || null, constraint: f.constraint, value: v, lang: l || null });
    if (state.error && state.error.key === cKey(path, f)) {
      // The server's word on it is about the value before: gone with it.
      state.error = null;
      const out = document.getElementById(id + "-error");
      if (out) out.remove();
      document.getElementById(id)?.removeAttribute("aria-invalid");
    }
    state.lastField = id;
    changed();
  }
  /** The range bounds: checked by the server (a dry edit) before they go in the draft (#1304). */
  const RANGE = ["minInclusive", "minExclusive", "maxInclusive", "maxExclusive"];
  /**
   * A range bound typed in its box: into the draft when the server takes it, else its 400 shown
   * by the box, the text kept there and the draft unchanged (#1304).
   */
  async function checkBound(path, f, value, id, typed) {
    const k = cKey(path, f);
    if (value != null) {
      const before = state.changes.get(k);
      state.changes.set(k, { shape: state.selected, path: path || null, constraint: f.constraint, value, lang: null });
      const body = editBody();
      if (before) state.changes.set(k, before); else state.changes.delete(k);
      try {
        await ui.api("POST", base(state.ds) + "/edit", { params: { dry: "true" }, body, type: "application/json" });
      } catch (e) {
        if (e.status === 400 && (e.message || "").startsWith("edit: " + f.constraint + " ")) {
          state.error = { key: k, message: e.message.replace(/^edit: /, ""), typed };
          state.focus = id;
          draw();
          return;
        }
      }
    }
    setConstraint(path, f, value, id);
  }
  /** A value term as typed: <iri>, a number, true or false, text@lang, else text (#1136). */
  const termText = (t) => t == null ? "" : typeof t !== "object" ? String(t)
    : t.iri ? "<" + t.iri + ">" : t.lang ? t.value + "@" + t.lang : t.value;
  function termOf(text, datatype) {
    text = text.trim();
    const iri = /^<(.+)>$/.exec(text);
    if (iri) return { iri: iri[1] };
    // Of the property's datatype, when it has one: a date stays a date.
    if (datatype && !/#(string|langString)$/.test(datatype)) return { value: text, datatype };
    if (/^-?\d+(\.\d+)?$/.test(text)) return Number(text);
    if (text === "true" || text === "false") return text === "true";
    const tagged = /^(.*)@([A-Za-z]{1,8}(-[A-Za-z0-9]{1,8})*)$/.exec(text);
    if (tagged) return { value: tagged[1], lang: tagged[2] };
    return text;
  }
  const lines = (text) => text.split(/\n/).map((x) => x.trim()).filter(Boolean);
  const words = (text) => text.split(/[\s,]+/).map((x) => x.trim()).filter(Boolean);

  /** The control of one constraint, by its form. */
  function constraintControl(row, path, f, id, editable) {
    const v = cValue(row, path, f);
    const put = (value) => (e) => setConstraint(path, f, value(e.target), id);
    const common = { id, disabled: !editable, "aria-describedby": id + "-help" + (state.error && state.error.key === cKey(path, f) ? " " + id + "-error" : ""),
      "aria-invalid": state.error && state.error.key === cKey(path, f) ? "true" : null };
    const local = (x) => (x || "").replace(/^.*#/, "");
    switch (f.form) {
      case "count":
        return el("input", { ...common, type: "number", min: 0, step: 1, value: v ?? "",
          onchange: put((t) => (t.value === "" ? null : Number(t.value))) });
      case "flag":
        return el("input", { ...common, type: "checkbox", checked: v === true, onchange: put((t) => t.checked) });
      case "nodeKind":
      case "severity":
        return el("select", { ...common, onchange: put((t) => t.value || null) },
          el("option", { value: "", selected: !v }, "choose…"),
          (f.in || []).map((o) => el("option", { value: local(o.value), selected: local(o.value) === v, title: o.value }, o.label)));
      case "iri": {
        if (f.in) {
          // A pick list (the datatypes): a line on each, and any other IRI typed.
          const known = f.in.some((o) => o.value === v);
          const other = el("input", { type: "text", size: 40, id: id + "-other", hidden: known || !v ? true : null, disabled: !editable,
            "aria-label": f.label + ": another IRI", value: known ? "" : v ?? "", placeholder: "IRI of the datatype",
            onchange: (e) => setConstraint(path, f, e.target.value.trim() || null, id) });
          return el("span", { class: "shapes-pick" },
            el("select", { ...common, onchange: (e) => {
              other.hidden = e.target.value !== "+";
              if (e.target.value === "+") other.focus(); else setConstraint(path, f, e.target.value || null, id);
            } },
            el("option", { value: "", selected: !v }, "choose…"),
            f.in.map((o) => el("option", { value: o.value, selected: o.value === v, title: o.value },
              o.description ? o.label + ": " + o.description : o.label)),
            el("option", { value: "+", selected: !!v && !known }, "Another datatype…")),
            other);
        }
        const list = f.class === "http://www.w3.org/ns/shacl#NodeShape" ? "shapes-c-nodeshapes" : null;
        return el("input", { ...common, type: "text", size: 40, list, value: v ?? "", placeholder: "IRI",
          onchange: put((t) => t.value.trim() || null) });
      }
      case "term": {
        const typed = state.error && state.error.key === cKey(path, f) && state.error.typed != null ? state.error.typed : null;
        const read = (t) => (t.value.trim() === "" ? null : termOf(t.value, row.constraints && row.constraints.datatype));
        return el("input", { ...common, type: "text", size: 24, value: typed ?? termText(v),
          onchange: RANGE.includes(f.constraint) ? (e) => checkBound(path, f, read(e.target), id, e.target.value) : put(read) });
      }
      case "terms":
        return el("textarea", { ...common, rows: 3, cols: 40, placeholder: "One value per line",
          onchange: put((t) => lines(t.value).map((x) => termOf(x, row.constraints && row.constraints.datatype))) },
        Array.isArray(v) ? v.map(termText).join("\n") : "");
      case "iris":
        return el("textarea", { ...common, rows: 2, cols: 40, placeholder: "One IRI per line",
          onchange: put((t) => words(t.value)) }, Array.isArray(v) ? v.join("\n") : "");
      case "langs":
        return el("input", { ...common, type: "text", size: 24, placeholder: "en nl fr", value: Array.isArray(v) ? v.join(" ") : "",
          onchange: put((t) => words(t.value)) });
      case "text":
        return el("textarea", { ...common, rows: 2, cols: 40, onchange: put((t) => t.value.trim() || null) }, v ?? "");
      default: // pattern, flags
        return el("input", { ...common, type: "text", size: f.form === "flags" ? 6 : 30, value: v ?? "",
          pattern: f.form === "flags" ? "[smixq]*" : null, spellcheck: "false",
          onchange: (e) => {
            if (!e.target.checkValidity()) { e.target.reportValidity(); return; }
            setConstraint(path, f, e.target.value || null, id);
          } });
    }
  }

  /** One constraint: its label, control, help, the server's 400 if any, and Remove. */
  function constraintField(row, path, f, editable) {
    const id = fieldId(path, f.constraint);
    const error = state.error && state.error.key === cKey(path, f) ? state.error.message : null;
    const inLang = f.form === "text" && state.lang ? el("span", { class: "muted small" }, " (" + state.lang + ")") : null;
    const remove = () => {
      remember();
      const k = cKey(path, f);
      if (!given(cSaved(row, f))) {
        // Added and never saved: dropped.
        state.added.delete(k);
        state.changes.delete(k);
      } else {
        state.added.delete(k);
        setConstraint(path, f, null, id);
      }
      if (state.error && state.error.key === k) state.error = null;
      state.focus = menuId(path);
      draw();
    };
    // Found in the data by the generator (#1186): it follows the data, and is left out of a save unless
    // it is changed here.
    const profiled = (row.profiled || []).includes(f.constraint) && !state.changes.has(cKey(path, f));
    return el("div", { class: "shapes-field shapes-constraint", "data-constraint": f.constraint, "data-profiled": profiled ? "" : null },
      el("label", { for: id }, f.label, inLang),
      profiled ? el("span", { class: "shapes-profiled small", id: id + "-profiled" },
        "Found in the data: it follows the data as it changes, and is no rule of yours. A save leaves it out of the own shapes unless you change it here.") : null,
      el("span", { class: "shapes-constraint-value" }, constraintControl(row, path, f, id, editable),
        // Found in the data, it is in no file to remove from: it follows the data (#1196).
        editable && !profiled ? el("button", { type: "button", class: "btn small", "aria-label": "Remove " + f.label, title: "Remove " + f.label, onclick: remove }, "Remove") : null),
      error ? el("span", { class: "error small shapes-field-error", id: id + "-error", role: "alert" }, error) : null,
      el("span", { class: "muted small", id: id + "-help" }, f.description || ""));
  }

  /** A constraint set in a way the page cannot show or edit: read-only, with where to change it. */
  function turtleOnly(f) {
    const s = current();
    const where = s.layer === "own" && s.file ? "the Turtle of " + s.file : "Turtle (an own file, or the " + s.layer + " shapes)";
    return el("div", { class: "shapes-field shapes-constraint", "data-constraint": f.constraint, "data-in-turtle": "true" },
      el("span", { class: "shapes-constraint-label" }, f.label),
      el("span", { class: "muted" }, "Set, with a value this page cannot show (such as a shape written inline): change it in " + where + "."),
      el("span", { class: "muted small" }, f.description || ""));
  }

  /** The Constraints block of a property shape (`path`) or of the node shape. */
  function constraintBlock(row, path) {
    const spec = state.form && state.form[path ? "propertyConstraints" : "nodeConstraints"];
    if (!spec) return null;
    const editable = canEdit(state.selected, path);
    // Set in a way the page cannot show (an inline shape, a list of them, several values):
    // shown as set, kept out of the menu, changed in the Turtle only.
    const fixed = new Set((row.constraints || {}).inTurtle || []);
    const on = spec.filter((f) => fixed.has(f.constraint) || shown(row, path, f));
    const menu = el("select", { id: menuId(path), disabled: !editable, onchange: (e) => {
      const f = spec.find((x) => x.constraint === e.target.value);
      if (!f) return;
      remember();
      state.added.add(cKey(path, f));
      if (f.form === "flag") setConstraint(path, f, true, fieldId(path, f.constraint));
      state.focus = fieldId(path, f.constraint);
      draw();
    } },
    el("option", { value: "" }, "+ Constraint"),
    spec.filter((f) => !on.includes(f)).map((f) => el("option", { value: f.constraint, title: f.description || null }, f.label)));
    const nodeShapes = el("datalist", { id: "shapes-c-nodeshapes" },
      state.outline.shapes.filter((n) => n.iri).map((n) => el("option", { value: n.iri }, title(n))));
    return el("fieldset", { class: "shapes-form shapes-constraints" },
      el("legend", {}, "Constraints of " + (path ? short(path) : title(row))),
      on.length ? on.map((f) => fixed.has(f.constraint) ? turtleOnly(f) : constraintField(row, path, f, editable))
        : el("p", { class: "muted small" }, path ? "No constraints: validation accepts any value here. Add one from the menu."
          : "No severity, message or closed set: results are violations with the default text. Add one from the menu."),
      editable ? el("p", {}, el("label", { for: menuId(path), class: "visually-hidden" }, "Add a constraint to " + (path ? short(path) : title(row))), menu) : null,
      nodeShapes);
  }

  /**
   * The server's 400 for a constraint (`edit: minCount is …`) shown next to its field, the form
   * opened and the field focused; true when it was one.
   */
  function showError(e) {
    // The field is on Browse, at the shape's Properties.
    const toField = () => { if (state.mode !== "browse") { state.mode = "browse"; state.tab = "properties"; } };
    // A setting of the set refused (#1168): shown next to its field in the set's panel.
    const sm = e && e.status === 400 && /^edit: (labelStrip|mostSpecificOnly|hidesGenerated|qualityReport)\b/.exec(e.message || "");
    if (sm && sm[1] in state.setChanges) {
      state.error = { key: "set:" + sm[1], message: e.message.replace(/^edit: /, "") };
      state.focus = sm[1] === "hidesGenerated" ? null : "shapes-set-" + sm[1];
      toField();
      draw();
      return true;
    }
    const m = e && e.status === 400 && /^edit: (\w+) /.exec(e.message || "");
    // The change of that constraint whose value the message quotes, else the first.
    const same = m ? [...state.changes.values()].filter((x) => x.constraint === m[1]) : [];
    const c = same.find((x) => e.message.includes(JSON.stringify(x.value))) || same[0];
    // A setting refused (#1098, an IRI template that names no key): shown in its form.
    const s = !c && m && [...state.changes.values()].find((x) => x.setting === m[1]);
    if (s) {
      state.selected = s.shape;
      state.formFor = s.path || "";
      state.error = { key: sKey(s.path, s.setting), message: e.message.replace(/^edit: /, "") };
      state.focus = "shapes-f-" + (s.path ? "p-" : "n-") + s.setting;
      toField();
      if (s.path) state.tab = "properties";
      draw();
      return true;
    }
    if (!c) return false;
    const spec = (state.form && state.form[c.path ? "propertyConstraints" : "nodeConstraints"]) || [];
    const f = spec.find((x) => x.constraint === c.constraint) || { constraint: c.constraint, form: c.lang ? "text" : "" };
    state.selected = c.shape;
    state.formFor = c.path || "";
    state.error = { key: cKey(c.path, f), message: e.message.replace(/^edit: /, "") };
    state.focus = fieldId(c.path, c.constraint);
    toField();
    if (c.path) state.tab = "properties";
    draw();
    return true;
  }

  // ---------- property groups (#1137): made, renamed and ordered ----------
  /** The groups with the unsaved changes, in order. */
  function groupList() {
    const all = [...(state.outline.groups || []), ...state.newGroups].map((g) => {
      const c = state.groupChanges.get(g.iri) || {};
      const by = { ...(g.labelByLanguage || {}) };
      if ("label" in c) by[c.lang || ""] = c.label;
      return { ...g, labelByLanguage: by, order: "order" in c ? c.order : g.order };
    });
    return all.sort((a, b) => (a.order ?? Infinity) - (b.order ?? Infinity) || a.iri.localeCompare(b.iri));
  }
  const groupLabel = (g) => (g.labelByLanguage || {})[lang()] || (g.labelByLanguage || {})[""] || g.label || short(g.iri).replace(/^Group-/, "");
  function changeGroup(iri, change) {
    remember();
    state.groupChanges.set(iri, { ...(state.groupChanges.get(iri) || { iri }), ...change });
    changed();
  }
  /** Moves a group one place up (-1) or down (+1): every group gets its place as sh:order. */
  function moveGroup(iri, by) {
    const list = groupList();
    const i = list.findIndex((g) => g.iri === iri);
    const j = i + by;
    if (i < 0 || j < 0 || j >= list.length) return;
    [list[i], list[j]] = [list[j], list[i]];
    list.forEach((g, n) => { if (g.order !== n) changeGroup(g.iri, { order: n }); });
    state.focus = "shapes-g-" + slug(iri) + (by < 0 ? "-up" : "-down");
    draw();
  }
  function newGroup(name) {
    name = (name || "").trim();
    if (!name) return;
    remember();
    const s = current();
    // In the namespace of the shape's class (or of the shape): https://example.org/rail#Group-Identity.
    const ns = ((s.classes && s.classes[0]) || s.iri || "urn:tripletrail:").replace(/[^/#:]*$/, "");
    const stem = ns + "Group-" + (name.normalize("NFKD").replace(/[^A-Za-z0-9]+/g, "-").replace(/^-|-$/g, "") || "group");
    let iri = stem;
    for (let n = 2; groupList().some((g) => g.iri === iri); n++) iri = stem + "-" + n;
    const order = groupList().reduce((m, g) => Math.max(m, g.order ?? -1), -1) + 1;
    state.newGroups.push({ iri, label: name, labelByLanguage: {}, order, properties: 0 });
    changeGroup(iri, { label: name, lang: lang() || null, order });
    state.focus = "shapes-g-new";
    draw();
  }
  function groupsPanel() {
    const editable = !!(state.outline.editable || state.outline.bound);
    const list = groupList();
    const box = el("input", { type: "text", id: "shapes-g-new", size: 18, placeholder: "e.g. Identity", disabled: !editable,
      onkeydown: (e) => { if (e.key === "Enter") { e.preventDefault(); newGroup(e.target.value); } } });
    return el("fieldset", { class: "shapes-groups" },
      el("legend", {}, "Property groups"),
      list.length ? el("ol", {}, list.map((g, i) => {
        const id = "shapes-g-" + slug(g.iri);
        return el("li", {},
          el("input", { type: "text", id, size: 18, value: groupLabel(g), disabled: !editable, title: g.iri,
            "aria-label": "Name of the group " + groupLabel(g) + (state.lang ? " (" + state.lang + ")" : ""),
            onchange: (e) => { changeGroup(g.iri, { label: e.target.value, lang: lang() || null }); state.lastField = id; } }),
          el("button", { type: "button", class: "btn small", id: id + "-up", disabled: !editable || i === 0, "aria-label": "Move " + groupLabel(g) + " up", onclick: () => moveGroup(g.iri, -1) }, "↑"),
          el("button", { type: "button", class: "btn small", id: id + "-down", disabled: !editable || i === list.length - 1, "aria-label": "Move " + groupLabel(g) + " down", onclick: () => moveGroup(g.iri, 1) }, "↓"),
          el("span", { class: "muted small" }, ` ${g.properties || 0} propert${g.properties === 1 ? "y" : "ies"}`));
      })) : el("p", { class: "muted small" }, "No groups yet: readers show the properties in one list."),
      editable ? el("p", { class: "small" }, el("label", { for: "shapes-g-new" }, "New group "), box, " ",
        el("button", { type: "button", class: "btn small", onclick: () => newGroup(box.value) }, "Add")) : null);
  }

  // ---------- the set's own settings (#1168): for all of its shapes ----------
  /** A setting of the dataset's own set: the unsaved one, else the saved one. */
  const setValue = (name) => name in state.setChanges ? state.setChanges[name] : (state.outline.set || {})[name];
  function changeSet(name, v) {
    remember();
    state.setChanges = { ...state.setChanges, [name]: v };
    changed();
  }
  function setPanel() {
    const editable = !!(state.outline.editable || state.outline.bound);
    const hidden = setValue("hidesGenerated") || [];
    const refused = (name) => state.error && state.error.key === "set:" + name;
    const errorOf = (name, id) => refused(name)
      ? el("span", { class: "error small shapes-field-error", id: id + "-error", role: "alert" }, state.error.message) : null;
    /** A new value takes the field's error away. */
    const cleared = (name, id, field) => {
      if (!refused(name)) return;
      state.error = null;
      document.getElementById(id + "-error")?.remove();
      field.removeAttribute("aria-invalid");
      field.setAttribute("aria-describedby", id + "-help");
    };
    const list = (name, id, label, help, placeholder) => el("p", { class: "small" },
      el("label", { for: id }, label), el("br"),
      el("textarea", { id, rows: 2, cols: 48, disabled: !editable, placeholder,
        "aria-invalid": refused(name) ? "true" : null,
        "aria-describedby": id + "-help" + (refused(name) ? " " + id + "-error" : ""),
        onchange: (e) => { // A pattern keeps its spaces; an IRI is trimmed.
          const l = name === "labelStrip" ? e.target.value.split(/\r?\n/).filter((x) => x.trim()) : lines(e.target.value);
          cleared(name, id, e.target);
          changeSet(name, l.length ? l : null); state.lastField = id; } },
        (setValue(name) || []).join("\n")),
      el("br"), el("span", { class: "muted", id: id + "-help" }, help), errorOf(name, id));
    return el("fieldset", { class: "shapes-groups shapes-set", id: "shapes-set" },
      el("legend", {}, "Settings of the set"),
      el("p", { class: "muted small" }, "These apply to all the shapes of the dataset's own set."),
      list("labelStrip", "shapes-set-labelStrip", "Take out of labels", "One regular expression a line: what it matches is left out of the labels the map shows.", "e.g. ^Station "),
      el("p", { class: "small" }, el("label", {},
        el("input", { type: "checkbox", id: "shapes-set-mostSpecificOnly", checked: !!setValue("mostSpecificOnly"), disabled: !editable,
          onchange: (e) => changeSet("mostSpecificOnly", e.target.checked) }),
        " Most specific class only: an instance is shown under its most specific class, not also under the classes above it")),
      el("fieldset", { class: "small", id: "shapes-set-hidesGenerated" },
        el("legend", {}, "Hide the generated shapes from"),
        READERS.map((r) => el("label", { class: "shapes-reader" },
          el("input", { type: "checkbox", value: r, checked: hidden.includes(r), disabled: !editable,
            onchange: (e) => {
              const now = (setValue("hidesGenerated") || []).filter((x) => x !== r);
              if (e.target.checked) now.push(r);
              changeSet("hidesGenerated", now.length ? READERS.filter((x) => now.includes(x)) : null);
            } }), " ", readerLabel(r), " ")),
        errorOf("hidesGenerated", "shapes-set-hidesGenerated")),
      list("qualityReport", "shapes-set-qualityReport", "Quality report graphs", "One graph IRI a line: each holds a stored SHACL validation report, shown as a data-quality facet.", "e.g. urn:example:report"));
  }

  /** A field for a new profile's name: adding it puts the shape shown in it. */
  function newProfileForm() {
    const box = el("input", { type: "text", size: 14, placeholder: "e.g. Maintenance", "aria-label": "Name of a new profile" });
    const add = () => newProfile(box.value);
    box.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); add(); } });
    return el("span", { class: "shapes-newprofile small" }, "New profile ", box, " ",
      el("button", { type: "button", class: "btn small", onclick: add }, "Add"));
  }

  /** Makes a profile named `name` and puts the shape shown in it (saved with the next save). */
  function newProfile(name) {
    name = (name || "").trim();
    if (!name) return;
    remember();
    const slug = name.toLowerCase().normalize("NFKD").replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "profile";
    let iri = "urn:tripletrail:profile:" + slug;
    for (let n = 2; profiles().some((p) => p.iri === iri); n++) iri = "urn:tripletrail:profile:" + slug + "-" + n;
    state.newProfiles.push({ iri, label: name });
    const s = current();
    const k = JSON.stringify([s.iri, null, "profiles", ""]);
    const before = state.changes.has(k) ? state.changes.get(k).value : s.profiles || [];
    state.selected = s.iri;
    set(null, "profiles", [...before, iri]);
    draw();
  }

  // The groups of the property shapes: those any shape uses, by their short names.
  function groupPicker(p) {
    const editable = canEdit(state.selected, p.path);
    const groups = groupList();
    const v = value(p, "group", p.path);
    if (v && !groups.some((g) => g.iri === v)) groups.push({ iri: v });
    // New groups are made under the table (Property groups).
    return el("select", { disabled: !editable, "aria-label": "group of " + short(p.path), onchange: (e) => set(p.path, "group", e.target.value) },
      el("option", { value: "", selected: !v }, "none"),
      groups.map((g) => el("option", { value: g.iri, selected: g.iri === v, title: g.iri }, groupLabel(g))));
  }

  function languages(s) {
    const found = new Set([""]);
    for (const r of [s, ...s.properties]) for (const l of Object.keys(r.nameByLanguage || {})) found.add(l);
    return [...found];
  }

  // ---------- Table: every node shape in one table, a view per reader (#1227) ----------
  /** Browse or Table: the two ways through the shapes. */
  function modeSwitch() {
    const pick = (m) => { state.mode = m; state.focus = "shapes-mode-" + m; draw(); };
    return el("div", { class: "shapes-mode", role: "group", "aria-label": "Show the shapes as" },
      [["browse", "Browse"], ["table", "Table"], ["diagram", "Diagram"], ["changes", "Changes"]].map(([m, label]) => el("button", { type: "button", class: "btn small keep-on", id: "shapes-mode-" + m,
        "aria-pressed": String(state.mode === m), onclick: () => pick(m) }, label,
        m === "changes" ? el("span", { class: "shapes-count", id: "shapes-changes-count", hidden: !pending() }, String(pending())) : null)));
  }
  /** A node shape's setting in the table, with the draft's change if any. */
  const cell = (sh, setting) => value(sh, setting, null, sh.iri);
  /** What a column holds for a shape: what it sorts on. */
  function cellValue(sh, k) {
    if (k === "shape") return title(sh);
    if (k === "layer") return sh.layer;
    if (k === "instances") return sh.instances;
    if (k === "properties") return sh.properties.length;
    if (k === "reads") return readersOf(sh).includes(state.tview);
    if (k === "profiles") return (cell(sh, "profiles") || []).map(profileName);
    return cell(sh, k);
  }
  const cellText = (sh, k) => Table.text(cellValue(sh, k));
  /** Whether the draft changes this cell. */
  function cellChanged(sh, c) {
    const has = (setting) => state.changes.has(key(sh.iri, null, setting, BY_LANGUAGE.has(setting) ? lang() : ""));
    return c.kind === "reads" ? has("hiddenFrom") || has("onlyFor") : !!c.setting && has(c.setting);
  }
  /** A changed cell says so in words too, not only by its colour. */
  function markChanged(td, on) {
    td.toggleAttribute("data-changed", on);
    td.querySelector(".cell-changed")?.remove();
    if (on) td.prepend(el("span", { class: "cell-changed", title: "Changed in the draft, not saved" }, "●", el("span", { class: "visually-hidden" }, "changed: ")));
  }
  /** The editor in a cell; its change goes into the draft. */
  function cellEditor(sh, c, td) {
    const editable = canEdit(sh.iri);
    const label = `${c.label} of ${title(sh)}`;
    const put = (setting, v) => set(null, setting, v, sh.iri);
    const v = cellValue(sh, c.key);
    switch (c.kind) {
      case "shape":
        return el("button", { type: "button", class: "link keep-on", title: sh.iri, tabindex: "-1",
          onclick: () => { state.mode = "browse"; state.selected = sh.iri; state.formFor = null; draw(); } }, title(sh));
      case "layer": return el("span", { class: "shapes-layer " + sh.layer, title: layerText(sh) }, sh.layer);
      case "count": return v == null ? "" : ui.fmtNum(v);
      case "reads": {
        const off = value(sh, "deactivated", null, sh.iri) === true;
        return el("input", { type: "checkbox", tabindex: "-1", checked: !!v, disabled: !editable || off, "aria-label": label,
          title: off ? "Deactivated: no reader reads it" : null,
          onchange: (e) => {
            // Both lists in one step for Undo (set() remembers once a task).
            const to = Table.toggleReader(cell(sh, "hiddenFrom"), cell(sh, "onlyFor"), state.tview, e.target.checked);
            put("hiddenFrom", to.hiddenFrom);
            if (JSON.stringify(to.onlyFor) !== JSON.stringify(cell(sh, "onlyFor") || [])) put("onlyFor", to.onlyFor);
          } });
      }
      case "flag":
        return el("input", { type: "checkbox", tabindex: "-1", checked: v === true, disabled: !editable, "aria-label": label, onchange: (e) => put(c.setting, e.target.checked) });
      case "boolean":
        return el("select", { tabindex: "-1", disabled: !editable, "aria-label": label, onchange: (e) => put(c.setting, e.target.value === "" ? null : e.target.value === "yes") },
          [["", "default"], ["yes", "yes"], ["no", "no"]].map(([k, t]) => el("option", { value: k, selected: Table.text(v) === k }, t)));
      case "readers": case "profiles": {
        const box = input(sh, null, c.setting, c.kind, sh.iri);
        box.querySelector("summary").tabIndex = -1;
        return box;
      }
      default: {
        const number = c.kind === "number";
        const color = c.kind === "color";
        const box = el("input", { type: number ? "number" : "text", step: number ? "any" : null, tabindex: "-1", disabled: !editable,
          "aria-label": label, value: v == null ? "" : v, size: number ? 4 : color ? 8 : 14, placeholder: color ? "#rrggbb" : null,
          onchange: (e) => put(c.setting, e.target.value === "" ? null : number ? Number(e.target.value) : e.target.value) });
        return color ? el("span", { class: "shapes-swatch-row" }, el("span", { class: "shapes-swatch", style: v ? "background:" + v : null }), box) : box;
      }
    }
  }
  /**
   * The table: a row per node shape (of the profile chosen), the columns of the view's reader,
   * a sort button and a filter on every column. Keys as in the Records grid: the arrows move
   * between cells, Enter (or F2) edits the cell, Enter again or leaving it keeps the value, Esc
   * puts it back.
   */
  function tableView() {
    const cols = Table.columns(state.tview);
    if (state.tsort && !cols.some((c) => c.key === state.tsort)) state.tsort = null;
    for (const k of Object.keys(state.tfilters)) if (!cols.some((c) => c.key === k)) delete state.tfilters[k];
    const all = state.outline.shapes.filter(inProfile);
    const rows = Table.sort(Table.filter(all, state.tfilters, cellText), state.tsort, state.tdir, cellValue);
    const view = el("select", { id: "shapes-table-view", class: "keep-on", "aria-label": "View for",
      onchange: (e) => { state.tview = e.target.value; state.focus = "shapes-table-view"; draw(); } },
    Table.VIEWS.map(([k, label]) => el("option", { value: k, selected: k === state.tview }, label)));
    const profilePicker = profiles().length ? el("select", { class: "keep-on", "aria-label": "Profile", onchange: (e) => { state.profile = e.target.value; draw(); } },
      el("option", { value: "", selected: !state.profile }, "All profiles"),
      profiles().map((p) => el("option", { value: p.iri, selected: p.iri === state.profile, title: p.iri }, profileName(p.iri)))) : null;
    const filtered = Object.values(state.tfilters).some((q) => q && q.trim());
    const sortButton = (c) => {
      const on = state.tsort === c.key;
      return el("button", { type: "button", class: "th-sort keep-on", id: "shapes-sort-" + c.key,
        "aria-label": `Sort on ${c.label}` + (on ? (state.tdir === "asc" ? ", now up" : ", now down") : ""),
        onclick: () => {
          state.tdir = on && state.tdir === "asc" ? "desc" : "asc";
          state.tsort = c.key;
          state.focus = "shapes-sort-" + c.key;
          draw();
        } }, c.label, el("span", { "aria-hidden": "true" }, on ? (state.tdir === "asc" ? " ▲" : " ▼") : ""));
    };
    const filterBox = (c) => el("input", { type: "search", class: "shapes-filter keep-on", id: "shapes-filter-" + c.key,
      "aria-label": "Filter " + c.label, placeholder: "Filter", value: state.tfilters[c.key] || "", size: 6,
      oninput: (e) => {
        state.tfilters[c.key] = e.target.value;
        const pos = e.target.selectionStart;
        state.focus = null;
        draw();
        const again = document.getElementById("shapes-filter-" + c.key);
        again?.focus();
        again?.setSelectionRange(pos, pos);
      } });
    const head = el("thead", {},
      el("tr", {}, cols.map((c) => el("th", { scope: "col", "aria-sort": state.tsort === c.key ? (state.tdir === "asc" ? "ascending" : "descending") : null }, sortButton(c)))),
      el("tr", { class: "shapes-filters" }, cols.map((c) => el("td", {}, filterBox(c)))));
    const body = el("tbody", {}, rows.map((sh, r) => el("tr", { "data-shape": sh.iri }, cols.map((c, i) => {
      const td = el(i === 0 ? "th" : "td", { role: i === 0 ? "rowheader" : "gridcell", scope: i === 0 ? "row" : null, tabindex: "-1",
        id: "shapes-cell-" + r + "-" + i, "data-col": c.key, class: "shapes-cell kind-" + c.kind });
      const editor = cellEditor(sh, c, td);
      if (editor != null) td.append(editor);
      // After the editor's own change handler: the cell says whether the draft changes it, and
      // the value kept is what Esc puts back next time (the cell is not drawn again).
      td.addEventListener("change", (e) => {
        const box = e.target;
        if (box.tagName === "INPUT" && box.type !== "checkbox") box.defaultValue = box.value;
        if (box.tagName === "SELECT") for (const o of box.options) o.defaultSelected = o.selected;
        // Deactivated changes whether any reader reads it: the row is drawn again.
        if (c.setting === "deactivated") { state.focus = td.id; draw(); return; }
        markChanged(td, cellChanged(sh, c));
      });
      if (cellChanged(sh, c)) markChanged(td, true);
      return td;
    }))));
    const grid = el("table", { role: "grid", class: "grid shapes-grid", id: "shapes-table", "aria-label": "Node shapes", "aria-rowcount": String(rows.length + 2) }, head, body);
    const first = body.querySelector(".shapes-cell");
    if (first) first.tabIndex = 0;
    gridKeys(grid);
    return el("section", { class: "shapes-main shapes-table-mode" },
      el("div", { class: "shapes-table-tools" },
        el("label", { class: "small" }, "View for ", view), profilePicker,
        el("span", { class: "muted small", role: "status" }, `${rows.length} of ${state.outline.shapes.length} node shapes`),
        filtered ? el("button", { type: "button", class: "btn small keep-on", onclick: () => { state.tfilters = {}; draw(); } }, "Clear the filters") : null,
        state.lang ? el("span", { class: "muted small" }, "Names in " + state.lang) : null),
      el("div", { class: "table-wrap" }, rows.length || !all.length ? grid : el("p", { class: "muted", id: "shapes-table-nomatch" }, "No node shape matches the filters.")),
      all.length ? null : el("p", { class: "muted" }, "This dataset has no node shapes."),
      actions());
  }
  /** The grid's keys: arrows, Home/End, Ctrl+Home/End move; Enter or F2 edits; Esc puts back. */
  function gridKeys(grid) {
    const cellAt = (r, c) => grid.querySelector(`#shapes-cell-${r}-${c}`);
    const moveTo = (to) => {
      if (!to) return;
      for (const n of grid.querySelectorAll('.shapes-cell[tabindex="0"]')) n.tabIndex = -1;
      to.tabIndex = 0;
      to.focus();
    };
    const control = (td) => td.querySelector("input, select, button, summary");
    grid.addEventListener("focusin", (e) => {
      const td = e.target.closest(".shapes-cell");
      if (td && td.tabIndex !== 0) { for (const n of grid.querySelectorAll('.shapes-cell[tabindex="0"]')) n.tabIndex = -1; td.tabIndex = 0; }
    });
    grid.addEventListener("keydown", (e) => {
      const td = e.target.closest(".shapes-cell");
      if (!td) return;
      const [r, c] = td.id.replace("shapes-cell-", "").split("-").map(Number);
      if (e.target !== td) {
        // In an editor: Esc puts the value back, Enter keeps it; both go back to the cell.
        const box = e.target;
        if (e.key === "Escape") {
          if ("defaultValue" in box && box.type !== "checkbox") box.value = box.defaultValue;
          if (box.tagName === "SELECT") for (const o of box.options) o.selected = o.defaultSelected;
          e.preventDefault(); e.stopPropagation();
          td.closest("details")?.removeAttribute("open");
          td.querySelector("details")?.removeAttribute("open");
          td.focus();
        } else if (e.key === "Enter" && box.tagName === "INPUT" && box.type !== "checkbox") {
          e.preventDefault();
          td.focus();
          moveTo(cellAt(r + 1, c) || td);
        }
        return;
      }
      const last = td.parentElement.children.length - 1;
      const rowsN = grid.tBodies[0].rows.length;
      let to;
      switch (e.key) {
        case "ArrowDown": to = cellAt(r + 1, c); break;
        case "ArrowUp": to = cellAt(r - 1, c); break;
        case "ArrowRight": to = cellAt(r, c + 1); break;
        case "ArrowLeft": to = cellAt(r, c - 1); break;
        case "Home": to = e.ctrlKey ? cellAt(0, 0) : cellAt(r, 0); break;
        case "End": to = e.ctrlKey ? cellAt(rowsN - 1, last) : cellAt(r, last); break;
        case "Enter": case "F2": {
          const box = control(td);
          if (!box) return;
          e.preventDefault();
          if (box.tagName === "BUTTON") { box.click(); return; }
          if (box.tagName === "SUMMARY") { box.parentElement.setAttribute("open", ""); box.parentElement.querySelector("input")?.focus(); return; }
          box.focus();
          if (box.select && box.type !== "checkbox") box.select();
          return;
        }
        case " ": {
          const box = control(td);
          if (box && box.type === "checkbox" && !box.disabled) { e.preventDefault(); box.click(); }
          return;
        }
        default: return;
      }
      e.preventDefault();
      moveTo(to);
    });
  }

  // ---------- the shape's page: its tabs (#1225) ----------
  const TABS = [["overview", "Overview"], ["properties", "Properties"], ["diagram", "Diagram"], ["turtle", "Turtle"], ["usedby", "Used by"], ["history", "History"]];
  /** The readers that read a node shape: all but those it is hidden from, or only those it is for. */
  function readersOf(s) {
    if (value(s, "deactivated", null, s.iri) === true) return [];
    const only = value(s, "onlyFor", null, s.iri);
    const hidden = new Set(value(s, "hiddenFrom", null, s.iri) || []);
    return READERS.filter((r) => !hidden.has(r) && (!Array.isArray(only) || !only.length || only.includes(r)));
  }
  const dl = (rows) => el("dl", { class: "shapes-facts" }, rows.filter((r) => r && r[1] != null && r[1] !== "").flatMap(([k, v]) => [el("dt", {}, k), el("dd", {}, v)]));
  const recordsLink = (cls) => "/$/ui/records/" + encodeURIComponent(state.ds) + "?class=" + encodeURIComponent(cls);
  function overview(s) {
    const desc = value(s, "description");
    const readers = readersOf(s);
    const profs = value(s, "profiles") || [];
    const groups = new Set(s.properties.map((p) => value(p, "group", p.path)).filter(Boolean));
    return el("div", { class: "shapes-overview" },
      desc ? el("p", { class: "shapes-desc" }, desc) : el("p", { class: "muted" }, "No description."),
      el("div", { class: "shapes-cards" },
        el("section", { class: "card shapes-card" }, el("h4", {}, "Shape"), dl([
          ["Targets", s.classes.length ? el("span", {}, ...s.classes.flatMap((c, i) => [i ? ", " : null, el("a", { href: recordsLink(c), "data-route": "", title: c }, short(c))])) : el("span", { class: "muted" }, "no target class")],
          ["Instances", s.instances != null ? ui.fmtNum(s.instances) : null],
          ["Property shapes", ui.fmtNum(s.properties.length) + (groups.size ? ` in ${groups.size} group${groups.size > 1 ? "s" : ""}` : "")],
          ["Key", value(s, "key") ? el("code", {}, value(s, "key")) : null],
          ["From", layerText(s) + (s.overrides ? (s.refines ? ", refining a lower layer" : ", replacing a lower layer") : "")],
        ])),
        el("section", { class: "card shapes-card" }, el("h4", {}, "Readers"), dl([
          ["Read by", readers.length ? readers.join(", ") : el("span", { class: "muted" }, "none: deactivated or hidden from all")],
          ["Not read by", READERS.filter((r) => !readers.includes(r)).join(", ") || null],
          ["Profiles", profs.length ? profs.map(profileName).join(", ") : "all"],
          ["Map colour", value(s, "color") ? el("span", { class: "shapes-swatch-row" }, el("span", { class: "shapes-swatch", style: "background:" + value(s, "color") }), value(s, "color")) : null],
        ]))));
  }
  /** Who uses the shape: the readers, the layers, the other shapes that point at it, and the pages. */
  function usedBy(s) {
    const readers = readersOf(s);
    const pointing = state.outline.shapes.filter((o) => o.iri !== s.iri && o.properties.some((p) =>
      s.classes.includes(p.class) || s.classes.includes((p.constraints || {}).class) || (p.constraints || {}).node === s.iri));
    const inProfiles = profiles().filter((p) => (value(s, "profiles") || []).includes(p.iri));
    const pick = (o) => { state.selected = o.iri; state.formFor = null; draw(); };
    const enc = encodeURIComponent;
    const pageLinks = [
      ...s.classes.map((c) => ["Records of " + short(c), recordsLink(c)]),
      readers.includes("map") ? ["The Map", "/$/ui/map/" + enc(state.ds)] : null,
      readers.includes("search") ? ["Search", "/$/ui/search/" + enc(state.ds)] : null,
      ["Explore", "/$/ui/explore/" + enc(state.ds)],
    ].filter(Boolean);
    return el("div", { class: "shapes-usedby" },
      el("section", {}, el("h4", {}, "Readers"),
        el("ul", { class: "shapes-readers-list" }, READERS.map((r) => el("li", { class: readers.includes(r) ? "" : "muted" },
          readers.includes(r) ? "✓ " : "✗ ", r, readers.includes(r) ? "" : " (not read)")))),
      el("section", {}, el("h4", {}, "Layers and profiles"),
        el("p", {}, layerText(s), s.overrides ? (s.refines ? "; it refines the shape of a lower layer." : "; it replaces the shape of a lower layer.") : "."),
        el("p", {}, inProfiles.length ? "In the profiles " + inProfiles.map((p) => profileName(p.iri)).join(", ") + "." : "In every profile.")),
      el("section", {}, el("h4", {}, "Other shapes"),
        pointing.length ? el("ul", {}, pointing.map((o) => el("li", {},
          el("button", { type: "button", class: "link", onclick: () => pick(o) }, title(o)), " ",
          el("span", { class: "muted small" }, "links here through ", o.properties.filter((p) => s.classes.includes(p.class) || s.classes.includes((p.constraints || {}).class) || (p.constraints || {}).node === s.iri).map((p) => p.name || short(p.path)).join(", ")))))
          : el("p", { class: "muted" }, "No other shape links to this one.")),
      el("section", {}, el("h4", {}, "Pages"),
        el("ul", {}, pageLinks.map(([label, href]) => el("li", {}, el("a", { href, "data-route": "" }, label))))));
  }
  /**
   * The shape's Turtle: as the draft would save it (the files a save writes), or as saved
   * (`GET …/shapes?shape=IRI`). An own file's Turtle can be edited below it, as before.
   */
  function turtleTab(s) {
    const out = el("div", { class: "shapes-turtle-out", "aria-live": "polite" }, el("p", { class: "muted" }, "Loading…"));
    const drafted = state.view === "draft" && pending();
    (async () => {
      try {
        if (drafted) {
          // The dry run is asked again only when the draft changed, not on every draw.
          const body = editBody();
          if (!state.dry || state.dry.body !== body) state.dry = { body, answer: ui.api("POST", base(state.ds) + "/edit", { params: { dry: "true" }, body, type: "application/json" }) };
          const r = await state.dry.answer.catch((e) => { state.dry = null; throw e; });
          fill(out, el("p", { class: "muted small" }, "The files a save of the draft writes:"),
            Object.entries(r.files).map(([name, text]) => el("details", { open: true, class: "shapes-file" },
              el("summary", {}, name), el("pre", { class: "small" }, text))));
        } else {
          // Through ui.api, so that it carries the token on a server that asks for one.
          const text = await ui.api("GET", base(state.ds), { params: { shape: s.iri, format: "text/turtle" } });
          fill(out, el("pre", { class: "small", "aria-label": "Turtle of " + title(s) }, text));
        }
      } catch (e) { fill(out, el("p", { class: "error" }, e.message)); }
    })();
    return el("div", {},
      el("p", { class: "muted small" }, drafted ? "With the draft's changes. " : "As saved. ",
        el("a", { href: base(state.ds) + "?format=text/turtle", target: "_blank", rel: "noopener" }, "All shapes as Turtle")),
      out,
      s.layer === "own" && s.file ? turtle(s.file) : null);
  }
  function tabs() {
    const bar = el("div", { role: "tablist", class: "shapes-tabs", "aria-label": "About the shape" },
      TABS.map(([k, label]) => el("button", { type: "button", role: "tab", id: "shapes-tab-" + k, "aria-controls": "shapes-panel",
        "aria-selected": String(state.tab === k), tabindex: state.tab === k ? "0" : "-1",
        onclick: () => { state.tab = k; state.focus = "shapes-tab-" + k; draw(); } }, label)));
    bar.addEventListener("keydown", (e) => {
      const i = TABS.findIndex(([k]) => k === state.tab);
      const to = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: TABS.length - 1 }[e.key];
      if (to == null) return;
      e.preventDefault();
      state.tab = TABS[(to + TABS.length) % TABS.length][0];
      state.focus = "shapes-tab-" + state.tab;
      draw();
    });
    return bar;
  }
  function details() {
    const s = current();
    if (!s) return el("section", { class: "shapes-main" }, el("div", { class: "shapes-empty" },
      el("h3", {}, "No shapes yet"),
      el("p", { class: "muted" }, "This dataset has no node shapes. Load data and its shapes are generated from it, or install a shape pack.")));
    // Named calls, not a lookup by `?tab=` from the link: that never reaches an inherited method.
    const panel = (shape) => {
      switch (state.tab) {
        case "properties": return propertiesTab(shape);
        case "diagram": return diagram(shape);
        case "turtle": return turtleTab(shape);
        case "usedby": return usedBy(shape);
        case "history": return historyTab(shape);
        default: return overview(shape);
      }
    };
    return el("section", { class: "shapes-main" },
      el("h3", {}, title(s), " ", el("span", { class: "shapes-layer " + s.layer, title: layerText(s) }, s.layer)),
      el("p", { class: "muted small" }, el("code", {}, s.iri), ui.copyButton(s.iri), " · ", layerText(s),
        s.classes.length ? " · targets " : null,
        ...s.classes.flatMap((c, i) => [i ? ", " : null, el("code", { title: c }, short(c))])),
      tabs(),
      el("div", { role: "tabpanel", id: "shapes-panel", class: "shapes-panel", "aria-labelledby": "shapes-tab-" + state.tab, tabindex: "0" }, panel(s)),
      actions());
  }
  /** The one bar of the unsaved changes (Undo, Save, the previews, Discard), under Browse, Table and Diagram. */
  function actions() {
    return [refusal(), el("div", { class: "shapes-actions", "data-pending": pending() ? "" : null, role: "toolbar", "aria-label": "Unsaved changes" },
        el("button", { type: "button", class: "btn", id: "shapes-undo", disabled: !state.undo.length, onclick: undo,
          "aria-label": "Undo the last unsaved change", title: "Undo the last unsaved change (Ctrl+Z)" }, "Undo"),
        el("button", { type: "button", class: "btn", id: "shapes-redo", disabled: !state.redo.length, onclick: redo,
          "aria-label": "Redo the change undone last", title: "Redo the change undone last (Ctrl+Shift+Z)" }, "Redo"),
        canSave() ? el("button", { type: "button", class: "btn primary", id: "shapes-save", disabled: !savable(), onclick: save }, saveText()) : null,
        el("button", { type: "button", class: "btn", id: "shapes-review", disabled: !pending(), onclick: review,
          title: "What the draft changes, its previews and validation before and after, then Save, Propose, Export or Discard" }, "Review the changes"),
        el("button", { type: "button", class: "btn", id: "shapes-discard", disabled: !pending(), onclick: discard }, "Discard")),
      el("div", { id: "shapes-out" })];
  }
  const saveText = () => { const n = savable(); return n ? `Save ${n} change${n > 1 ? "s" : ""}` : "Save changes"; };
  function review() {
    state.mode = "changes";
    state.focus = "shapes-changes-title";
    draw();
  }

  // ---------- Diagram (#1106): every node shape as a class diagram ----------
  const Dgm = window.TripleTrailShapesDiagram;
  const LAYERS = [["own", "Own set"], ["data", "Data"], ["pack", "Pack"], ["generated", "Generated"]];
  const dKey = () => "tripletrail-shapes-diagram:" + encodeURIComponent(state.who || "") + ":" + encodeURIComponent(state.ds);
  /** The positions dragged to, kept in this browser per dataset and user. */
  function keptPositions() {
    if (state.dkept && state.dkept.ds === state.ds) return state.dkept.pos;
    let pos = {};
    try { pos = JSON.parse((storage() && storage().getItem(dKey())) || "{}") || {}; } catch (e) { pos = {}; }
    state.dkept = { ds: state.ds, pos };
    return pos;
  }
  function keepPositions() {
    try { storage() && storage().setItem(dKey(), JSON.stringify(state.dkept.pos)); } catch (e) { /* storage off */ }
  }
  /** A node shape as the draft makes it, for the diagram: its name and its properties' names and constraints. */
  function drafted(s) {
    const cv = (path, n) => { const k = key(s.iri, path, "c:" + n, ""); return state.changes.has(k) ? state.changes.get(k).value : undefined; };
    const properties = s.properties.map((p) => {
      const c = { ...(p.constraints || {}) };
      for (const n of ["minCount", "maxCount", "datatype", "class", "node", "nodeKind"]) {
        const v = cv(p.path, n);
        if (v === undefined) continue;
        if (v == null || v === "") delete c[n]; else c[n] = typeof v === "object" ? v.iri || v.value : v;
      }
      return { ...p, name: value(p, "name", p.path, s.iri) || p.name, constraints: c };
    });
    return { ...s, label: undefined, name: value(s, "name", null, s.iri) || s.label || s.name, properties };
  }
  /** The superclasses' shapes, from `GET …/shapes/diagram`, read once a load. */
  function diagramParents() {
    if (state.dparents) return state.dparents;
    state.dparents = new Map();
    ui.api("GET", base(state.ds) + "/diagram").then((r) => {
      state.dparents = new Map(r.shapes.map((s) => [s.iri, s.parents]));
      showParents();
    }).catch(() => {});
    return state.dparents;
  }
  /** The superclasses that came after the page: only the drawing is drawn again, so that a form
   *  keeps what is typed in it and a part being dragged from the palette arrives (#2177). */
  function showParents() {
    const wrap = state.mode === "diagram" && page().querySelector(".shapes-dgm-wrap");
    if (!wrap) return;
    // A box or a link being dragged is let go of first.
    if (wrap.querySelector(".sdg-box:active")) {
      const end = new AbortController();
      // After the click that ends it, which the box still has to get.
      const drawn = wrap.firstChild;
      const later = () => {
        end.abort();
        // A drop draws the page itself, with the superclasses.
        setTimeout(() => { if (drawn.isConnected) showParents(); });
      };
      for (const e of ["pointerup", "pointercancel"]) window.addEventListener(e, later, { signal: end.signal });
      return;
    }
    // A box focused meanwhile keeps the focus (#1383).
    const had = wrap.contains(document.activeElement) ? document.activeElement.id : null;
    redrawDiagram();
    if (had) document.getElementById(had)?.focus();
    const of = document.getElementById("shapes-dgm-parents");
    if (of) of.replaceWith(parentsLine(diagramModel(), state.dpick));
  }
  /** "Is a …", the superclasses' shapes of a box picked. */
  function parentsLine(m, iri) {
    const s = m.shapes.find((x) => x.iri === iri);
    const names = ((s && s.parents) || []).map((p) => (m.shapes.find((x) => x.iri === p) || {}).name || short(p));
    return el("p", { class: "small", id: "shapes-dgm-parents", hidden: !names.length }, "Is a ", names.join(", "));
  }
  /** What the diagram shows: the filters, as kept in the page. */
  function diagramModel() {
    const f = state.dfilter ??= { layers: [], areas: [], instances: false, attributes: true };
    const parents = diagramParents();
    const all = state.outline.shapes.filter(inProfile)
      .filter((s) => !f.areas.length || !f.areas.includes(areaOf(s).key))
      .filter((s) => !f.instances || s.instances > 0)
      .map(drafted);
    return Dgm.model(all, f.layers, (iri) => parents.get(iri) || []);
  }
  function diagramView() {
    const f = state.dfilter ??= { layers: [], areas: [], instances: false, attributes: true };
    const m = diagramModel();
    const total = state.outline.shapes.length;
    const kept = keptPositions();
    const pos = Dgm.layout(m, { kept, withAttributes: f.attributes });
    state.dpos = pos;
    const b = Dgm.bounds(pos);
    const zoom = state.dzoom ?? 1;
    const refilter = () => draw();
    const check = (label, on, set, count) => el("label", { class: "small" }, el("input", { type: "checkbox", class: "keep-on", checked: on, onchange: (e) => { set(e.target.checked); refilter(); } }), " ", label,
      count != null ? el("span", { class: "muted" }, " " + count) : null);
    const allAreas = (() => { const by = new Map(); for (const s of state.outline.shapes.filter(inProfile)) { const a = areaOf(s); by.set(a.key, { ...a, n: (by.get(a.key)?.n || 0) + 1 }); } return [...by.values()].sort((x, y) => x.rank - y.rank || x.label.localeCompare(y.label)); })();
    const profilePicker = profiles().length ? el("select", { class: "keep-on", "aria-label": "Profile", onchange: (e) => { state.profile = e.target.value; draw(); } },
      el("option", { value: "", selected: !state.profile }, "All profiles"),
      profiles().map((p) => el("option", { value: p.iri, selected: p.iri === state.profile, title: p.iri }, profileName(p.iri)))) : null;
    const filters = el("aside", { class: "shapes-dgm-filters", "aria-label": "What the diagram shows" },
      el("p", { role: "status", class: "small", id: "shapes-dgm-count" }, `${m.shapes.length} of ${total} node shapes`),
      el("fieldset", {}, el("legend", {}, "Layers"), LAYERS.map(([k, label]) => check(label, !f.layers.length || f.layers.includes(k), (on) => {
        const now = new Set(f.layers.length ? f.layers : LAYERS.map(([x]) => x));
        if (on) now.add(k); else now.delete(k);
        f.layers = now.size === LAYERS.length ? [] : LAYERS.map(([x]) => x).filter((x) => now.has(x));
      }, state.outline.shapes.filter((s) => s.layer === k).length))),
      allAreas.length > 1 ? el("fieldset", {}, el("legend", {}, "Areas"), allAreas.map((a) => check(a.label, !f.areas.includes(a.key), (on) => {
        f.areas = on ? f.areas.filter((x) => x !== a.key) : [...f.areas, a.key];
      }, a.n))) : null,
      profilePicker ? el("label", { class: "small shapes-dgm-profile" }, "Profile ", profilePicker) : null,
      el("fieldset", {}, el("legend", {}, "Show"),
        check("Attributes", f.attributes, (on) => { f.attributes = on; }),
        check("Only shapes with instances", f.instances, (on) => { f.instances = on; })),
      el("p", { class: "muted small" }, "Drag a box to move it; the arrow keys move the box picked. Positions are kept in this browser."),
      canModel() ? el("p", { class: "muted small" }, "Drag Node shape onto the diagram, or Property onto a box; drag from a box's dot to another box to link them. Every change goes into the draft.") : null);
    const zoomTo = (z) => { state.dzoom = Math.max(0.2, Math.min(2.5, z)); draw(); };
    const fit = () => {
      const wrap = page().querySelector(".shapes-dgm-wrap");
      const w = wrap ? wrap.clientWidth - 4 : 900;
      zoomTo(Math.min(1.5, w / Dgm.bounds(state.dpos).w));
    };
    const toolbar = el("div", { class: "shapes-dgm-tools", role: "toolbar", "aria-label": "Diagram" },
      canModel() ? palette() : null,
      el("button", { type: "button", class: "btn small keep-on", onclick: () => { state.dkept.pos = {}; keepPositions(); draw(); },
        title: "Place every box again, forgetting where they were dragged" }, "Auto layout"),
      el("button", { type: "button", class: "btn small keep-on", id: "shapes-dgm-fit", onclick: fit }, "Fit"),
      el("button", { type: "button", class: "btn small keep-on", "aria-label": "Zoom out", onclick: () => zoomTo(zoom / 1.25) }, "−"),
      el("span", { class: "small", "aria-live": "polite" }, Math.round(zoom * 100) + "%"),
      el("button", { type: "button", class: "btn small keep-on", "aria-label": "Zoom in", onclick: () => zoomTo(zoom * 1.25) }, "+"),
      el("span", { class: "shapes-dgm-gap" }),
      el("span", { class: "small muted" }, "Export"),
      el("button", { type: "button", class: "btn small keep-on", id: "shapes-dgm-svg", onclick: () => exportSvg() }, "SVG"),
      el("button", { type: "button", class: "btn small keep-on", id: "shapes-dgm-png", onclick: () => exportPng() }, "PNG"),
      el("button", { type: "button", class: "btn small keep-on", id: "shapes-dgm-mermaid", onclick: () => { state.dmermaid = true; showMermaid(diagramModel()); } }, "Mermaid"));
    const picked = m.shapes.find((s) => s.iri === state.dpick);
    const wrap = el("div", { class: "shapes-dgm-wrap" }, diagramSvg(m, pos, b, zoom));
    if (canModel()) dropOn(wrap);
    return el("div", { class: "shapes-dgm" },
      filters,
      el("div", { class: "shapes-dgm-main" }, toolbar,
        el("div", { id: "shapes-dgm-note", role: "status", class: "small muted" }, state.dnote || ""),
        wrap,
        el("div", { id: "shapes-dgm-out" }, state.dmermaid ? mermaidText(m) : null),
        canModel() ? actions() : null),
      state.dform ? diagramForm(m) : picked ? diagramPicked(m, picked) : null);
  }
  /** The drawing again, as the draft now makes it, leaving the panels beside it (and the focus) as they are. */
  function redrawDiagram() {
    const wrap = page().querySelector(".shapes-dgm-wrap");
    if (!wrap) return;
    const m = diagramModel();
    const pos = Dgm.layout(m, { kept: keptPositions(), withAttributes: state.dfilter.attributes });
    state.dpos = pos;
    wrap.replaceChildren(diagramSvg(m, pos, Dgm.bounds(pos), state.dzoom ?? 1));
    showMermaid(m);
  }
  /** The diagram itself: boxes, links and superclass arrows. */
  function diagramSvg(m, pos, b, zoom) {
    const byIri = new Map(m.shapes.map((s) => [s.iri, s]));
    const f = state.dfilter;
    // Several lines between the same two boxes lie side by side.
    const pairKey = (a, z) => (a < z ? a + " " + z : z + " " + a);
    const pairs = new Map();
    for (const sh of m.shapes) for (const t of [...sh.parents, ...sh.links.map((l) => l.target)]) pairs.set(pairKey(sh.iri, t), (pairs.get(pairKey(sh.iri, t)) || 0) + 1);
    const nth = new Map();
    const line = (from, to, cls, label, aria) => {
      const a = pos[from], z = pos[to];
      if (!a || !z) return null;
      const k = pairKey(from, to);
      const i = nth.get(k) || 0;
      nth.set(k, i + 1);
      const shift = (i - ((pairs.get(k) || 1) - 1) / 2) * 22;
      const p0 = Dgm.edgePoint(a, z), q0 = Dgm.edgePoint(z, a);
      const len = Math.hypot(q0.x - p0.x, q0.y - p0.y) || 1;
      const nx = -(q0.y - p0.y) / len * shift, ny = (q0.x - p0.x) / len * shift;
      const p = { x: p0.x + nx, y: p0.y + ny }, q = { x: q0.x + nx, y: q0.y + ny };
      return svg("g", { class: "sdg-edge " + cls, role: aria ? "img" : null, "aria-label": aria },
        svg("line", { x1: p.x, y1: p.y, x2: q.x, y2: q.y, "marker-end": cls === "up" ? "url(#sdg-up)" : "url(#sdg-to)" }),
        label ? svg("text", { x: (p.x + q.x) / 2, y: (p.y + q.y) / 2 - 4, "text-anchor": "middle" }, label) : null);
    };
    const edges = m.shapes.flatMap((s) => [
      ...s.parents.map((p) => line(s.iri, p, "up", "", `${s.name} is a ${(byIri.get(p) || {}).name}`)),
      ...s.links.map((l) => line(s.iri, l.target, "to", `${l.name} ${l.multiplicity}`, `${s.name} to ${(byIri.get(l.target) || {}).name}, ${l.name}, ${l.multiplicity}`)),
    ]);
    const boxes = m.shapes.map((s) => {
      const p = pos[s.iri];
      const ls = Dgm.lines(s, f.attributes);
      const g = svg("g", { class: "sdg-box" + (state.dpick === s.iri ? " picked" : "") + " " + s.layer, transform: `translate(${p.x},${p.y})`,
        tabindex: "0", role: "button", "data-iri": s.iri, id: "sdg-" + m.shapes.indexOf(s),
        "aria-label": `${s.name}, ${s.layer}, ${s.attributes.length} attributes, ${s.links.length} links` },
        svg("rect", { width: p.w, height: p.h, rx: 6 }),
        svg("text", { x: 12, y: 20, class: "sdg-name" }, s.name),
        svg("text", { x: 12, y: 33, class: "sdg-meta" }, s.layer + (s.instances != null ? " · " + ui.fmtNum(s.instances) : "")),
        ls.length ? svg("line", { x1: 0, y1: Dgm.HEAD, x2: p.w, y2: Dgm.HEAD, class: "sdg-rule" }) : null,
        ls.map((t, i) => svg("text", { x: 12, y: Dgm.HEAD + 14 + i * Dgm.LINE, class: "sdg-attr" }, t)),
        canModel() ? svg("circle", { class: "sdg-port", cx: p.w, cy: 20, r: 6, "aria-hidden": "true", "data-iri": s.iri },
          svg("title", {}, "Drag to another box to link " + s.name + " to it")) : null);
      dragBox(g, s.iri);
      return g;
    });
    const root = svg("svg", { xmlns: SVG, class: "shapes-dgm-svg", role: "group", "aria-label": "Class diagram of the node shapes",
      viewBox: `${b.x} ${b.y} ${b.w} ${b.h}`, width: Math.round(b.w * zoom), height: Math.round(b.h * zoom) },
      svg("defs", {},
        svg("marker", { id: "sdg-to", viewBox: "0 0 10 10", refX: 10, refY: 5, markerWidth: 8, markerHeight: 8, orient: "auto-start-reverse" }, svg("path", { d: "M0,0 L10,5 L0,10 z", class: "sdg-head" })),
        svg("marker", { id: "sdg-up", viewBox: "0 0 12 12", refX: 12, refY: 6, markerWidth: 12, markerHeight: 12, orient: "auto-start-reverse" }, svg("path", { d: "M0,0 L12,6 L0,12 z", class: "sdg-up-head" }))),
      edges, boxes);
    return root;
  }
  /** Picking, dragging and the arrow keys on a box. */
  function dragBox(g, iri) {
    const pick = () => { state.dpick = iri; state.selected = iri; state.formFor = null; state.dform = null; state.focus = g.id; draw(); };
    g.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") { e.preventDefault(); pick(); return; }
      const d = { ArrowLeft: [-20, 0], ArrowRight: [20, 0], ArrowUp: [0, -20], ArrowDown: [0, 20] }[e.key];
      if (!d) return;
      e.preventDefault();
      const p = state.dpos[iri];
      if (!p) return;
      keptPositions()[iri] = { x: p.x + d[0], y: p.y + d[1] };
      keepPositions();
      state.focus = g.id;
      draw();
    });
    g.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      if (e.target.classList && e.target.classList.contains("sdg-port")) { connectFrom(g, iri, e); return; }
      const root = g.ownerSVGElement;
      const at = (ev) => { const pt = root.createSVGPoint(); pt.x = ev.clientX; pt.y = ev.clientY; return pt.matrixTransform(root.getScreenCTM().inverse()); };
      const start = at(e);
      const p = state.dpos[iri];
      let moved = false;
      g.setPointerCapture(e.pointerId);
      const move = (ev) => {
        const q = at(ev);
        const x = p.x + q.x - start.x, y = p.y + q.y - start.y;
        if (Math.abs(q.x - start.x) + Math.abs(q.y - start.y) > 3) moved = true;
        g.setAttribute("transform", `translate(${x},${y})`);
        state.dkept.pos[iri] = { x, y };
      };
      const up = () => {
        g.removeEventListener("pointermove", move);
        g.removeEventListener("pointerup", up);
        if (moved) { keepPositions(); state.focus = g.id; draw(); } else pick();
      };
      g.addEventListener("pointermove", move);
      g.addEventListener("pointerup", up);
    });
  }
  // ---------- modelling in the diagram (#1229): every change goes into the draft ----------
  /** Whether the diagram can change the shapes: the draft shown, and shapes that can be edited. */
  /** A node shape's name as the draft has it. */
  const named = (s) => value(s, "name", null, s.iri) || title(s);
  const canModel = () => state.view !== "saved" && !!(state.outline.editable || state.outline.bound);
  const DATATYPES = [["string", "Text"], ["integer", "Whole number"], ["decimal", "Decimal number"], ["boolean", "Yes or no"],
    ["date", "Date"], ["dateTime", "Date and time"], ["anyURI", "Web address"]];
  const XSD = "http://www.w3.org/2001/XMLSchema#";
  const looksIri = (t) => /^[a-z][a-z0-9+.-]*:[^\s<>"{}|\\^`]+$/i.test(t);
  /** The namespace most of the shapes' classes are in, to start an IRI typed with. */
  function namespace(near) {
    const s = near && state.outline.shapes.find((x) => x.iri === near);
    const from = (s && s.classes[0]) || (state.outline.shapes.find((x) => x.classes.length) || { classes: [""] }).classes[0];
    return String(from || "").replace(/[^/#]*$/, "");
  }
  /** Says something about the diagram where a screen reader hears it. */
  function note(text) {
    state.dnote = text;
    const out = document.getElementById("shapes-dgm-note");
    if (out) out.textContent = text;
  }
  /** The palette: what can be dragged onto the diagram, or clicked. */
  function palette() {
    const chip = (id, kind, label, title, onclick) => el("button", { type: "button", class: "btn small keep-on shapes-dgm-chip", id, draggable: "true", title, onclick,
      ondragstart: (e) => { e.dataTransfer.setData("text/x-tripletrail-shape-part", kind); e.dataTransfer.effectAllowed = "copy"; } }, "+ ", label);
    return el("span", { class: "shapes-dgm-palette", role: "group", "aria-label": "Add" },
      chip("shapes-dgm-add-shape", "shape", "Node shape", "Drag onto the diagram, or click, to add a node shape for a class",
        () => openForm({ kind: "shape" })),
      chip("shapes-dgm-add-prop", "property", "Property", "Drag onto a box, or pick a box and click, to add a property",
        () => state.dpick ? openForm({ kind: "property", shape: state.dpick }) : note("Pick a box first: the property goes on its node shape.")));
  }
  function openForm(f) {
    state.dform = f;
    state.dnote = "";
    state.focus = "shapes-dgm-form-first";
    draw();
  }
  /** The point of the diagram under a pointer, in its own units. */
  function svgPoint(root, ev) {
    const pt = root.createSVGPoint();
    pt.x = ev.clientX; pt.y = ev.clientY;
    return pt.matrixTransform(root.getScreenCTM().inverse());
  }
  const boxAt = (x, y) => document.elementFromPoint(x, y)?.closest?.(".sdg-box");
  /** Dropping from the palette: a node shape where it lands, a property on the box it lands on. */
  function dropOn(wrap) {
    wrap.addEventListener("dragover", (e) => {
      if ([...e.dataTransfer.types].includes("text/x-tripletrail-shape-part")) { e.preventDefault(); e.dataTransfer.dropEffect = "copy"; }
    });
    wrap.addEventListener("drop", (e) => {
      const kind = e.dataTransfer.getData("text/x-tripletrail-shape-part");
      if (!kind) return;
      e.preventDefault();
      const root = wrap.querySelector("svg");
      if (kind === "shape") {
        const at = root ? svgPoint(root, e) : null;
        openForm({ kind: "shape", at: at ? { x: Math.round(at.x), y: Math.round(at.y) } : null });
        return;
      }
      const box = boxAt(e.clientX, e.clientY);
      if (!box) { note("Drop a property on a box: it goes on that node shape."); return; }
      state.dpick = box.dataset.iri;
      openForm({ kind: "property", shape: box.dataset.iri });
    });
  }
  /** Dragging from a box's dot to another box: a property that links the two. */
  function connectFrom(g, iri, e) {
    e.preventDefault();
    e.stopPropagation();
    const root = g.ownerSVGElement;
    const from = svgPoint(root, e);
    const line = svg("line", { class: "sdg-connecting", x1: from.x, y1: from.y, x2: from.x, y2: from.y });
    root.appendChild(line);
    g.setPointerCapture(e.pointerId);
    const move = (ev) => { const q = svgPoint(root, ev); line.setAttribute("x2", q.x); line.setAttribute("y2", q.y); };
    const up = (ev) => {
      g.removeEventListener("pointermove", move);
      g.removeEventListener("pointerup", up);
      line.remove();
      const box = boxAt(ev.clientX, ev.clientY);
      if (!box) { note("Drop the line on another box to link them."); return; }
      state.dpick = iri;
      state.selected = iri;
      openForm({ kind: "property", shape: iri, target: box.dataset.iri });
    };
    g.addEventListener("pointermove", move);
    g.addEventListener("pointerup", up);
  }
  /** Changes of the draft about a shape (and one of its properties) taken out, with what made them. */
  function forget(shape, path) {
    for (const [k, c] of [...state.changes]) if (c.shape === shape && (path === undefined || c.path === path)) state.changes.delete(k);
    state.newProps = state.newProps.filter((x) => !(x.shape === shape && (path === undefined || x.path === path)));
  }
  function addShape(iri, cls, name, at) {
    if (state.outline.shapes.some((x) => x.iri === iri)) return "There is a node shape " + iri + " already.";
    remember();
    state.newShapes = state.newShapes.filter((x) => !(x.iri === iri && x.delete));
    state.newShapes.push({ iri, ...(cls ? { targetClass: cls } : {}), ...(name ? { name } : {}) });
    if (at) { keptPositions()[iri] = at; keepPositions(); }
    afterModel(iri, (name || short(iri)) + " added to the draft.");
    return null;
  }
  function addProperty(shape, path, name, kind) {
    const s = state.outline.shapes.find((x) => x.iri === shape);
    if (!s) return "No node shape " + shape + ".";
    if (s.properties.some((p) => p.path === path)) return named(s) + " has a property " + short(path) + " already.";
    remember();
    state.newProps = state.newProps.filter((x) => !(x.shape === shape && x.path === path && x.delete));
    state.newProps.push({ shape, path, ...(name ? { name } : {}), ...kind });
    state.formFor = path;
    state.inspect = null;
    afterModel(shape, (name || short(path)) + " added to " + named(s) + " in the draft.");
    return null;
  }
  /** Whether a node shape can be deleted here: one the draft made, or one of the own set's own. */
  const deletable = (s) => s.drafted || (s.layer === "own" && !s.refines);
  function deleteShape(s) {
    const was = named(s);
    remember();
    forget(s.iri);
    if (s.drafted) state.newShapes = state.newShapes.filter((x) => x.iri !== s.iri);
    else state.newShapes.push({ iri: s.iri, delete: true, name: was });
    delete keptPositions()[s.iri];
    keepPositions();
    state.dpick = null;
    state.formFor = null;
    afterModel(null, was + " deleted in the draft.");
  }
  function deleteProperty(s, p) {
    remember();
    forget(s.iri, p.path);
    if (!p.drafted) state.newProps.push({ shape: s.iri, path: p.path, delete: true, name: propName(p) });
    if (state.formFor === p.path) state.formFor = null;
    afterModel(s.iri, propName(p) + " deleted from " + named(s) + " in the draft.");
  }
  function afterModel(pick, text) {
    reshape();
    state.dform = null;
    state.dpick = pick;
    if (pick) state.selected = pick;
    state.focus = pick ? "shapes-dgm-name" : null;
    changed();
    note(text);
    draw();
  }
  /** The form that adds a node shape or a property, beside the diagram. */
  function diagramForm(m) {
    const f = state.dform;
    const err = el("p", { class: "error small", role: "alert", id: "shapes-dgm-form-error" });
    const field = (label, control) => el("label", { class: "small shapes-dgm-field" }, label, control);
    const cancel = el("button", { type: "button", class: "btn small", onclick: () => { state.dform = null; draw(); } }, "Cancel");
    if (f.kind === "shape") {
      const cls = el("input", { type: "url", id: "shapes-dgm-form-first", value: namespace(state.dpick), placeholder: "https://example.org/ns#Signal", required: true, spellcheck: "false" });
      const name = el("input", { type: "text", id: "shapes-dgm-form-name", placeholder: "Signal" });
      const iri = el("input", { type: "url", id: "shapes-dgm-form-iri", spellcheck: "false" });
      let typed = false;
      iri.addEventListener("input", () => { typed = true; });
      cls.addEventListener("input", () => { if (!typed) iri.value = cls.value ? cls.value + "Shape" : ""; });
      const submit = (e) => {
        e.preventDefault();
        const c = cls.value.trim(), i = iri.value.trim() || (c ? c + "Shape" : "");
        if (!looksIri(c)) { err.textContent = "Give the class as a full IRI, such as https://example.org/ns#Signal."; cls.focus(); return; }
        if (!looksIri(i)) { err.textContent = "The node shape's IRI is not an IRI."; iri.focus(); return; }
        const fail = addShape(i, c, name.value.trim(), f.at);
        if (fail) { err.textContent = fail; iri.focus(); }
      };
      return el("form", { class: "shapes-dgm-picked shapes-dgm-form", "aria-label": "Add a node shape", onsubmit: submit },
        el("h4", {}, "Add a node shape"),
        field("Class it describes", cls), field("Name", name),
        field("Node shape IRI (empty: the class + Shape)", iri),
        err, el("div", { class: "shapes-dgm-buttons" }, el("button", { type: "submit", class: "btn small primary", id: "shapes-dgm-form-add" }, "Add"), cancel));
    }
    const s = state.outline.shapes.find((x) => x.iri === f.shape);
    if (!s) { state.dform = null; return null; }
    const path = el("input", { type: "url", id: "shapes-dgm-form-first", value: namespace(s.iri), required: true, spellcheck: "false" });
    const name = el("input", { type: "text", id: "shapes-dgm-form-name" });
    const values = el("select", { id: "shapes-dgm-form-values" },
      el("optgroup", { label: "A value" }, DATATYPES.map(([d, label]) => el("option", { value: "datatype " + XSD + d }, label))),
      el("optgroup", { label: "A link to" }, m.shapes.map((o) => el("option", { value: "node " + o.iri, selected: o.iri === f.target }, o.name))));
    const submit = (e) => {
      e.preventDefault();
      const p = path.value.trim();
      if (!looksIri(p)) { err.textContent = "Give the property as a full IRI, such as https://example.org/ns#aspect."; path.focus(); return; }
      let [k, v] = values.value.split(" ");
      // The records of the target's class, so that a value of another kind does not conform
      // (#2207); the node shape itself when it has no class, or another shape has that class too.
      if (k === "node") {
        const { classes } = m.shapes.find((o) => o.iri === v);
        const only = classes.find((c) => m.shapes.every((o) => o.iri === v || !o.classes.includes(c)));
        if (only) [k, v] = ["class", only];
      }
      const fail = addProperty(s.iri, p, name.value.trim(), { [k]: v });
      if (fail) { err.textContent = fail; path.focus(); }
    };
    const target = f.target && m.shapes.find((o) => o.iri === f.target);
    return el("form", { class: "shapes-dgm-picked shapes-dgm-form", "aria-label": target ? "Link " + named(s) + " to " + target.name : "Add a property to " + named(s), onsubmit: submit },
      el("h4", {}, target ? "Link " + named(s) + " to " + target.name : "Add a property to " + named(s)),
      field("Property (its IRI)", path), field("Name", name), field("Values", values),
      el("p", { class: "muted small" }, "How many values, and the rest, are set on the property once it is added."),
      homeOf(s.iri) ? el("p", { class: "muted small", id: "shapes-dgm-form-home" }, addsTo(s.iri) ? "Save writes it to the data, " + homes(s) + ", with the shape."
        : "Save writes it to the dataset's own set, over the shape in the data" + (homeOf(s.iri).editable ? ", as chosen on the shape's Properties tab." : ", which can't be changed there: " + homeOf(s.iri).reason + ".")) : null,
      err, el("div", { class: "shapes-dgm-buttons" }, el("button", { type: "submit", class: "btn small primary", id: "shapes-dgm-form-add" }, target ? "Link" : "Add"), cancel));
  }
  /** The box picked: its name, classes, properties and links, what can be changed, and the way to its page. */
  function diagramPicked(m, s) {
    const name = (iri) => (m.shapes.find((x) => x.iri === iri) || {}).name || short(iri);
    const incoming = m.shapes.flatMap((o) => o.links.filter((l) => l.target === s.iri).map((l) => [o, l]));
    const open = () => { state.mode = "browse"; state.selected = s.iri; state.tab = "overview"; draw(); };
    const row = state.outline.shapes.find((x) => x.iri === s.iri);
    const can = canModel() && row;
    const prop = can && state.formFor ? row.properties.find((p) => p.path === state.formFor) : null;
    const propsDeletable = row && (row.drafted || (row.layer === "own" && !row.refines));
    const items = row ? row.properties.map((p) => {
      const a = s.attributes.find((x) => x.path === p.path), l = s.links.find((x) => x.path === p.path);
      const text = l ? "→ " + name(l.target) + " · " + l.name + " · " + l.multiplicity : a ? a.name + (a.kind ? " : " + a.kind : "") + " [" + a.multiplicity + "]" : propName(p);
      return el("li", { class: state.formFor === p.path ? "on" : null },
        can ? el("button", { type: "button", class: "link", title: "Edit the property", "aria-pressed": String(state.formFor === p.path),
          onclick: () => { state.selected = s.iri; state.formFor = state.formFor === p.path ? null : p.path; state.inspect = null; draw(); } }, text) : text,
        can && (propsDeletable || p.drafted) ? el("button", { type: "button", class: "btn small shapes-dgm-del", "aria-label": "Delete the property " + propName(p),
          onclick: () => deleteProperty(row, p) }, "✕") : null);
    }) : [];
    return el("aside", { class: "shapes-dgm-picked" + (prop ? " wide" : ""), "aria-label": "Picked node shape" },
      el("div", { class: "muted small" }, "Node shape"),
      can ? el("label", { class: "small shapes-dgm-field" }, "Name",
        el("input", { type: "text", id: "shapes-dgm-name", value: s.name, onchange: (e) => {
          const v = e.target.value.trim();
          set(null, "name", v || null, s.iri);
          reshape();
          note("Renamed to " + (v || short(s.iri)) + " in the draft.");
          state.focus = "shapes-dgm-name";
          draw();
        } })) : el("h4", {}, s.name),
      el("p", { class: "small" }, s.classes.map(short).join(", ") || "no target class", " · ", s.layer, s.instances != null ? " · " + ui.fmtNum(s.instances) + " instances" : ""),
      parentsLine(m, s.iri),
      el("h5", {}, "Properties"),
      items.length ? el("ul", { class: "small shapes-dgm-props" }, items) : el("p", { class: "muted small" }, "None yet."),
      incoming.length ? el("ul", { class: "small" }, incoming.map(([o, l]) => el("li", {}, "← ", o.name, " · ", l.name, " · ", l.multiplicity))) : null,
      prop ? inspector(row, prop) : null,
      can ? el("div", { class: "shapes-dgm-buttons" },
        el("button", { type: "button", class: "btn small", id: "shapes-dgm-prop", onclick: () => openForm({ kind: "property", shape: s.iri }) }, "Add a property"),
        el("button", { type: "button", class: "btn small", id: "shapes-dgm-link", onclick: () => openForm({ kind: "property", shape: s.iri, target: (m.shapes.find((o) => o.iri !== s.iri) || s).iri }) }, "Link to…")) : null,
      el("div", { class: "shapes-dgm-buttons" },
        el("button", { type: "button", class: "btn small keep-on", onclick: open }, "Open the shape's page"),
        can ? el("button", { type: "button", class: "btn small danger", id: "shapes-dgm-delete", disabled: !deletable(row),
          title: deletable(row) ? "Delete this node shape in the draft" : "It comes from " + (row.refines ? "a shape it refines" : row.layer === "pack" ? "the shape pack" : "the data") + ": hide it from the readers on its page instead",
          onclick: () => deleteShape(row) }, "Delete") : null,
        el("button", { type: "button", class: "btn small keep-on", onclick: () => { state.dpick = null; state.formFor = null; draw(); } }, "Close")));
  }
  /** The diagram as an SVG file, with its styles in it. */
  function svgText() {
    const svgEl = page().querySelector(".shapes-dgm-svg");
    if (!svgEl) return "";
    const copy = svgEl.cloneNode(true);
    copy.removeAttribute("width");
    copy.removeAttribute("height");
    const vb = svgEl.viewBox.baseVal;
    copy.setAttribute("width", vb.width);
    copy.setAttribute("height", vb.height);
    copy.insertBefore(svg("style", {}, DIAGRAM_CSS), copy.firstChild);
    return new XMLSerializer().serializeToString(copy);
  }
  const DIAGRAM_CSS = ".sdg-box rect{fill:#fff;stroke:#9fb0c3;stroke-width:1.2}.sdg-box.own rect{stroke:#0563bb}.sdg-box.generated rect{stroke-dasharray:4 3}" +
    "text{font-family:system-ui,sans-serif;fill:#1c2633}.sdg-name{font-weight:600;font-size:13px}.sdg-meta{font-size:10px;fill:#6a7380}" +
    ".sdg-attr{font-family:ui-monospace,monospace;font-size:11px}.sdg-rule{stroke:#dfe5ec}.sdg-edge line{stroke:#56606c;stroke-width:1.3}" +
    ".sdg-edge text{font-size:10px;fill:#56606c;font-family:ui-monospace,monospace}.sdg-head{fill:#56606c}.sdg-up-head{fill:#fff;stroke:#56606c}";
  const fileName = (ext) => "shapes-" + state.ds + "." + ext;
  function exportSvg() {
    download(fileName("svg"), svgText());
  }
  function exportPng() {
    const text = svgText();
    const vb = page().querySelector(".shapes-dgm-svg").viewBox.baseVal;
    const img = new Image();
    img.onload = () => {
      const scale = 2;
      const canvas = document.createElement("canvas");
      canvas.width = Math.ceil(vb.width * scale);
      canvas.height = Math.ceil(vb.height * scale);
      const g = canvas.getContext("2d");
      g.fillStyle = "#fff";
      g.fillRect(0, 0, canvas.width, canvas.height);
      g.scale(scale, scale);
      g.drawImage(img, 0, 0);
      canvas.toBlob((blob) => {
        const a = document.createElement("a");
        a.href = URL.createObjectURL(blob);
        a.download = fileName("png");
        a.click();
        setTimeout(() => URL.revokeObjectURL(a.href), 1000);
      }, "image/png");
    };
    img.onerror = () => ui.fail(new Error("The diagram could not be drawn as a PNG"));
    img.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(text);
  }
  /** The Mermaid text under the drawing, when it is open: of the diagram as it now is (#1837). */
  function showMermaid(m) {
    fill(page().querySelector("#shapes-dgm-out"), state.dmermaid ? mermaidText(m) : null);
  }
  function mermaidText(m) {
    const text = Dgm.mermaid(m);
    return el("details", { open: true, class: "shapes-file", ontoggle: (e) => { if (e.target.isConnected) state.dmermaid = e.target.open; } },
      el("summary", {}, "Mermaid classDiagram ", ui.copyButton(text), " ",
        el("button", { type: "button", class: "btn small keep-on", onclick: () => download(fileName("mmd"), text) }, "Download")),
      el("pre", { class: "small", id: "shapes-dgm-mermaid-text" }, text),
      el("p", { class: "muted small" }, "The same as ", el("code", {}, "GET …/shapes/diagram?format=mermaid"), ", with the draft's changes and the filters above."));
  }

  // ---------- Changes (#1228): the draft reviewed, then made live ----------
  const Changes = window.TripleTrailShapesChanges;
  /** The form's name of a setting or a constraint. */
  function nameOf(kind, name) {
    const lists = kind === "constraint" ? ["propertyConstraints", "nodeConstraints"] : kind === "setting" ? ["property", "node"] : [];
    for (const l of lists) {
      const f = ((state.form && state.form[l]) || []).find((x) => (x.setting || x.constraint) === name);
      if (f && f.label) return f.label;
    }
    return name;
  }
  /** Opens where a change was made: the shape's Properties, at the property shape's settings. */
  function goTo(r) {
    // A node shape deleted has no page: the diagram it went from (#1229).
    if (r.kind === "Removed" && r.what === "Node shape") { state.mode = "diagram"; state.dpick = null; draw(); return; }
    state.mode = "browse";
    if (r.shape) state.selected = r.shape;
    state.tab = "properties";
    state.formFor = r.shape ? r.path ?? "" : null;
    state.inspect = null;
    draw();
  }
  // ---------- the saved changes (#1349): who changed what, when, newest first ----------
  /** A field's name on the form, from its predicate: a constraint's, else a setting's. */
  const fieldName = (iri) => {
    const n = short(iri);
    const c = nameOf("constraint", n);
    return c !== n ? c : nameOf("setting", n);
  };
  const shapeName = (iri) => {
    const sh = state.outline.shapes.find((x) => x.iri === iri);
    return sh ? title(sh) : short(iri);
  };
  /** Opens a shape's History tab on Browse. */
  function openHistory(iri) {
    state.mode = "browse";
    state.selected = iri;
    state.tab = "history";
    state.focus = "shapes-tab-history";
    draw();
  }
  /**
   * The saved changes as a table, newest first, `PAGE` at a time with "Show older": of one
   * shape (and its property shapes) when `shape` is given, else of the whole set, where each
   * shape opens its own history. Loading, empty and error each say so.
   */
  function historyTable(shape, id) {
    const PAGE = 20;
    const out = el("div", { class: "shapes-history", id, "aria-live": "polite", "aria-busy": "true" }, el("p", { class: "muted" }, "Loading the history…"));
    const tbody = el("tbody", {});
    const head = ["When", "Who", "What", ...(shape ? [] : ["Shape"]), "Change", "Before", "After"];
    const table = el("div", { class: "table-wrap" }, el("table", { class: "grid shapes-history-table" },
      el("caption", { class: "visually-hidden" }, shape ? "Saved changes to " + shapeName(shape) + ", newest first" : "Saved changes to the shapes, newest first"),
      el("thead", {}, el("tr", {}, head.map((h) => el("th", { scope: "col" }, h)))), tbody));
    const more = el("button", { type: "button", class: "btn small", id: id + "-more" }, "Show older changes");
    const tag = (k) => el("span", { class: "shapes-change-kind " + k.toLowerCase() }, k);
    const add = (e) => {
      const rows = Changes.historyRows(e, { title: shapeName, label: fieldName });
      const when = e.at ? new Date(e.at) : null;
      const what = [Changes.historyWhat(e), e.version != null ? ", version " + e.version : "", e.truncated ? " (only the first changes are kept)" : ""].join("");
      const first = [
        el("td", { rowspan: String(Math.max(rows.length, 1)) }, when ? el("time", { datetime: e.at, title: e.at }, when.toLocaleString()) : "—"),
        el("td", { rowspan: String(Math.max(rows.length, 1)) }, e.by ? el("span", { title: e.by }, short(e.by)) : el("span", { class: "muted" }, "unknown")),
        el("td", { rowspan: String(Math.max(rows.length, 1)) }, what, e.note ? el("div", { class: "shapes-history-note" }, "“", e.note, "”") : null),
      ];
      if (!rows.length) {
        tbody.append(el("tr", { "data-seq": String(e.seq) }, first, el("td", { colspan: String(head.length - 3), class: "muted" }, "Nothing changed")));
        return;
      }
      rows.forEach((r, i) => tbody.append(el("tr", { "data-seq": String(e.seq) }, i ? null : first,
        shape ? null : el("th", { scope: "row" }, r.shape ? el("button", { type: "button", class: "link", title: "The history of this shape", onclick: () => openHistory(r.shape) }, r.item) : r.item),
        el("td", {}, tag(r.kind), " ", shape ? el("span", {}, r.item === shapeName(shape) ? "" : r.item + ": ") : null, r.what),
        el("td", {}, r.before && r.before !== "none" ? el("s", { class: "muted" }, r.before) : el("span", { class: "muted" }, "none")),
        el("td", {}, r.turtle ? el("details", { class: "shapes-history-turtle" }, el("summary", {}, r.kind === "Removed" ? "Turtle it had" : "Turtle"), el("pre", { class: "small" }, r.turtle))
          : r.after && r.after !== "none" ? el("b", {}, r.after) : el("span", { class: "muted" }, "none")))));
    };
    const load = async (before) => {
      out.setAttribute("aria-busy", "true");
      try {
        const params = { limit: String(PAGE) };
        if (shape) params.shape = shape;
        if (before != null) params.before = String(before);
        const r = await ui.api("GET", base(state.ds) + "/history", { params });
        r.changes.forEach(add);
        if (before == null) {
          fill(out, r.changes.length ? table : el("p", { class: "muted shapes-history-empty" }, shape
            ? "No saved changes to this shape yet. Changes are kept from the first save on this version of TripleTrail."
            : "No saved changes yet. Changes are kept from the first save on this version of TripleTrail."));
        }
        const last = r.changes.length ? r.changes[r.changes.length - 1].seq : null;
        if (r.more && last != null) {
          more.onclick = () => { more.remove(); load(last); };
          out.append(more);
        }
      } catch (e) {
        if (before == null) fill(out, el("p", { class: "error", role: "alert" }, "The history could not be read: ", e.message));
        else out.append(el("p", { class: "error", role: "alert" }, "Older changes could not be read: ", e.message));
      } finally { out.setAttribute("aria-busy", "false"); }
    };
    load(null);
    return out;
  }
  function historyTab(s) {
    return el("div", {},
      el("p", { class: "muted small" }, "Who saved what on this shape and its properties, and when, newest first. ",
        el("button", { type: "button", class: "link", onclick: () => { state.mode = "changes"; draw(); } }, "All saved changes")),
      historyTable(s.iri, "shapes-history"));
  }
  function changesView() {
    const o = state.outline;
    const rows = Changes ? Changes.summarize(toDraft(), o.shapes, { label: nameOf, title: (x) => value(x, "name", null, x.iri) || title(x), groupName, newGroups: state.newGroups }) : [];
    const n = pending();
    const s = current();
    const tag = (k) => el("span", { class: "shapes-change-kind " + k.toLowerCase() }, k);
    const summary = rows.length ? el("div", { class: "table-wrap" }, el("table", { class: "grid shapes-changes-table" },
      el("caption", { class: "visually-hidden" }, "What the draft changes"),
      el("thead", {}, el("tr", {}, ["Change", "Item", "What", "Before", "After"].map((h) => el("th", { scope: "col" }, h)))),
      el("tbody", {}, rows.map((r) => el("tr", {},
        el("td", {}, tag(r.kind)),
        el("th", { scope: "row" }, el("button", { type: "button", class: "link", title: "Open where it was changed", onclick: () => goTo(r) }, r.item)),
        el("td", {}, r.what),
        el("td", {}, r.before ? el("s", { class: "muted" }, r.before) : null),
        el("td", {}, el("b", {}, r.after)))))))
      : el("p", { class: "muted" }, n ? "The changes put the saved values back: saving changes nothing." : "No unsaved changes. Change a shape on Browse or Table, and it shows here.");
    const card = (id, head, text, onclick, off) => el("button", { type: "button", class: "shapes-preview-card", id, disabled: !n || !!off, onclick },
      el("b", {}, head, " ↗"), el("span", { class: "muted small" }, text));
    const forShape = s && s.classes.length ? title(s) : null;
    return el("div", { class: "shapes-changes" },
      el("h3", { id: "shapes-changes-title", tabindex: "-1" }, "What the draft changes"),
      el("p", { class: "muted" }, n ? `${rows.length} item${rows.length === 1 ? "" : "s"} differ${rows.length === 1 ? "s" : ""}` +
        (Changes ? ` in ${Changes.shapesTouched(rows)} shape${Changes.shapesTouched(rows) === 1 ? "" : "s"}` : "") +
        (o.version != null ? ` from version ${o.version}` : "") + ". Nothing here is live until it is saved." : ""),
      el("div", { class: "shapes-changes-grid" },
        el("div", { class: "shapes-changes-main" },
          summary,
          el("h4", {}, "See it as the readers will"),
          el("div", { class: "shapes-preview-cards" },
            card("shapes-map", "Map", "The dataset's map drawn with the draft, in a new tab.", previewOnMap),
            card("shapes-describe", "Describe page", forShape ? "One " + forShape + " with the draft." : "Pick a shape with a class on Browse first.", previewDescribe, !forShape),
            card("shapes-search", "Search", forShape ? "Search on " + forShape + " with the draft." : "Search with the draft.", previewSearch),
            card("shapes-api", "REST API", "The API's documentation with the draft.", previewApi)),
          el("div", { id: "shapes-out" }),
          el("h4", { id: "shapes-saved-title" }, "Saved changes"),
          historyTable(null, "shapes-saved")),
        el("aside", { class: "shapes-changes-side" },
          el("section", { class: "card shapes-changes-box" },
            el("h4", {}, "Validation"),
            el("p", { class: "muted small" }, "Validates the data with the shapes as saved and as the draft makes them, saving nothing, and shows what changes."),
            el("button", { type: "button", class: "btn", id: "shapes-validate", onclick: () => validate(false) }, "Validate before and after"),
            s ? el("button", { type: "button", class: "btn", id: "shapes-validate-shape", onclick: () => validate(true),
              title: "Validate the data with this node shape only, saving nothing" }, "Only " + title(s)) : null,
            dataChoice()),
          el("section", { class: "card shapes-changes-box" },
            el("h4", {}, "Make it live"),
            o.editable ? el("label", { for: "shapes-note", class: "small" }, "Note (optional)") : null,
            o.editable ? el("input", { type: "text", id: "shapes-note", maxlength: "500", value: state.note || "", placeholder: "Why, for the history",
              oninput: (e) => { state.note = e.target.value; } }) : null,
            canSave() ? el("button", { type: "button", class: "btn primary", id: "shapes-save", disabled: !savable(), onclick: save }, saveText()) : null,
            proposing() ? el("button", { type: "button", class: "btn", id: "shapes-propose", disabled: !n, onclick: proposeForm }, "Propose as a pull request…") : null,
            el("button", { type: "button", class: "btn", id: "shapes-preview", disabled: !n, onclick: preview }, "Export Turtle"),
            el("button", { type: "button", class: "btn danger", id: "shapes-discard", disabled: !n, onclick: discard }, "Discard the draft"),
            refusal(),
            split().graph.size ? el("p", { class: "muted small", id: "shapes-to-graphs" },
              "Changes of shapes in the data are written to their graphs, which keep no versions: there is no undo.") : null,
            el("p", { class: "muted small" }, o.editable ? "Saving writes the dataset's own set as a new version." :
              o.bound ? "The shapes come from " + o.bound + ": propose or export the changes there." : "This dataset can't keep shapes: export the changes as Turtle.")))));
  }
  // ---------- Properties (#1225) with the reader lens (#1226): "Seen by" ----------
  const Lens = window.TripleTrailShapesLens;
  const LENSES = [["all", "All readers"], ...Lens.READERS];
  const C_WORDS = ["in", "datatype", "class", "node", "nodeKind", "minCount", "maxCount", "severity"];
  /** A property's constraints as the draft makes them. */
  const cDraft = (p) => Object.fromEntries(C_WORDS.map((n) => [n, cValue(p, p.path, { constraint: n })]).filter(([, v]) => given(v)));
  /** `get(setting)` for the lens: the settings and, as words, the constraints, as the draft makes them. */
  const getter = (p) => (setting) => setting === "values" ? Lens.values(cDraft(p)) : setting === "count" ? Lens.count(cDraft(p))
    : setting === "severity" ? cValue(p, p.path, { constraint: "severity" }) : value(p, setting, p.path);
  const groupName = (iri) => { const g = groupList().find((x) => x.iri === iri); return g ? groupLabel(g) : short(iri); };
  const propName = (p) => value(p, "name", p.path) || short(p.path);
  /** The property's button: it opens the property in the inspector, every reader's part open. */
  const propButton = (p) => el("button", { type: "button", class: "link", "aria-expanded": state.formFor === p.path ? "true" : "false",
    title: "All settings of " + p.path, onclick: () => inspect(state.formFor === p.path && !state.inspect ? null : p.path, null) }, short(p.path));
  function inspect(path, reader) {
    state.formFor = path;
    state.inspect = reader;
    draw();
  }
  function pickLens(k) {
    state.lens = k;
    state.inspect = null;
    state.focus = "shapes-lens-" + k;
    draw();
  }
  /** "Seen by": All readers, or one reader. */
  function lensSwitch(s) {
    const nodeReaders = readersOf(s);
    const bar = el("div", { role: "radiogroup", "aria-label": "Seen by", class: "shapes-lens-switch" },
      LENSES.map(([k, label]) => el("button", { type: "button", role: "radio", id: "shapes-lens-" + k, "aria-checked": String(state.lens === k),
        tabindex: state.lens === k ? "0" : "-1", class: k === "all" || nodeReaders.includes(k) ? null : "off",
        title: k === "all" || nodeReaders.includes(k) ? null : title(s) + " is not read by " + label, onclick: () => pickLens(k) }, label)));
    bar.addEventListener("keydown", (e) => {
      const i = LENSES.findIndex(([k]) => k === state.lens);
      const to = { ArrowRight: i + 1, ArrowDown: i + 1, ArrowLeft: i - 1, ArrowUp: i - 1, Home: 0, End: LENSES.length - 1 }[e.key];
      if (to == null) return;
      e.preventDefault();
      pickLens(LENSES[(to + LENSES.length) % LENSES.length][0]);
    });
    return el("div", { class: "shapes-lens-bar" }, el("span", { class: "muted", "aria-hidden": "true" }, "Seen by"), bar,
      el("span", { class: "muted small" }, state.lens === "all" ? "Every reader in one table: the shape is shared by all of them."
        : Lens.label(state.lens) + "'s settings for this shape, with a preview."));
  }
  /** Arrow keys, Home and End move between the grid's buttons; one of them is in the Tab order. */
  function gridNav(table) {
    const cells = () => [...table.rows].map((r) => [...r.querySelectorAll("button, input")]).filter((r) => r.length);
    const all = cells().flat();
    if (all.length) (all.find((b) => b.closest("tbody")) || all[0]).tabIndex = 0;
    table.addEventListener("keydown", (e) => {
      const grid = cells();
      const y = grid.findIndex((r) => r.includes(e.target));
      if (y < 0) return;
      const x = grid[y].indexOf(e.target);
      const [ny, nx] = { ArrowDown: [y + 1, x], ArrowUp: [y - 1, x], ArrowRight: [y, x + 1], ArrowLeft: [y, x - 1],
        Home: [y, 0], End: [y, grid[y].length - 1] }[e.key] || [];
      if (ny == null || !grid[ny]) return;
      const to = grid[ny][Math.max(0, Math.min(nx, grid[ny].length - 1))];
      if (!to) return;
      e.preventDefault();
      for (const b of grid.flat()) b.tabIndex = -1;
      to.tabIndex = 0;
      to.focus();
    });
    return table;
  }
  /** All readers: property × reader, each cell how that reader uses the property. */
  function matrix(s) {
    const nodeReaders = readersOf(s);
    const rows = s.properties.map((p) => {
      const get = getter(p);
      return el("tr", { class: state.formFor === p.path ? "chosen" : null },
        el("th", { scope: "row", title: p.path }, propButton(p)),
        el("td", {}, get("values")), el("td", { class: "nowrap" }, get("count")),
        Lens.READERS.map(([r, label]) => {
          const text = Lens.cell(r, get, nodeReaders, groupName);
          return el("td", { class: text === "–" ? "muted" : null }, el("button", { type: "button", class: "link shapes-cell", tabindex: "-1",
            "aria-label": `${label} of ${short(p.path)}: ${text === "–" ? "left out" : text}`, onclick: () => inspect(p.path, r) }, text));
        }));
    });
    return el("div", { class: "table-wrap shapes-matrix-wrap", id: "shapes-lens-view" }, gridNav(el("table", { class: "grid shapes-table shapes-matrix" },
      el("caption", { class: "visually-hidden" }, "How each reader uses the property shapes of " + title(s)),
      el("thead", {}, el("tr", {}, el("th", { scope: "col" }, "Property"), el("th", { scope: "col" }, "Values"), el("th", { scope: "col" }, "Count"),
        Lens.READERS.map(([r, label]) => el("th", { scope: "col", class: nodeReaders.includes(r) ? null : "muted" },
          el("button", { type: "button", class: "link", tabindex: "-1", title: "Open the " + label + " lens", onclick: () => pickLens(r) }, label))))),
      el("tbody", {}, rows))));
  }
  /** Whether `reader` reads the property, as a checkbox: unticked puts it in Hidden from. */
  function readBox(p, r, nodeReaders, id) {
    const editable = canEdit(state.selected, p.path);
    const hidden = value(p, "hiddenFrom", p.path);
    return el("input", { type: "checkbox", id, checked: Lens.reads(r, getter(p), nodeReaders),
      disabled: !editable || !nodeReaders.includes(r) || value(p, "deactivated", p.path) === true,
      // In the table it says which property; in the inspector its label does.
      "aria-label": id.startsWith("shapes-reads-") ? `${Lens.label(r)} reads ${short(p.path)}` : null, onchange: (e) => {
        const now = new Set(Array.isArray(hidden) ? hidden : []);
        if (e.target.checked) now.delete(r); else now.add(r);
        state.focus = id;
        set(p.path, "hiddenFrom", Lens.READERS.map(([k]) => k).filter((k) => now.has(k)));
        draw();
      } });
  }
  /** One reader: its node settings, its columns, "Also read by". */
  function readerView(s, r) {
    const nodeReaders = readersOf(s);
    const label = Lens.label(r);
    const words = (get, k) => {
      const v = k === "group" ? (get("group") ? groupName(get("group")) : "") : k === "values" || k === "count" ? get(k) : Lens.words(get(k));
      return v === "" ? el("span", { class: "muted" }, "–") : v;
    };
    const rows = s.properties.map((p, i) => {
      const get = getter(p);
      const on = Lens.reads(r, get, nodeReaders);
      return el("tr", { class: [on ? null : "off", state.formFor === p.path ? "chosen" : null].filter(Boolean).join(" ") || null },
        el("th", { scope: "row", title: p.path }, propButton(p)),
        el("td", { class: "center" }, readBox(p, r, nodeReaders, "shapes-reads-" + i)),
        Lens.COLUMNS[r].map(([, k]) => el("td", {}, words(get, k))),
        el("td", { class: "muted small" }, Lens.alsoReadBy(r, Lens.readersOf(get, nodeReaders))));
    });
    return el("div", { class: "table-wrap shapes-matrix-wrap", id: "shapes-lens-view" }, gridNav(el("table", { class: "grid shapes-table shapes-lens-table" },
      el("caption", { class: "visually-hidden" }, label + "'s settings of the property shapes of " + title(s)),
      el("thead", {}, el("tr", {}, ["Property", "Read", ...Lens.COLUMNS[r].map(([h]) => h), "Also read by"].map((h) => el("th", { scope: "col" }, h)))),
      el("tbody", {}, rows))));
  }
  /** The node shape's settings of one reader, above its table. */
  function readerNode(s, r) {
    const nodeReaders = readersOf(s);
    const spec = ((state.form && state.form.node) || []).filter((f) => (Lens.NODE_SETTINGS[r] || []).includes(f.setting));
    return el("div", {},
      nodeReaders.includes(r) ? null : el("p", { class: "shapes-lens-note" }, title(s), " is not read by ", Lens.label(r),
        ": its Hidden from or Only for leaves it out, so no property is either."),
      spec.length ? el("fieldset", { class: "shapes-form shapes-lens-node" }, el("legend", {}, Lens.label(r) + " settings of " + title(s)),
        fieldsOf(s, null, spec, "shapes-l-")) : null);
  }
  /** The property in the inspector: the data, read by every reader, apart from each reader's part. */
  function inspector(s, p) {
    const nodeReaders = readersOf(s);
    const get = getter(p);
    const readers = Lens.readersOf(get, nodeReaders);
    const spec = ((state.form && state.form.property) || []).filter((f) => f.setting !== "hiddenFrom");
    const mine = (r) => spec.filter((f) => Lens.owner(f.setting) === r);
    const open = state.inspect || (state.lens !== "all" ? state.lens : null);
    return el("section", { class: "shapes-inspector", "aria-label": "Property shape " + short(p.path) },
      el("div", { class: "shapes-insp-head" },
        el("div", {}, el("div", { class: "muted small" }, "Property shape"), el("h4", {}, propName(p)), el("code", { class: "small" }, p.path)),
        el("button", { type: "button", class: "btn small", "aria-label": "Close the property shape", onclick: () => inspect(null, null) }, "✕")),
      el("section", { class: "shapes-insp-part" },
        el("h5", {}, "The data · every reader"),
        el("p", { class: "small" }, get("values"), " · ", get("count")),
        state.form ? el("div", { class: "shapes-form" }, fieldsOf(p, p.path, mine(""))) : el("p", { class: "muted small" }, "Loading the form…"),
        constraintBlock(p, p.path),
        el("p", { class: "shapes-lens-note small" }, readers.length ? "A change to the data part reaches every reader of the property: " +
          readers.map(Lens.label).join(", ") + "." : "No reader reads the property now.")),
      Lens.READERS.map(([r, label]) => {
        const own = mine(r);
        return el("details", { class: "shapes-insp-part", "data-reader": r, open: open === r || (open == null && own.length > 0) ? "" : null },
          el("summary", {}, el("b", {}, label), " ", el("span", { class: "muted small" }, "· " + Lens.cell(r, get, nodeReaders, groupName).replace("–", "left out"))),
          el("label", { class: "small shapes-insp-read" }, readBox(p, r, nodeReaders, "shapes-read-" + r), " Read by " + label),
          nodeReaders.includes(r) ? null : el("p", { class: "muted small" }, title(s) + " is not read by " + label + "."),
          Lens.NOTES[r] ? el("p", { class: "muted small" }, Lens.NOTES[r]) : null,
          own.length ? el("div", { class: "shapes-form" }, fieldsOf(p, p.path, own)) : null);
      }));
  }
  // ---------- the preview of one reader (#1226): one record as the reader shows it, with the draft ----------
  /** A geometry as a word, by its WKT's type ("a line"), as the map draws it rather than its text (#1306). */
  function geometryWord(wkt) {
    const type = (/^\s*(?:<[^>]*>\s*)?([A-Za-z]+)/.exec(wkt) || [])[1];
    const words = { POINT: "a point", LINESTRING: "a line", POLYGON: "a polygon", MULTIPOINT: "points", MULTILINESTRING: "lines",
      MULTIPOLYGON: "polygons", GEOMETRYCOLLECTION: "a collection of geometries" };
    return (type && words[type.toUpperCase()]) || "a geometry";
  }
  /** One record of the shape's class: its values by predicate, fetched once per shape. */
  function sample(s, then) {
    if (state.sample && state.sample.iri === s.iri) return state.sample;
    const cls = s.classes[0];
    state.sample = { iri: s.iri, values: null, subject: null };
    if (!cls) { state.sample.values = new Map(); return state.sample; }
    // A geometry node's WKT too, so that the preview names the geometry, not the node (#1306).
    const q = "SELECT ?s ?p ?o ?wkt WHERE { { SELECT ?s WHERE { ?s a <" + cls + "> FILTER(isIRI(?s)) } LIMIT 1 } ?s ?p ?o" +
      " OPTIONAL { ?o <http://www.opengis.net/ont/geosparql#asWKT> ?wkt } } LIMIT 500";
    const mine = state.sample;
    ui.api("GET", "/" + encodeURIComponent(state.ds) + "/query", { params: { query: q, format: "json" } }).then((r) => {
      const values = new Map();
      for (const b of r.results.bindings) {
        mine.subject = b.s.value;
        const v = b.wkt ? geometryWord(b.wkt.value) : b.o.type === "bnode" ? "a nested value" : b.o.type === "uri" ? short(b.o.value) : b.o.value;
        values.set(b.p.value, [...(values.get(b.p.value) || []), v]);
      }
      mine.values = values;
    }).catch(() => { mine.values = new Map(); }).then(then);
    return state.sample;
  }
  function lensPreview(s, r) {
    const box = el("section", { class: "shapes-lens-preview", id: "shapes-lens-preview", "aria-label": "Preview" });
    const data = sample(s, () => { if (box.isConnected) box.replaceWith(lensPreview(s, r)); });
    const label = Lens.label(r);
    const open = { map: previewOnMap, describe: previewDescribe, search: previewSearch, "rest-api": previewApi }[r];
    const head = el("div", { class: "shapes-lens-preview-head" }, el("b", {}, label + ", with the draft"),
      open ? el("button", { type: "button", class: "btn small", onclick: open }, "Open ↗") : null);
    if (!data.values) return fill(box, head, el("p", { class: "muted small" }, "Loading a record…")), box;
    const nodeReaders = readersOf(s);
    const rows = Lens.ordered(s.properties.filter((p) => Lens.reads(r, getter(p), nodeReaders))
      .map((p) => ({ p, name: propName(p), order: value(p, "order", p.path), get: getter(p) })));
    const val = (row) => (data.values.get(row.p.path) || []).slice(0, 3).join(", ");
    const labelPath = value(s, "labelPath");
    const name = (labelPath && (data.values.get(labelPath) || [])[0]) || (data.values.get("http://www.w3.org/2000/01/rdf-schema#label") || [])[0]
      || (data.subject ? short(data.subject) : title(s));
    const dl = (list) => el("dl", { class: "shapes-facts" }, list.flatMap((x) => [el("dt", {}, x.name), el("dd", {}, val(x) || el("span", { class: "muted" }, "—"))]));
    const shown = rows.filter((x) => x.get("hidden") !== true);
    const grouped = () => {
      const by = new Map();
      for (const x of shown) { const g = x.get("group") || ""; by.set(g, [...(by.get(g) || []), x]); }
      const order = [...groupList().map((g) => g.iri), ""];
      return [...by].sort(([a], [b]) => order.indexOf(a) - order.indexOf(b));
    };
    const facets = rows.filter((x) => x.get("facet"));
    const api = r === "ogc-features" || r === "rest-api" || r === "graphql";
    let body;
    switch (r) {
      case "map": body = [el("div", { class: "shapes-popup" }, el("b", {}, name), dl(rows)),
        facets.length ? el("p", { class: "small" }, "Filters and Colour by: ", facets.map((x) => x.name + " (" + Lens.words(x.get("facet")) + ")").join(", ")) : null]; break;
      case "describe": body = grouped().map(([g, list]) => el("div", {}, el("h6", {}, g ? groupName(g) : "Other"), dl(list))); break;
      case "forms": body = grouped().map(([g, list]) => el("fieldset", { class: "shapes-form", disabled: "" }, el("legend", {}, g ? groupName(g) : "Other"),
        list.map((x) => el("label", { class: "small" }, x.name, " ", el("input", { type: "text", value: val(x), readonly: "" }))))); break;
      case "search": body = [el("div", { class: "shapes-popup" }, el("b", {}, name), el("p", { class: "small muted" }, rows.slice(0, 3).map((x) => x.name + ": " + (val(x) || "—")).join(" · "))),
        facets.length ? el("p", { class: "small" }, "Filters: ", facets.map((x) => x.name).join(", ")) : null]; break;
      // The fields the API gives and the record's values as text: a sketch, not the API's answer.
      case "ogc-features": case "graphql": case "rest-api": body = el("table", { class: "grid small shapes-lens-fields" },
        el("thead", {}, el("tr", {}, el("th", { scope: "col" }, "Field"), el("th", { scope: "col" }, "Value, as text"))),
        el("tbody", {}, rows.map((x) => el("tr", {}, el("th", { scope: "row" }, x.get("key") || short(x.p.path)),
          el("td", {}, val(x) || el("span", { class: "muted" }, "—")))))); break;
      case "validation": body = el("ul", { class: "small" }, rows.map((x) => el("li", {}, x.name, ": ", x.get("values"), ", ", x.get("count"),
        x.get("severity") ? ", " + Lens.words(x.get("severity")) : ""))); break;
      default: body = el("dl", { class: "shapes-facts" }, rows.flatMap((x) => [el("dt", {}, x.name),
        el("dd", {}, x.get("description") || el("span", { class: "muted" }, "no description"))])); break;
    }
    const about = !rows.length ? label + " reads no property of this shape."
      : api ? "The fields " + label + " gives, with the unsaved changes, and " + (data.subject ? "one record's values (" + short(data.subject) + ")" : "no record's values") +
        " as text: a sketch, not the API's exact answer, whose types, lists and ids differ. Open the API for that."
      : data.subject ? "One record, " + short(data.subject) + ", as " + label + " shows it with the unsaved changes." : "No record of the class: the fields as " + label + " shows them.";
    return fill(box, head, el("p", { class: "muted small shapes-lens-about" }, about), body), box;
  }
  /** The lens's table and preview again, as an edit changes them (the inspector keeps its focus). */
  function relens() {
    const s = current();
    if (!s || state.tab !== "properties") return;
    page().querySelector("#shapes-lens-view")?.replaceWith(state.lens === "all" ? matrix(s) : readerView(s, state.lens));
    page().querySelector("#shapes-lens-preview")?.replaceWith(lensPreview(s, state.lens));
  }
  function propertiesTab(s) {
    if (!languages(s).includes(lang())) state.lang = "";
    if (state.lens !== "all" && !Lens.isReader(state.lens)) state.lens = "all";
    const langs = el("select", { "aria-label": "Language of the names", onchange: (e) => {
      let l = e.target.value;
      if (l === "+") {
        const asked = prompt("Language tag of the names, such as nl or fr:");
        l = asked && asked.trim() ? asked.trim() : "";
        // The language is offered from now on, with no names yet.
        if (l) s.nameByLanguage = { ...(s.nameByLanguage || {}), [l]: (s.nameByLanguage || {})[l] || "" };
      }
      state.lang = l;
      draw();
    } }, [...languages(s), "+"].map((l) => el("option", { value: l, selected: l === lang() }, l === "" ? "no language" : l === "+" ? "another language…" : l)));
    const chosen = s.properties.find((q) => q.path === state.formFor);
    const one = state.lens !== "all";
    return el("div", { class: "shapes-properties" },
      s.layer === "data" ? saveTo(s) : null,
      s.layer !== "own" && s.layer !== "data" && state.outline.editable ? el("p", { class: "muted small" }, "Saving a change writes the changes to the dataset's own set; the rest of the shape still comes from the ", s.layer, " one.") : null,
      el("div", { class: "shapes-node" },
        el("label", {}, "Name ", input(s, null, "name", "text")),
        el("label", {}, "Key ", input(s, null, "key", "text")),
        el("label", {}, input(s, null, "deactivated", "flag"), " Deactivated"),
        el("span", {}, "Hidden from ", input(s, null, "hiddenFrom", "readers")),
        el("span", {}, "Only for ", input(s, null, "onlyFor", "readers")),
        el("span", {}, "Profiles ", input(s, null, "profiles", "profiles")),
        el("button", { type: "button", class: "btn small", "aria-expanded": state.formFor === "" ? "true" : "false",
          onclick: () => { state.formFor = state.formFor === "" ? null : ""; draw(); } }, "All settings…")),
      state.formFor === "" ? form(s, null) : null,
      lensSwitch(s),
      one ? readerNode(s, state.lens) : null,
      el("div", { class: "shapes-tablebar" }, el("label", { class: "small" }, "Names in ", langs)),
      el("div", { class: "shapes-lens" },
        el("div", { class: "shapes-lens-main" }, one ? readerView(s, state.lens) : matrix(s),
          el("p", { class: "muted small" }, one ? "Untick Read to hide a property from " + Lens.label(state.lens) + ". \"Also read by\" keeps the other readers in sight."
            : "Each cell says how that reader uses the property; \"–\" means it leaves it out. Pick a cell to change it, a column's name to see that reader alone.")),
        one || chosen ? el("div", { class: "shapes-lens-side" }, one ? lensPreview(s, state.lens) : null, chosen ? inspector(s, chosen) : null) : null),
      groupsPanel(),
      setPanel());
  }

  // A tab closed or reloaded with a draft asks first (#1224); the draft is kept either way.
  window.addEventListener("beforeunload", (e) => {
    if (!state || !state.outline || document.body.dataset.page !== "shapes" || !pending()) return;
    e.preventDefault();
    e.returnValue = "";
  });

  /** Where the changes of a shape in the data go: its graph, or the own set over it (#1512). */
  function saveTo(s) {
    const h = homeOf(s.iri);
    if (!h) return null;
    const graph = inGraph(s.iri);
    const choice = (own, enabled, label, note) => {
      const id = own ? "shapes-to-own" : "shapes-to-graph";
      return el("p", {}, el("input", { type: "radio", name: "shapes-save-to", id, checked: own !== graph, disabled: !enabled, "aria-describedby": id + "-note",
        onchange: () => {
          remember();
          if (own) state.toOwn.add(s.iri); else state.toOwn.delete(s.iri);
          persist();
          state.focus = id;
          draw();
        } }), " ", el("label", { for: id }, label), " ", el("span", { class: "muted small", id: id + "-note" }, note));
    };
    const shared = h.editable && graph ? h.shared || [] : [];
    return el("fieldset", { class: "shapes-form shapes-save-to", id: "shapes-data-home" },
      el("legend", {}, "This shape is in the data. Save its changes to"),
      choice(false, h.editable, homes(s), h.editable ? "The data is changed. It keeps no versions of the shape: there is no undo." : "Read-only: " + h.reason + "."),
      choice(true, ownEditable(), "the dataset's own set", ownEditable() ? "The data stays as it is: the own set's version of the shape goes over it." : "This dataset can't keep shapes of its own."),
      shared.length ? el("p", { class: "muted small", id: "shapes-data-shared" }, "Read-only here, as other shapes share them: ",
        shared.map((x) => short(x.path) + " (" + x.with.map(short).join(", ") + ")").join("; "), ".") : null);
  }
  /** Why changes were not written to a graph, until they are saved or the shapes are read again. */
  function refusal() {
    const r = state.refused;
    if (!r) return null;
    return el("div", { class: "access-warning", role: "alert", id: "shapes-refused", tabindex: "-1" },
      el("p", {}, el("b", {}, r.name + " was not saved. "), r.message),
      el("p", {}, "Your changes are kept on this page. ", r.changed
        ? el("button", { type: "button", class: "btn small", id: "shapes-read-again", onclick: async () => { state.focus = "shapes-panel"; await load(); } }, "Read the shape again") : null,
        r.changed ? " Then check them against the shape as it is now, and save." : null));
  }

  async function save() {
    // The field edited last keeps the focus after the save, as the page is drawn again.
    const focus = state.lastField || "shapes-panel";
    const { graph, rest } = split();
    const named = (iri) => { const s = state.outline.shapes.find((x) => x.iri === iri); return s ? title(s) : short(iri); };
    if (graph.size) {
      const where = [...graph.keys()].map((iri) => named(iri) + " in " + homes(homeOf(iri))).join("; ");
      const ok = await ui.confirmDialog("Change the data", `This writes to the data: ${where}. The data keeps no versions of its shapes, so there is no undo.`);
      if (!ok.ok) return;
    }
    const button = page().querySelector("#shapes-save");
    if (button) { button.disabled = true; button.textContent = "Saving…"; }
    const saved = [];
    const tags = new Map([...graph.keys()].map((iri) => [iri, homeOf(iri).etag]));
    const tagsNow = async () => new Map((await ui.api("GET", dataShape())).shapes.map((h) => [h.shape, h.etag]));
    const refuse = (iri, changed, message) => {
      state.refused = { name: named(iri), changed, message };
      state.focus = changed ? "shapes-read-again" : "shapes-refused";
      draw();
    };
    try {
      // A shape's tag covers the shapes it reaches, so that saving one can change another's:
      // with several, all are checked first, and the tags read again after each one saved.
      if (graph.size > 1) {
        const now = await tagsNow();
        const other = [...tags.keys()].find((iri) => now.get(iri) !== tags.get(iri));
        if (other) return refuse(other, true, "The shape " + other + " changed since it was read.");
      }
      for (const [iri, { changes, properties }] of graph) {
        try {
          if (saved.length) tags.set(iri, (await tagsNow()).get(iri));
          await ui.api("PATCH", dataShape(), { params: { shape: iri }, headers: { "If-Match": tags.get(iri) || "" }, body: JSON.stringify({ ...(properties.length ? { properties } : {}), ...(changes.length ? { changes } : {}) }), type: "application/json" });
        } catch (e) {
          // The shapes already written leave the draft; the others stay in it.
          if (saved.length) await load();
          if (!showError(e)) refuse(iri, e.status === 412, e.message);
          return;
        }
        saved.push(named(iri));
        const done = new Set(changes);
        for (const [k, c] of [...state.changes]) if (done.has(c)) state.changes.delete(k);
        const made = new Set(properties.map((p) => p.path));
        state.newProps = state.newProps.filter((p) => p.shape !== iri || !made.has(p.path));
        persist();
      }
      let r = null;
      if (state.outline.editable && (Draft.count(rest) || rest.newProfiles.length)) {
        const body = Draft.body(rest);
        // The note goes with the change into the history (#1349).
        if (state.note && state.note.trim()) body.note = state.note.trim();
        r = await ui.api("POST", base(state.ds) + "/edit", { body: JSON.stringify(body), type: "application/json" });
        state.note = "";
        if (storage()) Draft.drop(storage(), state.ds, state.who);
      }
      state.view = "draft";
      state.focus = focus;
      await load();
      // Once the page is drawn again with the saved set, so that "Saved" means it shows (#1163).
      ui.toast([saved.length ? "Saved in the data: " + saved.join(", ") : null, r ? `Saved as version ${r.version} (${r.changed.join(", ")})` : null].filter(Boolean).join(". "), "ok");
    } catch (e) {
      if (saved.length) await load();
      if (!showError(e)) { ui.fail(e); draw(); }
    }
  }

  async function preview() {
    try {
      const r = await ui.api("POST", base(state.ds) + "/edit", { params: { dry: "true" }, body: editBody(), type: "application/json" });
      const out = page().querySelector("#shapes-out");
      fill(out, Object.entries(r.files).map(([name, text]) => el("details", { open: true, class: "shapes-file" },
        el("summary", {}, name, " ",
          el("button", { type: "button", class: "btn small", onclick: () => download(name, text) }, "Download")),
        el("pre", { class: "small" }, text))));
    } catch (e) { if (!showError(e)) ui.fail(e); }
  }

  /**
   * Opens the dataset's map, in a new tab, drawn with the shapes as the unsaved changes would
   * make them: the whole own set (dry edit, all=true), kept an hour for the map
   * (POST /{ds}/tiles/preview). Nothing is saved.
   */
  async function previewOnMap() {
    await previewIn(async (id) => "/$/ui/map/" + encodeURIComponent(state.ds) + "?preview=" + encodeURIComponent(id));
  }

  /** Opens the Search page on the shape's class, with the unsaved changes. */
  async function previewSearch() {
    const s = current();
    const cls = s && s.classes && s.classes[0];
    await previewIn(async (id) => "/$/ui/search/" + encodeURIComponent(state.ds) + "?" +
      new URLSearchParams({ ...(cls ? { m: JSON.stringify({ class: cls, where: [], show: [] }) } : {}), preview: id }));
  }

  /** Opens the REST API's docs page, with the unsaved changes. */
  async function previewApi() {
    await previewIn(async (id) => "/$/ui/api/" + encodeURIComponent(state.ds) + "?preview=" + encodeURIComponent(id));
  }

  /** Opens the describe page of one instance of the shape shown, with the unsaved changes. */
  async function previewDescribe() {
    const s = current();
    const cls = s && s.classes && s.classes[0];
    await previewIn(async (id) => {
      if (!cls) throw new Error("This shape targets no class, so it has no instance to show");
      const q = "SELECT ?s WHERE { ?s a <" + cls + "> FILTER(isIRI(?s)) } LIMIT 1";
      const r = await ui.api("GET", "/" + encodeURIComponent(state.ds) + "/query", { params: { query: q, format: "json" } });
      const iri = r.results.bindings.length ? r.results.bindings[0].s.value : null;
      if (!iri) throw new Error("The data has no instance of " + short(cls) + " to show");
      return "/" + encodeURIComponent(state.ds) + "/describe?" + new URLSearchParams({ iri, preview: id });
    });
  }

  /**
   * Opens, in a new tab, the page `where(id)` gives for a preview of the shapes as the unsaved
   * changes would make them: the whole own set (dry edit, all=true), kept an hour by the
   * server (POST /{ds}/tiles/preview). Nothing is saved.
   */
  async function previewIn(where) {
    // Opened before the requests, so that a popup blocker sees the click.
    const tab = window.open("about:blank", "_blank");
    try {
      const r = await ui.api("POST", base(state.ds) + "/edit", { params: { dry: "true", all: "true" }, body: editBody(), type: "application/json" });
      const body = JSON.stringify({ files: Object.entries(r.files).map(([name, text]) => ({ name, text })) });
      const p = await ui.api("POST", "/" + encodeURIComponent(state.ds) + "/tiles/preview", { body, type: "application/json" });
      const url = await where(p.id);
      const to = window.ttUrl?.(url) ?? url;
      if (tab) tab.location = to; else location.href = to;
    } catch (e) {
      if (tab) tab.close();
      ui.fail(e);
    }
  }

  // ---------- validation, saving nothing (#1166, POST …/shapes/edit?dry=true&validate=true) ----------
  /** The data a validation reads: graphs (none: the default graph) and the kept entailment. */
  function dataChoice() {
    state.vgraphs ??= new Set();
    const list = el("div", { class: "shapes-graphs", role: "group", "aria-label": "Graphs to validate" },
      el("span", { class: "muted small" }, "Loading the graphs…"));
    const box = (value, label) => el("label", { class: "small", title: value },
      el("input", { type: "checkbox", value, checked: state.vgraphs.has(value),
        onchange: (e) => { if (e.target.checked) state.vgraphs.add(value); else state.vgraphs.delete(value); } }), " ", label);
    graphNames().then((names) => fill(list, box("default", "Default graph"), names.map((g) => box(g, short(g) || g)),
      names.length >= GRAPHS_LISTED ? el("span", { class: "muted small" }, "The first " + GRAPHS_LISTED + " graphs.") : null))
      .catch(() => fill(list, box("default", "Default graph")));
    return el("details", { class: "shapes-validate-data" },
      el("summary", {}, "Data to validate"),
      el("p", { class: "muted small" }, "None ticked: the default graph. Several are validated as one."),
      list,
      el("label", { class: "small" }, el("input", { type: "checkbox", id: "shapes-validate-inferred", checked: !!state.vinferred,
        onchange: (e) => { state.vinferred = e.target.checked; } }), " With the inferred triples (the RDFS or OWL entailment the dataset keeps)"));
  }
  const GRAPHS_LISTED = 200;
  /** The dataset's named graphs, read once. */
  function graphNames() {
    state.graphNames ??= ui.api("GET", "/" + encodeURIComponent(state.ds) + "/query", { params: {
      query: "SELECT DISTINCT ?g WHERE { GRAPH ?g { } } ORDER BY ?g LIMIT " + GRAPHS_LISTED, format: "json" } })
      .then((r) => r.results.bindings.map((b) => b.g.value).filter(dataGraph));
    return state.graphNames;
  }
  // Graphs the server writes for itself are not data to pick.
  const dataGraph = (g) => !/^urn:tripletrail:(shacl|shapes):/.test(g);

  /** Validates with the unsaved changes (all shapes, or the one shown: `one`), and shows what changes. */
  async function validate(one) {
    const out = page().querySelector("#shapes-out");
    const shape = current();
    const q = new URLSearchParams({ dry: "true", validate: "true" });
    if (one && shape) q.set("shape", shape.iri);
    for (const g of state.vgraphs || []) q.append("graph", g);
    if (state.vinferred) q.set("inferred", "true");
    const abort = new AbortController();
    const status = el("p", { role: "status", class: "small" }, "Validating", one && shape ? " " + title(shape) : "", "…");
    const cancel = el("button", { type: "button", class: "btn small", id: "shapes-validate-cancel", onclick: () => abort.abort() }, "Cancel");
    fill(out, el("div", { class: "shapes-validation", "aria-busy": "true" }, status, cancel));
    cancel.focus();
    try {
      const r = await ui.api("POST", base(state.ds) + "/edit?" + q, { body: editBody(), type: "application/json", signal: abort.signal });
      fill(out, validationView(r, one && shape ? title(shape) : null));
    } catch (e) {
      if (e.name === "AbortError") {
        fill(out, el("p", { role: "status", class: "small" }, "Cancelled. The server finishes the run in the background, within the query time limit, so a new one may have to wait for it."));
      } else if (!showError(e)) {
        fill(out, el("p", { role: "alert", class: "error" }, e.message));
      }
    }
    out.querySelector("[data-focus]")?.focus();
  }

  // ---------- validation results in the page's own words (#1185) ----------
  /** A result's shape as the page names it: the node shape's title, or "Node › property". */
  function shapeWords(iri) {
    for (const s of state.outline.shapes) {
      if (s.iri === iri) return title(s);
      const q = (s.properties || []).find((p) => p.iri === iri);
      if (q) return title(s) + " › " + (q.name || short(q.path));
    }
    return tailWords(iri);
  }
  /** The last part of an IRI, decoded (a minted property shape IRI ends in an encoded path). */
  function tailWords(iri) {
    let t = short(iri);
    try { t = decodeURIComponent(t); } catch { /* keep it as it is */ }
    return /^[a-z][a-z0-9+.-]*:/i.test(t) ? short(t) || t : t;
  }
  /** A result path as the page names it: the property's name in the result's shape, else in any. */
  function pathWords(path, shape) {
    const all = state.outline.shapes.flatMap((s) => s.properties || []);
    const own = all.filter((q) => q.path === path);
    const q = own.find((p) => p.iri === shape) || own.find((p) => p.name) || own[0];
    return (q && q.name) || short(path);
  }
  /** A constraint component as the Constraints block names it (sh:MinInclusiveConstraintComponent: "Minimum"). */
  function constraintWords(component) {
    const c = short(component).replace(/ConstraintComponent$/, "");
    const key = c.charAt(0).toLowerCase() + c.slice(1);
    const f = [...(state.form?.propertyConstraints || []), ...(state.form?.nodeConstraints || [])].find((x) => x.constraint === key);
    return f ? f.label : c;
  }
  /** A value as text: a literal's lexical form (its datatype or language as the tooltip), an IRI's last part. */
  function valueWords(v) {
    const m = /^"((?:[^"\\]|\\.)*)"(?:@([A-Za-z0-9-]+)|\^\^<([^>]*)>)?$/s.exec(v || "");
    if (!m) return { text: /^[a-z][a-z0-9+.-]*:/i.test(v || "") ? short(v) : v || "", hint: v || "" };
    let text = m[1];
    try { text = JSON.parse('"' + m[1] + '"'); } catch { /* keep the escapes */ }
    return { text, hint: m[2] ? "Language " + m[2] : m[3] ? short(m[3]) + ", as written: " + v : v };
  }

  /** Whether any of the results has a message of the shape's author (#2026). */
  const told = (list) => list.some((x) => x.messages);
  /** A result's message in the reader's language, else in none, in English, or the first. */
  function messageOf(x) {
    const all = x.messages || [];
    const base = (l) => (l || "").toLowerCase().split("-")[0];
    const wanted = [...(navigator.languages || []).map(base), "", "en"];
    for (const l of wanted) {
      const m = all.find((y) => base(y.language) === l);
      if (m) return m.text;
    }
    return all.length ? all[0].text : "";
  }
  /** What a validation found: counts first, then the first results, each linked to its describe page. */
  function validationView(r, of) {
    const v = r.validation || {};
    const head = (text) => el("h3", { tabindex: "-1", "data-focus": "" }, text);
    const where = of ? " of " + of : "";
    if (v.status !== "done") {
      const e = v.error || "the validation failed";
      const why = /quads/.test(e) ? " The graphs chosen are more than the memory limit lets the server copy: choose fewer."
        : /time|deadline|cancel/i.test(e) ? " It ran into the query time limit: validate one shape, or less data." : "";
      return el("div", { class: "shapes-validation" }, head("Validation" + where + " stopped"),
        el("p", { role: "alert", class: "error" }, e + "." + why));
    }
    const describe = (iri) => "/" + encodeURIComponent(state.ds) + "/describe?" + new URLSearchParams({ iri });
    const results = (list, caption) => list && list.length ? el("div", { class: "table-wrap" }, el("table", { class: "grid small" },
      el("caption", {}, caption),
      el("thead", {}, el("tr", {}, ["Focus node", "Path", "Constraint", "Value", "Severity", ...(told(list) ? ["Message"] : [])].map((h) => el("th", { scope: "col" }, h)))),
      el("tbody", {}, list.map((x) => el("tr", {},
        el("td", {}, /^[a-z][a-z0-9+.-]*:/i.test(x.focus) ? el("a", { href: describe(x.focus), title: x.focus }, short(x.focus)) : x.focus),
        el("td", { title: x.path || "" }, x.path ? pathWords(x.path, x.shape) : ""),
        el("td", { title: x.component }, constraintWords(x.component)),
        ((w) => el("td", { title: w.hint }, w.text))(valueWords(x.value)),
        el("td", {}, short(x.severity)),
        told(list) ? el("td", {}, messageOf(x)) : null))))) : null;
    const byShape = (list, caption) => list && list.length ? el("div", { class: "table-wrap" }, el("table", { class: "grid small" },
      el("caption", {}, caption),
      el("thead", {}, el("tr", {}, el("th", { scope: "col" }, "Shape"), el("th", { scope: "col" }, "Results"))),
      el("tbody", {}, list.map((x) => el("tr", {}, el("td", { title: x.shape }, x.label || shapeWords(x.shape)), el("td", {}, String(x.results))))))) : null;
    const n = (k, one, many) => `${k} ${k === 1 ? one : many}`;
    if (r.current) {
      // No unsaved change: the results the shapes give now.
      const count = v.after ?? 0;
      if (v.compared === false) {
        // Too many to list: the counts by shape (against none, so all of them are "more").
        return el("div", { class: "shapes-validation" }, head("Validation" + where),
          el("p", { role: "status" }, n(count, "result", "results") + ": too many to list them."),
          byShape((v.moreByShape || []).map((x) => ({ shape: x.shape, label: x.label, results: x.after })), "Results by shape"));
      }
      return el("div", { class: "shapes-validation" }, head("Validation" + where),
        el("p", { role: "status" }, count ? n(count, "result", "results") + (count > (v.newResults || []).length ? `, the first ${(v.newResults || []).length} below` : "") + "." : "No results: the data conforms."),
        byShape(v.newByShape, "Results by shape"), results(v.newResults, "Results"));
    }
    if (v.compared === false) {
      return el("div", { class: "shapes-validation" }, head("Preview of validation" + where),
        el("p", { role: "status" }, `${v.before} results now, ${v.after} with the changes: too many to tell which are new.`),
        el("div", { class: "table-wrap" }, el("table", { class: "grid small" }, el("caption", {}, "Shapes with more results"),
          el("thead", {}, el("tr", {}, ["Shape", "Now", "With the changes"].map((h) => el("th", { scope: "col" }, h)))),
          el("tbody", {}, (v.moreByShape || []).map((x) => el("tr", {}, el("td", { title: x.shape }, x.label || shapeWords(x.shape)), el("td", {}, String(x.before)), el("td", {}, String(x.after))))))));
    }
    const summary = v.new || v.gone
      ? `${n(v.new, "new result", "new results")} and ${n(v.gone, "gone result", "gone results")} (${v.before} now, ${v.after} with the changes). Nothing was saved.`
      : "No new or gone results. Nothing was saved.";
    return el("div", { class: "shapes-validation" }, head("Preview of validation" + where),
      el("p", { role: "status" }, summary),
      byShape(v.newByShape, "New results by shape"), byShape(v.goneByShape, "Gone results by shape"),
      results(v.newResults, "New results" + (v.new > (v.newResults || []).length ? ", the first " + v.newResults.length : "")),
      results(v.goneResults, "Gone results" + (v.gone > (v.goneResults || []).length ? ", the first " + v.goneResults.length : "")));
  }

  function download(name, text, type = name.endsWith(".svg") ? "image/svg+xml" : name.endsWith(".ttl") ? "text/turtle" : "text/plain") {
    const a = el("a", { href: URL.createObjectURL(new Blob([text], { type })), download: name });
    document.body.append(a); a.click(); a.remove();
  }

  // ---------- the Turtle of an own file ----------
  function turtle(file) {
    const area = el("textarea", { class: "shapes-turtle", rows: 18, spellcheck: "false", "aria-label": "Turtle of " + file, disabled: !state.outline.editable });
    const status = el("p", { class: "small", role: "status" });
    const saveBtn = el("button", { type: "button", class: "btn", disabled: true }, "Save the file");
    let timer = null;
    let original = "";
    ui.api("GET", base(state.ds) + "/files/" + encodeURIComponent(file)).then((t) => { area.value = original = t; }).catch(ui.fail);
    area.addEventListener("input", () => {
      saveBtn.disabled = area.value === original;
      clearTimeout(timer);
      timer = setTimeout(async () => {
        try {
          const r = await ui.api("POST", base(state.ds) + "/validate", { params: { file }, body: area.value, type: "text/turtle" });
          status.className = "small " + (r.valid ? "ok" : "error");
          status.textContent = r.valid ? "The set checks out with this file." : r.errors.join("\n");
          saveBtn.disabled = !r.valid || area.value === original;
        } catch (e) { status.className = "small error"; status.textContent = e.message; }
      }, 400);
    });
    saveBtn.addEventListener("click", async () => {
      try {
        const r = await ui.api("PUT", base(state.ds) + "/files/" + encodeURIComponent(file), { body: area.value, type: "text/turtle" });
        ui.toast(`Saved ${file} as version ${r.version}`, "ok");
        await load();
      } catch (e) { ui.fail(e); }
    });
    return el("details", { class: "shapes-file" }, el("summary", {}, "Turtle of ", el("code", {}, file)), area, status, saveBtn);
  }

  // ---------- versions ----------
  async function versions() {
    const o = state.outline;
    const dialog = el("dialog", { class: "shapes-versions", "aria-label": "Versions of the shapes" },
      el("h3", {}, "Versions of the shapes"),
      el("p", { class: "muted small" }, "The last versions are kept. A rollback makes a kept version the current one again, as a new version."),
      el("ul", {}, o.versions.slice().reverse().map((v) => el("li", {}, "Version ", v, v === o.version ? el("strong", {}, " (in use)") :
        o.editable ? el("button", { type: "button", class: "btn small", onclick: async () => {
          try {
            const r = await ui.api("POST", base(state.ds) + "/rollback", { params: { version: v } });
            ui.toast(`Version ${v} is back, as version ${r.version}`, "ok");
            dialog.close(); dialog.remove(); await load();
          } catch (e) { ui.fail(e); }
        } }, "Roll back to it") : null))),
      el("button", { type: "button", class: "btn", onclick: () => { dialog.close(); dialog.remove(); } }, "Close"));
    document.body.append(dialog);
    dialog.showModal();
  }

  /** A link the forge gave, only when it is http(s). */
  const webLink = (u) => (/^https?:\/\//i.test(u || "") ? u : null);
  /** Whether changes can be proposed: a bound set, and a licence that covers review. */
  const proposing = () => !!(state.review && state.review.licensed);

  /**
   * The proposal form, under the changes: a title and a description, what the changes would
   * do for each reader (a dry run), and the button that opens the pull request (POST
   * …/shapes/proposals). The server validates all of the data with the proposed shapes in
   * the background and comments on the pull request; the Proposals list shows how it went.
   */
  function proposeForm() {
    const out = page().querySelector("#shapes-out");
    const titleBox = el("input", { type: "text", id: "proposal-title", maxlength: "200", required: true, size: "60" });
    const text = el("textarea", { id: "proposal-description", rows: "4", cols: "60" });
    const effectsOut = el("div", { id: "proposal-effects" });
    const body = () => {
      const b = JSON.parse(editBody());
      b.title = titleBox.value;
      b.description = text.value;
      return JSON.stringify(b);
    };
    const check = async () => {
      if (!titleBox.value.trim()) { titleBox.reportValidity(); return; }
      try {
        const r = await ui.api("POST", base(state.ds) + "/proposals", { params: { dry: "true", validate: "false" }, body: body(), type: "application/json" });
        fill(effectsOut, el("h4", {}, "What it changes"), effectsList(r.effects),
          el("p", { class: "muted small" }, "Files: ", r.files.map((f) => f.path + (f.new ? " (new)" : "")).join(", ")));
      } catch (e) { ui.fail(e); }
    };
    const open = async (e) => {
      e.preventDefault();
      try {
        const r = await ui.api("POST", base(state.ds) + "/proposals", { body: body(), type: "application/json" });
        ui.toast(`Opened ${r.url || "the pull request"}`, "ok");
        await load();
        fill(page().querySelector("#shapes-out"), el("p", {}, "Proposal ", r.proposal, " is open: ",
          webLink(r.url) ? el("a", { href: webLink(r.url), target: "_blank", rel: "noopener" }, r.url) : r.branch,
          ". TripleTrail will validate all of the data with the proposed shapes and comment on it with the counts."));
      } catch (err) { ui.fail(err); }
    };
    fill(out, el("form", { class: "shapes-propose", onsubmit: open },
      el("h4", {}, `Propose ${pending()} change${pending() > 1 ? "s" : ""}`),
      el("p", { class: "muted small" }, "The changed files are committed on a new branch of ", el("code", {}, state.outline.bound),
        " and a pull request is opened for review. Nothing changes here until it is merged and pulled."),
      el("label", { for: "proposal-title" }, "Title"), titleBox,
      el("label", { for: "proposal-description" }, "Description"), text,
      el("div", {},
        el("button", { type: "button", class: "btn", id: "proposal-check", onclick: check }, "Show what it changes"),
        el("button", { type: "submit", class: "btn primary", id: "proposal-open" }, "Open the pull request")),
      effectsOut));
    titleBox.focus();
  }

  /** What a proposal changes, per reader (those with the same effect together) and profile. */
  function effectsList(effects) {
    const names = (list) => list.map((n) => short(n)).join(", ");
    const groups = [];
    for (const [reader, d] of Object.entries((effects && effects.readers) || {})) {
      const same = groups.find((g) => JSON.stringify(g.d) === JSON.stringify(d));
      if (same) same.readers.push(reader); else groups.push({ readers: [reader], d });
    }
    const items = groups.map(({ readers, d }) => {
      const parts = [];
      if (d.added) parts.push("adds " + names(d.added));
      if (d.removed) parts.push("drops " + names(d.removed));
      for (const c of d.changed || []) {
        const what = [];
        if (c.settings) what.push("settings");
        if (c.rowsAdded) what.push("rows added " + names(c.rowsAdded));
        if (c.rowsRemoved) what.push("rows removed " + names(c.rowsRemoved));
        if (c.rowsChanged) what.push("rows changed " + names(c.rowsChanged));
        parts.push(`changes ${short(c.shape)} (${what.join("; ")})`);
      }
      return el("li", {}, el("strong", {}, readers.join(", ")), ": ", parts.join("; "));
    });
    for (const [profile, d] of Object.entries((effects && effects.profiles) || {})) {
      const parts = [];
      if (d.added && d.added.length) parts.push("adds " + names(d.added));
      if (d.removed && d.removed.length) parts.push("drops " + names(d.removed));
      if (parts.length) items.push(el("li", {}, "Profile ", el("strong", {}, profileName(profile)), ": ", parts.join("; ")));
    }
    return items.length ? el("ul", {}, items) : el("p", { class: "muted" }, "No reader sees a difference.");
  }

  /** The proposals made from this page, newest first, with their review and validation. */
  async function proposalList() {
    // The open ones' pull requests asked of the forge first: merged or closed since.
    if (proposing() && state.review.proposals.some((p) => p.status === "open")) {
      try {
        state.review = await ui.api("GET", base(state.ds) + "/proposals", { params: { refresh: "true" } });
      } catch (e) { /* only the dataset's admins refresh: the list as it stands */ }
    }
    const validation = (v) => {
      if (!v) return "";
      if (v.status === "queued") return "validation waiting its turn";
      if (v.status === "running") return "validating…";
      if (v.status === "failed" || v.status === "interrupted") return "validation " + v.status + ": " + v.error;
      if (v.compared === false) return `${v.after} validation results (${v.before} before), too many to compare`;
      return `${v.new} new, ${v.gone} gone validation results`;
    };
    const dialog = el("dialog", { class: "shapes-versions", "aria-label": "Proposed changes" },
      el("h3", {}, "Proposed changes"),
      state.review.proposals.length ? el("ul", {}, state.review.proposals.map((p) => el("li", {},
        `${p.proposal}. `, webLink(p.url) ? el("a", { href: webLink(p.url), target: "_blank", rel: "noopener" }, p.title) : p.title,
        el("span", { class: "muted small" }, " · ", p.status, p.statusError ? " (could not check: " + p.statusError + ")" : "", p.by ? " · by " + p.by : "", " · ", new Date(p.at).toLocaleString(),
          p.error ? " · " + p.error : "", p.validation ? " · " + validation(p.validation) : ""))))
        : el("p", { class: "muted" }, "Nothing has been proposed yet."),
      el("button", { type: "button", class: "btn", onclick: () => { dialog.close(); dialog.remove(); } }, "Close"));
    document.body.append(dialog);
    dialog.showModal();
  }

  // ---------- the "Showing: draft / saved version" bar (#1224) ----------
  /** The bar: what the page shows, the switch, and how many changes the draft holds. */
  function showing() {
    const n = pending();
    const saved = state.view === "saved";
    const o = state.outline;
    const stale = n && state.draftVersion != null && o.version != null && state.draftVersion !== o.version;
    return el("div", { class: "shapes-showing" + (saved ? " saved" : ""), id: "shapes-showing", role: "status" },
      el("span", { class: "shapes-showing-what" }, "Showing: ", el("strong", {}, saved ? "saved version" : "draft")),
      el("span", { class: "muted small", id: "shapes-showing-count" },
        n ? `${n} unsaved change${n > 1 ? "s" : ""}` : "no unsaved changes"),
      stale ? el("span", { class: "small access-warning" }, `The draft was started on version ${state.draftVersion}; the shapes were saved as version ${o.version} since.`) : null,
      el("span", { class: "shapes-showing-switch", role: "group", "aria-label": "Show" },
        el("button", { type: "button", class: "btn small", id: "shapes-show-draft", "aria-pressed": saved ? "false" : "true",
          onclick: () => { state.view = "draft"; draw(); } }, "Draft"),
        el("button", { type: "button", class: "btn small", id: "shapes-show-saved", "aria-pressed": saved ? "true" : "false",
          disabled: !n && !saved, title: n ? "The shapes as saved, without the draft's changes" : "There are no unsaved changes",
          onclick: () => { state.view = "saved"; draw(); } }, "Saved version")));
  }
  /** The bar again, once a change is made without drawing the page again. */
  function showingBar() {
    const bar = page().querySelector("#shapes-showing");
    if (bar) bar.replaceWith(showing());
  }
  /**
   * The page as saved: drawn without the draft's changes, which stay as they are, and with
   * nothing that changes the shapes.
   */
  function savedView(build) {
    const keep = { changes: state.changes, groups: state.groupChanges, set: state.setChanges, added: state.added, newGroups: state.newGroups, newProfiles: state.newProfiles, shapes: state.newShapes, props: state.newProps };
    state.changes = new Map(); state.groupChanges = new Map(); state.setChanges = {}; state.added = new Set(); state.newGroups = []; state.newProfiles = []; state.newShapes = []; state.newProps = [];
    reshape(true);
    try { return build(); } finally {
      state.changes = keep.changes; state.groupChanges = keep.groups; state.setChanges = keep.set; state.added = keep.added; state.newGroups = keep.newGroups; state.newProfiles = keep.newProfiles; state.newShapes = keep.shapes; state.newProps = keep.props;
      reshape(false);
    }
  }
  function draw() {
    if (state.view === "saved" && !pending()) state.view = "draft";
    const saved = state.view === "saved";
    const build = () => state.mode === "table" && Table ? tableView() : state.mode === "changes" ? changesView() : state.mode === "diagram" && Dgm ? diagramView() : el("div", { class: "shapes-layout" }, tree(), details());
    const layout = saved ? savedView(build) : build();
    if (saved) {
      layout.querySelector(".shapes-actions")?.remove();
      for (const c of layout.querySelectorAll(".shapes-main input, .shapes-main select, .shapes-main textarea, .shapes-main button:not([aria-expanded]):not([aria-pressed]):not(.copy-btn):not([role=tab]):not([role=radio]):not(.link), .shapes-main .keep-on")) c.disabled = !c.classList.contains("keep-on");
    }
    fill(page(), header(), showing(), layout);
    persist();
    if (state.focus) {
      const to = document.getElementById(state.focus);
      state.focus = null;
      if (to) to.focus();
    }
    // The shape shown is in the page's link, so the link can be shared.
    const q = new URLSearchParams();
    if (state.mode === "changes" || state.mode === "diagram") {
      q.set("mode", state.mode);
    } else if (state.mode === "table") {
      q.set("mode", "table");
      if (state.tview !== "all") q.set("reader", state.tview);
      if (state.tsort) { q.set("sort", state.tsort); q.set("dir", state.tdir); }
    } else {
      if (state.selected) q.set("shape", state.selected);
      if (state.tab !== "overview") q.set("tab", state.tab);
      if (state.tab === "properties" && state.lens !== "all") q.set("lens", state.lens);
    }
    const url = "/$/ui/shapes/" + encodeURIComponent(state.ds) + (q.toString() ? "?" + q : "");
    if (document.body.dataset.page === "shapes" && url !== location.pathname + location.search) history.replaceState(null, "", url + location.hash);
  }

  return { render };
})();
