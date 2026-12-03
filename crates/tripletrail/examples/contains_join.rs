//! Times a containment join of a few large multipolygons with many lines, every geometry
//! in three CRSs (#784): `contains_join [areas] [lines] [runs]`.
//!
//! Each feature has its geometry in EPSG:25832, EPSG:4326 and CRS84; the query keeps the
//! EPSG:25832 literals by their CRS prefix, as an ETL over such a graph does. The areas are
//! wavy multipolygons of 1 to 3 parts and 60 to 10,000 vertices each (up to about 150,000
//! characters of WKT), the lines short ones of 4 to 16 vertices. The same pairs are counted
//! with the join and with a box filter plus a test per pair in a `BIND`.
use std::fmt::Write as _;
use std::time::Instant;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

/// A small deterministic generator (xorshift), so every run writes the same data.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

const EX: &str = "http://example.org/784#";
const GEO: &str = "http://www.opengis.net/ont/geosparql#";
const EPSG: &str = "http://www.opengis.net/def/crs/EPSG/0/";

/// About lon/lat of UTM zone 32N coordinates, near enough for the other two copies.
fn lonlat(x: f64, y: f64) -> (f64, f64) {
    let lat = y / 110_574.0;
    let lon = 9.0 + (x - 500_000.0) / (111_320.0 * lat.to_radians().cos());
    (lon, lat)
}

/// The WKT of `parts` (rings of x, y) in EPSG:25832, EPSG:4326 (lat lon) and CRS84.
fn three(kind: &str, parts: &[Vec<(f64, f64)>]) -> [String; 3] {
    let mut out = [String::new(), String::new(), String::new()];
    for (c, o) in out.iter_mut().enumerate() {
        if c < 2 {
            let _ = write!(o, "<{EPSG}{}> ", ["25832", "4326"][c]);
        }
        o.push_str(kind);
        o.push_str(if kind == "MULTIPOLYGON" { "(" } else { "" });
        for (i, ring) in parts.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            o.push_str(if kind == "MULTIPOLYGON" { "((" } else { "(" });
            for (j, &(x, y)) in ring.iter().enumerate() {
                if j > 0 {
                    o.push(',');
                }
                let (lon, lat) = lonlat(x, y);
                let _ = match c {
                    0 => write!(o, "{x:.3} {y:.3}"),
                    1 => write!(o, "{lat:.8} {lon:.8}"),
                    _ => write!(o, "{lon:.8} {lat:.8}"),
                };
            }
            o.push_str(if kind == "MULTIPOLYGON" { "))" } else { ")" });
        }
        o.push_str(if kind == "MULTIPOLYGON" { ")" } else { "" });
    }
    out
}

/// A feature's quads, in named graph `graph` (`None`: the default graph).
fn feature(out: &mut String, id: &str, class: &str, wkts: [String; 3], graph: Option<usize>) {
    let g = graph.map_or(String::new(), |g| format!(" <{EX}graph{g}>"));
    let _ = writeln!(
        out,
        "<{EX}{id}> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <{EX}{class}>{g} ."
    );
    for (c, w) in wkts.iter().enumerate() {
        let _ = writeln!(
            out,
            "<{EX}{id}> <{GEO}hasGeometry> <{EX}{id}/g{c}>{g} .\n<{EX}{id}/g{c}> <{GEO}asWKT> \"{w}\"^^<{GEO}wktLiteral>{g} ."
        );
    }
}

fn data(areas: usize, lines: usize, graphs: usize) -> String {
    let graph = |i: usize| (graphs > 0).then(|| i % graphs);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut out = String::new();
    let (x0, x1, y0, y1) = (450_000.0, 750_000.0, 5_400_000.0, 6_000_000.0);
    let mut chars = 0;
    for a in 0..areas {
        let parts = 1 + (rng.next() * 3.0) as usize;
        let mut rings = Vec::new();
        for _ in 0..parts {
            let (cx, cy) = (x0 + rng.next() * (x1 - x0), y0 + rng.next() * (y1 - y0));
            let r = 20_000.0 + rng.next() * 40_000.0;
            // 60 to 10,000 vertices, most of them few.
            let n = (60.0 * (10_000.0f64 / 60.0).powf(rng.next() * rng.next())) as usize;
            let (k, phase) = (3.0 + (rng.next() * 6.0).floor(), rng.next() * 6.3);
            let mut ring: Vec<(f64, f64)> = (0..n)
                .map(|i| {
                    let t = i as f64 / n as f64 * std::f64::consts::TAU;
                    let rr = r * (1.0 + 0.25 * (k * t + phase).sin() + 0.02 * rng.next());
                    (cx + rr * t.cos(), cy + rr * t.sin())
                })
                .collect();
            ring.push(ring[0]);
            rings.push(ring);
        }
        let w = three("MULTIPOLYGON", &rings);
        chars = chars.max(w[0].len());
        feature(&mut out, &format!("area{a}"), "Subnetwork", w, graph(a));
    }
    eprintln!("largest area: {chars} characters of WKT");
    for l in 0..lines {
        let (mut x, mut y) = (x0 + rng.next() * (x1 - x0), y0 + rng.next() * (y1 - y0));
        let n = 4 + (rng.next() * 12.0) as usize;
        let mut line = Vec::with_capacity(n);
        let heading = rng.next() * std::f64::consts::TAU;
        for _ in 0..n {
            line.push((x, y));
            let h = heading + (rng.next() - 0.5);
            x += 150.0 * h.cos();
            y += 150.0 * h.sin();
        }
        feature(
            &mut out,
            &format!("ne{l}"),
            "NetElement",
            three("LINESTRING", &[line]),
            graph(l),
        );
    }
    out
}

const PREFIXES: &str = "PREFIX ex: <http://example.org/784#>
PREFIX gsp: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
";

const JOIN: &str = "SELECT (COUNT(*) AS ?n) {
  ?area a ex:Subnetwork ; gsp:hasGeometry/gsp:asWKT ?a .
  FILTER(STRSTARTS(STR(?a), \"<http://www.opengis.net/def/crs/EPSG/0/25832>\"))
  ?ne a ex:NetElement ; gsp:hasGeometry/gsp:asWKT ?w .
  FILTER(STRSTARTS(STR(?w), \"<http://www.opengis.net/def/crs/EPSG/0/25832>\"))
  FILTER(geof:sfContains(?a, ?w))
}";

const BIND: &str = "SELECT (COUNT(*) AS ?n) {
  ?area a ex:Subnetwork ; gsp:hasGeometry/gsp:asWKT ?a .
  FILTER(STRSTARTS(STR(?a), \"<http://www.opengis.net/def/crs/EPSG/0/25832>\"))
  ?ne a ex:NetElement ; gsp:hasGeometry/gsp:asWKT ?w .
  FILTER(STRSTARTS(STR(?w), \"<http://www.opengis.net/def/crs/EPSG/0/25832>\"))
  BIND(geof:minX(?a) AS ?ax0) BIND(geof:maxX(?a) AS ?ax1) BIND(geof:minY(?a) AS ?ay0) BIND(geof:maxY(?a) AS ?ay1)
  FILTER(geof:minX(?w) >= ?ax0 && geof:maxX(?w) <= ?ax1 && geof:minY(?w) >= ?ay0 && geof:maxY(?w) <= ?ay1)
  BIND(geof:sfContains(?a, ?w) AS ?ok) FILTER(?ok)
}";

fn count(engine: &Engine, q: &str) -> String {
    let QueryResults::Solutions(mut s) = engine.query(&format!("{PREFIXES}{q}")).unwrap() else {
        panic!("not a SELECT")
    };
    s.next().unwrap().unwrap().get("n").unwrap().to_string()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let areas: usize = args.next().map_or(90, |a| a.parse().unwrap());
    let lines: usize = args.next().map_or(11_000, |a| a.parse().unwrap());
    let runs: usize = args.next().map_or(2, |a| a.parse().unwrap());
    let skip_bind = std::env::var("SKIP_BIND").is_ok();
    let t = Instant::now();
    // GRAPHS=n: the features in n named graphs, read as the union default graph.
    let graphs: usize = std::env::var("GRAPHS").map_or(0, |g| g.parse().unwrap());
    let text = data(areas, lines, graphs);
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::NQuads, text.as_bytes()).unwrap();
    engine.set_union_default_graph(graphs > 0);
    eprintln!(
        "{areas} areas, {lines} lines: {} MB loaded in {:.1} s",
        text.len() >> 20,
        t.elapsed().as_secs_f64()
    );
    engine.spatial_index().unwrap();
    for run in 0..runs {
        let t = Instant::now();
        let n = count(&engine, JOIN);
        let st = engine.last_spatial_stats();
        eprintln!(
            "join run {run}: {:.2} s, n={n} (lookup {:.2} s, pairing {:.2} s)",
            t.elapsed().as_secs_f64(),
            st.lookup.as_secs_f64(),
            st.pairing.as_secs_f64()
        );
    }
    if !skip_bind {
        let t = Instant::now();
        let n = count(&engine, BIND);
        eprintln!("bind form: {:.2} s, n={n}", t.elapsed().as_secs_f64());
    }
}
