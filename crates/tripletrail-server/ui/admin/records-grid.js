// Editing in the Records grid (#1153): cells are edited in place with the record form's
// editors, the changes wait in a bar (Save, Discard), Save shows them as a diff first and then
// writes them in one transaction through the REST API's batch (`POST /{ds}/api/batch`, #1152),
// each record under the ETag it had when the diff was made. A record the batch refuses is
// marked on its row with the server's words; nothing is written then. The last saved set of
// changes can be undone: its inverse, as one batch again.
//
// records.js calls TripleTrailRecordGrid.setup(ui, ctx) when the grid is in edit mode.
"use strict";

(function (root) {
  // ---------- pure helpers (tested in ui/test/records-grid.test.js) ----------

  /** The values a list cell edits at most: a grid shows 10 values of a key. A cell with that
   *  many, or that does not show all its values (#2419), is edited in the record's form. */
  const MAX_LIST = 10;

  /** Whether the grid edits key `p` of class `cls`: a writable key of a writable class, not a
   *  geometry, an embedded object, text with a language or a key whose values are all inferred
   *  (#1774: a record with one of its own is edited in its form). */
  function editable(cls, p) {
    const datatype = p.datatype ? p.datatype.replace(/^.*[#/]/, "") : null;
    return !!(cls && cls.writable && cls.rest && p.writable) && !p.inferred && p.kind !== "geometry" && p.kind !== "object" && datatype !== "langString";
  }

  /** A value of the grid or of a record as the grid edits it: a reference `{id, label}`, a
   *  list as an array, other values as they are; `null` for none. */
  function normal(v) {
    if (v == null || v === "") return null;
    if (Array.isArray(v)) {
      const list = v.map(normal).filter((x) => x != null);
      return list;
    }
    if (typeof v === "object") return { id: v.id || v.iri || null, label: v.label || null };
    return v;
  }

  /** A value as text: a reference by its label, a list joined. */
  function text(v) {
    if (v == null) return "";
    if (Array.isArray(v)) return v.map(text).join(", ");
    if (typeof v === "object") return v.label || v.id || "";
    if (v === true) return "yes";
    if (v === false) return "no";
    return String(v);
  }

  /** Two values alike, as the grid compares them (a reference by its IRI). */
  function same(a, b) {
    const key = (v) => (v == null ? "" : Array.isArray(v) ? JSON.stringify(v.map(key)) : typeof v === "object" ? "<" + v.id + ">" : String(v));
    const x = normal(a), y = normal(b);
    const empty = (v) => v == null || (Array.isArray(v) && !v.length);
    if (empty(x) || empty(y)) return empty(x) && empty(y);
    // One value and a list of that one value are alike: a grid may give either.
    const list = (v) => (Array.isArray(v) ? v : [v]);
    return key(list(x)) === key(list(y));
  }

  /** Whether the grid read only some of the values `now` that a record has. */
  function some(read, now) {
    const list = (v) => { const x = normal(v); return x == null ? [] : Array.isArray(x) ? x : [x]; };
    const has = list(now);
    return list(read).length < has.length && list(read).every((x) => has.some((y) => same(x, y)));
  }

  /** Whether a number's text has more digits than a number of the browser keeps (#2270). */
  const long = (t) => /\d(?:\.?\d){15}/.test(t) && !/e/i.test(t);

  /** A value as the body of a write gives it: one value or `null` for a single key, a list
   *  otherwise; a reference by its IRI, a number of a number key as a number. */
  function body(p, v) {
    const one = (x) => {
      if (x && typeof x === "object") return x.id;
      if (p.kind === "number" && typeof x === "string" && x.trim() !== "") {
        // A decimal comma too (#2226), as the boxes for one number read it.
        const t = x.trim().replace(/^([-+]?\d+),(\d+)$/, "$1.$2");
        const n = Number(t);
        return isNaN(n) ? x : long(t) ? t : n;
      }
      return x;
    };
    const list = (Array.isArray(v) ? v : v == null ? [] : [v]).map(one).filter((x) => x !== "" && x != null);
    return p.single ? (list.length ? list[0] : null) : list;
  }

  /** Whether key `p` holds references: values written by their IRIs. */
  const isReference = (p) => p.kind === "reference" || p.kind === "iri";

  /** A list's values as the lines of its editor: a reference by its IRI (a write takes no
   *  label), other values as text. */
  function listText(p, values) {
    return values.map((v) => (isReference(p) && v && typeof v === "object" ? v.id || "" : text(v))).join("\n");
  }

  /** The values the lines of a list's editor give: a reference as `{id, label}`, with the
   *  label it had among the values `before` when it was there. */
  function listValues(p, lines, before) {
    const list = lines.split("\n").map((s) => s.trim()).filter(Boolean);
    if (!isReference(p)) return list;
    return list.map((id) => (before || []).find((v) => v && typeof v === "object" && v.id === id) || { id, label: null });
  }

  /** The batch's operations: a `PATCH` per record of `changes` (IRI → {key: value}), under
   *  the record's ETag of `etags` (IRI → tag) when known. */
  function operations(cls, changes, etags) {
    const out = [];
    for (const [iri, keys] of changes) {
      const record = {};
      for (const [k, v] of Object.entries(keys)) {
        const p = cls.properties.find((x) => x.key === k);
        if (p) record[k] = body(p, v);
      }
      const op = { method: "PATCH", dataset: cls.rest, id: iri, record };
      if (etags && etags.get(iri)) op.ifMatch = etags.get(iri);
      out.push(op);
    }
    return out;
  }

  /** The batch that undoes a saved one: per record the keys it changed, back to their values
   *  `before` (IRI → record as read before the save), under the ETags the save answered. */
  function inverse(cls, saved, before, answer) {
    const tags = new Map();
    for (const r of (answer && answer.results) || []) if (r.id && r.etag) tags.set(r.id, r.etag);
    const back = new Map();
    for (const op of saved) {
      const was = before.get(op.id) || {};
      const keys = {};
      for (const k of Object.keys(op.record)) keys[k] = normal(was[k]);
      back.set(op.id, keys);
    }
    return operations(cls, back, tags);
  }

  /** The problems of a refused batch by record IRI: its message and the keys it names. What the
   *  shapes refuse at none of the records (#1662) is under "". */
  function refusals(ops, answer) {
    const out = new Map();
    for (const r of (answer && answer.results) || []) {
      if (r.status === 424 || (r.status >= 200 && r.status < 300)) continue;
      const op = ops[r.index];
      if (!op) continue;
      out.set(op.id, { message: r.message || "Cannot be written", keys: ((r.errors || []).map((e) => e.key).filter(Boolean)), errors: r.errors || [] });
    }
    const others = (answer && answer.errors) || [];
    if (others.length) out.set("", { message: "", keys: [], errors: others });
    return out;
  }

  // ---------- the grid's edit mode ----------

  let ui = null;
  let el = null;
  /** The editor of a cell the grid does not edit: never opened (its `editable` says no). */
  const never = () => false;

  /** Fetches `path` with the page's token and view-as headers; answers status, ETag and body. */
  async function call(method, path, payload) {
    const h = { "X-TripleTrail-Client": "ui", Accept: "application/json", ...ui.viewAs.headers() };
    const token = ui.store.get(ui.TOKEN_KEY);
    if (token) h.Authorization = "Bearer " + token;
    if (payload !== undefined) h["Content-Type"] = "application/json";
    const r = await fetch(path, { method, headers: h, body: payload === undefined ? undefined : JSON.stringify(payload) });
    const raw = await r.text();
    let json = null;
    try { json = window.TripleTrailKit.parseJson(raw); } catch (e) { /* text */ }
    if (r.status === 401) ui.openToken("Writing records needs a token that may write.");
    const said = json && typeof json.detail === "string" ? json.detail : raw.trim();
    return { status: r.status, etag: r.headers.get("ETag"), json, text: said };
  }

  /** Runs `f` on each of `items`, at most `n` at a time. */
  async function inParallel(items, n, f) {
    let next = 0;
    const worker = async () => { while (next < items.length) { const i = next++; await f(items[i], i); } };
    await Promise.all(Array.from({ length: Math.min(n, items.length) }, worker));
  }

  /**
   * The grid's edit mode for `ctx.cls` of `ctx.ds`: `ctx.bar` (the pending-changes bar),
   * `ctx.table()` (the Tabulator), `ctx.reload()` (reads the page again). Answers the column
   * settings for each key and the hooks records.js calls.
   */
  function setup(shared, ctx) {
    ui = shared;
    el = ui.el;
    const enc = encodeURIComponent;
    const cls = ctx.cls;
    const Forms = window.TripleTrailForms;
    const Edit = window.TripleTrailRecordEdit;
    /** The changes not saved yet: IRI → {key: value}; and each record's values as read. */
    const pending = new Map();
    const read = new Map(); // IRI → {label, values}
    let refused = new Map(); // IRI → its problems, after a refused save
    let undo = ctx.undo || null; // { ops, count } of the last save
    let busy = false;
    let opened = null; // the cell editor that is open: { box, commit, stop, focus }

    const count = () => [...pending.values()].reduce((n, keys) => n + Object.keys(keys).length, 0);
    /** The value of a cell now: the pending one, else the one read. */
    const valueOf = (iri, key) => {
      const keys = pending.get(iri);
      if (keys && key in keys) return keys[key];
      const r = read.get(iri);
      return r ? normal(r.values[key]) : null;
    };

    function drawBar(note, kind) {
      const n = count();
      const records = pending.size;
      const parts = [];
      if (n) {
        parts.push(el("span", { class: "records-pending-count" }, n + (n === 1 ? " change" : " changes") + " in " + records + (records === 1 ? " record" : " records")),
          el("button", { type: "button", class: "btn small primary", id: "records-save-cells", disabled: busy, onclick: preview }, "Save…"),
          el("button", { type: "button", class: "btn small", id: "records-discard", disabled: busy, onclick: discard }, "Discard"));
      } else {
        parts.push(el("span", { class: "muted small" }, "Double-click a cell, or select it and press Enter, to edit it. Esc cancels."));
      }
      // Many records at once (#1154, records-bulk.js): their changes join the ones here.
      const Bulk = root.TripleTrailRecordBulk;
      if (Bulk && ctx.model) {
        const bulk = { ds: ctx.ds, cls, keys: ctx.keys.filter((p) => editable(cls, p)), model: ctx.model, pending: () => pending.size, stage };
        parts.push(el("button", { type: "button", class: "btn small", id: "records-set-all", disabled: busy,
          title: "Give one key a value on every record of the filter", onclick: () => Bulk.open(ui, "set", bulk) }, "Set value…"),
        el("button", { type: "button", class: "btn small", id: "records-replace", disabled: busy,
          title: "Change a text in one key, on the records of the filter", onclick: () => Bulk.open(ui, "replace", bulk) }, "Find and replace…"));
      }
      if (undo && !n) {
        parts.push(el("button", { type: "button", class: "btn small", id: "records-undo", disabled: busy, onclick: undoLast,
          title: "Put back the values the last save replaced" }, "Undo last save (" + undo.count + (undo.count === 1 ? " record" : " records") + ")"));
      }
      if (note) parts.push(el("span", { class: "records-pending-note" + (kind ? " " + kind : ""), role: kind === "error" ? "alert" : null }, note));
      if (refused.size) {
        parts.push(el("ul", { class: "records-refused" }, [...refused].map(([iri, r]) => el("li", {},
          iri ? [el("strong", {}, (read.get(iri) && read.get(iri).label) || iri), ": "] : null,
          r.errors.length ? r.errors.map((e) => { const m = window.TripleTrailRecordEdit.said(e, iri), name = e.key ? e.name || e.key : ""; return (m.startsWith(name) ? m : name + ": " + m).replace(/([^.!?])$/, "$1."); }).join(" ") : r.message))));
      }
      ctx.bar.replaceChildren(...parts);
      ctx.bar.hidden = false;
    }

    function redrawRows(iris) {
      const table = ctx.table();
      if (!table) return;
      for (const iri of iris) {
        const row = table.getRow(iri);
        if (row) row.reformat();
      }
    }

    function discard() {
      const iris = [...pending.keys(), ...refused.keys()];
      pending.clear();
      refused = new Map();
      redrawRows(iris);
      drawBar();
    }

    /** How many values of key `key` the record of `cell` has that the grid does not show. */
    const moreOf = (cell, key) => (cell.getRow().getData()._more || {})[key] || 0;

    /** The cell's content: its value, a changed one marked with a pencil and its old value. */
    function formatter(p) {
      return (cell) => {
        const iri = cell.getRow().getData().iri;
        const keys = pending.get(iri);
        const changed = !!keys && p.key in keys;
        const problem = refused.get(iri);
        const wrong = !!problem && problem.keys.includes(p.key);
        const element = cell.getElement();
        // A refused record's row says so too, with the server's words.
        const rowElement = cell.getRow().getElement();
        rowElement.classList.toggle("records-row-refused", !!problem);
        if (problem) rowElement.title = "Not saved: " + problem.message; else rowElement.removeAttribute("title");
        element.classList.toggle("records-cell-changed", changed);
        element.classList.toggle("records-cell-refused", wrong);
        const hidden = moreOf(cell, p.key);
        const value = text(valueOf(iri, p.key)) + (hidden && !changed ? " +" + hidden + " more" : "");
        if (!changed && !wrong) { element.removeAttribute("title"); return document.createTextNode(value); }
        const was = text(normal((read.get(iri) || { values: {} }).values[p.key]));
        element.title = wrong ? problem.errors.filter((e) => e.key === p.key).map((e) => e.message).join("; ") : "Changed, was: " + (was || "(empty)");
        return el("span", {}, el("span", { class: "records-cell-mark", "aria-hidden": "true" }, wrong ? "⚠ " : "✎ "),
          el("span", { class: "visually-hidden" }, wrong ? "Refused: " : "Changed: "), value);
      };
    }

    /** The editor of a cell: the record form's control for the key, committed with Enter or on
     *  leaving, cancelled with Esc. */
    function editor(p) {
      const field = Edit.formField(p);
      return (cell, onRendered, success, cancel) => {
        const iri = cell.getRow().getData().iri;
        let now = valueOf(iri, p.key);
        let done = false;
        const commit = () => {
          if (done) return;
          // The form's boxes take their value on "change", which comes after Enter: asked now.
          const box = control.matches && control.matches("input, select") ? control : control.querySelector("input");
          if (box) box.dispatchEvent(new Event("change"));
          done = true;
          success(now);
          back();
        };
        const stop = () => { if (!done) { done = true; cancel(); back(); } };
        // After Enter or Esc the table has the keys again (the arrows move on from the cell).
        const table = cell.getTable().element;
        const back = () => setTimeout(() => {
          const now = document.activeElement;
          if (!now || now === document.body) { const h = table.querySelector(".tabulator-tableholder"); if (h) h.focus({ preventScroll: true }); }
        }, 0);
        const id = "records-cell-" + p.key;
        let control;
        let swapping = false; // while "Another value…" puts another control in the list's place
        const free = () => (p.kind === "reference" || p.kind === "iri" ? reference(p, now, (v) => { now = v; })
          : Forms.editor(Edit.unlisted(field), { el, id, value: now == null ? (p.kind === "boolean" ? null : "") : now, name: p.title || p.key, editable: true,
            set: (v) => { now = v === "" ? null : v; },
            // Text that is no number changes nothing, and says so.
            misread: (message) => { if (!done) ui.toast(message + " The cell is left as it was.", "bad"); } }));
        if (!p.single) {
          // A list: one value per line (Shift+Enter for a new line).
          control = el("textarea", { id, rows: 3, "aria-label": p.title || p.key, class: "records-cell-list" });
          // References are listed by their IRIs: a label is not something a write can take.
          const before = now == null ? [] : Array.isArray(now) ? now : [now];
          control.value = listText(p, before);
          const area = control;
          const taken = () => { now = listValues(p, area.value, before); };
          area.addEventListener("input", taken);
          if (field.in) {
            // The values the shapes allow (#2019): picking one adds its line.
            const add = el("select", { "aria-label": "Add a value of " + (p.title || p.key), onchange: () => {
              if (!add.value) return;
              area.value = (area.value.trim() ? area.value.replace(/\n*$/, "\n") : "") + add.value;
              add.value = "";
              taken();
            } }, el("option", { value: "" }, "Add a value…"), field.in.map((o) => el("option", { value: o.value }, o.label)));
            control = el("span", { class: "records-cell-choices" }, area, add);
          }
        } else if (field.in && p.kind !== "boolean") {
          control = Edit.listed(Forms, field, { el, id, value: now, nameOf: Edit.shortName, set: (v) => { now = v === "" ? null : v; },
            other: () => {
              swapping = true;
              setTimeout(() => { swapping = false; }, 0);
              return (control = free());
            } });
        } else {
          control = free();
        }
        const box = el("span", { class: "records-cell-editor" }, control);
        box.addEventListener("keydown", (e) => {
          if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); stop(); }
          else if (e.key === "Enter" && !(e.shiftKey && e.target.tagName === "TEXTAREA")) { e.preventDefault(); e.stopPropagation(); commit(); }
          else e.stopPropagation(); // the table's own keys (arrows) wait while a cell is edited
        });
        box.addEventListener("focusout", (e) => { if (!swapping && !box.contains(e.relatedTarget)) setTimeout(commit, 0); });
        // Focused once the table is done with the key or click that opened the editor: it
        // focuses itself after Enter.
        const focus = () => {
          const first = box.querySelector("input, select, textarea");
          if (!first || done || box.contains(document.activeElement)) return;
          first.focus();
          if (first.select && first.type !== "checkbox") first.select();
        };
        onRendered(() => setTimeout(focus, 0));
        opened = { box, commit, stop, focus };
        return box;
      };
    }

    /** The open editor when `target` lies outside it. */
    const besides = (target) => (opened && opened.box.isConnected && !opened.box.contains(target) ? opened : null);

    /** The mouse goes down in the table: an open editor elsewhere is kept first. The table opens
     *  no cell while another is open: it drops that one's value, and stops there (#2506). */
    function pressed(e) {
      const other = besides(e.target);
      if (other) other.commit();
    }

    /** A key in the table while an editor is open that has not got the focus yet, as on a slow
     *  page: it is the editor's (#2506). */
    function typed(e) {
      const other = besides(e.target);
      if (!other) return;
      e.stopPropagation();
      if (e.key === "Enter" || e.key === "Escape") {
        e.preventDefault();
        if (e.key === "Enter") other.commit(); else other.stop();
      } else other.focus(); // the text goes where the focus is after this event
    }

    /** A reference: a box that finds records of the target class, or of any, by label, or takes an IRI. */
    function reference(p, value, set) {
      const listId = "records-cell-ref-list";
      const byName = !!p.target || (p.kind === "iri" && !p.datatype); // any class without a target (#2208)
      const options = el("datalist", { id: listId });
      const input = el("input", { type: "text", id: "records-cell-" + p.key, list: listId, "aria-label": p.title || p.key,
        value: value ? value.label || value.id || "" : "", placeholder: byName ? "Find by name, or an IRI" : "IRI" });
      const why = el("span", { class: "records-ref-why", role: "status" });
      let found = [];
      let asking = null;
      input.addEventListener("input", () => {
        const t = input.value.trim();
        const hit = found.find((r) => (r.label || r.iri) === t);
        if (hit) set({ id: hit.iri, label: hit.label });
        else if (!t) set(null);
        else if (/^[a-z][a-z0-9+.-]*:\S+$/i.test(t)) set({ id: t, label: null });
        clearTimeout(asking);
        if (!byName || t.length < 2 || hit) { why.textContent = ""; return; }
        asking = setTimeout(async () => {
          try {
            const out = await ui.api("GET", "/" + enc(ctx.ds) + "/search/labels", { params: { q: t, ...(p.target ? { class: p.target } : {}), limit: "10" } });
            if (input.value.trim() !== t) return;
            found = out.results || [];
            options.replaceChildren(...found.map((r) => el("option", { value: r.label || r.iri }, r.iri)));
            why.textContent = "";
            const exact = found.filter((r) => (r.label || r.iri).toLowerCase() === t.toLowerCase());
            if (exact.length === 1) set({ id: exact[0].iri, label: exact[0].label });
          } catch (e) {
            if (input.value.trim() !== t) return;
            found = [];
            options.replaceChildren();
            why.textContent = Edit.noSuggestions(e);
          }
        }, 250);
      });
      return el("span", { class: "records-edit-ref" }, input, options, why);
    }

    /** A cell's value changed in its editor: pending when it differs from the value read. */
    function edited(cell) {
      const iri = cell.getRow().getData().iri;
      const key = cell.getField();
      const r = read.get(iri);
      const value = normal(cell.getValue());
      const keys = pending.get(iri) || {};
      if (r && same(value, r.values[key])) delete keys[key];
      else keys[key] = value;
      if (Object.keys(keys).length) pending.set(iri, keys);
      else pending.delete(iri);
      if (refused.has(iri)) refused.get(iri).keys = refused.get(iri).keys.filter((k) => k !== key);
      cell.getRow().reformat();
      drawBar();
    }

    /** Changes from Set value or Find and replace: per row (`{iri, label, values}` from a
     *  search) key `key` gets `after(value now)`. Answers how many records it changed. */
    function stage(rows, key, after) {
      let n = 0;
      const table = ctx.table();
      for (const row of rows) {
        if (!read.has(row.iri)) read.set(row.iri, { label: row.label, values: { ...row.values } });
        const was = valueOf(row.iri, key);
        const value = normal(after(was));
        if (same(value, was)) continue;
        const keys = pending.get(row.iri) || {};
        if (same(value, read.get(row.iri).values[key])) delete keys[key];
        else keys[key] = value;
        if (Object.keys(keys).length) pending.set(row.iri, keys);
        else pending.delete(row.iri);
        n++;
        const shown = table && table.getRow(row.iri);
        if (shown) shown.update({ [key]: value }).then(() => shown.reformat());
      }
      drawBar();
      return n;
    }

    /** The diff of the pending changes against the records as they are now, then Save. */
    async function preview() {
      if (!pending.size || busy) return;
      busy = true;
      drawBar("Reading the records as they are now…");
      const iris = [...pending.keys()];
      const etags = new Map();
      const now = new Map();
      const failed = [];
      await inParallel(iris, 6, async (iri) => {
        const r = await call("GET", "/" + enc(ctx.ds) + "/api/v1/" + enc(cls.rest) + "/" + enc(iri) + "?f=json");
        if (r.status === 200) { etags.set(iri, r.etag); now.set(iri, r.json || {}); }
        else failed.push(iri);
      });
      busy = false;
      if (failed.length) {
        drawBar(failed.length + (failed.length === 1 ? " record" : " records") + " could not be read: " + failed.map((i) => (read.get(i) || {}).label || i).join(", "), "error");
        return;
      }
      drawBar();
      const label = (iri) => (read.get(iri) || {}).label || iri;
      const title = (k) => { const p = cls.properties.find((x) => x.key === k); return p ? p.title || p.key : k; };
      const rows = [];
      for (const [iri, keys] of pending) {
        for (const [k, v] of Object.entries(keys)) {
          const before = normal((now.get(iri) || {})[k]);
          const theirs = !same(before, (read.get(iri) || { values: {} }).values[k]);
          rows.push(el("tr", {}, el("td", {}, label(iri)), el("td", {}, title(k)),
            el("td", { class: "records-diff-before" }, el("del", {}, text(before) || "(empty)"),
              !theirs ? null : el("span", { class: "warn small" }, some((read.get(iri) || { values: {} }).values[k], (now.get(iri) || {})[k])
                ? " the grid did not show all of these; the save replaces them all"
                : " changed by someone since you read it")),
            el("td", { class: "records-diff-after" }, el("ins", {}, text(v) || "(empty)"))));
        }
      }
      const ops = operations(cls, pending, etags);
      const dialog = el("dialog", { class: "dlg records-diff", "aria-labelledby": "records-diff-title" });
      const close = () => { dialog.close(); dialog.remove(); };
      dialog.append(el("form", { method: "dialog", onsubmit: (e) => { e.preventDefault(); close(); save(ops, now); } },
        el("div", { class: "dlg-head" }, el("h2", { id: "records-diff-title" }, "Save " + ops.length + (ops.length === 1 ? " record" : " records"))),
        el("div", { class: "dlg-body" },
          el("table", { class: "records-diff-table" },
            el("thead", {}, el("tr", {}, el("th", {}, "Record"), el("th", {}, "Field"), el("th", {}, "Now"), el("th", {}, "After the save"))),
            el("tbody", {}, rows)),
          el("p", { class: "muted small" }, "All of these are written in one transaction, or none.")),
        el("div", { class: "dlg-foot" },
          el("button", { type: "button", class: "btn", onclick: close }, "Back"),
          el("button", { type: "submit", class: "btn primary", id: "records-diff-save" }, "Save"))));
      dialog.addEventListener("cancel", (e) => { e.preventDefault(); close(); });
      document.body.append(dialog);
      dialog.showModal();
      dialog.querySelector("#records-diff-save").focus();
    }

    /** Writes `ops` as one batch; on success the records read again and the undo kept. */
    async function save(ops, before) {
      busy = true;
      drawBar("Saving…");
      let r;
      try { r = await call("POST", "/" + enc(ctx.ds) + "/api/batch", { operations: ops }); }
      catch (e) { busy = false; drawBar("The save failed: " + (e.message || e), "error"); return; }
      busy = false;
      if (r.status === 200 && r.json && r.json.written) {
        const flagged = r.json.results.filter((x) => (x.violations || []).length);
        const unchecked = flagged.map((x) => window.TripleTrailRecordEdit.notChecked(x.violations)).find(Boolean);
        undo = { ops: inverse(cls, ops, before, r.json), count: ops.length };
        ctx.saved(undo);
        pending.clear();
        refused = new Map();
        drawBar("Saved " + ops.length + (ops.length === 1 ? " record" : " records") + "." +
          (unchecked ? " " + unchecked : flagged.length ? " " + flagged.length + (flagged.length === 1 ? " breaks" : " break") + " the shapes: open " + (flagged.length === 1 ? "it" : "them") + " to see where." : ""),
          flagged.length ? "warn" : "ok");
        ctx.reload();
        return;
      }
      if (r.json && r.json.results) {
        refused = refusals(ops, r.json);
        const n = refused.size - (refused.has("") ? 1 : 0);
        redrawRows([...refused.keys()].filter(Boolean));
        // For the shapes (#1662): the changes stay in the bar, to repair and save again.
        const why = r.json.refused ? " " + window.TripleTrailRecordEdit.REFUSED : "";
        drawBar("Nothing was saved" + (n ? ": " + n + (n === 1 ? " record was" : " records were") + " refused, as marked below." : ", for the reasons below.") + why, "error");
      } else {
        drawBar("Nothing was saved: " + (r.text || r.status), "error");
      }
    }

    /** Writes back the values the last save replaced. */
    async function undoLast() {
      if (!undo || busy) return;
      busy = true;
      drawBar("Undoing the last save…");
      const r = await call("POST", "/" + enc(ctx.ds) + "/api/batch", { operations: undo.ops });
      busy = false;
      if (r.status === 200 && r.json && r.json.written) {
        undo = null;
        ctx.saved(null);
        drawBar("The last save is undone.", "ok");
        ctx.reload();
      } else if (r.status === 412) {
        drawBar("Not undone: a record changed since the save.", "error");
      } else {
        drawBar("Not undone: " + ((r.json && r.json.detail) || r.text || r.status), "error");
      }
    }

    /** The rows of a page as read: kept for the diff, with the pending values shown. */
    function loaded(rows) {
      for (const row of rows) read.set(row.iri, { label: row._label, values: { ...row } });
      return rows.map((row) => {
        const keys = pending.get(row.iri);
        return keys ? { ...row, ...keys } : row;
      });
    }

    /** Settings for the column of key `p`. */
    function column(p) {
      const can = editable(cls, p);
      return {
        formatter: formatter(p),
        // A column the grid does not edit still has an editor that never opens: the table's
        // keys (Enter on a picked cell) ask every column for one (#1184).
        editor: can ? editor(p) : never,
        editable: can ? (cell) => !moreOf(cell, p.key) && (p.single || (Array.isArray(cell.getValue()) ? cell.getValue().length < MAX_LIST : true)) : () => false,
      };
    }

    /** Settings for the label's column: shown, not edited here. */
    const label = () => ({ editor: never, editable: () => false });

    /** Whether the grid edits `cell` now. */
    function canEdit(cell) {
      const d = cell.getColumn().getDefinition();
      return d.editor !== never && typeof d.editable === "function" && !!d.editable(cell);
    }

    /** Says in the bar why `cell` is not edited here, for Enter on it. */
    function explain(cell) {
      const key = cell.getField();
      const p = cls.properties.find((x) => x.key === key);
      drawBar(key === "_label" ? "The label is edited in the record's form: click it to open the record."
        : p && editable(cls, p) && moreOf(cell, key) ? "The record has more values than this cell shows: edit them in the record's form."
        : p && editable(cls, p) ? "This list has " + MAX_LIST + " values or more: edit it in the record's form."
        : "“" + ((p && (p.title || p.key)) || key) + "” is edited in the record's form, not in the grid.");
    }

    drawBar();
    return { column, label, canEdit, explain, loaded, edited, pressed, typed, hasChanges: () => pending.size > 0 };
  }

  const api = { setup, editable, normal, text, same, some, body, operations, inverse, refusals, listText, listValues, MAX_LIST };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.TripleTrailRecordGrid = api;
})(typeof window !== "undefined" ? window : globalThis);
