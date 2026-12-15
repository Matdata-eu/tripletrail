// The Records page (#81): browse a dataset's records read-only, in three panes. Plain
// JavaScript like app.js, which calls TripleTrailRecords.render(ui, args).
//
// /$/ui/records/{dataset}?class=ID&iri=IRI&field=KEY
//
// - The navigator lists the classes with their number of records (`/search/classes`).
// - The grid shows a class's records, a column per key, paged, sorted and filtered on the
//   server (`/search/results` with `offset`, `sort`, `q` and `where`), and downloads the
//   filtered rows as CSV (`f=csv`).
// - The record pane shows one record as a form: the shapes' groups in their order, each row
//   drawn by its `dash:viewer` (forms.js), `sh:node` values as tables, inherited rows of
//   superclass shapes (the describe view, read for the forms reader: `reader=forms`), and the
//   resources that link to it.
//
// - `field` (#1157), with `iri`: the record opens in its edit form at that key (or path), from
//   a finding such as the Quality page's; after a save the page offers to check the record
//   against its shapes again. A class that cannot be written shows the record, that row marked.
//
// Everything is read through the dataset's endpoints, so the caller sees only what it may read.
"use strict";

window.TripleTrailRecords = (function () {
  const VENDOR = "/$/ui/vendor/";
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
  /** Columns a grid shows at most (a search shows 20 keys). */
  const MAX_COLUMNS = 20;
  let ui = null;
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
  const tabulator = () => Promise.all([script(VENDOR + "tabulator/tabulator.min.js"), css(VENDOR + "tabulator/tabulator.min.css")]);

  // ---------- the link ----------
  function writeLink() {
    const q = new URLSearchParams();
    if (state.cls) q.set("class", state.cls.id);
    if (state.iri) q.set("iri", state.iri);
    const search = q.toString();
    history.replaceState(null, "", "/$/ui/records/" + enc(state.ds) + (search ? "?" + search : ""));
  }

  // ---------- the page ----------
  async function render(shared, args) {
    ui = shared;
    const root = page();
    let datasets = [];
    try { datasets = (await ui.api("GET", "/$/datasets")).datasets.map((d) => d.name); } catch (e) { ui.fail(e); }
    let ds = args[0] ? decodeURIComponent(args[0]) : null;
    if (!ds || !datasets.includes(ds)) ds = state && datasets.includes(state.ds) ? state.ds : ui.preferred(datasets);
    if (!ds) { root.replaceChildren(el("p", { class: "muted loading" }, "No dataset yet.")); return; }
    root.replaceChildren(el("p", { class: "muted loading" }, "Loading the classes…"));
    let classes;
    try { classes = (await ui.api("GET", "/" + enc(ds) + "/search/classes")).classes; }
    catch (e) { root.replaceChildren(el("p", { class: "error loading" }, e.message)); return; }
    const params = new URLSearchParams(location.search);
    const asked = params.get("class");
    const cls = classes.find((c) => c.id === asked) || classes.find((c) => c.class === asked) || classes.find((c) => c.count) || classes[0] || null;
    state = { ds, classes, cls, iri: params.get("iri") || null, field: params.get("field") || null, q: "", table: null, filter: "" };
    const select = el("select", { id: "records-ds", "aria-label": "Dataset", onchange: (e) => ui.go("records/" + enc(e.target.value)) },
      datasets.map((d) => el("option", { value: d, selected: d === ds }, d)));
    const find = el("input", { type: "search", id: "records-classes-filter", placeholder: "Filter classes", "aria-label": "Filter classes",
      oninput: (e) => { state.filter = e.target.value.trim().toLowerCase(); navigator(); } });
    root.replaceChildren(
      el("div", { class: "records" },
        el("aside", { class: "records-nav card", "aria-label": "Classes" },
          el("label", { class: "small" }, "Dataset ", select), find,
          el("nav", { id: "records-classes" })),
        el("section", { class: "records-grid card", id: "records-grid", "aria-label": "Records" }),
        el("section", { class: "records-record card", id: "records-record", "aria-label": "Record", hidden: true })));
    navigator();
    if (state.cls) await grid();
    // A link to a field (#1157): the record's form at that field, or its row where it cannot be written.
    if (state.iri && state.field && state.cls && state.cls.writable) edit(state.iri, null, state.field);
    else if (state.iri) record(state.iri);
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
        el("button", { type: "button", class: "records-class" + (state.cls && c.id === state.cls.id ? " active" : ""), title: c.class,
          "aria-current": state.cls && c.id === state.cls.id ? "true" : null,
          onclick: () => {
            if (state.gridEdit && state.gridEdit.hasChanges()) { ui.toast("Save or discard the changes in the grid first.", "bad"); return; }
            state.cls = c; state.iri = null; navigator(); grid(); closeRecord(); writeLink();
          } },
        el("span", {}, c.title || c.id), el("span", { class: "muted small" }, c.count == null ? "" : ui.fmtNum(c.count))))))
      : el("p", { class: "muted small" }, state.classes.length ? "No class matches." : "No class with records yet."));
  }

  // ---------- the grid ----------
  /** The keys a grid shows: those with values to show in a cell (not geometries or objects),
   *  and not the label, which the first column shows. */
  const columnsOf = (c) => c.properties
    .filter((p) => p.kind !== "geometry" && p.kind !== "object" && !(c.label && (p.path === c.label || p.path === "<" + c.label + ">")))
    .slice(0, MAX_COLUMNS);

  /** A header filter's text as a search condition for a key of `kind`: numbers take `>5`,
   *  `<=5`, `5..10` or `5`; booleans `yes` or `no`; others their text (contained). */
  function condition(p, text) {
    const t = String(text || "").trim();
    if (!t) return null;
    if (p.kind === "number") {
      let m = /^(<=|>=|<|>|=|!=)\s*(-?\d+(\.\d+)?)$/.exec(t);
      if (m) return { key: p.key, op: { "<": "lt", "<=": "le", ">": "gt", ">=": "ge", "=": "eq", "!=": "ne" }[m[1]], value: m[2] };
      m = /^(-?\d+(\.\d+)?)\s*\.\.\s*(-?\d+(\.\d+)?)$/.exec(t);
      if (m) return { key: p.key, op: "between", value: m[1] + ".." + m[3] };
      if (/^-?\d+(\.\d+)?$/.test(t)) return { key: p.key, op: "eq", value: t };
      return null;
    }
    if (p.kind === "boolean") return /^(yes|true|1)$/i.test(t) ? { key: p.key, op: "true" } : /^(no|false|0)$/i.test(t) ? { key: p.key, op: "false" } : null;
    if (p.kind === "date") return { key: p.key, op: "on", value: t };
    // A reference or an IRI: its label or its IRI holds the text (#1217).
    return { key: p.key, op: "contains", value: t };
  }

  /** The search the grid runs: its class, the header filters, the label text and the sort. */
  function searchModel(filters, sorters) {
    const keys = columnsOf(state.cls);
    const where = [];
    // The table's filters decide: an emptied Label filter is left out of them, so no label
    // search then. A q from the link reaches them as the Label filter's first value.
    let q = "";
    for (const f of filters || []) {
      // The Label column's filter is the label search (#1217).
      if (f.field === "_label") { q = String(f.value || "").trim(); continue; }
      const p = keys.find((k) => k.key === f.field);
      const c = p && condition(p, f.value);
      if (c) where.push(c);
    }
    const m = { class: state.cls.id, where, show: keys.map((p) => p.key) };
    state.q = q || "";
    if (state.q) m.q = state.q;
    const s = (sorters || [])[0];
    if (s) m.sort = { key: s.field === "_label" ? "label" : s.field, desc: s.dir === "desc" };
    return m;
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
    const csv = el("button", { type: "button", class: "btn small", id: "records-csv", title: "The filtered records as CSV (up to 10,000)" }, "CSV");
    const sparql = el("button", { type: "button", class: "btn small", title: "Open the grid's query on the Query page" }, "Open as SPARQL");
    const holder = el("div", { class: "records-table", id: "records-table" });
    // Fitting the columns (#1217): the header's right-click menu, and this menu for the keys.
    const fit = (how) => { if (state.table) fitColumns(state.table, holder, how); };
    const columnsMenu = el("details", { class: "records-columns" },
      el("summary", { class: "btn small", title: "Fit the columns to the page or to their content" }, "Columns"),
      el("div", { class: "records-columns-menu", role: "group", "aria-label": "Columns" },
        el("button", { type: "button", class: "btn small", id: "records-fit-page", onclick: () => { fit("page"); columnsMenu.open = false; } }, "Fit columns to the page"),
        el("button", { type: "button", class: "btn small", id: "records-fit-content", onclick: () => { fit("content"); columnsMenu.open = false; } }, "Fit to content")));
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
    box.replaceChildren(
      el("div", { class: "records-grid-head" }, el("h2", {}, c.title || c.id), count, el("span", { class: "grow" }), columnsMenu, csv, sparql,
        c.writable && window.TripleTrailRecordImport ? el("button", { type: "button", class: "btn small", id: "records-import", title: "Create or change records from a CSV file (#1155)",
          onclick: () => window.TripleTrailRecordImport.open(ui, { ds: state.ds, cls: c, imported: () => { if (state.table && state.cls === c) state.table.setData(); } }) }, "Import CSV") : null, toggle,
        c.writable ? el("button", { type: "button", class: "btn small primary", id: "records-new", onclick: () => edit(null) }, "+ New") : null),
      bar, holder);
    let last = null; // the search of the page shown
    // Read with the caller's token (a plain link would carry none), then saved from a blob.
    csv.onclick = async () => {
      if (!last) return;
      try {
        const text = await ui.api("GET", base() + "/search/results", { params: { m: JSON.stringify(last), f: "csv", limit: "10000" } });
        const url = URL.createObjectURL(new Blob([text], { type: "text/csv;charset=utf-8" }));
        const a = el("a", { href: url, download: (c.id || "records") + ".csv" });
        document.body.append(a);
        a.click();
        a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
      } catch (e) { ui.toast(e.message, "bad"); }
    };
    sparql.onclick = async () => {
      if (!last) return;
      try {
        const text = await ui.api("GET", base() + "/search/sparql?m=" + enc(JSON.stringify(last)));
        try { sessionStorage.setItem("tripletrail-open-query", text); } catch (e) { /* the query page opens empty */ }
        ui.go("query/" + enc(state.ds));
      } catch (e) { ui.toast(e.message, "bad"); }
    };
    try { await tabulator(); } catch (e) { holder.replaceChildren(el("p", { class: "error" }, e.message)); return; }
    if (state.table) { try { state.table.destroy(); } catch (e) { /* gone with its element */ } }
    const undo = state.undo && state.undo.ds === state.ds && state.undo.cls === c.id ? state.undo.batch : null;
    const cells = editing ? Grid.setup(ui, { ds: state.ds, cls: c, bar, undo, table: () => state.table,
      keys, model: () => last || searchModel([], []),
      reload: () => { if (state.table) state.table.setData(); },
      saved: (batch) => { state.undo = batch ? { ds: state.ds, cls: c.id, batch } : null; } }) : null;
    state.gridEdit = cells;
    // Each filter box says what it takes (#1189); its name is set once the table is built.
    const filterOf = (p) => (p.kind === "boolean" ? { headerFilter: "list", headerFilterPlaceholder: "yes / no", headerFilterParams: { values: { "": "", yes: "yes", no: "no" } } }
      : { headerFilter: "input", headerFilterPlaceholder: p.kind === "number" ? ">5, 5..10" : p.kind === "date" ? "YYYY-MM-DD"
        : p.kind === "reference" || p.kind === "iri" ? "label or IRI contains…" : "contains…" });
    const menu = [
      { label: "Fit columns to the page", action: () => fit("page") },
      { label: "Fit to content", action: () => fit("content") },
    ];
    const size = pageSize();
    const table = new window.Tabulator(holder, {
      layout: "fitDataStretch",
      height: "100%",
      placeholder: "No records",
      index: "iri",
      pagination: true,
      paginationMode: "remote",
      paginationSize: size,
      paginationSizeSelector: SIZES,
      sortMode: "remote",
      filterMode: "remote",
      headerFilterLiveFilterDelay: 500,
      ajaxURL: base() + "/search/results",
      ajaxRequestFunc: async (url, config, params) => {
        const m = searchModel(params.filter, params.sort);
        const rows = SIZES.includes(params.size) ? params.size : size;
        keepPageSize(rows);
        const offset = ((params.page || 1) - 1) * rows;
        const out = await ui.api("GET", url, { params: { m: JSON.stringify(m), limit: String(rows), offset: String(offset) } });
        last = m;
        count.textContent = ui.fmtNum(out.count) + (out.count === 1 ? " record" : " records");
        const data = out.rows.map((r) => ({ iri: r.iri, _label: r.label || r.iri, ...r.values }));
        return { last_page: Math.max(1, Math.ceil(out.count / rows)), data: cells ? cells.loaded(data) : data };
      },
      // In edit mode a cell is chosen with a click or the arrow keys, and edited with a
      // double-click or Enter (below); Esc cancels an edit.
      ...(editing ? { selectableRange: 1, selectableRangeColumns: false, selectableRangeRows: false, editTriggerEvent: "dblclick" } : {}),
      initialHeaderFilter: state.q ? [{ field: "_label", value: state.q }] : [],
      columnDefaults: { headerContextMenu: menu },
      columns: [
        { title: "Label", field: "_label", frozen: !editing, headerFilter: "input", headerFilterPlaceholder: "contains…", formatter: (cell) => {
          const r = cell.getRow().getData();
          return el("a", { href: "/$/ui/records/" + enc(state.ds) + "?class=" + enc(c.id) + "&iri=" + enc(r.iri), title: r.iri, "data-iri": r.iri,
            onclick: (e) => { e.preventDefault(); if (!e.ctrlKey && !e.metaKey) record(r.iri); } }, r._label);
        }, ...(cells ? cells.label() : {}) },
        // Titles and cells come from the shapes and the data: Tabulator takes a string as HTML,
        // so both are given as text nodes.
        ...keys.map((p) => ({ title: p.key, titleFormatter: () => document.createTextNode(p.title || p.key),
          field: p.key, headerSort: p.single, ...filterOf(p),
          hozAlign: p.kind === "number" ? "right" : "left",
          formatter: (cell) => (p.kind === "reference" || p.kind === "iri" ? iriLinks(cell.getValue()) : document.createTextNode(cellText(cell.getValue()))),
          ...(cells ? cells.column(p) : {}) })),
      ],
    });
    // A header filter is named after its column: "Filter maxSpeed" (#1189).
    table.on("tableBuilt", () => {
      for (const [field, name] of [["_label", "Label"], ...keys.map((p) => [p.key, p.title || p.key])]) {
        const column = table.getColumn(field);
        const box = column && column.getElement().querySelector(".tabulator-header-filter input, .tabulator-header-filter select");
        if (box) box.setAttribute("aria-label", "Filter " + name);
      }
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
    state.table = table;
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
    record(iri, { incoming });
  }
  /** A reference or IRI cell: each value a link to its describe page (Ctrl+click describes it). */
  function iriLinks(v) {
    const list = (Array.isArray(v) ? v : v == null || v === "" ? [] : [v]);
    const out = document.createDocumentFragment();
    list.forEach((x, i) => {
      if (i) out.append(", ");
      const iri = firstIri(x);
      const text = cellText(x);
      if (!iri) { out.append(text); return; }
      out.append(el("a", { class: "records-iri", href: base() + "/describe?iri=" + enc(iri), "data-iri": iri, title: iri + " (Ctrl+click: describe it; Ctrl+Shift+click: what links to it)",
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

  // ---------- the record ----------
  function closeRecord() {
    const box = document.getElementById("records-record");
    if (box) { box.hidden = true; box.replaceChildren(); }
  }

  /** A value of the describe view as the form module takes it: an IRI with its label, or a literal's text. */
  const valueOf = (v) => (v.type === "uri" ? { value: v.value, label: v.label || null } : v.type === "bnode" ? "…" : v.value);

  /** On the one-column layout the record is under the grid: brings its card into view (#803),
   *  once as it opens and again when it is drawn, as the page may only then be long enough. */
  function reveal(box) {
    if (!window.matchMedia("(max-width: 1000px)").matches) return;
    const top = box.getBoundingClientRect().top;
    if (top < 0 || top > window.innerHeight * 0.5) box.scrollIntoView({ block: "start" });
  }

  /** The record `iri` in the panel; with `incoming`, the resources that link to it first (#1217). */
  async function record(iri, { incoming = false } = {}) {
    state.iri = iri;
    writeLink();
    const box = document.getElementById("records-record");
    if (!box) return;
    box.hidden = false;
    reveal(box);
    box.replaceChildren(el("p", { class: "muted small" }, "Reading the record…"));
    // Whether the saved record breaks the shapes (#1054), asked while the record is read.
    const Edit = window.TripleTrailRecordEdit;
    const cls = state.cls;
    const flagging = cls && cls.writable && Edit ? Edit.violations(ui, { ds: state.ds, cls, iri }) : Promise.resolve(null);
    let view;
    try { view = await ui.api("GET", base() + "/describe", { params: { iri, format: "view", reader: "forms" } }); }
    catch (e) { box.replaceChildren(el("p", { class: "error" }, e.message)); return; }
    if (state.iri !== iri) return;
    const Forms = window.TripleTrailForms;
    const title = view.label || iri;
    const actions = el("div", { class: "records-actions" },
      el("a", { class: "btn small", href: base() + "/describe?iri=" + enc(iri), target: "_blank", rel: "noopener" }, "Describe"),
      view.geometries && view.geometries.length ? el("a", { class: "btn small", href: "/$/ui/map/" + enc(state.ds) + "?feature=" + enc(iri) }, "Map") : null,
      el("a", { class: "btn small", href: "/$/ui/explore/" + enc(state.ds) + "?iri=" + enc(iri) }, "Explore"),
      el("button", { type: "button", class: "btn small", title: "Open the record's triples on the Query page", onclick: () => {
        // The IRI comes from the link: one that would break out of <…> is refused.
        if (/[\s<>"{}|^`\\]/.test(iri)) { ui.toast("This IRI cannot be written in SPARQL as it is.", "bad"); return; }
        const text = "SELECT ?property ?value WHERE {\n  <" + iri + "> ?property ?value .\n}";
        try { sessionStorage.setItem("tripletrail-open-query", text); } catch (e) { /* the query page opens empty */ }
        ui.go("query/" + enc(state.ds));
      } }, "Open as SPARQL"),
      state.cls && state.cls.writable ? el("button", { type: "button", class: "btn small primary", id: "records-edit", onclick: () => edit(iri, view.label) }, "Edit") : null,
      el("button", { type: "button", class: "btn small", "aria-label": "Close the record", title: "Close", onclick: () => { state.iri = null; closeRecord(); writeLink(); } }, "×"));
    const drawn = []; // each row with its element, for the shapes' marks
    const groups = (view.groups || []).filter((g) => g.rows && g.rows.length).map((g) =>
      el("fieldset", { class: "records-group" }, el("legend", {}, g.label || "Properties"),
        g.rows.map((r, i) => {
          const node = row(r, Forms, "records-f-" + i + "-" + (r.key || ""));
          drawn.push({ r, node });
          return node;
        })));
    const note = el("p", { class: "records-flags", role: "status", hidden: true });
    const head = el("div", { class: "records-record-head" },
      el("div", {}, el("h2", {}, title), el("p", { class: "muted small mono" }, iri, " ", ui.copyButton(iri))),
      actions);
    // The marks go in before the record is drawn when the check is back in time, so that
    // they do not move it; a late answer adds them where the record still shows.
    // It started with the record's read: a little more wait, never long.
    const early = await Promise.race([flagging, new Promise((done) => setTimeout(() => done(undefined), 200))]);
    if (state.iri !== iri) return;
    if (early !== undefined) mark(early, drawn, note, cls);
    else flagging.then((flags) => { if (state.iri === iri && box.contains(head)) mark(flags, drawn, note, cls); });
    // A link's field on a record that cannot be edited: its row marked (#1157).
    const linked = state.field && keyOf(cls, state.field);
    if (linked) {
      state.field = null;
      const path = cls.properties.find((p) => p.key === linked).path;
      const hit = drawn.find(({ r }) => r.key === linked || r.key === path || "<" + r.property + ">" === path);
      if (hit) {
        hit.node.classList.add("records-field-linked");
        queueMicrotask(() => hit.node.scrollIntoView({ block: "center" }));
      }
    }
    const refs = el("details", { class: "records-group records-incoming", id: "records-incoming", open: true }, el("summary", {}, "Referenced by"), referencedBy(view));
    const body = groups.length ? groups : [el("p", { class: "muted" }, "Nothing to show for this record.")];
    box.replaceChildren(
      head,
      note,
      el("p", { class: "muted small" }, (view.classes || []).map((k) => k.label || k.iri.replace(/^.*[#/]/, "")).join(", ")),
      ...(incoming ? [refs, ...body] : [...body, refs]));
    reveal(box);
    if (incoming) { refs.querySelector("summary").focus({ preventScroll: true }); refs.scrollIntoView({ block: "nearest" }); }
  }

  /** The record `iri` (null for a new one) in the edit form of records-edit.js (#82). */
  function edit(iri, label, field) {
    const box = document.getElementById("records-record");
    if (!box || !state.cls || !window.TripleTrailRecordEdit) return;
    box.hidden = false;
    const cls = state.cls;
    const refresh = () => { if (state.table && state.cls === cls) state.table.setData(); };
    // Opened from a finding (#1157): the form at that key, and an offer to check again after.
    const focus = field ? keyOf(cls, field) : null;
    state.field = null;
    reveal(box);
    Promise.resolve(window.TripleTrailRecordEdit.open(ui, {
      box, ds: state.ds, cls, iri, label: label || null, field: focus,
      saved: (id) => { refresh(); record(id).then(() => { if (focus) recheck(id, cls); }); },
      closed: () => (iri ? record(iri) : (state.iri = null, closeRecord(), writeLink())),
      deleted: () => { state.iri = null; closeRecord(); writeLink(); refresh(); },
    })).then(() => reveal(box));
  }

  /** After a save from a finding (#1157): a button that checks the record against its shapes
   *  again (the edit form's dry check with no change), and says what it found. */
  function recheck(iri, cls) {
    const box = document.getElementById("records-record");
    if (!box || state.iri !== iri) return;
    const said = el("span", { class: "small", role: "status" });
    const go = el("button", { type: "button", class: "btn small", id: "records-recheck", onclick: async () => {
      go.disabled = true;
      said.textContent = "Checking…";
      const flags = await window.TripleTrailRecordEdit.violations(ui, { ds: state.ds, cls, iri });
      go.disabled = false;
      if (!flags) { said.textContent = "The record could not be checked."; return; }
      const all = Object.values(flags).flat();
      said.textContent = all.length
        ? "It still breaks the shapes: " + all.join("; ") + "."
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
    const paths = {};
    for (const p of (cls && cls.properties) || []) paths[p.key] = p.path;
    const placed = new Set();
    for (const { r, node } of drawn) {
      for (const k of keys) {
        // A row is a key of the class, or its path when a shape's group shows it under that.
        if (!k || !(r.key === k || (paths[k] && (r.key === paths[k] || "<" + r.property + ">" === paths[k])))) continue;
        node.lastChild.append(...flags[k].map((m) => flagged(m)));
        node.classList.add("records-field-flagged");
        placed.add(k);
      }
    }
    const rest = keys.filter((k) => !placed.has(k)).flatMap((k) => flags[k].map((m) => (k ? k + ": " : "") + m));
    note.replaceChildren(el("span", { class: "records-flag-icon", "aria-hidden": "true" }, "⚠"),
      " This record breaks the shapes" + (rest.length ? ": " + rest.join("; ") : placed.size ? ", as marked below." : "."));
    note.hidden = false;
  }
  /** One shape's message under a value: an icon and text, read out as a warning. */
  const flagged = (message) => el("span", { class: "records-flag" },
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
        control = el("span", { class: "form-values" }, all.map((v, i) => el("span", {}, i ? ", " : null, v.type === "uri"
          ? el("a", { href: recordHref(v.value), title: v.value, onclick: (e) => { e.preventDefault(); record(v.value); } }, cellLabel(v))
          : el("span", { class: "muted small", title: blankText(v) }, short(blankText(v))))));
      } else {
        control = Forms.viewer({ viewer: own ? r.viewer : "LiteralViewer", label }, { el, value: all.map(valueOf) });
      }
    }
    const more = r.more ? el("span", { class: "muted small" }, ` and ${ui.fmtNum(r.more)} more`) : null;
    const unit = r.unit ? el("span", { class: "muted small" }, " " + r.unit) : null;
    return el("div", { class: "shapes-field records-field", id }, el("span", { class: "records-label", title: r.property || null }, label), el("span", {}, control, unit, more));
  }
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
            onclick: (e) => { e.preventDefault(); record(s.value); } }, s.label || s.value.replace(/^.*[#/]/, "")))))])),
      view.incomingTruncated ? el("p", { class: "muted small" }, "More resources link to it; Describe lists them.") : null);
  }

  function leave() {
    if (state && state.table) { try { state.table.destroy(); } catch (e) { /* gone */ } state.table = null; }
    if (state) state.gridEdit = null;
  }

  return { render, leave, condition };
})();
