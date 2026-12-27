// The Map page's overview (#1214): what the layers shown hold in the map's view, under the
// filters, the area and the time: a count per layer and per value of its facets, and the
// listed features to download as GeoJSON or CSV. map.js calls
// MapOverview.control(ctx) once the map is made, and `update()` when the filters
// change.
//
// The counts come from `/{ds}/tiles/facets` with the view as `bbox`, one request for every
// layer shown, answered from the facet index: no feature is loaded to count it. The download
// pages through the OGC API's items of each layer with the same filters and box.
//
// The parts at the top (the box of a view, WKT, CSV) need no browser, so
// `node --test "crates/tripletrail-server/ui/test/*.test.js"` checks them.

/** Features a download takes at most, all layers together. */
const MOST = 50000;
/** Values listed per facet before "n more". */
const VALUES = 6;
const KEY = "tripletrail-map-overview";

/** The map's view as `bbox=minLon,minLat,maxLon,maxLat` (CRS84), widened to 5 decimals and
 *  clamped to the world; null for a view of the whole world. */
function bboxOf(west, south, east, north) {
  if (east - west >= 360) { west = -180; east = 180; }
  // Rounded to 1e-9 first, so that 4.4 stays 4.4 and does not become 4.40001.
  const floor = (v) => Math.floor(Math.round(v * 1e9) / 1e4) / 1e5;
  const ceil = (v) => Math.ceil(Math.round(v * 1e9) / 1e4) / 1e5;
  const w = Math.max(-180, floor(west));
  const s = Math.max(-90, floor(south));
  const e = Math.min(180, ceil(east));
  const n = Math.min(90, ceil(north));
  if (w <= -180 && s <= -90 && e >= 180 && n >= 90) return null;
  // A view across the antimeridian: the part east of it is left to the next pan.
  return [w, s, Math.max(w, e), n].join(",");
}

const num = (v) => String(Math.round(v * 1e7) / 1e7);
const pos = (p) => num(p[0]) + " " + num(p[1]);
const ring = (r) => "(" + r.map(pos).join(", ") + ")";
const poly = (rings) => "(" + rings.map(ring).join(", ") + ")";
/** A GeoJSON geometry as WKT (CRS84), every type; "" for none. */
function wkt(g) {
  if (!g) return "";
  switch (g.type) {
    case "Point": return "POINT(" + pos(g.coordinates) + ")";
    case "MultiPoint": return "MULTIPOINT(" + g.coordinates.map((p) => "(" + pos(p) + ")").join(", ") + ")";
    case "LineString": return "LINESTRING" + ring(g.coordinates);
    case "MultiLineString": return "MULTILINESTRING(" + g.coordinates.map(ring).join(", ") + ")";
    case "Polygon": return "POLYGON" + poly(g.coordinates);
    case "MultiPolygon": return "MULTIPOLYGON(" + g.coordinates.map(poly).join(", ") + ")";
    case "GeometryCollection": return "GEOMETRYCOLLECTION(" + (g.geometries || []).map(wkt).join(", ") + ")";
    default: return "";
  }
}

/** A CSV cell: quoted when it must be, and with `'` before what a spreadsheet would run as
 *  a formula (as the server's own CSV does). */
function cell(v) {
  let s = v == null ? "" : Array.isArray(v) ? v.map((x) => (typeof x === "object" && x ? JSON.stringify(x) : String(x))).join(" | ")
    : typeof v === "object" ? JSON.stringify(v) : String(v);
  if (/^[=+\-@\t\r]/.test(s) && !/^[-+]?\d/.test(s)) s = "'" + s;
  return /[",\n\r]/.test(s) ? '"' + s.replace(/"/g, '""') + '"' : s;
}

/** The IRI of the feature the OGC API gives as `id` (#1635): there `%`, `#` and `?` are
 *  percent-encoded, and an IRI under the dataset's base IRI (`base`, when it has one) is only
 *  its local part. */
function iriOf(id, base) {
  const iri = String(id).replace(/%(25|23|3F)/gi, (m) => decodeURIComponent(m));
  return !base || /^[a-z][a-z0-9+.-]*:/i.test(iri) ? iri : base + iri;
}

/** How a value of a facet of booleans reads, "yes" or "no" (#1636); null for any other value. */
function yesNo(facet, value) {
  if (!facet.boolean) return null;
  return value === "true" || value === "1" ? "yes" : value === "false" || value === "0" ? "no" : null;
}

/** The end of a facet's span (#2210): a number as `fmt` writes it, a year without a separator for
 *  thousands, and a date as its text. */
function bound(facet, value, fmt) {
  return typeof value === "number" && !facet.year ? fmt(value) : String(value);
}

/** Features of several layers ([{layer, feature}]) as CSV: `layer`, `id` (the feature's IRI),
 *  a column per property in the order first met, and `geometry` as WKT. */
function toCsv(rows, base) {
  const keys = [];
  const seen = new Set();
  for (const { feature } of rows) for (const k of Object.keys(feature.properties || {})) if (!seen.has(k)) { seen.add(k); keys.push(k); }
  const head = ["layer", "id", ...keys, "geometry"];
  const lines = [head.map(cell).join(",")];
  for (const { layer, feature } of rows) {
    const p = feature.properties || {};
    lines.push([layer, iriOf(feature.id, base), ...keys.map((k) => p[k]), wkt(feature.geometry)].map(cell).join(","));
  }
  return lines.join("\r\n") + "\r\n";
}

/** Features of several layers as one GeoJSON FeatureCollection, each with its `layer`. */
function toGeoJson(rows) {
  return {
    type: "FeatureCollection",
    features: rows.map(({ layer, feature }) => ({
      type: "Feature", id: feature.id, geometry: feature.geometry || null,
      properties: { layer, ...(feature.properties || {}) },
    })),
  };
}

/** A layer's answer of `/tiles/facets` as the overview lists it: its count, and its facets
 *  of values (with their most frequent values) and of numbers (with their span). */
function summary(out) {
  if (!out) return null;
  const facets = [];
  for (const f of out.facets || []) {
    if (f.text) continue;
    if (f.range) {
      if (f.min != null) facets.push({ key: f.key, title: f.title || f.key, range: true, min: f.min, max: f.max, ...(f.year ? { year: true } : {}) });
      continue;
    }
    const values = (f.values || []).filter((v) => v.count > 0);
    if (!values.length) continue;
    facets.push({
      key: f.key, title: f.title || f.key,
      values: values.slice(0, VALUES).map((v) => ({ value: v.value, label: v.label || yesNo(f, v.value) || v.value, count: v.count })),
      more: values.length - Math.min(values.length, VALUES) + (f.more ? 1 : 0), open: !!f.more,
    });
  }
  return { features: out.counted === false ? null : out.features, error: out.counted === false ? out.error || "too large to count" : null, facets };
}

/** The overview, as a map control: a header that opens and closes it, a list per layer
 *  and two downloads. `ctx`: {map, ui, ds, shown() (the collections shown), filters()
 *  (URLSearchParams of every layer's filters, area and time), facetsUrl(query),
 *  items(c) (the OGC API items of a layer under its filters, f=json), idBase (what their
 *  ids are relative to, if anything), getJson(url)}. */
function control(ctx) {
  const { map, ui } = ctx;
  const el = (...a) => ui.el(...a);
  const fmt = (n) => ui.fmtNum(n);
  let open = false;
  try { open = localStorage.getItem(KEY) === "open"; } catch (e) { /* storage off */ }
  const total = el("span", { class: "muted small map-ov-total" });
  const head = el("button", { type: "button", class: "map-ov-head", id: "map-ov-head", "aria-expanded": String(open), "aria-controls": "map-ov-body" },
    el("span", { class: "map-ov-caret", "aria-hidden": "true" }), el("strong", {}, "Overview"), total);
  const list = el("div", { class: "map-ov-list", "aria-live": "polite" });
  const note = el("p", { class: "muted small map-ov-note", role: "status" });
  const geo = el("button", { type: "button", class: "btn small", id: "map-ov-geojson", onclick: () => download("geojson") }, "GeoJSON");
  const csv = el("button", { type: "button", class: "btn small", id: "map-ov-csv", onclick: () => download("csv") }, "CSV");
  const body = el("div", { class: "map-ov-body", id: "map-ov-body", role: "region", "aria-label": "What the map holds in view", hidden: !open },
    el("p", { class: "muted small map-ov-intro" }, "The layers shown, in this view, under the filters."),
    list,
    el("div", { class: "map-ov-foot" }, el("span", { class: "small" }, "Download the listed features:"), geo, csv),
    note);
  const wrap = el("div", { class: "maplibregl-ctrl map-overview card" + (open ? " open" : ""), id: "map-overview" }, head, body);
  head.addEventListener("click", () => {
    open = !open;
    try { localStorage.setItem(KEY, open ? "open" : "closed"); } catch (e) { /* storage off */ }
    head.setAttribute("aria-expanded", String(open));
    body.hidden = !open;
    wrap.classList.toggle("open", open);
    if (open) update(); else total.textContent = "";
  });
  wrap.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && open) { e.stopPropagation(); head.click(); head.focus(); }
  });

  let last = []; // [{c, s}] of the last answer, for the download
  let round = 0;
  let timer = null;
  const view = () => {
    const b = map.getBounds();
    return bboxOf(b.getWest(), b.getSouth(), b.getEast(), b.getNorth());
  };
  /** The filters of every layer shown, its area, its time and the view, as `/tiles/facets` takes them.
   *  `filtered`: a property's counts under its own filter too, those of what the map draws (#2423). */
  const query = (layers) => {
    const q = ctx.filters();
    q.set("filtered", "true");
    const box = view();
    if (box) q.set("bbox", box);
    for (const c of layers) q.append("collection", c.id);
    return q;
  };
  async function count() {
    const mine = ++round;
    const layers = ctx.shown();
    wrap.classList.add("map-ov-busy");
    if (!layers.length) {
      last = [];
      list.replaceChildren(el("p", { class: "muted small map-ov-empty" }, "No layer shown: tick one in the layer list."));
      total.textContent = "";
      geo.disabled = csv.disabled = true;
      wrap.classList.remove("map-ov-busy");
      return;
    }
    if (!list.childElementCount) list.replaceChildren(el("p", { class: "muted small map-ov-empty" }, "Counting…"));
    const found = new Map();
    try {
      for (let i = 0; i < layers.length; i += 64) {
        const out = await ctx.getJson(ctx.facetsUrl(query(layers.slice(i, i + 64))));
        if (mine !== round) return;
        for (const one of out.collections || []) found.set(one.collection, summary(one));
      }
    } catch (e) {
      if (mine !== round) return;
      wrap.classList.remove("map-ov-busy");
      list.replaceChildren(el("p", { class: "error small" }, "Not counted: " + (e.message || e)));
      return;
    }
    last = layers.map((c) => ({ c, s: found.get(c.id) })).filter((x) => x.s);
    draw();
    wrap.classList.remove("map-ov-busy");
  }
  function draw() {
    const z = map.getZoom();
    const sum = last.reduce((n, { s }) => n + (s.features || 0), 0);
    total.textContent = fmt(sum) + " in view";
    geo.disabled = csv.disabled = sum === 0;
    if (!last.some(({ s }) => s.features || s.error)) {
      list.replaceChildren(el("p", { class: "muted small map-ov-empty" }, "Nothing in view. Zoom out, pan, or loosen the filters."));
      return;
    }
    list.replaceChildren(...last.map(({ c, s }) => el("section", { class: "map-ov-layer", "data-layer": c.id },
      el("h4", {}, el("span", { class: "map-swatch", style: "background:" + (c.color || "currentColor") }), el("span", { class: "map-ov-name" }, c.title || c.id),
        el("span", { class: "num map-ov-count" }, s.features == null ? "–" : fmt(s.features))),
      s.error ? el("p", { class: "muted small" }, "Not counted: " + s.error) : null,
      c.minZoom && z < c.minZoom ? el("p", { class: "muted small" }, `Drawn from zoom ${c.minZoom}.`) : null,
      ...(s.features ? s.facets : []).map((f) => f.range
        ? el("p", { class: "small map-ov-range" }, el("span", { class: "muted" }, f.title + ": "), bound(f, f.min, fmt) + " – " + bound(f, f.max, fmt))
        : el("div", { class: "map-ov-facet" }, el("div", { class: "muted small" }, f.title),
          el("ul", {}, ...f.values.map((v) => el("li", {}, el("span", { class: "map-ov-value", title: v.value }, v.label), el("span", { class: "num muted" }, fmt(v.count)))),
            f.more > 0 ? el("li", { class: "muted small" }, f.open ? "and more" : `${fmt(f.more)} more`) : null))))));
  }
  /** Counts again shortly after the last change; nothing while closed. */
  function update() {
    if (!open) return;
    clearTimeout(timer);
    timer = setTimeout(count, 250);
  }
  map.on("moveend", update);

  async function download(kind) {
    const layers = last.filter(({ s }) => s.features);
    if (!layers.length) return;
    geo.disabled = csv.disabled = true;
    note.textContent = "Downloading…";
    const rows = [];
    let cut = false;
    // A layer that fails (one too heavy for the query memory, #1282) is left out and named,
    // rather than failing the whole download.
    const failed = [];
    for (const { c } of layers) {
      const u = new URL(ctx.items(c));
      const box = view();
      if (box) u.searchParams.set("bbox", box);
      u.searchParams.set("limit", "10000");
      const before = rows.length;
      let next = u.href;
      try {
        while (next) {
          const page = await ctx.getJson(next);
          for (const feature of page.features || []) {
            if (rows.length >= MOST) { cut = true; break; }
            rows.push({ layer: c.id, feature });
          }
          if (cut) break;
          const link = (page.links || []).find((l) => l.rel === "next");
          next = link ? link.href : null;
        }
      } catch (e) {
        rows.length = before;
        failed.push({ c, e });
      }
      if (cut) break;
    }
    if (failed.length === layers.length) {
      note.textContent = "";
      geo.disabled = csv.disabled = false;
      ui.fail(failed[0].e);
      return;
    }
    const name = ctx.ds + "-map." + (kind === "csv" ? "csv" : "geojson");
    const blob = kind === "csv"
      ? new Blob([toCsv(rows, ctx.idBase)], { type: "text/csv" })
      : new Blob([JSON.stringify(toGeoJson(rows))], { type: "application/geo+json" });
    const a = el("a", { href: URL.createObjectURL(blob), download: name });
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 10000);
    note.textContent = (cut ? `The first ${fmt(MOST)} features, in ${name}: zoom in or filter for the rest.` : `${fmt(rows.length)} features in ${name}.`)
      + failed.map(({ c, e }) => ` Left out ${c.title || c.id}: ${e.message || e}`).join("");
    geo.disabled = csv.disabled = false;
  }

  if (open) map.once("load", update);
  return {
    control: { onAdd: () => wrap, onRemove: () => { clearTimeout(timer); round++; wrap.remove(); } },
    update,
  };
};

export { bboxOf, wkt, cell, iriOf, yesNo, bound, toCsv, toGeoJson, summary, MOST, VALUES, control };
