// The Search page's Map view (#1288): the results shown on a MapLibre map beside their list, and
// the link that opens the same search on the Map page. Plain JavaScript like builder.js, which
// calls TripleTrailSearchMap; the link's part has no browser in it, so node tests it.

const ring = (w, s, e, n) => `(${w} ${s}, ${e} ${s}, ${e} ${n}, ${w} ${n}, ${w} ${s})`;
/** A box as the polygon the map draws: across the antimeridian its east lies past 180. */
const boxWkt = ([w, s, e, n]) => `POLYGON(${ring(w, s, w > e ? e + 360 : e, n)})`;

/** A box as the WKT the server reads: two polygons across the antimeridian. */
const areaWkt = ([w, s, e, n]) => (w > e ? `MULTIPOLYGON((${ring(w, s, 180, n)}), (${ring(-180, s, e, n)}))` : boxWkt([w, s, e, n]));
/** The box that `areaWkt` wrote as `wkt`, or null: a box stays one on its way to the Map page
 *  and back. */
function boxOf(wkt) {
  const x = (String(wkt).match(/-?[\d.]+/g) || []).map(Number);
  const box = /^MULTI/.test(wkt) ? [x[0], x[1], x[12], x[5]] : [x[0], x[1], x[2], x[5]];
  return box.every(Number.isFinite) && box[1] < box[3] && areaWkt(box) === wkt ? box : null;
}

/** What a map shows, `[west, south, east, north]` as MapLibre gives it (past 180 where the view
 *  crosses the antimeridian), as the box a search takes: its west is then more than its east. */
function viewBox([w, s, e, n]) {
  const at = (x) => Math.round(x * 1e5) / 1e5;
  const lat = (y) => at(Math.min(90, Math.max(-90, y)));
  const lon = (x) => at(x - 360 * Math.floor((x + 180) / 360));
  if (e - w >= 360) return [-180, lat(s), 180, lat(n)];
  // An edge on the antimeridian is 180 to the east, and -180 to the west.
  return [lon(w), lat(s), lon(e) === -180 ? 180 : lon(e), lat(n)];
}

/** The Map page's link filters for a search: `{collection}.{key}=value` (repeated for any of
 *  several), `.min`/`.max` for a range, `.text` for words, `area=` for the map area, and the
 *  other layers hidden. `layers` are the layers that show the results, `[{id, facets}]` with
 *  the facets of /tiles/facets/{id}: the class's own, or those of its narrower classes
 *  (#1728). `others` are the ids of all layers. Gives `{query, left}`: the link's query, and
 *  the conditions that it cannot say for each of `layers`, as text, to tell the reader. */
function mapQuery(model, layers, others) {
  const q = new URLSearchParams();
  const left = [];
  const say = (w) => [String(w.key).replace(/^@/, ""), w.op, w.label || w.value].filter((x) => x != null && x !== "").join(" ");
  const facetOf = (layer, key) => (layer.facets || []).find((f) => f.key === key);
  const put = (layer, w) => {
    const f = facetOf(layer, w.key);
    if (!f) return false;
    const at = layer.id + "." + w.key;
    if (f.range) {
      const n = (v) => v !== "" && Number.isFinite(Number(v));
      if (w.op === "eq" && n(w.value)) { q.append(at + ".min", w.value); q.append(at + ".max", w.value); return true; }
      if (w.op === "ge" && n(w.value)) { q.append(at + ".min", w.value); return true; }
      if (w.op === "le" && n(w.value)) { q.append(at + ".max", w.value); return true; }
      if (w.op === "between") {
        const [lo, hi] = String(w.value || "").split("..");
        if ((lo === "" || n(lo)) && (hi === "" || n(hi)) && (lo || hi)) {
          if (lo) q.append(at + ".min", lo);
          if (hi) q.append(at + ".max", hi);
          return true;
        }
      }
      return false;
    }
    if (f.text) {
      if (w.op === "contains" && w.value) { q.append(at + ".text", w.value); return true; }
      return false;
    }
    if (w.op === "is" && w.value != null && w.value !== "") { q.append(at, String(w.value)); return true; }
    if (w.op === "true" || w.op === "false") { q.append(at, w.op); return true; }
    return false;
  };
  /** Any of several values of one property: the Map page's repeated values. */
  const putAny = (layer, any) => {
    const same = any.length && any.every((x) => x.key === any[0].key && (x.op === "is" || x.op === "true" || x.op === "false"));
    const f = same && facetOf(layer, any[0].key);
    if (!f || f.range || f.text) return false;
    any.forEach((x) => put(layer, x));
    return true;
  };
  for (const w of model.where || []) {
    if (!w) continue;
    const any = Array.isArray(w.any);
    // Each layer that can filter by it does, also when another cannot.
    const said = layers.map((l) => (any ? putAny(l, w.any) : put(l, w)));
    if (!said.every(Boolean)) left.push(any ? w.any.map(say).join(" or ") : say(w));
  }
  if (model.q) left.push(`the name search "${model.q}"`);
  // The area: a box (as a polygon), or a geometry with its relation and distance (#1669).
  const { geometry, rel, dist } = Array.isArray(model.area) ? { geometry: model.area } : model.area || {};
  if (Array.isArray(geometry) && geometry.length === 4) q.set("area", areaWkt(geometry));
  else if (typeof geometry === "string") {
    // The Map page keeps its filters in its address, which a long geometry does not fit.
    if (geometry.length > 4000) left.push("the geometry given, which is too long for its link");
    else q.set("area", geometry);
  }
  if (q.has("area") && rel && rel !== "intersects") q.set("rel", rel);
  if (q.has("area") && rel === "dwithin") q.set("dist", String(dist));
  // The place's name, which the Map page shows and gives back (#1671).
  if (q.has("area") && model.areaLabel) q.set("area-label", model.areaLabel);
  if (model.nearSaid) left.push(model.nearSaid);
  const hide = (others || []).filter((id) => !layers.some((l) => l.id === id));
  if (hide.length) q.set("hide", hide.join(","));
  return { query: q.toString(), left };
}

/** The query for the types of a class's instances, which tells the layers that draw them when
 *  the class has none of its own (#1728); null for an IRI that SPARQL cannot write. */
const typesQuery = (iri) => (/[\s<>"{}|^`\\]/.test(iri) ? null : `SELECT DISTINCT ?type WHERE { ?s a <${iri}> ; a ?type }`);

/** The OGC API path of a feature: its IRI with `%`, `#` and `?` escaped, then URL-encoded, as
 *  the server names features. */
const featureId = (iri) => encodeURIComponent(iri.replace(/%/g, "%25").replace(/#/g, "%23").replace(/\?/g, "%3F"));

// ---------- the map (browser only) ----------
let lib = null;
function loadLibrary(vendor) {
  if (lib) return Promise.resolve(lib);
  const css = document.createElement("link");
  css.rel = "stylesheet";
  css.href = vendor + "maplibre-gl.css";
  document.head.append(css);
  return import(vendor + "maplibre-gl.mjs").then((m) => (lib = m.Map ? m : m.default));
}
/** What the note beside Open on the Map page says about the conditions the Map page cannot
 *  filter by (#1380): that it shows more, then those conditions; "" when there are none. Never
 *  "Without …", which reads as a filter that leaves them out. */
function leftNote(left) {
  if (!left || !left.length) return "";
  return `The Map page can't filter by ${left.length === 1 ? "this" : "these"}, so it shows more: ${left.join("; ")}`;
}

/** What it says for a class without a layer of its own: the `titles` of the layers that show its
 *  features, at most three by name (#1728). */
function layersNote(title, titles) {
  if (!titles.length) return `The Map page has no layer for ${title}.`;
  const shown = titles.length > 3 ? [...titles.slice(0, 2), `${titles.length - 2} more`] : titles;
  return `The Map page shows ${title} as ${shown.length > 1 ? shown.slice(0, -1).join(", ") + " and " : ""}${shown[shown.length - 1]}.`;
}

/** Geometries already fetched, by dataset, collection and IRI. */
const geometries = new Map();
const styles = new Map();
/** Forgets what was fetched, for another caller. */
const forget = () => { geometries.clear(); styles.clear(); };

/** Each row's geometry from the OGC API, six at a time; a row without one gets null. */
async function geometriesOf(get, base, ds, collection, rows) {
  const out = new Array(rows.length).fill(null);
  let next = 0;
  const one = async () => {
    while (next < rows.length) {
      const i = next++;
      const key = ds + "\u0000" + collection + "\u0000" + rows[i].iri;
      if (!geometries.has(key)) {
        const url = base + "/" + encodeURIComponent(ds) + "/ogc/collections/" + encodeURIComponent(collection) + "/items/" + featureId(rows[i].iri);
        geometries.set(key, get(url, { headers: { Accept: "application/geo+json" } })
          .then((r) => (r.ok ? r.json() : null)).then((f) => (f && f.geometry) || null).catch(() => null));
      }
      out[i] = await geometries.get(key);
    }
  };
  await Promise.all(Array.from({ length: Math.min(6, rows.length) }, one));
  return out;
}

/** Draws `rows` of `collection` on a map in `element`. `hover(i)` is told the row under the
 *  pointer (or -1), `open(i)` a click on one, `moving()` and `moved()` the reader's own moves of
 *  the map, and `tools(map)` gives the drawing tools (map-tools.js). Gives `{map, highlight(i),
 *  update(rows, fit), missing(), view()}`, or null when MapLibre cannot run. */
async function show(element, { get = fetch, base, vendor, ds, collection, rows, hover, open, accent, tools: makeTools, moving, moved }) {
  let geoms;
  const [maplibre, first, style] = await Promise.all([
    loadLibrary(vendor).catch(() => null),
    geometriesOf(get, base, ds, collection, rows),
    styles.get(ds) || styles.set(ds, get(base + "/" + encodeURIComponent(ds) + "/tiles/style.json").then((r) => (r.ok ? r.json() : {})).catch(() => ({}))).get(ds),
  ]);
  if (!maplibre || !maplibre.Map || !element.isConnected) return null;
  geoms = first;
  const collected = () => geoms.flatMap((g, i) => (g ? [{ type: "Feature", id: i, geometry: g, properties: { i } }] : []));
  let features = collected();
  const b = ((style.metadata && style.metadata["tripletrail:basemaps"]) || []).find((x) => x && x.tiles);
  const colour = accent || "#1f5fbf";
  const on = ["boolean", ["feature-state", "hover"], false];
  const map = new maplibre.Map({
    container: element,
    attributionControl: { compact: true },
    style: {
      version: 8,
      sources: {
        ...(b ? { base: { type: "raster", tiles: [b.tiles], tileSize: 256, maxzoom: b.maxzoom ?? 19, attribution: b.attribution || "" } } : {}),
        rows: { type: "geojson", data: { type: "FeatureCollection", features } },
      },
      layers: [
        { id: "background", type: "background", paint: { "background-color": "#eef2f6" } },
        ...(b ? [{ id: "base", type: "raster", source: "base", paint: { "raster-saturation": -1, "raster-contrast": -0.1 } }] : []),
        { id: "rows-fill", type: "fill", source: "rows", filter: ["==", ["geometry-type"], "Polygon"],
          paint: { "fill-color": colour, "fill-opacity": ["case", on, 0.45, 0.2] } },
        { id: "rows-line", type: "line", source: "rows", filter: ["!=", ["geometry-type"], "Point"],
          paint: { "line-color": ["case", on, "#e8590c", colour], "line-width": ["case", on, 6, 3] } },
        { id: "rows-point", type: "circle", source: "rows", filter: ["==", ["geometry-type"], "Point"],
          paint: { "circle-color": ["case", on, "#e8590c", colour], "circle-radius": ["case", on, 8, 5], "circle-stroke-color": "#fff", "circle-stroke-width": 1.5 } },
      ],
    },
  });
  map.addControl(new maplibre.NavigationControl({ showCompass: false }), "top-right");
  // The rows' extent, or Europe when none has a geometry.
  const fit = () => {
    const box = [180, 90, -180, -90];
    const walk = (c) => { if (typeof c[0] === "number") { box[0] = Math.min(box[0], c[0]); box[1] = Math.min(box[1], c[1]); box[2] = Math.max(box[2], c[0]); box[3] = Math.max(box[3], c[1]); } else c.forEach(walk); };
    for (const f of features) if (f.geometry.coordinates) walk(f.geometry.coordinates);
    if (box[0] > box[2]) return false;
    map.fitBounds([[box[0], box[1]], [box[2], box[3]]], { padding: 40, maxZoom: 15, duration: 0 });
    return true;
  };
  if (!fit()) map.jumpTo({ center: [8, 50], zoom: 3 });
  const tools = makeTools ? makeTools(map) : null;
  if (tools) map.addControl(tools.control, "top-right");
  // Only the reader's own moves have the event that made them.
  map.on("movestart", (e) => { if (e.originalEvent && moving) moving(); });
  map.on("moveend", (e) => { if (e.originalEvent && moved) moved(); });
  let lit = -1;
  const highlight = (i) => {
    if (lit >= 0) map.setFeatureState({ source: "rows", id: lit }, { hover: false });
    lit = geoms[i] ? i : -1;
    if (lit >= 0) map.setFeatureState({ source: "rows", id: lit }, { hover: true });
    element.dataset.lit = String(lit);
  };
  const layers = ["rows-fill", "rows-line", "rows-point"];
  let ready = false;
  let wanted = -1;
  map.on("load", () => {
    ready = true;
    map.getSource("rows").setData({ type: "FeatureCollection", features });
    if (wanted >= 0) highlight(wanted);
    if (tools) tools.attach();
    element.dataset.ready = "true";
    // A click belongs to the tool that is on, else to the result under it.
    map.on("click", (e) => {
      if (tools && tools.click(e)) return;
      const [hit] = map.queryRenderedFeatures(e.point, { layers });
      if (hit && open) open(hit.properties.i);
    });
    for (const l of layers) {
      map.on("mousemove", l, (e) => { if (tools && tools.busy()) return; map.getCanvas().style.cursor = "pointer"; const i = e.features[0].properties.i; highlight(i); hover && hover(i); });
      map.on("mouseleave", l, () => { if (tools && tools.busy()) return; map.getCanvas().style.cursor = ""; highlight(-1); hover && hover(-1); });
    }
  });
  /** Draws other rows on the same map, which goes to them when `go` is set; the last call wins.
   *  Gives whether it drew them. */
  let asked = 0;
  async function update(next, go) {
    const mine = ++asked;
    const found = await geometriesOf(get, base, ds, collection, next);
    if (mine !== asked || !element.isConnected) return false;
    if (ready) highlight(-1);
    wanted = -1;
    geoms = found;
    features = collected();
    if (ready) map.getSource("rows").setData({ type: "FeatureCollection", features });
    if (go) fit();
    if (tools && ready) tools.refresh();
    return true;
  }
  return { map, update, highlight: (i) => { wanted = i; if (ready) highlight(i); }, missing: () => geoms.filter((g) => !g).length, drawn: () => features.length,
    refresh: () => { if (tools && ready) tools.refresh(); }, view: () => viewBox(map.getBounds().toArray().flat()) };
}

export { mapQuery, boxWkt, boxOf, viewBox, leftNote, layersNote, typesQuery, featureId, forget, show };
