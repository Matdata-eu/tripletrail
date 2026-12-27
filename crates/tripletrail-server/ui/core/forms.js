// Forms from SHACL shapes (#80): one renderer for every page that draws a form from shapes, the
// Shapes page's settings today and Records' record forms next. Editors and viewers are looked up
// by the local name of a field's `dash:editor` or `dash:viewer` in two registries, so a page can
// add its own. Nothing here is global state: each call gets a context.
//
// A field is a plain object, as `GET …/shapes/form` answers them: `label`, `description`,
// `editor` (`BooleanSelectEditor`…), `viewer`, `datatype` (`integer`…), `in` (`{value, label}`),
// `multiple`, `pattern`, `min`, `max`, `class`. A value of `in` may be a number.
//
// A context: `el` (the page's element maker), `id` (for the control), `value` (now), `set(v)`
// (called with a new value), `editable`, `name` (a check box's aria-label), `view` (show the
// viewer when not editable), and optionally `misread(message)`, called in place of `set` when the
// text typed is no value of the field (else the box says so itself),
// `custom(field, ctx)`, which may answer a control of its own before the registry is asked, and
// `other()`, which answers the control for a value that `in` does not list: the list then ends
// in "Another value…", which puts that control in its place.

import { exactNumber, isNumber, pointed } from "./kit.js";

const editors = new Map();
const viewers = new Map();

/** Adds or replaces the editor called `name` (a `dash:editor`'s local name). */
function registerEditor(name, make) { editors.set(name, make); }
/** Adds or replaces the viewer called `name` (a `dash:viewer`'s local name). */
function registerViewer(name, make) { viewers.set(name, make); }

const NUMBERS = new Set(["integer", "decimal", "double", "float", "long", "int", "short", "byte",
  "nonNegativeInteger", "positiveInteger", "negativeInteger", "nonPositiveInteger",
  "unsignedLong", "unsignedInt", "unsignedShort", "unsignedByte"]);

/** The editor for a field: its `dash:editor`, else one that fits its values, as DASH scores them. */
function editorName(f) {
  if (f.editor && editors.has(f.editor)) return f.editor;
  if (f.datatype === "boolean") return "BooleanSelectEditor";
  if (f.in) return "EnumSelectEditor";
  if (f.datatype === "date") return "DatePickerEditor";
  if (f.datatype === "dateTime") return "DateTimePickerEditor";
  if (f.class) return "URIEditor";
  return "TextFieldEditor";
}

/** The viewer for a field: its `dash:viewer`, else one for its kind of values. */
function viewerName(f) {
  if (f.viewer && viewers.has(f.viewer)) return f.viewer;
  if (f.class || f.nodeKind === "IRI") return "LabelViewer";
  return "LiteralViewer";
}

/** The control that edits the field's value. */
function editor(f, ctx) {
  if (ctx.custom) {
    const own = ctx.custom(f, ctx);
    if (own) return own;
  }
  if (misfit(f, ctx.value)) return oddValue(f, ctx);
  return editors.get(editorName(f))(f, ctx);
}

/** Whether `value` is text that a date's box would leave out: "last year" in a column of dates
 *  (#2243). A number's box is a text box, which shows any text and reads it again when changed. */
function misfit(f, value) {
  if (typeof value !== "string" || value === "") return false;
  return ["DatePickerEditor", "DateTimePickerEditor"].includes(editorName(f)) && !/^-?\d{4,}-\d\d-\d\d/.test(value);
}

/** A text box with a value that is not of the field's datatype, so that it is seen and can be
 *  corrected. */
function oddValue(f, ctx) {
  return ctx.el("input", { ...common(f, ctx), type: "text", value: ctx.value, "aria-label": ctx.name || null,
    onchange: (e) => ctx.set(e.target.value.trim()) });
}

/** The field's value, read-only. */
function viewer(f, ctx) {
  return viewers.get(viewerName(f))(f, ctx);
}

/** A labelled field: the label, the editor (or the viewer, when not editable) and the description. */
function field(f, ctx, extra) {
  const control = ctx.editable === false && ctx.view ? viewer(f, ctx) : editor(f, ctx);
  return ctx.el("div", { class: "shapes-field" },
    ctx.el("label", { for: ctx.id }, f.label, extra || null),
    control,
    f.description ? ctx.el("span", { class: "muted small" }, f.description) : null);
}

// The label names a control through `for`; a box also gets `name` as its aria-label.
const common = (f, ctx) => ({ id: ctx.id, disabled: ctx.editable === false });

// ---------- editors ----------
/** The value of a list's last choice, "Another value…". */
const OTHER = ":other:";
registerEditor("BooleanSelectEditor", (f, ctx) =>
  ctx.el("input", { ...common(f, ctx), type: "checkbox", "aria-label": ctx.name || null, checked: ctx.value === true, onchange: (e) => ctx.set(e.target.checked) }));

registerEditor("EnumSelectEditor", (f, ctx) => {
  if (f.multiple) {
    // Several values: a box per value, in a list that opens.
    const chosen = new Set(Array.isArray(ctx.value) ? ctx.value : []);
    const label = (v) => (f.in.find((o) => o.value === v) || { label: v }).label;
    const text = (list) => (list.length ? list.map(label).join(", ") : ctx.el("span", { class: "muted" }, "none"));
    const summary = ctx.el("summary", {}, text(f.in.map((o) => o.value).filter((v) => chosen.has(v))));
    return ctx.el("details", { class: "shapes-readers" }, summary,
      f.in.map((o) => ctx.el("label", { class: "small", title: o.value },
        ctx.el("input", { type: "checkbox", disabled: ctx.editable === false, checked: chosen.has(o.value), onchange: (e) => {
          if (e.target.checked) chosen.add(o.value); else chosen.delete(o.value);
          const list = f.in.map((x) => x.value).filter((v) => chosen.has(v));
          summary.replaceChildren(text(list));
          ctx.set(list);
        } }), " ", o.label)));
  }
  const now = ctx.value == null ? "" : ctx.value;
  const known = now === "" || f.in.some((o) => o.value === now);
  const select = ctx.el("select", { ...common(f, ctx), "aria-label": ctx.name || null, onchange: (e) => {
    const picked = e.target.value;
    if (ctx.other && picked === OTHER) {
      const control = ctx.other();
      select.replaceWith(control);
      (control.matches("input, select, textarea") ? control : control.querySelector("input, select, textarea")).focus();
      return;
    }
    const option = f.in.find((o) => String(o.value) === picked);
    ctx.set(option ? option.value : picked === String(now) ? now : picked);
  } },
    ctx.el("option", { value: "", selected: now === "" }, "none"),
    // A value the list does not have stays until another is picked.
    known ? null : ctx.el("option", { value: now, selected: true, title: now }, (ctx.shown || String(now)) + " (not in the list)"),
    f.in.map((o) => ctx.el("option", { value: o.value, selected: o.value === now, title: o.value }, o.label)),
    ctx.other ? ctx.el("option", { value: OTHER }, "Another value…") : null);
  return select;
});

const textArea = (f, ctx) => ctx.el("textarea", { ...common(f, ctx), rows: 2, cols: 40, onchange: (e) => ctx.set(e.target.value) },
  ctx.value == null ? "" : String(ctx.value));
registerEditor("TextAreaEditor", textArea);
registerEditor("TextAreaWithLangEditor", textArea);

/** A number as typed in the box of field `f`: `{ value }` ("" for none), or `{ error }`, what the
 *  field takes. */
function readNumber(f, typed) {
  const text = pointed(typed);
  if (text === "") return { value: "" };
  const integer = !["decimal", "double", "float"].includes(f.datatype);
  const name = f.label || "This field";
  const example = integer ? "a whole number, such as 120" : "a number, such as 22.5 or 22,5";
  const value = isNumber(text) ? Number(text) : NaN;
  if (!Number.isFinite(value) || (integer && (!Number.isInteger(value) || /\.\d*[1-9]\d*$/.test(text)))) return { error: `${name} takes ${example}: “${text}” is not one.` };
  if (f.min != null && value < f.min) return { error: `${name} takes ${f.min} or more.` };
  if (f.max != null && value > f.max) return { error: `${name} takes ${f.max} or less.` };
  // With more digits than a number of the browser keeps, as it was typed (#2270).
  return { value: /e/i.test(text) ? value : exactNumber(text) };
}

// A number's box is a text box: one of type `number` drops a key that the browser's language has
// no use for, so that 22,5 became 225 without a word (#2226).
function numberEditor(f, ctx) {
  const whole = !["decimal", "double", "float"].includes(f.datatype);
  return ctx.el("input", { ...common(f, ctx), type: "text", class: "form-number", inputmode: whole ? "numeric" : "decimal",
    autocomplete: "off", value: ctx.value == null ? "" : ctx.value,
    oninput: (e) => e.target.setCustomValidity(""),
    onchange: (e) => {
      const { value, error } = readNumber(f, e.target.value);
      e.target.setCustomValidity(error || "");
      if (error) {
        if (ctx.misread) ctx.misread(error); else e.target.reportValidity();
        return;
      }
      // Shown as it was read.
      if (value !== "") e.target.value = pointed(e.target.value);
      ctx.set(value);
    } });
}

registerEditor("TextFieldEditor", (f, ctx) => {
  if (NUMBERS.has(f.datatype)) return numberEditor(f, ctx);
  return ctx.el("input", { ...common(f, ctx), type: "text", value: ctx.value == null ? "" : ctx.value, pattern: f.pattern || null,
    onchange: (e) => {
      if (!e.target.checkValidity()) { e.target.reportValidity(); return; }
      ctx.set(e.target.value);
    } });
});
registerEditor("TextFieldWithLangEditor", editors.get("TextFieldEditor"));

/** The zone a date or date-time ends in (`Z`, `+01:00`), else "". */
const zoneOf = (text) => (/(?:Z|[+-]\d\d:\d\d)$/.exec(text.replace(/^-?\d+-\d\d-\d\d/, "")) || [""])[0];
/** This browser's offset from UTC at the local time `text`: `+01:00`. */
function offsetAt(text) {
  const at = text ? new Date(text) : new Date();
  const minutes = isNaN(at) ? 0 : -at.getTimezoneOffset();
  const two = (n) => String(Math.floor(n)).padStart(2, "0");
  return (minutes < 0 ? "-" : "+") + two(Math.abs(minutes) / 60) + ":" + two(Math.abs(minutes) % 60);
}
/** What a `datetime-local` box holds, as xsd:dateTime writes it: browsers leave out seconds
 *  that are zero. */
const withSeconds = (text) => (/T\d\d:\d\d$/.test(text) ? text + ":00" : text);

registerEditor("DatePickerEditor", (f, ctx) => {
  const was = ctx.value == null ? "" : String(ctx.value);
  return ctx.el("input", { ...common(f, ctx), type: "date", value: was.slice(0, 10),
    // The box has no zone: a date that had one keeps it.
    onchange: (e) => ctx.set(e.target.value && e.target.value + zoneOf(was)) });
});

// A date and time with its zone beside it: the value's own, or for a new value this browser's.
registerEditor("DateTimePickerEditor", (f, ctx) => {
  const was = ctx.value == null ? "" : String(ctx.value);
  const zone = zoneOf(was);
  const shown = was.slice(0, was.length - zone.length).slice(0, 19);
  const change = () => {
    if (!box.checkValidity()) { box.reportValidity(); return; }
    here.textContent = offsetAt(box.value) + " (this browser)";
    const time = withSeconds(box.value);
    // Left as it was, also with parts the box does not show, such as fractions of a second.
    if (time === shown && zones.value === start) { ctx.set(was); return; }
    ctx.set(time && time + (zones.value === "here" ? offsetAt(box.value) : zones.value));
  };
  const box = ctx.el("input", { ...common(f, ctx), type: "datetime-local", step: 1, value: shown, "aria-label": ctx.name || null, onchange: change });
  const start = was ? zone : "here";
  const here = ctx.el("option", { value: "here", selected: start === "here" }, offsetAt(shown) + " (this browser)");
  const zones = ctx.el("select", { disabled: ctx.editable === false, "aria-label": "Time zone of " + (ctx.name || f.label || "the value"), onchange: change },
    zone && zone !== "Z" ? ctx.el("option", { value: zone, selected: true }, zone) : null,
    ctx.el("option", { value: "Z", selected: start === "Z" }, "UTC (Z)"),
    here,
    ctx.el("option", { value: "", selected: start === "" }, "no time zone"));
  return ctx.el("span", { class: "form-datetime" }, box, " ", zones);
});

registerEditor("URIEditor", (f, ctx) =>
  ctx.el("input", { ...common(f, ctx), type: "url", size: 40, value: ctx.value == null ? "" : ctx.value,
    onchange: (e) => {
      if (!e.target.checkValidity()) { e.target.reportValidity(); return; }
      ctx.set(e.target.value);
    } }));
registerEditor("InstancesSelectEditor", editors.get("URIEditor"));

// ---------- viewers ----------
const values = (ctx) => (Array.isArray(ctx.value) ? ctx.value : ctx.value == null || ctx.value === "" ? [] : [ctx.value]);
const list = (ctx, items) => (items.length ? ctx.el("span", { class: "form-values" }, items) : ctx.el("span", { class: "muted" }, "none"));
/** A value's label: `{label}` when the page gave one, else the IRI's last segment. */
const labelOf = (v) => (v && typeof v === "object" ? v.label || v.value : String(v).replace(/^.*[#/:](?=[^#/:]+$)/, ""));
const iriOf = (v) => (v && typeof v === "object" ? v.value : String(v));
/** The IRI as a link target when it is a web address (http or https), else null: values come
 *  from the data, and a `javascript:` IRI must never become a link or an image source. */
const webLink = (iri) => (/^https?:\/\//i.test(iri) ? iri : null);
/** A link to the IRI when it is a web address, else the text alone. */
const link = (ctx, v, text, title) => (webLink(iriOf(v))
  ? ctx.el("a", { href: webLink(iriOf(v)), title: title || null, rel: "noopener noreferrer" }, text)
  : ctx.el("span", { title: title || null }, text));

registerViewer("LiteralViewer", (f, ctx) => list(ctx, values(ctx).map((v, i) =>
  ctx.el("span", {}, i ? ", " : null, v && typeof v === "object" ? (v.label ?? v.value) : String(v)))));
registerViewer("URIViewer", (f, ctx) => list(ctx, values(ctx).map((v, i) =>
  ctx.el("span", {}, i ? ", " : null, link(ctx, v, iriOf(v))))));
registerViewer("LabelViewer", (f, ctx) => list(ctx, values(ctx).map((v, i) =>
  ctx.el("span", {}, i ? ", " : null, link(ctx, v, labelOf(v), iriOf(v))))));
// Only web images, fetched without telling their host which page shows them.
registerViewer("ImageViewer", (f, ctx) => list(ctx, values(ctx).map((v) => (webLink(iriOf(v))
  ? ctx.el("img", { src: webLink(iriOf(v)), alt: f.label || "", loading: "lazy", referrerpolicy: "no-referrer", style: "max-width: 240px; max-height: 160px" })
  : ctx.el("span", {}, iriOf(v))))));
registerViewer("HTMLViewer", viewers.get("LiteralViewer")); // shown as text: no markup from data
registerViewer("BlankNodeViewer", viewers.get("LiteralViewer"));


export { readNumber, registerEditor, registerViewer, editorName, viewerName, editor, viewer, field, webLink };
