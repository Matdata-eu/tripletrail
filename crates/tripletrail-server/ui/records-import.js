// Records' CSV import (#1155): rows of a CSV file as records of the class shown, through the
// REST API's `POST /{ds}/api/import`. records.js opens it with TripleTrailRecordImport.open(ui,
// ctx) for a class whose `/search/classes` entry is `writable`.
//
// - A dialog takes the file, and maps each column to a writable key of the class, to `id` (a
//   row whose id is a record changes it; any other row is a new record), or to nothing. A
//   column named as a key (case aside) is mapped to it at first.
// - "Check" runs the import with `dry=true`: what would be created, changed or rejected, with
//   the reasons and the shapes' flags per row. Nothing is written.
// - "Import" writes every row in one transaction, after a check that rejects none; a row the
//   server then refuses leaves the others unwritten too.
"use strict";

(function (root) {
  // ---------- pure helpers (tested in ui/test/records-import.test.js) ----------

  /** The header of a CSV text: its first line's cells, `;` or `,` separated as the server
   *  reads it, quotes taken off. */
  function headerOf(text) {
    const t = String(text || "").replace(/^﻿/, "");
    const line = t.split(/\r?\n/, 1)[0] || "";
    const sep = (line.match(/;/g) || []).length > (line.match(/,/g) || []).length ? ";" : ",";
    const cells = [];
    let cell = "", quoted = false;
    for (let i = 0; i < line.length; i++) {
      const ch = line[i];
      if (quoted) {
        if (ch === '"' && line[i + 1] === '"') { cell += '"'; i++; }
        else if (ch === '"') quoted = false;
        else cell += ch;
      } else if (ch === '"') quoted = true;
      else if (ch === sep) { cells.push(cell.trim()); cell = ""; }
      else cell += ch;
    }
    cells.push(cell.trim());
    return cells;
  }

  /** The key a column goes to at first: `id`, or the writable key of its name (case aside);
   *  "" for none. */
  function guess(column, keys) {
    const c = column.toLowerCase();
    if (c === "id") return "id";
    const k = keys.find((k) => k.toLowerCase() === c);
    return k || "";
  }

  /** The import's `columns`: every column, mapped to its key or to null. */
  function columnsBody(columns, chosen) {
    const out = {};
    columns.forEach((c, i) => { out[c] = chosen[i] ? chosen[i] : null; });
    return out;
  }

  /** One line for the report's totals. */
  function summary(report) {
    const n = (k) => report[k] || 0;
    const parts = [`${n("created")} to create`, `${n("updated")} to change`, `${n("rejected")} rejected`];
    if (n("flagged")) parts.push(`${n("flagged")} shape flag${n("flagged") === 1 ? "" : "s"}`);
    return parts.join(", ");
  }

  const pure = { headerOf, guess, columnsBody, summary };
  if (typeof module !== "undefined" && module.exports) {
    module.exports = pure;
    return;
  }

  // ---------- the dialog ----------

  const enc = encodeURIComponent;

  async function open(ui, ctx) {
    const el = (...a) => ui.el(...a);
    const keys = (ctx.cls.properties || [])
      .filter((p) => p.writable && p.kind !== "geometry")
      .map((p) => p.key);
    const url = "/" + enc(ctx.ds) + "/api/import";
    let text = null, columns = [], chosen = [], checked = null;

    const file = el("input", { type: "file", id: "records-import-file", accept: ".csv,text/csv", "aria-label": "The CSV file" });
    const map = el("div", { class: "records-import-map", id: "records-import-map" });
    const status = el("p", { class: "muted small", id: "records-import-status", role: "status" });
    const result = el("div", { class: "records-import-report", id: "records-import-report" });
    const check = el("button", { type: "button", class: "btn", id: "records-import-check", disabled: "" }, "Check");
    const write = el("button", { type: "button", class: "btn primary", id: "records-import-write", disabled: "" }, "Import");
    const d = el("dialog", { class: "dlg records-import", "aria-label": "Import CSV" },
      el("div", { class: "dlg-body" },
        el("h3", {}, "Import CSV into " + (ctx.cls.title || ctx.cls.id)),
        el("p", { class: "muted small" },
          "Each row is a record. A row whose id is a record already changes it (its empty cells leave keys as they are); any other row is a new record. Several values of one key are separated by |."),
        file, map, status, result),
      el("div", { class: "dlg-foot" },
        el("button", { type: "button", class: "btn", onclick: () => d.close() }, "Close"), check, write));

    /** Whatever changes the file or the mapping asks for a new check. */
    const stale = () => {
      checked = null;
      write.disabled = true;
      result.replaceChildren();
    };

    function drawMap() {
      const rows = columns.map((c, i) => {
        const select = el("select", { id: "records-import-col-" + i, "aria-label": "Key for the column " + c,
          onchange: () => { chosen[i] = select.value; stale(); } },
          el("option", { value: "" }, "(leave out)"),
          el("option", { value: "id" }, "id (the record's IRI)"),
          keys.map((k) => el("option", { value: k }, k)));
        select.value = chosen[i];
        return el("tr", {}, el("td", {}, c), el("td", {}, select));
      });
      map.replaceChildren(...(columns.length
        ? [el("table", { class: "records-subtable" },
          el("thead", {}, el("tr", {}, el("th", {}, "Column"), el("th", {}, "Key"))), el("tbody", {}, rows))]
        : []));
    }

    file.onchange = async () => {
      const f = file.files && file.files[0];
      stale();
      if (!f) return;
      text = await f.text();
      columns = headerOf(text);
      chosen = columns.map((c) => guess(c, keys));
      drawMap();
      check.disabled = false;
      status.textContent = `${f.name}: ${columns.length} column${columns.length === 1 ? "" : "s"}. Check it to see what it would do.`;
    };

    async function send(dry) {
      const h = { "X-TripleTrail-Client": "ui", Accept: "application/json", "Content-Type": "application/json", ...ui.viewAs.headers() };
      const token = ui.store.get(ui.TOKEN_KEY);
      if (token) h.Authorization = "Bearer " + token;
      const r = await fetch(url + (dry ? "?dry=true" : ""), {
        method: "POST",
        headers: h,
        body: JSON.stringify({ dataset: ctx.cls.rest, csv: text, columns: columnsBody(columns, chosen) }),
      });
      const body = await r.text();
      if (r.status === 401) ui.openToken("Importing records needs a token that may write.");
      let json = null;
      try { json = JSON.parse(body); } catch (e) { /* a plain error */ }
      return { status: r.status, json, text: body };
    }

    function drawReport(report) {
      const rows = (report.rows || []).map((r) => {
        const flags = (r.violations || []).map((v) => (v.key ? v.key + ": " : "") + (v.message || ""));
        const why = [r.message, ...(r.errors || []).map((e) => (e.key ? e.key + ": " : "") + (e.message || ""))]
          .filter(Boolean).join("; ");
        return el("tr", { class: "records-import-" + r.action },
          el("td", {}, String(r.line)), el("td", {}, r.action), el("td", {}, r.id || ""),
          el("td", {}, why), el("td", {}, flags.join("; ")));
      });
      result.replaceChildren(
        el("p", { id: "records-import-summary" }, summary(report)),
        el("table", { class: "records-subtable" },
          el("thead", {}, el("tr", {}, el("th", {}, "Line"), el("th", {}, "Does"), el("th", {}, "Record"), el("th", {}, "Why not"), el("th", {}, "Breaks the shapes"))),
          el("tbody", {}, rows)));
    }

    check.onclick = async () => {
      if (text == null) return;
      check.disabled = true;
      status.textContent = "Checking…";
      try {
        const r = await send(true);
        if (!r.json || !r.json.rows) { status.textContent = "Cannot be imported: " + (r.text || r.status); stale(); return; }
        drawReport(r.json);
        checked = r.json;
        write.disabled = r.json.rejected > 0;
        status.textContent = r.json.rejected > 0
          ? "Some rows cannot be written: fix the file or the mapping, then check again."
          : "Nothing is written yet. Import writes every row at once.";
      } catch (e) {
        status.textContent = e.message;
      } finally {
        check.disabled = false;
      }
    };

    write.onclick = async () => {
      if (!checked || checked.rejected > 0) return;
      write.disabled = true;
      status.textContent = "Importing…";
      try {
        const r = await send(false);
        if (r.json && r.json.written) {
          const n = (r.json.created || 0) + (r.json.updated || 0);
          ui.toast(`Imported ${n} record${n === 1 ? "" : "s"}`, "ok");
          d.close();
          if (ctx.imported) ctx.imported();
          return;
        }
        if (r.json && r.json.rows) drawReport(r.json);
        status.textContent = "Nothing was written: " + ((r.json && r.json.detail) || r.text || r.status);
      } catch (e) {
        status.textContent = e.message;
      }
    };

    document.body.append(d);
    d.addEventListener("close", () => d.remove(), { once: true });
    d.showModal();
    return d;
  }

  root.TripleTrailRecordImport = { open, ...pure };
})(typeof window !== "undefined" ? window : globalThis);
