// A record's geometry in the Records edit form (#1156): WKT text with a map that shows it, on
// which a point, a line or a polygon is drawn and its vertices moved or deleted.
//
// - The text is the geometry in WGS 84, longitude then latitude (CRS84), as the OGC API gives it;
//   the server writes it back in the CRS of the literal it replaces, so that CRS is kept.
// - The text works without a pointer: a WKT that cannot be read is named next to it, and the map
//   follows it once it can. Drawing on the map writes the text.
// - The map is MapLibre GL JS with terra-draw (MIT), both served by the server under
//   the UI's vendor folder, loaded when the first geometry field is shown.
// - Several parts of one type are a MULTI geometry; of several types, a GEOMETRYCOLLECTION.
"use strict";

(function (root) {
  // ---------- pure helpers (tested in ui/test/records-geometry.test.js) ----------

  /** WKT read and written: core/wkt.js, a module that admin/modules.js hands this script. */
  const { parseWkt, toWkt } = typeof module !== "undefined" && module.exports ? require("../core/wkt.js") : root.TripleTrailWkt;

  /** The single parts of a geometry (points, lines, polygons), as the map draws them. */
  function parts(g) {
    if (!g) return [];
    switch (g.type) {
      case "MultiPoint": return g.coordinates.map((c) => ({ type: "Point", coordinates: c }));
      case "MultiLineString": return g.coordinates.map((c) => ({ type: "LineString", coordinates: c }));
      case "MultiPolygon": return g.coordinates.map((c) => ({ type: "Polygon", coordinates: c }));
      case "GeometryCollection": return g.geometries.flatMap(parts);
      default: return [g];
    }
  }

  /** Parts back as one geometry: one part as it is, several of a type as a MULTI geometry. */
  function joined(list) {
    if (!list.length) return null;
    if (list.length === 1) return list[0];
    const types = new Set(list.map((p) => p.type));
    if (types.size === 1) return { type: "Multi" + list[0].type, coordinates: list.map((p) => p.coordinates) };
    return { type: "GeometryCollection", geometries: list };
  }

  /** The bounding box of a geometry, `[west, south, east, north]`, or null. */
  function bbox(g) {
    const box = [Infinity, Infinity, -Infinity, -Infinity];
    const walk = (c) => {
      if (typeof c[0] === "number") {
        box[0] = Math.min(box[0], c[0]); box[1] = Math.min(box[1], c[1]);
        box[2] = Math.max(box[2], c[0]); box[3] = Math.max(box[3], c[1]);
      } else c.forEach(walk);
    };
    parts(g).forEach((p) => walk(p.coordinates));
    return box[0] === Infinity ? null : box;
  }

  /**
   * Geometries drawn in a `w` × `h` picture with `pad` pixels round them, for the record
   * drawer's small map (#1260): longitudes scaled by the cosine of the middle latitude, north
   * up. Each part is `{kind: "point", x, y}` or `{kind: "line" | "area", d}` (an SVG path).
   * An empty list for no geometry.
   */
  function outline(shapes, w, h, pad) {
    const all = (shapes || []).flatMap(parts);
    const box = bbox({ type: "GeometryCollection", geometries: all });
    if (!box) return [];
    const k = Math.cos(((box[1] + box[3]) / 2) * Math.PI / 180) || 1;
    const dx = (box[2] - box[0]) * k;
    const dy = box[3] - box[1];
    // A point alone (or parts all in one place) sits in the middle.
    const scale = dx || dy ? Math.min((w - 2 * pad) / (dx || Infinity), (h - 2 * pad) / (dy || Infinity)) : 0;
    const ox = (w - dx * scale) / 2;
    const oy = (h - dy * scale) / 2;
    const r = (n) => Math.round(n * 10) / 10;
    const at = (c) => [r(ox + (c[0] - box[0]) * k * scale), r(oy + (box[3] - c[1]) * scale)];
    const ring = (list, close) => list.map((c, i) => (i ? "L" : "M") + at(c).join(" ")).join(" ") + (close ? " Z" : "");
    return all.map((p) => {
      if (p.type === "Point") { const [x, y] = at(p.coordinates); return { kind: "point", x, y }; }
      if (p.type === "LineString") return { kind: "line", d: ring(p.coordinates, false) };
      return { kind: "area", d: p.coordinates.map((c) => ring(c, true)).join(" ") };
    });
  }

  /** Whether two geometries are the same to the centimetre (their WKT as written here). */
  const same = (a, b) => toWkt(a) === toWkt(b);

  // ---------- the field ----------

  /** MapLibre and terra-draw, loaded once. */
  let libraries = null;
  function load() {
    if (!libraries) {
      const vendor = new URL(document.documentElement.dataset.assets + "vendor/", location.href);
      const css = document.createElement("link");
      css.rel = "stylesheet";
      css.href = new URL("maplibre/maplibre-gl.css", vendor).href;
      document.head.append(css);
      libraries = Promise.all([
        import(new URL("maplibre/maplibre-gl.mjs", vendor).href),
        import(new URL("terra-draw/terra-draw.mjs", vendor).href),
        import(new URL("terra-draw/adapter.mjs", vendor).href),
      ]);
      libraries.catch(() => { libraries = null; });
    }
    return libraries;
  }

  /** The first base map the dataset's map style names, or none. */
  const basemaps = new Map();
  function basemap(ds) {
    if (!basemaps.has(ds)) {
      basemaps.set(ds, fetch("/" + encodeURIComponent(ds) + "/tiles/style.json", { headers: { Accept: "application/json" } })
        .then((r) => (r.ok ? r.json() : null))
        .then((s) => ((s && s.metadata && s.metadata["tripletrail:basemaps"]) || []).find((b) => b && b.tiles) || null)
        .catch(() => null));
    }
    return basemaps.get(ds);
  }

  /**
   * The geometry field: `{el, ds, id, label, value, onChange}`. `value` is a GeoJSON geometry
   * (CRS84) or null; `onChange(geometry, error)` gets each new one, or the text's error.
   */
  function field(opts) {
    const el = opts.el;
    const id = opts.id;
    let current = opts.value || null;
    const text = el("textarea", { id, class: "mono records-geometry-wkt", rows: 3, cols: 60, spellcheck: "false",
      "aria-describedby": id + "-help " + id + "-error", placeholder: "POINT (4.35 50.85)" }, toWkt(current));
    const error = el("span", { class: "records-edit-problem", id: id + "-error", role: "alert", hidden: true });
    const help = el("span", { class: "muted small", id: id + "-help" },
      "WKT in WGS 84, longitude then latitude; the geometry keeps the CRS it is stored in. Draw a part on the map, or pick Edit to move a vertex (drag it), add one (drag a midpoint) or delete one (right-click it).");
    const box = el("div", { class: "records-geometry-map", id: id + "-map", tabindex: "0", role: "application",
      "aria-label": "Map of " + opts.label + ": drawing here writes the WKT above, which can also be typed" });
    const buttons = {};
    const tool = (mode, label, name) => (buttons[mode] = el("button", { type: "button", class: "btn small", "aria-pressed": "false",
      "aria-label": name, title: name, disabled: true, onclick: () => use(mode) }, label));
    const clear = el("button", { type: "button", class: "btn small", "aria-label": "Clear the geometry", title: "Clear the geometry",
      disabled: true, onclick: () => setGeometry(null, true) }, "Clear");
    const tools = el("div", { class: "records-geometry-tools", role: "toolbar", "aria-label": "Draw the " + opts.label },
      tool("point", "Point", "Draw a point"), tool("linestring", "Line", "Draw a line"), tool("polygon", "Polygon", "Draw a polygon"),
      tool("select", "Edit", "Edit the vertices"), clear);
    const note = el("span", { class: "muted small", role: "status" });
    const root = el("div", { class: "records-geometry" }, text, error, help, tools, box, note);

    let draw = null;
    let map = null;
    let mode = "select";
    let quiet = false; // the map being filled from the text: its changes are not the user's
    let fixed = []; // the parts terra-draw cannot take, drawn as a layer and kept as they are

    const say = (e) => {
      error.textContent = e ? e.message : "";
      error.hidden = !e;
      if (e) text.setAttribute("aria-invalid", "true");
      else text.removeAttribute("aria-invalid");
    };
    /** A new geometry: from the text (`fromText`), the map or Clear. */
    function setGeometry(g, write) {
      current = g;
      if (write) text.value = toWkt(g);
      say(null);
      if (draw) show(g);
      opts.onChange(g, null);
    }
    text.addEventListener("input", () => {
      let g;
      try { g = parseWkt(text.value); } catch (e) { say(e); opts.onChange(undefined, e); return; }
      setGeometry(g, false);
      if (map) fit(g);
    });

    /** Draws `g` on the map, as terra-draw features where it can take them, else as a layer. */
    function show(g) {
      quiet = true;
      try {
        draw.clear();
        fixed = [];
        for (const p of parts(g)) {
          const feature = { type: "Feature", geometry: p, properties: { mode: p.type.toLowerCase() } };
          const [r] = draw.addFeatures([feature]);
          if (!r || !r.valid) fixed.push(feature);
        }
        map.getSource("fixed").setData({ type: "FeatureCollection", features: fixed });
        note.textContent = fixed.length ? "Some parts can be changed in the text only." : "";
      } finally { quiet = false; }
      if (mode !== "select") draw.setMode(mode);
    }
    function fit(g) {
      const b = bbox(g);
      if (b) map.fitBounds([[b[0], b[1]], [b[2], b[3]]], { padding: 40, maxZoom: 16, duration: 0 });
    }
    /** The geometry the map holds: its finished parts. */
    function drawn() {
      const ps = draw.getSnapshot()
        .filter((f) => ["point", "linestring", "polygon"].includes(f.properties.mode) && !f.properties.currentlyDrawing)
        .map((f) => f.geometry);
      return joined([...ps, ...fixed.map((f) => f.geometry)]);
    }
    function use(m) {
      mode = m;
      if (draw) draw.setMode(m);
      for (const [k, b] of Object.entries(buttons)) b.setAttribute("aria-pressed", String(k === m));
    }

    async function start() {
      const [maplibre, td, adapter] = await load();
      const base = await basemap(opts.ds);
      map = new maplibre.Map({
        container: box,
        style: {
          version: 8,
          sources: base ? { base: { type: "raster", tiles: [base.tiles], tileSize: 256, maxzoom: base.maxzoom ?? 19, attribution: base.attribution || "" } } : {},
          layers: [{ id: "background", type: "background", paint: { "background-color": getComputedStyle(document.body).backgroundColor || "#fff" } },
            ...(base ? [{ id: "base", type: "raster", source: "base" }] : [])],
        },
        center: [4.35, 50.85],
        zoom: 6,
        cooperativeGestures: false,
        attributionControl: base ? undefined : false,
      });
      map.addControl(new maplibre.NavigationControl({ showCompass: false }), "top-right");
      await new Promise((r) => map.once("style.load", r));
      const accent = getComputedStyle(document.documentElement).getPropertyValue("--brand").trim() || "#0563bb";
      map.addSource("fixed", { type: "geojson", data: { type: "FeatureCollection", features: [] } });
      map.addLayer({ id: "fixed-fill", type: "fill", source: "fixed", filter: ["==", ["geometry-type"], "Polygon"], paint: { "fill-color": accent, "fill-opacity": 0.15 } });
      map.addLayer({ id: "fixed-line", type: "line", source: "fixed", filter: ["!=", ["geometry-type"], "Point"], paint: { "line-color": accent, "line-width": 2 } });
      map.addLayer({ id: "fixed-point", type: "circle", source: "fixed", filter: ["==", ["geometry-type"], "Point"], paint: { "circle-color": accent, "circle-radius": 5 } });
      const hex = /^#[0-9a-f]{6}$/i.test(accent) ? accent : "#0563bb";
      const styled = { fillColor: hex, outlineColor: hex, pointColor: hex };
      const coordinates = { midpoints: true, draggable: true, deletable: true };
      draw = new td.TerraDraw({
        adapter: new adapter.TerraDrawMapLibreGLAdapter({ map }),
        modes: [
          new td.TerraDrawPointMode({ styles: { pointColor: hex } }),
          new td.TerraDrawLineStringMode({ styles: { lineStringColor: hex } }),
          new td.TerraDrawPolygonMode({ styles: { fillColor: styled.fillColor, outlineColor: styled.outlineColor } }),
          new td.TerraDrawSelectMode({
            flags: {
              point: { feature: { draggable: true } },
              linestring: { feature: { draggable: true, coordinates } },
              polygon: { feature: { draggable: true, coordinates } },
            },
          }),
        ],
      });
      draw.start();
      draw.on("change", () => {
        if (quiet) return;
        const g = drawn();
        if (same(g, current)) return;
        current = g;
        text.value = toWkt(g);
        say(null);
        opts.onChange(g, null);
      });
      // A part drawn: back to Edit, so the next click does not start another.
      draw.on("finish", (_id, context) => { if (context && context.action === "draw") use("select"); });
      for (const b of [...Object.values(buttons), clear]) b.disabled = false;
      show(current);
      fit(current);
      use(current ? "select" : "point");
    }
    // Started once the field is on the page, so that the map has its size.
    const seen = new IntersectionObserver((entries) => {
      if (!entries.some((e) => e.isIntersecting)) return;
      seen.disconnect();
      start().catch((e) => {
        note.textContent = "The map could not start: edit the WKT. (" + e.message + ")";
        box.hidden = true;
        tools.hidden = true;
      });
    });
    queueMicrotask(() => seen.observe(box));
    root.geometry = () => current;
    return root;
  }

  const api = { parseWkt, toWkt, parts, joined, bbox, same, field, outline };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.TripleTrailGeometry = api;
})(typeof window !== "undefined" ? window : globalThis);
