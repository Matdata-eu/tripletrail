// The Search page's Where facet (#1669): the area a search keeps its results in, picked by a
// place's name and read back as a sentence. The area is the model's `area`: a box
// `[west, south, east, north]`, as links have always held it, or `{ geometry, rel, dist, label }`
// with a box, a resource's IRI or WKT as its geometry. `label` is the page's own (the place's
// name) and is not sent. An ES module, which builder.js imports; what is above the facet needs
// no browser, so node tests it.
import { parseWkt, toWkt } from "../core/wkt.js";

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
/** The ways to give an area. */
const WAYS = [["place", "A place by its name"], ["point", "Near a point"], ["geometry", "A pasted geometry"]];
/** The longest WKT the server reads, in bytes. */
const MAX_WKT = 200000;
/** The radius round a point offered first, in metres. */
const DEFAULT_RADIUS = 1000;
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

/** A `POINT` as the facet writes it (longitude, latitude), as numbers, or null. */
function pointOf(geometry) {
  const m = typeof geometry === "string" && /^\s*POINT\s*\(\s*(-?[\d.]+(?:e-?\d+)?)\s+(-?[\d.]+(?:e-?\d+)?)\s*\)\s*$/i.exec(geometry);
  return m ? [Number(m[1]), Number(m[2])] : null;
}

/** What the area is: a place's name, a point, or the kind of area. */
function place(area) {
  const { geometry, label } = parts(area);
  if (isBox(geometry)) return "the map area";
  if (label || isPlace(geometry)) return label || lastPart(geometry);
  const p = pointOf(geometry);
  if (p) return `${Math.abs(p[1])}° ${p[1] < 0 ? "S" : "N"}, ${Math.abs(p[0])}° ${p[0] < 0 ? "W" : "E"}`;
  const type = /^\s*(?:<[^>]*>\s*)?([a-z]+)/i.exec(geometry);
  return "the " + ({ point: "point", linestring: "line", polygon: "polygon" }[type && type[1].toLowerCase()] || "geometry") + " given";
}

/** The way an area was given, of WAYS: a point is one with a distance to it. */
function wayOf(area) {
  const { geometry, rel } = parts(area);
  return isBox(geometry) || isPlace(geometry) ? "place" : pointOf(geometry) && rel === "dwithin" ? "point" : "geometry";
}

/** The WKT of a longitude, a latitude and a radius as typed; an Error naming what is wrong. */
function pointWkt(lon, lat) {
  const n = (text, what, most) => {
    const x = Number(String(text).trim().replace(",", "."));
    if (!String(text).trim() || !(Math.abs(x) <= most)) throw new Error(`Give a ${what} from -${most} to ${most} degrees.`);
    return x;
  };
  return `POINT(${n(lon, "longitude", 180)} ${n(lat, "latitude", 90)})`;
}

/** Pasted WKT, or GeoJSON (a geometry, a Feature or a FeatureCollection), as the WKT an area
 *  takes; an Error saying what is wrong. WKT that names its CRS keeps it. */
function pasted(text) {
  const s = text.trim();
  if (!s) throw new Error("Paste a geometry, as WKT or GeoJSON.");
  let wkt = s;
  if (s.startsWith("{")) {
    let json;
    try { json = JSON.parse(s); } catch (e) { throw new Error("This is no valid JSON: " + e.message); }
    try { wkt = toWkt(geometryOf(json)); } catch (e) {
      throw e instanceof TypeError ? new Error("This GeoJSON has no coordinates to read.") : e;
    }
  }
  if (!parseWkt(wkt, { anyCrs: true })) throw new Error("The geometry is empty.");
  if (new TextEncoder().encode(wkt).length > MAX_WKT) throw new Error(`The geometry is too long: at most ${MAX_WKT.toLocaleString("en")} bytes of WKT. Simplify it first.`);
  return wkt;
}
/** The geometry of a GeoJSON object: several features' as one collection. */
function geometryOf(json) {
  if (json.type === "Feature") return geometryOf(json.geometry || {});
  if (json.type !== "FeatureCollection") {
    if (!json.coordinates && !json.geometries) throw new Error("This GeoJSON has no geometry: give a geometry, a Feature or a FeatureCollection.");
    return json;
  }
  const all = (json.features || []).filter((f) => f && f.geometry).map(geometryOf);
  if (!all.length) throw new Error("This FeatureCollection has no geometry.");
  return all.length === 1 ? all[0] : { type: "GeometryCollection", geometries: all };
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
/** The relation and distance the next place, geometry or drawing is given with, kept while the
 *  page is open. */
const next = { rel: "intersects", dist: DEFAULT_DIST };

/** `text` as a distance in metres, or null when it is none the server takes. */
const distance = (text) => (String(text).trim() !== "" && Number(text) >= 0 && Number(text) <= MAX_DIST ? Number(text) : null);
const BAD_DISTANCE = `Give a distance from 0 to ${MAX_DIST.toLocaleString("en")} metres.`;

/**
 * The facet's body. `ctx`: `{ el, find(text), get(), set(area) }`: `find` gives the resources with
 * a geometry whose name holds the text, `get` and `set` the model's area (undefined: anywhere).
 */
function body({ el, find, get, set }) {
  let way = get() ? wayOf(get()) : "place";
  // The next area is given as the one there is, so that a drawing keeps its relation.
  if (get() && way !== "point") { const m = parts(get()); next.rel = m.rel; if (m.rel === "dwithin") next.dist = m.dist; }
  /** The area there is, when it was given the way that is shown. */
  const mine = () => (get() && wayOf(get()) === way ? parts(get()) : null);
  const rel = () => (mine() || next).rel;
  const dist = () => { const m = mine(); return m && m.rel === "dwithin" ? m.dist : next.dist; };
  /** Sets the area and shows the way it reads as: a pasted point with a distance is a point. */
  const took = (area) => { set(area); way = wayOf(area); sync(); };
  const put = (geometry, label) => took(make(geometry, rel(), dist(), label));
  /** Takes the relation or distance chosen for the area there is, else for the next one. */
  const change = (r, d) => {
    next.rel = r;
    next.dist = d;
    const m = mine();
    if (m) took(make(m.geometry, r, d, m.label)); else sync();
  };
  const row = (words, control) => el("div", { class: "sb-where-row" }, el("label", { for: control.id }, words), control);
  const wrong = el("p", { class: "error small sb-where-wrong", id: "sb-where-wrong", role: "alert" });
  /** Says what is wrong with `input`, which keeps its text; "" when nothing is. */
  const say = (input, message) => {
    wrong.textContent = message;
    for (const x of [far, lon, lat, radius, text]) x.removeAttribute("aria-invalid");
    if (message) { input.setAttribute("aria-invalid", "true"); input.setAttribute("aria-describedby", "sb-where-wrong"); }
  };
  const ways = el("select", { id: "sb-where-way", onchange: (e) => { way = e.target.value; sync(); } },
    WAYS.map(([w, words]) => el("option", { value: w }, words)));
  const relation = el("select", { id: "sb-where-rel", onchange: (e) => change(e.target.value, dist()) },
    RELATIONS.map(([r, words]) => el("option", { value: r }, words)));
  const number = (id, more) => el("input", { type: "text", id, class: "sb-range", inputmode: "decimal", autocomplete: "off", ...more });
  const far = number("sb-where-dist", { onchange: () => {
    const d = distance(far.value);
    if (d == null) say(far, BAD_DISTANCE); else change("dwithin", d);
  } });
  const farRow = row("Metres", far);
  // Near a point: typed, and used with the button or Enter.
  const lon = number("sb-where-lon", { placeholder: "4.3357" });
  const lat = number("sb-where-lat", { placeholder: "50.8355" });
  const radius = number("sb-where-radius");
  const usePoint = () => {
    const d = distance(radius.value);
    if (d == null) { say(radius, BAD_DISTANCE); return; }
    try { took(make(pointWkt(lon.value, lat.value), "dwithin", d)); } catch (e) { say(/longitude/.test(e.message) ? lon : lat, e.message); }
  };
  const point = el("form", { class: "sb-where-way", onsubmit: (e) => { e.preventDefault(); usePoint(); } },
    row("Longitude", lon), row("Latitude", lat), row("Within metres", radius),
    el("button", { type: "submit", class: "btn small" }, "Use this point"));
  // A pasted geometry: its text stays as it is when it cannot be read.
  const text = el("textarea", { id: "sb-where-text", rows: "4", spellcheck: "false", placeholder: "POLYGON((4.3 50.8, …)) or GeoJSON" });
  const geometry = el("form", { class: "sb-where-way", onsubmit: (e) => {
    e.preventDefault();
    try { put(pasted(text.value)); } catch (x) { say(text, x.message); }
  } }, el("label", { for: "sb-where-text" }, "WKT or GeoJSON, in longitude and latitude"), text,
  el("button", { type: "submit", class: "btn small" }, "Use this geometry"));
  const box = placeBox(el, find, () => (mine() && isPlace(mine().geometry) ? place(get()) : ""),
    (x) => (x ? put(x.iri, x.label) : mine() && (set(undefined), sync())));
  const placeRow = el("div", { class: "sb-where-row" }, el("label", { for: "sb-where-place" }, "Place"), box.element);
  const relRow = row("A result", relation);
  const anywhere = el("button", { type: "button", class: "btn small", id: "sb-where-clear",
    onclick: () => { set(undefined); sync(); ways.focus(); } }, "Search anywhere");
  const now = el("p", { class: "small sb-where-now" });
  function sync() {
    const m = mine();
    ways.value = way;
    placeRow.hidden = way !== "place";
    point.hidden = way !== "point";
    geometry.hidden = way !== "geometry";
    relRow.hidden = way === "point";
    relation.value = rel();
    farRow.hidden = way === "point" || rel() !== "dwithin";
    far.value = String(dist());
    if (m && way === "point") { const p = pointOf(m.geometry); lon.value = String(p[0]); lat.value = String(p[1]); }
    if (m && way === "point") radius.value = String(m.dist);
    else if (!radius.value) radius.value = String(DEFAULT_RADIUS);
    if (m && way === "geometry" && !text.value) text.value = m.geometry;
    say(null, "");
    anywhere.hidden = !get();
    now.textContent = !get() ? "Anywhere" : isBox(parts(get()).geometry) ? sentence(get()) + " (" + parts(get()).geometry.map((x) => x.toFixed(3)).join(", ") + ")" : sentence(get());
    box.reset();
  }
  sync();
  /** Shows the area again after it was set elsewhere (drawn on the map). */
  const refresh = () => { if (get()) way = wayOf(get()); text.value = ""; sync(); };
  const nodes = [now, row("By", ways), placeRow, point, geometry, wrong, relRow, farRow, anywhere];
  return { nodes, refresh };
}

/** The area of the Map page, `{area, rel, dist, label}`, as a search's; undefined for another
 *  layer's features, which a search does not take. `boxOf` finds the box a WKT was made of. */
function fromMap(area, boxOf) {
  if (!area || !area.area || /^layer:/.test(area.area)) return undefined;
  return read({ geometry: boxOf(area.area) || area.area, rel: area.rel, dist: area.dist, label: area.label });
}
/** The area as the map's tools read it, `{area, rel, dist, label}`: `boxWkt` writes a box as the
 *  polygon to draw. */
function toTools(area, boxWkt) {
  if (!area) return null;
  const { geometry, rel, dist, label } = parts(area);
  return { area: isBox(geometry) ? boxWkt(geometry) : geometry, rel, dist, label };
}
/** The model's area from the tools' (null: none): one they only gave another relation keeps
 *  its geometry and its name. */
function fromTools(made, before, boxWkt) {
  if (!made) return undefined;
  const was = toTools(before, boxWkt);
  const same = was && was.area === made.area;
  return make(same ? parts(before).geometry : made.area, made.rel || "intersects", Number(made.dist), same ? was.label : undefined);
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

export { metres, distance, BAD_DISTANCE, DEFAULT_DIST, RELATIONS, isBox, isPlace, read, make, parts, sent, sentence, place, wayOf, pointWkt, pasted, gone, body, next, toTools, fromTools, fromMap };
