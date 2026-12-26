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

  const CRS84 = /^<?https?:\/\/www\.opengis\.net\/def\/crs\/OGC\/1\.3\/CRS84>?$/i;
  const TYPES = {
    POINT: "Point", LINESTRING: "LineString", POLYGON: "Polygon", MULTIPOINT: "MultiPoint",
    MULTILINESTRING: "MultiLineString", MULTIPOLYGON: "MultiPolygon", GEOMETRYCOLLECTION: "GeometryCollection",
  };

  /**
   * A WKT text as a GeoJSON geometry, `null` for an empty text; an `Error` saying what is wrong
   * otherwise. A GeoSPARQL CRS before it may only be CRS84 (the coordinates are WGS 84,
   * longitude latitude).
   */
  function parseWkt(text) {
    let s = (text || "").trim();
    if (!s) return null;
    const crs = /^<([^>]*)>\s*/.exec(s);
    if (crs) {
      if (!CRS84.test(crs[1])) throw new Error("Give the coordinates in WGS 84, longitude then latitude, without " + crs[1] + ": the geometry keeps the CRS it is stored in.");
      s = s.slice(crs[0].length);
    }
    let at = 0;
    const fail = (what) => { throw new Error(what + " at character " + (at + 1) + "."); };
    const space = () => { while (at < s.length && /\s/.test(s[at])) at++; };
    const word = () => {
      space();
      const m = /^[A-Za-z]+/.exec(s.slice(at));
      if (!m) return "";
      at += m[0].length;
      return m[0].toUpperCase();
    };
    const take = (c) => { space(); if (s[at] !== c) fail(`Expected "${c}"`); at++; };
    const peek = (c) => { space(); return s[at] === c; };
    const number = () => {
      space();
      const m = /^[-+]?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?/.exec(s.slice(at));
      if (!m) fail("Expected a number");
      at += m[0].length;
      return Number(m[0]);
    };
    const position = () => {
      const p = [number(), number()];
      space();
      if (/[-+.\d]/.test(s[at] || "")) p.push(number());
      if (Math.abs(p[0]) > 180 || Math.abs(p[1]) > 90) throw new Error(`${p[0]} ${p[1]} is not a longitude and latitude: give the coordinates in WGS 84, longitude first.`);
      return p;
    };
    const list = (item) => {
      take("(");
      const out = [item()];
      while (peek(",")) { at++; out.push(item()); }
      take(")");
      return out;
    };
    const ring = () => {
      const r = list(position);
      if (r.length < 4) throw new Error("A polygon's ring needs 4 positions or more, the last the same as the first.");
      const [a, b] = [r[0], r[r.length - 1]];
      if (a[0] !== b[0] || a[1] !== b[1]) throw new Error("A polygon's ring must end where it starts.");
      return r;
    };
    const line = () => {
      const l = list(position);
      if (l.length < 2) throw new Error("A line needs 2 positions or more.");
      return l;
    };
    // A MULTIPOINT's points come as (1 2, 3 4) or ((1 2), (3 4)).
    const point = () => (peek("(") ? list(position)[0] : position());
    function geometry() {
      const name = word();
      const type = TYPES[name];
      if (!type) fail(name ? `${name} is no geometry type` : "Expected a geometry type such as POINT, LINESTRING or POLYGON");
      // Z, M and ZM: the dimensions are read from the coordinates.
      const dims = word();
      if (dims && !["Z", "M", "ZM"].includes(dims)) {
        if (dims !== "EMPTY") fail(`${dims} is not expected`);
        return null;
      }
      if (word() === "EMPTY") return null;
      switch (type) {
        case "Point": return { type, coordinates: list(position)[0] };
        case "LineString": return { type, coordinates: line() };
        case "Polygon": return { type, coordinates: list(ring) };
        case "MultiPoint": return { type, coordinates: list(point) };
        case "MultiLineString": return { type, coordinates: list(line) };
        case "MultiPolygon": return { type, coordinates: list(() => list(ring)) };
        default: return { type, geometries: list(geometry).filter(Boolean) };
      }
    }
    const g = geometry();
    space();
    if (at < s.length) fail("Unexpected text");
    return g;
  }

  /** A number as WKT writes it: at most 7 decimals (about a centimetre), no trailing zeros. */
  const num = (n) => String(Math.round(n * 1e7) / 1e7);
  const pos = (p) => p.map(num).join(" ");
  const seq = (l) => "(" + l.map(pos).join(", ") + ")";

  /** A GeoJSON geometry as WKT, `""` for none. */
  function toWkt(g) {
    if (!g) return "";
    switch (g.type) {
      case "Point": return "POINT (" + pos(g.coordinates) + ")";
      case "LineString": return "LINESTRING " + seq(g.coordinates);
      case "Polygon": return "POLYGON (" + g.coordinates.map(seq).join(", ") + ")";
      case "MultiPoint": return "MULTIPOINT (" + g.coordinates.map((p) => "(" + pos(p) + ")").join(", ") + ")";
      case "MultiLineString": return "MULTILINESTRING (" + g.coordinates.map(seq).join(", ") + ")";
      case "MultiPolygon": return "MULTIPOLYGON (" + g.coordinates.map((p) => "(" + p.map(seq).join(", ") + ")").join(", ") + ")";
      case "GeometryCollection": return "GEOMETRYCOLLECTION (" + g.geometries.map(toWkt).join(", ") + ")";
      default: throw new Error("No WKT for a " + g.type);
    }
  }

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
