// WKT read as GeoJSON, with what is wrong said by its place, and written back: for the Records
// page's geometry field (#1156) and the Search page's Where facet (#1669). Pure: node tests it.

const CRS84 = /^<?https?:\/\/www\.opengis\.net\/def\/crs\/OGC\/1\.3\/CRS84>?$/i;
const TYPES = {
  POINT: "Point", LINESTRING: "LineString", POLYGON: "Polygon", MULTIPOINT: "MultiPoint",
  MULTILINESTRING: "MultiLineString", MULTIPOLYGON: "MultiPolygon", GEOMETRYCOLLECTION: "GeometryCollection",
};

/**
 * A WKT text as a GeoJSON geometry, `null` for an empty text; an `Error` saying what is wrong
 * otherwise. The coordinates are WGS 84, longitude latitude (CRS84). A GeoSPARQL CRS before them
 * may only be that one, unless `anyCrs`, which reads the coordinates of another as they are.
 */
function parseWkt(text, { anyCrs = false } = {}) {
  let s = (text || "").trim();
  if (!s) return null;
  let lonLat = true;
  const crs = /^<([^>]*)>\s*/.exec(s);
  if (crs) {
    lonLat = CRS84.test(crs[1]);
    if (!lonLat && !anyCrs) throw new Error("Give the coordinates in WGS 84, longitude then latitude, without " + crs[1] + ": the geometry keeps the CRS it is stored in.");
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
    if (lonLat && (Math.abs(p[0]) > 180 || Math.abs(p[1]) > 90)) throw new Error(`${p[0]} ${p[1]} is not a longitude and latitude: give the coordinates in WGS 84, longitude first.`);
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

export { parseWkt, toWkt };
