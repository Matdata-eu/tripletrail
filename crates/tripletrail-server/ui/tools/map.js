// The Map page (#139): a dataset's features over the server's base map, with MapLibre GL JS.
// An ES module: the shell calls its render(ui, args).
//
// /$/ui/map/{dataset}   the map of one dataset
//
// The page's link holds what it shows, so it can be shared: the position in the hash
// (#zoom/lat/lon, MapLibre's), the hidden layers as `hide=id,id`, the filters as the tiles
// take them (`{collection}.{key}=value`, `{collection}.{key}.min`/`.max`) and the facets
// collections are coloured by (`color.{collection}={key}`) in the query, and the map view
// picked (`view={key}`), whose layers, filters and colours they were set from; and the interval
// it refreshes at (`refresh=SECONDS`, map-refresh.js).
//
// Everything the map shows comes from the dataset's style (/{ds}/tiles/style.json): a layer
// per collection the `map` reader reads, in its colour and from its zoom, over the vector
// tiles. The layer list toggles them; a click lists the features under the pointer, with their
// labels, and links each to its describe page.
import { elsewhere, pointed } from "../core/kit.js";
import * as MapOgc from "./map-ogc.js";
import * as MapTools from "./map-tools.js";
import * as MapShare from "../core/map-share.js";
import * as MapOverview from "./map-overview.js";
import * as MapContext from "./map-context.js";
import * as MapRefresh from "./map-refresh.js";
import * as SearchMap from "./search-map.js";
import * as Where from "./search-where.js";


const LABELS = [
  "http://www.w3.org/2000/01/rdf-schema#label",
  "http://www.w3.org/2004/02/skos/core#prefLabel",
  "http://schema.org/name",
  "https://schema.org/name",
  "http://purl.org/dc/terms/title",
];
/** Features listed for one click. */
const MAX_PICKED = 25;
/** Colours of a facet's most frequent values when a collection is coloured by it
 *  (Tableau 10, told apart by most colour-blind readers), and of the other values. */
const VALUE_COLOURS = ["#4e79a7", "#f28e2b", "#e15759", "#76b7b2", "#59a14f", "#edc948", "#b07aa1", "#ff9da7", "#9c755f", "#bab0ac"];
/** Colours of a range facet's classes, low (blue) to high (red). */
const RANGE_COLOURS = ["#313695", "#4575b4", "#74add1", "#66bd63", "#fdae61", "#f46d43", "#d73027", "#a50026"];
/** How long to wait before asking counts again that are from before a write, in ms. */
const COUNT_AGAIN = [1000, 2000, 4000, 8000, 16000];
const OTHER_COLOUR = "#8a8f98";
/** The outline of the feature open beside the map: the top bar's navy, as no layer has it. */
const SELECTED = "#10273f";
/** The page remembers the last base map picked in this browser, for links without one. */
const BASEMAP_KEY = "tripletrail-map-basemap";
/** Icons of the layer list and the map's buttons (24 by 24, drawn with the text colour). */
const ICONS = {
  eye: '<path d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
  eyeOff: '<path d="M2 12s3.6-7 10-7c1.6 0 3 .4 4.3 1M22 12s-3.6 7-10 7c-1.6 0-3-.4-4.3-1"/><path d="M9.9 9.9a3 3 0 0 0 4.2 4.2M3 3l18 18"/>',
  filter: '<path d="M3 4h18l-7 8.5V19l-4 2v-8.5z"/>',
  zoomIn: '<circle cx="11" cy="11" r="7"/><path d="M16.5 16.5L21 21M11 8v6M8 11h6"/>',
  extent: '<path d="M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5"/><rect x="9" y="9" width="6" height="6" rx="1"/>',
  refresh: '<path d="M20 11a8 8 0 0 0-14.3-4L3 9.5M4 13a8 8 0 0 0 14.3 4l2.7-2.5"/><path d="M3 4v5.5h5.5M21 20v-5.5h-5.5"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3.5 2"/>',
  layers: '<path d="M12 3l9 5-9 5-9-5z"/><path d="M3 13l9 5 9-5"/>',
  tools: '<path d="M3 17.5L17.5 3 21 6.5 6.5 21z"/><path d="M7 13.5l2 2M10 10.5l2 2M13 7.5l2 2"/>',
};
/** How a value of a facet reads: its label, yes or no, or the value itself. */
const valueWord = (f, v) => v.label || MapOverview.yesNo(f, v.value) || short(v.value);
let ui = null;
let lib = null;
let map = null;
let shown = null; // the dataset on the map
let tools = null; // the map's tools (map-tools.js): the area drawn, measuring
let when = ""; // the time shown (`datetime`, map-share.js), or "" for every time
let preview = null; // the id of proposed shapes it is drawn with (/{ds}/tiles/preview/{id}), or null
let profiles = []; // the shapes profiles it is drawn with (`profile=`, #1367), or none: every shape
let labelStrip = null; // what the shapes take out of labels (tts:labelStrip), or null
let overview = null; // what the layers hold in view (map-overview.js, #1214)
let refresher = null; // the refresh button and its interval (map-refresh.js, #2070)
let recountLayers = null; // counts the layer list again (legend)
let card = null; // the feature open beside the map, to load it again
let ogcShown = null; // the collections in view, for the OGC API panel (map-ogc.js)
/** Tile URL template `tiles` with filter query `q`: after its own query (its `?v=`, #869), if
 *  it has one. */
const withQuery = (tiles, q) => (q ? tiles + (tiles.includes("?") ? "&" : "?") + q : tiles);
// The tile version the map's tiles are asked with (#869): their URLs name the data they show,
// so the browser and a CDN keep them; on a new one (a write, a restart) the map moves to it.
let tileVersion = null;
let versionCheck = null; // the timer that asks /{ds}/tiles/version while the page is visible
/** Tile URL `url` with the current tile version, when it names one. */
const withVersion = (url) => (tileVersion ? url.replace(/([?&]v=)[0-9a-f]+/, "$1" + tileVersion) : url);
/** Tile version `v`, seen in a style, a header or the version's answer: a new one moves the tiles. */
function takeVersion(v) {
  if (!v) return;
  const before = tileVersion;
  tileVersion = v;
  if (before && (v !== before || (behind && !catching))) catchUp().catch(() => { /* asked again with the next check */ });
  if (refresher && !behind) refresher.seen(v);
}
/** Everything the map shows, asked again (#2070): the tiles (the list of the features in view
 *  follows them), the counts, the overview and the open feature's card. `asked` by the
 *  button: the open filters too, which an interval leaves alone under the reader's hands.
 *  Answers whether the tiles are of the data as it is. */
async function reload(versionBefore, asked) {
  // A new version is moving the tiles already, on its way in (takeVersion).
  const tiles = catching && tileVersion !== versionBefore ? catching : catchUp();
  if (overview) overview.update();
  const [current] = await Promise.all([tiles, recountLayers && recountLayers(asked), card && card.load()]);
  return current;
}
/** How long to wait between looks at whether the tiles are of the last write yet, in ms. */
const CATCH_UP = [250, 500, 1000, 2000, 4000, 8000, 15000];
let behind = false; // whether the tiles on the map may be from before the last write
let catching = null; // the round of catchUp under way: a later one takes over
/** Asks for the tiles again (`now`), and once more when the server could only draw them from
 *  the data before a write (`tilesBehind` of the tile version): after one it takes a moment to
 *  bring its map up to date, and nothing says of a tile which it is of. Answers whether the
 *  tiles are of the data as it is. */
function catchUp(now = true) {
  const ds = shown;
  const round = async () => {
    const mine = () => catching === going && shown === ds;
    // Before the tiles: those asked while it is false are of the data as it is.
    let late = !preview && (await getJson(service(ds, "tiles/version"))).tilesBehind;
    if (!mine()) return catching || false;
    behind = late;
    if (now) askTiles();
    for (const wait of CATCH_UP) {
      if (!late) break;
      await new Promise((r) => setTimeout(r, wait));
      if (!mine()) return catching || false;
      late = (await getJson(service(ds, "tiles/version"))).tilesBehind;
      if (!mine()) return catching || false;
      if (!late) askTiles();
    }
    behind = late;
    return !late;
  };
  // In a turn of its own, once `going` is set.
  const going = Promise.resolve().then(round).finally(() => { if (catching === going) catching = null; });
  catching = going;
  return going;
}
/** Asks for the tiles on the map again, at the current tile version. */
const askTiles = () => styled((m) => setTiles(m, (wanted ?? m.getSource("tripletrail").tiles).map(withVersion)));
/** Runs `f` with the map once it has its style: at once, or as soon as it has. A colour or a
 *  filter picked before that would find no layer to go to, and be lost. */
function styled(f) {
  const m = map;
  if (!m) return;
  const run = () => {
    const before = wanted;
    f(m);
    // A change of a layer keeps the map from taking new addresses: it gets them again.
    if (before && wanted === before) setTiles(m, [...before]);
  };
  if (m.getSource("tripletrail")) run();
  else m.once("style.load", () => { if (m === map) run(); });
}
/** The addresses of the tiles that the map is given and has not taken yet, if any. */
let wanted = null;
/** Asks the tiles of map `m` at `urls`, once it has drawn what changed in its layers: MapLibre
 *  draws the tiles it has again for such a change, and forgets addresses that it takes before
 *  that (#2409). It doesn't ask a tile again either that was still on its way from the old
 *  address, so with any of those they are set once more when all have come. */
function setTiles(m, urls) {
  wanted = urls;
  m.once("render", () => { if (m === map && wanted === urls) take(m, urls); });
  m.triggerRepaint();
}
function take(m, urls) {
  const source = m.getSource("tripletrail");
  let late = !m.isSourceLoaded("tripletrail");
  const taken = (e) => {
    if (e.sourceId !== "tripletrail") return;
    if (m !== map || source.tiles !== urls) { m.off("sourcedata", taken); m.off("idle", idle); return; }
    if (e.sourceDataType === "metadata" && wanted === urls) wanted = null;
    if (wanted === urls || (late && !m.isSourceLoaded("tripletrail"))) return;
    m.off("sourcedata", taken);
    m.off("idle", idle);
    if (late && !wanted) setTiles(m, [...urls]);
  };
  // Of a tile that the map had already it says nothing (see `settle`).
  const idle = () => taken({ sourceId: "tripletrail" });
  m.on("sourcedata", taken);
  m.on("idle", idle);
  source.setTiles(urls);
}
/** Asks the dataset's tile version, every 30 s while the page is visible and when it shows again. */
function followVersion(ds) {
  const check = () => {
    if (document.visibilityState !== "visible" || shown !== ds || preview) return;
    getJson(service(ds, "tiles/version")).then((out) => { if (shown === ds) takeVersion(out.tileVersion); }, () => {});
  };
  stopVersion();
  versionCheck = { timer: setInterval(check, 30000), check };
  document.addEventListener("visibilitychange", check);
}
function stopVersion() {
  if (!versionCheck) return;
  clearInterval(versionCheck.timer);
  document.removeEventListener("visibilitychange", versionCheck.check);
  versionCheck = null;
}
/** `path` with the page's shapes profiles (`profile=`, #1367). */
const withProfiles = (path) => profiles.length
  ? path + (path.includes("?") ? "&" : "?") + profiles.map((p) => "profile=" + encodeURIComponent(p)).join("&")
  : path;

/** A path under the dataset's tiles, or under the preview's, with the page's profiles. */
const tilesPath = (rest) => withProfiles((preview ? "tiles/preview/" + preview + "/" : "tiles/") + rest);
const page = () => document.getElementById("page-map");
const el = (...a) => ui.el(...a);
/** An icon of ICONS, hidden from screen readers (its button has a label). */
function icon(name) {
  const s = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  s.setAttribute("viewBox", "0 0 24 24");
  s.setAttribute("aria-hidden", "true");
  s.setAttribute("class", "map-icon");
  s.innerHTML = ICONS[name];
  return s;
}
/** The collections on the map, to find the one a feature opened by its IRI lies in. */
let drawn = [];
/** Whether the map has loaded, so layers can be added to it. */
let loaded = false;
/** The base map under the layers (one of `basemapChoices`), which the detail panel's map
 *  uses too (#742). */
let basemapNow = null;
/** The detail panel's frame, while it shows a feature. */
let detailFrame = null;
/** What had the focus before the detail panel took it, and gets it back when it closes. */
let detailBack = null;

function loadLibrary() {
  if (lib) return Promise.resolve(lib);
  const css = document.createElement("link");
  css.rel = "stylesheet";
  css.href = ui.ctx.vendor("maplibre/maplibre-gl.css");
  document.head.append(css);
  return import(ui.ctx.vendor("maplibre/maplibre-gl.mjs")).then((m) => (lib = m.Map ? m : m.default));
}

/** The caller's headers for the dataset's own URLs (the admin token, "view as"). */
const headers = () => ui.viewAs.headers();
/** Whether `url` goes to this server: this page's origin, or the server a static bundle of the
 *  tools reads from (#47). */
const sameOrigin = (url) => {
  try {
    const origin = new URL(url, location.href).origin;
    return origin === location.origin || origin === window.ttServerOrigin?.();
  } catch (e) { return false; }
};
async function getJson(url) {
  const r = await ui.fetch(url, { headers: { Accept: "application/json", ...headers() } });
  // The map's style, facets and search say the tile version on the way (#869).
  if (r.ok && map && !preview) takeVersion(r.headers.get("TripleTrail-Tile-Version"));
  if (!r.ok) {
    // The OGC API's errors are problems (RFC 9457, #659): their detail says what is wrong.
    const text = (await r.text()).trim();
    let said = text;
    try { const p = JSON.parse(text); if (p && typeof p.detail === "string") said = p.detail; } catch (e) { /* text */ }
    throw new Error(said || r.statusText);
  }
  return r.json();
}
const service = (ds, path) => "/" + encodeURIComponent(ds) + "/" + path;
/** A query's answer from the dataset, as SPARQL JSON, with the caller's headers. */
async function sparqlJson(ds, query) {
  const r = await ui.fetch(service(ds, "sparql"), { method: "POST", body: new URLSearchParams({ query }),
    headers: { Accept: "application/sparql-results+json", ...headers() } });
  if (!r.ok) throw new Error((await r.text()).trim() || r.statusText);
  return r.json();
}

// ---------- which datasets have something to map (#1115) ----------
/** Per dataset, whether its map has a layer: asked once, and set again each time its map opens. */
/** `url` on this page's own host, by this page's own scheme and port (#1213). */
function ownOrigin(url) {
  const m = /^https?:\/\/([^/]+)(\/.*)?$/.exec(url);
  return m && m[1] === location.host ? location.origin + (m[2] || "/") : url;
}

const layered = new Map();
let datasetNames = [];
function hasLayers(ds) {
  if (!layered.has(ds)) {
    layered.set(ds, ui.fetch(service(ds, "tiles/style.json"), { headers: { Accept: "application/json", ...headers() } })
      .then((r) => (r.ok ? r.json() : null))
      .then((style) => !!(style && style.metadata && (style.metadata["tripletrail:collections"] || []).length))
      .catch(() => false));
  }
  return layered.get(ds);
}
/**
 * The dataset to open when none is named: the server's --default-dataset when it names one the
 * viewer may see; else the first that has layers, else the first.
 */
async function firstWithLayers(datasets) {
  const preferred = ui.preferred(datasets);
  if (datasets.includes(document.documentElement.dataset.defaultDataset)) return preferred;
  const order = [preferred, ...datasets.filter((d) => d !== preferred)];
  const answers = await Promise.all(order.map(hasLayers));
  return order[answers.indexOf(true)] ?? preferred;
}

async function render(shared, args) {
  ui = shared;
  const root = page();
  let datasets = [];
  try {
    datasets = (await ui.api("GET", ui.ctx.datasets)).datasets.map((d) => d.name);
  } catch (e) { ui.fail(e); }
  let name = args[0] ? decodeURIComponent(args[0]) : null;
  if (ui.unknownDataset?.(name, datasets)) return;
  datasetNames = datasets;
  // No dataset named: the one shown last, else one with something to map (#1115).
  if (!name || !datasets.includes(name)) name = datasets.includes(shown) ? shown : datasets.length ? await firstWithLayers(datasets) : null;
  if (!name) {
    leave();
    root.replaceChildren(el("p", { class: "muted loading" }, "No dataset to map yet."));
    return;
  }
  // Proposed shapes to draw with instead of the dataset's own (#146), from the Workbench.
  const wanted = new URLSearchParams(location.search).get("preview");
  const previewId = wanted && /^[0-9a-f]{32}$/.test(wanted) ? wanted : null;
  // The shapes profiles to draw with (#1367): the server refuses one it does not know.
  const wantedProfiles = new URLSearchParams(location.search).getAll("profile").filter(Boolean);
  if (name === shown && previewId === preview && wantedProfiles.join(" ") === profiles.join(" ")
    && map && root.querySelector(".map-canvas")) return;
  leave();
  shown = name;
  preview = previewId;
  profiles = wantedProfiles;
  const select = el("select", { id: "map-ds", onchange: (e) => ui.go("map/" + encodeURIComponent(e.target.value)) },
    datasets.map((d) => el("option", { value: d, selected: d === name }, d)));
  const status = el("span", { class: "muted small", id: "map-status" });
  const layers = el("div", { class: "map-layers", id: "map-layers" }, el("p", { class: "muted small" }, "Loading the layers…"));
  const views = el("div", { class: "map-views", hidden: true });
  const canvas = el("div", { class: "map-canvas", id: "map-canvas" });
  const found = el("ul", { class: "map-found card", id: "map-found", hidden: true });
  const find = el("input", { type: "search", class: "map-find", placeholder: "Find a feature by name…", "aria-label": "Find a feature by name",
    "aria-controls": "map-found", autocomplete: "off" });
  root.replaceChildren(
    el("div", { class: "query-bar" },
      // In the tools app the header's picker is the dataset's (#1418).
      ui.ctx.app === "tools" ? null : el("label", {}, "Dataset ", select),
      el("span", { class: "map-find-wrap" }, find, found),
      status,
      el("span", { class: "grow" }),
      preview ? el("span", { class: "map-preview", role: "status" }, "Preview of proposed shapes, not saved. ",
        el("a", { href: ui.ctx.link("map", name) }, "The dataset's own map")) : null,
      // What the OGC API is and how to use it in a GIS (map-ogc.js, #1215).
      el("button", { type: "button", class: "btn", id: "map-ogc-btn", title: "Use this map's layers in QGIS and other GIS tools (OGC API – Features)",
        onclick: () => MapOgc.open({ ui, ds: name, shown: () => (ogcShown ? ogcShown() : []) }) }, "OGC API"),
      // The admin Workbench's AI assistant: not for the tools app's readers (#1417).
      ui.ctx.app === "tools" ? null
        : el("a", { class: "btn", href: ui.ctx.link("workbench", null, "configure=" + encodeURIComponent(name)), "data-route": "", title: "Change what the map shows by asking an AI model, with your own key, in a new workspace" }, "Configure with AI")),
    el("div", { class: "map-wrap" }, el("aside", { class: "map-side card" }, views, el("h3", {}, "Layers"), layers,
      // The map as text (#46): the features drawn in view, for a screen reader and the
      // keyboard; one opens beside the map as a click on it does.
      el("details", { class: "map-inview", id: "map-inview", ontoggle: (e) => { if (e.target.open) inView(); } },
        el("summary", {}, "Features in view"),
        el("p", { class: "muted small map-inview-status", role: "status" }),
        el("ul", { class: "map-inview-list" }))), canvas,
      el("aside", { class: "map-detail card", id: "map-detail", hidden: true })));
  let style;
  try {
    await loadLibrary();
    style = await getJson(service(name, tilesPath("style.json")));
  } catch (e) {
    canvas.replaceChildren(el("p", { class: "error loading" }, "The map could not start: " + (e.message || e)));
    return;
  }
  if (shown !== name) return;
  // The style names the tiles by the server's address as the server saw the request. Behind
  // a proxy that ends TLS and passes the request on as plain HTTP, that is http:// while
  // this page is https://, and a browser fetches no http:// tiles for an https:// page: the
  // layers listed their counts but drew nothing (#1213). Tiles of this page's own host are
  // asked as the page itself was.
  style.sources.tripletrail.tiles = style.sources.tripletrail.tiles.map(ownOrigin);
  const collections = (style.metadata && style.metadata["tripletrail:collections"]) || [];
  if (!preview) layered.set(name, Promise.resolve(collections.length > 0));
  tileVersion = (style.metadata && style.metadata["tripletrail:tileVersion"]) || null;
  if (tileVersion) {
    followVersion(name);
    catchUp(false).catch(() => { /* asked again with the next check */ });
  }
  drawn = collections;
  labelStrip = null;
  try {
    const strip = style.metadata && style.metadata["tripletrail:labelStrip"];
    if (strip) labelStrip = new RegExp(strip, "gu");
  } catch (e) { /* a pattern JavaScript reads otherwise strips nothing */ }
  // The link's hidden layers and filters, drawn from the start.
  const state = readState(collections);
  ogcShown = () => collections.filter((c) => !state.hidden.has(c.id));
  when = new URLSearchParams(location.search).get("datetime") || "";
  // The base maps to switch between, and the one the link, or this browser last, picked.
  const basemaps = basemapChoices(style);
  const stored = (() => { try { return localStorage.getItem(BASEMAP_KEY); } catch (e) { return null; } })();
  // The server's own first; with `--map-tiles none`, none until a viewer picks one.
  const first = basemaps.some((b) => b.key === "map") ? "map" : "none";
  state.basemap = [state.basemap, stored].find((k) => k && basemaps.some((b) => b.key === k)) || first;
  state.defaultBasemap = first;
  basemapNow = basemaps.find((b) => b.key === state.basemap);
  useBasemap(style, basemapNow);
  const tiles = style.sources.tripletrail.tiles[0];
  const q = filterQuery(state.chosen, state.colors, state.area);
  if (q) style.sources.tripletrail.tiles = [withQuery(withVersion(tiles), q)];
  for (const l of style.layers) {
    if (l.source === "tripletrail" && state.hidden.has(l["source-layer"])) l.layout = { ...(l.layout || {}), visibility: "none" };
  }
  // The page's own background when there is no base map.
  const bg = getComputedStyle(document.body).backgroundColor;
  for (const l of style.layers) if (l.type === "background" && bg) l.paint = { "background-color": bg };
  const positioned = /^#\d/.test(location.hash);
  map = new lib.Map({
    container: canvas,
    style,
    hash: true,
    center: startOf(name) ? startOf(name).center : [0, 20],
    zoom: startOf(name) ? startOf(name).zoom : 1,
    // The caller's headers (a key, #44) only to this server: the origin compared whole, as a
    // host that only begins with this one's text is another.
    // MapLibre's workers fetch past base.js: the request goes where the page's would (#47),
    // with the dataset's shapes profile (#1401).
    transformRequest: (asked) => {
      const p = ui.profiled(asked);
      const url = window.ttUrl?.(p) ?? p;
      return sameOrigin(url) ? { url, headers: headers() } : { url };
    },
  });
  loaded = false;
  map.once("load", () => { loaded = true; });
  // The tools: an area to filter by (in the link as area, rel and dist), measuring.
  tools = MapTools.panel({ map, ui, icon, getArea: () => state.area, setArea: (area) => apply({ area }),
    layers: collections.map((c) => ({ id: c.id, title: c.title })),
    sparql: (query) => sparqlJson(name, query) });
  if (tools) map.once("load", () => tools.attach());
  map.addControl(new lib.NavigationControl(), "top-right");
  map.addControl(mapButtons(name, basemaps, state), "top-right");
  if (tools) map.addControl(tools.control, "top-right");
  // The time shown, the PNG export and the citation (map-share.js, #37).
  const share = MapShare.controls({
    map, ui, ds: name, collections, version: style.metadata && style.metadata["tripletrail:dataVersion"],
    getTime: () => when,
    setTime: (datetime) => { when = datetime; apply({}); },
    extents: () => timeExtents(name, collections),
    shown: () => collections.filter((c) => !state.hidden.has(c.id)),
    layer: (c) => layerQuery(name, c, state),
  });
  if (share) map.addControl(share.control, "top-right");
  let versionBefore = tileVersion;
  refresher = MapRefresh.control({
    ui, icon, menu: menuButton, every: state.refresh, version: tileVersion,
    setEvery: (every) => { state.refresh = every; writeState(state); },
    askVersion: async () => {
      versionBefore = tileVersion;
      const out = await getJson(service(name, "tiles/version"));
      return preview ? null : out.tileVersion;
    },
    reload: (asked) => reload(versionBefore, asked),
  });
  map.addControl(refresher.control, "top-right");
  map.addControl(refresher.line, "bottom-left");
  // What the layers shown hold in view, per layer and facet value, to download (#1214).
  overview = MapOverview.control({
    map, ui, ds: name,
    shown: () => collections.filter((c) => !state.hidden.has(c.id)),
    filters: () => new URLSearchParams(filterQuery(state.chosen, {}, state.area)),
    facetsUrl: (q) => service(name, tilesPath("facets?" + q)),
    items: (c) => ogcItems(name, c, state.chosen, "json", state.area),
    idBase: style.metadata && style.metadata["tripletrail:idBase"],
    getJson,
  });
  if (overview) map.addControl(overview.control, "top-left");
  // Fullscreen takes the layer list and the detail panel along.
  map.addControl(new lib.FullscreenControl({ container: canvas.parentElement }), "top-right");
  map.addControl(new lib.ScaleControl(), "bottom-left");
  const ids = new Set(style.layers.filter((l) => l.source === "tripletrail").map((l) => l.id));
  // A view picked: its layers, filters and colours, on the map as it is.
  const apply = (next) => {
    Object.assign(state, next);
    const q = filterQuery(state.chosen, state.colors, state.area);
    styled((m) => {
      for (const c of collections) {
        for (const [kind, property] of [["fill", "fill-color"], ["line", "line-color"], ["point", "circle-color"]]) {
          const id = c.id + "-" + kind;
          if (!m.getLayer(id)) continue;
          m.setLayoutProperty(id, "visibility", state.hidden.has(c.id) ? "none" : "visible");
          m.setPaintProperty(id, property, c.color);
        }
      }
      setTiles(m, [withQuery(withVersion(tiles), q)]);
    });
    writeState(state);
    legend(layers, collections, name, tiles, state);
  };
  state.views = (style.metadata && style.metadata["tripletrail:views"]) || [];
  state.onlyShaped = !!style.metadata && style.metadata["tripletrail:generatedShapes"] === false;
  viewPicker(views, state.views, collections, state, apply);
  legend(layers, collections, name, tiles, state);
  zoomNote = () => {
    const z = map.getZoom();
    for (const row of layers.querySelectorAll("[data-min]")) row.classList.toggle("map-off", z < Number(row.dataset.min));
    status.textContent = `zoom ${z.toFixed(1)}` + (nothing ? ", no features to show" : seeking ? ", finding where the data is…" : "");
  };
  map.on("zoomend", zoomNote);
  map.on("load", zoomNote);
  let warned = false;
  map.on("error", (e) => {
    const s = e && e.error && e.error.status;
    if (s === 413 && !warned) { warned = true; ui.toast("A tile has too many features to draw here: zoom in.", "bad"); }
  });
  const pickable = () => [...ids].filter((id) => map.getLayer(id) && map.getLayoutProperty(id, "visibility") !== "none");
  map.on("mousemove", (e) => {
    if (tools && tools.busy()) return;
    const hits = map.queryRenderedFeatures(box(e.point, 3), { layers: pickable() });
    map.getCanvas().style.cursor = hits.length ? "pointer" : "";
  });
  map.on("click", (e) => { if (!(tools && tools.click(e))) pick(name, e, collections, pickable()); });
  inViewOf = { ds: name, collections, layers: pickable };
  map.on("idle", () => inView());
  map.on("sourcedata", (e) => { if (e.sourceId === "tripletrail" && e.tile) newTiles = true; });
  settle(map);
  // Right-click or long press: a menu for that place (map-context.js, #1216).
  MapContext.attach({ map, ui, tools, busy: () => !!(tools && tools.busy()),
    hasFeatures: (point) => map.queryRenderedFeatures(box(point, 4), { layers: pickable() }).length > 0,
    whatsHere: (point, p) => pick(name, { point, lngLat: { lng: p[0], lat: p[1] } }, collections, pickable()) });
  searchBox(name, find, found, collections);
  if (!positioned) fit(name);
  // The link's open feature (`feature=IRI`), beside the map again.
  const open = new URLSearchParams(location.search).get("feature");
  if (open) {
    detail(name, open, short(open), undefined, { focus: false });
    labels(name, [open]).then((found) => {
      for (const [iri, label] of found) for (const t of document.querySelectorAll("#map-detail .map-detail-head strong")) if (t.title === iri) t.textContent = label;
    }).catch(() => { /* the short name stays */ });
  }
}

/** The base maps a viewer can pick: the server's (`tripletrail:basemaps`), the first also in
 *  grey so coloured features stand out, and none (the page's own background). */
function basemapChoices(style) {
  // The tools app's own base maps (`--tools-config`, #45), else the server's.
  // Their credit is text, which MapLibre would read as HTML.
  const text = (t) => String(t || "").replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  const own = ui && Array.isArray(ui.basemaps) ? ui.basemaps.map((b) => ({ ...b, attribution: text(b.attribution) })) : null;
  const listed = (own || (style.metadata && style.metadata["tripletrail:basemaps"]) || []).filter((b) => b && b.key && b.tiles);
  const out = [];
  listed.forEach((b, i) => {
    out.push(b);
    if (i === 0) out.push({ ...b, key: "grey", title: b.title + " in grey", grey: true });
  });
  out.push({ key: "none", title: "No base map", tiles: null, attribution: "" });
  return out;
}

/** Puts base map `b` under the layers of a style not drawn yet. */
function useBasemap(style, b) {
  delete style.sources.basemap;
  style.layers = style.layers.filter((l) => l.id !== "basemap");
  if (!b || !b.tiles) return;
  style.sources.basemap = basemapSource(b);
  // Over the plain background, if the style has one, under everything else.
  const at = style.layers.findIndex((l) => l.type !== "background");
  style.layers.splice(at < 0 ? style.layers.length : at, 0, basemapLayer(b));
}
const basemapSource = (b) => ({ type: "raster", tiles: [b.tiles], tileSize: 256, maxzoom: b.maxzoom ?? 19, attribution: b.attribution || "" });
const basemapLayer = (b) => ({ id: "basemap", type: "raster", source: "basemap", paint: b.grey ? { "raster-saturation": -1, "raster-contrast": -0.1 } : {} });

/** Swaps the base map under the layers on the map (its credit goes with its source). */
function switchBasemap(b, state) {
  if (map.getLayer("basemap")) map.removeLayer("basemap");
  if (map.getSource("basemap")) map.removeSource("basemap");
  if (b.tiles) {
    map.addSource("basemap", basemapSource(b));
    const below = map.getStyle().layers.find((l) => l.type !== "background");
    map.addLayer(basemapLayer(b), below && below.id);
  }
  state.basemap = b.key;
  basemapNow = b;
  // The detail panel's map follows (describe-map.js).
  try { detailFrame?.contentWindow?.ttDescribeMap?.basemap(panelBasemap(b)); } catch (e) { /* not loaded yet */ }
  try { localStorage.setItem(BASEMAP_KEY, b.key); } catch (e) { /* the link still has it */ }
  writeState(state);
}

/** Base map `b` as the describe page's map takes it: its tiles (none: no base map), credit and
 *  whether in grey. */
const panelBasemap = (b) => ({ tiles: (b && b.tiles) || "", attribution: (b && b.tiles && b.attribution) || "", grey: !!(b && b.grey) });

/** The describe page `html` with its map (`#mg-live-map`) set to the Map page's base map and
 *  drawing in `colour`, before it runs: so it fetches no other base map's tiles (#742). */
function withPanelMap(html, colour) {
  const b = panelBasemap(basemapNow);
  const attr = (v) => String(v).replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");
  return html.replace(/<div class="live-map" id="mg-live-map"[^>]*>/, (tag) => {
    let out = tag.replace(/ data-(tiles|attribution|grey|colour)="[^"]*"/g, "");
    const add = (b.tiles ? ` data-tiles="${attr(b.tiles)}" data-attribution="${attr(b.attribution)}"` : "") +
      (b.grey ? ' data-grey=""' : "") + (colour ? ` data-colour="${attr(colour)}"` : "");
    return out.replace(/ id="mg-live-map"/, (id) => id + add);
  });
}

/** The map's own buttons, under its zoom: the full extent of the data, and the base map menu. */
function mapButtons(ds, basemaps, state) {
  const box = el("div", { class: "maplibregl-ctrl maplibregl-ctrl-group map-ctrl" });
  const extent = el("button", { type: "button", class: "map-ctrl-btn", title: "Zoom to all the data", "aria-label": "Zoom to all the data",
    onclick: () => fit(ds, true) }, icon("extent"));
  box.append(extent);
  if (basemaps.length < 2) return { onAdd: () => box, onRemove: () => box.remove() }; // none to pick
  const menu = menuButton({ name: "Base map", icon: "layers", choices: basemaps, current: () => state.basemap,
    pick: (key) => switchBasemap(basemaps.find((b) => b.key === key), state) });
  box.append(menu.wrap);
  return { onAdd: () => box, onRemove: () => { menu.remove(); box.remove(); } };
}

/** A button of the map called `name` that opens a menu of `choices` ({key, title}), one of them
 *  `current()`; choosing one calls `pick(key)`. `remove()` ends its listener. */
function menuButton({ name, icon: drawing, id, choices, current, pick }) {
  const menu = el("div", { class: "map-basemaps card", role: "menu", "aria-label": name, hidden: true });
  const open = el("button", { type: "button", class: "map-ctrl-btn", id, title: name, "aria-label": name, "aria-haspopup": "menu", "aria-expanded": "false" }, icon(drawing));
  const wrap = el("div", { class: "map-basemap-wrap" }, open, menu);
  const close = () => { menu.hidden = true; open.setAttribute("aria-expanded", "false"); };
  const fill = () => menu.replaceChildren(el("div", { class: "map-basemaps-head small muted" }, name),
    ...choices.map((c) => el("button", { type: "button", role: "menuitemradio", class: "map-basemap", "aria-checked": String(c.key === current()),
      onclick: () => { pick(c.key); close(); open.focus(); } }, c.title)));
  open.addEventListener("click", () => {
    if (!menu.hidden) return close();
    fill();
    menu.hidden = false;
    open.setAttribute("aria-expanded", "true");
    const on = menu.querySelector('[aria-checked="true"]') || menu.querySelector("button");
    if (on) on.focus();
  });
  menu.addEventListener("keydown", (e) => {
    const items = [...menu.querySelectorAll("button")];
    const i = items.indexOf(document.activeElement);
    if (e.key === "Escape") { close(); open.focus(); }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      items[(i + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length].focus();
    }
  });
  const outside = (e) => { if (!wrap.contains(e.target)) close(); };
  document.addEventListener("pointerdown", outside);
  return { wrap, button: open, remove: () => document.removeEventListener("pointerdown", outside) };
}

/** The search box: the features whose labels hold the words typed (the server's full-text
 *  search), best first; one chosen goes on the map, its layer shown, and opens beside it. */
function searchBox(ds, input, list, collections) {
  const byId = new Map(collections.map((c) => [c.id, c]));
  let timer = null;
  let asked = 0;
  const close = () => { list.hidden = true; list.replaceChildren(); };
  const go = (r) => {
    close();
    input.value = r.label;
    const c = byId.get(r.collection);
    const [w, s, e, n] = r.bbox;
    const minZoom = (c && c.minZoom) || 0;
    detail(ds, r.iri, r.label, r.collection, { back: input });
    // On a phone, into the part of the map above the sheet.
    const under = covered();
    const padding = under ? { top: 40, left: 40, right: 40, bottom: under + 40 } : 80;
    map.fitBounds([[w, s], [e, n]], { padding, maxZoom: Math.max(15, minZoom), minZoom, duration: 600 });
    // Its layer on, if it was hidden.
    const eye = c && document.querySelector(`.map-entry[data-id="${CSS.escape(c.id)}"] .map-eye[aria-pressed="false"]`);
    if (eye) eye.click();
  };
  const ask = async () => {
    const q = input.value.trim();
    const mine = ++asked;
    if (q.length < 2) return close();
    let out;
    try {
      out = await getJson(service(ds, tilesPath("search?q=" + encodeURIComponent(q))));
    } catch (e) {
      if (mine !== asked) return;
      list.replaceChildren(el("li", { class: "muted small" }, "Search is not available: " + (e.message || e)));
      list.hidden = false;
      return;
    }
    if (mine !== asked) return;
    const results = out.results || [];
    list.replaceChildren(...(results.length ? results.map((r) => {
      const c = byId.get(r.collection) || { title: r.collection, color: "#888" };
      return el("li", {}, el("button", { type: "button", class: "map-found-item", title: r.iri, onclick: () => go(r) },
        el("span", { class: "map-swatch", style: "background:" + c.color }),
        el("span", { class: "map-name" }, r.label), el("span", { class: "muted small" }, " " + c.title)));
    }) : [el("li", { class: "muted small" }, "No feature has those words in its name.")]));
    list.hidden = false;
  };
  input.addEventListener("input", () => { clearTimeout(timer); timer = setTimeout(ask, 250); });
  input.addEventListener("keydown", (e) => {
    if (e.key === "Escape") close();
    if (e.key === "Enter") {
      e.preventDefault();
      clearTimeout(timer);
      const first = list.querySelector(".map-found-item");
      if (first && !list.hidden) first.click(); else ask();
    }
    if (e.key === "ArrowDown") { const first = list.querySelector(".map-found-item"); if (first) { e.preventDefault(); first.focus(); } }
  });
  list.addEventListener("keydown", (e) => {
    const items = [...list.querySelectorAll(".map-found-item")];
    const i = items.indexOf(document.activeElement);
    if (e.key === "ArrowDown" && i >= 0 && i < items.length - 1) { e.preventDefault(); items[i + 1].focus(); }
    if (e.key === "ArrowUp") { e.preventDefault(); (i > 0 ? items[i - 1] : input).focus(); }
    if (e.key === "Escape") { close(); input.focus(); }
  });
  document.addEventListener("click", (e) => { if (!input.parentElement.contains(e.target)) close(); });
}

/** The map views of the shapes (`tts:MapView`), when there are any: picking one shows its
 *  layers only, with its filters and colours (`apply` puts them on the map); "All layers"
 *  shows every layer unfiltered. The link keeps the view's key. */
function viewPicker(target, views, collections, state, apply) {
  if (!views.length) return;
  const current = views.find((v) => v.key === state.view);
  const about = el("p", { class: "muted small" }, (current && current.description) || "");
  const pick = (key) => {
    const v = views.find((x) => x.key === key);
    const next = { hidden: new Set(), chosen: Object.create(null), colors: Object.create(null), view: v ? v.key : "" };
    if (v) {
      const shows = new Set(v.collections);
      for (const c of collections) if (!shows.has(c.id)) next.hidden.add(c.id);
      for (const [id, keys] of Object.entries(v.filters || {})) {
        const mine = (next.chosen[id] = Object.create(null));
        for (const [key, choice] of Object.entries(keys)) {
          mine[key] = Array.isArray(choice) ? new Set(choice.map(String)) : { min: String(choice.min ?? ""), max: String(choice.max ?? "") };
        }
      }
      for (const [id, key] of Object.entries(v.colors || {})) next.colors[id] = key;
    }
    about.textContent = (v && v.description) || "";
    apply(next);
  };
  const select = el("select", { id: "map-view", onchange: (e) => pick(e.target.value) },
    el("option", { value: "" }, "All layers"),
    views.map((v) => el("option", { value: v.key, selected: current && v.key === current.key, title: v.description || "" }, v.title)));
  target.replaceChildren(el("label", { class: "small" }, "View ", select), about);
  target.hidden = false;
}

function box(p, r) { return [[p.x - r, p.y - r], [p.x + r, p.y + r]]; }

/** A facet's choice as query parameters: values, a range's `.min` and `.max`, or text's
 *  `.text`. */
function appendChoice(q, prefix, key, choice) {
  if (choice instanceof Set) for (const v of choice) q.append(prefix + key, v);
  else if ("text" in choice) q.append(prefix + key + ".text", choice.text);
  else for (const end of ["min", "max"]) if (choice[end] !== "") q.append(prefix + key + "." + end, choice[end]);
}

/** The filters of all collections as the `all` tiles take them, the facets the
 *  collections are coloured by (`color.{id}={key}`), and the area they are filtered by. */
function filterQuery(chosen, colors, area) {
  const q = new URLSearchParams();
  for (const [id, keys] of Object.entries(chosen)) for (const [key, choice] of Object.entries(keys)) appendChoice(q, id + ".", key, choice);
  for (const [id, key] of Object.entries(colors || {})) q.append("color." + id, key);
  appendArea(q, area);
  if (when) q.set("datetime", when);
  return q.toString();
}

/** The area filter, {area, rel, dist} or null, as the tiles, facets and OGC API take it.
 *  An area of another layer (`layer:{id}`, select by location) takes that layer's filters
 *  along, `{id}.{key}`, from `chosen` (the tiles have them all already). */
function appendArea(q, area, chosen) {
  if (!area || !area.area) return;
  const layer = /^layer:(.+)$/.exec(area.area);
  if (layer && chosen && chosen[layer[1]]) {
    for (const [key, choice] of Object.entries(chosen[layer[1]])) appendChoice(q, layer[1] + ".", key, choice);
  }
  q.set("area", area.area);
  if (area.rel && area.rel !== "intersects") q.set("rel", area.rel);
  if (area.rel === "dwithin") q.set("dist", String(area.dist));
}

/** The hidden layers and the filters of the page's link: {hidden: Set of ids, chosen:
 *  {id: {key: Set of values | {min, max}}}}. Unknown collections are left out. */
function readState(collections) {
  const ids = new Set(collections.map((c) => c.id));
  const params = new URLSearchParams(location.search);
  const hidden = new Set((params.get("hide") || "").split(",").filter((id) => ids.has(id)));
  const chosen = Object.create(null);
  const colors = Object.create(null);
  for (const [name, value] of params) {
    if (name.startsWith("color.")) {
      // The first, as the tiles take it.
      if (ids.has(name.slice(6)) && value && !(name.slice(6) in colors)) colors[name.slice(6)] = value;
      continue;
    }
    const dot = name.indexOf(".");
    const id = name.slice(0, dot);
    if (dot < 1 || !ids.has(id) || value === "") continue;
    let key = name.slice(dot + 1);
    const end = /\.(min|max|text)$/.exec(key);
    // Names that would reach Object.prototype through a plain object.
    if (["__proto__", "constructor", "prototype"].includes(end ? key.slice(0, -end[0].length) : key)) continue;
    const keys = (chosen[id] = chosen[id] || Object.create(null));
    if (end && end[1] === "text") {
      key = key.slice(0, -end[0].length);
      if (!keys[key]) keys[key] = { text: value };
    } else if (end) {
      key = key.slice(0, -end[0].length);
      const range = keys[key] instanceof Set || (keys[key] && "text" in keys[key]) ? null : (keys[key] = keys[key] || { min: "", max: "" });
      if (range) range[end[1]] = value;
    } else {
      const set = keys[key] instanceof Set ? keys[key] : keys[key] ? null : (keys[key] = new Set());
      if (set) set.add(value);
    }
  }
  // The area: dist only with rel=dwithin, as the server takes them.
  const at = (params.get("area") || "").trim();
  const rel = (params.get("rel") || "intersects").trim().toLowerCase();
  const dist = Number(params.get("dist"));
  const area = !at ? null : rel === "dwithin" ? (dist >= 0 ? { area: at, rel, dist } : null) : { area: at, rel };
  // The name of the feature that is the area: for the reader only, no request has it.
  const label = params.get("area-label");
  if (area && label && /^(https?:|urn:)/i.test(at)) area.label = label;
  return { hidden, chosen, colors, area, view: params.get("view") || "", basemap: params.get("basemap") || "",
    refresh: MapRefresh.readEvery(params.get("refresh")) };
}

/** Writes the hidden layers, filters and colourings into the page's link, keeping the
 *  map's hash. */
function writeState({ hidden, chosen, colors, area, view, basemap, defaultBasemap, refresh }) {
  const q = new URLSearchParams(filterQuery(chosen, colors, area));
  if (area && area.label) q.set("area-label", area.label);
  if (hidden.size) q.set("hide", [...hidden].join(","));
  if (view) q.set("view", view);
  if (basemap && basemap !== defaultBasemap) q.set("basemap", basemap);
  if (refresh) q.set("refresh", refresh);
  if (preview) q.set("preview", preview);
  for (const p of profiles) q.append("profile", p);
  const open = new URLSearchParams(location.search).get("feature");
  if (open) q.set("feature", open);
  const search = q.toString();
  history.replaceState(history.state, "", location.pathname + (search ? "?" + search : "") + location.hash);
  // The filters, the area or the layers shown changed: the overview counts again.
  if (overview) overview.update();
}

/** A collection's filters as CQL2 text for the OGC API: values with `IN`, ranges with `>=`
 *  and `<=` (numbers as numbers, dates with DATE or TIMESTAMP). */
function cql(keys) {
  const text = (v) => "'" + String(v).replace(/'/g, "''") + "'";
  const bound = (v) => {
    if (/^-?\d+(\.\d+)?([eE][-+]?\d+)?$/.test(v)) return v;
    if (/^\d{4}-\d{2}-\d{2}$/.test(v)) return "DATE(" + text(v) + ")";
    if (/^\d{4}-\d{2}-\d{2}T/.test(v)) return "TIMESTAMP(" + text(v) + ")";
    return text(v);
  };
  const parts = [];
  for (const [name, choice] of Object.entries(keys || {})) {
    // A key that is no plain identifier is quoted.
    const key = /^[A-Za-z_][A-Za-z0-9_]*$/.test(name) ? name : '"' + name.replace(/"/g, '""') + '"';
    if (choice instanceof Set) parts.push(`${key} IN (${[...choice].map(text).join(", ")})`);
    else if ("text" in choice) parts.push(`CASEI(${key}) LIKE CASEI(${text("%" + choice.text.replace(/[\\%_]/g, "\\$&") + "%")})`); // % and _ as text
    else {
      if (choice.min !== "") parts.push(`${key} >= ${bound(choice.min)}`);
      if (choice.max !== "") parts.push(`${key} <= ${bound(choice.max)}`);
    }
  }
  return parts.join(" AND ");
}

/** The query page of `ds` opening `query` in a new tab (MatGUI reads `query` and
 *  `endpoint` from the link). */
function queryLink(ds, query) {
  const q = new URLSearchParams({ query, endpoint: new URL(service(ds, "sparql"), location.href).href });
  return ui.ctx.link("query", ds, q);
}

/** The collection's features in the OGC API, filtered as on the map: `f=html` for a page,
 *  `f=json` for a GIS. */
function ogcItems(ds, c, chosen, f, area) {
  const q = new URLSearchParams({ f });
  // An area drawn as WKT goes into the CQL2 filter (S_WITHIN, …), which any OGC API client
  // reads; a distance, a feature IRI or another layer has no CQL2 form and stays area=.
  const spatial = MapTools.geometry.cqlArea(area);
  const filter = [cql(chosen[c.id]), spatial].filter(Boolean).join(" AND ");
  if (filter) q.set("filter", filter);
  if (!spatial) appendArea(q, area, chosen);
  if (when) q.set("datetime", when);
  return new URL(service(ds, "ogc/collections/" + encodeURIComponent(c.id) + "/items?" + q), location.href).href;
}

/** The temporal extents of the collections with a time (#37), from the OGC API, each with the
 *  earliest and the latest time known when a side is open (#2257). */
async function timeExtents(ds, collections) {
  const out = [];
  for (const c of collections.filter((x) => x.time)) {
    try {
      const d = await getJson(service(ds, "ogc/collections/" + encodeURIComponent(c.id)));
      const temporal = d.extent && d.extent.temporal;
      for (const [start, end] of (temporal && temporal.interval) || []) out.push([start, end, temporal["tripletrail:known"]]);
    } catch (e) { /* a collection without its extent yet */ }
  }
  return out;
}

/** A layer as the map shows it, for a citation (#37): the SPARQL that picks its features
 *  under the filters (from its counts) and its OGC API items. */
async function layerQuery(ds, c, state) {
  const params = new URLSearchParams();
  for (const [key, choice] of Object.entries(state.chosen[c.id] || {})) appendChoice(params, "", key, choice);
  appendArea(params, state.area, state.chosen);
  if (when) params.set("datetime", when);
  const out = await getJson(service(ds, tilesPath("facets/" + encodeURIComponent(c.id) + (params.toString() ? "?" + params : ""))));
  // Its counts take a sample of the features; the citation names them all.
  return { sparql: (out.query || "").replace(/\s*LIMIT \d+\s*$/, ""), items: ogcItems(ds, c, state.chosen, "json", state.area) };
}

/** The layer list: a checkbox, colour and count per collection, greyed below its zoom, and
 *  its facets to filter it by. */
function legend(target, collections, ds, tiles, state) {
  if (!collections.length) {
    const shapes = state.onlyShaped && ui.ctx.link("shapes", ds);
    target.replaceChildren(state.onlyShaped
      ? el("p", { class: "muted small" }, "This dataset shows only the classes with shapes, and none with a geometry has one yet. ",
        shapes ? [el("a", { href: shapes, "data-route": "" }, "Add shapes or show every class"), "."] : "")
      : el("p", { class: "muted small" }, "Nothing with a geometry in this dataset: features need a GeoSPARQL geometry (geo:hasGeometry/geo:asWKT)."));
    // The datasets that do have layers, to go to (#1115).
    const others = datasetNames.filter((d) => d !== ds);
    Promise.all(others.map(hasLayers)).then((answers) => {
      const mapped = others.filter((d, i) => answers[i]);
      if (!mapped.length || shown !== ds || !target.isConnected) return;
      const links = [];
      mapped.forEach((d, i) => { if (i) links.push(", "); links.push(el("a", { href: ui.ctx.link("map", d), "data-route": "" }, d)); });
      target.append(el("p", { class: "small map-elsewhere" }, mapped.length === 1 ? "This dataset has layers: " : "These datasets have layers: ", ...links, "."));
    });
    return;
  }
  // Chosen values per collection and facet key: {id: {key: Set | {min, max}}}.
  const chosen = state.chosen;
  const hidden = state.hidden;
  // The values facet each collection is coloured by: {id: key}.
  const colors = state.colors;
  const append = appendChoice;
  // The count beside each layer, {id: {count, unlocated}}: what the map draws under the
  // filters and the area, from the facets (#464), whether its panel is open or not.
  const counts = new Map();
  const showCount = (c, out) => {
    const shown = counts.get(c.id);
    if (!shown) return;
    shown.count.classList.remove("map-counting");
    // Not counted within the query memory (#994): a dash, and why, as for a failed request.
    if (out.counted === false) {
      shown.count.textContent = "–";
      shown.count.title = "Not counted: " + (out.error || "too large for the query memory");
      shown.unlocated.textContent = "";
      shown.unlocated.hidden = true;
      return;
    }
    shown.count.removeAttribute("title");
    shown.count.textContent = ui.fmtNum(out.features);
    shown.features = out.features;
    const apart = typeof out.unlocated === "number" && out.unlocated > 0 ? out.unlocated : 0;
    shown.unlocated.textContent = apart ? `· ${ui.fmtNum(apart)} without a location` : "";
    shown.unlocated.hidden = !apart;
  };
  // Every layer's count at once, in requests of up to 64 collections; an answer to an older
  // area or filter is dropped. Until it comes, the number before shows dimmed.
  // Right after a write the server may answer the counts from before it, marked stale, while it
  // makes the new ones: those stay dimmed, and are asked again a few times.
  let counting = 0;
  // Layers without a feature (#2209): when all are, the map stops looking for them, and says
  // where their records are if it is in graphs that it does not draw.
  const emptyOnes = async (round) => {
    if (filterQuery(chosen, {}, state.area)) return;
    const empty = collections.filter((c) => counts.get(c.id)?.features === 0);
    nothing = empty.length === collections.length;
    zoomNote();
    target.querySelector(".map-in-graphs")?.remove();
    if (!empty.length) return;
    let classes;
    try { classes = (await getJson(service(ds, "search/classes"))).classes || []; } catch (e) { return; }
    const why = round === counting && elsewhere(classes.filter((c) => empty.some((x) => x.id === c.map)), ds);
    if (why) target.prepend(el("p", { class: "small map-in-graphs" }, why));
  };
  const recount = async (again = 0) => {
    const round = ++counting;
    let stale = false;
    for (const { count } of counts.values()) count.classList.add("map-counting");
    for (let i = 0; i < collections.length; i += 64) {
      const part = collections.slice(i, i + 64);
      const q = new URLSearchParams(filterQuery(chosen, {}, state.area));
      for (const c of part) q.append("collection", c.id);
      let out;
      try {
        out = await getJson(service(ds, tilesPath("facets?" + q)));
      } catch (e) {
        if (round !== counting) return;
        for (const c of part) {
          const shown = counts.get(c.id);
          if (!shown) continue;
          shown.count.classList.remove("map-counting");
          shown.count.textContent = "–";
          shown.count.title = "Not counted: " + (e.message || String(e));
        }
        continue;
      }
      if (round !== counting) return;
      for (const one of out.collections || []) {
        const c = part.find((x) => x.id === one.collection);
        if (c) showCount(c, one);
        if (c && one.stale) {
          stale = true;
          counts.get(c.id).count.classList.add("map-counting");
          counts.get(c.id).count.title = "Counted before the last change to the data";
        }
      }
    }
    if (!stale) emptyOnes(round);
    if (!stale || again >= COUNT_AGAIN.length) return;
    const next = () => {
      if (round !== counting || !target.isConnected) return;
      if (document.visibilityState !== "visible") {
        document.addEventListener("visibilitychange", next, { once: true });
        return;
      }
      recount(again + 1);
      if (overview) overview.update();
    };
    setTimeout(next, COUNT_AGAIN[again]);
  };
  const refilter = () => {
    const q = filterQuery(chosen, colors, state.area);
    styled((m) => setTiles(m, [withQuery(withVersion(tiles), q)]));
    writeState(state);
    recount();
  };
  // A collection's layers in its own colour, or in a colour per value of facet `f` (its
  // most frequent values; the others grey).
  const paint = (c, f) => {
    let color;
    let values;
    if (f && f.range) {
      // A colour per class, by the feature's highest number; features without one grey.
      values = rangeClasses(f);
      const steps = values.slice(0, -1).flatMap((k, i) => [k.upTo + 1e-9, values[i + 1].colour]);
      color = ["case", ["has", "value"], ["step", ["to-number", ["get", "value"]], values[0].colour, ...steps], OTHER_COLOUR];
    } else {
      values = f ? f.values.slice(0, VALUE_COLOURS.length) : [];
      const pairs = values.flatMap((v, i) => [v.value, VALUE_COLOURS[i]]);
      color = !f ? c.color : pairs.length ? ["match", ["get", "value"], ...pairs, OTHER_COLOUR] : OTHER_COLOUR;
    }
    styled((m) => {
      for (const [kind, property] of [["fill", "fill-color"], ["line", "line-color"], ["point", "circle-color"]]) {
        const id = c.id + "-" + kind;
        if (m.getLayer(id)) m.setPaintProperty(id, property, color);
      }
    });
    return values;
  };
  // Loads the open filters of each layer again.
  const loads = new Map();
  recountLayers = (panels) => {
    if (panels) for (const again of loads.values()) again();
    return recount();
  };
  // The eye of each layer, to show it as it turns on or off.
  const eyes = new Map();
  const toggle = (c, on) => {
    styled((m) => {
      for (const kind of ["fill", "line", "point"]) {
        const id = c.id + "-" + kind;
        if (m.getLayer(id)) m.setLayoutProperty(id, "visibility", on ? "visible" : "none");
      }
    });
    if (on) hidden.delete(c.id); else hidden.add(c.id);
    const eye = eyes.get(c.id);
    if (eye) eyeState(eye, c, on);
    writeState(state);
  };
  const eyeState = (eye, c, on) => {
    eye.setAttribute("aria-pressed", String(on));
    eye.title = (on ? "Hide " : "Show ") + c.title;
    eye.setAttribute("aria-label", eye.title);
    eye.replaceChildren(icon(on ? "eye" : "eyeOff"));
    eye.closest(".map-layer") && eye.closest(".map-layer").classList.toggle("map-hidden", !on);
  };
  const every = (on) => { for (const c of collections) if (hidden.has(c.id) === on) toggle(c, on); };
  const allNone = el("div", { class: "map-all" },
    el("button", { type: "button", class: "btn small", onclick: () => every(true), title: "Show every layer" }, "Show all"),
    el("button", { type: "button", class: "btn small", onclick: () => every(false), title: "Hide every layer" }, "Hide all"));
  // replaceChildren writes a null as the text "null" (#656), so the one-layer case spreads none.
  target.replaceChildren(...(collections.length > 1 ? [allNone] : []), ...collections.map((c) => {
    const eye = el("button", { type: "button", class: "map-eye", onclick: () => toggle(c, hidden.has(c.id)) });
    eyes.set(c.id, eye);
    const title = c.description ? c.title + ": " + c.description : c.title;
    // The class's instances until the facets answer, dimmed: they count features without a
    // geometry and ignore the filters and the area.
    const count = el("span", { class: "muted small num map-count map-counting" }, c.instances != null ? ui.fmtNum(c.instances) : "");
    const unlocated = el("span", { class: "muted small map-unlocated", hidden: true });
    counts.set(c.id, { count, unlocated });
    const panel = el("div", { class: "map-facets", hidden: true });
    // How many of its facets filter the layer, on its funnel.
    const badge = el("span", { class: "map-badge", hidden: true });
    const open = el("button", { class: "map-filter", type: "button", title: "Filter " + c.title + " by its values", "aria-label": "Filter " + c.title, "aria-expanded": "false" },
      icon("filter"), badge);
    const marked = () => {
      const n = Object.keys(chosen[c.id] || {}).length;
      badge.textContent = n ? String(n) : "";
      badge.hidden = !n;
      open.classList.toggle("on", n > 0);
      open.setAttribute("aria-label", "Filter " + c.title + (n ? `, ${n} filter${n > 1 ? "s" : ""} on` : ""));
    };
    marked();
    // Below the zoom it is drawn from: a magnifier zooms in to it.
    const zoomTo = c.minZoom ? el("button", { type: "button", class: "map-zoomto", title: `Zoom in to where ${c.title} is drawn (zoom ${c.minZoom})`,
      "aria-label": `Zoom in to where ${c.title} is drawn`, onclick: () => map && map.easeTo({ zoom: c.minZoom + 0.01 }) }, icon("zoomIn")) : null;
    const load = async () => {
      loads.set(c.id, () => { if (!panel.hidden) load(); });
      const params = new URLSearchParams();
      for (const [key, choice] of Object.entries(chosen[c.id] || {})) append(params, "", key, choice);
      // The colouring, for the counts of its legend.
      if (colors[c.id]) params.set("color", colors[c.id]);
      appendArea(params, state.area, chosen);
      if (when) params.set("datetime", when);
      panel.replaceChildren(el("p", { class: "muted small" }, "Counting…"));
      let out;
      try {
        out = await getJson(service(ds, tilesPath("facets/" + encodeURIComponent(c.id) + (params.toString() ? "?" + params : ""))));
      } catch (e) {
        panel.replaceChildren(el("p", { class: "error small" }, e.message || String(e)));
        return;
      }
      // Keys from a link that are no facet of the collection: the tiles ignore them, the
      // OGC API would refuse them.
      const known = new Set(out.facets.map((f) => f.key));
      const keys = chosen[c.id] || {};
      const unknown = Object.keys(keys).filter((k) => !known.has(k));
      if (unknown.length) {
        for (const k of unknown) delete keys[k];
        if (!Object.keys(keys).length) delete chosen[c.id];
        refilter();
      }
      // A colouring from a link by a key that is no values facet: the tiles leave it out.
      if (colors[c.id] && !out.facets.some((f) => f.key === colors[c.id] && !f.text)) {
        delete colors[c.id];
        refilter();
      }
      const filtered = Object.keys(chosen[c.id] || {}).length > 0;
      showCount(c, out);
      marked();
      facets(panel, c, out, filtered);
    };
    const facets = (target, c, out, filtered) => {
      // Facets with a choice first; those with one value tell what all features share.
      const ranges = out.facets.filter((f) => f.range && f.min != null && (f.min !== f.max || (chosen[c.id] || {})[f.key]));
      const lists = out.facets.filter((f) => !f.range && !f.text);
      const texts = out.facets.filter((f) => f.text);
      const searched = (f) => !!((chosen[c.id] || {})[f.key] || {}).text;
      const isName = (f) => /(^|[^a-z])(label|name|title)$/i.test(f.key) || /label|name|title/i.test(f.title);
      const textBoxes = (fs) => fs.map((f) => {
        const now = ((chosen[c.id] || {})[f.key] || {}).text || "";
        return el("label", { class: "map-text small" }, f.title,
          el("input", { type: "search", value: now, placeholder: "contains…", "aria-label": f.title + " contains",
            onchange: (e) => search(f, e.target.value) }));
      });
      const search = (f, value) => {
        const keys = (chosen[c.id] = chosen[c.id] || Object.create(null));
        if (value.trim()) keys[f.key] = { text: value.trim() }; else delete keys[f.key];
        if (!Object.keys(keys).length) delete chosen[c.id];
        refilter();
        load();
      };
      // The facets the picked view lists (tts:listsFacets) come first, in its order.
      const view = (state.views || []).find((v) => v.key === state.view);
      const listed = (view && view.facets && view.facets[c.id]) || [];
      const rank = (f) => { const i = listed.indexOf(f.key); return i < 0 ? Infinity : i; };
      const choice = lists.filter((f) => f.values.length > 1 || (chosen[c.id] || {})[f.key]);
      const same = lists.filter((f) => !choice.includes(f) && f.values.length === 1);
      const between = (f, end, value) => {
        const keys = (chosen[c.id] = chosen[c.id] || Object.create(null));
        const range = (keys[f.key] = keys[f.key] || { min: "", max: "" });
        range[end] = value;
        if (range.min === "" && range.max === "") delete keys[f.key];
        if (!Object.keys(keys).length) delete chosen[c.id];
        refilter();
        load();
      };
      // An end without a limit is the text INF.
      const isNumber = (v) => typeof v === "number" || v === "INF" || v === "-INF";
      const numeric = (f) => isNumber(f.min) && isNumber(f.max);
      const valuesBox = (f) => {
        const set = (chosen[c.id] || {})[f.key] || new Set();
        return el("details", { class: "map-facet", open: set.size > 0 || choice.length <= 3 },
          el("summary", {}, f.title, set.size ? el("span", { class: "muted small" }, ` (${set.size})`) : null),
          ...f.values.map((v) => el("label", { class: "map-value", title: v.value },
            el("input", { type: "checkbox", checked: set.has(v.value), onchange: (e) => pick(f, v, e.target.checked) }),
            el("span", { class: "map-name" }, valueWord(f, v)),
            el("span", { class: "muted small num" }, ui.fmtNum(v.count)))),
          f.more ? el("p", { class: "muted small" }, "The 50 most frequent values.") : null);
      };
      const rangeBox = (f) => {
        const range = (chosen[c.id] || {})[f.key] || { min: "", max: "" };
        const input = (end) => el("input", {
          type: "text", inputmode: numeric(f) ? "decimal" : null, class: "map-bound", value: range[end], placeholder: String(f[end]),
          "aria-label": f.title + (end === "min" ? " from" : " to"),
          onchange: (e) => {
            // A text box: one for numbers drops a decimal comma without a word (#2226).
            const value = numeric(f) ? pointed(e.target.value) : e.target.value.trim();
            const wrong = numeric(f) && isNaN(Number(value));
            e.target.setCustomValidity(wrong ? "A number, such as 22.5 or 22,5" : "");
            if (wrong) { e.target.reportValidity(); return; }
            e.target.value = value;
            between(f, end, value);
          },
          oninput: (e) => e.target.setCustomValidity(""),
        });
        const set = range.min !== "" || range.max !== "";
        return el("details", { class: "map-facet", open: set },
          el("summary", {}, f.title, el("span", { class: "muted small" }, set ? " (range)" : ` ${f.min} – ${f.max}${f.unit ? " " + f.unit : ""}`)),
          el("div", { class: "map-range" }, input("min"), el("span", { class: "muted" }, "–"), input("max"),
            el("span", { class: "muted small num" }, ui.fmtNum(f.count))));
      };
      const pick = (f, v, on) => {
        const keys = (chosen[c.id] = chosen[c.id] || Object.create(null));
        const set = (keys[f.key] = keys[f.key] || new Set());
        if (on) set.add(v.value); else set.delete(v.value);
        if (!set.size) delete keys[f.key];
        if (!Object.keys(keys).length) delete chosen[c.id];
        refilter();
        load();
      };
      const copy = async () => {
        const url = ogcItems(ds, c, chosen, "json", state.area);
        try {
          await navigator.clipboard.writeText(url);
          ui.toast("Copied the GeoJSON link of " + c.title + (filtered ? ", filtered" : "") + ": open it in QGIS or another GIS.");
        } catch (e) { ui.toast("Could not copy; the link is " + url, "bad"); }
      };
      // Colour by: the facets with a choice of values, and the ranges of numbers; those the
      // shapes suggest (tts:colorBy) first, lowest first.
      const suggested = (f) => (f.colorBy == null ? Infinity : f.colorBy);
      const colourable = [...choice, ...ranges.filter((f) => typeof f.min === "number" && typeof f.max === "number" && f.min < f.max)]
        .map((f, i) => [f, i]).sort((a, b) => suggested(a[0]) - suggested(b[0]) || a[1] - b[1]).map(([f]) => f);
      const by = colors[c.id] ? colourable.find((f) => f.key === colors[c.id]) || null : null;
      const coloured = paint(c, by);
      const unit = (f) => (f.unit ? " " + f.unit : "");
      const key = by && by.range ? el("ul", { class: "map-key" },
          ...coloured.map((k, i) => el("li", { class: "small" }, el("span", { class: "map-swatch", style: "background:" + k.colour }),
            el("span", { class: "map-name" }, (k.label ? k.label + " " : ""),
              el("span", { class: "muted" }, k.upTo != null ? "≤ " + fmtBound(k.upTo) + unit(by) : i ? "> " + fmtBound(coloured[i - 1].upTo) + unit(by) : "")),
            k.count != null ? el("span", { class: "muted small num" }, ui.fmtNum(k.count)) : null)),
          el("li", { class: "small muted" }, el("span", { class: "map-swatch", style: "background:" + OTHER_COLOUR }), el("span", { class: "map-name" }, "no number"),
            coloured.every((k) => k.count != null) ? el("span", { class: "small num" }, ui.fmtNum(Math.max(0, out.features - coloured.reduce((n, k) => n + k.count, 0)))) : null))
        : by ? el("ul", { class: "map-key" },
          ...coloured.map((v, i) => el("li", { class: "small" }, el("span", { class: "map-swatch", style: "background:" + VALUE_COLOURS[i] }),
            el("span", { class: "map-name", title: (v.label ? v.label + "\n" : "") + v.value }, valueWord(by, v)))),
          by.values.length > coloured.length || by.more ? el("li", { class: "small muted" }, el("span", { class: "map-swatch", style: "background:" + OTHER_COLOUR }), "other values") : null) : null;
      const colourBy = colourable.length ? el("div", { class: "map-colour" },
        el("label", { class: "small" }, "Colour by ",
          el("select", { onchange: (e) => {
            if (e.target.value) colors[c.id] = e.target.value; else { delete colors[c.id]; paint(c, null); }
            refilter();
            load();
          } }, el("option", { value: "" }, "one colour"),
          ...colourable.map((f) => el("option", { value: f.key, selected: by === f }, f.title + unit(f))))),
        key) : null;
      target.replaceChildren(...[
        colourBy,
        el("div", { class: "map-facet-tools" },
          filtered ? el("button", { class: "btn small", type: "button", onclick: () => { delete chosen[c.id]; refilter(); load(); } }, "Clear filters") : null,
          el("a", { class: "btn small", href: ogcItems(ds, c, chosen, "html", state.area), target: "_blank", rel: "noopener", title: "These features in the OGC API – Features" }, "OGC API"),
          el("button", { class: "btn small", type: "button", onclick: copy, title: "Copy the OGC API link of these features, as GeoJSON, for a GIS" }, "Copy GIS link"),
          c.class ? el("a", { class: "btn small", href: "#", title: "Find " + c.title + " in the area drawn or chosen, or in what the map shows without one, with conditions on any property, on the Search page",
            onclick: (e) => { e.preventDefault(); const to = searchArea(ds, c, state.area); location.href = window.ttUrl?.(to) ?? to; } }, "Search this area") : null,
          out.query ? el("a", { class: "btn small", href: queryLink(ds, out.query), target: "_blank", rel: "noopener", title: "These features as a SPARQL query, in a new query tab" }, "Query") : null),
        // Names first; other text, and any searched, fold away when unused.
        ...textBoxes(texts.filter((f) => isName(f) || searched(f))),
        texts.some((f) => !isName(f) && !searched(f)) ? el("details", { class: "map-facet" },
          el("summary", { class: "muted" }, `Search other text (${texts.filter((f) => !isName(f) && !searched(f)).length})`),
          ...textBoxes(texts.filter((f) => !isName(f) && !searched(f)))) : null,
        // The facets the picked view lists first, then the others: values before ranges.
        ...[...choice, ...ranges].map((f, i) => [f, i]).sort((a, b) => rank(a[0]) - rank(b[0]) || a[1] - b[1])
          .map(([f]) => (f.range ? rangeBox(f) : valuesBox(f))),
        same.length ? el("details", { class: "map-facet" },
          el("summary", { class: "muted" }, `Same for all (${same.length})`),
          ...same.map((f) => el("p", { class: "small map-same" }, el("span", { class: "muted" }, f.title + ": "), valueWord(f, f.values[0])))) : null,
        !out.facets.length ? el("p", { class: "muted small" }, "No facets: give a property shape an tts:facet.") : null,
      ].filter(Boolean));
    };
    open.addEventListener("click", () => {
      const show = panel.hidden;
      panel.hidden = !show;
      open.setAttribute("aria-expanded", String(show));
      if (show) load();
    });
    // A filter from the link: its counts and choices show at once.
    if (chosen[c.id] || colors[c.id]) {
      panel.hidden = false;
      open.setAttribute("aria-expanded", "true");
      load();
    }
    const row = el("div", { class: "map-entry", "data-id": c.id },
      el("div", { class: "map-layer", "data-min": String(c.minZoom || 0), title },
        eye,
        el("span", { class: "map-swatch", style: "background:" + c.color }), el("span", { class: "map-name" }, c.title),
        zoomTo,
        count,
        open),
      unlocated,
      panel);
    eyeState(eye, c, !hidden.has(c.id));
    return row;
  }));
  recount();
}

/** The Search page for collection `c`'s class in the area the map is filtered by, with its
 *  relation and distance (#1671), else within what the map shows. */
function searchArea(ds, c, area) {
  area = Where.fromMap(area, SearchMap.boxOf) || SearchMap.viewBox(map.getBounds().toArray().flat());
  return ui.ctx.link("search", ds, "m=" + encodeURIComponent(JSON.stringify({ class: c.class, where: [], show: [], area })));
}

// The start view the server gives (--map-view [DATASET=]ZOOM/LAT/LON), for data without a
// known extent or spread over half the world or more: the dataset's own, else every one's.
// Read when needed: the web UI asks for them again with the caller's token.
const startViews = () => {
  try { return JSON.parse(document.documentElement.dataset.mapViews || "{}") || {}; } catch (e) { return {}; }
};
function startOf(ds) {
  // The tools app's come from its config, of the datasets the caller may read (#45).
  const views = ui && ui.mapViews ? ui.mapViews : startViews();
  const view = (Object.prototype.hasOwnProperty.call(views, ds) && views[ds]) || document.documentElement.dataset.mapView || "";
  const [zoom, lat, lon] = String(view).split("/").map(Number);
  return [zoom, lat, lon].every(Number.isFinite) ? { zoom, center: [lon, lat] } : null;
}

/** The box of the collections' extents (from the OGC API), or null, and whether some have none:
 *  the server reads them in the background, and answers without those it has not read yet. */
async function dataBox(ds) {
  const out = await getJson(service(ds, "ogc/collections"));
  let box = null, missing = false;
  for (const c of out.collections || []) {
    const b = c.extent && c.extent.spatial && c.extent.spatial.bbox && c.extent.spatial.bbox[0];
    if (!b || b.length < 4 || !b.every(Number.isFinite)) { missing = true; continue; }
    box = box ? [Math.min(box[0], b[0]), Math.min(box[1], b[1]), Math.max(box[2], b[2]), Math.max(box[3], b[3])] : b.slice(0, 4);
  }
  return { box, missing };
}

/** How long to wait before asking the extents again while some are missing (#1947), in ms. */
const FIT_AGAIN = [1000, 2000, 4000, 8000];
let fits = 0; // the fits begun: a new one ends the one before
let nothing = false; // whether no layer has a feature
let seeking = false; // whether the map waits for the extents to know where the data is
let zoomNote = () => {};

/** Fits the map to the collections' extents, or keeps the start view. Extents that the server
 *  does not have yet are asked again, unless the map has been moved meanwhile. */
async function fit(ds, animate) {
  const m = map, turn = ++fits;
  const camera = () => { const c = m.getCenter(); return [c.lng, c.lat, m.getZoom()].join(); };
  let at = camera(), done = "";
  const note = (on) => { if (turn === fits && m === map) { seeking = on; zoomNote(); } };
  try {
    for (const wait of [...FIT_AGAIN, 0]) {
      const { box: b, missing } = await dataBox(ds);
      if (m !== map || shown !== ds || turn !== fits || camera() !== at) return;
      const start = startOf(ds);
      if (b && b.join() !== done && !(start && (b[2] - b[0] >= 180 || b[3] - b[1] >= 90))) {
        done = b.join();
        m.fitBounds([[b[0], Math.max(b[1], -85)], [b[2], Math.min(b[3], 85)]], { padding: 40, maxZoom: 16, animate: !!animate });
        if (animate) return; // the camera is on its way: where it was says nothing of a move
      } else if (start && !done) m.jumpTo(start);
      if (!missing || !wait) return;
      at = camera();
      note(!b);
      await new Promise((r) => setTimeout(r, wait));
    }
  } catch (e) { /* the world view stays */ } finally { note(false); }
}

/** The number of feature `iri` in a generalised low-zoom tile, which carries no IRI. */
const featureNumber = (iri) => MapTools.featureNumber(iri);
/** A style filter for feature `iri`: by `iri`, or in a generalised layer by its number. */
const isFeature = (iri) => ["any", ["==", ["get", "iri"], iri], ["==", ["id"], featureNumber(iri)]];

/** Lets map `m` say that it is idle also when the last tile to come was one it had already:
 *  MapLibre then neither says that the tile came nor draws, so that nothing would follow the
 *  tiles that came before it. Draws again now and then until all have come. */
function settle(m) {
  let timer = 0;
  m.on("render", () => {
    if (!newTiles || timer || m.loaded()) return;
    timer = setTimeout(() => { timer = 0; if (m === map) m.triggerRepaint(); }, 200);
  });
}

/** What "Features in view" lists from: the dataset, its collections and the drawn layers. */
let inViewOf = null;
let inViewKey = "";
let inViewRound = 0;
let newTiles = false; // whether tiles came since the list was made
const MAX_IN_VIEW = 50;
/** Lists the features drawn in view, when "Features in view" is open (#46): by label, with
 *  their layer, each opening beside the map. Asked again when the map has settled at
 *  another view, with other layers, or with new tiles (unless the list has the focus). */
async function inView() {
  const box = document.getElementById("map-inview");
  if (!box || !box.open || !map || !inViewOf) return;
  const { ds, collections, layers } = inViewOf;
  const shownLayers = layers();
  const key = [ds, map.getCenter().toArray().join(), map.getZoom(), shownLayers.join()].join("|");
  const status = box.querySelector(".map-inview-status");
  const list = box.querySelector(".map-inview-list");
  if (key === inViewKey && (!newTiles || list.contains(document.activeElement))) return;
  inViewKey = key;
  newTiles = false;
  const round = ++inViewRound;
  const byId = new Map(collections.map((c) => [c.id, c]));
  const seen = new Map();
  for (const [iri, layer] of await featureIris(ds, map.queryRenderedFeatures({ layers: shownLayers }))) {
    if (!seen.has(iri)) seen.set(iri, byId.get(layer) || { id: layer, title: layer, color: "#888" });
  }
  if (round !== inViewRound) return;
  const picked = [...seen].slice(0, MAX_IN_VIEW);
  let named = new Map();
  try { named = new Map(await labels(ds, picked.map(([iri]) => iri))); } catch (e) { /* short names */ }
  if (round !== inViewRound) return;
  status.textContent = !seen.size ? "No feature is drawn in view." :
    seen.size > MAX_IN_VIEW ? `${seen.size.toLocaleString()} features in view; the first ${MAX_IN_VIEW}. Zoom in for the rest.` :
      `${seen.size.toLocaleString()} feature${seen.size === 1 ? "" : "s"} in view.`;
  list.replaceChildren(...picked.map(([iri, c]) => {
    const label = named.get(iri) || short(iri);
    return el("li", {},
      el("span", { class: "map-swatch", style: "background:" + c.color, "aria-hidden": "true" }),
      el("button", { type: "button", class: "link-btn", title: iri, onclick: (e) => detail(ds, iri, label, c.id, { back: e.currentTarget }) }, label),
      el("span", { class: "muted small" }, " " + c.title));
  }));
}

/** The IRIs of tile features: `iri`, or for those of a generalised low-zoom layer, which
 *  carry only a number, what `/{ds}/tiles/iris/{collection}` says (#261). */
async function featureIris(ds, hits) {
  const out = [];
  const numbered = new Map();
  for (const f of hits) {
    const iri = (f.properties || {}).iri;
    if (iri) out.push([iri, f.sourceLayer]);
    else if (f.id != null) {
      if (!numbered.has(f.sourceLayer)) numbered.set(f.sourceLayer, new Set());
      numbered.get(f.sourceLayer).add(f.id);
    }
  }
  for (const [layer, ids] of numbered) {
    const query = [...ids].slice(0, 1000).map((n) => "id=" + n).join("&");
    try {
      const found = await getJson(service(ds, withProfiles("tiles/iris/" + encodeURIComponent(layer) + "?" + query)));
      for (const n of ids) for (const iri of found[n] || []) out.push([iri, layer]);
    } catch (e) { /* those features stay out of the list */ }
  }
  return out;
}

/** Lists the features under a click, with labels, each linking to its describe page. */
async function pick(ds, e, collections, layers) {
  const hits = map.queryRenderedFeatures(box(e.point, 4), { layers });
  const byId = new Map(collections.map((c) => [c.id, c]));
  const seen = new Map();
  for (const [iri, layer] of await featureIris(ds, hits)) {
    if (!seen.has(iri)) seen.set(iri, byId.get(layer) || { title: layer, color: "#888" });
  }
  if (!seen.size) return;
  const picked = [...seen].slice(0, MAX_PICKED);
  const links = new Map();
  const list = el("ul", { class: "map-picked" }, picked.map(([iri, c]) => {
    const a = el("a", { href: describeUrl(ds, iri), title: iri, onclick: (ev) => {
      if (ev.ctrlKey || ev.metaKey || ev.shiftKey || ev.button !== 0) return;
      ev.preventDefault();
      detail(ds, iri, a.textContent, c.id, { back: a, at: e.lngLat });
    } }, short(iri));
    links.set(iri, a);
    return el("li", {}, el("span", { class: "map-swatch", style: "background:" + c.color, title: c.title }), el("span", {}, a, el("span", { class: "muted small" }, " " + c.title)), ui.copyButton(iri));
  }));
  const body = el("div", { class: "map-popup" }, list,
    seen.size > MAX_PICKED ? el("p", { class: "muted small" }, `and ${seen.size - MAX_PICKED} more: zoom in`) : null);
  new lib.Popup({ maxWidth: "360px" }).setLngLat(e.lngLat).setDOMContent(body).addTo(map);
  // One feature: its page opens beside the map at once.
  if (seen.size === 1) detail(ds, picked[0][0], short(picked[0][0]), picked[0][1].id, { back: map.getCanvas(), at: e.lngLat });
  try {
    for (const [iri, label] of await labels(ds, picked.map(([iri]) => iri))) {
      const a = links.get(iri);
      if (a) a.textContent = label;
      // The panel opened before the labels came: its title too.
      for (const t of document.querySelectorAll("#map-detail .map-detail-head strong")) if (t.title === iri) t.textContent = label;
    }
  } catch (err) { /* the short names stay */ }
}

/** The feature open beside the map, in the page's link (`feature=IRI`), so a shared link
 *  opens it too; null when the panel closes. */
function setFeature(iri) {
  const url = new URL(location.href);
  if (iri) url.searchParams.set("feature", iri); else url.searchParams.delete("feature");
  if (url.href !== location.href) history.replaceState(history.state, "", url.pathname + url.search + url.hash);
}

const describeUrl = (ds, iri) => service(ds, withProfiles("describe?iri=" + encodeURIComponent(iri)));

/** Closes the detail panel; the focus goes back to where it was, or to the map. */
function closeDetail() {
  const panel = document.getElementById("map-detail");
  if (!panel || panel.hidden) return;
  const had = panel.contains(document.activeElement);
  highlight(null);
  setFeature(null);
  detailFrame = null;
  card = null;
  panel.hidden = true;
  panel.parentElement.classList.remove("with-detail");
  if (map) map.resize();
  if (had) (detailBack && detailBack.isConnected && detailBack.getClientRects().length ? detailBack : map && map.getCanvas())?.focus({ preventScroll: true });
  detailBack = null;
}

/** How much of the map's lower part the detail panel covers, in pixels: on a phone it is a
 *  sheet over the map (#2068), elsewhere it is beside the map. */
function covered() {
  const panel = document.getElementById("map-detail");
  if (!map || !panel || panel.hidden || getComputedStyle(panel).position !== "fixed") return 0;
  return Math.max(0, map.getCanvas().getBoundingClientRect().bottom - panel.getBoundingClientRect().top);
}

/** The detail panel: the feature's describe page beside the map, fetched with the caller's
 *  headers (so it works on datasets that need a key), its links to other resources opening
 *  in the panel too. The focus goes to its heading, and to `back` when it closes; `at` is the
 *  place clicked, kept in view where the panel covers part of the map. */
async function detail(ds, iri, title, collection, { focus = true, back, at } = {}) {
  const panel = document.getElementById("map-detail");
  if (!panel) return;
  highlight(iri, collection);
  const wrap = panel.parentElement;
  if (back) detailBack = back;
  const close = el("button", { class: "icon-btn close", type: "button", title: "Close", "aria-label": "Close", onclick: closeDetail }, "✕");
  panel.onkeydown = (e) => { if (e.key === "Escape") { e.stopPropagation(); closeDetail(); } };
  const heading = el("strong", { class: "map-name", title: iri, tabindex: "-1" }, title);
  const frame = el("iframe", { class: "map-frame", title: "Description of " + title });
  detailFrame = frame;
  panel.replaceChildren(
    el("div", { class: "map-detail-head" },
      heading,
      ui.copyButton(iri),
      el("a", { class: "btn small", href: describeUrl(ds, iri), target: "_blank", rel: "noopener" }, "Open page"),
      el("a", { class: "btn small", href: ui.ctx.link("explore", ds, new URLSearchParams([["iri", iri], ...profiles.map((p) => ["profile", p])]).toString()), "data-route": true,
        title: "Walk the graph from this feature" }, "Explore"),
      tools ? el("button", { type: "button", class: "btn small", title: "Filter the map by this feature's geometry (the Tools panel sets how)",
        onclick: (e) => tools.useFeature(iri, e.target.closest(".map-detail-head").querySelector("strong").textContent) }, "Filter by it") : null,
      close),
    frame);
  panel.hidden = false;
  setFeature(iri);
  if (!wrap.classList.contains("with-detail")) {
    wrap.classList.add("with-detail");
    if (map) map.resize();
  }
  if (getComputedStyle(panel).position === "fixed" && focus) {
    // The map to the top of the screen, so that the sheet leaves some of it in view.
    if (!document.fullscreenElement) document.getElementById("map-canvas")?.scrollIntoView({ block: "start" });
    const under = covered();
    if (at && under) {
      const shown = map.getCanvas().clientHeight - under;
      const y = map.project(at).y;
      if (y > shown - 30) map.panBy([0, y - shown / 2]);
    }
  }
  if (focus) heading.focus({ preventScroll: true });
  // What the panel shows under its heading: the frame, or why there is none.
  let body = frame;
  let drawnHtml = null;
  const put = (next) => { if (next !== body) { body.replaceWith(next); body = next; } };
  /** Loads the description; a refresh loads it again, and keeps the place read in it. */
  const load = async () => {
    let html;
    let answered = false;
    try {
      const r = await ui.fetch(describeUrl(ds, iri) + "&format=html", { headers: { Accept: "text/html", ...headers() } });
      html = await r.text();
      answered = true;
      if (!r.ok) throw new Error(html.trim() || r.statusText);
    } catch (e) {
      if (detailFrame !== frame) return;
      // A refresh that reaches no server keeps the description, and the map says that it failed.
      if (drawnHtml !== null && !answered) throw e;
      drawnHtml = null;
      put(el("p", { class: "error small map-frame-error" }, "The description could not be loaded: " + (e.message || e)));
      return;
    }
    if (detailFrame !== frame || html === drawnHtml) return;
    const place = drawnHtml !== null && frame.contentWindow
      ? { top: frame.contentWindow.scrollY, focused: document.activeElement === frame } : null;
    drawnHtml = html;
    put(frame);
    // Root-relative links and scripts resolve against the server.
    const base = '<base href="' + new URL(window.ttUrl?.("/") ?? "/", location.href).href + '" target="_blank">';
    // The panel's map over the Map page's base map, the feature in its layer's colour.
    const layer = drawn.find((c) => c.id === collection);
    html = withPanelMap(html, layer && layer.color);
    frame.srcdoc = /<head[^>]*>/i.test(html) ? html.replace(/<head[^>]*>/i, (h) => h + base) : base + html;
    frame.addEventListener("load", () => {
      const doc = frame.contentDocument;
      if (!doc) return;
      if (place) {
        frame.contentWindow.scrollTo(0, place.top);
        if (place.focused) frame.focus();
      }
      doc.addEventListener("keydown", (ev) => { if (ev.key === "Escape" && !ev.defaultPrevented) closeDetail(); });
      doc.addEventListener("click", (ev) => {
        const a = ev.target.closest && ev.target.closest("a[href]");
        if (!a || ev.ctrlKey || ev.metaKey || ev.shiftKey || ev.button !== 0) return;
        const url = new URL(a.getAttribute("href"), location.origin + "/");
        const next = url.origin === location.origin && (window.ttPath?.(url.pathname) ?? url.pathname) === "/" + encodeURIComponent(ds) + "/describe" && url.searchParams.get("iri");
        if (next) {
          ev.preventDefault();
          detail(ds, next, a.textContent.trim() || short(next));
        } else if (url.origin === location.origin) {
          // Any other page of the server opens in a new tab, not inside the panel.
          a.target = "_blank";
        }
      });
    }, { once: true });
  };
  card = { load };
  await load();
}

/** Outlines feature `iri` of collection `collection` on the map:
 *  an area with a light fill and an outline, a line with a light band and an edge on both
 *  sides, a point with a ring. Without the collection, the one whose loaded tiles have the
 *  feature. `null` takes the outline away. */
function highlight(iri, collection) {
  if (!map) return;
  const run = () => {
    for (const id of ["sel-fill", "sel-outline", "sel-band", "sel-line", "sel-point"]) if (map.getLayer(id)) map.removeLayer(id);
    if (!iri) return;
    const has = isFeature(iri);
    const layer = collection || (drawn.find((c) => map.getSource("tripletrail") &&
      map.querySourceFeatures("tripletrail", { sourceLayer: c.id, filter: has }).length) || {}).id;
    if (!layer) return;
    const of = (types) => ["all", has, ["in", ["geometry-type"], ["literal", types]]];
    const areas = of(["Polygon", "MultiPolygon"]);
    const lines = of(["LineString", "MultiLineString"]);
    const base = { source: "tripletrail", "source-layer": layer };
    const round = { "line-cap": "round", "line-join": "round" };
    const width = (plus) => ["interpolate", ["linear"], ["zoom"], 4, 1 + plus, 14, 3 + plus];
    // The band under the layers' lines, the rest over everything.
    const firstLine = map.getStyle().layers.find((l) => l.type === "line" && l.source === "tripletrail");
    map.addLayer({ id: "sel-band", type: "line", ...base, filter: lines, layout: round,
      paint: { "line-color": SELECTED, "line-opacity": 0.16, "line-width": width(14) } }, firstLine && firstLine.id);
    map.addLayer({ id: "sel-fill", type: "fill", ...base, filter: areas, paint: { "fill-color": SELECTED, "fill-opacity": 0.16 } });
    map.addLayer({ id: "sel-outline", type: "line", ...base, filter: areas, layout: round, paint: { "line-color": SELECTED, "line-width": 2.5 } });
    map.addLayer({ id: "sel-line", type: "line", ...base, filter: lines, layout: round,
      paint: { "line-color": SELECTED, "line-width": 2.5, "line-gap-width": width(3) } });
    map.addLayer({ id: "sel-point", type: "circle", ...base, filter: of(["Point", "MultiPoint"]),
      paint: { "circle-radius": 14, "circle-color": SELECTED, "circle-opacity": 0.16, "circle-stroke-width": 3, "circle-stroke-color": SELECTED } });
  };
  if (loaded) run(); else map.once("load", run);
}

/** The end of an IRI, after its last `/`, `#` or `:`. */
/** A range facet's colour classes, low to high: `{upTo, label, colour}`, the last with
 *  `upTo` null. Its shape's tts:colorClasses, else five of equal width over its values,
 *  on round numbers. */
function rangeClasses(f) {
  let classes = (f.classes || []).filter((k, i, all) => i === all.length - 1 || typeof k.upTo === "number");
  if (classes.length < 2 || classes.length > RANGE_COLOURS.length) {
    const raw = (f.max - f.min) / 5;
    const power = Math.pow(10, Math.floor(Math.log10(raw)));
    const width = [1, 2, 2.5, 5, 10].map((m) => m * power).find((w) => w >= raw) || raw;
    classes = [];
    for (let up = Math.floor(f.min / width) * width + width; up < f.max && classes.length < RANGE_COLOURS.length - 1; up += width) {
      classes.push({ upTo: Number(up.toPrecision(12)), label: null });
    }
    classes.push({ upTo: null, label: null });
  }
  const n = classes.length;
  return classes.map((k, i) => ({
    upTo: i === n - 1 ? null : k.upTo,
    label: k.label || null,
    count: typeof k.count === "number" ? k.count : null,
    colour: RANGE_COLOURS[n === 1 ? 0 : Math.round((i * (RANGE_COLOURS.length - 1)) / (n - 1))],
  }));
}

/** A class bound as people write it. */
function fmtBound(n) {
  return Number.isInteger(n) ? ui.fmtNum(n) : String(Number(n.toPrecision(6)));
}

function short(iri) {
  const tail = iri.replace(/[/#:]+$/, "").replace(/^.*[/#:]/, "");
  try { return decodeURIComponent(tail) || iri; } catch (e) { return tail || iri; }
}

/** How well a label in `lang` suits this browser (lower is better): its languages in
 *  order, then English, then no language, then any (#260). */
function labelRank(lang) {
  if (!lang) return 1001;
  const wanted = (navigator.languages && navigator.languages.length ? navigator.languages : [navigator.language || "en"]).map((l) => l.toLowerCase());
  const l = lang.toLowerCase();
  const primary = (t) => t.split("-")[0];
  for (let i = 0; i < wanted.length; i++) if (wanted[i] === l) return 2 * i;
  for (let i = 0; i < wanted.length; i++) if (primary(wanted[i]) === primary(l)) return 2 * i + 1;
  return primary(l) === "en" ? 1000 : 1002;
}

/** `label` without what the shapes' tts:labelStrip matches. */
function strip(label) {
  if (!labelStrip) return label;
  const out = label.replace(labelStrip, "").trim();
  return out || label;
}

/** A label of each IRI (rdfs:label, skos:prefLabel, schema:name, dct:title), by one query:
 *  the one in the browser's language, else English, else without a language, else any. */
async function labels(ds, iris) {
  const safe = iris.filter((i) => !/[\s<>"{}|^`\\]/.test(i));
  if (!safe.length) return [];
  const query = "SELECT ?s ?label WHERE { VALUES ?s { " + safe.map((i) => "<" + i + ">").join(" ") +
    " } VALUES ?p { " + LABELS.map((p) => "<" + p + ">").join(" ") + " } ?s ?p ?label FILTER(isLiteral(?label)) }";
  const r = await ui.fetch(service(ds, "sparql"), {
    method: "POST",
    headers: { "Content-Type": "application/sparql-query", Accept: "application/sparql-results+json", ...headers() },
    body: query,
  });
  if (!r.ok) return [];
  const out = await r.json();
  const best = new Map();
  for (const b of out.results.bindings) {
    if (!b.label) continue;
    const rank = labelRank(b.label["xml:lang"]);
    const known = best.get(b.s.value);
    if (!known || rank < known[0] || (rank === known[0] && b.label.value < known[1])) best.set(b.s.value, [rank, b.label.value]);
  }
  return [...best].map(([iri, [, label]]) => [iri, strip(label)]);
}

/** Called when another page opens: the map stops. */
function leave() {
  inViewOf = null;
  inViewKey = "";
  inViewRound++;
  // Removing the map removes its controls, the tools' key listener with them.
  if (map) { map.remove(); map = null; }
  fits++;
  seeking = false;
  nothing = false;
  zoomNote = () => {};
  stopVersion();
  wanted = null;
  tileVersion = null;
  catching = null;
  behind = false;
  tools = null;
  overview = null;
  refresher = null;
  recountLayers = null;
  card = null;
  shown = null;
}

export { render, leave, icon };
