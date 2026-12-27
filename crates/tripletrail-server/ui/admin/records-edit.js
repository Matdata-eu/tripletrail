// Records' edit mode (#82): one record in a form, created, changed or deleted through the REST
// API's writes, which check it against the dataset's own shapes and flag what breaks them. records.js opens it with
// TripleTrailRecordEdit.open(ctx) for a class whose `/search/classes` entry is `writable`.
//
// - The form has a field per writable key of the class (its `writable` keys in the REST API's
//   dataset `rest`), drawn by forms.js's editors; a key with several values gets a list
//   editor, a reference a picker by label (`/search/labels`), text with a language a row per
//   language. Other keys are shown, read-only.
// - Each change is checked at once by the server (`?dry=true`), and the problems it names are
//   shown at their fields; required keys are marked from the shapes (`required`). What breaks
//   the shapes (the dry run's `violations`) is a warning: the record is saved all the same.
//   What cannot be written at all (a 422) is an error, and Save refuses.
// - Saving sends the keys that changed (`PATCH`, or `POST` for a new record) with the record's
//   `ETag` in `If-Match`; when someone changed the record since, a dialog shows their values
//   against these, to keep these or take theirs.
// - Deleting says first how many links to the record would be left (a dry `DELETE`).
// - The geometry (#1156), when the OGC API can write the class's (`collection`), is WKT with a
//   map to draw on (records-geometry.js), written by a `PATCH` of the record's feature after
//   the keys; the server writes it in the CRS of the literal it replaces. It can be given in
//   that CRS as well (#2220): it is then written as it is.
"use strict";

(function (root) {
  // ---------- pure helpers (tested in ui/test/records-edit.test.js) ----------

  /** A JSON value as the list of values a field edits: arrays as they are, one value as a list. */
  function listOf(v) {
    if (v == null) return [];
    return Array.isArray(v) ? v.slice() : [v];
  }

  /** A language map (`{"en": "x", "fr": ["y", "z"]}`) as rows `{lang, text}`, and back. */
  function langRows(map) {
    const rows = [];
    for (const [lang, v] of Object.entries(map || {})) for (const text of listOf(v)) rows.push({ lang, text });
    return rows;
  }
  function langMap(rows) {
    const out = {};
    for (const { lang, text } of rows) {
      if (text === "" || text == null) continue;
      const l = (lang || "").trim();
      if (out[l] === undefined) out[l] = text;
      else out[l] = listOf(out[l]).concat([text]);
    }
    return out;
  }

  /** A value as the REST API writes it: a reference by its IRI, other values as they are. */
  function written(field, v) {
    if (field.kind === "reference" || field.kind === "iri") return v && typeof v === "object" ? v.id : v;
    return v;
  }

  /** The value of a key as the body of a write gives it: one value or `null` for a single key,
   *  a list otherwise; empty values are left out. */
  function bodyValue(field, values) {
    if (field.lang) return langMap(values);
    const list = values.map((v) => written(field, v)).filter((v) => v !== "" && v != null);
    if (field.single) return list.length ? list[0] : null;
    return list;
  }

  /** A body value with nothing in it. */
  const empty = (v) => v == null || (Array.isArray(v) && !v.length) || (typeof v === "object" && !Array.isArray(v) && !Object.keys(v).length);

  /** Two body values alike (order of a list kept: it is what the user sees). */
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  /** The end of an IRI, after its last `#` or `/`: how a record without a label is named (#1262). */
  const shortName = (iri) => { const n = String(iri).replace(/^.*[#/]/, ""); try { return decodeURIComponent(n) || String(iri); } catch (e) { return n || String(iri); } };

  /** The keys whose values changed between `before` and `after` (both bodies by key). */
  function changes(before, after) {
    const out = {};
    for (const [k, v] of Object.entries(after)) if (!same(v, before[k])) out[k] = v;
    return out;
  }

  /** The property's name and the SHACL term of each message given out, by its key and text: the
   *  lists by key hold the text alone. */
  const about = new Map();
  function remember(e, message) {
    if (about.size > 5000) about.clear();
    about.set((e.key || "") + "\n" + message, { name: e.name, constraint: e.constraint });
  }
  /** A message where its property is not beside it: with the property's name in front, unless it
   *  begins with it, as the server's own sentences do (#2244). */
  function withName(k, message) {
    const name = (about.get(k + "\n" + message) || {}).name || k;
    return !name || message.startsWith(name) ? message : name + ": " + message;
  }
  /** The SHACL constraint behind a message, for a tooltip; null when there is none. */
  function term(k, message) {
    const c = (about.get(k + "\n" + message) || {}).constraint;
    return c && c !== "notChecked" ? "SHACL: " + c : null;
  }

  /** One problem in words. A refused write (#1662) also breaks the shapes at other records:
   *  those are named, with the property and the value, unless the record is `own`. */
  function said(e, own) {
    const message = e.message || e.constraint || "Not allowed";
    if (e.key || !e.focusNode || e.focusNode === own) return message;
    const path = (e.resultPath || "").replace(/^<([^<>]*)>$/, "$1");
    const value = e.value == null ? "" : typeof e.value === "object" ? JSON.stringify(e.value) : String(e.value);
    const at = [shortName(e.focusNode), path && shortName(path)].filter(Boolean).join(", ");
    return at + (value ? " (" + (/^[a-z][a-z0-9+.-]*:\S+$/i.test(value) ? shortName(value) : value) + ")" : "") + ": " + message;
  }

  /** The problems of a 422 (`application/problem+json`, `errors`) or of a dry run
   *  (`violations`) of the record `own` by key; those of no key under "". */
  function problemsByKey(problem, own) {
    const out = {};
    for (const e of (problem && (problem.errors || problem.violations)) || []) {
      const list = (out[e.key || ""] ||= []);
      const message = said(e, own);
      remember(e, message);
      if (!list.includes(message)) list.push(message);
    }
    if (problem && problem.resultCount > (problem.errors || []).length) {
      (out[""] ||= []).push("And " + (problem.resultCount - (problem.errors || []).length) + " more.");
    }
    return out;
  }

  /** What a dry run that answers `refused` says (#1662): the violations that the write would
   *  add are errors, those that the record keeps are warnings. As `show` takes them. */
  function refusedByKey(answer, own) {
    const errors = problemsByKey({ errors: answer.errors, resultCount: answer.resultCount }, own);
    const kept = problemsByKey({ violations: answer.violations || [] });
    for (const [k, list] of Object.entries(kept)) {
      kept[k] = list.filter((m) => !(errors[k] || []).includes(m));
      if (!kept[k].length) delete kept[k];
    }
    return { errors, kept };
  }

  /** Why the server checked nothing, when the shapes can't be used (#1723): the message of the
   *  one item it then gives as `violations`. Null when it did check. */
  const notChecked = (list) => ((list || []).find((v) => v.constraint === "notChecked") || {}).message || null;
  /** Whether a write's 422 is that of a dataset that refuses what breaks its shapes (#1662). */
  const isRefusal = (json) => !!json && json.status === 422 && typeof json.resultCount === "number";
  const REFUSED = "This dataset refuses writes that break its shapes.";
  /** The key of that message in `flagsByKey`: no key of the REST API has a space. */
  const NOT_CHECKED = "not checked";

  /** The messages of a dry run's `violations` by key (#1054), each once; a violation without
   *  a message says only that the record breaks the shapes. */
  function flagsByKey(answer) {
    const out = {};
    for (const v of (answer && answer.violations) || []) {
      const list = (out[v.constraint === "notChecked" ? NOT_CHECKED : v.key || ""] ||= []);
      const message = v.message || "Breaks the shapes";
      remember(v, message);
      if (!list.includes(message)) list.push(message);
    }
    return out;
  }

  /** The shapes' violations of the saved record `ctx.iri` (#1054), by key: the dry check of the
   *  edit form with no change (`PATCH {}`, `?dry=true`). Null when the check cannot run (no
   *  right to write, a read-only dataset, an error); it never asks for a token. */
  async function violations(shared, ctx) {
    const enc = encodeURIComponent;
    const h = { "X-TripleTrail-Client": "ui", Accept: "application/json", "Content-Type": "application/json", ...shared.viewAs.headers() };
    const token = shared.store.get(shared.TOKEN_KEY);
    if (token) h.Authorization = "Bearer " + token;
    try {
      const r = await fetch("/" + enc(ctx.ds) + "/api/v1/" + enc(ctx.cls.rest) + "/" + enc(ctx.iri) + "?dry=true", { method: "PATCH", headers: h, body: "{}" });
      return r.status === 200 ? flagsByKey(await r.json()) : null;
    } catch (e) {
      return null;
    }
  }

  /** Where a new record of `cls` can go (#2417): `{graphs, proposed}` of `/search/graphs`;
   *  no graphs when there is nothing to choose or to say. */
  async function graphsFor(shared, ds, cls) {
    const none = { graphs: [] };
    try {
      const r = await shared.api("GET", "/" + encodeURIComponent(ds) + "/search/graphs", { params: { class: cls.class } });
      return Array.isArray(r && r.graphs) ? r : none;
    } catch (e) {
      return none;
    }
  }
  /** A graph as the pages name it. */
  const graphName = (g) => (g === "default" ? "the default graph" : g);
  /** The graph as the REST API's `graph` takes it: null for the default graph. */
  const graphParam = (g) => (g && g !== "default" ? g : null);
  /** The control that names the graph a new record goes to: a choice among `where.graphs`, or
   *  the only one as text. `set(graph)` on a change; `id` of the select. */
  function graphPicker(el, where, value, id, set) {
    if (where.graphs.length === 1) return el("span", { id, class: "mono" }, graphName(where.graphs[0]));
    const pick = el("select", { id, onchange: () => set(pick.value) },
      value ? null : el("option", { value: "" }, "Choose a graph…"),
      where.graphs.map((g) => el("option", { value: g }, g === "default" ? "Default graph" : g)));
    pick.value = value || "";
    return pick;
  }

  /** forms.js's field for a key of `/search/classes`: its label, datatype's local name, … */
  function formField(p) {
    const datatype = p.datatype ? p.datatype.replace(/^.*[#/]/, "") : null;
    return {
      // Dates with and without a time in one key (#1839): a text box takes either.
      editor: p.datatypes && !p.in ? "TextFieldEditor" : null,
      // The values the dataset's own shapes allow (#2019), with their labels.
      in: p.in || null,
      key: p.key,
      label: p.title || p.key,
      description: p.description || null,
      kind: p.kind,
      target: p.target || null,
      // A link whose records are found by name: of its class, or of any when it names none (#2208).
      byName: !!p.target || (p.kind === "iri" && !p.datatype),
      single: !!p.single,
      required: !!p.required,
      lang: datatype === "langString",
      datatype: p.kind === "boolean" ? "boolean" : p.kind === "date" ? (/^dateTime/.test(datatype || "") ? "dateTime" : datatype === "gYearMonth" ? datatype : "date") : datatype,
      class: p.kind === "reference" || p.kind === "iri" ? p.target || "iri" : null,
    };
  }

  /** `f` without its list of values: the field for a value that is not in it. */
  const unlisted = (f) => ({ ...f, in: null, multiple: false });

  /** Why a search by name gave no suggestions (#2511). The server answers 503 with what to wait
   *  for, such as the full-text index that is still being built. */
  const noSuggestions = (e) => (e.status === 503 && e.message && !/^\s*</.test(e.message) ? "Search is not available: " + e.message : "The search for names failed.");

  /** The list of the values that the shapes allow for field `f` (#2019), for one value: `ctx`
   *  is a context of forms.js, with `nameOf(iri)`. A resource is given as `{id, label}`. */
  function listed(Forms, f, ctx) {
    const iris = f.kind === "reference" || f.kind === "iri";
    const now = ctx.value && typeof ctx.value === "object" ? ctx.value.id : ctx.value;
    const label = (iri) => ((f.in.find((o) => o.value === iri) || {}).label);
    return Forms.editor({ ...f, multiple: false }, { ...ctx, value: now, name: f.label, editable: true,
      shown: iris && now ? (ctx.value && ctx.value.label) || ctx.nameOf(now) : null,
      set: (v) => ctx.set(iris && v && label(v) ? { id: v, label: label(v) } : v) });
  }

  // ---------- the form ----------

  let ui = null;
  let el = null;

  /** Whether a geometry box starts with the CRS the geometry is stored in (#2220). */
  const AS_STORED = "tripletrail-geometry-as-stored";

  /** Fetches `path` with the page's token and view-as headers; answers status, ETag and body.
   *  `raw` is a body that is no JSON, its type among the `headers`. */
  async function call(method, path, body, headers, raw) {
    const h = { "X-TripleTrail-Client": "ui", Accept: "application/json", ...ui.viewAs.headers(), ...(headers || {}) };
    const token = ui.store.get(ui.TOKEN_KEY);
    if (token) h.Authorization = "Bearer " + token;
    if (body !== undefined) h["Content-Type"] = "application/json";
    const r = await fetch(path, { method, headers: h, body: body === undefined ? raw : JSON.stringify(body) });
    const text = await r.text();
    let json = null;
    try { json = window.TripleTrailKit.parseJson(text); } catch (e) { /* text */ }
    if (r.status === 401) ui.openToken("Writing records needs a token that may write.");
    // An error is a problem (RFC 9457): its detail says what is wrong.
    const said = json && typeof json.detail === "string" ? json.detail : text.trim();
    return { status: r.status, etag: r.headers.get("ETag"), flagged: Number(r.headers.get("TripleTrail-Violations")) || 0,
      storedCrs: (r.headers.get("TripleTrail-Stored-Crs") || "").replace(/^<|>$/g, ""), json, text: said };
  }

  /**
   * Opens the form in `ctx.box`: `ctx.ds`, `ctx.cls` (the `/search/classes` entry), `ctx.iri`
   * (null for a new record), `ctx.field` (a key to open the form at, #1157), `ctx.saved(iri)`
   * once written, `ctx.closed()` when left, `ctx.deleted()` once deleted, and
   * `ctx.current()`, false once something else was opened in the box: the form is not drawn then.
   */
  async function open(shared, ctx) {
    ui = shared;
    el = ui.el;
    const Forms = window.TripleTrailForms;
    const box = ctx.box;
    const enc = encodeURIComponent;
    const api = "/" + enc(ctx.ds) + "/api/v1/" + enc(ctx.cls.rest);
    const recordUrl = (iri) => api + "/" + enc(iri) + "?f=json";
    const fields = ctx.cls.properties.filter((p) => p.writable && p.kind !== "object" && p.kind !== "geometry").map(formField);
    // The geometry (#1156): edited when the OGC API can write it (`collection`), through that API.
    const Geometry = window.TripleTrailGeometry;
    const geoKey = ctx.cls.collection && Geometry ? ctx.cls.properties.find((p) => p.kind === "geometry") : null;
    const others = ctx.cls.properties.filter((p) => p !== geoKey && (!p.writable || p.kind === "object" || p.kind === "geometry"));
    const items = geoKey ? "/" + enc(ctx.ds) + "/ogc/collections/" + enc(ctx.cls.collection) + "/items/" : null;
    box.replaceChildren(el("p", { class: "muted small" }, ctx.iri ? "Reading the record to edit…" : "A new record…"));

    // The names of the record and of the records it refers to, as the drawer and the grid name
    // them (#1420): the label, else the end of the IRI. Read beside the record.
    const named = ctx.iri
      ? ui.api("GET", "/" + enc(ctx.ds) + "/describe", { params: { iri: ctx.iri, format: "view", reader: "forms" } }).catch(() => null)
      : Promise.resolve(null);
    let etag = null;
    let record = {};
    // The values the dataset's entailment infers (#1774), by key: a dry run without a change says.
    const derived = ctx.iri
      ? call("PATCH", api + "/" + enc(ctx.iri) + "?dry=true", {}).then((r) => (r.status === 200 && r.json && r.json.inferred) || {}).catch(() => ({}))
      : Promise.resolve({});
    if (ctx.iri) {
      const r = await call("GET", recordUrl(ctx.iri));
      if (!ctx.current()) return;
      if (r.status !== 200) { box.replaceChildren(el("p", { class: "error" }, r.text || "The record cannot be read: " + r.status)); return; }
      etag = r.etag;
      record = r.json || {};
    }
    // The geometry as read (CRS84), as edited now (undefined while its text cannot be read) with
    // the CRS it was given in when that is the stored one (`crs`), the feature's ETag and the
    // text's error; `stored` is the geometry in that CRS, when it is not CRS84 (#2220). Without a
    // geometry, `stored.crs` is the one that a new one is stored in (#2517), its value null.
    const geo = geoKey ? { original: null, now: null, crs: null, stored: null, etag: null, error: null } : null;
    if (geo && ctx.iri) {
      const r = await call("GET", items + enc(ctx.iri) + "?f=json");
      if (r.status === 200) {
        geo.original = geo.now = (r.json && r.json.geometry) || null;
        geo.etag = r.etag;
        if (r.storedCrs && !geo.original) geo.stored = { crs: r.storedCrs, value: null };
        else if (r.storedCrs) {
          const own = await call("GET", items + enc(ctx.iri) + "?f=json&crs=" + enc(r.storedCrs));
          if (own.status === 200 && own.etag === r.etag && own.json) geo.stored = { crs: r.storedCrs, value: Geometry.numbers(own.json.geometry) };
        }
      }
    }
    if (geo && !ctx.iri) {
      const r = await call("OPTIONS", items.slice(0, -1));
      if (r.storedCrs) geo.stored = { crs: r.storedCrs, value: null };
    }
    const where = ctx.iri ? { graphs: [] } : await graphsFor(ui, ctx.ds, ctx.cls);
    const view = await named;
    const inferred = await derived;
    if (!ctx.current()) return;
    const names = new Map();
    for (const g of (view && view.groups) || []) {
      for (const row of g.rows || []) for (const v of row.values || []) if (v.type === "uri" && v.label) names.set(v.value, v.label);
    }
    const nameOf = (iri) => names.get(iri) || shortName(iri);
    const title = ctx.iri ? ctx.label || (view && view.label) || shortName(ctx.iri) : null;
    if (ctx.iri) box.setAttribute("aria-label", "Edit " + title);
    const geoText = () => (geo.crs ? "<" + geo.crs + "> " + Geometry.exactWkt(geo.now) : Geometry.toWkt(geo.now));
    const geoChanged = () => !!geo && geo.now !== undefined
      && (geo.crs ? Geometry.exactWkt(geo.now) !== Geometry.exactWkt(geo.stored.value) : !Geometry.same(geo.now, geo.original));
    /** The headers of a write of the geometry: the feature's `tag`, and the CRS it is given in. */
    const geoHeaders = (tag) => ({ ...(tag ? { "If-Match": tag } : {}), ...(geo.crs ? { "Content-Crs": "<" + geo.crs + ">" } : {}) });
    // The values being edited, by key: a list per key (rows for text with a language).
    const values = {};
    for (const f of fields) values[f.key] = f.lang ? langRows(record[f.key]) : listOf(record[f.key]);
    // A new record leaves its empty keys out; a changed one sends them, to clear them.
    const bodyOf = (all) => {
      const out = {};
      for (const f of fields) {
        const v = bodyValue(f, values[f.key]);
        if (all || !empty(v)) out[f.key] = v;
      }
      return out;
    };
    let original = ctx.iri ? bodyOf(true) : {};
    let graph = where.proposed || "";
    // A new record's address, with the graph it goes to and `dry`.
    const createUrl = (dry) => {
      const q = [dry ? "dry=true" : "", graphParam(graph) ? "graph=" + enc(graph) : ""].filter(Boolean);
      return api + (q.length ? "?" + q.join("&") : "");
    };
    const noGraph = () => where.graphs.length > 0 && !graph;
    let iriBox = null;
    /** What a save sends: the keys that changed, or a new record's values and its IRI if given. */
    const payload = () => {
      if (ctx.iri) return changes(original, bodyOf(true));
      const body = bodyOf(false);
      if (iriBox && iriBox.value.trim()) body.id = iriBox.value.trim();
      return body;
    };

    const status = el("p", { class: "muted small records-edit-status", role: "status" });
    const problems = {}; // the problem lists' elements, by key
    let checking = null;
    let checkedFor = null;
    let answered = {}; // the server's last problems, by key
    let warnings = {}; // the shapes' violations that do not stop a save, by key
    const unpicked = new Map(); // a reference box whose text names no record: its id → key
    const misread = new Map(); // a number box whose text is no number: its id → [key, message]
    const pending = new Set(); // the lookups of reference boxes just left (#578)
    const redraw = []; // each field's draw
    /** What the server says of the geometry of a record not made yet, by a dry `POST` of that
     *  alone; null when it can be stored. What it says of the keys has their names: `errors`. */
    async function newGeometryRefused() {
      const g = await call("POST", items.slice(0, -1) + "?dry=true", { type: "Feature", properties: {}, geometry: geo.now }, geoHeaders(null));
      return g.status === 422 && !(g.json && g.json.errors) && !isRefusal(g.json) ? g.text : null;
    }
    /** Asks the server whether the record as edited would be written (`?dry=true`). */
    async function check() {
      const body = payload();
      if (noGraph()) { status.textContent = "Choose the graph that the record goes to."; return; }
      const text = graph + JSON.stringify(body) + (geo ? "|" + (geo.error ? "!" : geoText()) : "");
      if (text === checkedFor) return;
      checkedFor = text;
      const r = ctx.iri
        ? await call("PATCH", api + "/" + enc(ctx.iri) + "?dry=true", body, etag ? { "If-Match": etag } : {})
        : await call("POST", createUrl(true), body);
      if (text !== checkedFor) return;
      // The geometry: the text's error, or what the OGC API says of it.
      let refused = geo && geo.error ? geo.error.message : null;
      let geoFlags = [];
      let geoErrors = null; // of a geometry that the shapes refuse, by key
      if (!refused && geoChanged() && ctx.iri) {
        const g = await call("PATCH", items + enc(ctx.iri) + "?dry=true", { geometry: geo.now }, geoHeaders(geo.etag));
        if (text !== checkedFor) return;
        if (g.status === 200 && g.json && g.json.refused) geoErrors = refusedByKey(g.json, ctx.iri).errors;
        else if (g.status === 200) geoFlags = ((g.json && g.json.violations) || []).map((v) => v.message || "Breaks the shapes");
        else if (g.status !== 412) refused = g.text || "Cannot be written: " + g.status;
      } else if (!refused && geoChanged()) {
        refused = await newGeometryRefused();
        if (text !== checkedFor) return;
      }
      const flagged = r.status === 200 ? problemsByKey({ violations: (r.json && r.json.violations) || [] }) : {};
      if (geoFlags.length) flagged[geoKey.key] = [...(flagged[geoKey.key] || []), ...geoFlags];
      // The text's own error is shown at the text; the server's under the map.
      const byServer = refused && !(geo && geo.error) ? { [geoKey.key]: [refused] } : {};
      // A dataset that refuses what breaks its shapes (#1662) would refuse this.
      const refusing = (r.status === 200 && r.json && r.json.refused) || geoErrors;
      if (r.status === 422) show({ ...problemsByKey(r.json, ctx.iri), ...byServer });
      else if (refusing) {
        const { errors, kept } = r.json.refused ? refusedByKey(r.json, ctx.iri) : { errors: {}, kept: flagged };
        for (const [k, list] of Object.entries({ ...geoErrors, ...byServer })) errors[k] = [...(errors[k] || []), ...list];
        show(errors, kept);
      }
      else if (refused) show(byServer);
      else show({}, flagged);
      status.textContent = unpicked.size ? "Pick the records marked below."
        : refusing ? REFUSED + " Fix what is marked below."
        : misread.size ? "Fix the fields marked below."
        : refused ? "Fix the fields marked below."
        : r.status === 200 && notChecked(r.json && r.json.violations) ? "Can be saved, but could not be checked against the shapes."
        : r.status === 200 && Object.keys(flagged).length ? "Can be saved, but breaks the shapes as marked below."
        : r.status === 200 ? (Object.keys(body).length || geoChanged() ? "Ready to save." : "No changes.")
        : r.status === 422 ? "Fix the fields marked below."
        : r.status === 412 ? "Someone changed the record since you opened it."
        : r.text || "Cannot be saved: " + r.status;
    }
    const later = () => { clearTimeout(checking); checking = setTimeout(check, 400); };
    /** Shows the server's problems by key: `errors` stop a save, `kept` do not. Without them
     *  the last ones, with what the form itself finds. */
    function show(errors, kept) {
      if (errors) { answered = errors; warnings = kept || {}; }
      // Each message with whether it is a warning (a shape's violation) or an error.
      const byKey = {};
      for (const [k, list] of Object.entries(answered)) byKey[k] = list.map((m) => [m, false, term(k, m)]);
      for (const [k, list] of Object.entries(warnings)) (byKey[k] ||= []).push(...list.map((m) => [m, true, term(k, m)]));
      for (const k of new Set(unpicked.values())) (byKey[k] ||= []).unshift(["Pick a record from the list, or give an IRI.", false]);
      for (const [k, message] of misread.values()) (byKey[k] ||= []).unshift([message, false]);
      const draw = (node, list) => {
        node.replaceChildren(...list.map(([m, w, title]) => el("span", { class: w ? "warn" : null, title: title || null }, m)));
        node.hidden = !list.length;
        node.classList.toggle("warn", list.length > 0 && list.every(([, w]) => w));
      };
      for (const [k, node] of Object.entries(problems)) if (k) draw(node, byKey[k] || []);
      draw(problems[""], Object.entries(byKey).filter(([k]) => !(k in problems) || !k).flatMap(([k, list]) => list.map(([m, w, title]) => [withName(k, m), w, title])));
    }

    /** The control for one value of field `f` at `i`. */
    function control(f, i) {
      const list = values[f.key];
      const id = "records-edit-" + f.key + "-" + i;
      const set = (v) => { list[i] = v; if (misread.delete(id)) show(); later(); };
      if (f.lang) {
        const row = list[i];
        return el("span", { class: "records-edit-lang" },
          el("input", { type: "text", class: "records-edit-langtag", "aria-label": f.label + " language", value: row.lang, size: 4,
            oninput: (e) => { row.lang = e.target.value; later(); } }),
          el("input", { type: "text", id, "aria-label": f.label, value: row.text, oninput: (e) => { row.text = e.target.value; later(); } }));
      }
      if (f.in && f.kind !== "boolean") return listed(Forms, f, { el, id, value: list[i], set, nameOf, other: () => free(f, i, set, id) });
      return free(f, i, set, id);
    }
    /** The control for any value of the field: a record picker, or the editor of its datatype. */
    function free(f, i, set, id) {
      const value = values[f.key][i];
      if (f.kind === "reference" || f.kind === "iri") return picker(f, value, set, id);
      return Forms.editor(unlisted(f), { el, id, value: value, name: f.label, editable: true, set,
        misread: (message) => { misread.set(id, [f.key, message]); show(); status.textContent = "Fix the fields marked below."; } });
    }

    /** A reference: the label shown, a box that finds records of the target class by label. */
    function picker(f, value, set, id) {
      // A record referred to by its name, with its IRI as the box's title (#1420); an IRI as is.
      const iriOf = value && typeof value === "object" ? value.id : value || "";
      const shown = value && typeof value === "object" ? value.label || nameOf(value.id)
        : value && (f.kind === "reference" || names.has(value)) ? nameOf(value) : value || "";
      const listId = id + "-list";
      const options = el("datalist", { id: listId });
      const input = el("input", { type: "text", id, list: listId, "aria-label": f.label, value: shown, size: 30, title: iriOf || null,
        placeholder: f.target ? "Find by name" : f.byName ? "Find by name, or an IRI" : "IRI" });
      const why = el("span", { class: "records-ref-why", role: "status" });
      let found = [];
      let asking = null;
      /** Takes `hit` as the value, or `text` when it is an IRI; otherwise marks the box. */
      const take = (text, hit) => {
        const iri = !text || /^[a-z][a-z0-9+.-]*:\S+$/i.test(text);
        // Text that names no record found is not a value: the field says so and Save waits.
        if (hit || iri) unpicked.delete(id);
        else unpicked.set(id, f.key);
        show();
        if (hit) { set({ id: hit.iri, label: hit.label }); input.title = hit.iri; }
        else if (iri) set(text);
        else if (unpicked.size) status.textContent = "Pick the records marked below.";
        return !!(hit || iri);
      };
      /** The one record found whose label is `text`, case aside (#578): as a combo box takes it. */
      const exact = (text) => {
        const same = found.filter((r) => (r.label || r.iri).toLowerCase() === text.toLowerCase());
        return same.length === 1 ? same[0] : null;
      };
      /** Finds the records of the target class (of any without one) named like `text`, for the list. */
      async function lookup(text) {
        try {
          const out = await ui.api("GET", "/" + enc(ctx.ds) + "/search/labels", { params: { q: text, ...(f.target ? { class: f.target } : {}), limit: "10" } });
          if (input.value.trim() !== text) return;
          found = out.results || [];
          // Records of one label are told apart by their IRI.
          const seen = {};
          for (const r of found) seen[r.label || r.iri] = (seen[r.label || r.iri] || 0) + 1;
          for (const r of found) r.shown = seen[r.label || r.iri] > 1 ? (r.label || r.iri) + " (" + r.iri + ")" : r.label || r.iri;
          options.replaceChildren(...found.map((r) => el("option", { value: r.shown }, r.iri)));
          why.textContent = "";
        } catch (e) {
          if (input.value.trim() !== text) return;
          found = [];
          options.replaceChildren();
          why.textContent = noSuggestions(e);
        }
      }
      input.addEventListener("input", () => {
        const text = input.value.trim();
        if (take(text, found.find((r) => r.shown === text))) { clearTimeout(asking); why.textContent = ""; return; }
        clearTimeout(asking);
        if (!f.byName || text.length < 2) return;
        asking = setTimeout(() => lookup(text), 250);
      });
      // Leaving a box whose text is not yet a record: the text is looked up now, and taken when
      // it is exactly one record's label. Save waits for it.
      input.addEventListener("change", () => {
        const text = input.value.trim();
        if (!unpicked.has(id) || !f.byName || !text) return;
        clearTimeout(asking);
        const done = lookup(text).then(() => {
          if (input.value.trim() === text && unpicked.has(id)) take(text, exact(text));
        });
        pending.add(done);
        done.finally(() => pending.delete(done));
      });
      return el("span", { class: "records-edit-ref" }, input, options, why);
    }

    /** The key's title of `k`, or the end of an IRI (`<…>`). */
    const titleOf = (k) => { const p = ctx.cls.properties.find((x) => x.key === k); return p ? p.title || p.key : shortName(k.replace(/^<|>$/g, "")); };

    /** The field of a key whose values are all inferred (#1774): read-only, with the keys they
     *  follow from. */
    function derivedField(f, d) {
      return el("div", { class: "shapes-field records-field records-edit-field records-edit-derived", "data-key": f.key },
        el("span", { class: "records-label" }, f.label),
        el("span", {}, el("span", { class: "records-edit-values" }, d.values.map((v) => el("span", { class: "records-edit-value" }, f.class ? nameOf(v) : v))),
          el("span", { class: "muted small" }, derivedFrom(d))));
    }
    const derivedFrom = (d) => (d.from.length ? "Derived from " + d.from.map(titleOf).join(" and ") + ": change it there." : "Derived from other values by the dataset's rules: it can't be changed here.");

    /** The field of key `f`: its label (required marked), its values, and its problems. */
    function field(f) {
      const d = inferred[f.key];
      if (d && d.only) return derivedField(f, d);
      const rows = el("div", { class: "records-edit-values" });
      // The box of value `i`, else + Add (#2234): a list drawn again has lost the focus.
      const focus = (i) => {
        const box = rows.querySelectorAll(":scope > .records-edit-value")[i];
        const at = (box && box.querySelector("input:not(.records-edit-langtag), select, textarea")) || rows.querySelector(":scope > button");
        if (at) at.focus();
      };
      const draw = () => {
        const list = values[f.key]; // replaced after "Keep mine"
        for (const boxes of [unpicked, misread]) for (const k of [...boxes.keys()]) if (k.startsWith("records-edit-" + f.key + "-")) boxes.delete(k);
        if (!list.length && (f.single || f.lang || f.required)) list.push(f.lang ? { lang: "", text: "" } : f.kind === "boolean" ? null : "");
        rows.replaceChildren(...list.map((_, i) => el("div", { class: "records-edit-value" }, control(f, i),
          f.single && !f.lang ? null : el("button", { type: "button", class: "icon-btn", "aria-label": "Remove this value of " + f.label, title: "Remove",
            onclick: () => { list.splice(i, 1); draw(); later(); focus(Math.min(i, list.length - 1)); } }, "×"))));
        if (!f.single || f.lang) rows.append(el("button", { type: "button", class: "btn small", onclick: () => { list.push(f.lang ? { lang: "", text: "" } : ""); draw(); focus(list.length - 1); } }, "+ Add"));
      };
      draw();
      redraw.push(draw);
      const problem = el("span", { class: "records-edit-problem", role: "alert", hidden: true });
      problems[f.key] = problem;
      return el("div", { class: "shapes-field records-field records-edit-field", "data-key": f.key },
        el("label", { class: "records-label", for: "records-edit-" + f.key + "-0" }, f.label, f.required ? el("span", { class: "records-required", title: "Required" }, " *") : null),
        el("span", {}, rows, problem, f.description ? el("span", { class: "muted small" }, f.description) : null,
          d ? el("span", { class: "muted small" }, d.values.map((v) => "“" + (f.class ? nameOf(v) : v) + "”").join(", ") + ": " + derivedFrom(d).replace(/^D/, "d")) : null));
    }

    /** `wkt` in `crs`, by the server's `geof:transform`; null when it has no place there. */
    async function transform(wkt, crs) {
      const r = await call("POST", "/" + enc(ctx.ds) + "/sparql", undefined, { "Content-Type": "application/sparql-query", Accept: "application/sparql-results+json" },
        `SELECT (<http://www.opengis.net/def/function/geosparql/transform>("${wkt}"^^<http://www.opengis.net/ont/geosparql#wktLiteral>, <${crs}>) AS ?w) {}`);
      if (r.status !== 200 || !r.json) throw new Error(r.text || "the server answers " + r.status);
      const [row] = r.json.results.bindings;
      return row && row.w ? row.w.value : null;
    }

    /** The geometry's text and map (records-geometry.js), and what the server says of it. */
    function geometryField() {
      const id = "records-edit-" + geoKey.key;
      const label = geoKey.title || geoKey.key;
      const problem = el("span", { class: "records-edit-problem", role: "alert", hidden: true });
      problems[geoKey.key] = problem;
      const editor = Geometry.field({ el, ds: ctx.ds, id, label, value: geo.original,
        stored: geo.stored && { ...geo.stored, chosen: ui.store.get(AS_STORED) === "1",
          choose: (own) => ui.store.set(AS_STORED, own ? "1" : ""), transform },
        onChange: (g, error, crs) => { geo.now = g; geo.crs = crs || null; geo.error = error || null; later(); } });
      return el("div", { class: "shapes-field records-field records-edit-field records-edit-geometry", "data-key": geoKey.key },
        el("label", { class: "records-label", for: id }, label),
        el("span", {}, editor, problem));
    }

    const head = el("div", { class: "records-record-head" },
      el("div", {}, el("h2", {}, ctx.iri ? "Edit " + title : "New " + (ctx.cls.title || ctx.cls.id)),
        ctx.iri ? el("p", { class: "muted small mono" }, ctx.iri) : null));
    if (!ctx.iri && !ctx.cls.iriTemplate) {
      iriBox = el("input", { type: "url", id: "records-edit-iri", size: 40, oninput: later, placeholder: "urn:uuid:… when left empty", "aria-label": "The new record's IRI" });
    }
    problems[""] = el("p", { class: "records-edit-problem", role: "alert", hidden: true });
    const save = el("button", { type: "button", class: "btn primary", id: "records-save" }, ctx.iri ? "Save" : "Create");
    const cancel = el("button", { type: "button", class: "btn", onclick: () => ctx.closed() }, "Cancel");
    const del = ctx.iri ? el("button", { type: "button", class: "btn danger", id: "records-delete" }, "Delete…") : null;
    box.replaceChildren(...[head,
      iriBox ? el("label", { class: "small records-edit-iri" }, "IRI ", iriBox) : null,
      ctx.cls.iriTemplate && !ctx.iri ? el("p", { class: "muted small" }, "The IRI is made from ", el("code", {}, ctx.cls.iriTemplate), ".") : null,
      where.graphs.length ? el("p", { class: "small records-edit-graph" },
        el("label", { for: "records-edit-graph" }, "Stored in "), graphPicker(el, where, graph, "records-edit-graph", (g) => { graph = g; later(); })) : null,
      el("fieldset", { class: "records-group" }, el("legend", {}, "Values"), ...fields.map(field), geoKey ? geometryField() : null,
        fields.length ? null : el("p", { class: "muted small" }, "No key of this class can be written here: its paths are not one property.")),
      others.length ? el("p", { class: "muted small" }, "Not edited here: ", others.map((p) => p.title || p.key).join(", "), ".") : null,
      problems[""], status,
      el("div", { class: "records-actions" }, save, cancel, el("span", { class: "grow" }), del)].filter(Boolean));

    save.onclick = async () => {
      clearTimeout(checking);
      if (pending.size) await Promise.all([...pending]);
      if (unpicked.size) { show(); status.textContent = "Not saved: pick the records marked below."; return; }
      if (misread.size) { show(); status.textContent = "Not saved: fix the fields marked below."; return; }
      if (noGraph()) { status.textContent = "Not saved: choose the graph that the record goes to."; return; }
      const body = payload();
      if (geo && geo.error) { show(); status.textContent = "Not saved: fix the geometry."; return; }
      const geometry = geoChanged();
      if (ctx.iri && !Object.keys(body).length && !geometry) { ctx.closed(); return; }
      save.disabled = true;
      let again = null;
      try {
        // A new record is not made when its geometry cannot be stored.
        const refused = !ctx.iri && geometry ? await newGeometryRefused() : null;
        if (refused) { show({ [geoKey.key]: [refused] }); status.textContent = "Not saved: fix the fields marked below."; return; }
        // The keys through the REST API, then the geometry through the OGC API.
        const keys = !ctx.iri || Object.keys(body).length > 0;
        const r = !keys ? null : ctx.iri
          ? await call("PATCH", api + "/" + enc(ctx.iri), body, etag ? { "If-Match": etag } : {})
          : await call("POST", createUrl(false), body);
        if (!r || r.status === 200 || r.status === 201) {
          const done = ctx.iri ? "Saved" : where.graphs.length ? "Created in " + graphName(graph) : "Created";
          const iri = (r && r.json && r.json.id) || ctx.iri;
          let flagged = r ? r.flagged : 0;
          if (geometry) {
            const g = await saveGeometry(iri, !r);
            if (!g.ok && !r) {
              if (g.status === 412) status.textContent = "Someone changed the record since you opened it: open it again.";
              else { show(isRefusal(g.json) ? problemsByKey(g.json, iri) : { [geoKey.key]: [g.text] }); status.textContent = "Not saved: fix the fields marked below."; }
              return;
            }
            if (!g.ok) {
              ui.toast(done + ", but not the geometry: " + g.text, "warn");
              ctx.saved(iri);
              return;
            }
            flagged += g.flagged;
          }
          if (flagged) ui.toast(done + ", but it breaks the shapes in " + (flagged === 1 ? "one place" : flagged + " places") + ".", "warn");
          else ui.toast(done, "ok");
          ctx.saved(iri);
          return;
        }
        if (r.status === 422) {
          show(problemsByKey(r.json, ctx.iri));
          status.textContent = isRefusal(r.json) ? "Not saved. " + REFUSED + " Fix what is marked below." : "Not saved: fix the fields marked below.";
          return;
        }
        if (r.status === 412) again = await conflict(body);
        else status.textContent = "Not saved: " + (r.text || r.status);
      } finally { save.disabled = false; }
      if (again === "mine") save.onclick();
      else if (again === "theirs") open(shared, ctx);
    };

    /**
     * Writes the geometry of record `iri` (`PATCH` of its OGC API feature). `first`: nothing
     * was written before, so the feature's ETag as read still holds. After the keys were
     * written it does not: the geometry is read again, and written only if it is still the
     * one the form started from.
     */
    async function saveGeometry(iri, first) {
      let tag = first ? geo.etag : null;
      if (!first && ctx.iri) {
        const now = await call("GET", items + enc(iri) + "?f=json");
        if (now.status !== 200) return { ok: false, status: now.status, text: now.text || String(now.status) };
        if (!Geometry.same((now.json && now.json.geometry) || null, geo.original)) {
          return { ok: false, status: 412, text: "someone changed it since you opened the record" };
        }
        tag = now.etag;
      }
      const g = await call("PATCH", items + enc(iri), { geometry: geo.now }, geoHeaders(tag));
      return { ok: g.status === 200, status: g.status, text: g.text || String(g.status), json: g.json, flagged: g.flagged };
    }

    /** Someone changed the record since it was read: their values against these, by key.
     *  Answers "mine" (save again over theirs) or "theirs" (open the record as it is now). */
    async function conflict(mine) {
      const r = await call("GET", recordUrl(ctx.iri));
      if (r.status !== 200) { status.textContent = "The record is gone: " + (r.text || r.status); return; }
      const theirs = {};
      for (const f of fields) theirs[f.key] = bodyValue(f, f.lang ? langRows(r.json[f.key]) : listOf(r.json[f.key]));
      const text = (v) => (v == null ? "" : typeof v === "object" ? JSON.stringify(v) : String(v));
      const d = el("dialog", { class: "dlg records-conflict", "aria-label": "The record changed" },
        el("div", { class: "dlg-body" },
          el("h3", {}, "Someone changed this record"),
          el("p", { class: "muted small" }, "Since you opened it, the record was saved by someone else. These are the keys you changed:"),
          el("table", { class: "records-subtable" },
            el("thead", {}, el("tr", {}, el("th", {}, "Key"), el("th", {}, "Theirs"), el("th", {}, "Yours"))),
            el("tbody", {}, Object.keys(mine).map((k) => el("tr", {}, el("td", {}, k), el("td", {}, text(theirs[k])), el("td", {}, text(mine[k]))))))),
        el("div", { class: "dlg-foot" },
          el("button", { type: "button", class: "btn", value: "theirs", onclick: () => d.close("theirs") }, "Take theirs"),
          el("button", { type: "button", class: "btn primary", value: "mine", onclick: () => d.close("mine") }, "Keep mine")));
      document.body.append(d);
      d.showModal();
      const choice = await new Promise((resolve) => d.addEventListener("close", () => resolve(d.returnValue), { once: true }));
      d.remove();
      if (choice === "mine") {
        // Mine over theirs: the keys I changed, against the record as it is now; the
        // keys I did not change take their values, so that a save does not undo them.
        for (const f of fields) if (!(f.key in mine)) values[f.key] = f.lang ? langRows(r.json[f.key]) : listOf(r.json[f.key]);
        etag = r.etag;
        original = theirs;
        checkedFor = null;
        for (const draw of redraw) draw();
      }
      return choice;
    }

    /** Why a dataset that refuses what breaks its shapes keeps the record (#1662). */
    function undeletable(answer) {
      show(refusedByKey(answer, ctx.iri).errors);
      status.textContent = "Not deleted. " + REFUSED + " What the delete would break is listed above.";
    }
    if (del) del.onclick = async () => {
      const dry = await call("DELETE", api + "/" + enc(ctx.iri) + "?dry=true", undefined, etag ? { "If-Match": etag } : {});
      if (dry.status !== 200) { status.textContent = "Cannot be deleted: " + (dry.text || dry.status); return; }
      if (dry.json && dry.json.refused) { undeletable(dry.json); return; }
      const links = (dry.json && dry.json.referencedBy) || 0;
      const stays = staysText(dry.json && dry.json.stays);
      const linked = `${links} link${links === 1 ? "" : "s"} you can see from other resources to this record`;
      const answer = await ui.confirmDialog("Delete " + title,
        // Counted under the caller's view: links they cannot read are not in it.
        (stays ? stays + " " : "")
          + (!links ? "No link you can see from another resource points to this record."
            : recordStays(dry.json.stays) ? `${linked} will stay.` : `${linked} will be left pointing at nothing.`));
      if (!answer.ok) return;
      const r = await call("DELETE", api + "/" + enc(ctx.iri), undefined, etag ? { "If-Match": etag } : {});
      if (r.status === 204) { ui.toast("Deleted", "ok"); ctx.deleted(); return; }
      if (isRefusal(r.json)) { undeletable(r.json); return; }
      status.textContent = r.status === 412 ? "Someone changed the record since you opened it: open it again." : "Not deleted: " + (r.text || r.status);
    };

    // Opened at a field (`ctx.field`, #1157): that field marked, scrolled to and focused.
    const at = ctx.field ? [...box.querySelectorAll(".records-edit-field")].find((n) => n.dataset.key === ctx.field) : null;
    if (at) {
      at.classList.add("records-edit-linked");
      const control = at.querySelector("input:not([type=hidden]), textarea, select, button");
      at.scrollIntoView({ block: "center" });
      if (control) control.focus({ preventScroll: true });
    }

    // The first check: required keys of a new record are named at once.
    if (!ctx.iri) later();
  }

  /** Whether a delete leaves the record itself, in another class or with values. */
  const recordStays = (stays) => !!stays && ((stays.classes || []).length > 0 || stays.values > 0);

  /** What a delete leaves of a record (#2212), from its dry run's `stays`; "" when nothing. */
  function staysText(stays) {
    if (!stays) return "";
    const classes = (stays.classes || []).map((c) => c.title);
    const last = classes.pop();
    const as = last == null ? "" : `stays in ${classes.length ? classes.join(", ") + " and " : ""}${last}`;
    const n = stays.values || 0;
    const values = n ? `${n} value${n === 1 ? "" : "s"} that this form does not show` : "";
    const m = stays.nested || 0;
    return [
      recordStays(stays) ? `Part of the record is not deleted: it ${as && values ? `${as}, with ${values}` : as || `keeps ${values}`}.` : "",
      m ? `${m} nested object${m === 1 ? "" : "s"} of the record ${m === 1 ? "is" : "are"} not deleted: something else links to ${m === 1 ? "it" : "them"}, or you may not change all of ${m === 1 ? "it" : "them"}.` : "",
    ].filter(Boolean).join(" ");
  }

  const api = { open, graphsFor, graphName, graphParam, graphPicker, staysText, recordStays, violations, said, refusedByKey, isRefusal, REFUSED, flagsByKey, withName, term, notChecked, NOT_CHECKED, listOf, langRows, langMap, bodyValue, changes, problemsByKey, formField, listed, unlisted, shortName, noSuggestions };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.TripleTrailRecordEdit = api;
})(typeof window !== "undefined" ? window : globalThis);
