// Changes to many records at once in the Records grid (#1154): **Set value** gives one key a
// value on every record the grid's filter keeps (all of them, not only the page shown), and
// **Find and replace** changes a text in one key, as typed or as a regular expression. Both
// first count the records they change with a search on the server (`/search/results`, the
// `has` and `matches` conditions for find and replace) and show a few of them, before and
// after. Then their changes join the grid's pending ones (records-grid.js): saved in one batch
// after the diff, discarded, or undone after the save, like the cells edited by hand.
//
// records-grid.js opens these dialogs from the pending-changes bar.
"use strict";

(function (root) {
  // ---------- pure helpers (tested in ui/test/records-bulk.test.js) ----------

  /** The most records one save writes: the batch's limit (#1152). */
  const MAX_RECORDS = 1000;
  /** The records a preview shows. */
  const EXAMPLES = 5;

  /** Whether key `p` takes a value from Set value: a key with one value that the grid edits. */
  const settable = (p) => !!p.single;
  /** Whether key `p` takes Find and replace: a text key with one value. */
  const replaceable = (p) => !!p.single && (p.kind === "text" || p.kind === "date" || p.kind === "year");

  /**
   * The text to find as a search condition and as a JavaScript expression: `regex` reads
   * `find` as a regular expression (one that starts with `(?i)` ignores case, as SPARQL's
   * `REGEX` on the server reads it), otherwise it is found as typed, case and all. Throws on
   * an empty text or a bad expression.
   */
  function finder(key, find, regex) {
    if (find === "") throw new Error("Give the text to find.");
    if (!regex) {
      const quoted = find.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      return { where: { key, op: "has", value: find }, re: new RegExp(quoted, "g") };
    }
    const insensitive = find.startsWith("(?i)");
    let re;
    try {
      re = new RegExp(insensitive ? find.slice(4) : find, insensitive ? "gi" : "g");
    } catch (e) {
      throw new Error("Not a regular expression: " + e.message);
    }
    return { where: { key, op: "matches", value: find }, re };
  }

  /** `text` with every match of `re` replaced; a regular expression's `$1` takes its group. */
  function replaced(text, re, replacement, regex) {
    if (text == null) return text;
    re.lastIndex = 0;
    return String(text).replace(re, regex ? replacement : () => replacement);
  }

  /** Whether a number's text has more digits than a number of the browser keeps (#2270). */
  const long = (t) => /\d(?:\.?\d){15}/.test(t) && !/e/i.test(t);

  /** The value Set value writes for key `p` from what was typed: `null` for an empty box (the
   *  value goes), a number for a number key, `true`/`false` for a boolean, a reference by its
   *  IRI. Throws when the text is not such a value. */
  function valueOf(p, input) {
    const t = typeof input === "string" ? input.trim() : input;
    if (t === "" || t == null) return null;
    if (p.kind === "number") {
      const text = String(t).replace(/^([-+]?\d+),(\d+)$/, "$1.$2"); // a decimal comma (#2226)
      const n = Number(text);
      if (isNaN(n)) throw new Error(p.key + " takes a number, such as 22.5 or 22,5.");
      return long(text) ? text : n;
    }
    if (p.kind === "boolean") {
      if (t === true || /^(yes|true|1)$/i.test(t)) return true;
      if (t === false || /^(no|false|0)$/i.test(t)) return false;
      throw new Error(p.key + " takes yes or no.");
    }
    if (p.kind === "reference" || p.kind === "iri") {
      if (!/^[a-z][a-z0-9+.-]*:\S+$/i.test(t)) throw new Error(p.key + " takes an IRI, like https://example.org/a.");
      return { id: t, label: null };
    }
    return t;
  }

  /** The grid's search as the change's: its class, filters and label text, without its sort,
   *  showing `key`, and with `extra` conditions. */
  function search(model, key, extra) {
    const m = { class: model.class, where: [...(model.where || []), ...(extra || [])], show: [key] };
    if (model.q) m.q = model.q;
    if (model.area) m.area = model.area;
    return m;
  }

  /** Whether `n` more records fit in one save with the `pending` ones already changed. */
  const fits = (pending, n) => pending + n <= MAX_RECORDS;

  // ---------- the dialogs ----------

  /**
   * Opens Set value (`kind` "set") or Find and replace (`kind` "replace") for `ctx.cls` of
   * `ctx.ds`: `ctx.model()` is the grid's search, `ctx.keys` the keys it edits, `ctx.pending()`
   * the records changed already and not saved, and `ctx.stage(rows, key, after)` adds the
   * changes: per row (`{iri, label, values}`) the value `after(value now)`.
   */
  function open(ui, kind, ctx) {
    const el = ui.el;
    const enc = encodeURIComponent;
    const Grid = root.TripleTrailRecordGrid;
    const keys = ctx.keys.filter(kind === "set" ? settable : replaceable);
    const title = kind === "set" ? "Set a value on all filtered records" : "Find and replace";
    const dialog = el("dialog", { class: "dlg records-bulk", id: "records-bulk", "aria-labelledby": "records-bulk-title" });
    const close = () => { dialog.close(); dialog.remove(); };
    if (!keys.length) {
      ui.toast(kind === "set" ? "No key here takes one value that the grid edits." : "No text key here takes one value that the grid edits.", "bad");
      return;
    }
    const key = el("select", { id: "records-bulk-key", "aria-label": "Key" },
      keys.map((p) => el("option", { value: p.key }, p.title || p.key)));
    const keyOf = () => keys.find((p) => p.key === key.value);
    const value = el("input", { type: "text", id: "records-bulk-value", "aria-label": "Value", placeholder: "Empty removes the value" });
    const yesNo = el("select", { id: "records-bulk-boolean", "aria-label": "Value", hidden: true },
      el("option", { value: "" }, "(no value)"), el("option", { value: "yes" }, "yes"), el("option", { value: "no" }, "no"));
    const find = el("input", { type: "text", id: "records-bulk-find", "aria-label": "Find" });
    const replacement = el("input", { type: "text", id: "records-bulk-replace", "aria-label": "Replace with" });
    const regex = el("input", { type: "checkbox", id: "records-bulk-regex" });
    const result = el("div", { class: "records-bulk-result", id: "records-bulk-result", role: "status" });
    const check = el("button", { type: "button", class: "btn", id: "records-bulk-check" }, "Preview");
    const add = el("button", { type: "submit", class: "btn primary", id: "records-bulk-add", disabled: true }, "Add to the changes");
    let planned = null; // what Preview counted: { m, key, after, count }

    const syncValue = () => {
      const boolean = keyOf().kind === "boolean";
      value.hidden = boolean;
      yesNo.hidden = !boolean;
    };
    const stale = () => { planned = null; add.disabled = true; };
    key.addEventListener("change", () => { syncValue(); stale(); result.replaceChildren(); });
    for (const input of [value, yesNo, find, replacement, regex]) input.addEventListener("input", stale);
    syncValue();

    /** The change Preview plans: its search and the value after, per value now. */
    function plan() {
      const p = keyOf();
      const m = ctx.model();
      if (kind === "set") {
        const v = valueOf(p, p.kind === "boolean" ? yesNo.value : value.value);
        return { p, m: search(m, p.key), after: () => v, says: "set to " + (v == null ? "no value" : Grid.text(v)) };
      }
      const f = finder(p.key, find.value, regex.checked);
      return { p, m: search(m, p.key, [f.where]), after: (now) => replaced(now, f.re, replacement.value, regex.checked), says: "changed" };
    }

    const rowsOf = (out) => out.rows.map((r) => ({ iri: r.iri, label: r.label || r.iri, values: r.values || {} }));
    // A model with `ids` (#1494) goes as a form in a POST: too long for an address.
    const read = (m, limit, offset) => {
      const p = { m: JSON.stringify(m), limit: String(limit), offset: String(offset || 0) };
      return ui.api(m.ids ? "POST" : "GET", "/" + enc(ctx.ds) + "/search/results", m.ids ? { form: p } : { params: p });
    };

    async function preview() {
      stale();
      let p;
      try { p = plan(); } catch (e) { result.replaceChildren(el("p", { class: "error" }, e.message)); return; }
      check.disabled = true;
      result.replaceChildren(el("p", { class: "muted" }, "Counting…"));
      let out;
      try { out = await read(p.m, EXAMPLES); } catch (e) {
        check.disabled = false;
        result.replaceChildren(el("p", { class: "error" }, e.message));
        return;
      } finally { check.disabled = false; }
      const n = out.count;
      const examples = rowsOf(out);
      const parts = [el("p", { id: "records-bulk-count" }, el("strong", {}, ui.fmtNum(n)), (n === 1 ? " record" : " records") + " of the grid's filter would be " + p.says + ".")];
      if (examples.length) {
        parts.push(el("table", { class: "records-diff-table" },
          el("thead", {}, el("tr", {}, el("th", {}, "Record"), el("th", {}, "Now"), el("th", {}, "After"))),
          el("tbody", {}, examples.map((r) => el("tr", {}, el("td", {}, r.label),
            el("td", { class: "records-diff-before" }, el("del", {}, Grid.text(Grid.normal(r.values[p.p.key])) || "(empty)")),
            el("td", { class: "records-diff-after" }, el("ins", {}, Grid.text(Grid.normal(p.after(r.values[p.p.key]))) || "(empty)")))))));
        if (n > examples.length) parts.push(el("p", { class: "muted small" }, "The first " + examples.length + " of them, by label."));
      }
      const room = MAX_RECORDS - ctx.pending();
      if (n && !fits(ctx.pending(), n)) {
        parts.push(el("p", { class: "error", role: "alert" }, "One save writes at most " + ui.fmtNum(MAX_RECORDS) + " records" +
          (ctx.pending() ? ", and " + ui.fmtNum(ctx.pending()) + " have changes already" : "") + ": narrow the grid's filter to " + ui.fmtNum(Math.max(room, 0)) + " or fewer."));
      } else if (n) {
        planned = { ...p, count: n };
        add.disabled = false;
        parts.push(el("p", { class: "muted small" }, "They join the changes not saved yet: you see them in the grid and save them with Save…, or Discard them."));
      }
      result.replaceChildren(...parts);
    }

    async function apply() {
      if (!planned) return;
      add.disabled = true;
      check.disabled = true;
      result.append(el("p", { class: "muted" }, "Reading the records…"));
      const rows = [];
      try {
        // The filter's records, a batch's worth at most: one page of the search.
        const out = await read(planned.m, MAX_RECORDS, 0);
        rows.push(...rowsOf(out));
      } catch (e) {
        check.disabled = false;
        result.append(el("p", { class: "error" }, e.message));
        return;
      }
      const changed = ctx.stage(rows, planned.p.key, planned.after);
      close();
      ui.toast(changed + (changed === 1 ? " record changed" : " records changed") + " in the grid: Save… writes " + (changed === 1 ? "it" : "them") + ".", "ok");
    }

    const field = (label, ...inputs) => el("label", { class: "records-bulk-field" }, el("span", {}, label), ...inputs);
    dialog.append(el("form", { method: "dialog", onsubmit: (e) => { e.preventDefault(); apply(); } },
      el("div", { class: "dlg-head" }, el("h2", { id: "records-bulk-title" }, title)),
      el("div", { class: "dlg-body" },
        field("Key", key),
        kind === "set"
          ? field("Value", value, yesNo)
          : [field("Find", find), field("Replace with", replacement),
            el("label", { class: "records-bulk-check" }, regex, " Regular expression (", el("code", {}, "$1"), " takes a group; ", el("code", {}, "(?i)"), " at the start ignores case)")],
        el("p", { class: "muted small" }, kind === "set"
          ? "Every record the grid's filter keeps gets this value, also those on other pages."
          : "Among the records the grid's filter keeps. The text is found as typed, case and all."),
        result),
      el("div", { class: "dlg-foot" },
        el("button", { type: "button", class: "btn", onclick: close }, "Cancel"), check, add)));
    check.addEventListener("click", preview);
    dialog.addEventListener("cancel", (e) => { e.preventDefault(); close(); });
    document.body.append(dialog);
    dialog.showModal();
    key.focus();
  }

  const api = { open, finder, replaced, valueOf, search, fits, settable, replaceable, MAX_RECORDS };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  root.TripleTrailRecordBulk = api;
})(typeof window !== "undefined" ? window : globalThis);
