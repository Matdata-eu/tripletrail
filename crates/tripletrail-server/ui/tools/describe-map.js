// The map of a describe page (#140): the resource's geometries, and muted what is around them,
// over the server's base map, with MapLibre GL JS from the web UI. The page's drawing stays when
// this cannot run.
const element = document.getElementById("mg-live-map");
const source = document.getElementById("mg-map-data");
const vendor = new URL("vendor/maplibre/", import.meta.url);
let map = null;

/**
 * In the tools app's frame, the headers its sign-in sends with this server's requests: the key
 * the app signed in with, kept for the tab (#1360). Nothing outside the tools app's frame, and
 * nothing for another server. A function of a request's URL, once the sign-in module is in.
 */
async function toolsHeaders() {
  const none = () => ({});
  try {
    const app = window.parent;
    if (app === window || !app.document.getElementById("tools-sign-in")) return none;
    const signIn = await import(new URL("tools/sign-in.js", import.meta.url).href);
    const origin = app.location.origin;
    return (url) => (new URL(url, document.baseURI).origin === origin ? signIn.headers() : {});
  } catch {
    return none; // a frame of another site
  }
}
/** Whether the map's style is in place, so that layers can be added to it and removed. */
let ready = false;

/** The raster source and layer of a base map, `{tiles, attribution, grey}`. */
const baseSource = (b) => ({ type: "raster", tiles: [b.tiles], tileSize: 256, maxzoom: 19, attribution: b.attribution || "" });
const baseLayer = (b) => ({
  id: "base",
  type: "raster",
  source: "base",
  paint: b.grey ? { "raster-saturation": -1, "raster-contrast": -0.1 } : {},
});

/** The base map named on the element: the server's (--map-tiles), or the one the Map page gives
 *  when the page is its detail panel (#742). */
const named = () =>
  element && {
    tiles: element.dataset.tiles || "",
    attribution: element.dataset.attribution || "",
    grey: "grey" in element.dataset,
  };

/** Swaps the base map, from the Map page beside this page: `tiles` empty is none. */
function basemap(b) {
  if (!element) return;
  if (b.tiles) {
    element.dataset.tiles = b.tiles;
    element.dataset.attribution = b.attribution || "";
  } else {
    delete element.dataset.tiles;
    delete element.dataset.attribution;
  }
  if (b.grey) element.dataset.grey = "";
  else delete element.dataset.grey;
  // Before the map is made, it reads the element; until its style is loaded, it waits.
  if (!map) return;
  // The latest choice when it runs, should several come before the style loads.
  const swap = () => {
    const now = named();
    if (map.getLayer("base")) map.removeLayer("base");
    if (map.getSource("base")) map.removeSource("base");
    if (!now.tiles) return;
    map.addSource("base", baseSource(now));
    const above = map.getStyle().layers.find((l) => l.type !== "background");
    map.addLayer(baseLayer(now), above && above.id);
  };
  // Not isStyleLoaded(): that is false whenever tiles are on their way, and "load" comes once.
  if (ready) swap();
  else map.once("style.load", swap);
}
window.ttDescribeMap = { basemap };

async function show() {
  if (!element || !source) return;
  const data = JSON.parse(source.textContent);
  const css = document.createElement("link");
  css.rel = "stylesheet";
  css.href = new URL("maplibre-gl.css", vendor).href;
  document.head.append(css);
  const lib = await import(new URL("maplibre-gl.mjs", vendor).href);
  if (!lib.Map) return;
  element.hidden = false;
  // The feature's layer colour on the Map page, else the page's accent.
  const accent =
    element.dataset.colour ||
    getComputedStyle(document.documentElement).getPropertyValue("--accent").trim() ||
    "#1f5fbf";
  // The base map named on the element, or none: then nothing comes from elsewhere.
  const b = named();
  const style = {
    version: 8,
    sources: b.tiles ? { base: baseSource(b) } : {},
    layers: [
      {
        id: "background",
        type: "background",
        paint: { "background-color": getComputedStyle(document.body).backgroundColor || "#fff" },
      },
      ...(b.tiles ? [baseLayer(b)] : []),
    ],
  };
  const headersFor = await toolsHeaders();
  map = new lib.Map({
    container: element,
    style,
    bounds: data.bbox,
    fitBoundsOptions: { padding: 40, maxZoom: 17 },
    cooperativeGestures: true,
    // A base map of this server's own (--map-tiles) asks with the tools app's key.
    transformRequest: (url) => {
      const headers = headersFor(url);
      return headers.Authorization ? { url, headers, credentials: "same-origin" } : { url };
    },
  });
  map.once("style.load", () => { ready = true; });
  map.addControl(new lib.NavigationControl(), "top-right");
  map.addControl(new lib.ScaleControl(), "bottom-left");
  const muted = getComputedStyle(document.documentElement).getPropertyValue("--muted").trim() || "#5b6475";
  map.on("load", () => {
    map.addSource("resource", { type: "geojson", data });
    // Multi-geometries are of their part's type, whatever the version reports.
    const of = (...types) => ["in", ["geometry-type"], ["literal", types]];
    const polygons = of("Polygon", "MultiPolygon");
    // What the page shows around the resource (rd:context), muted and under it.
    for (const context of [true, false]) {
      const where = (f) => ["all", f, ["==", ["get", "context"], context]];
      const colour = context ? muted : accent;
      const id = context ? "context-" : "";
      map.addLayer({
        id: `${id}fill`,
        type: "fill",
        source: "resource",
        filter: where(polygons),
        paint: { "fill-color": colour, "fill-opacity": context ? 0.1 : 0.2 },
      });
      map.addLayer({
        id: `${id}line`,
        type: "line",
        source: "resource",
        filter: where(of("LineString", "MultiLineString", "Polygon", "MultiPolygon")),
        paint: { "line-color": colour, "line-width": context ? 2 : 3 },
      });
      map.addLayer({
        id: `${id}point`,
        type: "circle",
        source: "resource",
        filter: where(of("Point", "MultiPoint")),
        paint: {
          "circle-color": colour,
          "circle-radius": context ? 4 : 6,
          "circle-stroke-color": "#fff",
          "circle-stroke-width": context ? 1 : 2,
        },
      });
    }
  });
  const drawing = document.getElementById("mg-svg-map");
  if (drawing) drawing.style.display = "none";
}

show().catch((e) => {
  if (element) element.hidden = true;
  console.warn("TripleTrail: the interactive map could not start", e);
});
