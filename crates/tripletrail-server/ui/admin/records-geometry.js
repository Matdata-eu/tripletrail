// A record's geometry in the Records edit form (#1156): WKT text with a map that shows it, on
// which a point, a line or a polygon is drawn and its vertices moved or deleted.
//
// - The text is the geometry in WGS 84, longitude then latitude (CRS84), as the OGC API gives it;
//   the server writes it back in the CRS of the literal it replaces, so that CRS is kept.
// - A geometry stored in another CRS (#2220) can be typed in that one too: "as stored" above the
//   box, or a WKT that starts with it. Its coordinates are then sent as they are, and the
//   server's `geof:transform` tells the map where they lie.
// - The text works without a pointer: a WKT that cannot be read is named next to it, and the map
//   follows it once it can. Drawing on the map writes the text.
// - The map is MapLibre GL JS with terra-draw (MIT), both served by the server under
//   the UI's vendor folder, loaded when the first geometry field is shown.
// - Several parts of one type are a MULTI geometry; of several types, a GEOMETRYCOLLECTION.
"use strict";

(function (root) {
  // ---------- pure helpers (tested in ui/test/records-geometry.test.js) ----------

  const CRS84 = "http://www.opengis.net/def/crs/OGC/1.3/CRS84";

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

  /** A CRS's name for a reader: `EPSG:31370`, or its IRI. */
  const crsName = (iri) => { const m = /\/EPSG\/[^/]*\/(\d+)$/i.exec(iri); return m ? "EPSG:" + m[1] : iri; };

  /**
   * A WKT text as `{stored, geometry}`: in the CRS `stored` (an IRI) that the geometry is kept
   * in, or in WGS 84. A CRS before the text says which (`<IRI>`, or `SRID=31370;`); without one
   * it is the one chosen, `asStored`.
   */
  function readIn(text, stored, asStored) {
    let rest = (text || "").trim();
    let own = asStored;
    const named = /^(?:<([^>]*)>|SRID\s*=\s*(\d+)\s*;)\s*/i.exec(rest);
    if (named) {
      const name = named[2] ? "EPSG:" + named[2] : crsName(named[1]);
      if (name === crsName(stored)) own = true;
      else if (/\/CRS84$/i.test(name) || named[2] === "4326") own = false;
      else throw new Error("Give the coordinates in " + crsName(stored) + ", as they are stored, or in WGS 84, longitude then latitude; not in " + name + ".");
      rest = rest.slice(named[0].length);
    }
    return { stored: own, geometry: rest && own ? parseWkt("<" + stored + "> " + rest, { anyCrs: true }) : parseWkt(rest) };
  }

  /** A geometry with each position given by `f`. */
  function mapped(g, f) {
    const walk = (c) => (Array.isArray(c[0]) ? c.map(walk) : f(c));
    if (g.type === "GeometryCollection") return { ...g, geometries: g.geometries.map((x) => mapped(x, f)) };
    return { ...g, coordinates: walk(g.coordinates) };
  }

  /** A geometry with numbers for coordinates: a long one is read as its text (#2270). */
  const numbers = (g) => (g ? mapped(g, (c) => c.map(Number)) : null);

  /** The positions of a geometry, in order. */
  function positions(g) {
    const out = [];
    if (g) mapped(g, (c) => { out.push(c); return c; });
    return out;
  }

  /** A geometry as WKT with every digit of its coordinates. */
  const exactWkt = (g) => {
    if (!g) return "";
    const all = positions(g).map((c) => c.join(" "));
    // The text in the shape toWkt gives it, its positions numbered, then each one's own.
    let i = 0;
    const numbered = toWkt(mapped(g, () => [i++]));
    return numbered.replace(/\d+/g, (n) => all[Number(n)]);
  };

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
   * The geometry field: `{el, ds, id, label, value, stored, onChange}`. `value` is a GeoJSON
   * geometry (CRS84) or null; `onChange(geometry, error, crs)` gets each new one, or the text's
   * error. `stored` is `{crs, value, chosen, choose, transform}` for a geometry kept in another
   * CRS (#2220): its IRI, the geometry in it (null for a new one, #2517), whether to start with that one, `choose(asStored)`
   * when the choice changes, and `transform(wkt, crs)` → Promise of the WKT there. `crs` is then
   * that IRI for a geometry given in it.
   */
  function field(opts) {
    const el = opts.el;
    const id = opts.id;
    const stored = opts.stored || null;
    let current = opts.value || null; // in CRS84, as the map shows it
    let own = stored ? stored.value : null; // the same in the stored CRS; null until it is asked for
    let asStored = !!(stored && stored.chosen);
    let asked = 0; // the last conversion asked for
    let behind = false; // what was typed in the stored CRS is not on the map yet
    /** Whether conversion `mine` is still the last one asked for, once the typing or the drawing rests. */
    const rests = (mine) => new Promise((r) => setTimeout(() => r(mine === asked), 250));
    const text = el("textarea", { id, class: "mono records-geometry-wkt", rows: 3, cols: 60, spellcheck: "false",
      "aria-describedby": id + "-help " + id + "-error", placeholder: asStored ? "" : "POINT (4.35 50.85)" }, asStored ? exactWkt(own) : toWkt(current));
    const error = el("span", { class: "records-edit-problem", id: id + "-error", role: "alert", hidden: true });
    const help = el("span", { class: "muted small", id: id + "-help" },
      (stored ? "WKT in the coordinate system chosen above" : "WKT in WGS 84, longitude then latitude") + "; the geometry keeps the CRS it is stored in. Draw a part on the map, or pick Edit to move a vertex (drag it), add one (drag a midpoint) or delete one (right-click it).");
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
    const system = stored ? el("select", { id: id + "-crs", "aria-label": "Coordinate system of " + opts.label, onchange: () => {
      choose(system.value === "stored");
      stored.choose(asStored);
      showText();
    } }, el("option", { value: "stored" }, crsName(stored.crs) + " (as stored)"), el("option", { value: "wgs84" }, "WGS 84, longitude then latitude")) : null;
    if (system) system.value = asStored ? "stored" : "wgs84";
    const root = el("div", { class: "records-geometry" }, system ? el("span", {}, system) : null, text, error, help, tools, box, note);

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
    function choose(own) {
      asStored = own;
      system.value = own ? "stored" : "wgs84";
      text.placeholder = own ? "" : "POINT (4.35 50.85)";
    }
    // Where each position of the map lies in the stored CRS, as it was given: a vertex that a
    // drawing leaves alone keeps its digits.
    const given = new Map();
    const place = (c) => toWkt({ type: "Point", coordinates: c });
    function pair() {
      const there = positions(own);
      positions(current).forEach((c, i) => { if (there[i]) given.set(place(c), there[i]); });
    }
    if (own) pair();
    /** `current` in the stored CRS, to the millimetre where the map gives it. */
    async function converted(g) {
      if (!g) return null;
      const wkt = await stored.transform(toWkt(g), stored.crs);
      if (!wkt) throw new Error("it lies outside the area of that system");
      const there = parseWkt(wkt, { anyCrs: true });
      const degrees = positions(there).every((c) => Math.abs(c[0]) <= 180 && Math.abs(c[1]) <= 180);
      const unit = degrees ? 1e9 : 1e3;
      const from = positions(g);
      let i = 0;
      return mapped(there, (c) => given.get(place(from[i++])) || c.map((n) => Math.round(n * unit) / unit));
    }
    /** The box shows the geometry in the system chosen; what is sent stays as it was given. */
    async function showText() {
      say(null);
      if (!asStored) { if (!behind) { asked++; text.value = toWkt(current); } return; }
      if (own || !current) { text.value = exactWkt(own); return; }
      const mine = ++asked;
      if (!(await rests(mine))) return;
      let g = null;
      try { g = await converted(current); } catch (e) { note.textContent = "Not shown in " + crsName(stored.crs) + ": " + e.message; }
      if (mine !== asked || !g) return;
      own = g;
      pair();
      text.value = exactWkt(g);
      opts.onChange(g, null, stored.crs);
    }
    /** A new geometry in CRS84: from the text, the map or Clear (`write` puts it in the box). */
    function setGeometry(g, write) {
      current = g;
      own = null;
      behind = false;
      say(null);
      if (draw) show(g);
      opts.onChange(g, null);
      if (write) showText();
      else asked++;
    }
    /** A geometry typed in the stored CRS: sent as it is; the map gets it once converted. */
    async function setStored(g) {
      own = g;
      say(null);
      opts.onChange(g, null, stored.crs);
      const mine = ++asked;
      behind = true;
      if (!(await rests(mine))) return;
      let there = null;
      try {
        const wkt = g ? await stored.transform("<" + stored.crs + "> " + exactWkt(g), CRS84) : null;
        there = wkt ? parseWkt(wkt) : null;
      } catch (e) {
        // Not converted now (no answer): it can be saved all the same, the server checks it.
        if (mine === asked) note.textContent = "The map does not show it: " + e.message;
        return;
      }
      if (mine !== asked) return;
      behind = false;
      if (g && !there) {
        const error = new Error("These are no coordinates of " + crsName(stored.crs) + ".");
        say(error);
        opts.onChange(undefined, error);
        return;
      }
      current = there;
      pair();
      if (!asStored) text.value = toWkt(there);
      if (draw) { show(there); fit(there); }
    }
    text.addEventListener("input", () => {
      let g;
      try {
        if (stored) {
          const read = readIn(text.value, stored.crs, asStored);
          if (read.stored !== asStored) choose(read.stored);
          g = read.geometry;
        } else g = parseWkt(text.value);
      } catch (e) { asked++; say(e); opts.onChange(undefined, e); return; }
      if (asStored) { setStored(g); return; }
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
        own = null;
        behind = false;
        opts.onChange(g, null);
        showText();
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

  const api = { parseWkt, toWkt, exactWkt, readIn, crsName, numbers, parts, joined, bbox, same, field, outline };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.TripleTrailGeometry = api;
})(typeof window !== "undefined" ? window : globalThis);
