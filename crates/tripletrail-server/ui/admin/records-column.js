// Records' "Add a column" (#1487): a column of the grid is a property shape of the class's node
// shape, so adding one adds a property shape, through the Shapes page's own write:
// `POST /$/datasets/{ds}/shapes/edit` with `properties` (#1229). records.js opens it with
// TripleTrailRecordColumn.open(ui, ctx) for a class whose `/search/classes` entry names its
// node shape (`shape`).
//
// - A dialog takes the column's name, the property (an IRI, made from the name in the class's
//   namespace until it is typed), its values (the Shapes page's value kinds, or a link to
//   another class) and whether a record has one value or several.
// - Saving writes one new version of the dataset's own shapes: the Shapes page shows the
//   property on the class's node shape (a generated or pack shape gets a refining shape of the
//   own set holding only it), and lists the change in its History. The grid then reads the
//   classes again and shows the new column.
"use strict";

(function (root) {
  // ---------- pure helpers (tested in ui/test/records-column.test.js) ----------

  const XSD = "http://www.w3.org/2001/XMLSchema#";
  /** The values a property takes, as the Shapes page's "Add a property" offers them
   *  (`DATATYPES` in shapes.js; the test checks that they stay the same). */
  const DATATYPES = [["string", "Text"], ["integer", "Whole number"], ["decimal", "Decimal number"], ["boolean", "Yes or no"],
    ["date", "Date"], ["dateTime", "Date and time"], ["anyURI", "Web address"]];
  const looksIri = (t) => /^[a-z][a-z0-9+.-]*:[^\s<>"{}|\\^`]+$/i.test(t);

  /** The namespace of IRI `iri`: up to its last `#` or `/`. */
  function namespaceOf(iri) {
    return String(iri || "").replace(/[^/#]*$/, "");
  }

  /** A property's local name from the column's name: lower camel case of its words, letters
   *  and digits only (`Platform count` → `platformCount`); "" for none. */
  function localName(name) {
    const words = String(name || "").normalize("NFKD").replace(/[\u0300-\u036f]/g, "")
      .split(/[^A-Za-z0-9]+/).filter(Boolean);
    const out = words.map((w, i) => (i ? w[0].toUpperCase() + w.slice(1) : w[0].toLowerCase() + w.slice(1))).join("");
    return /^[0-9]/.test(out) ? "p" + out : out;
  }

  /** Whether class `cls` (a `/search/classes` entry) has a key of property `path` already. */
  function hasProperty(cls, path) {
    return ((cls && cls.properties) || []).some((p) => p.path === path || p.path === "<" + path + ">");
  }

  /** The `…/shapes/edit` body that adds the column: a property shape of `cls.shape` with
   *  `path`, `name`, its values (`value`: `datatype <iri>` or `class <iri>`), and
   *  `sh:maxCount 1` when `single`. */
  function editBody(cls, { path, name, value, single }) {
    const [kind, iri] = String(value || "").split(" ");
    const property = { shape: cls.shape, path };
    if (name) property.name = name;
    if ((kind === "datatype" || kind === "class") && iri) property[kind] = iri;
    const body = { properties: [property] };
    if (single) body.changes = [{ shape: cls.shape, path, constraint: "maxCount", value: 1 }];
    return body;
  }

  /** What is wrong with the form's values, or null. */
  function problem(cls, { path, value }) {
    if (!cls || !cls.shape) return "This class has no node shape to add a property to.";
    if (!looksIri(path || "")) return "Give the property as a full IRI, such as https://example.org/ns#platforms.";
    if (hasProperty(cls, path)) return "The class has a column for " + path + " already.";
    if (!value) return "Pick what the column holds.";
    return null;
  }

  const pure = { XSD, DATATYPES, namespaceOf, localName, hasProperty, editBody, problem };
  if (typeof module !== "undefined" && module.exports) {
    module.exports = pure;
    return;
  }

  // ---------- the dialog ----------

  const enc = encodeURIComponent;

  /** Opens the dialog for `ctx.cls` of dataset `ctx.ds`; `ctx.classes` are the classes a link
   *  can go to, and `ctx.added(path)` is called once the shapes are saved. */
  function open(ui, ctx) {
    const el = (...a) => ui.el(...a);
    const cls = ctx.cls;
    const ns = namespaceOf(cls.class);
    let typed = false;
    const name = el("input", { type: "text", id: "records-column-name", required: true, placeholder: "Platforms", autocomplete: "off" });
    const path = el("input", { type: "url", id: "records-column-path", value: ns, required: true, spellcheck: "false" });
    path.addEventListener("input", () => { typed = true; });
    name.addEventListener("input", () => { if (!typed) path.value = ns + localName(name.value); });
    const others = (ctx.classes || []).filter((c) => c.class && !c.meta);
    const values = el("select", { id: "records-column-values" },
      el("optgroup", { label: "A value" }, DATATYPES.map(([d, label]) => el("option", { value: "datatype " + XSD + d }, label))),
      others.length ? el("optgroup", { label: "A link to" }, others.map((c) => el("option", { value: "class " + c.class }, c.title || c.id))) : null);
    const single = el("input", { type: "checkbox", id: "records-column-single", checked: true });
    const err = el("p", { class: "error small", role: "alert", id: "records-column-error" });
    const add = el("button", { type: "submit", class: "btn primary", id: "records-column-add", form: "records-column-form" }, "Add column");
    const field = (label, control, hint) => el("label", { class: "records-column-field" }, el("span", {}, label), control,
      hint ? el("span", { class: "muted small" }, hint) : null);
    const shapes = "/$/ui/shapes/" + enc(ctx.ds) + "?shape=" + enc(cls.shape) + "&tab=properties";
    const form = el("form", { class: "dlg-body", id: "records-column-form", novalidate: true },
      el("h3", {}, "Add a column to " + (cls.title || cls.id)),
      el("p", { class: "muted small" }, "A column is a property of the class's node shape. It is added to the dataset's own shapes, so the ",
        el("a", { href: shapes }, "Shapes page"), " shows it too, and its History can undo it."),
      field("Name", name),
      field("Property (its IRI)", path, "Made from the name until you type one."),
      field("Values", values),
      el("label", { class: "records-column-check" }, single, " One value per record"),
      err);
    const d = el("dialog", { class: "dlg records-column", "aria-label": "Add a column" }, form,
      el("div", { class: "dlg-foot" }, el("button", { type: "button", class: "btn", onclick: () => d.close() }, "Cancel"), add));
    form.addEventListener("submit", async (e) => {
      e.preventDefault();
      const asked = { path: path.value.trim(), name: name.value.trim(), value: values.value, single: single.checked };
      const wrong = problem(cls, asked);
      if (wrong) { err.textContent = wrong; (wrong.includes("IRI") || wrong.includes("already") ? path : values).focus(); return; }
      err.textContent = "";
      add.disabled = true;
      try {
        await ui.api("POST", "/$/datasets/" + enc(ctx.ds) + "/shapes/edit", { body: JSON.stringify(editBody(cls, asked)), type: "application/json" });
        d.close();
        ui.toast((asked.name || asked.path) + " added to " + (cls.title || cls.id) + "'s shape", "ok");
        if (ctx.added) ctx.added(asked.path);
      } catch (x) {
        err.textContent = x.status === 403 ? "You may not change this dataset's shapes." : x.message;
        add.disabled = false;
      }
    });
    document.body.append(d);
    d.addEventListener("close", () => d.remove(), { once: true });
    d.showModal();
    name.focus();
    return d;
  }

  root.TripleTrailRecordColumn = { open, ...pure };
})(typeof window !== "undefined" ? window : globalThis);
