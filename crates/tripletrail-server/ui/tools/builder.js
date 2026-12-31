// The Search page (#142, #1265): pick a class from its tabs, type in the search box and narrow
// with conditions ("Sections where maxSpeed > 120 and from is Brussels-South"), without writing
// SPARQL; results show at once and follow each change. The page searches the top bar's dataset.
// An ES module: the shell calls its render(ui, args).
//
// /$/ui/search/{dataset}?m={model}   the model, as JSON, so a search is a link to share
//
// The classes and their properties come from /{ds}/search/classes (the `search` reader's
// shapes); values are picked from /{ds}/search/values, with how many resources have each.
// Conditions hold together ("and"); "or" makes a group of which any may hold. The server turns the
// model into SPARQL and runs it (/{ds}/search/results), shown as a table that links each row to
// its describe page; /{ds}/search/sparql gives the query to open on the Query page.
import { elsewhere, isNumber, pointed } from "../core/kit.js";
import * as Facets from "./search-facets.js";
import * as SearchMap from "./search-map.js";
import * as Sort from "./search-sort.js";
import * as Where from "./search-where.js";
import * as Near from "./search-near.js";
import * as MapTools from "./map-tools.js";
import { icon } from "./map.js";
import * as AI from "./ai.js";


/** The operators per kind of property, with how each reads, and how the list names it if not so. */
const OPS = {
  text: [["contains", "contains"], ["is", "is"], ["starts", "starts with"], ["exists", "has a value"], ["missing", "has no value"]],
  number: [["eq", "="], ["ne", "≠"], ["lt", "<"], ["le", "≤"], ["gt", ">"], ["ge", "≥"], ["between", "between"], ["exists", "has a value"], ["missing", "has no value"]],
  boolean: [["true", "is yes"], ["false", "is no"], ["exists", "has a value"], ["missing", "has no value"]],
  date: [["from", "from", "from (included)"], ["until", "until", "until (included)"], ["on", "on"],
    ["before", "before", "before (not included)"], ["after", "after", "after (not included)"], ["exists", "has a value"], ["missing", "has no value"]],
  reference: [["is", "is"], ["exists", "has a value"], ["missing", "has no value"]],
  other: [["exists", "has a value"], ["missing", "has no value"]],
};
OPS.year = OPS.number;
const NO_VALUE = new Set(["exists", "missing", "true", "false"]);
let ui = null;
let shown = null; // { ds, classes }
let model = null; // { class, where: [{ key, op, value, label } | { any: [condition] }], show: [key] }
let asked = 0;
const page = () => document.getElementById("page-search");
const el = (...a) => ui.el(...a);

/** How the geometry's operators read, where a property "has no value". */
const GEOMETRY_OPS = { exists: "is present", missing: "is missing" };
const opsOf = (p) => p === Facets.GEOMETRY ? OPS.text.map(([k, t]) => [k, GEOMETRY_OPS[k] || t]) : Facets.measured(p) ? OPS.number : OPS[p.kind] || OPS.other;
/** A class by its id, or by its IRI (as the Map page links it). */
const classOf = (id) => shown.classes.find((c) => c.id === id) || shown.classes.find((c) => c.class === id);
const propOf = (c, key) => c && (c.properties.find((p) => p.key === key) || Facets.filters(c).find((p) => p.key === key));
const iriOk = (s) => /^[a-z][a-z0-9+.-]*:[^\s<>"{}|^`\\]*$/i.test(s);
/** The id of proposed shapes the page reads (`?preview=`, from the Shapes page), or null. */
const previewId = () => { const p = new URLSearchParams(location.search).get("preview"); return p && /^[0-9a-f]{32}$/.test(p) ? p : null; };
const withPreview = () => (previewId() ? "&preview=" + previewId() : "");
/** The longest model kept in an address: proxies refuse one much over 8,000 characters. */
const LONG = 6000;
/** Asks `/{ds}/search/{what}` about the search `m`: a long one (a pasted geometry) as a form. */
function ask(what, m, more) {
  const all = Object.entries({ m: JSON.stringify(m), preview: previewId(), ...more }).filter(([, v]) => v != null && v !== "");
  const path = "/" + encodeURIComponent(shown.ds) + "/search/" + what;
  return encodeURIComponent(all[0][1]).length > LONG ? ui.api("POST", path, { form: all }) : ui.api("GET", path, { params: Object.fromEntries(all) });
}

// ---------- the link ----------
function readModel() {
  try {
    const m = JSON.parse(new URLSearchParams(location.search).get("m") || new URLSearchParams(location.hash.slice(1)).get("m") || "null");
    if (m && typeof m.class === "string") {
      const area = Where.read(m.area);
      const read = { class: m.class, where: Array.isArray(m.where) ? m.where : [], show: Array.isArray(m.show) ? m.show : [], area, near: readNear(m.near),
        q: typeof m.q === "string" && m.q ? m.q : undefined, sort: Sort.read(m.sort),
        view: typeof m.view === "string" ? m.view : undefined, mode: m.mode === "meaning" ? "meaning" : undefined };
      // A link may sort by the distance to an area that the page cannot use.
      read.sort = Sort.fit(read);
      return read;
    }
  } catch (e) { /* a broken link starts afresh */ }
  return null;
}
/** The `near` of a link, its class by the id the page knows it by. */
function readNear(from) {
  const near = Near.read(from);
  const c = near && classOf(near.class);
  return c ? { ...near, class: c.id } : near;
}
function writeModel() {
  // Without the area it measures to, a distance sorts nothing: the sort before it is back.
  model.sort = Sort.fit(model, sortBefore);
  const m = "m=" + encodeURIComponent(JSON.stringify(model));
  // A long one goes behind the #, which stays in the browser: no server or proxy cuts it off.
  const url = location.pathname + (m.length > LONG ? (previewId() ? "?preview=" + previewId() : "") + "#" + m : "?" + m + withPreview());
  history.replaceState(null, "", url);
}

// ---------- the page ----------
/** The dataset the top bar's search box searches (search.js keeps it). */
const TOP_DS_KEY = "tripletrail-search-dataset";
const topDataset = () => { try { return localStorage.getItem(TOP_DS_KEY); } catch (e) { return null; } };
let followsTopBar = false;
/** The page follows the top bar's dataset: picking another there searches that one here. */
function followTopBar() {
  if (followsTopBar) return;
  const select = document.querySelector("#top-search select");
  if (!select) return;
  followsTopBar = true;
  select.addEventListener("change", () => {
    const p = page();
    if (p && !p.hidden && p.offsetParent !== null && shown && select.value !== shown.ds) ui.go("search/" + encodeURIComponent(select.value));
  });
}

async function render(shared, args) {
  // Another caller, as when an admin views as someone, sees other places and layers (#2629).
  if (ui && ui !== shared) { mapFacts.clear(); SearchMap.forget(); }
  ui = shared;
  followTopBar();
  const root = page();
  let datasets = [];
  try { datasets = (await ui.api("GET", ui.ctx.datasets)).datasets.map((d) => d.name); } catch (e) { ui.fail(e); }
  let ds = args[0] ? decodeURIComponent(args[0]) : null;
  if (ui.unknownDataset?.(ds, datasets)) return;
  if (!ds || !datasets.includes(ds)) ds = shown && datasets.includes(shown.ds) ? shown.ds : datasets.includes(topDataset()) ? topDataset() : ui.preferred(datasets);
  if (!ds) { root.replaceChildren(el("p", { class: "muted loading" }, "No dataset to search yet.")); return; }
  if (decodeURIComponent(((window.ttPath?.() ?? location.pathname).split("/")[4] || "")) !== ds) {
    history.replaceState(null, "", ui.ctx.link("search", ds) + location.search);
  }
  root.replaceChildren(el("p", { class: "muted loading", role: "status" }, "Loading the classes…"));
  let classes, onlyShaped = false;
  try {
    const listed = await ui.api("GET", "/" + encodeURIComponent(ds) + "/search/classes", { params: { preview: previewId() } });
    classes = listed.classes;
    // The dataset shows only the classes with shapes (#1481).
    onlyShaped = listed.generatedShapes === false;
  }
  catch (e) {
    root.replaceChildren(el("p", { class: "error loading" }, e.message, " ",
      el("button", { class: "btn small", type: "button", onclick: () => render(shared, args) }, "Retry")));
    return;
  }
  // The server lists the classes as they open (#1283): those with a shape of their own and
  // records, then the largest, and an ontology's own classes (OWL, SKOS…) last. The first tab
  // is the one most likely asked for.
  shown = { ds, classes, total: null };
  geometryTypes.clear();
  meaning = null;
  const linked = readModel();
  model = linked && classOf(linked.class) ? { ...linked, class: classOf(linked.class).id } : { class: (classes[0] || {}).id, where: [], show: [] };
  dropMap();
  root.replaceChildren(
    el("div", { class: "sb-head" },
      el("div", { class: "sb-tabs", id: "sb-tabs" }),
      el("div", { class: "sb-saved", id: "sb-saved" }),
      el("span", { class: "grow" }),
      previewId() ? el("span", { class: "map-preview", role: "status" }, "Preview of proposed shapes, not saved. ",
        el("a", { href: ui.ctx.link("search", ds), "data-route": "" }, "The dataset's own search")) : null,
      el("span", { class: "muted small sb-ds" }, "in ", el("b", {}, ds), " (the top bar's dataset)")),
    el("div", { class: "sb-body" },
      el("aside", { class: "card sb-facets", id: "sb-facets", "aria-label": "Filters" },
        el("p", { class: "muted small sb-facets-note", id: "sb-facets-note", hidden: true }, "Meaning searches the whole dataset: these filters don't narrow it. Pick Words to use them again."),
        el("label", { class: "sb-facet-find" }, "Filter properties",
          el("input", { type: "search", id: "sb-facet-find", placeholder: "Find a property", autocomplete: "off",
            oninput: (e) => { facetFind = e.target.value.trim().toLowerCase(); facets(); } })),
        el("div", { class: "sb-facet-list", id: "sb-facet-list" }),
        el("div", { class: "sb-other" },
          el("p", { class: "sb-facet-head" }, "Other conditions"),
          el("div", { class: "sb-builder", id: "sb-builder" }))),
      el("div", { class: "sb-main" },
        el("div", { class: "sb-searchbox" },
          el("input", { type: "search", id: "sb-q", class: "sb-q", autocomplete: "off", spellcheck: "false", value: model.q || "",
            oninput: (e) => {
              model.q = e.target.value.trim() ? e.target.value : undefined;
              // By meaning, each search asks the AI service: only on Enter.
              if (inMeaning()) { writeModel(); chips(); } else changed();
            },
            onkeydown: (e) => { if (e.key === "Enter" && inMeaning()) { e.preventDefault(); run(); } } }),
          el("div", { class: "sb-mode", id: "sb-mode", role: "radiogroup", "aria-label": "Search by", hidden: true },
            [["words", "Words"], ["meaning", "Meaning"]].map(([m, title]) => el("button", { type: "button", role: "radio", "data-mode": m, "aria-checked": String(m === "words"),
              onclick: () => setMode(m) }, title))),
          el("details", { class: "sb-meaning-set", id: "sb-meaning-set", hidden: true },
            el("summary", { title: "Meaning settings", "aria-label": "Meaning settings" }, "⚙"),
            el("div", { class: "sb-meaning-body" }))),
        el("div", { class: "sb-chips-row" },
          el("button", { type: "button", class: "btn small sb-filters-btn", id: "sb-filters-btn", "aria-controls": "sb-facets", "aria-expanded": "false",
            onclick: (e) => { const open = document.getElementById("sb-facets").classList.toggle("open"); e.currentTarget.setAttribute("aria-expanded", String(open)); } }, "Filters"),
          el("div", { class: "sb-chips", id: "sb-chips" }),
          el("span", { class: "grow" }),
          el("span", { class: "sb-count", id: "sb-count", "aria-live": "polite" })),
        el("div", { class: "card sb-results", id: "sb-results" }))));
  similar(ds);
  if (!classes.length) {
    for (const x of root.querySelectorAll(".sb-facets, .sb-searchbox, .sb-chips-row")) x.hidden = true;
    const shapes = ui.ctx.link("shapes", ds);
    document.getElementById("sb-results").replaceChildren(onlyShaped
      ? el("p", { class: "muted sb-none" }, "This dataset shows only the classes with shapes, and none has one yet. ",
        shapes ? [el("a", { href: shapes, "data-route": "" }, "Add shapes or show every class on the Shapes page"), "."] : "Add shapes or a pack to search its classes.")
      : el("p", { class: "muted sb-none" }, "This dataset has no classes to search yet. ",
        el("a", { href: ui.ctx.link("datasets", ds), "data-route": "" }, "Add data on the Datasets page"), "."));
    return;
  }
  draw();
  run();
  refreshFacets();
  // Not while the viewer is typing elsewhere: they may already be in the top bar's search
  // box while the classes load (#1374). A link or button that was clicked to come here
  // gives the cursor up as before.
  const had = document.activeElement;
  const typing = had && (had.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(had.tagName));
  if (!typing) document.getElementById("sb-q").focus();
}

/** Redraws what follows the model: tabs, the box's placeholder, chips and conditions. */
function draw() {
  tabs();
  savedMenu();
  const c = classOf(model.class);
  const q = document.getElementById("sb-q");
  q.placeholder = "Search " + c.title + " by name";
  q.setAttribute("aria-label", "Search " + c.title + " by name");
  if (meaning) mode();
  chips();
  facets();
  builder();
}

/** Runs the search shortly after the last change; the older answer is dropped. The open
 *  facets' counts follow the same change. */
let timer = null;
function changed() {
  writeModel();
  chips();
  // The map's view is no longer the area: it was taken away, or another was given.
  if (mapNow && mapNow.follow && model.area !== mapNow.followed) mapNow.setFollow(false);
  clearTimeout(timer);
  timer = setTimeout(() => { run(); refreshFacets(); }, 250);
}

/** The class tabs: the first four by count, the rest under More (n). */
const TABS = 4;
function tabs() {
  const bar = document.getElementById("sb-tabs");
  const all = shown.classes;
  const visible = all.slice(0, TABS);
  const current = classOf(model.class);
  if (!visible.includes(current)) visible.push(current);
  const rest = all.filter((c) => !visible.includes(c));
  const pick = (c) => {
    if (c.id === model.class) return;
    model = { class: c.id, where: [], show: [], q: model.q, area: c.geometry ? model.area : undefined, near: c.geometry ? model.near : undefined };
    openFacets = null;
    draw();
    changed();
    clearTimeout(timer);
    run();
    refreshFacets();
    bar.querySelector("[aria-selected=true]")?.focus();
  };
  const tab = (c) => el("button", { type: "button", role: "tab", class: "sb-tab", "aria-selected": String(c.id === model.class),
    tabindex: c.id === model.class ? "0" : "-1", title: c.description || null, onclick: () => pick(c),
    onkeydown: (e) => {
      const tabsNow = [...bar.querySelectorAll("[role=tab]")];
      const i = tabsNow.indexOf(e.currentTarget);
      const to = e.key === "ArrowRight" ? i + 1 : e.key === "ArrowLeft" ? i - 1 : e.key === "Home" ? 0 : e.key === "End" ? tabsNow.length - 1 : null;
      if (to == null) return;
      e.preventDefault();
      tabsNow[(to + tabsNow.length) % tabsNow.length].click();
    } },
    c.title, c.count != null ? " " : null, c.count != null ? el("span", { class: "sb-tab-count" }, ui.fmtNum(c.count)) : null);
  const more = rest.length ? el("div", { class: "sb-more" },
    el("button", { type: "button", class: "sb-tab sb-more-btn", "aria-haspopup": "true", "aria-expanded": "false",
      onclick: (e) => {
        const list = e.currentTarget.nextElementSibling;
        list.hidden = !list.hidden;
        e.currentTarget.setAttribute("aria-expanded", String(!list.hidden));
        if (!list.hidden) list.querySelector("button")?.focus();
      } }, `More (${rest.length})`),
    el("div", { class: "sb-more-list", role: "menu", hidden: true,
      onkeydown: (e) => { if (e.key === "Escape") { e.currentTarget.hidden = true; e.currentTarget.previousElementSibling.focus(); } } },
      rest.map((c) => el("button", { type: "button", role: "menuitem", onclick: () => pick(c) },
        c.title, c.count != null ? " " : null, c.count != null ? el("span", { class: "sb-tab-count" }, ui.fmtNum(c.count)) : null)))) : null;
  // More is a menu, not a tab, so it stands beside the tab list (#2105).
  bar.replaceChildren(el("div", { class: "sb-tablist", role: "tablist", "aria-label": "What to find" }, visible.map(tab)), ...(more ? [more] : []));
}

/** How a condition reads on a chip: "Max speed between 120..250", "From is Brussels-South". */
function said(c, w) {
  if (Array.isArray(w.any)) return w.any.filter(complete).map((a) => said(c, a)).join(" or ");
  const p = propOf(c, w.key);
  const op = (opsOf(p || {}).find(([k]) => k === w.op) || [w.op, w.op])[1];
  return [p ? p.title : w.key, op, NO_VALUE.has(w.op) ? "" : w.label || (iriOk(String(w.value)) ? short(String(w.value)) : w.value)].filter(Boolean).join(" ");
}
const complete = (x) => Array.isArray(x.any) ? x.any.some(complete) : NO_VALUE.has(x.op) || String(x.value ?? "").trim() !== "";
/** Whether the value of `w`, a condition on class `c`, is a number where it has to be one: the
 *  server refuses other text, and the page has said so at its box (#2268). */
function takes(c, w) {
  const p = propOf(c, w.key);
  if (!p || !Facets.numeric(p) || NO_VALUE.has(w.op)) return true;
  const parts = String(w.value).split("..");
  return parts.length === (w.op === "between" ? 2 : 1) && parts.every(isNumber);
}
/** The conditions `where` on class `c` that a search can ask. */
const ready = (c, where) => where.map((w) => Array.isArray(w.any) ? { any: ready(c, w.any) } : w)
  .filter((w) => Array.isArray(w.any) ? w.any.length : complete(w) && takes(c, w));
/** Says at `input` what is wrong with its text, or takes that away again (`text` empty). */
function flag(input, text) {
  const box = input.parentElement;
  box.querySelector(".sb-misread")?.remove();
  if (!text) {
    for (const x of box.querySelectorAll("[aria-invalid]")) { x.removeAttribute("aria-invalid"); x.removeAttribute("aria-describedby"); }
    return;
  }
  const id = "sb-misread-" + ++flags;
  input.setAttribute("aria-invalid", "true");
  input.setAttribute("aria-describedby", id);
  box.append(el("span", { class: "error small sb-misread", id, role: "alert" }, text));
}
let flags = 0;
/** What a box for the numbers of `p` says of text that is none, or "". */
const misread = (p, op, text) => op === "between"
  ? `${p.title} takes two numbers, such as 10..20.` : `${p.title} takes a number, such as 22.5: “${String(text).trim()}” is not one.`;

/** The model as the server is asked it: conditions still being typed, and
 *  numbers that are none, are left out. */
function sentModel() {
  const c = classOf(model.class);
  // A number may have a decimal comma (#2226), also at both ends of 10,5..20.
  const read = (w) => {
    const p = propOf(c, w.key);
    return p && Facets.numeric(p) && !NO_VALUE.has(w.op) ? { ...w, value: String(w.value).split("..").map(pointed).join("..") } : w;
  };
  const where = ready(c, model.where).map((w) => Array.isArray(w.any) ? { any: w.any.map(read) } : read(w));
  const { view, mode, area, near, ...rest } = model;
  return { ...rest, where, area: Where.sent(area), near: sentNear() };
}
/** The complete conditions of the other class the results are near, as a search of it. */
const nearWhere = () => ready(classOf(model.near.class), model.near.where.filter((w) => (Array.isArray(w.any) ? w.any.length && w.any.every(complete) : complete(w))));
const sentNear = () => model.near && { class: model.near.class, dist: model.near.dist, where: nearWhere() };
/** What the results are near, as its chip reads. */
function nearSaid() {
  const c = classOf(model.near.class);
  return Near.sentence(model.near, c ? c.title : short(model.near.class), c && c.id === model.class, nearWhere().map((w) => said(c, w)));
}

/** The active conditions as chips, each with ×, and Clear all. */
function chips() {
  const box = document.getElementById("sb-chips");
  if (!box) return;
  const c = classOf(model.class);
  const chip = (text, name, remove) => el("span", { class: "chip sb-chip" }, text,
    el("button", { type: "button", class: "sb-x", "aria-label": "Remove " + name, title: "Remove", onclick: () => { remove(); draw(); changed(); } }, "×"));
  const list = [];
  if (model.q && model.q.trim()) list.push(chip("Name: “" + model.q.trim() + "”", "the search text", () => { model.q = undefined; document.getElementById("sb-q").value = ""; }));
  model.where.forEach((w, i) => { if (ready(c, [w]).length) { const t = said(c, w); list.push(chip(t, t, () => model.where.splice(i, 1))); } });
  if (model.area) list.push(chip(Where.sentence(model.area), Where.isBox(model.area) ? "the map area" : Where.sentence(model.area), () => { model.area = undefined; }));
  if (model.near) list.push(chip(nearSaid(), nearSaid(), () => { model.near = undefined; }));
  if (list.length > 1) {
    list.push(el("button", { type: "button", class: "btn-link small sb-clear", onclick: () => {
      model = { class: model.class, where: [], show: model.show };
      document.getElementById("sb-q").value = "";
      draw(); changed();
    } }, "Clear all"));
  }
  box.replaceChildren(...list);
}

/** The conditions no facet shows (contains, starts with, a mixed "or" group…), each as
 *  [property] [operator] [value], and + Condition; the extra columns go by the results. */
function builder() {
  const box = document.getElementById("sb-builder");
  const c = classOf(model.class);
  const rows = model.where.flatMap((w, i) => {
    if (complete(w) && Facets.shownByFacet(model, c, i)) return [];
    const first = "where";
    if (!Array.isArray(w.any)) {
      return [condition(c, w, first, i, (x) => { model.where[i] = x; }, () => model.where.splice(i, 1),
        () => { model.where[i] = { any: [w, blank(c, w.key)] }; }, changed)];
    }
    // An "or" group: any of its conditions may hold.
    return w.any.map((a, j) => condition(c, a, j === 0 ? first : "or", i, (x) => { w.any[j] = x; }, () => {
      w.any.splice(j, 1);
      if (w.any.length === 1) model.where[i] = w.any[0];
    }, () => { w.any.splice(j + 1, 0, blank(c, a.key)); }, changed, j > 0));
  });
  const add = el("button", { class: "btn small sb-add", type: "button", disabled: !c.properties.length, onclick: () => {
    model.where.push(blank(c));
    builder(); writeModel();
    const last = box.querySelectorAll(".sb-row select.sb-prop");
    if (last.length) last[last.length - 1].focus();
  } }, "+ Condition");
  box.replaceChildren(...rows, add);
}

// ---------- the facets (#1266) ----------
/** How many facets are open when a class is first shown. */
const OPEN_FACETS = 4;
/** Values a facet lists before Show all. */
const FACET_VALUES = 8;
let facetFind = "";
let openFacets = null; // keys of the open facets, for the class shown
/** What the facets filter: the page's search (`main`), or the other class it is near
 *  (`nearSide`). `what` is what their counts count, `marked` follows a facet's dot, and `asked`
 *  holds the number of each facet's last request. */
const main = { id: "", model: () => model, c: () => classOf(model.class), sent: () => sentModel(), open: () => openFacets, asked: new Map(),
  what: () => "results", marked: () => facetsCount(), changed: () => { builder(); changed(); } };
let nearOpen = new Set();
const nearSide = { id: "near-", model: () => model.near, c: () => model.near && classOf(model.near.class), sent: () => ({ class: model.near.class, where: nearWhere(), show: [] }),
  open: () => nearOpen, asked: new Map(), what: () => classOf(model.near.class).title, marked: () => {},
  changed: () => { nearNow(); changed(); clearTimeout(nearTimer); nearTimer = setTimeout(() => { if (model.near) refreshFacets(nearSide); }, 250); } };
let nearTimer = null;
/** The facet of `p` on the page. */
const facetOf = (p, s) => [...document.querySelectorAll("#sb-facet-list .sb-facet")].find((x) => x.dataset.key === p.key && x.dataset.of === s.id);

/** The facets of the class: one per property that can be filtered by its values or a range. */
function facets() {
  const list = document.getElementById("sb-facet-list");
  if (!list) return;
  const c = classOf(model.class);
  const props = c.properties.filter((p) => Facets.facetKind(p));
  const own = Facets.filters(c).filter((p) => Facets.owned(model, p).length);
  if (!openFacets) {
    openFacets = new Set(props.slice(0, OPEN_FACETS).map((p) => p.key));
    for (const p of own) openFacets.add(p.key);
    if (own.some(measure)) openFacets.add(Facets.GEOMETRY.key);
    if (model.area || model.near) openFacets.add(WHERE);
  }
  // Its geometry is asked only once opened: on a large class counting the types takes seconds.
  const found = [...(c.geometry ? [Facets.GEOMETRY] : []), ...props].filter((p) => !facetFind || (p === Facets.GEOMETRY && [Facets.LENGTH, Facets.AREA].some((x) => x.title.toLowerCase().includes(facetFind))) || p.title.toLowerCase().includes(facetFind) || p.key.toLowerCase().includes(facetFind));
  // Where comes first, for a class with geometries.
  whereNow = nearNow = () => {};
  const where = c.geometry && (!facetFind || "where".includes(facetFind)) ? [whereFacet()] : [];
  list.replaceChildren(...where, ...found.map((p) => facet(p)),
    ...(found.length || where.length ? [] : [el("p", { class: "muted small" }, props.length ? "No property matches." : "This class has no properties to filter by.")]));
  facetsCount();
}

/** Whether `p` is a length or an area, whose facet is inside the geometry's. */
const measure = (p) => p === Facets.LENGTH || p === Facets.AREA;
/** The types of geometry of each class seen on this page, whatever the conditions. */
const geometryTypes = new Map();
/** Puts the length and the area, when the class has lines or polygons, in the open facet `d` of
 *  its geometry, and loads those that are open. One in use is shown whatever the types. */
async function loadMeasures(d, s = main) {
  const c = s.c();
  if (!geometryTypes.has(c.id)) {
    const r = await ask("values", { class: c.id, where: [], show: [] }, { key: Facets.GEOMETRY.key, limit: TYPES }).catch(() => ({ values: [] })); // not asked again and again when it takes too long
    geometryTypes.set(c.id, Facets.measuresOf(r.values.map((x) => x.value)));
  }
  if (!d.isConnected || s.c() !== c) return; // another class was picked
  const body = d.querySelector(".sb-facet-body");
  const has = geometryTypes.get(c.id) || [];
  for (const p of [Facets.LENGTH, Facets.AREA]) {
    const there = [...body.querySelectorAll(".sb-facet")].find((x) => x.dataset.key === p.key);
    if (there) { if (there.open) loadFacet(p, false, s); } else if (has.includes(p) || Facets.owned(s.model(), p).length) body.append(facet(p, s));
  }
}
/** The types of geometry listed: there are fewer. */
const TYPES = 50;

/** The dot of a facet that filters; the geometry's stands for its length and area too. */
function dot(p, s = main) {
  const on = (p === Facets.GEOMETRY ? [p, Facets.LENGTH, Facets.AREA] : [p]).some((x) => Facets.owned(s.model(), x).length);
  return on ? el("span", { class: "sb-facet-on", "aria-label": "filtered" }, " •") : "";
}

/** The Where facet's place among the open facets: no property has this key. */
const WHERE = "\u0000where";
/** Shows the area in the Where facet again, after the map set it. */
let whereNow = () => {};
/** Shows the count of the other class again, after one of its filters changed. */
let nearNow = () => {};
/** The Where facet (#1669): the area the results are in, or in another relation to. */
function whereFacet() {
  const on = () => (model.area || model.near ? el("span", { class: "sb-facet-on", "aria-label": "filtered" }, " •") : "");
  const head = el("summary", { class: "sb-facet-head" }, "Where", on());
  const marked = () => { head.replaceChildren("Where", on()); facetsCount(); };
  const ds = encodeURIComponent(shown.ds);
  const body = Where.body({ el,
    find: async (q) => (await ui.api("GET", "/" + ds + "/search/labels", { params: { q, geometry: "true" } })).results,
    get: () => model.area,
    set: (area) => { model.area = area; marked(); near.sync(); changed(); } });
  const near = nearPart((made) => { model.near = made; marked(); changed(); });
  whereNow = () => { marked(); body.refresh(); near.sync(); };
  nearNow = near.sync;
  return el("details", { class: "sb-facet", id: "sb-facet-where", open: openFacets.has(WHERE) || null,
    ontoggle: (e) => { if (e.target.open) openFacets.add(WHERE); else openFacets.delete(WHERE); } },
    head,
    el("div", { class: "sb-facet-body" }, body.nodes, near.element));
}
/** How many resources of the other class its filters leave: the answer is kept for the next one
 *  that asks the same. Null when it cannot be counted. */
let nearCounted = { key: null };
function countNear() {
  const m = nearSide.sent();
  const key = shown.ds + JSON.stringify(m);
  if (nearCounted.key !== key) nearCounted = { key, count: ask("results", m, { limit: 1 }).then((r) => r.count, () => { nearCounted = { key: null }; return null; }) };
  return nearCounted.count;
}
/** Near another class (#1678), inside Where, with the facets of that class. */
function nearPart(set) {
  let of = null;
  return Near.body({ el, classes: shown.classes.filter((c) => c.geometry), own: model.class, get: () => model.near, set, count: countNear,
    filters: () => {
      if (of !== model.near.class) nearSide.asked.clear();
      of = model.near.class;
      const props = Facets.filters(nearSide.c()).filter((p) => !measure(p));
      const used = Facets.filters(nearSide.c()).filter((p) => Facets.owned(model.near, p).length);
      nearOpen = new Set(used.map((p) => (measure(p) ? Facets.GEOMETRY : p).key));
      for (const p of used) nearOpen.add(p.key);
      return props.map((p) => facet(p, nearSide));
    },
    both: () => (model.area ? `Results are ${nearSaid()}, and also ${areaSaid()}.` : "") });
}
/** The area inside a sentence. */
const areaSaid = () => (Where.isBox(model.area) ? "in the map area" : Where.sentence(model.area));

function facet(p, s = main) {
  const kind = Facets.facetKind(p);
  const id = "sb-facet-" + s.id + p.key.replace(/[^\w-]/g, "_");
  const body = el("div", { class: "sb-facet-body", id: id + "-body" });
  const d = el("details", { class: "sb-facet", "data-key": p.key, "data-of": s.id, open: s.open().has(p.key) || null,
    ontoggle: (e) => {
      if (e.target.open) { s.open().add(p.key); loadFacet(p, false, s); } else s.open().delete(p.key);
    } },
    el("summary", { class: "sb-facet-head", title: p.description || null }, p.title, dot(p, s)),
    body);
  if (kind === "range") {
    // A number's values as bars (#1270), filled in by loadFacet.
    if (Facets.numeric(p)) body.append(el("div", { class: "sb-bars", role: "group", "aria-label": `${p.title}: how many ${s.what()} each range has` }));
    body.append(rangeInputs(p, s));
  }
  else {
    if (p.kind !== "boolean") {
      // A name box for references; for text, once there are more values than shown.
      body.append(el("input", { type: "search", class: "sb-facet-q", hidden: p.kind === "text" ? true : null, placeholder: p.kind === "reference" || p.kind === "iri" ? "Type a name" : "Type to find a value",
        "aria-label": "Find a value of " + p.title, autocomplete: "off",
        oninput: (e) => { d.dataset.q = e.target.value; clearTimeout(d._t); d._t = setTimeout(() => loadFacet(p, false, s), 200); } }));
    }
    body.append(el("div", { class: "sb-facet-values", role: "group", "aria-label": p.title }));
  }
  return d;
}

/** The boxes of a date: its day and, for a property with times, a time of day that may stay empty.
 *  `set` is called with the value (`2026-12-27`, `2026-12-27T06:00`), "" without a day. */
function dateBoxes(p, value, name, cls, set) {
  const [day, time = ""] = String(value || "").split("T");
  const on = () => set(date.value && clock && clock.value ? date.value + "T" + clock.value : date.value);
  const date = el("input", { type: "date", class: cls, value: day, "aria-label": name, onchange: on });
  // A time that the box cannot show, with a zone or an hour alone, stays as it is until it is changed.
  const clock = Facets.timed(p) ? el("input", { type: "time", class: cls + " sb-time", value: (/^\d\d:\d\d(:\d\d)?/.exec(time) || [""])[0],
    "aria-label": name + ", time", title: "A time of day, or empty for the whole day", onchange: on }) : null;
  return clock ? [date, clock] : [date];
}

/** A from/to pair: both ends are included, for a date the whole day (#2215). */
function rangeInputs(p, s = main) {
  const r = Facets.range(s.model(), p);
  if (p.kind === "date") {
    const now = { ...r };
    const box = (end) => {
      const word = end === "from" ? "from" : "until";
      return el("div", { class: "sb-range-pair" }, el("span", { class: "muted small sb-range-word", "aria-hidden": "true" }, word),
        dateBoxes(p, r[end], p.title + " " + word, "sb-range", (v) => {
          now[end] = v;
          Facets.setRange(s.model(), p, now.from, now.to);
          markFacet(p, s);
          s.changed();
        }));
    };
    return el("div", { class: "sb-range-dates" }, box("from"), box("to"));
  }
  // The facets are not drawn again, so the focus stays where Tab took it.
  const set = () => {
    // Text that is no number changes nothing, and says so (#2268).
    const wrong = Facets.numeric(p) && [from, to].find((x) => x.value.trim() && !isNumber(x.value));
    flag(from, "");
    if (wrong) { flag(wrong, misread(p, "", wrong.value)); return; }
    Facets.setRange(s.model(), p, from.value, to.value);
    markFacet(p, s);
    s.changed();
  };
  const from = el("input", { type: "text", class: "sb-range", value: r.from, inputmode: Facets.numeric(p) ? "decimal" : null,
    "aria-label": p.title + " from", placeholder: Facets.measured(p) || "from", onchange: set });
  const to = el("input", { type: "text", class: "sb-range", value: r.to, inputmode: Facets.numeric(p) ? "decimal" : null,
    "aria-label": p.title + " to", placeholder: Facets.measured(p) || "to", onchange: set });
  const pair = el("div", { class: "sb-range-pair" }, from, el("span", { class: "muted small" }, "–"), to);
  // An old link may hold text that is none.
  const wrong = Facets.numeric(p) && [from, to].find((x) => x.value && !isNumber(x.value));
  if (wrong) flag(wrong, misread(p, "", wrong.value));
  return pair;
}

/** Loads the values of every open facet again (after a change elsewhere). */
function refreshFacets(s = main) {
  const c = s.c();
  for (const p of Facets.filters(c)) {
    // The geometry's facet loads the length and the area with it.
    if (!s.open() || !s.open().has(p.key) || measure(p)) continue;
    const kind = Facets.facetKind(p);
    if (kind === "values" || (kind === "range" && Facets.numeric(p))) loadFacet(p, false, s);
  }
}

/** Bars a number facet draws. */
const BARS = 12;
/**
 * A number facet's bar chart (#1270): the values in equal-width buckets among the results the
 * other conditions leave (`/search/values?buckets=`, this facet's own condition left out), the
 * chosen range highlighted. A click on a bar, or a drag over several, sets the range; an end
 * at the lowest or highest value leaves that side open. On an error the bars stay away and
 * the from/to boxes still work.
 */
async function loadBars(p, d, s = main) {
  const box = d.querySelector(".sb-bars");
  if (!box) return;
  const mine = (s.asked.get(p.key) || 0) + 1;
  s.asked.set(p.key, mine);
  const sent = s.sent();
  const own = Facets.owned(sent, p);
  const at = own.length ? own[0] : null;
  box.setAttribute("aria-busy", "true");
  let r;
  try {
    r = await ask("values", sent, { key: p.key, at, buckets: BARS });
  } catch (e) {
    if (s.asked.get(p.key) !== mine) return;
    box.removeAttribute("aria-busy");
    box.replaceChildren(...(measure(p) ? [el("p", { class: "muted small", role: "status" }, "The chart is left out: " + e.message)] : []));
    box.hidden = !measure(p);
    return;
  }
  if (s.asked.get(p.key) !== mine) return;
  box.removeAttribute("aria-busy");
  box.hidden = !r.buckets.length;
  const top = Math.max(1, ...r.buckets.map((b) => b.count));
  // A year has no thousands separator.
  const num = (x) => p.kind === "year" ? String(Math.floor(x)) : ui.fmtNum(Math.round(x * 1000) / 1000);
  const words = (b) => b.from === b.to ? num(b.from) : num(b.from) + "–" + num(b.to);
  // The chosen range, to highlight the bars it covers.
  const chosen = Facets.range(s.model(), p);
  const lo = chosen.from === "" ? -Infinity : Number(chosen.from);
  const hi = chosen.to === "" ? Infinity : Number(chosen.to);
  // A bar is in the range when its middle is (neighbours share an edge).
  const on = (b) => (chosen.from !== "" || chosen.to !== "") && (b.from + b.to) / 2 >= lo && (b.from + b.to) / 2 <= hi;
  let start = null;
  const pick = (i, j) => {
    const [a, z] = i <= j ? [i, j] : [j, i];
    // The ends as the bars name them (three decimals at most), not a bucket's raw edge.
    const end = (x) => String(Math.round(x * 1000) / 1000);
    const from = a === 0 ? "" : end(r.buckets[a].from);
    const to = z === r.buckets.length - 1 ? "" : end(r.buckets[z].to);
    Facets.setRange(s.model(), p, from, to);
    const [f, t] = d.querySelectorAll(".sb-range");
    if (f) f.value = from;
    if (t) t.value = to;
    markFacet(p, s);
    s.changed();
  };
  const bars = r.buckets.map((b, i) => el("button", {
    type: "button", class: "sb-bar" + (on(b) ? " on" : ""), "data-i": String(i),
    "aria-pressed": on(b) ? "true" : "false",
    "aria-label": `${words(b)}: ${ui.fmtNum(b.count)} ${s.what()}`, title: `${words(b)}: ${ui.fmtNum(b.count)}`,
    onpointerdown: (e) => { start = i; e.preventDefault(); },
    onpointerenter: (e) => {
      if (start == null) return;
      for (const x of box.querySelectorAll(".sb-bar")) {
        const k = Number(x.dataset.i);
        x.classList.toggle("dragging", k >= Math.min(start, i) && k <= Math.max(start, i));
      }
    },
    onpointerup: () => { if (start != null) { const s0 = start; start = null; pick(s0, i); } },
    onclick: (e) => { if (e.detail === 0) pick(i, i); }, // by keyboard: Enter or Space
  }, el("span", { class: "sb-bar-fill", style: `height:${Math.max(b.count ? 6 : 0, Math.round((b.count / top) * 100))}%` })));
  box.onpointerleave = () => { start = null; for (const x of box.querySelectorAll(".dragging")) x.classList.remove("dragging"); };
  box.replaceChildren(el("div", { class: "sb-bars-row" }, bars),
    el("div", { class: "sb-bars-axis muted small", "aria-hidden": "true" }, el("span", {}, num(r.min)), el("span", {}, num(r.max))));
}

/** The values of a facet with how many results each leaves: the other conditions hold, this
 *  facet's own is left out (`at`), so its counts are what each tick alone would give. */
async function loadFacet(p, all, s = main) {
  const d = facetOf(p, s);
  if (d && Facets.facetKind(p) === "range") return Facets.numeric(p) ? loadBars(p, d, s) : undefined;
  const box = d && d.querySelector(".sb-facet-values");
  if (!box) return;
  const geometry = p === Facets.GEOMETRY;
  // The first time the types are asked once, for the list; the measures then wait for it.
  const waits = geometry && !geometryTypes.has(s.c().id);
  if (geometry && !waits) loadMeasures(d, s);
  const mine = (s.asked.get(p.key) || 0) + 1;
  s.asked.set(p.key, mine);
  const sent = s.sent();
  const own = Facets.owned(sent, p);
  const at = own.length ? own[0] : null;
  const withMissing = { ...sent, where: [...sent.where.filter((_, i) => i !== at), { key: p.key, op: "missing" }] };
  box.setAttribute("aria-busy", "true");
  try {
    const [r, none] = await Promise.all([
      ask("values", sent, { key: p.key, at, q: d.dataset.q, limit: geometry ? TYPES : all ? 100 : FACET_VALUES })
        .catch((e) => { if (geometry) return { values: [], failed: e.message }; throw e; }),
      ask("results", withMissing, { limit: 1 }).catch(() => null),
    ]);
    if (s.asked.get(p.key) !== mine) return;
    box.removeAttribute("aria-busy");
    const find = d.querySelector(".sb-facet-q");
    if (find && (r.more || d.dataset.q)) find.hidden = false;
    const ticks = Facets.ticked(s.model(), p);
    const listed = new Map(r.values.map((x) => [String(x.value), x]));
    // A ticked value the list leaves out (past the first few, or narrowed away) stays shown.
    const rows = [...r.values.map((x) => [String(x.value), x.label || null, x.count]),
      ...[...ticks].filter(([v]) => v !== Facets.MISSING && !listed.has(v)).map(([v, label]) => [v, label, null])];
    // No geometry comes first: these are the resources that no map shows.
    if (none && none.count) rows[geometry ? "unshift" : "push"]([Facets.MISSING, null, none.count]);
    else if (geometry && ticks.has(Facets.MISSING)) rows.unshift([Facets.MISSING, null, none ? 0 : null]);
    const word = (v, label) => v === Facets.MISSING ? (geometry ? "no geometry" : "no value") : p.kind === "boolean" ? (v === "true" ? "yes" : "no") : label || (iriOk(v) ? short(v) : v);
    box.replaceChildren(...rows.map(([v, label, n]) => {
      const text = word(v, label);
      return el("label", { class: "sb-fv" + (v === Facets.MISSING && !geometry ? " muted" : "") },
        el("input", { type: "checkbox", checked: ticks.has(v), "aria-label": n == null ? text : `${text}, ${ui.fmtNum(n)} ${s.what()}`,
          onchange: (e) => {
            const now = Facets.ticked(s.model(), p);
            if (e.target.checked) now.set(v, label); else now.delete(v);
            Facets.setTicked(s.model(), p, now);
            markFacet(p, s);
            s.changed();
          } }),
        el("span", { class: "sb-fv-text", title: iriOk(v) ? v : null }, text),
        el("span", { class: "sb-fv-n", "aria-hidden": "true" }, n == null ? "" : ui.fmtNum(n)));
    }),
    ...(r.failed ? [el("p", { class: "muted small", role: "status" }, "The types are left out: " + r.failed)]
      : rows.length ? [] : [el("p", { class: "muted small" }, "No values here.")]),
    ...(r.more && !all ? [el("button", { type: "button", class: "btn-link small", onclick: () => loadFacet(p, true, s) }, "Show more")] : []));
  } catch (e) {
    if (s.asked.get(p.key) !== mine) return;
    box.removeAttribute("aria-busy");
    box.replaceChildren(el("p", { class: "error small" }, e.message));
  }
  if (waits && s.asked.get(p.key) === mine) loadMeasures(d, s);
}
/** Marks a facet as filtering, or not, and counts the filters, without drawing it again. */
function markFacet(p, s = main) {
  const d = facetOf(p, s);
  if (d) d.querySelector(".sb-facet-head").replaceChildren(p.title, dot(p, s));
  if (measure(p)) markFacet(Facets.GEOMETRY, s);
  s.marked();
}
/** Keeps the Filters (n) button in step without redrawing the facets. */
function facetsCount() {
  const c = classOf(model.class);
  const active = Facets.filters(c).filter((p) => Facets.owned(model, p).length).length + (model.area ? 1 : 0) + (model.near ? 1 : 0);
  const btn = document.getElementById("sb-filters-btn");
  if (btn) btn.textContent = active ? `Filters (${active})` : "Filters";
}

/** Takes the word at `input` away while condition `w` is typed; whether the search can ask it. */
function typed(c, w, input) {
  flag(input, "");
  return !complete(w) || takes(c, w);
}
/** Says at `input` that the value of `w` is no number, when it has to be one and isn't. */
function flagged(c, p, w, input) {
  const wrong = complete(w) && !takes(c, w);
  flag(input, wrong ? misread(p, w.op, w.value) : "");
  return wrong;
}

/** A new condition on property `key` (else the first one). */
function blank(c, key) {
  const p = propOf(c, key) || c.properties[0];
  return { key: p.key, op: opsOf(p)[0][0], value: "" };
}

/** One condition: [property] [operator] [value], with "or" and ×. `at` is the index of its
 *  place in model.where, left out when suggesting its values; `set` replaces it. */
function condition(c, w, wordText, at, set, remove, or, changed, alt) {
  const p = propOf(c, w.key) || c.properties[0];
  const word = el("span", { class: "sb-word" + (alt ? " sb-or" : "") }, wordText);
  const redo = () => { builder(); changed(); };
  const prop = el("select", { class: "sb-prop", "aria-label": "Property", onchange: (e) => { set(blank(c, e.target.value)); redo(); } },
    [...c.properties, ...(c.properties.includes(p) ? [] : [p])].map((q) => el("option", { value: q.key, selected: q.key === p.key, title: q.description || null }, q.title)));
  const op = el("select", { "aria-label": "Operator", onchange: (e) => { w.op = e.target.value; redo(); } },
    opsOf(p).map(([k, t, listed]) => el("option", { value: k, selected: k === w.op }, listed || t)));
  const orBtn = el("button", { class: "sb-x sb-or-btn", type: "button", title: "Add an alternative: either this or that",
    onclick: () => { or(); redo(); } }, "or");
  const del = el("button", { class: "sb-x", type: "button", "aria-label": "Remove this condition", title: "Remove",
    onclick: () => { remove(); redo(); } }, "×");
  let value = null;
  if (!NO_VALUE.has(w.op)) {
    if (p.kind === "reference" || p.kind === "iri") value = picker(c, p, w, at, changed, true);
    else if (p.kind === "date") {
      value = el("span", { class: "sb-dates", onkeydown: (e) => { if (e.key === "Enter") run(); } },
        dateBoxes(p, w.value, "Value", "sb-value", (v) => { w.value = v; changed(); }));
    } else if (w.op === "between") {
      const input = el("input", { type: "text", class: "sb-value", value: w.value || "", "aria-label": "Value", placeholder: p.kind === "year" ? "1900..1950" : Facets.measured(p) ? Facets.measured(p) + ".." : "10..20" });
      value = el("span", { class: "sb-pick" }, input);
      input.addEventListener("input", () => { w.value = input.value; if (typed(c, w, input)) changed(); });
      input.addEventListener("keydown", (e) => { if (e.key === "Enter" && !flagged(c, p, w, input)) run(); });
      input.addEventListener("change", () => flagged(c, p, w, input));
      if (w.value) flagged(c, p, w, input);
    } else value = picker(c, p, w, at, changed, false);
  }
  return el("div", { class: "sb-line sb-row" + (alt ? " sb-alt" : "") }, word, prop, op, value, orBtn, del);
}

/** A value, typed or picked from the values the property takes among the resources the
 *  other conditions find, with how many have each (/search/values). For a reference the
 *  pick is its IRI, shown by its label. */
function picker(c, p, w, at, changed, ref) {
  const wrap = el("span", { class: "sb-pick" });
  const list = el("div", { class: "top-search-list", role: "listbox", hidden: true });
  const input = el("input", { type: "search", class: "sb-value", value: ref ? (w.label || w.value || "") : (w.value || ""),
    placeholder: ref ? "type a name" : Facets.numeric(p) ? "number" : Facets.measured(p) || "text", "aria-label": "Value", autocomplete: "off",
    inputmode: Facets.numeric(p) ? "decimal" : null });
  let n = 0;
  let timer = null;
  const choose = (x) => {
    w.value = x.value;
    if (ref) w.label = x.label || undefined;
    input.value = ref ? (x.label || x.value) : x.value;
    list.hidden = true;
    flag(input, "");
    changed();
  };
  const suggest = async () => {
    const q = input.value.trim();
    if (ref && iriOk(q)) { list.hidden = true; return; }
    const mine = ++n;
    // The other complete conditions narrow the list; this one (`at`) is left out.
    const done = (x) => Array.isArray(x.any) ? x.any.every(done) : NO_VALUE.has(x.op) || String(x.value || "").trim() !== "";
    const kept = model.where.map((x, k) => [x, k]).filter(([x, k]) => k === at || done(x));
    const others = { class: model.class, where: kept.map(([x]) => x), show: [], area: Where.sent(model.area), near: sentNear() };
    try {
      const r = await ask("values", others, { key: p.key, at: kept.findIndex(([, k]) => k === at), q, limit: 12 });
      if (mine !== n || document.activeElement !== input) return;
      list.replaceChildren(...r.values.map((x) => el("a", { class: "top-search-item", href: "#", role: "option",
        onmousedown: (e) => e.preventDefault(), onclick: (e) => { e.preventDefault(); choose(x); } },
        el("span", { class: "top-search-label" }, x.label || (ref ? short(x.value) : x.value)),
        el("span", { class: "top-search-class" }, ui.fmtNum(x.count)))));
      if (!r.values.length) list.append(el("div", { class: "top-search-msg" }, "No such value"));
      else if (r.more) list.append(el("div", { class: "top-search-msg" }, "Type to narrow the list"));
      list.hidden = false;
    } catch (e) { list.hidden = true; }
  };
  input.addEventListener("input", () => {
    const q = input.value.trim();
    if (ref) { w.value = iriOk(q) ? q : ""; w.label = undefined; } else w.value = input.value;
    if (typed(c, w, input)) changed();
    clearTimeout(timer);
    timer = setTimeout(suggest, 150);
  });
  input.addEventListener("focus", () => { clearTimeout(timer); timer = setTimeout(suggest, 0); });
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      const first = list.querySelector(".top-search-item");
      if (ref && !list.hidden && first && !w.value) { e.preventDefault(); first.click(); } else { list.hidden = true; if (!flagged(c, p, w, input)) run(); }
    } else if (e.key === "Escape") list.hidden = true;
  });
  input.addEventListener("change", () => flagged(c, p, w, input));
  input.addEventListener("blur", () => setTimeout(() => { list.hidden = true; }, 150));
  wrap.append(input, list);
  if (w.value) flagged(c, p, w, input);
  return wrap;
}

// ---------- the results (#1267): Table or Cards, sorted, a page of 50 at a time ----------
/** Rows asked at a time; Show more asks the next ones (`offset`). */
const PAGE = 50;
/** The furthest the server pages (MAX_OFFSET in search.rs). */
const MAX_OFFSET = 1000000;
const VIEWS = [["table", "Table"], ["cards", "Cards"]];
let found = null; // { r: the first answer, rows: all rows shown, more, c, sent }
let sortFocus = null; // the control used to sort (a header's key, or "menu"), which keeps the focus
let sortBefore; // the sort before one by distance
let mapNow = null; // the Map view's map, while it is shown

/** Sorts by `sort`; `from` is the control that asked, a header's key or "menu". */
function sortBy(sort, from) {
  if (sort.distance && !(model.sort && model.sort.distance)) sortBefore = model.sort;
  model.sort = sort.key === "label" && !sort.desc ? undefined : sort;
  sortFocus = from; writeModel(); clearTimeout(timer); run();
}

async function run(more) {
  clearTimeout(timer);
  if (inMeaning()) return runMeaning();
  if (model.mode === "meaning" && meaning === null) return; // run again once the vectors are known
  const count = document.getElementById("sb-count");
  const box = document.getElementById("sb-results");
  if (!count || !box) return;
  const c = classOf(model.class);
  const mine = ++asked;
  const offset = more && found ? found.rows.length : 0;
  box.setAttribute("aria-busy", "true");
  if (!more) { count.className = "sb-count muted small"; count.textContent = "Searching…"; }
  const sent = sentModel();
  try {
    const r = await ask("results", sent, { limit: PAGE, offset: offset || null });
    if (mine !== asked) return; // a newer search is on its way
    box.removeAttribute("aria-busy");
    count.className = "sb-count";
    const total = c.count != null ? c.count : r.count;
    count.replaceChildren(el("b", {}, ui.fmtNum(r.count)), el("span", { class: "muted" }, ` of ${ui.fmtNum(total)} ${c.title}`));
    found = more && found ? { ...found, rows: [...found.rows, ...r.rows], more: r.more } : { r, rows: r.rows, more: r.more, c, sent };
    results();
    if (more) box.querySelectorAll(".sb-row-first")[offset]?.focus();
  } catch (e) {
    if (mine !== asked) return;
    box.removeAttribute("aria-busy");
    if (more) { ui.toast(e.message, "bad"); return; }
    count.textContent = "";
    found = null;
    const gone = Where.gone(e, model.area);
    const nearTitle = model.near && (classOf(model.near.class) || { title: short(model.near.class) }).title;
    const notNear = Near.wrong(e, model.near, nearTitle);
    box.replaceChildren(el("p", { class: "error sb-none", role: "alert" },
      gone ? `${Where.place(model.area)} has no geometry to search by: it may be gone, or you may not read it.`
        : notNear ? notNear
        // The server's own words repeat the whole geometry.
        : /^area: not a WKT geometry/.test(e.message) ? "The server cannot read the geometry given under Where: check its coordinates and its CRS." : e.message, " ",
      gone ? [el("button", { class: "btn small", type: "button", onclick: () => { model.area = undefined; draw(); changed(); } }, "Search anywhere"), " "] : null,
      notNear ? [el("button", { class: "btn small", type: "button", onclick: () => { model.near = undefined; draw(); changed(); } }, `Not near ${Near.one(Near.lower(nearTitle))}`), " "] : null,
      // Of very many results, the nearest take longer to find than the first by name.
      sent.sort && sent.sort.distance && e.status === 503
        ? ["Sorting by distance takes longer: choose a smaller distance or area. ",
          el("button", { class: "btn small", type: "button", onclick: () => sortBy(Sort.NAME) }, "Sort by name"), " "] : null,
      el("button", { class: "btn small", type: "button", onclick: () => run() }, "Retry")));
  }
}

/** The results card: the view switch and Columns (n), the rows in the chosen view, and the
 *  paging line. */
function results() {
  const box = document.getElementById("sb-results");
  if (!box || !found) return;
  const { r, rows, c, sent } = found;
  // The Columns list stays as it is, open and with the focus, while its ticks are searched (#2269).
  const old = box.querySelector(".sb-columns");
  const columns = old && old.open && old.dataset.class === c.id
    ? { top: old.lastElementChild.scrollTop, key: old.contains(document.activeElement) ? document.activeElement.value || "" : null } : null;
  const views = c.geometry && c.map ? [...VIEWS, ["map", "Map"]] : VIEWS;
  const view = views.some(([v]) => v === model.view) ? model.view : "table";
  if (view !== "map") dropMap();
  const tools = el("div", { class: "sb-toolbar" },
    el("div", { class: "sb-views", role: "radiogroup", "aria-label": "Show the results as" },
      views.map(([v, title]) => el("button", { type: "button", role: "radio", class: "sb-view", "aria-checked": String(v === view),
        onclick: () => { model.view = v === "table" ? undefined : v; writeModel(); results(); box.querySelector(".sb-view[aria-checked=true]")?.focus(); } }, title))),
    columnsMenu(c),
    sortMenu(r, c),
    el("span", { class: "grow" }),
    c.geometry && c.map ? mapPageLink(c) : null,
    el("button", { class: "btn small", type: "button", id: "sb-save", "aria-expanded": "false", "aria-controls": "sb-save-form",
      onclick: (e) => toggleSaveForm(e.currentTarget) }, "Save search"),
    el("button", { class: "btn small", type: "button", onclick: copyLink }, "Copy link"),
    menu("sb-download", "Download",
      el("button", { type: "button", role: "menuitem", onclick: downloadCsv,
        title: `The matching ${c.title} with the shown columns, up to ${ui.fmtNum(CSV_ROWS)} rows` }, "CSV")),
    menu("sb-sparql-menu", "SPARQL",
      el("button", { type: "button", role: "menuitem", onclick: openInQuery, title: "Open the SPARQL on the Query page" }, "Open in Query"),
      el("div", { class: "sb-sparql" },
        el("div", { class: "sb-sparql-head" }, el("span", { class: "small muted" }, "The SPARQL of this search"), ui.copyButton(r.sparql || "", "SPARQL")),
        el("pre", { id: "sb-sparql" }, r.sparql || ""))));
  const saveForm = el("form", { class: "sb-save-form", id: "sb-save-form", hidden: true, onsubmit: (e) => { e.preventDefault(); saveSearch(e.currentTarget); } },
    el("label", {}, "Name ", el("input", { type: "text", name: "name", required: true, maxlength: 120, autocomplete: "off",
      onkeydown: (e) => { if (e.key === "Escape") { e.preventDefault(); toggleSaveForm(document.getElementById("sb-save"), false); } } })),
    el("button", { class: "btn small primary", type: "submit" }, "Save"),
    el("button", { class: "btn small", type: "button", onclick: () => toggleSaveForm(document.getElementById("sb-save"), false) }, "Cancel"));
  const none = el("p", { class: "muted sb-none" }, sent.where.length || sent.q || sent.area || sent.near
    ? `No ${c.title} matches. Remove a condition above to see more.`
    : elsewhere([c], shown.ds) || `There is no ${c.title} to show.`);
  // Nothing of the other class to be near is another thing than nothing near it.
  if (!rows.length && sent.near) countNear().then((n) => {
    const other = n === 0 && model.near && classOf(model.near.class);
    if (other) none.textContent = `No ${other.title} matches its own filters, so no ${c.title} is near one. Change them under Where.`;
  });
  const body = view === "map" ? mapView(rows, c, none) : !rows.length ? none : view === "cards" ? cards(r, rows) : table(r, rows, c);
  const shownTo = rows.length;
  const foot = rows.length ? el("div", { class: "sb-foot" },
    el("span", { class: "muted small" }, `1–${ui.fmtNum(shownTo)} of ${ui.fmtNum(r.count)}`),
    found.more && shownTo < MAX_OFFSET
      ? el("button", { type: "button", class: "btn small", id: "sb-more", onclick: () => run(true) }, `Show ${Math.min(PAGE, r.count - shownTo)} more`)
      : found.more ? el("span", { class: "muted small" }, "The search pages no further: narrow it to see the rest, or download it.") : null) : null;
  if (body.parentNode === box) {
    // The map stays where it is: taking it out of the page would lose the focus in it.
    for (const x of [...box.children]) if (x !== body) x.remove();
    body.before(tools, saveForm);
    if (foot) body.after(foot);
  } else box.replaceChildren(tools, saveForm, body, ...(foot ? [foot] : []));
  if (columns) {
    const now = box.querySelector(".sb-columns");
    now.open = true;
    now.lastElementChild.scrollTop = columns.top;
    if (columns.key != null) ([...now.querySelectorAll("input")].find((x) => x.value === columns.key) || now.firstElementChild).focus();
  }
  if (sortFocus === "menu") { document.getElementById("sb-sort").focus(); sortFocus = null; }
  if (sortFocus) {
    [...box.querySelectorAll("thead th")].find((th) => th.dataset.key === sortFocus)?.querySelector(".sb-sort")?.focus();
    sortFocus = null;
  }
}

/** Sort: the name, a shown property with one value a result, or the nearest first. */
function sortMenu(r, c) {
  const list = Sort.choices(model, r.columns.filter((col) => propOf(c, col.key)?.single));
  const select = el("select", { id: "sb-sort", "aria-label": "Sort", onchange: () => sortBy(list[select.selectedIndex].sort, "menu") },
    list.map((x) => el("option", { selected: x.on }, x.title)));
  return el("label", { class: "small sb-sortby" }, "Sort ", select);
}

/** Columns (n): the properties shown beside each result (the model's `show`). */
function columnsMenu(c) {
  const props = c.properties.filter((p) => p.kind !== "geometry" && p.kind !== "object");
  const show = model.show || [];
  const list = el("details", { class: "sb-columns", "data-class": c.id },
    el("summary", { class: "btn small" }, `Columns (${show.length})`),
    el("div", { class: "sb-columns-list", role: "group", "aria-label": "Columns" },
      props.length ? props.map((p) => el("label", { class: "sb-fv" },
        el("input", { type: "checkbox", value: p.key, checked: show.includes(p.key), onchange: (e) => {
          // As they are now: another tick may have come since this list was drawn.
          const show = model.show || [];
          model.show = e.target.checked ? [...show.filter((k) => k !== p.key), p.key] : show.filter((k) => k !== p.key);
          changed();
        } }), el("span", {}, p.title))) : el("p", { class: "muted small" }, "No properties to show.")));
  list.addEventListener("keydown", (e) => { if (e.key === "Escape" && list.open) { list.open = false; list.firstElementChild.focus(); } });
  return list;
}

/** A value of a result: a resource links to its describe page; several are listed, the first
 *  10 and how many more. */
function values(v, more) {
  const vals = v == null ? [] : Array.isArray(v) ? v : [v];
  if (!vals.length) return null;
  const one = (x) => x && typeof x === "object"
    ? el("a", { href: x.describe, title: x.iri }, x.label || short(x.iri))
    : typeof x === "boolean" ? (x ? "yes" : "no") : String(x);
  const parts = vals.flatMap((x, i) => (i ? [", ", one(x)] : [one(x)]));
  if (more) parts.push(el("span", { class: "muted small" }, ` and ${ui.fmtNum(more)} more`));
  return parts;
}
const exploreLink = (row) => el("a", { href: ui.ctx.link("explore", shown.ds, "iri=" + encodeURIComponent(row.iri)), "data-route": true,
  title: "Walk the graph from " + (row.label || row.iri) }, "Explore");
const nameLink = (row, cls) => el("a", { class: cls, href: row.describe, title: row.iri }, row.label || short(row.iri));

// ---------- the Map view (#1288) ----------
const base = () => ui.ctx.base;
const mapLink = (row) => el("a", { href: ui.ctx.link("map", shown.ds, "feature=" + encodeURIComponent(row.iri)), "data-route": true,
  title: "Show " + (row.label || row.iri) + " on the Map page" }, "Map");
/** `fetch` as the caller, like the page's other requests (#1821), so that the map draws
 *  the results of a dataset closed to anonymous callers too. */
function withKey(url, opts = {}) {
  return ui.fetch(url, { ...opts, headers: { ...opts.headers, ...ui.requestHeaders(url) } });
}
/** What the Map page has, once per dataset: `path`'s JSON, or null, which is asked again. */
const mapFacts = new Map();
function fact(ds, path, init) {
  const key = ds + "\u0000" + path + "\u0000" + ((init && init.body) || "");
  if (!mapFacts.has(key)) {
    // With the caller's key, like the page's other requests (#1821).
    mapFacts.set(key, withKey(base() + "/" + encodeURIComponent(ds) + path, init).then((r) => (r.ok ? r.json() : null)).catch(() => null)
      .then((found) => { if (!found) mapFacts.delete(key); return found; }));
  }
  return mapFacts.get(key);
}
/** The Map page's layers that show the class `c`: its own, else those of the other classes its
 *  instances have, as the map leaves a class out whose features it draws under narrower ones
 *  (#1728). Gives `{layers, all, own}`, or null when the server does not say. */
async function mapLayers(ds, c) {
  const style = await fact(ds, "/tiles/style.json");
  const all = style && style.metadata && style.metadata["tripletrail:collections"];
  if (!all) return null;
  const own = all.find((l) => l.class === c.class);
  if (own) return { layers: [own], all, own: true };
  const query = SearchMap.typesQuery(c.class);
  const found = query && await fact(ds, "/sparql", { method: "POST", body: query,
    headers: { "Content-Type": "application/sparql-query", Accept: "application/sparql-results+json" } });
  if (!found) return null;
  const types = new Set(found.results.bindings.map((b) => b.type.value));
  return { layers: all.filter((l) => types.has(l.class)), all, own: false };
}

/** Open on the Map page: only the layers that show the class, with the conditions the Map
 *  page's filters can say; the others are named beside it. */
function mapPageLink(c) {
  const ds = shown.ds;
  const sent = sentModel();
  const area = model.area && model.area.label;
  const near = model.near && nearSaid();
  const note = el("span", { class: "muted small sb-map-left", id: "sb-map-left" });
  // The note is the link's description, read out with it (#1380).
  const a = el("a", { class: "btn small", id: "sb-map-page", href: ui.ctx.link("map", ds), "data-route": true, "aria-describedby": "sb-map-left" }, "Open on the Map page");
  mapLayers(ds, c).then(async (on) => {
    // Without an answer the link opens the Map page as it is.
    if (!on) return;
    const as = on.own ? "" : SearchMap.layersNote(c.title, on.layers.map((l) => l.title || l.id));
    if (!on.layers.length) { a.remove(); note.textContent = as; return; }
    // The facets tell what each layer can filter by.
    const layers = await Promise.all(on.layers.map(async (l) => ({ id: l.id,
      facets: (sent.where || []).length ? ((await fact(ds, "/tiles/facets/" + encodeURIComponent(l.id))) || {}).facets : [] })));
    const { query, left } = SearchMap.mapQuery({ ...sent, areaLabel: area, nearSaid: near }, layers, on.all.map((l) => l.id));
    a.href = ui.ctx.link("map", ds, query);
    note.textContent = [as, SearchMap.leftNote(left)].filter(Boolean).join(" ");
  });
  return el("span", { class: "sb-map-to" }, note, a);
}

/** Takes the Map view's map away, with its tools. */
function dropMap() {
  if (mapNow && mapNow.api) mapNow.api.map.remove();
  mapNow = null;
}

/** The Map view: the results listed beside a map of them; hovering one lights up the other. The
 *  map stays while the results change, so that an area can be drawn on it, or its view searched
 *  (#1670); it goes to the new results unless the map itself asked for them. */
function mapView(rows, c, none) {
  const key = shown.ds + "\u0000" + c.map;
  if (mapNow && mapNow.key === key && mapNow.root.isConnected) { mapNow.update(rows, none); return mapNow.root; }
  dropMap();
  const list = el("ol", { class: "sb-maplist", "aria-label": c.title + " on the map" });
  const empty = el("div", {});
  const canvas = el("div", { class: "sb-map", role: "region", "aria-label": "Map of the results" });
  const status = el("p", { class: "muted small sb-map-status", "aria-live": "polite" }, "Drawing the results…");
  const lit = (i) => { for (const li of list.children) li.classList.toggle("sb-lit", Number(li.dataset.i) === i); };
  const light = (i) => me.api && me.api.highlight(i);
  const fill = (now, message) => {
    list.replaceChildren(...now.map((row, i) => el("li", { "data-i": i, onmouseenter: () => light(i), onmouseleave: () => light(-1),
      onfocusin: () => light(i), onfocusout: () => light(-1) }, nameLink(row, "sb-row-first"),
      away(row) ? el("span", { class: "muted small" }, " " + away(row)) : null)));
    list.hidden = !now.length;
    empty.replaceChildren(...(now.length ? [] : [message]));
  };
  const drawn = () => {
    canvas.dataset.drawn = String(me.api.drawn());
    const missing = me.api.missing();
    status.textContent = missing ? `${ui.fmtNum(missing)} of these have no geometry to draw.` : "";
  };
  /** An area the map gives: the search takes it, and the map stays where it is. */
  const setArea = (area) => { me.stay = true; model.area = area; whereNow(); changed(); };
  const searchView = () => { me.followed = me.api.view(); setArea(me.followed); };
  const follow = el("input", { type: "checkbox", id: "sb-map-follow", onchange: () => { me.setFollow(follow.checked); if (me.follow) searchView(); } });
  const bar = el("div", { class: "sb-mapbar", hidden: true },
    el("button", { type: "button", class: "btn small", id: "sb-map-here", onclick: () => setArea(me.api.view()) }, "Search in this view"),
    el("label", { class: "sb-fv" }, follow, "Search as I move the map"),
    el("p", { class: "muted small" }, "Draw an area with the map's tools, or give a place, a point or a geometry under Where, which needs no pointer."));
  const root = el("div", { class: "sb-mapview" }, el("div", {}, empty, list), el("div", { class: "sb-mapside" }, bar, canvas, status));
  const me = mapNow = { key, root, api: null, rows, stay: false, follow: false, followed: null,
    setFollow(on) { me.follow = follow.checked = on; if (me.api) me.api.refresh(); },
    async update(now, message) {
      const go = !me.stay && !me.follow;
      me.stay = false;
      me.rows = now;
      fill(now, message);
      if (me.api && await me.api.update(now, go)) drawn();
    } };
  fill(rows, none);
  const accent = getComputedStyle(document.documentElement).getPropertyValue("--brand").trim();
  SearchMap.show(canvas, { get: withKey, base: base(), vendor: ui.ctx.vendor("maplibre/"), ds: shown.ds, collection: c.map, rows, accent, hover: lit,
    open: (i) => { location.href = me.rows[i].describe; },
    moving: () => { if (me.follow) clearTimeout(timer); }, moved: () => { if (me.follow) searchView(); },
    tools: (map) => MapTools.panel({ map, ui, icon, id: "sb-map-tools", areaOnly: true, pref: Where.next,
      // The view itself is not outlined while it is the area.
      getArea: () => { const a = Where.toTools(model.area, SearchMap.boxWkt); return a && { ...a, hidden: me.follow }; },
      setArea: (made) => setArea(Where.fromTools(made, model.area, SearchMap.boxWkt)) }) }).then((m) => {
    if (mapNow !== me || !canvas.isConnected) { m && m.map.remove(); return; }
    if (!m) { status.textContent = "The map cannot be drawn in this browser."; return; }
    me.api = m;
    bar.hidden = false;
    drawn();
    if (me.rows !== rows) m.update(me.rows, true).then((ok) => { if (ok) drawn(); });
  });
  return root;
}

/** The table: a click on a header sorts by it (the model's `sort`), again the other way. Only
 *  the name and properties with one value a result (sh:maxCount 1) sort. */
function table(r, rows, c) {
  const sort = model.sort || Sort.NAME;
  // The rows have a distance when they were sorted by it: the last column, as in the CSV.
  const far = found.sent.sort && found.sent.sort.distance;
  const sorting = (by, on, title, num) => {
    const id = by.key || "distance";
    return el("th", { scope: "col", class: num ? "num" : null, "data-key": id, "aria-sort": on ? (sort.desc ? "descending" : "ascending") : "none" },
      el("button", { type: "button", class: "sb-sort", title: "Sort by " + title, onclick: () => sortBy({ ...by, desc: on && !sort.desc }, id) },
        title, el("span", { class: "sb-sort-mark", "aria-hidden": "true" }, on ? (sort.desc ? " ▼" : " ▲") : "")));
  };
  const header = (key, title, num) => {
    const p = key === "label" ? null : propOf(c, key);
    if (key !== "label" && !(p && p.single)) return el("th", { scope: "col", class: num ? "num" : null }, title);
    return sorting({ key }, sort.key === key, title, num);
  };
  return el("div", { class: "sb-table" }, el("table", { class: "grid" },
    el("thead", {}, el("tr", {}, header("label", r.title), r.columns.map((col) => header(col.key, col.title, Facets.numeric(col))),
      far ? sorting({ distance: far }, sort.distance === far, "Distance", true) : null,
      el("th", { scope: "col" }, "Open in"))),
    el("tbody", {}, rows.map((row) => el("tr", {},
      el("th", { scope: "row", class: "sb-name" }, el("span", { class: "name" }, nameLink(row, "sb-row-first"), ui.copyButton(row.iri))),
      r.columns.map((col) => {
        const v = values(row.values[col.key], row.moreValues && row.moreValues[col.key]);
        const single = !Array.isArray(row.values[col.key]);
        return v ? el("td", { class: Facets.numeric(col) && single ? "num" : null }, v) : el("td", { class: "muted" }, "–");
      }),
      far ? el("td", { class: "num" }, away(row)) : null,
      el("td", { class: "sb-open" }, c.geometry ? [mapLink(row), " · "] : null, exploreLink(row)))))));
}

/** How far a result is from the area or the other class it was sorted by, or null. */
const away = (row) => (row.distance == null ? null : Sort.distance(row.distance));

/** Cards: the label, the class and the shown values of each result. */
function cards(r, rows) {
  return el("ul", { class: "sb-cards" }, rows.map((row) => el("li", { class: "sb-cardx" },
    el("h3", {}, nameLink(row, "sb-row-first")),
    el("p", { class: "muted small" }, r.title),
    r.columns.length || away(row) ? el("dl", {}, r.columns.flatMap((col) => {
      const v = values(row.values[col.key], row.moreValues && row.moreValues[col.key]);
      return v ? [el("dt", {}, col.title), el("dd", {}, v)] : [];
    }), away(row) ? [el("dt", {}, "Distance"), el("dd", {}, away(row))] : null) : null,
    el("p", { class: "small" }, exploreLink(row)))));
}
const short = (iri) => { const n = iri.replace(/^.*[/#](?=[^/#]+$)/, ""); try { return decodeURIComponent(n); } catch (e) { return n; } };

// ---------- Find similar (#219, #236) ----------
// The resources whose vector (a `tt:vector` property) is nearest a text or a resource, from
// /{ds}/search/similar. A text is turned into a vector in this browser by the user's own AI
// service (the one set up for the Workbench's AI tab), so the key never reaches the server.
const MODELS_KEY = "tripletrail-ui_embedding-models";
const savedModels = () => { try { return JSON.parse(localStorage.getItem(MODELS_KEY) || "{}") || {}; } catch (e) { return {}; } };
const saveModel = (id, model) => { try { localStorage.setItem(MODELS_KEY, JSON.stringify({ ...savedModels(), [id]: model })); } catch (e) { /* asked again next time */ } };

/** The vector properties of the dataset (from its search), `null` until they are known. */
let meaning = null;
const inMeaning = () => model.mode === "meaning" && !!(meaning && meaning.props.length);

/** The Words · Meaning switch and its settings, shown when the dataset has a property with
 *  `tt:vector` values (#1269). */
async function similar(ds) {
  let props = [];
  try {
    // From the dataset's own search (#1354), so the tools app has it too: what the caller
    // may read, without the server's profile under /$/.
    const r = await ui.api("GET", "/" + encodeURIComponent(ds) + "/search/vectors");
    props = (r.properties || []).map((p) => ({ iri: p.property, label: p.label || short(p.property), count: p.count }));
  } catch (e) { /* nothing to read: no Meaning */ }
  if (!shown || shown.ds !== ds) return;
  const services = AI && props.length ? AI.connections() : [];
  const property = el("select", { id: "sb-meaning-property", "aria-label": "Vector property" }, props.map((p) => el("option", { value: p.iri, title: p.iri }, p.label)));
  const service = el("select", { id: "sb-meaning-service", "aria-label": "AI service for the text's vector" },
    services.length ? services.map((c) => el("option", { value: c.id }, c.label)) : el("option", { value: "" }, "No AI service set up"));
  const current = services.length ? AI.connection() : null;
  if (current) service.value = current.id;
  const embModel = el("input", { class: "sb-value", id: "sb-meaning-model", "aria-label": "Embedding model", placeholder: "Embedding model" });
  const fillModel = () => {
    const c = services.find((x) => x.id === service.value);
    embModel.value = c ? savedModels()[c.id] || AI.embeddingModel(c) : "";
    embModel.disabled = !c;
  };
  service.addEventListener("change", fillModel);
  fillModel();
  meaning = { props, property, service, embModel, services, AI };
  const sw = document.getElementById("sb-mode");
  const settings = document.getElementById("sb-meaning-set");
  if (!props.length) {
    // A link by meaning, to a dataset without vectors: by words.
    if (model.mode) { model.mode = undefined; writeModel(); run(); }
    return;
  }
  settings.querySelector(".sb-meaning-body").replaceChildren(
    el("p", { class: "muted small" }, "Meaning finds the resources whose vector is nearest your text or a resource's IRI. A text becomes a vector in this browser, by your AI service with your key; the server is given only the numbers."),
    el("label", {}, "Vectors in ", property),
    el("label", {}, "AI service ", service),
    el("label", {}, "Embedding model ", embModel),
    // The AI services are set up in the admin UI's Workbench: a link only where it is served.
    services.length || !ui.ctx.link("workbench") ? null : el("a", { class: "small", href: ui.ctx.link("workbench"), "data-route": "" }, "Set up an AI service"));
  sw.hidden = false;
  settings.hidden = false;
  mode();
  if (model.mode === "meaning") run();
}

/** Shows the mode: the switch, the box's words, and the filters, which Meaning leaves aside. */
function mode() {
  const on = inMeaning();
  for (const b of document.querySelectorAll("#sb-mode [role=radio]")) b.setAttribute("aria-checked", String((b.dataset.mode === "meaning") === on));
  const q = document.getElementById("sb-q");
  const c = classOf(model.class);
  const words = on ? "Describe what you look for, or give an IRI, then press Enter" : "Search " + c.title + " by name";
  q.placeholder = words;
  q.setAttribute("aria-label", on ? "Search by meaning: a text or an IRI" : words);
  const facetsBox = document.getElementById("sb-facets");
  facetsBox.classList.toggle("sb-off", on);
  facetsBox.inert = on;
  document.getElementById("sb-facets-note").hidden = !on;
  document.getElementById("sb-tabs").classList.toggle("sb-off", on);
}
function setMode(m) {
  model.mode = m === "meaning" ? "meaning" : undefined;
  writeModel();
  mode();
  clearTimeout(timer);
  run();
  if (!inMeaning()) refreshFacets();
}

/** The nearest resources by meaning, in the results card. */
async function runMeaning() {
  const count = document.getElementById("sb-count");
  const box = document.getElementById("sb-results");
  const q = (model.q || "").trim();
  found = null;
  const mine = ++asked;
  if (!q) {
    count.textContent = "";
    box.removeAttribute("aria-busy");
    box.replaceChildren(el("p", { class: "muted sb-none" }, "Type what you are looking for, or paste a resource's IRI, and press Enter."));
    return;
  }
  const { property, service, embModel, services, AI } = meaning;
  const ds = shown.ds;
  box.setAttribute("aria-busy", "true");
  count.className = "sb-count muted small";
  const params = { property: property.value, k: 20 };
  try {
    if (iriOk(q)) params.iri = q;
    else {
      const c = services.find((x) => x.id === service.value);
      if (!c) throw new Error("Set up an AI service (Workbench, AI tab, “Key and model…”) to search by meaning, or give a resource's IRI.");
      if (!embModel.value.trim()) throw new Error("Name the service's embedding model, the one that made the dataset's vectors, under the settings next to Meaning.");
      saveModel(c.id, embModel.value.trim());
      count.textContent = "Asking " + c.label + " for the text's vector…";
      params.vector = JSON.stringify(await AI.embed(c, embModel.value.trim(), q));
      if (mine !== asked) return;
    }
    count.textContent = "Searching…";
    // A form: a vector of hundreds of numbers is too long for a URL behind most proxies.
    const r = await ui.api("POST", "/" + encodeURIComponent(ds) + "/search/similar", { form: params });
    if (mine !== asked) return;
    box.removeAttribute("aria-busy");
    count.className = "sb-count";
    count.replaceChildren(el("b", {}, ui.fmtNum(r.results.length)), el("span", { class: "muted" }, " nearest by meaning"));
    box.replaceChildren(r.results.length ? el("div", { class: "sb-table" }, el("table", { class: "grid" },
      el("thead", {}, el("tr", {}, el("th", { scope: "col" }, "Resource"), el("th", { scope: "col", class: "num" }, "Similarity"), el("th", { scope: "col" }, "Open in"))),
      el("tbody", {}, r.results.map((x) => {
        const row = { iri: x.iri, label: labelOf(x.iri, x.description) || short(x.iri), describe: "/" + encodeURIComponent(ds) + "/describe?iri=" + encodeURIComponent(x.iri) };
        return el("tr", {},
          el("th", { scope: "row", class: "sb-name" }, el("span", { class: "name" }, nameLink(row, "sb-row-first"), ui.copyButton(x.iri))),
          el("td", { class: "num" }, x.score.toFixed(3)),
          el("td", { class: "sb-open" }, exploreLink(row)));
      }))))
      : el("p", { class: "muted sb-none" }, "Nothing found: is the property's vector as long as the model's?"));
  } catch (e) {
    if (mine !== asked) return;
    box.removeAttribute("aria-busy");
    count.textContent = "";
    box.replaceChildren(el("p", { class: "error sb-none", role: "alert" }, e.message));
  }
}

/** The label of `iri` in its JSON-LD description, if it has one. */
function labelOf(iri, doc) {
  const nodes = Array.isArray(doc) ? doc : doc && Array.isArray(doc["@graph"]) ? doc["@graph"] : [doc];
  const node = nodes.find((n) => n && n["@id"] === iri);
  if (!node) return null;
  for (const key of Object.keys(node)) {
    if (!/[/#](label|prefLabel|name|title)$/.test(key)) continue;
    const v = [].concat(node[key])[0];
    const s = v && typeof v === "object" ? v["@value"] : v;
    if (typeof s === "string" && s) return s;
  }
  return null;
}

/** A small menu: a button that opens a list of actions below it, closed by Escape or a
 *  click elsewhere. */
function menu(id, title, ...items) {
  const d = el("details", { class: "sb-menu", id },
    el("summary", { class: "btn small", "aria-haspopup": "true" }, title, " ▾"),
    el("div", { class: "sb-menu-list", role: "menu", "aria-label": title }, ...items));
  d.addEventListener("keydown", (e) => { if (e.key === "Escape" && d.open) { d.open = false; d.querySelector("summary").focus(); } });
  d.addEventListener("focusout", (e) => { if (d.open && !d.contains(e.relatedTarget)) d.open = false; });
  d.addEventListener("toggle", () => { if (d.open) keepInside(d); });
  return d;
}

/** Moves an open menu inside the results, which cut off what sticks out of them: it opens to the
 *  left of its button, and there is no room when the button starts a line (#1788). */
function keepInside(d) {
  const list = d.querySelector(".sb-menu-list");
  list.style.left = list.style.right = list.style.maxWidth = "";
  const room = (d.closest("#sb-results") || document.documentElement).getBoundingClientRect();
  if (list.offsetWidth > room.width) list.style.maxWidth = room.width + "px";
  const at = list.getBoundingClientRect();
  const left = Math.max(room.left, Math.min(at.left, room.right - at.width));
  if (Math.abs(left - at.left) < 1) return;
  list.style.left = left - d.getBoundingClientRect().left + "px";
  list.style.right = "auto";
}

// ---------- saved searches: a name for the link, per dataset, in this browser ----------
const SAVED_KEY = "tripletrail-saved-searches";
/** { dataset: [{ name, m }] } from local storage; a broken entry reads as none. */
function savedAll() {
  try {
    const all = JSON.parse(localStorage.getItem(SAVED_KEY) || "{}");
    return all && typeof all === "object" && !Array.isArray(all) ? all : {};
  } catch (e) { return {}; }
}
const savedOf = (ds) => (Array.isArray(savedAll()[ds]) ? savedAll()[ds] : [])
  .filter((x) => x && typeof x.name === "string" && x.m && typeof x.m.class === "string");
function setSaved(ds, list) {
  const all = savedAll();
  if (list.length) all[ds] = list; else delete all[ds];
  try { localStorage.setItem(SAVED_KEY, JSON.stringify(all)); return true; }
  catch (e) { ui.toast("The browser did not keep it: its storage is full or turned off.", "bad"); return false; }
}
/** The name a new saved search is offered: the class, and the words searched for. */
function suggestedName() {
  const c = classOf(model.class);
  const n = sentModel().where.length;
  return [c.title, model.q ? `"${model.q.trim()}"` : null, model.area ? Where.sentence(model.area) : null, model.near ? nearSaid() : null, n ? `${n} condition${n > 1 ? "s" : ""}` : null].filter(Boolean).join(", ");
}
function toggleSaveForm(button, open) {
  const form = document.getElementById("sb-save-form");
  if (!form || !button) return;
  const show = open ?? form.hidden;
  form.hidden = !show;
  button.setAttribute("aria-expanded", String(show));
  if (show) { const input = form.elements.name; input.value = suggestedName(); input.select(); input.focus(); }
  else button.focus();
}
function saveSearch(form) {
  const name = form.elements.name.value.trim();
  if (!name) return;
  const { view, ...m } = model;
  const kept = { name, m: JSON.parse(JSON.stringify({ ...m, view })) };
  const list = savedOf(shown.ds).filter((x) => x.name !== name);
  if (!setSaved(shown.ds, [...list, kept])) return;
  toggleSaveForm(document.getElementById("sb-save"), false);
  savedMenu();
  ui.toast(`Saved "${name}"`);
}
/** Opens a saved search: its link, as if it had been followed. */
function openSaved(x) {
  const c = classOf(x.m.class);
  if (!c) { ui.toast(`"${x.name}" searches ${x.m.class}, which this dataset has no more.`, "bad"); return; }
  model = { class: c.id, where: Array.isArray(x.m.where) ? x.m.where : [], show: Array.isArray(x.m.show) ? x.m.show : [],
    area: Where.read(x.m.area), near: readNear(x.m.near), q: x.m.q, sort: Sort.read(x.m.sort), view: x.m.view };
  openFacets = null;
  document.getElementById("sb-q").value = model.q || "";
  writeModel();
  draw();
  clearTimeout(timer);
  run();
  refreshFacets();
}
/** Saved (n): each saved search of the dataset to open, rename or remove. */
function savedMenu() {
  const box = document.getElementById("sb-saved");
  if (!box) return;
  const list = savedOf(shown.ds);
  if (!list.length) { box.replaceChildren(); return; }
  const wasOpen = box.querySelector("details")?.open;
  const item = (x, i) => {
    const li = el("li", { class: "sb-saved-item" });
    const show = () => li.replaceChildren(
      el("button", { type: "button", class: "sb-saved-open", role: "menuitem", onclick: () => { box.querySelector("details").open = false; openSaved(x); } }, x.name),
      el("button", { type: "button", class: "btn small", "aria-label": `Rename ${x.name}`, onclick: rename }, "Rename"),
      el("button", { type: "button", class: "btn small", "aria-label": `Remove ${x.name}`, onclick: () => {
        setSaved(shown.ds, savedOf(shown.ds).filter((_, j) => j !== i));
        savedMenu();
        ui.toast(`Removed "${x.name}"`);
        document.querySelector("#sb-saved summary")?.focus();
      } }, "Remove"));
    function rename() {
      const input = el("input", { type: "text", value: x.name, maxlength: 120, "aria-label": `New name for ${x.name}`, autocomplete: "off" });
      const done = (keep) => {
        const name = input.value.trim();
        if (keep && name && name !== x.name) {
          const now = savedOf(shown.ds);
          now[i] = { ...now[i], name };
          setSaved(shown.ds, now.filter((y, j) => j === i || y.name !== name));
          savedMenu();
          document.querySelector("#sb-saved .sb-saved-open")?.focus();
        } else { show(); li.querySelector(".sb-saved-open").focus(); }
      };
      input.addEventListener("keydown", (e) => {
        if (e.key === "Enter") { e.preventDefault(); done(true); }
        if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); done(false); }
      });
      li.replaceChildren(input,
        el("button", { type: "button", class: "btn small primary", onclick: () => done(true) }, "Keep"),
        el("button", { type: "button", class: "btn small", onclick: () => done(false) }, "Cancel"));
      input.select();
      input.focus();
    }
    show();
    return li;
  };
  const d = el("details", { class: "sb-menu" },
    el("summary", { class: "sb-tab", "aria-haspopup": "true" }, `Saved (${list.length})`, " ▾"),
    el("ul", { class: "sb-menu-list sb-saved-list", role: "menu", "aria-label": "Saved searches" }, list.map(item)));
  d.open = !!wasOpen;
  d.addEventListener("keydown", (e) => { if (e.key === "Escape" && d.open) { d.open = false; d.querySelector("summary").focus(); } });
  box.replaceChildren(d);
}

/** The most rows the server puts in a CSV. */
const CSV_ROWS = 10000;
/** The search as CSV: the matching rows with the shown columns (`f=csv`), and a word when there
 *  are more than a file holds (#1789). */
async function downloadCsv() {
  let text;
  const matches = found ? found.r.count : 0;
  try { text = await ask("results", sentModel(), { f: "csv", limit: CSV_ROWS }); } catch (e) { ui.toast(e.message, "bad"); return; }
  const c = classOf(model.class);
  const a = el("a", { href: URL.createObjectURL(new Blob([typeof text === "string" ? text : JSON.stringify(text)], { type: "text/csv" })),
    download: (c.title || "search").replace(/[^\w.-]+/g, "-") + ".csv" });
  document.body.append(a); a.click(); a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  document.getElementById("sb-download").open = false;
  if (matches > CSV_ROWS) ui.toast(`The file has the first ${ui.fmtNum(CSV_ROWS)} of ${ui.fmtNum(matches)} rows. Narrow the search to download the others.`, "bad");
}

async function copyLink() {
  writeModel();
  await ui.copyText(location.href, "Link");
}
async function openInQuery() {
  let q;
  try { q = await ask("sparql", sentModel()); } catch (e) { ui.toast(e.message, "bad"); return; }
  try { sessionStorage.setItem("tripletrail-open-query", q); } catch (e) { /* the query page opens empty */ }
  ui.go("query/" + encodeURIComponent(shown.ds));
}

export { render };
