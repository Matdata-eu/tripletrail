// The Search page's Where facet (#1669): the area a search keeps its results in, picked by a
// place's name and read back as a sentence. The area is the model's `area`: a box
// `[west, south, east, north]`, as links have always held it, or `{ geometry, rel, dist, label }`
// with a box, a resource's IRI or WKT as its geometry. `label` is the page's own (the place's
// name) and is not sent. An ES module, which builder.js imports; what is above the facet needs
// no browser, so node tests it.

/** The relations of a result to the area: `rel` as the server takes it, how the facet's list
 *  names it, and how it reads before the place in a sentence. */
const RELATIONS = [
  ["intersects", "Meets it (inside, touching or crossing)", "meets"],
  ["within", "Is inside it", "inside"],
  ["dwithin", "Is within a distance of it", "within"],
  ["contains", "Contains it", "contains"],
  ["touches", "Touches its edge", "touches"],
  ["crosses", "Crosses it", "crosses"],
  ["overlaps", "Partly overlaps it", "overlaps"],
  ["disjoint", "Is outside it", "outside"],
];
/** The distance offered first, and the longest the server takes, in metres. */
const DEFAULT_DIST = 50;
const MAX_DIST = 1000000;

const isBox = (x) => Array.isArray(x) && x.length === 4 && x.every(Number.isFinite);
/** The IRIs the server looks a geometry up for. */
const isPlace = (g) => typeof g === "string" && /^(https?:\/\/|urn:)[^\s<>"{}|^`\\]+$/i.test(g);
const lastPart = (iri) => iri.replace(/^.*[/#](?=[^/#]+$)/, "");

/** An area from a link or a saved search, or undefined when it is none the page can use. */
function read(area) {
  if (isBox(area)) return area;
  if (!area || typeof area !== "object" || Array.isArray(area)) return undefined;
  const { geometry, label } = area;
  if (!isBox(geometry) && !(typeof geometry === "string" && geometry.trim())) return undefined;
  const rel = area.rel ?? "intersects";
  if (!RELATIONS.some(([r]) => r === rel)) return undefined;
  const dist = Number(area.dist);
  if (rel === "dwithin" && !(area.dist != null && dist >= 0 && dist <= MAX_DIST)) return undefined;
  return make(geometry, rel, dist, typeof label === "string" && label ? label : undefined);
}

/** The area of `geometry` in the relation `rel`. A box its results meet stays the plain box, so
 *  that a link says the same as before. */
function make(geometry, rel, dist, label) {
  if (isBox(geometry) && rel === "intersects") return geometry;
  return { geometry, rel, ...(rel === "dwithin" ? { dist } : {}), ...(label ? { label } : {}) };
}

/** The area's parts, whichever way it is written. */
const parts = (area) => (isBox(area) ? { geometry: area, rel: "intersects" } : area);

/** The area as the server is asked it: without the page's own label. */
function sent(area) {
  if (!area || isBox(area)) return area;
  const { label, ...rest } = area;
  return rest;
}

/** Metres in a sentence: "50 m", "1.5 km". */
const metres = (m) => (m < 1000 ? m + " m" : Math.round(m) / 1000 + " km");

/** What the area is: a place's name, or the kind of area. */
function place(area) {
  const { geometry, label } = parts(area);
  return isBox(geometry) ? "the map area" : label || (isPlace(geometry) ? lastPart(geometry) : "a geometry");
}

/** The area as its chip reads: "within 50 m of Brussels-South". */
function sentence(area) {
  if (isBox(area)) return "In the map area";
  const words = RELATIONS.find(([r]) => r === area.rel)[2];
  return area.rel === "dwithin" ? `${words} ${metres(area.dist)} of ${place(area)}` : `${words} ${place(area)}`;
}

/** Whether `e` says that the area's place has no geometry the reader may read (any more). */
const gone = (e, area) => !!area && isPlace(parts(area).geometry) && e.status === 400 && /no geometry of it to read/.test(e.message);

// ---------- the facet (browser only) ----------
/** The relation and distance the next place is picked with, kept while the page is open. */
const next = { rel: "intersects", dist: DEFAULT_DIST };

/**
 * The facet's body. `ctx`: `{ el, find(text), get(), set(area) }`: `find` gives the resources with
 * a geometry whose name holds the text, `get` and `set` the model's area (undefined: anywhere).
 */
function body({ el, find, get, set }) {
  const rel = () => (get() ? parts(get()).rel : next.rel);
  const dist = () => (get() && parts(get()).rel === "dwithin" ? get().dist : next.dist);
  const put = (geometry, label) => { set(make(geometry, rel(), dist(), label)); sync(); };
  /** Takes the relation or distance chosen for the area there is, else for the next one. */
  const change = (r, d) => {
    next.rel = r;
    next.dist = d;
    const now = get();
    if (now) { const p = parts(now); set(make(p.geometry, r, d, p.label)); }
    sync();
  };
  const relation = el("select", { id: "sb-where-rel", onchange: (e) => change(e.target.value, dist()) },
    RELATIONS.map(([r, words]) => el("option", { value: r }, words)));
  const far = el("input", { type: "number", id: "sb-where-dist", class: "sb-range", min: "0", max: String(MAX_DIST), step: "any", inputmode: "decimal",
    onchange: () => {
      const d = Number(far.value);
      const ok = far.value !== "" && d >= 0 && d <= MAX_DIST;
      wrong.textContent = ok ? "" : `Give a distance from 0 to ${MAX_DIST.toLocaleString("en")} metres.`;
      far.setAttribute("aria-invalid", String(!ok));
      if (ok) change("dwithin", d);
    } });
  const wrong = el("p", { class: "error small sb-where-wrong", role: "alert" });
  const farRow = el("label", { class: "sb-where-row" }, "Metres", far);
  const anywhere = el("button", { type: "button", class: "btn small", id: "sb-where-clear",
    onclick: () => { set(undefined); sync(); box.input.focus(); } }, "Search anywhere");
  const now = el("p", { class: "small sb-where-now" });
  const box = placeBox(el, find, () => (get() && !isBox(parts(get()).geometry) ? place(get()) : ""),
    (x) => (x ? put(x.iri, x.label) : get() && (set(undefined), sync())));
  function sync() {
    relation.value = rel();
    farRow.hidden = rel() !== "dwithin";
    far.value = String(dist());
    far.setAttribute("aria-invalid", "false");
    wrong.textContent = "";
    anywhere.hidden = !get();
    now.textContent = !get() ? "Anywhere" : isBox(parts(get()).geometry) ? sentence(get()) + " (" + parts(get()).geometry.map((x) => x.toFixed(3)).join(", ") + ")" : sentence(get());
    box.reset();
  }
  sync();
  return [now, el("div", { class: "sb-where-row" }, el("label", { for: "sb-where-place" }, "Place"), box.element),
    el("label", { class: "sb-where-row" }, "A result", relation), farRow, wrong, anywhere];
}

/** The place's search field: a type-ahead over the names of the resources with a geometry, with
 *  the number of results announced. `shown()` is the name of the place chosen, `pick` takes a
 *  resource, or null when the field is emptied. */
function placeBox(el, find, shown, pick) {
  const id = "sb-where-list";
  let items = [], active = -1, timer = null, asked = 0;
  const input = el("input", { type: "search", id: "sb-where-place", class: "sb-facet-q", placeholder: "Type a name", autocomplete: "off", spellcheck: "false",
    role: "combobox", "aria-autocomplete": "list", "aria-expanded": "false", "aria-controls": id });
  const list = el("div", { class: "top-search-list", id, role: "listbox", "aria-label": "Places", hidden: true });
  const status = el("span", { class: "visually-hidden", role: "status" });
  const close = () => { list.hidden = true; input.setAttribute("aria-expanded", "false"); input.removeAttribute("aria-activedescendant"); };
  const stop = () => { clearTimeout(timer); asked++; items = []; active = -1; close(); };
  const choose = (i) => { const x = items[i]; stop(); if (x) { status.textContent = x.label + " chosen"; pick(x); } };
  function show(message) {
    list.replaceChildren(...(message ? [el("div", { class: "top-search-msg" }, message)] : []),
      ...items.map((x, i) => el("div", { id: id + "-" + i, role: "option", class: "top-search-item" + (i === active ? " active" : ""), "aria-selected": String(i === active), title: x.iri,
        onclick: () => choose(i) }, el("span", { class: "top-search-label" }, x.label), el("span", { class: "top-search-class" }, x.classTitle || ""))));
    list.hidden = false;
    input.setAttribute("aria-expanded", "true");
    if (active >= 0) {
      input.setAttribute("aria-activedescendant", id + "-" + active);
      list.children[active + (message ? 1 : 0)].scrollIntoView({ block: "nearest" });
    } else input.removeAttribute("aria-activedescendant");
  }
  const say = (message) => { show(message); status.textContent = message || items.length + (items.length === 1 ? " place" : " places"); };
  async function ask() {
    const text = input.value.trim();
    const mine = ++asked;
    if (!text) { items = []; close(); return; }
    let found = [], message = null;
    // An IRI is offered as itself, for a place without a name.
    if (isPlace(text)) found = [{ iri: text, label: lastPart(text), classTitle: "this IRI" }];
    else {
      try { found = await find(text); } catch (e) { message = "The search failed: " + e.message; }
      if (mine !== asked) return; // the text changed, or the field was left
      if (!found.length && !message) message = `No place named “${text}” with a geometry.`;
    }
    items = found;
    active = items.length ? 0 : -1;
    say(message);
  }
  input.addEventListener("input", () => {
    clearTimeout(timer);
    if (!input.value) { stop(); pick(null); return; }
    timer = setTimeout(ask, 150);
  });
  // A text that was typed but not picked chooses nothing: the field says the place there is.
  input.addEventListener("blur", () => { stop(); input.value = shown(); });
  input.addEventListener("keydown", (e) => {
    if ((e.key === "ArrowDown" || e.key === "ArrowUp") && items.length) {
      e.preventDefault();
      if (!list.hidden) active = (active + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length;
      show();
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (!list.hidden && active >= 0) choose(active);
      else { clearTimeout(timer); ask(); }
    } else if (e.key === "Escape" && !list.hidden) { e.preventDefault(); close(); }
  });
  // A press inside the list keeps the focus in the field.
  list.addEventListener("mousedown", (e) => e.preventDefault());
  return { input, element: el("div", { class: "sb-pick sb-where-pick" }, input, list, status), reset: () => { input.value = shown(); } };
}

export { RELATIONS, isBox, isPlace, read, make, parts, sent, sentence, place, gone, body };
