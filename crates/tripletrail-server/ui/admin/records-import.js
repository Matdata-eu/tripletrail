// Records' CSV import (#1155, three steps since #1494): rows of a CSV file as records of the class
// shown, through the REST API's `POST /{ds}/api/import`. records.js opens it with
// TripleTrailRecordImport.open(ui, ctx) for a class whose `/search/classes` entry is `writable`.
//
// 1. File: a drop zone or a file button; what was read (rows, columns, separator, size) and
//    the first rows. An empty CSV for the class (a column per writable key) can be downloaded.
// 2. Columns: per column its first values, the key it goes to, that key's type, unit and
//    whether it is required, and how it was matched. How rows find their record (the id
//    column, or every row is new) is its own question. Required keys not in the file are named.
// 3. Review: the import runs with `dry=true` on entering the step: each row as it will be
//    written, a changed cell as old → new, a cell that cannot be written outlined with a plain
//    reason. Rows that need a fix can be skipped: they are left out of the file before it is
//    sent. Import writes the rest in one transaction.
// 4. Done: the counts, Show them in the grid (ctx.imported(ids)) and the skipped rows as a CSV.
//
// A class whose geometry the OGC API writes (`collection`) takes it from the file too (#1496):
// a latitude and a longitude, an X and a Y in a CRS (an EPSG code), or WKT, guessed from the
// columns' names and chosen under the columns; the review shows each row's point.
"use strict";

(function (root) {
  // ---------- pure helpers (tested in ui/test/records-import.test.js) ----------

  /** The separator the server reads: `;` when the first line has more of them than `,`. */
  function separatorOf(text) {
    const line = String(text || "").replace(/^\uFEFF/, "").split(/\r?\n/, 1)[0] || "";
    return (line.match(/;/g) || []).length > (line.match(/,/g) || []).length ? ";" : ",";
  }

  /** The text of a file's bytes, and its encoding: UTF-8, or, when it is not, Windows-1252, which
   *  spreadsheets on Windows write and which holds all of Latin-1 (#2051). */
  function decode(bytes) {
    try { return { text: new TextDecoder("utf-8", { fatal: true }).decode(bytes), encoding: "UTF-8" }; } catch { /* not UTF-8 */ }
    return { text: new TextDecoder("windows-1252").decode(bytes), encoding: "Windows-1252" };
  }

  /** The numbers of a cell with a point for a decimal comma, as the server reads them (#2100). */
  const pointed = (cell) => cell.split("|").map((v) => (COMMA.test(v) || THOUSANDS.test(v) ? v.replace(/\./g, "").replace(",", ".") : v)).join("|");
  const COMMA = /^\s*[-+]?(\d+|\d{1,3}(\.\d{3})+),\d+\s*$/, THOUSANDS = /^\s*[-+]?\d{1,3}(\.\d{3})+\s*$/;

  /** A CSV text as the server reads it: the separator, the header (cells trimmed) and the rows,
   *  each with the line it starts on, its cells (padded to the header) and its text as written.
   *  Rows whose cells are all empty are left out, as the server leaves them out. */
  function parse(text) {
    const t = String(text || "").replace(/^\uFEFF/, "");
    const sep = separatorOf(t);
    const records = [];
    let cells = [], cell = "", quoted = false, line = 1, start = 0, startLine = 1, i = 0;
    const end = (to) => {
      cells.push(cell);
      records.push({ line: startLine, cells, raw: t.slice(start, to).replace(/\r$/, "") });
      cells = []; cell = "";
    };
    for (; i < t.length; i++) {
      const ch = t[i];
      if (quoted) {
        if (ch === '"' && t[i + 1] === '"') { cell += '"'; i++; }
        else if (ch === '"') quoted = false;
        else { if (ch === "\n") line++; cell += ch; }
      } else if (ch === '"') quoted = true;
      else if (ch === sep) { cells.push(cell); cell = ""; }
      else if (ch === "\n") { end(i); line++; start = i + 1; startLine = line; }
      else if (ch !== "\r" || t[i + 1] !== "\n") cell += ch;
    }
    if (cell !== "" || cells.length || start < t.length) end(t.length);
    const head = records.shift();
    const header = head ? head.cells.map((c) => c.trim()) : [];
    const rows = records
      .map((r) => ({ ...r, cells: header.map((_, j) => r.cells[j] ?? "") }))
      .filter((r) => r.cells.some((c) => c.trim() !== ""));
    return { sep, header, headerRaw: head ? head.raw : "", rows, wide: records.filter((r) => r.cells.length > header.length).map((r) => r.line) };
  }

  /** The header of a CSV text: its first line's cells, quotes taken off. */
  const headerOf = (text) => { const h = parse(text).header; return h.length ? h : [""]; };

  const squash = (s) => String(s || "").toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

  /** The key a column goes to at first, and how it was matched: `id`, a key of the same name
   *  or title (case, spaces and signs aside), or "" for none. `keys` are names or properties. */
  function match(column, keys) {
    const c = squash(column);
    if (c === "id" || c === "iri") return { key: "id", how: "name" };
    for (const k of keys) {
      const p = typeof k === "string" ? { key: k } : k;
      if (squash(p.key) === c || (p.title && squash(p.title) === c)) return { key: p.key, how: "name" };
    }
    return { key: "", how: "none" };
  }
  const guess = (column, keys) => match(column, keys).key;

  /** The import's `columns`: every column, mapped to its key or to null; a link column matched
   *  by a key of its records (`by[i]`, #1495) as `{key, match}`. */
  function columnsBody(columns, chosen, by) {
    const out = {};
    columns.forEach((c, i) => {
      out[c] = !chosen[i] ? null : by && by[i] ? { key: chosen[i], match: by[i] } : chosen[i];
    });
    return out;
  }

  const isIri = (v) => /^[a-z][a-z0-9+.-]*:[^\s<>"{}|^`\\]+$/i.test(v);

  /** How a link column's values name their records at first (#1495): "" (their IRIs) when
   *  every value is one, else the target's key `code`, `label` or the first it offers. */
  function linkBy(values, p) {
    const keys = (p && p.match) || [];
    if (!keys.length || values.every((v) => v.split("|").every((x) => !x.trim() || isIri(x.trim())))) return "";
    return keys.find((k) => /^(code|id|identifier)$/i.test(k)) || keys.find((k) => /label|name/i.test(k)) || keys[0];
  }

  /** A CSV of the header and these rows, as written in the file. */
  const csvOf = (parsed, rows) => [parsed.headerRaw, ...rows.map((r) => r.raw)].join("\n") + "\n";

  /** An empty CSV for a class: `id` and a column per writable key, separated by `,`. */
  function template(properties) {
    const q = (s) => (/[",\n;]/.test(s) ? '"' + s.replaceAll('"', '""') + '"' : s);
    return ["id", ...properties.filter((p) => p.writable && p.kind !== "geometry" && p.kind !== "object").map((p) => p.key)].map(q).join(",") + "\n";
  }

  const KINDS = {
    integer: "whole number", int: "whole number", long: "whole number", short: "whole number",
    nonNegativeInteger: "whole number", positiveInteger: "whole number",
    decimal: "number", double: "number", float: "number", boolean: "yes / no", date: "date",
    dateTime: "date and time", gYear: "year", gYearMonth: "month", string: "text", langString: "text", anyURI: "address",
  };
  const local = (iri) => { const n = String(iri || "").replace(/^.*[#/]/, ""); try { return decodeURIComponent(n); } catch (e) { return n; } };

  /** What a key takes, in words: "whole number · km/h · required". */
  function kindText(p) {
    if (!p) return "";
    const what = p.kind === "reference" ? "link to " + (p.target || "a record")
      : p.kind === "boolean" ? "yes / no"
        : p.datatypes ? (p.datatypes.some((d) => /#gYear/.test(d)) ? "date, month or year" : "date, with or without a time") // #1839, #2056
          : KINDS[local(p.datatype)] || (p.kind === "number" ? "number" : p.kind === "iri" ? "IRI" : "text");
    return [what, p.unit, p.required ? "required" : null].filter(Boolean).join(" · ");
  }

  /** A server's reason, for a person: "Max speed: “fast” is not a whole number, such as 120." */
  function plain(e, p) {
    const name = p ? p.title || p.key : e.key;
    const v = e.value != null ? "“" + e.value + "”" : "The value";
    const m = String(e.message || "");
    let why = null;
    const dt = /is not a valid \S*?#?(\w+)$/.exec(m);
    if (dt) {
      const k = KINDS[dt[1]];
      // #2014: a spreadsheet's `23,689`.
      why = k === "number" && COMMA.test(e.value) ? `${v} has a decimal comma. Write it with a point: ${pointed(e.value)}, or choose the comma as the decimal sign.`
        : k === "whole number" ? `${v} is not a whole number${p && p.unit ? " of " + p.unit : ""}. It takes one such as 120.`
        : k === "number" ? `${v} is not a number. It takes one such as 12.5.`
          : k === "yes / no" ? `${v} is not yes or no. Write true or false.`
            : k === "date" ? `${v} is not a date. Write it as 2026-12-31.`
              : k === "date and time" ? `${v} is not a date and time. Write it as 2026-12-31T08:00:00Z.`
                : null;
    } else if (e.key === "geometry") {
      return "Geometry: " + m + "."; // #1496: "Lat 95 is not between -90 and 90"
    } else if (/ is not a date .+ or a date and time /.test(m)) {
      why = `${v} is not a date. Write it as 2026-12-31 or 2026-12-31T08:00:00Z.`; // #1839
    } else if (/^(no \S|\d+ .+ have )/.test(m)) {
      why = m + "."; // a link matched by a key (#1495): "no Station has code XYZ"
    } else if (/IRI/.test(m)) {
      why = p && p.kind === "reference"
        ? `${v} is not a link to a ${p.target || "record"}. Write its IRI, such as https://example.org/…`
        : `${v} is not an IRI. Write an address such as https://example.org/…`;
    }
    return (name ? name + ": " : "") + (why || m);
  }

  /** The cell's value as a person reads it: Yes/No, a number with its unit, a link by its label
   *  (`labels`: IRI → label) or its IRI's last part; several values joined. */
  function readable(cell, p, labels) {
    const parts = String(cell == null ? "" : cell).split("|").map((s) => s.trim()).filter(Boolean);
    return parts.map((s) => {
      if (!p) return s;
      if (p.kind === "boolean") return /^(true|1|yes)$/i.test(s) ? "Yes" : /^(false|0|no)$/i.test(s) ? "No" : s;
      if (p.kind === "number") return p.unit ? s + " " + p.unit : s;
      if (p.kind === "reference") return (labels && labels[s]) || local(s) || s;
      return s;
    }).join(", ");
  }

  /** A record's value of a key (from the REST API) as the cell text it would be. */
  function asCell(v) {
    if (v == null) return "";
    if (Array.isArray(v)) return v.map(asCell).join("|");
    if (typeof v === "object") return v.id || v.iri || "";
    return String(v);
  }

  /** The keys whose values a row changes, of a record there already: the server says what each
   *  one replaces (`before`), all of it (#2419). */
  function changed(r, row, chosen, prop, commas) {
    const before = (r && r.before) || {};
    return [...new Set(chosen.filter((k, i) => k && k in before
      && (chosen.filter((x) => x === k).length > 1 || changes(commas && commas.has(i) ? pointed(row.cells[i]) : row.cells[i], before[k], prop(k)))))];
  }

  /** Whether a cell sets a key to something else than `old` (an empty cell changes nothing). */
  function changes(cell, old, p) {
    const c = String(cell || "").trim();
    if (!c) return false;
    const norm = (s) => {
      const t = String(s).trim();
      if (p && p.kind === "boolean") return /^(true|1|yes)$/i.test(t) ? "true" : /^(false|0|no)$/i.test(t) ? "false" : t;
      if (p && p.kind === "number" && t !== "" && !isNaN(Number(t))) return /\d(?:\.?\d){15}/.test(t) ? t : String(Number(t));
      return t;
    };
    const set = (s) => s.split("|").map(norm).filter(Boolean).sort().join("|");
    return set(c) !== set(asCell(old));
  }

  /** The geometry a file's columns give at first (#1496): `form` "latlon", "xy", "wkt" or ""
   *  and each part's column (its place, -1 for none), from the columns' names. */
  function geometryGuess(header) {
    const find = (re) => header.findIndex((h) => re.test(squash(h)));
    const g = { form: "", lat: find(/^(lat|latitude|breedte|breite)$/), lon: find(/^(lon|lng|long|longitude|lengte|lange)$/),
      x: find(/^(x|easting|east|xcoord|xcoordinate)$/), y: find(/^(y|northing|north|ycoord|ycoordinate)$/),
      wkt: find(/^(wkt|geometry|geom|geometrie|shape|the_geom|thegeom|wktgeometry)$/), crs: "" };
    g.form = g.lat >= 0 && g.lon >= 0 ? "latlon" : g.wkt >= 0 ? "wkt" : g.x >= 0 && g.y >= 0 ? "xy" : "";
    return g;
  }

  /** The columns (places) a geometry takes. */
  const geometryColumns = (g) => (!g || !g.form ? [] : g.form === "latlon" ? [g.lat, g.lon] : g.form === "xy" ? [g.x, g.y] : [g.wkt]).filter((i) => i >= 0);

  /** The import's `geometry` for `g` over `header`, or null (no form, or a part without a column). */
  function geometryBody(g, header) {
    if (!g || !g.form) return null;
    const name = (i) => (i >= 0 ? header[i] : null);
    const out = g.form === "latlon" ? { lat: name(g.lat), lon: name(g.lon) }
      : g.form === "xy" ? { x: name(g.x), y: name(g.y), crs: (g.crs || "").trim() || null }
        : { wkt: name(g.wkt), ...((g.crs || "").trim() ? { crs: g.crs.trim() } : {}) };
    return Object.values(out).every((v) => v) ? out : null;
  }

  /** A row's geometry as the report gives it (WKT in WGS 84), for a person: a point as
   *  "50.84500, 4.35700" (latitude first), another shape by its kind and points. */
  function placeText(wkt) {
    const w = String(wkt || "").trim();
    const pt = /^POINT\s*(?:Z|M|ZM)?\s*\(\s*(-?[\d.eE+-]+)\s+(-?[\d.eE+-]+)/i.exec(w);
    if (pt) return `${Number(pt[2]).toFixed(5)}, ${Number(pt[1]).toFixed(5)}`;
    const kind = /^([A-Za-z]+)/.exec(w);
    if (!kind) return w;
    const n = (w.match(/-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?\s+-?\d/g) || []).length;
    return kind[1].charAt(0) + kind[1].slice(1).toLowerCase() + ` (${plural(n, "point")})`;
  }

  const plural = (n, one, many) => `${n} ${n === 1 ? one : many || one + "s"}`;
  const lines = (rows) => (rows.length === 1 ? "line " : "lines ") + rows.map((r) => r.line).join(", ");

  const pure = { decode, pointed, parse, separatorOf, headerOf, match, guess, columnsBody, linkBy, csvOf, template, kindText, plain, readable, changes, changed, plural, geometryGuess, geometryColumns, geometryBody, placeText };
  if (typeof module !== "undefined" && module.exports) {
    module.exports = pure;
    return;
  }

  // ---------- the dialog ----------

  const enc = encodeURIComponent;
  const MAX_ROWS = 1000;
  const SEPARATORS = { ",": "commas", ";": "semicolons" };

  async function open(ui, ctx) {
    const el = (...a) => ui.el(...a);
    const cls = ctx.cls;
    const title = cls.title || cls.id;
    const props = (cls.properties || []).filter((p) => p.writable && p.kind !== "object");
    const keys = props.filter((p) => p.kind !== "geometry");
    const prop = (key) => props.find((p) => p.key === key);
    const url = "/" + enc(ctx.ds) + "/api/import";
    const s = { step: 1, file: null, parsed: null, chosen: [], how: [], linkBy: [], by: "id", report: null, filter: "all", skip: true, done: null, labels: {}, geo: null, decimal: "", found: "", commas: new Set(), where: { graphs: [] }, graph: null };
    // The geometry is imported when the OGC API writes the class's (#1496).
    const geoWritable = !!cls.collection;
    // The graph that new records go to (#2417): asked for at once, drawn in the review.
    const Edit = window.TripleTrailRecordEdit;
    const asked = Edit.graphsFor(ui, ctx.ds, cls);
    const geoUsed = () => geometryColumns(s.geo);
    const geoSet = () => !!geometryBody(s.geo, s.parsed ? s.parsed.header : []);

    const head = el("div", { class: "dlg-head" });
    const body = el("div", { class: "dlg-body ri-body" });
    const note = el("span", { class: "muted small ri-note", id: "records-import-note", role: "status" });
    const back = el("button", { type: "button", class: "btn", id: "records-import-back" }, "Back");
    const cancel = el("button", { type: "button", class: "btn", id: "records-import-cancel" }, "Cancel");
    const next = el("button", { type: "button", class: "btn primary", id: "records-import-next" });
    const d = el("dialog", { class: "dlg records-import", "aria-labelledby": "records-import-title" },
      head, body, el("div", { class: "dlg-foot ri-foot" }, note, back, cancel, next));
    cancel.onclick = () => d.close();
    back.onclick = () => go(s.step - 1);

    // ---- the steps' heading ----
    const STEPS = ["File", "Columns", "Review"];
    const reachable = (n) => n === 1 || (s.parsed && !trouble() && (n === 2 || s.chosen.some(Boolean) || geoSet()));
    function drawHead() {
      head.replaceChildren(...[
        el("h2", { id: "records-import-title" }, "Import records into " + title),
        s.step < 4 ? el("nav", { class: "ri-steps", "aria-label": "Steps" }, STEPS.map((label, i) => {
          const n = i + 1;
          return el("button", { type: "button", class: "ri-step" + (s.step === n ? " on" : s.step > n ? " done" : ""),
            "aria-current": s.step === n ? "step" : null, disabled: reachable(n) && n !== s.step ? null : "",
            onclick: () => go(n) }, el("span", { class: "ri-dot", "aria-hidden": "true" }, s.step > n ? "✓" : String(n)), label);
        })) : null,
        el("button", { class: "icon-btn close", type: "button", "aria-label": "Close", onclick: () => d.close() }, "✕")].filter(Boolean));
    }

    /** Why the file cannot go on, or null. */
    function trouble() {
      const p = s.parsed;
      if (!p) return null;
      if (!p.header.some(Boolean)) return "The file has no header: its first line names the columns.";
      const twice = p.header.find((h, i) => h && p.header.indexOf(h) !== i);
      if (twice) return `The file has two columns ${twice}: name each column once.`;
      if (p.wide.length) return `Line ${p.wide[0]} has more cells than the header.`;
      if (!p.rows.length) return "The file has a header but no rows.";
      if (p.rows.length > MAX_ROWS) return `The file has ${p.rows.length.toLocaleString("en")} rows; an import takes at most 1,000. Split it.`;
      return null;
    }

    async function take(f) {
      if (!f) return;
      const { text, encoding } = decode(await f.arrayBuffer());
      s.file = { name: f.name, size: f.size, encoding };
      s.parsed = parse(text);
      s.decimal = "";
      // Columns the person matched are kept when the same header comes back.
      const old = s.oldHeader;
      s.chosen = []; s.how = []; s.linkBy = [];
      s.parsed.header.forEach((h, i) => {
        const j = old ? old.header.indexOf(h) : -1;
        if (j >= 0) { s.chosen[i] = old.chosen[j]; s.how[i] = old.how[j]; s.linkBy[i] = old.linkBy[j] || ""; return; }
        const m = match(h, keys);
        s.chosen[i] = m.key; s.how[i] = m.key ? m.how : (h ? "none" : "out");
        s.linkBy[i] = linkBy(s.parsed.rows.map((r) => r.cells[i].trim()).filter(Boolean), prop(m.key));
      });
      s.by = s.chosen.includes("id") ? "id" : "new";
      // The geometry's columns go there alone; one the person chose before is kept.
      s.geo = !geoWritable ? null
        : old && old.geo && old.geo.form && sameHeader(old.header, s.parsed.header) ? { ...old.geo }
          : geometryGuess(s.parsed.header);
      for (const i of geoUsed()) { s.chosen[i] = ""; s.how[i] = "geo"; }
      s.report = null;
      draw();
    }
    const remember = () => { if (s.parsed) s.oldHeader = { header: s.parsed.header, chosen: s.chosen.slice(), how: s.how.slice(), linkBy: s.linkBy.slice(), geo: s.geo && { ...s.geo } }; };
    const sameHeader = (a, b) => a.length === b.length && a.every((h, i) => h === b[i]);

    // ---- step 1: the file ----
    function drawFile() {
      const input = el("input", { type: "file", id: "records-import-file", class: "ri-input", accept: ".csv,text/csv",
        onchange: () => { remember(); take(input.files && input.files[0]); } });
      const choose = el("label", { class: "btn", for: "records-import-file" }, s.file ? "Choose another file" : "Choose a file");
      const p = s.parsed;
      const zone = el("div", { class: "ri-drop", id: "records-import-drop" },
        el("span", { class: "ri-file-icon", "aria-hidden": "true" }, "▤"),
        el("div", { class: "ri-drop-text" }, s.file
          ? [el("b", {}, s.file.name), el("span", { class: "muted small", id: "records-import-read" },
            [plural(p.rows.length, "row"), plural(p.header.length, "column"), "separated by " + SEPARATORS[p.sep], ...(s.file.encoding === "UTF-8" ? [] : ["text in " + s.file.encoding]), ui.fmtBytes(s.file.size)].join(" · "))]
          : [el("b", {}, "Drop a CSV file here"), el("span", { class: "muted small" }, "or choose one.")]),
        choose, input);
      zone.addEventListener("dragover", (e) => { e.preventDefault(); zone.classList.add("over"); });
      zone.addEventListener("dragleave", () => zone.classList.remove("over"));
      zone.addEventListener("drop", (e) => { e.preventDefault(); zone.classList.remove("over"); remember(); take(e.dataTransfer.files[0]); });
      const blank = el("a", { href: "#", id: "records-import-template", onclick: (e) => {
        e.preventDefault();
        download(template(props), title.replace(/\W+/g, "-").toLowerCase() + ".csv");
      } }, "Download an empty CSV for " + title);
      // How `23,689` is read (#2100): found from the numbers, or chosen.
      const decimal = p && p.rows.length ? el("p", { class: "small" }, el("label", {}, "Decimal sign of its numbers ",
        el("select", { id: "records-import-decimal", onchange: (e) => { s.decimal = e.target.value; s.report = null; } },
          [["", "find out from the numbers"], ["comma", "comma (23,689)"], ["point", "point (23.689)"]].map(([v, name]) => el("option", { value: v, selected: v === s.decimal ? "" : null }, name))))) : null;
      const out = [zone, decimal, el("p", { class: "muted small" },
        "Up to 1,000 rows, cells separated by , or ;. Each row is a record; several values of one key are separated by |. Not sure what goes in it? ", blank, " (a column per key).")];
      const bad = trouble();
      if (bad) out.push(el("p", { class: "error", id: "records-import-trouble", role: "alert" }, bad));
      if (p && p.rows.length && p.header.some(Boolean)) {
        const first = p.rows.slice(0, 5);
        out.push(el("h3", { class: "ri-h" }, "First rows of the file"),
          el("div", { class: "ri-table" }, el("table", { class: "records-subtable", id: "records-import-preview" },
            el("thead", {}, el("tr", {}, p.header.map((h) => el("th", {}, h)))),
            el("tbody", {}, first.map((r) => el("tr", {}, r.cells.map((c) => el("td", { class: c ? null : "muted" }, c || "(empty)"))))))));
        if (p.rows.length > first.length) out.push(el("p", { class: "muted small" }, "and " + plural(p.rows.length - first.length, "more row") + "."));
      }
      body.replaceChildren(...out.filter(Boolean));
      next.textContent = "Next: match columns";
      next.disabled = !reachable(2);
      note.textContent = "Nothing is written until the last step.";
    }

    // ---- step 2: the columns ----
    const HOW = { name: "Matched by name", you: "Chosen by you", out: "Left out", none: "No key in the shapes", geo: "Makes the geometry" };
    const GEO_PART = { lat: "latitude", lon: "longitude", x: "X", y: "Y", wkt: "WKT" };
    function drawColumns() {
      const p = s.parsed;
      const hasId = s.chosen.includes("id");
      const by = el("select", { id: "records-import-by", "aria-label": "Rows find their record by",
        onchange: () => { s.by = by.value; s.report = null; } },
        el("option", { value: "id", disabled: hasId ? null : "" }, "the id column (a record's IRI)"),
        el("option", { value: "new" }, "nothing: every row is a new record"));
      by.value = hasId ? s.by : "new";
      const rows = p.header.map((h, i) => {
        const part = geoUsed().includes(i) ? ["lat", "lon", "x", "y", "wkt"].find((k) => s.geo[k] === i && geoUsed().includes(s.geo[k])) : null;
        if (part) {
          const values = [...new Set(p.rows.map((r) => r.cells[i].trim()).filter(Boolean))];
          return el("tr", { class: "ri-geo-col" },
            el("td", { class: "ri-col" }, h),
            el("td", { class: "muted ri-vals" }, values.length ? values.slice(0, 3).join(", ") + (values.length > 3 ? ", …" : "") : "(empty)"),
            el("td", {}, el("span", { class: "ri-chip", id: "records-import-col-" + i }, "Geometry: " + GEO_PART[part])),
            el("td", { class: "small ri-how ri-how-geo" }, HOW.geo));
        }
        const select = el("select", { id: "records-import-col-" + i, "aria-label": "Key for the column " + h,
          onchange: () => {
            s.chosen[i] = select.value;
            s.how[i] = select.value ? "you" : "out";
            s.linkBy[i] = linkBy(p.rows.map((r) => r.cells[i].trim()).filter(Boolean), prop(select.value));
            if (select.value === "id") s.by = "id";
            s.report = null;
            drawColumns();
          } },
          el("option", { value: "" }, "(leave out)"),
          el("option", { value: "id" }, "the record's id (IRI)"),
          keys.map((k) => el("option", { value: k.key }, k.title && k.title !== k.key ? `${k.title} (${k.key})` : k.key)));
        select.value = s.chosen[i] || "";
        const values = p.rows.map((r) => r.cells[i].trim()).filter(Boolean);
        const shown = [...new Set(values)].slice(0, 3);
        const k = prop(s.chosen[i]);
        return el("tr", {},
          el("td", { class: "ri-col" }, h),
          el("td", { class: "muted ri-vals" }, shown.length ? shown.join(", ") + (new Set(values).size > 3 ? ", …" : "") : "(empty)"),
          el("td", {}, el("div", { class: "ri-goes" }, select, k ? el("span", { class: "ri-chip" }, kindText(k)) : s.chosen[i] === "id" ? el("span", { class: "ri-chip" }, "IRI") : null),
            k && k.kind === "reference" && (k.match || []).length ? linkPicker(i, h, k) : null),
          el("td", { class: "small ri-how ri-how-" + (s.chosen[i] ? s.how[i] : "out") }, s.chosen[i] ? HOW[s.how[i]] : s.how[i] === "none" ? HOW.none : HOW.out));
      });
      const missing = props.filter((k) => !s.chosen.includes(k.key) && (k.required || (k.kind === "geometry" && !geoUsed().length)));
      // The geometry's columns count before its coordinate system is given too: the Geometry
      // section asks for it, and Next waits (#1577).
      const used = columnsUsed();
      body.replaceChildren(
        el("div", { class: "ri-by" }, el("label", { for: "records-import-by" }, "Rows find their record by"), by,
          el("span", { class: "muted small" }, hasId ? "A row with an empty or unknown id becomes a new record." : "No column goes to the id, so every row is a new record.")),
        el("div", { class: "ri-table" }, el("table", { class: "records-subtable", id: "records-import-columns" },
          el("thead", {}, el("tr", {}, el("th", {}, "Column in the file"), el("th", {}, "Values in the file"), el("th", {}, "Goes to"), el("th", {}, el("span", { class: "visually-hidden" }, "Matched")))),
          el("tbody", {}, rows))),
        missing.length ? el("p", { class: "ri-warn", id: "records-import-missing" },
          "Not in the file: ", missing.flatMap((k, i) => [i ? ", " : "", el("b", {}, k.title || k.key), k.required ? " (required)" : ""]),
          `. New records are written without ${missing.length === 1 ? "it" : "them"}${missing.some((k) => k.required) ? " and break a shape" : ""}; existing records keep theirs.`) : "",
        geoWritable ? geometryPicker() : "");
      next.textContent = "Next: review";
      columnsNext();
      note.textContent = `${used} of ${plural(p.header.length, "column")} are imported. Review checks every row against the shapes.`;
    }

    const columnsUsed = () => s.chosen.filter(Boolean).length + geoUsed().length;
    /** Next is there once a column is used and the geometry, when there is one, is complete. */
    function columnsNext() { next.disabled = !columnsUsed() || !!(s.geo && s.geo.form && !geoSet()); }
    /** What the geometry still needs, as a warning, or nothing. */
    const geoMissing = () => (!s.geo.form || geoSet() ? [] : [el("p", { class: "ri-warn", id: "records-import-geo-missing" },
      s.geo.form === "xy" && !(s.geo.crs || "").trim() ? "Give the coordinate system of X and Y." : "Choose a column for each part of the geometry.")]);

    /** Where the records' geometry comes from (#1496): none, Lat + Lon, X + Y in a CRS, or WKT. */
    const CRSS = [["EPSG:4326", "WGS 84"], ["EPSG:31370", "Belgian Lambert 72"], ["EPSG:3812", "Belgian Lambert 2008"],
      ["EPSG:28992", "Amersfoort / RD New"], ["EPSG:2154", "RGF93 / Lambert-93"], ["EPSG:25831", "ETRS89 / UTM 31N"],
      ["EPSG:25832", "ETRS89 / UTM 32N"], ["EPSG:3035", "ETRS89 / LAEA Europe"], ["EPSG:3857", "Web Mercator"]];
    function geometryPicker() {
      const p = s.parsed, g = s.geo;
      const redo = () => { s.report = null; drawColumns(); };
      // A column given to the geometry leaves its key; one taken from it goes back to none.
      const setPart = (k, i) => {
        const before = geoUsed();
        g[k] = i;
        for (const j of before) if (!geoUsed().includes(j)) { s.chosen[j] = ""; s.how[j] = "out"; }
        for (const j of geoUsed()) { s.chosen[j] = ""; s.how[j] = "geo"; }
        redo();
      };
      const form = el("select", { id: "records-import-geo-form", "aria-label": "The records' geometry comes from",
        onchange: () => {
          const before = geoUsed();
          g.form = form.value;
          if (g.form) { const guess = geometryGuess(p.header); for (const k of ["lat", "lon", "x", "y", "wkt"]) if (g[k] < 0) g[k] = guess[k]; }
          for (const j of before) if (!geoUsed().includes(j)) { s.chosen[j] = ""; s.how[j] = "out"; }
          for (const j of geoUsed()) { s.chosen[j] = ""; s.how[j] = "geo"; }
          redo();
        } },
        el("option", { value: "" }, "no column (left as it is)"),
        el("option", { value: "latlon" }, "latitude and longitude (WGS 84)"),
        el("option", { value: "xy" }, "X and Y in a coordinate system"),
        el("option", { value: "wkt" }, "WKT"));
      form.value = g.form;
      const column = (k, label) => {
        const sel = el("select", { id: "records-import-geo-" + k, "aria-label": label + " column", onchange: () => setPart(k, Number(sel.value)) },
          el("option", { value: "-1" }, "(choose a column)"), p.header.map((h, i) => el("option", { value: String(i) }, h)));
        sel.value = String(g[k]);
        return el("label", { class: "ri-geo-part" }, el("span", { class: "small muted" }, label), sel);
      };
      const crs = el("input", { id: "records-import-geo-crs", list: "records-import-crs-list", value: g.crs || "", autocomplete: "off",
        placeholder: g.form === "wkt" ? "WGS 84 (or the cell's own <…>)" : "EPSG:31370", "aria-describedby": "records-import-geo-hint",
        // The field stays while it is typed in: only the warning and Next follow (#1764).
        oninput: () => { g.crs = crs.value; s.report = null; geoWarn.replaceChildren(...geoMissing()); columnsNext(); drawHead(); },
        onchange: redo });
      const parts = g.form === "latlon" ? [column("lat", "Latitude"), column("lon", "Longitude")]
        : g.form === "xy" ? [column("x", "X (easting)"), column("y", "Y (northing)"), el("label", { class: "ri-geo-part" }, el("span", { class: "small muted" }, "Coordinate system (EPSG code)"), crs)]
          : g.form === "wkt" ? [column("wkt", "WKT"), el("label", { class: "ri-geo-part" }, el("span", { class: "small muted" }, "Coordinate system (EPSG code, optional)"), crs)] : [];
      const hint = g.form === "latlon" ? "Degrees, such as 50.8453 and 4.3571; a decimal comma is fine."
        : g.form === "xy" ? "Numbers in the system's unit, such as 149000 and 170000 in Belgian Lambert 72."
          : g.form === "wkt" ? "Such as POINT(4.3571 50.8453) or LINESTRING(…): X or longitude first, also in EPSG:4326. A cell's own <…> keeps the order of a GeoSPARQL literal."
            : "Existing records keep their geometry; new ones get none.";
      const geoWarn = el("div", { role: "status" }, geoMissing());
      return el("fieldset", { class: "ri-geo", id: "records-import-geometry" },
        el("legend", {}, "Geometry"),
        el("div", { class: "ri-geo-row" }, el("label", { for: "records-import-geo-form" }, "Comes from"), form, ...parts),
        el("datalist", { id: "records-import-crs-list" }, CRSS.map(([v, l]) => el("option", { value: v }, l))),
        el("p", { class: "muted small", id: "records-import-geo-hint" }, hint, " Shown in WGS 84 and stored as the class keeps it."),
        geoWarn);
    }

    /** "matched by the Station's code / label / IRI" under a link column (#1495). */
    function linkPicker(i, h, k) {
      const pick = el("select", { id: "records-import-match-" + i, class: "ri-match", "aria-label": `Match the column ${h}'s ${k.target || "record"}s by`,
        onchange: () => { s.linkBy[i] = pick.value; s.report = null; } },
        el("option", { value: "" }, "IRI"), k.match.map((m) => el("option", { value: m }, m)));
      pick.value = s.linkBy[i] || "";
      return el("div", { class: "ri-matched small muted" }, `matched by the ${k.target || "record"}'s `, pick);
    }

    // ---- step 3: the review ----
    async function send(dry, rows) {
      const h = { "X-TripleTrail-Client": "ui", Accept: "application/json", "Content-Type": "application/json", ...ui.viewAs.headers() };
      const token = ui.store.get(ui.TOKEN_KEY);
      if (token) h.Authorization = "Bearer " + token;
      const chosen = s.chosen.map((c) => (c === "id" && s.by === "new" ? "" : c));
      const r = await fetch(url + (dry ? "?dry=true" : ""), {
        method: "POST", headers: h,
        body: JSON.stringify({ dataset: cls.rest, csv: csvOf(s.parsed, rows), columns: columnsBody(s.parsed.header, chosen, s.linkBy),
          ...(geoSet() ? { geometry: geometryBody(s.geo, s.parsed.header) } : {}),
          ...(Edit.graphParam(s.graph) ? { graph: s.graph } : {}),
          ...(s.decimal || s.found ? { decimal: s.decimal || s.found } : {}) }),
      });
      const text = await r.text();
      if (r.status === 401) ui.openToken("Importing records needs a token that may write.");
      let json = null;
      try { json = JSON.parse(text); } catch (e) { /* a plain error */ }
      if (!json || !json.rows) throw new Error((json && (json.detail || json.message)) || text || "HTTP " + r.status);
      return json;
    }

    /** Runs the dry run: every row, then (when some need a fix) the others alone, for their
     *  shape results; each row of the file gets its result. */
    async function check() {
      const p = s.parsed;
      s.found = "";
      const first = await send(true, p.rows);
      // The rows sent after this are read in the same way, whichever they are.
      s.found = first.decimal || "";
      s.commas = new Set((first.columns || []).flatMap((c, i) => (c.decimal === "comma" ? [i] : [])));
      s.warnings = first.warnings || [];
      s.refusals = first.errors || [];
      const result = p.rows.map((row, i) => ({ row, r: first.rows.find((x) => x.row === i + 1) || { action: "create" } }));
      const good = result.filter((x) => x.r.action !== "reject");
      if (good.length < result.length && good.length) {
        const again = await send(true, good.map((x) => x.row));
        s.refusals = again.errors || [];
        good.forEach((x, i) => { x.r = again.rows.find((y) => y.row === i + 1) || x.r; });
      }
      // The links the file sets, and those it replaces, by their labels (one query, as a form
      // in a POST).
      const links = [];
      for (const x of result) for (const v of [x.r.before, x.r.kept].flatMap((m) => Object.values(m || {}).flat())) if (v && v.iri) links.push(v.iri);
      p.header.forEach((_, i) => {
        const k = prop(s.chosen[i]);
        if (!k || k.kind !== "reference") return;
        for (const row of p.rows) for (const v of row.cells[i].split("|")) {
          const iri = v.trim();
          if (/^[a-z][a-z0-9+.-]*:[^\s<>"{}|^`\\]+$/i.test(iri) && !(iri in s.labels)) links.push(iri);
        }
      });
      const known = [...new Set(links)];
      if (known.length) {
        try {
          const q = "SELECT ?s ?l WHERE { VALUES ?s { " + known.map((i) => "<" + i + ">").join(" ") + " } ?s <http://www.w3.org/2000/01/rdf-schema#label>|<http://www.w3.org/2004/02/skos/core#prefLabel> ?l }";
          const r = await ui.api("POST", "/" + enc(ctx.ds) + "/query", { form: { query: q } });
          for (const b of (r.results && r.results.bindings) || []) s.labels[b.s.value] = b.l.value;
        } catch (e) { /* the links keep their IRIs' last parts */ }
      }
      return result;
    }
    const idOf = (row) => { const i = s.chosen.indexOf("id"); return i >= 0 && s.by === "id" ? row.cells[i].trim() : ""; };

    /** What a row does: `bad` (also what the dataset refuses for its shapes, #1662), `new`, `chg`, or `same` for a record that stays as it is. */
    const kind = (x) => (x.r.action === "reject" || x.r.refused ? "bad" : x.r.action !== "update" ? "new"
      : x.r.geometry || !x.r.before || changed(x.r, x.row, s.chosen, prop, s.commas).length ? "chg" : "same");
    const notChecked = (r) => Edit.notChecked(r.violations);
    const breaks = (x) => (x.r.violations || []).length > 0 && !notChecked(x.r) && !x.r.refused;
    const FILTERS = [["all", "All", () => true], ["new", "New", (x) => kind(x) === "new"], ["chg", "Changed", (x) => kind(x) === "chg"],
      ["same", "No change", (x) => kind(x) === "same"],
      ["bad", "Needs a fix", (x) => kind(x) === "bad"], ["warn", "Breaks a shape", breaks]];

    async function drawReview() {
      next.disabled = true;
      if (s.graph === null) {
        s.where = await asked;
        if (s.graph === null) s.graph = s.where.proposed || "";
        if (s.step !== 3) return;
      }
      const goesTo = () => el("p", { class: "small", id: "records-import-goes-to" }, el("label", { for: "records-import-graph" }, "New records are stored in "),
        Edit.graphPicker(el, s.where, s.graph, "records-import-graph", (g) => { s.graph = g; s.report = null; drawReview(); }));
      if (s.where.graphs.length && !s.graph) {
        body.replaceChildren(goesTo());
        note.textContent = "Choose the graph that new records go to.";
        next.textContent = "Import";
        return;
      }
      if (!s.report) {
        body.replaceChildren(el("p", { class: "muted", id: "records-import-checking" }, "Checking every row against the shapes…"));
        note.textContent = "";
        next.textContent = "Import";
        try { s.report = await check(); } catch (e) {
          body.replaceChildren(el("p", { class: "error", role: "alert", id: "records-import-trouble" }, "This file cannot be imported: " + e.message));
          return;
        }
        if (s.step !== 3) return;
      }
      const all = s.report;
      const bad = all.filter((x) => kind(x) === "bad");
      const cols = s.parsed.header.map((h, i) => ({ i, key: s.chosen[i] })).filter((c) => c.key && c.key !== "id");
      const geo = geoSet();
      const shown = all.filter(FILTERS.find((f) => f[0] === s.filter)[2]);
      const unchecked = all.map((x) => notChecked(x.r)).find(Boolean);
      const chips = el("div", { class: "ri-chips", role: "group", "aria-label": "Show rows" },
        FILTERS.filter(([id, , keep]) => id !== "same" || s.filter === id || all.some(keep)).map(([id, label, keep]) => el("button", { type: "button", class: "ri-filter", "aria-pressed": String(s.filter === id),
          onclick: () => { s.filter = id; drawReview(); } }, label + " ", el("b", {}, String(all.filter(keep).length)))),
        el("span", { class: "muted small ri-checked" }, unchecked ? "Nothing written yet" : "Checked against the shapes · nothing written yet"));
      const PILL = { new: "New", chg: "Change", same: "No change", bad: "Needs a fix" };
      const rows = shown.flatMap((x) => {
        const k = kind(x);
        // A new record's IRI is minted when it is written: the review names only an id the row gives.
        const id = k === "chg" || k === "same" ? x.r.id || idOf(x.row) : idOf(x.row);
        const old = x.r.before || {};
        const changing = k === "chg" ? changed(x.r, x.row, s.chosen, prop, s.commas) : [];
        const wrong = new Map((x.r.errors || []).map((e) => [e.key, e]));
        const skipped = k === "bad" && s.skip;
        const tr = el("tr", { class: "ri-row ri-k-" + k + (skipped ? " ri-skipped" : ""), "data-line": String(x.row.line) },
          el("td", { class: "muted" }, String(x.row.line)),
          el("td", {}, el("span", { class: "ri-pill ri-pill-" + k }, skipped ? "Skipped" : PILL[k])),
          el("td", { class: "ri-id", title: id || null }, id ? local(id) : k === "new" ? "new" : ""),
          cols.map((c) => {
            const p = prop(c.key), cell = s.commas.has(c.i) ? pointed(x.row.cells[c.i]) : x.row.cells[c.i];
            if (wrong.has(c.key)) return el("td", {}, el("span", { class: "ri-bad" }, cell));
            if (changing.includes(c.key) && cell.trim()) {
              return el("td", { class: "ri-changed" }, el("s", { class: "muted" }, readable(asCell(old[c.key]), p, s.labels) || "(none)"), " → ", el("b", {}, readable(cell, p, s.labels)));
            }
            // An empty cell leaves what the record has.
            return el("td", {}, readable(cell.trim() ? cell : asCell((x.r.kept || {})[c.key]), p, s.labels));
          }),
          geo ? geoCell(x, wrong.get("geometry")) : null);
        const notes = [];
        if (k === "bad") {
          const reasons = (x.r.errors || []).map((e) => (e.focusNode && !e.key ? Edit.said(e, id) : plain(e, prop(e.key))));
          notes.push(el("tr", { class: "ri-why" + (skipped ? " ri-skipped" : "") }, el("td", {}), el("td", { colspan: String(cols.length + 2 + (geo ? 1 : 0)), class: "ri-why-bad" },
            reasons.length ? reasons.join(" ") : plain({ message: x.r.message }, null))));
        }
        if (breaks(x)) {
          const v = x.r.violations.map((f) => { const name = f.key ? f.name || (prop(f.key) && prop(f.key).title) || f.key : ""; const m = f.message || ""; return (m.startsWith(name) ? m : name + ": " + m).replace(/([^.!?])$/, "$1."); }).join(" ");
          notes.push(el("tr", { class: "ri-why" }, el("td", {}), el("td", { colspan: String(cols.length + 2 + (geo ? 1 : 0)), class: "ri-why-warn" },
            "Breaks a shape: " + v + " Imported anyway, and listed under Validation.")));
        }
        return [tr, ...notes];
      });
      const table = el("div", { class: "ri-table ri-review" }, el("table", { class: "records-subtable", id: "records-import-rows" },
        el("thead", {}, el("tr", {}, el("th", {}, "Line"), el("th", {}, "Does"), el("th", {}, "Record"), cols.map((c) => { const p = prop(c.key); return el("th", {}, (p && p.title) || c.key); }),
          geo ? el("th", {}, "Geometry") : null)),
        el("tbody", {}, rows.length ? rows : el("tr", {}, el("td", { colspan: String(cols.length + 3 + (geo ? 1 : 0)), class: "muted" }, "No row here.")))));
      const out = [chips, table];
      if (s.where.graphs.length && all.some((x) => x.r.action === "create" || kind(x) === "bad")) out.unshift(goesTo());
      if (unchecked) out.unshift(el("p", { class: "warn", role: "status", id: "records-import-unchecked" }, unchecked));
      if ((s.warnings || []).length) out.unshift(el("div", { id: "records-import-warnings", role: "status" }, s.warnings.map((w) => el("p", { class: "warn" }, w))));
      // What the shapes refuse at no row (#1662).
      if ((s.refusals || []).length) out.unshift(el("p", { class: "error", role: "alert", id: "records-import-refused" }, Edit.REFUSED + " " + s.refusals.map((e) => Edit.said(e)).join("; ")));
      if (bad.length) {
        const box = el("input", { type: "checkbox", id: "records-import-skip", checked: s.skip ? "" : null,
          onchange: () => { s.skip = box.checked; drawReview(); } });
        out.push(el("label", { class: "ri-skip", for: "records-import-skip" }, box,
          el("span", {}, el("b", {}, `Skip the ${bad.length === 1 ? "row" : "rows"} that need${bad.length === 1 ? "s" : ""} a fix (${lines(bad.map((x) => x.row))})`), el("br"),
            el("span", { class: "muted small" }, "Or fix ", bad.length === 1 ? "it" : "them", " in " + s.file.name + " and ",
              el("a", { href: "#", onclick: (e) => { e.preventDefault(); go(1); } }, "choose the file again"), ": the columns you matched are kept."))));
      }
      body.replaceChildren(...out);
      const same = all.filter((x) => kind(x) === "same").length;
      const written = all.length - bad.length - same;
      const blocked = bad.length && (!s.skip || !(written + same));
      next.textContent = blocked ? (written + same ? `Fix line ${bad[0].row.line} first` : "No row can be written")
        : written ? "Import " + plural(written, "record") : "Nothing to import";
      next.disabled = !!blocked || !written;
      note.textContent = blocked
        ? (written + same ? "All rows are written at once, so a row that needs a fix holds back the others." : "")
        : [written > 1 ? `One transaction: all ${written} or none.` : written ? "One transaction." : "",
          same ? plural(same, "record") + (same === 1 ? " stays as it is." : " stay as they are.") : ""].filter(Boolean).join(" ");
    }

    /** A row's geometry in the review (#1496): its point as latitude, longitude, the cells that
     *  cannot be read outlined, or "(kept)" when the row gives none. */
    function geoCell(x, wrong) {
      if (wrong) return el("td", {}, el("span", { class: "ri-bad" }, wrong.value || ""));
      if (x.r.geometry) return el("td", { class: "ri-geo-cell", title: x.r.geometry }, placeText(x.r.geometry));
      const kept = (x.r.kept || {}).geometry;
      if (typeof kept === "string") return el("td", { title: kept }, placeText(kept));
      return el("td", { class: "muted" }, kind(x) === "new" ? "(none)" : "(kept)");
    }

    async function importNow() {
      // A record that stays as it is is not sent (#2420).
      const keep = s.report.filter((x) => ["new", "chg"].includes(kind(x)));
      const same = s.report.filter((x) => kind(x) === "same").length;
      const skipped = s.report.filter((x) => kind(x) === "bad");
      next.disabled = true;
      note.textContent = "Importing…";
      let r;
      try { r = await send(false, keep.map((x) => x.row)); } catch (e) { note.textContent = "Nothing was written: " + e.message; next.disabled = false; return; }
      if (!r.written) { note.textContent = "Nothing was written: " + (r.detail || "a row cannot be written"); s.report = null; drawReview(); return; }
      const ids = r.rows.map((x, i) => x.id || idOf(keep[i].row)).filter(Boolean);
      s.done = { created: r.created || 0, updated: keep.filter((x) => kind(x) === "chg").length, same, flagged: r.rows.filter((x) => (x.violations || []).length && !notChecked(x)).length, unchecked: r.rows.map(notChecked).find(Boolean), skipped, ids };
      if (ctx.imported) ctx.imported(null);
      go(4);
    }
    next.onclick = () => (s.step === 3 ? importNow() : go(s.step + 1));

    // ---- done ----
    function drawDone() {
      const x = s.done;
      const n = x.created + x.updated;
      const parts = [`${x.created} new and ${x.updated} changed, in one transaction.`];
      if (x.created && s.where.graphs.length) parts.push(`${x.created === 1 ? "The new one is" : "The new ones are"} in ${Edit.graphName(s.graph)}.`);
      if (x.same) parts.push(plural(x.same, "record") + (x.same === 1 ? " stayed as it was." : " stayed as they were."));
      if (x.skipped.length) parts.push(`${x.skipped.length === 1 ? "Line" : "Lines"} ${x.skipped.map((y) => y.row.line).join(", ")} ${x.skipped.length === 1 ? "was" : "were"} skipped.`);
      const out = [el("span", { class: "ri-tick", "aria-hidden": "true" }, "✓"),
        el("h3", { id: "records-import-done" }, plural(n, "record") + " imported"),
        el("p", { class: "muted" }, parts.join(" ")),
        x.unchecked ? el("p", { class: "warn" }, x.unchecked) : null,
        x.flagged ? el("p", { class: "muted" }, plural(x.flagged, "record") + ` ${x.flagged === 1 ? "breaks" : "break"} a shape: listed under Validation too.`) : null,
        el("div", { class: "row ri-done-actions" },
          x.ids.length && ctx.show ? el("button", { type: "button", class: "btn primary", id: "records-import-show", onclick: () => { d.close(); ctx.show(x.ids); } }, "Show them in the grid") : null,
          x.skipped.length ? el("button", { type: "button", class: "btn", id: "records-import-skipped",
            onclick: () => download(csvOf(s.parsed, x.skipped.map((y) => y.row)), s.file.name.replace(/\.csv$/i, "") + "-skipped.csv") },
          x.skipped.length === 1 ? "Download the skipped row" : "Download the skipped rows") : null)];
      body.replaceChildren(el("div", { class: "ri-done" }, ...out));
      note.textContent = "";
    }

    function download(text, name) {
      const a = el("a", { href: URL.createObjectURL(new Blob([text], { type: "text/csv" })), download: name });
      document.body.append(a); a.click(); a.remove();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    }

    function go(n) {
      if (n < 1 || n > 4) return;
      s.step = n;
      draw();
      const f = n === 1 ? body.querySelector(".ri-drop label") : n === 2 ? body.querySelector("select") : null;
      if (f) f.focus();
    }
    function draw() {
      drawHead();
      back.hidden = !(s.step === 2 || s.step === 3);
      next.hidden = s.step === 4;
      cancel.textContent = s.step === 4 ? "Close" : "Cancel";
      if (s.step === 1) drawFile();
      else if (s.step === 2) drawColumns();
      else if (s.step === 3) drawReview();
      else drawDone();
    }

    document.body.append(d);
    d.addEventListener("close", () => d.remove(), { once: true });
    draw();
    d.showModal();
    return d;
  }

  root.TripleTrailRecordImport = { open, ...pure };
})(typeof window !== "undefined" ? window : globalThis);
