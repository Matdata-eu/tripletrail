// The Records page (#81): browse a dataset's records, a class's grid over the full width beside
// a narrow class rail, and a record in a drawer over the grid's right side (#1260). Plain
// JavaScript like app.js, which calls TripleTrailRecords.render(ui, args).
//
// /$/ui/records/{dataset}?class=ID&iri=IRI&field=KEY
//
// - The rail lists the classes with their number of records (`/search/classes`); it collapses
//   to icons, and the browser keeps that. The dataset is the top bar's where that shows one.
// - The grid shows a class's records, a column per key, paged, sorted and filtered on the
//   server (`/search/results` with `offset`, `sort`, `q` and `where`). Above it (#1261): the
//   class and its count, Edit cells, a ⋯ menu (Download CSV of the filtered rows, `f=csv`;
//   Import CSV; Add a column, a property shape on the class's node shape, records-column.js;
//   Open as SPARQL; fitting, showing and hiding columns) and + New; under that a
//   search box (`q`) and the filters as chips (`where`), which + Filter adds on any key of the
//   class (the name, geometry and keys past the columns too) with its kind's operators. The link keeps
//   the search (`q=`) and the chips (`f=key op value`, one each).
// - The drawer shows one record: ↑/↓ step through the grid as it is filtered and sorted (over
//   its pages), the name, class and IRI, Edit, Map and an Open in menu, then three tabs. Details
//   is a small map of its geometry and the form: the shapes' groups in their order, each row
//   drawn by its `dash:viewer` (forms.js), `sh:node` values as tables, inherited rows of
//   superclass shapes (the describe view, read for the forms reader: `reader=forms`). Linked
//   from lists the resources that link to it, Triples its own triples. The grid keeps its
//   columns as they are; Esc or × closes the drawer, and the edit form opens in it.
//
// - `field` (#1157), with `iri`: the record opens in its edit form at that key (or path), from
//   a finding such as the Quality page's; after a save the page offers to check the record
//   against its shapes again. A class that cannot be written shows the record, that row marked.
//
// Everything is read through the dataset's endpoints, so the caller sees only what it may read.
"use strict";

window.TripleTrailRecords = (function () {
  // The page names the address of this version's files (#2430).
  const vendor = (path) => document.documentElement.dataset.assets + "vendor/" + path;
  /** Rows a grid page holds: one of SIZES, the one picked last kept in the browser (#1217). */
  const SIZES = [25, 50, 100, 500];
  const SIZE_KEY = "tripletrail-records-page-size";
  function pageSize() {
    let n = 50;
    try { n = Number(localStorage.getItem(SIZE_KEY)) || 50; } catch (e) { /* storage off */ }
    return SIZES.includes(n) ? n : 50;
  }
  function keepPageSize(n) {
    try { localStorage.setItem(SIZE_KEY, String(n)); } catch (e) { /* storage off */ }
  }
  /** The grid loads more records as it scrolls, BLOCK at a time, up to CAP; "Pages" in the
   *  ⋯ menu pages it instead, kept in the browser (#1263). */
  const BLOCK = 100;
  const CAP = 20000;
  const PAGING_KEY = "tripletrail-records-paging";
  const paged = () => { try { return localStorage.getItem(PAGING_KEY) === "pages"; } catch (e) { return false; } };
  function keepPaged(on) {
    try { if (on) localStorage.setItem(PAGING_KEY, "pages"); else localStorage.removeItem(PAGING_KEY); } catch (e) { /* storage off */ }
  }
  /** Whether the class rail is collapsed to icons, kept in the browser (#1260). */
  const RAIL_KEY = "tripletrail-records-rail";
  const railCollapsed = () => { try { return localStorage.getItem(RAIL_KEY) === "collapsed"; } catch (e) { return false; } };
  function keepRail(collapsed) {
    try { if (collapsed) localStorage.setItem(RAIL_KEY, "collapsed"); else localStorage.removeItem(RAIL_KEY); } catch (e) { /* storage off */ }
  }
  /** Columns a grid shows at most (a search shows 20 keys). */
  const MAX_COLUMNS = 20;
  let ui = null;
  /** Undoes what render() hooked on the page outside its own elements (the top bar, keys). */
  const listeners = [];
  let state = null; // { ds, classes, cls, iri, q, table }
  const page = () => document.getElementById("page-records");
  const el = (...a) => ui.el(...a);
  const enc = encodeURIComponent;
  const base = () => "/" + enc(state.ds);

  const loaded = {};
  function script(src) {
    return (loaded[src] ||= new Promise((resolve, reject) => {
      const s = document.createElement("script");
      s.src = src;
      s.onload = resolve;
      s.onerror = () => reject(new Error("Could not load " + src));
      document.head.append(s);
    }));
  }
  function css(href) {
    return (loaded[href] ||= new Promise((resolve) => {
      const l = document.createElement("link");
      l.rel = "stylesheet";
      l.href = href;
      l.onload = l.onerror = resolve;
      // Before the page's own stylesheet, so that its colours (light and dark) win.
      document.head.insertBefore(l, document.querySelector('link[rel="stylesheet"]'));
    }));
  }
  const tabulator = () => Promise.all([script(vendor("tabulator/tabulator.min.js")), css(vendor("tabulator/tabulator.min.css"))]);

  // ---------- the link ----------
  function writeLink() {
    const q = new URLSearchParams();
    if (state.cls) q.set("class", state.cls.id);
    if (state.q) q.set("q", state.q);
    for (const c of state.chips || []) q.append("f", c.key + " " + c.op + (c.value == null ? "" : " " + c.value));
    if (state.iri) q.set("iri", state.iri);
    // A record of another class than the grid's (a reference followed, #1500): its own class.
    if (state.iri && state.recCls && state.recCls !== state.cls) q.set("of", state.recCls.id);
    const search = q.toString();
    history.replaceState(null, "", "/$/ui/records/" + enc(state.ds) + (search ? "?" + search : ""));
  }

  /** The `classes` as the page may offer them: none to edit where it only reads, as while an admin
   *  views as someone (#2629). */
  const offered = (classes) => (ui.readOnly ? classes.map((c) => ({ ...c, writable: false })) : classes);

  // ---------- the page ----------
  async function render(shared, args) {
    ui = shared;
    const root = page();
    let datasets = [];
    try { datasets = (await ui.api("GET", "/$/datasets")).datasets.map((d) => d.name); } catch (e) { ui.fail(e); }
    let ds = args[0] ? decodeURIComponent(args[0]) : null;
    if (ui.unknownDataset(ds, datasets)) return;
    if (!ds || !datasets.includes(ds)) ds = state && datasets.includes(state.ds) ? state.ds : ui.preferred(datasets);
    if (!ds) { root.replaceChildren(el("p", { class: "muted loading" }, "No dataset yet.")); return; }
    root.replaceChildren(el("p", { class: "muted loading" }, "Loading the classes…"));
    let classes, onlyShaped;
    try {
      const listed = await ui.api("GET", "/" + enc(ds) + "/search/classes");
      classes = offered(listed.classes);
      // The dataset shows only the classes with shapes (#1481).
      onlyShaped = listed.generatedShapes === false;
    } catch (e) { root.replaceChildren(el("p", { class: "error loading" }, e.message)); return; }
    const params = new URLSearchParams(location.search);
    const asked = params.get("class");
    const cls = classes.find((c) => c.id === asked) || classes.find((c) => c.class === asked) || classes.find((c) => c.count) || classes[0] || null;
    leave();
    const of = params.get("of");
    state = { ds, classes, onlyShaped, cls, iri: params.get("iri") || null, recCls: (of && classes.find((c) => c.id === of)) || cls, field: params.get("field") || null, q: (params.get("q") || "").trim(), table: null, filter: "", total: null,
      chips: cls ? params.getAll("f").map((t) => chipOf(cls, t)).filter(Boolean) : [] };
    // The dataset: the top bar's picker where it shows (wide windows), else this one (#1260).
    const select = el("select", { id: "records-ds", "aria-label": "Dataset", onchange: (e) => ui.go("records/" + enc(e.target.value)) },
      datasets.map((d) => el("option", { value: d, selected: d === ds }, d)));
    const top = document.querySelector("#top-search select");
    if (top) {
      if ([...top.options].some((o) => o.value === ds)) top.value = ds;
      const follow = () => { if (top.value && top.value !== state.ds) ui.go("records/" + enc(top.value)); };
      top.addEventListener("change", follow);
      listeners.push(() => top.removeEventListener("change", follow));
    }
    const find = el("input", { type: "search", id: "records-classes-filter", placeholder: "Filter classes", "aria-label": "Filter classes",
      oninput: (e) => { state.filter = e.target.value.trim().toLowerCase(); navigator(); } });
    const collapsed = railCollapsed();
    const fold = el("button", { type: "button", class: "btn small records-rail-toggle", id: "records-rail-toggle",
      "aria-expanded": String(!collapsed), "aria-controls": "records-classes",
      "aria-label": collapsed ? "Show the class names" : "Collapse the classes to icons",
      title: collapsed ? "Show the class names" : "Collapse the classes to icons",
      onclick: () => {
        const now = !railCollapsed();
        keepRail(now);
        document.querySelector(".records")?.classList.toggle("records-rail-collapsed", now);
        fold.setAttribute("aria-expanded", String(!now));
        const say = now ? "Show the class names" : "Collapse the classes to icons";
        fold.setAttribute("aria-label", say);
        fold.title = say;
        fold.textContent = now ? "⟩" : "⟨";
      } }, collapsed ? "⟩" : "⟨");
    root.replaceChildren(
      el("div", { class: "records" + (collapsed ? " records-rail-collapsed" : "") },
        el("aside", { class: "records-nav card", "aria-label": "Classes" },
          el("div", { class: "records-nav-head" }, el("span", { class: "records-nav-title small" }, "Classes"), fold),
          el("label", { class: "small records-ds-pick" }, "Dataset ", select), find,
          el("nav", { id: "records-classes" })),
        el("div", { class: "records-main" },
          el("section", { class: "records-grid card", id: "records-grid", "aria-label": "Records" }),
          el("section", { class: "records-record records-drawer", id: "records-record", role: "dialog", "aria-label": "Record", hidden: true }))));
    // Esc closes the record (not while a cell, a dialog or the edit form takes it).
    const esc = (e) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const box = document.getElementById("records-record");
      if (!box || box.hidden || box.classList.contains("records-editing") || document.querySelector("dialog[open]")) return;
      // An open menu of the drawer closes first.
      const menu = box.querySelector("details[open]");
      if (menu) { e.preventDefault(); menu.open = false; menu.querySelector("summary").focus(); return; }
      if (e.target.closest && e.target.closest(".tabulator-editing, .records-cell-editor, .tabulator-header-filter, details[open]")) return;
      e.preventDefault();
      shut();
    };
    document.addEventListener("keydown", esc);
    // A click outside an open menu of the page (Open in, ⋯, + Filter) closes it.
    const outside = (e) => {
      for (const d of document.querySelectorAll("#page-records details.records-open-in[open], #page-records details.records-more[open], #page-records details.records-add-filter[open]")) {
        if (!d.contains(e.target)) d.open = false;
      }
    };
    document.addEventListener("click", outside);
    // What the person does outside the drawer while a record is read (#1530): a record that
    // arrives after it leaves the focus where they put it.
    const acted = (e) => {
      const box = document.getElementById("records-record");
      if (!box || !box.contains(e.target)) state.acted = (state.acted || 0) + 1;
    };
    document.addEventListener("pointerdown", acted, true);
    document.addEventListener("keydown", acted, true);
    listeners.push(() => document.removeEventListener("pointerdown", acted, true));
    listeners.push(() => document.removeEventListener("keydown", acted, true));
    listeners.push(() => document.removeEventListener("click", outside));
    listeners.push(() => document.removeEventListener("keydown", esc));
    navigator();
    if (state.cls) await grid();
    // A link to a field (#1157): the record's form at that field, or its row where it cannot be written.
    if (state.iri && state.field && state.cls && state.cls.writable) edit(state.iri, null, state.field);
    // A link without `of` may name a record of another class (opened in a new tab, #1500).
    else if (state.iri) record(state.iri, { cls: of ? state.recCls : null });
    writeLink();
  }

  /** A class's key named by a link's `field`: its key, or its path (an IRI, with or without <…>). */
  function keyOf(cls, field) {
    const p = ((cls && cls.properties) || []).find((x) => x.key === field || x.path === field || x.path === "<" + field + ">");
    return p ? p.key : null;
  }

  /** The classes, each with its number of records; the one shown marked. */
  function navigator() {
    const nav = document.getElementById("records-classes");
    if (!nav) return;
    const shown = state.classes.filter((c) => !state.filter || (c.title || c.id).toLowerCase().includes(state.filter));
    nav.replaceChildren(shown.length
      ? el("ul", { class: "records-class-list" }, shown.map((c) => el("li", {},
        el("button", { type: "button", class: "records-class" + (state.cls && c.id === state.cls.id ? " active" : ""), title: (c.title || c.id) + " (" + c.class + ")",
          "aria-current": state.cls && c.id === state.cls.id ? "true" : null,
          onclick: () => {
            if (state.gridEdit && state.gridEdit.hasChanges()) { ui.toast("Save or discard the changes in the grid first.", "bad"); return; }
            state.cls = c; state.iri = null; state.q = ""; state.chips = []; state.ids = null; navigator(); grid(); closeRecord(); writeLink();
          } },
        el("span", { class: "records-class-icon", "aria-hidden": "true" }, (c.title || c.id || "?").slice(0, 2)),
        el("span", { class: "records-class-name" }, c.title || c.id), el("span", { class: "muted small records-class-count" }, c.count == null ? "" : ui.fmtNum(c.count))))))
      : el("p", { class: "muted small" }, state.classes.length ? "No class matches."
        : state.onlyShaped ? ["Only classes with shapes are shown, and none has one yet. ",
          el("a", { href: ui.ctx.link("shapes", state.ds), "data-route": "" }, "Add shapes or show every class"), "."]
        : "No class with records yet."));
  }

  // ---------- the grid ----------
  /** The keys a grid shows: those with values to show in a cell (not geometries or objects),
   *  and not the label, which the first column shows. */
  const columnsOf = (c) => c.properties
    .filter((p) => p.kind !== "geometry" && p.kind !== "object" && !(c.label && (p.path === c.label || p.path === "<" + c.label + ">")))
    .slice(0, MAX_COLUMNS);

  /** Reads the classes again after the shapes changed (#1487), and shows `c`'s grid with them. */
  async function reclass(c) {
    let classes;
    try { classes = offered((await ui.api("GET", base() + "/search/classes")).classes); } catch (e) { ui.fail(e); return; }
    if (!state || state.cls !== c) return;
    state.classes = classes;
    state.cls = classes.find((x) => x.class === c.class) || c;
    navigator();
    grid();
  }

  // ---------- the filters, as chips (#1261) ----------
  /** The keys + Filter offers (#1486): every key of the class, not only the grid's columns.
   *  The name (the label, which the first column shows) first, then the keys with values in a
   *  cell, then geometry and object keys, which only "has a value" and "has no value" take. */
  function filterKeysOf(c) {
    const named = (p) => !!c.label && (p.path === c.label || p.path === "<" + c.label + ">");
    const rank = (p) => (named(p) ? 0 : p.kind === "geometry" || p.kind === "object" ? 2 : 1);
    return c.properties.map((p, i) => [p, i]).sort((a, b) => rank(a[0]) - rank(b[0]) || a[1] - b[1]).map(([p]) => p);
  }
  /** How the grid heads a key (#1503): the label as its name column (the class's title), the
   *  geometry as Geometry, a column by its title. The filter list and chips say the same. */
  function headingOf(c, p) {
    if (c && c.label && (p.path === c.label || p.path === "<" + c.label + ">")) return c.title || c.id;
    if (p.kind === "geometry") return "Geometry";
    return p.title || p.key;
  }
  /** What a value for `op` on a key of `kind` looks like, for a value that does not fit (#1503). */
  function expects(kind, op) {
    if (kind === "number") return op === "between" ? "two numbers, such as 20..60" : "a number, such as 120";
    if (kind === "year") return op === "between" ? "two years, such as 1900..1950" : "a year, such as 1900";
    if (kind === "date") return "a date, such as " + new Date().toISOString().slice(0, 10) + ", with or without a time (" + new Date().toISOString().slice(0, 16) + ")";
    if (kind === "reference" || kind === "iri") return "a label or an IRI";
    return "some text";
  }
  /** Whether a key has a value at all: what every kind takes (#1486). */
  const PRESENCE = [{ op: "exists", says: "has a value" }, { op: "missing", says: "has no value" }];
  /** The operators a key of `kind` takes: the search's `op`, how a chip writes it (and the list, if
   *  not so: `listed`), and whether
   *  it has a value (and what that looks like). The same as the Search app's builder (#1486). */
  function opsOf(kind) {
    if (kind === "number") return [
      { op: "eq", says: "=", hint: "120" }, { op: "ne", says: "≠", hint: "120" }, { op: "gt", says: ">", hint: "120" },
      { op: "ge", says: "≥", hint: "120" }, { op: "lt", says: "<", hint: "120" }, { op: "le", says: "≤", hint: "120" },
      { op: "between", says: "between", hint: "20..60" }, ...PRESENCE];
    if (kind === "year") return opsOf("number").map((o) => (o.hint ? { ...o, hint: o.op === "between" ? "1900..1950" : "1900" } : o));
    if (kind === "boolean") return [{ op: "true", says: "is yes" }, { op: "false", says: "is no" }, ...PRESENCE];
    // Whether the day itself is in is said in the list (#2215).
    const day = "YYYY-MM-DD, or with a time: YYYY-MM-DDThh:mm";
    if (kind === "date") return [{ op: "on", says: "on", hint: day }, { op: "from", says: "from", listed: "from (included)", hint: day },
      { op: "until", says: "until", listed: "until (included)", hint: day }, { op: "before", says: "before", listed: "before (not included)", hint: day },
      { op: "after", says: "after", listed: "after (not included)", hint: day }, ...PRESENCE];
    // A reference or an IRI: its label or its IRI holds the text (#1217).
    if (kind === "reference" || kind === "iri") return [{ op: "contains", says: "contains", hint: "label or IRI" }, ...PRESENCE];
    // A geometry or a nested object: only whether there is one.
    if (kind === "geometry" || kind === "object") return PRESENCE;
    return [{ op: "contains", says: "contains", hint: "text" }, { op: "is", says: "is", hint: "exact text" },
      { op: "starts", says: "starts with", hint: "text" }, ...PRESENCE];
  }
  /** A chip from the link's `f` (`key op value`), checked against the class's keys; or null. */
  function chipOf(cls, text) {
    const m = /^(\S+)\s+(\S+)(?:\s+(.*))?$/.exec(String(text || "").trim());
    if (!m) return null;
    return chip(cls, m[1], m[2], m[3]);
  }
  /** A chip `{key, op, value}` when the key is one of the class's, the op one of its kind's
   *  and the value fits it; otherwise null. */
  function chip(cls, key, op, value) {
    const p = cls.properties.find((x) => x.key === key);
    const o = p && opsOf(p.kind).find((x) => x.op === op);
    if (!o) return null;
    if (!o.hint) return { key, op };
    const pointed = window.TripleTrailKit.pointed;
    const v = p.kind === "number" ? String(value == null ? "" : value).split("..").map(pointed).join("..") : String(value == null ? "" : value).trim();
    if (!v) return null;
    if ((p.kind === "number" || p.kind === "year") && !(op === "between" ? /^-?\d+(\.\d+)?\s*\.\.\s*-?\d+(\.\d+)?$/ : /^-?\d+(\.\d+)?$/).test(v)) return null;
    if (p.kind === "date" && !/^\d{4}(-\d{2}(-\d{2}([T ][\d:.]+(Z|[+-]\d{2}:?\d{2})?)?)?)?$/.test(v)) return null;
    return { key, op, value: op === "between" ? v.replace(/\s+/g, "") : v };
  }
  /** How a chip reads: "maxSpeed ≥ 120", "electrified is yes", "lengthKm between 20–60". */
  function chipText(cls, c) {
    const p = cls.properties.find((x) => x.key === c.key);
    const o = opsOf(p ? p.kind : "").find((x) => x.op === c.op) || { says: c.op };
    const name = p ? headingOf(cls, p) : c.key;
    return name + " " + o.says + (c.value == null ? "" : " " + (c.op === "between" ? c.value.replaceAll("..", "–") : c.value));
  }

  /** The search the grid runs: its class, the chips, the search box's text and the sort. */
  function searchModel(sorters) {
    const keys = columnsOf(state.cls);
    const m = { class: state.cls.id, where: (state.chips || []).map((c) => ({ ...c })), show: keys.map((p) => p.key) };
    if (state.q) m.q = state.q;
    if (state.ids) m.ids = state.ids;
    const s = (sorters || [])[0];
    if (s) m.sort = { key: s.field === "_label" ? "label" : s.field, desc: s.dir === "desc" };
    return m;
  }

  /** `/search/results` for the model `m`, with `extra` parameters. A model with `ids` (#1494)
   *  goes as a form in a POST: 1,000 IRIs make an address longer than most proxies take. */
  function results(m, extra) {
    const p = { m: JSON.stringify(m), ...extra };
    return m.ids ? ui.api("POST", base() + "/search/results", { form: p }) : ui.api("GET", base() + "/search/results", { params: p });
  }

  /** A cell's value as text: a resource by its label, several values joined. */
  function cellText(v) {
    if (v == null) return "";
    if (Array.isArray(v)) return v.map(cellText).join(", ");
    if (typeof v === "object") return v.label || v.iri || "";
    if (v === true) return "yes";
    if (v === false) return "no";
    return String(v);
  }

  async function grid() {
    const box = document.getElementById("records-grid");
    if (!box || !state.cls) return;
    const c = state.cls;
    const keys = columnsOf(c);
    const count = el("span", { class: "muted small", id: "records-count", role: "status" });
    const holder = el("div", { class: "records-table", id: "records-table" });
    // Fitting the columns (#1217): the header's right-click menu, and the ⋯ menu for the keys.
    const fit = (how) => { if (state.table) fitColumns(state.table, holder, how); };
    // The ⋯ menu (#1261): what the head had as buttons of equal weight, CSV and SPARQL first.
    const more = el("details", { class: "records-more" });
    const close = () => { more.open = false; more.querySelector("summary").focus(); };
    const item = (id, text, title, run) => el("button", { type: "button", class: "btn small", id, title, onclick: () => { more.open = false; run(); } }, text);
    const csv = item("records-csv", "Download CSV", "The filtered records as CSV (up to 10,000)", () => download());
    const sparql = item("records-sparql", "Open as SPARQL", "Open the grid's query on the Query page", () => openSparql());
    const shown = el("fieldset", { class: "records-more-columns" }, el("legend", { class: "small" }, "Columns shown"),
      keys.map((p) => el("label", { class: "small" }, el("input", { type: "checkbox", checked: true, "data-key": p.key,
        onchange: (e) => { const col = state.table && state.table.getColumn(p.key); if (col) { if (e.target.checked) col.show(); else col.hide(); } } }), " ", p.title || p.key)));
    more.append(
      el("summary", { class: "btn small", "aria-label": "More actions: CSV, Import CSV, Open as SPARQL, columns", title: "More: CSV, Import CSV, Open as SPARQL, columns" }, "⋯"),
      el("div", { class: "records-more-menu", role: "group", "aria-label": "More actions" },
        csv,
        c.writable && window.TripleTrailRecordImport ? item("records-import", "Import CSV…", "Create or change records from a CSV file (#1155)",
          () => window.TripleTrailRecordImport.open(ui, { ds: state.ds, cls: c,
            // The class's count changes too: the classes are read again, then the grid.
            imported: () => { if (state.cls && state.cls.id === c.id) reclass(state.cls); },
            // Show them in the grid (#1494): the grid keeps to the imported records.
            show: (ids) => { if (state.cls && state.cls.id === c.id) { state.ids = ids; refilter(); } recount(); } })) : null,
        // A column is a property shape of the class's node shape (#1487): added as the Shapes
        // page adds one, then the classes are read again for the new column.
        c.writable && c.shape && window.TripleTrailRecordColumn ? item("records-add-column", "Add a column…", "Add a property to the class's node shape, as a new column",
          () => {
            if (state.gridEdit && state.gridEdit.hasChanges()) { ui.toast("Save or discard the changes in the grid first.", "bad"); return; }
            window.TripleTrailRecordColumn.open(ui, { ds: state.ds, cls: c, classes: state.classes, added: () => reclass(c) });
          }) : null,
        sparql,
        el("hr"),
        item("records-fit-page", "Fit columns to the page", "Each column in proportion, to fill the grid", () => fit("page")),
        item("records-fit-content", "Fit to content", "Each column as wide as its values", () => fit("content")),
        // Pages in place of scrolling (#1263), kept in the browser.
        el("label", { class: "small records-paging", title: "Page through the records instead of loading more as you scroll" },
          el("input", { type: "checkbox", id: "records-paging", checked: paged(), onchange: (e) => {
            if (state.gridEdit && state.gridEdit.hasChanges()) { e.target.checked = !e.target.checked; ui.toast("Save or discard the changes first.", "bad"); return; }
            keepPaged(e.target.checked);
            grid();
          } }), " Pages instead of scrolling"),
        shown));
    more.addEventListener("keydown", (e) => { if (e.key === "Escape" && more.open) { e.preventDefault(); e.stopPropagation(); close(); } });
    // Editing in the grid (#1153, records-grid.js): a writable class's cells, saved together.
    const Grid = window.TripleTrailRecordGrid;
    const canEdit = !!(c.writable && c.rest && Grid && keys.some((p) => Grid.editable(c, p)));
    const editing = !!(canEdit && state.editing);
    const bar = el("div", { class: "records-pending", id: "records-pending", role: "status", hidden: true });
    const toggle = canEdit ? el("button", { type: "button", class: "btn small", id: "records-edit-cells", "aria-pressed": String(editing),
      title: editing ? "Back to opening records with a click" : "Edit the values in the grid, and save them together",
      onclick: () => {
        if (state.gridEdit && state.gridEdit.hasChanges()) { ui.toast("Save or discard the changes first.", "bad"); return; }
        state.editing = !editing;
        grid();
      } }, editing ? "Done editing" : "Edit cells") : null;
    // The search box and the chips (#1261), under the head.
    const name = c.title || c.id;
    const plural = /s$/i.test(name) ? name.toLowerCase() : name.toLowerCase() + "s";
    let typing = null;
    const search = el("input", { type: "search", id: "records-search", class: "records-search", value: state.q,
      placeholder: "Search " + plural + " by name or IRI", "aria-label": "Search " + plural + " by name or IRI",
      oninput: () => { clearTimeout(typing); typing = setTimeout(() => searchFor(search.value), 400); },
      onkeydown: (e) => { if (e.key === "Enter") { e.preventDefault(); clearTimeout(typing); searchFor(search.value); } } });
    const chips = el("div", { class: "records-chips", id: "records-chips", role: "group", "aria-label": "Filters" });
    const adder = filterAdder(c, filterKeysOf(c), (made) => { state.chips = [...state.chips, made]; refilter(); });
    box.replaceChildren(
      el("div", { class: "records-grid-head" }, el("h2", {}, name), count, el("span", { class: "grow" }), toggle, more,
        c.writable ? el("button", { type: "button", class: "btn small primary", id: "records-new", onclick: () => edit(null) }, "+ New " + name) : null),
      el("div", { class: "records-filter-bar" }, search, chips, adder),
      bar, holder);
    drawChips();
    let last = null; // the search of the page shown
    // Read with the caller's token (a plain link would carry none), then saved from a blob.
    const download = async () => {
      if (!last) return;
      try {
        const text = await results(last, { f: "csv", limit: "10000" });
        const url = URL.createObjectURL(new Blob([text], { type: "text/csv;charset=utf-8" }));
        const a = el("a", { href: url, download: (c.id || "records") + ".csv" });
        document.body.append(a);
        a.click();
        a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
      } catch (e) { ui.toast(e.message, "bad"); }
    };
    const openSparql = async () => {
      if (!last) return;
      try {
        const text = last.ids ? await ui.api("POST", base() + "/search/sparql", { form: { m: JSON.stringify(last) } }) : await ui.api("GET", base() + "/search/sparql?m=" + enc(JSON.stringify(last)));
        try { sessionStorage.setItem("tripletrail-open-query", text); } catch (e) { /* the query page opens empty */ }
        ui.go("query/" + enc(state.ds));
      } catch (e) { ui.toast(e.message, "bad"); }
    };
    try { await tabulator(); } catch (e) { holder.replaceChildren(el("p", { class: "error" }, e.message)); return; }
    if (state.table) { try { state.table.destroy(); } catch (e) { /* gone with its element */ } }
    const undo = state.undo && state.undo.ds === state.ds && state.undo.cls === c.id ? state.undo.batch : null;
    const cells = editing ? Grid.setup(ui, { ds: state.ds, cls: c, bar, undo, table: () => state.table,
      keys, model: () => last || searchModel([]),
      reload: written,
      saved: (batch) => { state.undo = batch ? { ds: state.ds, cls: c.id, batch } : null; } }) : null;
    state.gridEdit = cells;
    const menu = [
      { label: "Fit columns to the page", action: () => fit("page") },
      { label: "Fit to content", action: () => fit("content") },
    ];
    const size = pageSize();
    const pages = paged();
    // Scrolling: a light footer says which records are loaded (#1263).
    const loaded = el("span", { class: "records-loaded", id: "records-loaded" });
    const table = new window.Tabulator(holder, {
      // Each column as wide as its content, filler after the last (#1379): a stretched last
      // column put its right-aligned numbers under the record drawer.
      layout: "fitData",
      height: "100%",
      // A class whose members are all blank nodes (#1382): none has an IRI to list or open.
      placeholder: c.blankNodes
        ? "No records: this class's members are blank nodes, which have no IRI to list. Describe shows them on the resources they belong to."
        : el("span", { class: "records-none" }, window.TripleTrailKit.elsewhere([c], state.ds) || "No records"),
      index: "iri",
      ...(pages
        ? { pagination: true, paginationMode: "remote", paginationSize: size, paginationSizeSelector: SIZES }
        : { progressiveLoad: "scroll", paginationSize: BLOCK, footerElement: loaded }),
      sortMode: "remote",
      filterMode: "remote",
      headerFilterLiveFilterDelay: 500,
      ajaxURL: base() + "/search/results",
      ajaxRequestFunc: async (url, config, params) => {
        const m = searchModel(params.sort);
        const rows = pages ? (SIZES.includes(params.size) ? params.size : size) : BLOCK;
        // Scrolling: a new sort or filter starts again from the top, so the grid does not
        // load the next blocks at once (#1263).
        if (!pages && (params.page || 1) === 1) { const h = holder.querySelector(".tabulator-tableholder"); if (h) h.scrollTop = 0; }
        if (pages) keepPageSize(rows);
        const offset = ((params.page || 1) - 1) * rows;
        const out = await results(m, { limit: String(rows), offset: String(offset) });
        last = m;
        state.total = out.count;
        // "11 of 12 records" while a search or a chip narrows the class.
        const narrow = m.q || m.where.length || m.ids;
        // The rail says what the heading says (#2234).
        if (!narrow && c.count !== out.count) { c.count = out.count; if (state.cls === c) navigator(); }
        const all = narrow ? c.count : null;
        count.textContent = all != null && all !== out.count
          ? ui.fmtNum(out.count) + " of " + ui.fmtNum(all) + (all === 1 ? " record" : " records")
          : ui.fmtNum(out.count) + (out.count === 1 ? " record" : " records");
        // A record without a label goes by its IRI's local name (#1262).
        const data = out.rows.map((r) => ({ iri: r.iri, _label: r.label || shortName(r.iri), _short: !r.label, _more: r.moreValues || {}, ...r.values }));
        // Scrolling stops at CAP records, so the page's memory stays bounded.
        const reach = pages ? out.count : Math.min(out.count, CAP);
        return { last_page: Math.max(1, Math.ceil(reach / rows)), data: cells ? cells.loaded(data) : data };
      },
      // In edit mode a cell is chosen with a click or the arrow keys, and edited with a
      // double-click or Enter (below); Esc cancels an edit.
      ...(editing ? { selectableRange: 1, selectableRangeColumns: false, selectableRangeRows: false, editTriggerEvent: "dblclick" } : {}),
      // The record open in the drawer is marked in the grid (#1260).
      rowFormatter: (row) => selectRow(row),
      columnDefaults: { headerContextMenu: menu },
      columns: [
        // The first column is headed by the class's name (#1262).
        { title: "Label", titleFormatter: () => document.createTextNode(c.title || c.id), field: "_label", frozen: !editing, formatter: (cell) => {
          const r = cell.getRow().getData();
          return el("a", { class: "records-name" + (r._short ? " records-short" : ""), href: "/$/ui/records/" + enc(state.ds) + "?class=" + enc(c.id) + "&iri=" + enc(r.iri), title: r.iri, "data-iri": r.iri,
            onclick: (e) => { e.preventDefault(); if (!e.ctrlKey && !e.metaKey) record(r.iri); } }, r._label);
        }, ...(cells ? cells.label() : {}) },
        // Titles and cells come from the shapes and the data: Tabulator takes a string as HTML,
        // so both are given as text nodes.
        ...keys.map((p) => ({ title: p.key, titleFormatter: () => document.createTextNode(p.title || p.key),
          field: p.key, headerSort: p.single,
          hozAlign: p.kind === "number" || p.kind === "year" ? "right" : "left",
          formatter: (cell) => {
            const out = readable(p, cell.getValue()), more = moreValues(cell.getRow().getData(), p.key);
            if (more) out.append(more);
            return out;
          },
          ...(cells ? cells.column(p) : {}) })),
      ],
    });
    table.on("tableBuilt", () => {
      window.TripleTrailKit.gridRoles(holder);
      holder.querySelector(".tabulator-page-size")?.setAttribute("aria-label", "Records per page");
    });
    // Ctrl+click (⌘ on a Mac) on an IRI describes it in place, in the record panel, and
    // Ctrl+Shift+click shows what links to it first (#1217), as the Query page's table does.
    holder.addEventListener("click", (e) => {
      if (!(e.ctrlKey || e.metaKey) || e.button !== 0) return;
      const iri = iriAt(e.target, table);
      if (!iri) return;
      e.preventDefault();
      e.stopPropagation();
      describeIri(iri, e.shiftKey);
    }, true);
    holder.addEventListener("keydown", (e) => {
      if (e.key !== "Enter" || !(e.ctrlKey || e.metaKey) || e.target.closest(".tabulator-header")) return;
      let iri = e.target.dataset && e.target.dataset.iri;
      if (!iri && cells) {
        const range = table.getRanges()[0];
        const cell = range && range.getCells().flat()[0];
        iri = cell && (cell.getField() === "_label" ? cell.getRow().getData().iri : firstIri(cell.getValue()));
      }
      if (!iri) return;
      e.preventDefault();
      e.stopPropagation();
      describeIri(iri, e.shiftKey);
    }, true);
    if (cells) {
      table.on("cellEdited", (cell) => cells.edited(cell));
      holder.addEventListener("mousedown", cells.pressed, true);
      holder.addEventListener("keydown", cells.typed, true);
      holder.addEventListener("keydown", (e) => {
        if (e.key !== "Enter" || e.target.closest(".records-cell-editor") || e.target.closest(".tabulator-header")) return;
        const range = table.getRanges()[0];
        const cell = range && range.getCells().flat()[0];
        if (!cell) return;
        e.preventDefault();
        if (cells.canEdit(cell)) cell.edit();
        else cells.explain(cell);
      });
    } else {
      table.on("rowClick", (e, row) => {
        const a = e.target.closest("a");
        if ((!a || a.classList.contains("records-iri")) && !e.ctrlKey && !e.metaKey) record(row.getData().iri);
      });
    }
    // A new page, sort or filter: the drawer's place in the grid is read again.
    table.on("dataProcessed", () => { position(); if (!pages) sayLoaded(table, loaded); });
    state.table = table;
  }

  /** The scrolling grid's footer: "1–200 of 12,345", and a note at the cap (#1263). */
  function sayLoaded(t, box) {
    let n = 0;
    try { n = t.getDataCount(); } catch (e) { /* not built yet */ }
    const total = state.total == null ? n : state.total;
    if (!total) { box.textContent = ""; return; }
    box.textContent = (n ? "1–" + ui.fmtNum(n) : "0") + " of " + ui.fmtNum(total)
      + (n >= CAP && total > n ? ": the grid stops here; narrow the search, or switch to pages in the ⋯ menu" : "");
  }

  // ---------- the search box and the chips (#1261) ----------
  /** Reads the grid's records again. A grid just made is built in the next task and reads them
   *  then, with the search and the chips as they are by that time: asked before, Tabulator
   *  fails on parts it has not got yet (#2147). */
  function reread() {
    if (state.table && state.table.initialized) state.table.setData();
  }
  /** After a write: the grid's records and the rail's numbers. */
  function written() {
    reread();
    recount();
  }
  /** Reads the rail's numbers again after a write (#2234), and once more a little later: the
   *  server counts large classes on the side, and answers the counts it had until then. */
  async function recount(again = true) {
    const { ds } = state;
    let fresh;
    try { fresh = (await ui.api("GET", base() + "/search/classes")).classes; } catch (e) { return; }
    if (!state || state.ds !== ds) return;
    const counts = new Map(fresh.map((c) => [c.class, c.count]));
    for (const c of state.classes) if (c !== state.cls || state.total == null || narrowed()) c.count = counts.has(c.class) ? counts.get(c.class) : 0;
    navigator();
    if (again) setTimeout(() => { if (state && state.ds === ds) recount(false); }, 2500);
  }
  /** Whether a search or a chip leaves records out of the grid. */
  const narrowed = () => !!state.q || state.chips.length > 0 || !!state.ids;
  /** Reads the grid again from its first page, after the search or the chips changed. */
  function refilter() {
    writeLink();
    drawChips();
    const t = state.table;
    if (!t) return;
    if (paged() && Number(t.getPage()) > 1) t.setPage(1);
    else reread();
  }
  function searchFor(text) {
    const q = String(text || "").trim();
    if (q === state.q) return;
    state.q = q;
    refilter();
  }
  /** The chips, each with × (named after what it removes). */
  function drawChips() {
    const box = document.getElementById("records-chips");
    if (!box || !state.cls) return;
    const imported = state.ids ? el("span", { class: "records-chip", id: "records-imported-chip" },
      el("span", {}, "Imported just now (" + ui.fmtNum(state.ids.length) + ")"),
      el("button", { type: "button", class: "records-chip-x", "aria-label": "Remove the filter Imported just now", title: "Remove",
        onclick: () => { state.ids = null; refilter(); document.getElementById("records-add-filter-btn")?.focus(); } }, "×")) : null;
    box.replaceChildren(...(imported ? [imported] : []), ...state.chips.map((c, i) => {
      const text = chipText(state.cls, c);
      return el("span", { class: "records-chip" }, el("span", {}, text),
        el("button", { type: "button", class: "records-chip-x", "aria-label": "Remove the filter " + text, title: "Remove",
          onclick: () => {
            state.chips = state.chips.filter((_, j) => j !== i);
            refilter();
            (document.querySelector("#records-chips .records-chip-x") || document.getElementById("records-add-filter-btn"))?.focus();
          } }, "×"));
    }));
  }
  /** + Filter: a small form that picks a column, an operator fitting its kind and a value. */
  function filterAdder(cls, keys, made) {
    const wrap = el("details", { class: "records-add-filter", id: "records-add-filter" });
    const key = el("select", { id: "records-filter-key", "aria-label": "Column" }, keys.map((p) => el("option", { value: p.key }, headingOf(cls, p))));
    const op = el("select", { id: "records-filter-op", "aria-label": "Operator" });
    const value = el("input", { type: "text", id: "records-filter-value", "aria-label": "Value" });
    const said = el("span", { class: "small error", role: "status" });
    const kindOf = () => (keys.find((p) => p.key === key.value) || {}).kind;
    const ops = () => {
      op.replaceChildren(...opsOf(kindOf()).map((o) => el("option", { value: o.op }, o.listed || o.says)));
      hint();
    };
    const hint = () => {
      const o = opsOf(kindOf()).find((x) => x.op === op.value) || {};
      value.hidden = !o.hint;
      value.placeholder = o.hint || "";
    };
    key.onchange = ops;
    op.onchange = hint;
    const add = () => {
      const c = chip(cls, key.value, op.value, value.value);
      if (!c) {
        const p = keys.find((x) => x.key === key.value);
        said.textContent = (p ? headingOf(cls, p) : key.value) + " takes " + expects(p && p.kind, op.value) + ".";
        value.focus();
        return;
      }
      said.textContent = "";
      value.value = "";
      wrap.open = false;
      made(c);
      wrap.querySelector("summary").focus();
    };
    value.onkeydown = (e) => { if (e.key === "Enter") { e.preventDefault(); add(); } };
    wrap.addEventListener("keydown", (e) => { if (e.key === "Escape" && wrap.open) { e.preventDefault(); e.stopPropagation(); wrap.open = false; wrap.querySelector("summary").focus(); } });
    wrap.addEventListener("toggle", () => { if (wrap.open) key.focus(); });
    wrap.append(
      el("summary", { class: "btn small ghost records-add-filter-btn", id: "records-add-filter-btn" }, "+ Filter"),
      el("div", { class: "records-add-filter-form", role: "group", "aria-label": "Add a filter" }, key, op, value,
        el("button", { type: "button", class: "btn small primary", id: "records-filter-add", onclick: add }, "Add filter"), said));
    ops();
    return wrap;
  }

  // ---------- the drawer's place in the grid (#1260) ----------
  function selectRow(row) {
    const on = !!state.iri && row.getData().iri === state.iri;
    const node = row.getElement();
    node.classList.toggle("records-row-selected", on);
    node.setAttribute("aria-selected", String(on));
  }
  /** Marks the record's row, and shows where it is in the grid: "3 of 11" and ↑/↓ that can go.
   *  The drawer starts at the table's top, so the grid's buttons stay in reach. */
  function position() {
    const box = document.getElementById("records-record");
    const holder = document.getElementById("records-table");
    if (box && holder && !window.matchMedia("(max-width: 760px)").matches) box.style.top = holder.offsetTop + "px";
    else if (box) box.style.top = "";
    const t = state && state.table;
    let at = null;
    if (t) {
      let rows = [];
      try { rows = t.getRows("active"); } catch (e) { /* not built yet */ }
      rows.forEach(selectRow);
      const i = state.iri ? rows.findIndex((r) => r.getData().iri === state.iri) : -1;
      if (i >= 0) {
        const total = state.total == null ? rows.length : state.total;
        if (paged()) {
          const page = Number(t.getPage()) || 1;
          const size = Number(t.getPageSize()) || rows.length;
          at = { i, rows, page, n: (page - 1) * size + i + 1, total, last: Number(t.getPageMax()) || 1 };
        } else {
          // Scrolling: every loaded record is a row; past the last, the next block loads.
          const more = (Number(t.getPage()) || 1) < (Number(t.getPageMax()) || 1);
          at = { i, rows, page: 1, n: i + 1, total, last: more ? 2 : 1, scroll: true };
        }
      }
    }
    const said = document.getElementById("records-position");
    const prev = document.getElementById("records-prev");
    const next = document.getElementById("records-next");
    if (said) said.textContent = at ? ui.fmtNum(at.n) + " of " + ui.fmtNum(at.total) : "";
    if (prev) prev.disabled = !at || (at.i === 0 && at.page <= 1);
    if (next) next.disabled = !at || (at.i === at.rows.length - 1 && at.page >= at.last);
    return at;
  }
  /** Opens the previous (-1) or next (+1) record of the grid, over its pages. */
  async function step(d) {
    const t = state.table;
    const at = position();
    if (!t || !at) return;
    let rows = at.rows;
    let j = at.i + d;
    if (at.scroll && j >= rows.length) {
      if (at.last < 2) return;
      try { await t.nextPage(); } catch (e) { return; }
      rows = t.getRows("active");
    } else if (j < 0 || j >= rows.length) {
      const page = at.page + d;
      if (page < 1 || page > at.last) return;
      await t.setPage(page);
      rows = t.getRows("active");
      j = d < 0 ? rows.length - 1 : 0;
    }
    const r = rows[j];
    if (r) await record(r.getData().iri, { focus: d < 0 ? "records-prev" : "records-next" });
  }

  // ---------- the grid's columns and IRIs (#1217) ----------
  /** The first IRI of a cell's value: a reference's, or a text that is one. */
  function firstIri(v) {
    if (Array.isArray(v)) { for (const x of v) { const i = firstIri(x); if (i) return i; } return null; }
    if (v && typeof v === "object") return v.iri || v.id || null;
    return typeof v === "string" && /^[a-z][a-z0-9+.-]*:\S+$/i.test(v) ? v : null;
  }
  /** The IRI under a click: a value's link, else the first of its cell (the row's, in Label). */
  function iriAt(target, table) {
    const own = target.closest("[data-iri]");
    if (own) return own.dataset.iri;
    const el = target.closest(".tabulator-cell");
    if (!el) return null;
    const row = el.closest(".tabulator-row");
    const r = row && table.getRows().find((x) => x.getElement() === row);
    if (!r) return null;
    const field = el.getAttribute("tabulator-field");
    return field === "_label" ? r.getData().iri : firstIri(r.getData()[field]);
  }
  /**
   * Describes an IRI in the record panel, as the Query page's table does: its own values, or
   * with `incoming` (Ctrl+Shift+click) the resources that link to it first.
   */
  function describeIri(iri, incoming) {
    // A reference may be of any class: the record's own is found from what it is (#1500).
    record(iri, { incoming, cls: null });
  }

  /** The class `iri` is shown and edited as (#1500): the grid's when it is one of `types` (the
   *  record's classes, from describe), else the first class of the list it is, writable first. */
  function classOf(types) {
    const is = new Set((types || []).map((k) => k.iri));
    if (state.cls && is.has(state.cls.class)) return state.cls;
    const known = state.classes.filter((c) => is.has(c.class));
    return known.find((c) => c.writable) || known[0] || null;
  }
  /**
   * A cell as people read it (#1262): a reference as chips, a boolean as Yes or No, a number
   * with its shape's unit; other values as text. The CSV keeps the raw values.
   */
  function readable(p, v) {
    if (p.kind === "reference" || p.kind === "iri") return iriLinks(v);
    const list = Array.isArray(v) ? v : v == null || v === "" ? [] : [v];
    const out = document.createDocumentFragment();
    list.forEach((x, i) => {
      if (i) out.append(", ");
      if (x === true || x === "true") out.append(el("span", { class: "records-yes" }, el("span", { "aria-hidden": "true" }, "✓ "), "Yes"));
      else if (x === false || x === "false") out.append(el("span", { class: "records-no" }, "No"));
      else if (p.kind === "number" && typeof x !== "object") {
        out.append(el("span", { class: "records-num" }, String(x), p.unit ? el("span", { class: "records-unit" }, " " + p.unit) : null));
      } else out.append(cellText(x));
    });
    return out;
  }
  /** "+2 more" after a cell's values when the record has others (#2419), or null. */
  function moreValues(row, key) {
    const n = (row._more || {})[key];
    return n ? el("span", { class: "muted small records-more-values", title: "The record has " + n + " more. Open it to see them all." }, " +" + n + " more") : null;
  }
  /** A reference or IRI cell: each value a chip that links to its describe page (Ctrl+click describes it). */
  function iriLinks(v) {
    const list = (Array.isArray(v) ? v : v == null || v === "" ? [] : [v]);
    const out = document.createDocumentFragment();
    list.forEach((x, i) => {
      const iri = firstIri(x);
      const text = x && typeof x === "object" && x.label ? x.label : iri ? shortName(iri) : cellText(x);
      if (!iri) { if (i) out.append(", "); out.append(text); return; }
      out.append(el("a", { class: "records-iri records-ref", href: base() + "/describe?iri=" + enc(iri), "data-iri": iri, title: iri + " (Ctrl+click: describe it; Ctrl+Shift+click: what links to it)",
        onclick: (e) => { if (!e.ctrlKey && !e.metaKey) e.preventDefault(); } }, text));
    });
    return out;
  }
  /** Fits the columns to the page (each in proportion to its width now) or to their content. */
  function fitColumns(table, holder, how) {
    const columns = table.getColumns().filter((c) => c.isVisible());
    if (how === "content") { for (const c of columns) c.setWidth(true); return; }
    const room = holder.clientWidth - 2;
    const total = columns.reduce((n, c) => n + c.getWidth(), 0) || 1;
    for (const c of columns) c.setWidth(Math.max(40, Math.floor(c.getWidth() * room / total)));
  }

  // ---------- the record, in the drawer (#1260) ----------
  /** Says that something else opens in the drawer, or that it closes; answers whether that is
   *  still the last thing. What was asked for before it is not drawn over it (#1980). */
  function turn() {
    const of = state;
    const mine = of.turn = (of.turn || 0) + 1;
    return () => state === of && of.turn === mine;
  }
  /** Closes the drawer; with `back`, focus goes back to the record's row in the grid. */
  function closeRecord(back) {
    const box = document.getElementById("records-record");
    const iri = state && state.iri;
    if (state) turn();
    if (box) {
      const had = !box.hidden;
      box.hidden = true;
      box.classList.remove("records-editing", "records-drawer-wide");
      box.replaceChildren();
      if (had && back && iri && state.table) {
        const link = [...document.querySelectorAll("#records-table .tabulator-row a[data-iri]")].find((a) => a.dataset.iri === iri);
        if (link) link.focus();
      }
    }
  }
  /** Closes the record: the drawer, the link's `iri` and the row's mark. */
  function shut() {
    closeRecord(true);
    state.iri = null;
    writeLink();
    position();
  }

  /** A value of the describe view as the form module takes it: an IRI with its label, or a literal's text. */
  const valueOf = (v) => (v.type === "uri" ? { value: v.value, label: v.label || null } : v.type === "bnode" ? "…" : v.value);

  /** Where the rail is above the grid, the drawer may be below the window's top: brings it into
   *  view (#803), once as it opens and again when it is drawn. A phone's drawer covers the page. */
  function reveal(box) {
    if (!window.matchMedia("(max-width: 1000px) and (min-width: 761px)").matches) return;
    const top = box.getBoundingClientRect().top;
    if (top < 0 || top > window.innerHeight * 0.5) box.scrollIntoView({ block: "start" });
  }

  /** The drawer's first lines: ↑/↓ through the grid, where the record is in it, and ×. */
  function drawerNav() {
    return el("div", { class: "records-drawer-nav" },
      el("button", { type: "button", class: "btn small ghost", id: "records-prev", "aria-label": "Previous record", title: "Previous record", onclick: () => step(-1) }, "↑"),
      el("button", { type: "button", class: "btn small ghost", id: "records-next", "aria-label": "Next record", title: "Next record", onclick: () => step(1) }, "↓"),
      el("span", { class: "muted small", id: "records-position", role: "status" }),
      el("span", { class: "grow" }),
      el("button", { type: "button", class: "btn small ghost", id: "records-close", "aria-label": "Close the record", title: "Close (Esc)", onclick: () => shut() }, "×"));
  }
  /** Draws the drawer's record under its ↑/↓ bar. A bar that is there stays in the page: a press
   *  on a button that is taken out before its release is no click (#1952). */
  function drawRecord(box, ...parts) {
    const nav = box.querySelector(":scope > .records-drawer-nav");
    if (!nav) { box.replaceChildren(drawerNav(), ...parts); return; }
    for (const child of [...box.childNodes]) if (child !== nav) child.remove();
    box.append(...parts);
  }

  /** The record `iri` in the drawer; with `incoming`, its Linked from tab (#1217); `focus` names
   *  the element that takes the focus once it is drawn (the heading by default). */
  async function record(iri, { incoming = false, focus = null, cls: asked } = {}) {
    const current = turn();
    state.iri = iri;
    // Focus moves to the record only while the person has done nothing else since (#1530).
    const since = state.acted || 0;
    const mayFocus = () => (state.acted || 0) === since;
    // The record's class: the grid's unless said otherwise; null when it is found below.
    state.recCls = asked === undefined ? state.cls : asked;
    writeLink();
    const box = document.getElementById("records-record");
    if (!box) return;
    const opening = box.hidden;
    box.hidden = false;
    box.classList.remove("records-editing", "records-drawer-wide");
    box.removeAttribute("aria-label");
    box.setAttribute("aria-labelledby", "records-record-title");
    position();
    reveal(box);
    // While it is read, the drawer keeps its place and says so (its ↑/↓ stay where they were).
    const keep = !opening && focus && box.querySelector(".records-drawer-nav");
    if (keep) box.querySelector(".records-drawer-body")?.replaceChildren(el("p", { class: "muted small" }, "Reading the record…"));
    else drawRecord(box, el("h2", { id: "records-record-title", class: "visually-hidden" }, "Record"), el("p", { class: "muted small records-drawer-body" }, "Reading the record…"));
    position();
    if (focus) document.getElementById(focus)?.focus();
    // Whether the saved record breaks the shapes (#1054), asked while the record is read.
    const Edit = window.TripleTrailRecordEdit;
    let cls = state.recCls;
    const check = (c) => (c && c.writable && Edit ? Edit.violations(ui, { ds: state.ds, cls: c, iri }) : Promise.resolve(null));
    let flagging = check(cls);
    let view;
    try { view = await ui.api("GET", base() + "/describe", { params: { iri, format: "view", reader: "forms" } }); }
    catch (e) {
      if (!current()) return;
      // A record that is not (or no longer) there: said in the drawer; the grid stays as it is.
      drawRecord(box, el("h2", { id: "records-record-title", tabindex: "-1" }, shortName(iri)),
        el("p", { class: "muted small mono records-record-iri" }, iri),
        e.status === 404
          ? el("p", { class: "records-gone", role: "status" }, "This record is not in the dataset: it may have been deleted, or you may not read it.")
          : el("p", { class: "error" }, e.message));
      position();
      if (!focus && mayFocus()) box.querySelector("h2").focus({ preventScroll: true });
      return;
    }
    if (!current()) return;
    if (asked === null) {
      cls = state.recCls = classOf(view.classes);
      writeLink();
      flagging = check(cls);
    }
    const Forms = window.TripleTrailForms;
    const title = view.label || shortName(iri);
    const classes = (view.classes || []).map((k) => k.label || k.iri.replace(/^.*[#/]/, "")).join(", ");
    const gone = !(view.classes || []).length && !(view.groups || []).some((g) => g.rows && g.rows.length) && !(view.incoming || []).length;
    const geometries = (view.geometries || []);
    const sparql = el("button", { type: "button", class: "btn small", title: "Open the record's triples on the Query page", onclick: () => {
      // The IRI comes from the link: one that would break out of <…> is refused.
      if (!sparqlSafe(iri)) { ui.toast("This IRI cannot be written in SPARQL as it is.", "bad"); return; }
      try { sessionStorage.setItem("tripletrail-open-query", triplesQuery(iri)); } catch (e) { /* the query page opens empty */ }
      ui.go("query/" + enc(state.ds));
    } }, "Open as SPARQL");
    const openIn = el("details", { class: "records-open-in" },
      el("summary", { class: "btn small" }, "Open in ▾"),
      el("div", { class: "records-open-in-menu", role: "group", "aria-label": "Open the record in" },
        el("a", { class: "btn small", href: base() + "/describe?iri=" + enc(iri), target: "_blank", rel: "noopener" }, "Describe"),
        el("a", { class: "btn small", href: "/$/ui/explore/" + enc(state.ds) + "?iri=" + enc(iri) }, "Explore"),
        sparql));
    const actions = el("div", { class: "records-actions" },
      !gone && cls && cls.writable ? el("button", { type: "button", class: "btn small primary", id: "records-edit", onclick: () => edit(iri, view.label) }, "Edit") : null,
      geometries.length ? el("a", { class: "btn small", href: "/$/ui/map/" + enc(state.ds) + "?feature=" + enc(iri) }, "Map") : null,
      openIn);
    const head = el("div", { class: "records-record-head" },
      el("h2", { id: "records-record-title", tabindex: "-1" }, title),
      classes ? el("span", { class: "muted small records-record-class" }, classes) : null);
    const said = el("p", { class: "muted small mono records-record-iri" }, iri, " ", ui.copyButton(iri));
    if (gone) {
      drawRecord(box, head, said, el("p", { class: "records-gone", role: "status" },
        "This record is not in the dataset: it may have been deleted, or you may not read it."), actions);
      position();
      if (!focus && mayFocus()) head.querySelector("h2").focus({ preventScroll: true });
      return;
    }
    const drawn = []; // each row with its element, for the shapes' marks
    // The small map stands in for the geometry's WKT row (its WKT is one click away under it).
    const map = sketch(geometries);
    const shown = (r) => !(map && map.querySelector("svg") && /[#/](hasGeometry|hasDefaultGeometry)$/.test(r.property || ""));
    const groups = (view.groups || []).map((g) => ({ ...g, rows: (g.rows || []).filter(shown) })).filter((g) => g.rows.length).map((g) =>
      el("section", { class: "records-group records-section" }, el("h3", {}, g.label || "Properties"),
        g.rows.map((r, i) => {
          const node = row(r, Forms, "records-f-" + i + "-" + (r.key || ""));
          drawn.push({ r, node });
          return node;
        })));
    const note = el("p", { class: "records-flags", role: "status", hidden: true });
    // The marks go in before the record is drawn when the check is back in time, so that
    // they do not move it; a late answer adds them where the record still shows.
    // It started with the record's read: a little more wait, never long.
    const early = await Promise.race([flagging, new Promise((done) => setTimeout(() => done(undefined), 200))]);
    if (!current()) return;
    if (early !== undefined) mark(early, drawn, note, cls);
    else flagging.then((flags) => { if (current() && box.contains(head)) mark(flags, drawn, note, cls); });
    // A link's field on a record that cannot be edited: its row marked (#1157).
    const linked = state.field && cls && keyOf(cls, state.field);
    let hit = null;
    if (linked) {
      state.field = null;
      const path = cls.properties.find((p) => p.key === linked).path;
      hit = drawn.find(({ r }) => r.key === linked || r.key === path || "<" + r.property + ">" === path);
      if (hit) hit.node.classList.add("records-field-linked");
    }
    const links = (view.incoming || []).reduce((n, i) => n + (i.count || i.subjects.length), 0);
    const panes = {
      details: el("div", { class: "records-pane", id: "records-details", role: "tabpanel", "aria-labelledby": "records-tab-details", tabindex: "-1" },
        map,
        ...(groups.length ? groups : [el("p", { class: "muted" }, "Nothing to show for this record.")])),
      incoming: el("div", { class: "records-pane records-incoming", id: "records-incoming", role: "tabpanel", "aria-labelledby": "records-tab-incoming", tabindex: "-1", hidden: true },
        referencedBy(view)),
      triples: el("div", { class: "records-pane records-triples", id: "records-triples", role: "tabpanel", "aria-labelledby": "records-tab-triples", tabindex: "-1", hidden: true }),
    };
    const names = { details: "Details", incoming: "Linked from (" + ui.fmtNum(links) + (view.incomingTruncated ? "+" : "") + ")", triples: "Triples" };
    const tabs = {};
    const pick = (which, focusPane) => {
      for (const [k, t] of Object.entries(tabs)) {
        t.setAttribute("aria-selected", String(k === which));
        t.tabIndex = k === which ? 0 : -1;
        panes[k].hidden = k !== which;
      }
      if (which === "triples" && !panes.triples.dataset.read) { panes.triples.dataset.read = "1"; triples(iri, panes.triples); }
      if (focusPane) panes[which].focus({ preventScroll: true });
    };
    const order = Object.keys(panes);
    for (const k of order) {
      tabs[k] = el("button", { type: "button", role: "tab", class: "records-tab", id: "records-tab-" + k, "aria-controls": panes[k].id,
        onclick: () => pick(k),
        onkeydown: (e) => {
          const d = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
          if (!d) return;
          e.preventDefault();
          const next = order[(order.indexOf(k) + d + order.length) % order.length];
          pick(next);
          tabs[next].focus();
        } }, names[k]);
    }
    const tablist = el("div", { class: "records-tabs", role: "tablist", "aria-label": "Record" }, order.map((k) => tabs[k]));
    drawRecord(box, head, said, actions, note,
      el("div", { class: "records-drawer-body" }, tablist, panes.details, panes.incoming, panes.triples));
    pick(incoming ? "incoming" : "details", incoming && mayFocus());
    position();
    reveal(box);
    if (hit) queueMicrotask(() => hit.node.scrollIntoView({ block: "center" }));
    if (!mayFocus()) return;
    if (focus) document.getElementById(focus)?.focus({ preventScroll: true });
    else if (!incoming) head.querySelector("h2").focus({ preventScroll: true });
  }

  /** An IRI's last part, its name where it has no label (the IRI shows under it). */
  const shortName = (iri) => { const n = iri.replace(/^.*[#/]/, ""); try { return decodeURIComponent(n) || iri; } catch (e) { return n || iri; } };
  /** Whether an IRI can be written in SPARQL between <…> as it is. */
  const sparqlSafe = (iri) => !/[\s<>"{}|^`\\]/.test(iri);
  const triplesQuery = (iri) => "SELECT ?property ?value WHERE {\n  <" + iri + "> ?property ?value .\n}";

  /** The Triples tab: the record's own triples, read with the caller's token as Open as SPARQL
   *  would (at most 1,000). */
  async function triples(iri, box) {
    if (!sparqlSafe(iri)) { box.replaceChildren(el("p", { class: "muted small" }, "This IRI cannot be written in SPARQL as it is.")); return; }
    box.replaceChildren(el("p", { class: "muted small" }, "Reading the triples…"));
    let out;
    try { out = await ui.api("GET", base() + "/query", { params: { query: triplesQuery(iri) + " LIMIT 1001", format: "json" } }); }
    catch (e) { box.replaceChildren(el("p", { class: "error" }, e.message)); return; }
    const all = (out.results && out.results.bindings) || [];
    if (!all.length) { box.replaceChildren(el("p", { class: "muted small" }, "No triples with this record as their subject.")); return; }
    const term = (t) => (!t ? "" : t.type === "uri" ? t.value : t.type === "bnode" ? "_:" + t.value
      : JSON.stringify(t.value) + (t["xml:lang"] ? "@" + t["xml:lang"] : t.datatype && !/#string$/.test(t.datatype) ? "^^" + t.datatype.replace(/^.*[#/]/, "") : ""));
    box.replaceChildren(
      el("table", { class: "records-subtable records-triples-table" },
        el("thead", {}, el("tr", {}, el("th", { scope: "col" }, "Property"), el("th", { scope: "col" }, "Value"))),
        el("tbody", {}, all.slice(0, 1000).map((b) => el("tr", {},
          el("td", { title: b.property.value }, b.property.value.replace(/^.*[#/]/, "")),
          el("td", { class: "mono" }, b.value.type === "uri"
            ? el("a", { href: recordHref(b.value.value), title: b.value.value, onclick: (e) => { e.preventDefault(); record(b.value.value); } }, b.value.value)
            : term(b.value)))))),
      all.length > 1000 ? el("p", { class: "muted small" }, "The first 1,000; Open as SPARQL reads them all.") : null);
  }

  /** A small static map of the record's geometries (#1260), drawn from their WKT in WGS 84, with
   *  the WKT one click away. Nothing for a record without one. */
  function sketch(geometries) {
    if (!geometries.length) return null;
    const G = window.TripleTrailGeometry;
    const shapes = [];
    for (const g of geometries) {
      let shape = null;
      try { shape = G ? G.parseWkt(g.value) : null; } catch (e) { shape = null; }
      if (shape && !(shape instanceof Error)) shapes.push(shape);
    }
    const drawn = G && G.outline ? G.outline(shapes, 400, 140, 12) : null;
    const wkt = el("details", { class: "records-sketch-wkt small" }, el("summary", {}, "WKT"),
      geometries.map((g) => el("pre", { class: "mono" }, g.value)));
    if (!drawn || !drawn.length) return el("div", { class: "records-sketch" }, wkt);
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 400 140");
    svg.setAttribute("role", "img");
    svg.setAttribute("aria-label", "Map of the record's geometry");
    for (const d of drawn) {
      const node = document.createElementNS(ns, d.kind === "point" ? "circle" : "path");
      if (d.kind === "point") { node.setAttribute("cx", d.x); node.setAttribute("cy", d.y); node.setAttribute("r", "5"); }
      else node.setAttribute("d", d.d);
      node.setAttribute("class", "records-sketch-" + d.kind);
      svg.append(node);
    }
    return el("div", { class: "records-sketch" }, svg, wkt);
  }

  /** The record `iri` (null for a new one) in the edit form of records-edit.js (#82). */
  function edit(iri, label, field) {
    const box = document.getElementById("records-record");
    // The record's own class (#1500), the grid's for a new record.
    const cls = (iri && state.recCls) || state.cls;
    if (!box || !cls || !window.TripleTrailRecordEdit) return;
    const current = turn();
    box.hidden = false;
    // The form fills the drawer, widened for a geometry's map; Esc no longer closes it.
    box.classList.add("records-editing", "records-drawer-wide");
    box.removeAttribute("aria-labelledby");
    box.setAttribute("aria-label", iri ? "Edit " + (label || iri.replace(/^.*[#/]/, "") || iri) : "New record");
    // Opened from a finding (#1157): the form at that key, and an offer to check again after.
    const focus = field ? keyOf(cls, field) : null;
    state.field = null;
    reveal(box);
    Promise.resolve(window.TripleTrailRecordEdit.open(ui, {
      box, ds: state.ds, cls, iri, label: label || null, field: focus, current,
      // An answer that arrives once something else is open changes the grid only (#1980).
      saved: (id) => { written(); if (current()) record(id, { cls }).then(() => { if (focus) recheck(id, cls); }); },
      closed: () => { if (current()) { if (iri) record(iri, { cls }); else shut(); } },
      deleted: () => { if (current()) shut(); written(); },
    })).then(() => { if (current()) reveal(box); });
  }

  /** After a save from a finding (#1157): a button that checks the record against its shapes
   *  again (the edit form's dry check with no change), and says what it found. */
  function recheck(iri, cls) {
    const box = document.getElementById("records-record");
    if (!box || state.iri !== iri || box.classList.contains("records-editing")) return;
    const said = el("span", { class: "small", role: "status" });
    const go = el("button", { type: "button", class: "btn small", id: "records-recheck", onclick: async () => {
      go.disabled = true;
      said.textContent = "Checking…";
      const flags = await window.TripleTrailRecordEdit.violations(ui, { ds: state.ds, cls, iri });
      go.disabled = false;
      if (!flags) { said.textContent = "The record could not be checked."; return; }
      const unchecked = flags[window.TripleTrailRecordEdit.NOT_CHECKED];
      if (unchecked) { said.textContent = unchecked.join("; "); return; }
      const all = Object.entries(flags).flatMap(([k, list]) => list.map((m) => window.TripleTrailRecordEdit.withName(k, m)));
      said.textContent = all.length
        ? "It still breaks the shapes: " + sentences(all)
        : "It conforms to its shapes now.";
    } }, "Check it against its shapes again");
    const bar = el("p", { class: "records-recheck" }, "Saved. ", go, " ", said);
    const head = box.querySelector(".records-record-head");
    if (head) head.after(bar);
    else box.prepend(bar);
  }

  /** Marks the rows whose values break the shapes (#1054), each with the shape's message, and
   *  says above them that the record does; `flags` are messages by key (`violations` of
   *  records-edit.js). A message of no row shown is in that note. Nothing for no flags. */
  function mark(flags, drawn, note, cls) {
    const keys = Object.keys(flags || {});
    if (!keys.length) return;
    const unchecked = flags[window.TripleTrailRecordEdit.NOT_CHECKED];
    if (unchecked) {
      note.replaceChildren(el("span", { class: "records-flag-icon", "aria-hidden": "true" }, "⚠"), " " + unchecked.join("; "));
      note.hidden = false;
      return;
    }
    const paths = {};
    for (const p of (cls && cls.properties) || []) paths[p.key] = p.path;
    const placed = new Set();
    for (const { r, node } of drawn) {
      for (const k of keys) {
        // A row is a key of the class, or its path when a shape's group shows it under that.
        if (!k || !(r.key === k || (paths[k] && (r.key === paths[k] || "<" + r.property + ">" === paths[k])))) continue;
        node.lastChild.append(...flags[k].map((m) => flagged(m, window.TripleTrailRecordEdit.term(k, m))));
        node.classList.add("records-field-flagged");
        placed.add(k);
      }
    }
    const rest = keys.filter((k) => !placed.has(k)).flatMap((k) => flags[k].map((m) => ({ text: window.TripleTrailRecordEdit.withName(k, m), title: window.TripleTrailRecordEdit.term(k, m) })));
    note.replaceChildren(el("span", { class: "records-flag-icon", "aria-hidden": "true" }, "⚠"),
      " This record breaks the shapes" + (rest.length ? ": " : placed.size ? ", as marked below." : "."),
      ...rest.flatMap((x, i) => [el("span", { title: x.title }, x.text), i < rest.length - 1 ? (/[.!?]$/.test(x.text) ? " " : "; ") : ""]));
    note.hidden = false;
  }
  /** Messages after each other: those that are sentences as they are, others with a full stop. */
  const sentences = (list) => list.map((m) => (/[.!?]$/.test(m) ? m : m + ".")).join(" ");
  /** One shape's message under a value: an icon and text, read out as a warning. */
  const flagged = (message, title) => el("span", { class: "records-flag", title: title || null },
    el("span", { class: "records-flag-icon", "aria-hidden": "true" }, "⚠"),
    el("span", { class: "visually-hidden" }, "Breaks the shapes: "), message);

  /** One row of the record: its label and its values, drawn by its viewer, or a table for `sh:node` values. */
  function row(r, Forms, id) {
    const label = r.label || r.key || "";
    let control;
    if (r.columns && r.cells) {
      control = el("table", { class: "records-subtable" },
        el("thead", {}, el("tr", {}, r.columns.map((c) => el("th", {}, c.label || c.key)))),
        el("tbody", {}, r.cells.map((line) => el("tr", {}, line.map((cell) =>
          el("td", {}, Forms.viewer({ viewer: "LiteralViewer" }, { el, value: (cell || []).map((v) => (typeof v === "object" ? cellLabel(v) : v)) })))))));
    } else {
      const all = r.values || [];
      const own = r.viewer && r.viewer !== "DetailsViewer" && r.viewer !== "ValueTableViewer" && r.viewer !== "LabelViewer" && r.viewer !== "URIViewer";
      if (!own && all.length && all.every((v) => v.type === "uri" || v.type === "bnode")) {
        // Resources open as records here; a blank node (such as a geometry) shows its values.
        control = el("span", { class: "form-values" }, all.map((v, i) => el("span", {}, i && v.type !== "uri" ? ", " : null, v.type === "uri"
          ? el("a", { class: "records-ref", href: recordHref(v.value), title: v.value, onclick: (e) => { e.preventDefault(); record(v.value); } }, cellLabel(v))
          : el("span", { class: "muted small", title: blankText(v) }, short(blankText(v))))));
      } else if ((!own || r.viewer === "LiteralViewer") && all.length && all.every((v) => v.type === "literal" && v.datatype === XSD_BOOLEAN)) {
        // Yes or No, as in the grid (#1262).
        control = el("span", { class: "form-values" }, all.map((v, i) => el("span", {}, i ? ", " : null,
          v.value === "true" || v.value === "1"
            ? el("span", { class: "records-yes" }, el("span", { "aria-hidden": "true" }, "✓ "), "Yes")
            : el("span", { class: "records-no" }, "No"))));
      } else {
        control = Forms.viewer({ viewer: own ? r.viewer : "LiteralViewer", label }, { el, value: all.map(valueOf) });
      }
    }
    const more = r.more ? el("span", { class: "muted small" }, ` and ${ui.fmtNum(r.more)} more`) : null;
    const unit = r.unit ? el("span", { class: "muted small" }, " " + r.unit) : null;
    return el("div", { class: "shapes-field records-field", id }, el("span", { class: "records-label", title: r.property || null }, label), el("span", {}, control, unit, more));
  }
  const XSD_BOOLEAN = "http://www.w3.org/2001/XMLSchema#boolean";
  const cellLabel = (v) => (v.type === "uri" ? v.label || v.value.replace(/^.*[#/]/, "") : v.value);
  /** A blank node's values as text: `property value; …`. */
  const blankText = (v) => (v.rows || []).map((r) => (r.property.label || r.property.iri.replace(/^.*[#/]/, "")) + " " + (r.value.type === "bnode" ? "…" : r.value.value)).join("; ");
  const short = (t) => (t.length > 80 ? t.slice(0, 79) + "…" : t || "…");
  /** The Records page's link to a record, in the class shown. */
  const recordHref = (iri) => "/$/ui/records/" + enc(state.ds) + "?" + (state.cls ? "class=" + enc(state.cls.id) + "&" : "") + "iri=" + enc(iri);

  /** The resources that link to the record, by property: the describe view's own list, so
   *  only links the caller may read. */
  function referencedBy(view) {
    const list = view.incoming || [];
    if (!list.length) return el("p", { class: "muted small" }, "No resource links to it.");
    return el("div", {},
      el("dl", { class: "records-incoming-list" }, list.flatMap((i) => [
        el("dt", { title: i.property.iri }, i.property.label || i.property.iri.replace(/^.*[#/]/, ""),
          i.count > i.subjects.length ? el("span", { class: "muted small" }, " (" + ui.fmtNum(i.count) + ")") : null),
        el("dd", {}, i.subjects.filter((s) => s.type === "uri").map((s, n) => el("span", {}, n ? ", " : null,
          el("a", { href: recordHref(s.value), title: s.value,
            onclick: (e) => { e.preventDefault(); record(s.value, { cls: null }); } }, s.label || s.value.replace(/^.*[#/]/, "")))))])),
      view.incomingTruncated ? el("p", { class: "muted small" }, "More resources link to it; Describe lists them.") : null);
  }

  function leave() {
    while (listeners.length) listeners.pop()();
    if (state && state.table) { try { state.table.destroy(); } catch (e) { /* gone */ } state.table = null; }
    if (state) state.gridEdit = null;
  }

  return { render, leave };
})();
