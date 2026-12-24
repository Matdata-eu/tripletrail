//! Every rewrite of a query against the query as it is written, differentially (#1703): from a
//! seed, a small random dataset of features with geometries and values, and random queries
//! around a spatial join or a join on values, each answered as usual and with the rewrites off
//! (`#pragma tt.spatial-rewrite`, `tt.equality-rewrite`, `tt.range-rewrite`, `tt.id-rewrites`
//! and `tt.optimizer`, on the evaluator alone), before and after random writes. The answers must
//! be the same: as multisets, or in order where the query orders every column. #1690, a
//! distance that a rewrite left out of every row, is the kind of fault this looks for.
//!
//! A mismatch prints the seed, the size of its data, the query with every part taken out that
//! the mismatch does not need, the features left that still show it, and the rewrites that make
//! it go away when they alone are off.
//!
//! Settings, as environment variables:
//! - `REWRITE_DIFF_SEED`: one seed alone, as a failure names it;
//! - `REWRITE_DIFF_SEEDS`: this many seeds from `REWRITE_DIFF_FIRST` (1 by default) on, in place
//!   of the short list that CI runs;
//! - `REWRITE_DIFF_QUERIES`: queries for each seed (12 by default);
//! - `REWRITE_DIFF_SECONDS`: go on with new seeds for so long, and list every mismatch at the end.
//!
//! The long version, to run before a release or after a change to a rewrite:
//!
//! ```sh
//! REWRITE_DIFF_SECONDS=3600 cargo test --release -p tripletrail --test rewrite_diff -- --nocapture
//! ```

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use std::fmt::Write as _;
use std::time::{Duration, Instant};
use tripletrail::Engine;

const PREFIXES: &str = "PREFIX ex: <http://example.org/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
";
const REWRITES: [&str; 5] = [
    "tt.spatial-rewrite off",
    "tt.equality-rewrite off",
    "tt.range-rewrite off",
    "tt.id-rewrites off",
    "tt.optimizer off",
];
const NO_CACHE: &str = "#pragma tt.result-cache off\n";
/// The seeds of the short run: quick ones in a debug build, together about half a minute.
/// Seeds 1 and 10 find #1690 on the code before its fix.
const SHORT: [u64; 16] = [1, 4, 6, 10, 16, 17, 20, 22, 24, 26, 27, 30, 34, 36, 38, 44];
/// Shrinking a mismatch stops after this long.
const SHRINK: Duration = Duration::from_secs(20);

/// A seeded xorshift generator.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
    /// From 0 to 1.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

// ---------- the data ----------

/// Values two features may share, with several forms of one value.
const NUMBERS: &[&str] = &[
    "1",
    "2",
    "3",
    "5",
    "8",
    "13",
    "1.0",
    "2.50",
    "2.5",
    "3e0",
    "5.0e0",
    "-4",
    "0",
    "\"03\"^^xsd:integer",
    "\"x\"^^xsd:integer",
    "\"NaN\"^^xsd:double",
];
const DATES: &[&str] = &[
    "\"2024-05-01\"^^xsd:date",
    "\"2024-06-01\"^^xsd:date",
    "\"2024-05-01T10:00:00Z\"^^xsd:dateTime",
    "\"2024-05-01T12:00:00+02:00\"^^xsd:dateTime",
    "\"2025-01-01T00:00:00\"^^xsd:dateTime",
];

/// How a seed's data is: how many features of each class, in how large a square, and how mixed.
struct Shape {
    a: usize,
    b: usize,
    /// The side of the square, in degrees: it sets how many pairs lie near each other.
    extent: f64,
    /// Percent of the geometries that are lines or polygons.
    shapes: u64,
    /// Percent in another coordinate system.
    crs: u64,
    /// Percent of the features without a geometry, with two, and with a value that is none.
    odd: u64,
}

impl Shape {
    fn new(rng: &mut Rng) -> Self {
        let (a, b) = rng.pick(&[
            (4, 3),
            (30, 20),
            (150, 60),
            (150, 4),
            (3, 200),
            (60, 150),
            (300, 25),
        ]);
        Self {
            a,
            b,
            extent: rng.pick(&[0.002, 0.03, 0.2, 0.2, 1.5]),
            shapes: rng.pick(&[0, 0, 40, 100]),
            crs: rng.pick(&[0, 0, 0, 30]),
            odd: rng.pick(&[0, 0, 15]),
        }
    }

    fn wkt(&self, rng: &mut Rng) -> String {
        // A grid of positions now and then, so that geometries touch and are equal.
        let snap = rng.chance(30);
        let mut at = |span: f64, from: f64| {
            let u = rng.unit();
            from + span * if snap { (u * 8.0).floor() / 8.0 } else { u }
        };
        let (x, y) = (at(self.extent, 4.0), at(self.extent, 50.0));
        let (w, h) = (
            at(self.extent / 6.0, 0.0) + self.extent / 40.0,
            at(self.extent / 6.0, 0.0) + self.extent / 40.0,
        );
        if rng.chance(self.crs) {
            // Points in latitude and longitude, and in web Mercator.
            return if rng.chance(50) {
                format!("<http://www.opengis.net/def/crs/EPSG/0/4326> POINT({y} {x})")
            } else {
                let r = 6_378_137.0_f64;
                let north = (std::f64::consts::FRAC_PI_4 + y.to_radians() / 2.0)
                    .tan()
                    .ln();
                format!(
                    "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT({} {})",
                    r * x.to_radians(),
                    r * north
                )
            };
        }
        if !rng.chance(self.shapes) {
            return format!("POINT({x} {y})");
        }
        if rng.chance(50) {
            format!("LINESTRING({x} {y}, {} {})", x + w, y + h)
        } else {
            format!(
                "POLYGON(({x} {y}, {0} {y}, {0} {1}, {x} {1}, {x} {y}))",
                x + w,
                y + h
            )
        }
    }

    /// The triples of feature `i` of `class`, in the graphs they are in.
    fn feature(&self, rng: &mut Rng, class: &str, i: usize) -> String {
        let s = format!("ex:{class}{i}");
        let mut t = format!("{s} a ex:{class} . ");
        let geometries = match rng.chance(self.odd) {
            true => rng.pick(&[0, 2, 3]),
            false => 1,
        };
        for g in 0..geometries {
            let value = if rng.chance(self.odd / 3) {
                rng.pick(&[
                    "\"POINT EMPTY\"^^geo:wktLiteral",
                    "\"nowhere\"",
                    "\"POINT(x)\"^^geo:wktLiteral",
                ])
                .to_owned()
            } else {
                format!("\"{}\"^^geo:wktLiteral", self.wkt(rng))
            };
            // On the feature itself, and on a geometry of it: a query takes either.
            if !rng.chance(self.odd) {
                write!(t, "{s} geo:asWKT {value} . ").unwrap();
            }
            write!(
                t,
                "{s} geo:hasGeometry {s}g{g} . {s}g{g} geo:asWKT {value} . "
            )
            .unwrap();
        }
        for _ in 0..rng.pick(&[0, 1, 1, 2]) {
            write!(t, "{s} ex:num {} . ", rng.pick(NUMBERS)).unwrap();
        }
        if rng.chance(70) {
            write!(t, "{s} ex:code \"c{}\" . ", rng.below(12)).unwrap();
        }
        if rng.chance(50) {
            write!(t, "{s} ex:day {} . ", rng.pick(DATES)).unwrap();
        }
        // Spread values, of which a range takes a few.
        if rng.chance(80) {
            let km = rng.below(1000);
            let exponent = rng.pick(&["", "", "e0"]);
            write!(t, "{s} ex:km {}.{}{exponent} . ", km / 10, km % 10).unwrap();
        }
        if rng.chance(50) {
            let (month, day, hour) = (rng.below(12) + 1, rng.below(28) + 1, rng.below(24));
            let zone = rng.pick(&["Z", "", "+02:00", "-11:00"]);
            write!(
                t,
                "{s} ex:since \"2024-{month:02}-{day:02}T{hour:02}:00:00{zone}\"^^xsd:dateTime . "
            )
            .unwrap();
        }
        if rng.chance(50) {
            write!(
                t,
                "{s} ex:ref ex:{}{} . ",
                rng.pick(&["A", "B"]),
                rng.below(12)
            )
            .unwrap();
        }
        match rng.below(8) {
            0 => format!("{t} ex:g1 {{ {t} }}"),
            1 => format!("ex:g1 {{ {t} }} ex:g2 {{ {t} }}"),
            2 => format!("{t} ex:g2 {{ {t} }}"),
            _ => t,
        }
    }

    fn features(&self, rng: &mut Rng) -> Vec<String> {
        let mut all: Vec<String> = (0..self.a).map(|i| self.feature(rng, "A", i)).collect();
        all.extend((0..self.b).map(|i| self.feature(rng, "B", i)));
        all
    }
}

fn engine(features: &[String]) -> Engine {
    let engine = Engine::new_tripletrail();
    let mut trig = PREFIXES.to_owned();
    for f in features {
        trig.push_str(f);
        trig.push('\n');
    }
    engine.load(RdfFormat::TriG, trig.as_bytes()).unwrap();
    engine
}

// ---------- the queries ----------

/// A part of a group: text, or a group of its own between two texts.
#[derive(Clone)]
enum Part {
    Text(String),
    Group(String, Vec<Part>, String),
}

impl Part {
    fn write(&self, out: &mut String) {
        match self {
            Self::Text(t) => out.push_str(t),
            Self::Group(open, parts, close) => {
                out.push_str(open);
                write_all(parts, out);
                out.push_str(close);
            }
        }
        out.push(' ');
    }
}

fn write_all(parts: &[Part], out: &mut String) {
    for p in parts {
        p.write(out);
    }
}

/// `parts` without their `n`th part, counted from the outside in; `None` past the last.
fn without(parts: &[Part], n: &mut usize) -> Option<Vec<Part>> {
    for (i, p) in parts.iter().enumerate() {
        if *n == 0 {
            let mut left = parts.to_vec();
            left.remove(i);
            return Some(left);
        }
        *n -= 1;
        if let Part::Group(open, inner, close) = p
            && let Some(inner) = without(inner, n)
        {
            let mut left = parts.to_vec();
            left[i] = Part::Group(open.clone(), inner, close.clone());
            return Some(left);
        }
    }
    None
}

#[derive(Clone)]
struct Query {
    /// What comes before the group: `SELECT …`.
    select: String,
    parts: Vec<Part>,
    /// What comes after it.
    modifiers: String,
    ordered: bool,
}

impl Query {
    fn text(&self) -> String {
        let mut q = format!("{} WHERE {{ ", self.select);
        write_all(&self.parts, &mut q);
        write!(q, "}} {}", self.modifiers).unwrap();
        q
    }
}

fn text(t: impl Into<String>) -> Part {
    Part::Text(t.into())
}

fn group(open: &str, parts: Vec<Part>, close: &str) -> Part {
    Part::Group(open.to_owned(), parts, close.to_owned())
}

/// The generator of a seed's queries.
struct Generator<'r> {
    rng: &'r mut Rng,
    extent: f64,
}

impl Generator<'_> {
    /// How the geometry `?w{v}` of `?{v}` is reached.
    fn geometry(&mut self, v: &str) -> Part {
        text(match self.rng.below(6) {
            0..=2 => format!("?{v} geo:asWKT ?w{v} ."),
            3 => format!("?{v} geo:hasGeometry/geo:asWKT ?w{v} ."),
            4 => format!("?{v} geo:hasGeometry ?g{v} . ?g{v} geo:asWKT ?w{v} ."),
            _ => format!("?{v} (geo:asWKT|geo:hasGeometry/geo:asWKT) ?w{v} ."),
        })
    }

    /// One side of a join: the features `?{v}` of a class with their geometry and, now and
    /// then, a number `?n{v}`, a code `?c{v}` or a day `?t{v}`.
    fn side(&mut self, v: &str, class: &str, values: bool) -> Vec<Part> {
        let class = text(format!("?{v} a ex:{class} ."));
        let mut parts = Vec::new();
        match self.rng.below(12) {
            0..=4 => parts.extend([class, self.geometry(v)]),
            5 | 6 => {
                parts.push(group(
                    &format!("{{ SELECT DISTINCT ?{v} {{"),
                    vec![class],
                    "} }",
                ));
                parts.push(self.geometry(v));
            }
            7 => {
                let distinct = self.rng.pick(&["", "DISTINCT "]);
                let inner = vec![class, self.geometry(v)];
                parts.push(group(
                    &format!("{{ SELECT {distinct}?{v} ?w{v} {{"),
                    inner,
                    "} }",
                ));
            }
            8 => {
                let k = self.rng.pick(&[1, 3, 20]);
                parts.push(group(
                    &format!("{{ SELECT DISTINCT ?{v} {{"),
                    vec![class],
                    &format!("}} ORDER BY ?{v} LIMIT {k} }}"),
                ));
                parts.push(self.geometry(v));
            }
            9 => {
                let (one, two) = (self.geometry(v), self.geometry(v));
                parts.push(class);
                parts.push(group("{", vec![one], "}"));
                parts.push(group("UNION {", vec![two], "}"));
                // A UNION needs both its branches: they are one part.
                let (Some(b), Some(a)) = (parts.pop(), parts.pop()) else {
                    unreachable!()
                };
                let mut t = String::new();
                write_all(&[a, b], &mut t);
                parts.push(text(t));
            }
            10 => {
                let geometry = self.geometry(v);
                parts.push(class);
                parts.push(group("OPTIONAL {", vec![geometry], "}"));
            }
            _ => {
                let graph = self.rng.pick(&["ex:g1", "ex:g2", "?graph"]);
                let inner = vec![class, self.geometry(v)];
                parts.push(group(&format!("GRAPH {graph} {{"), inner, "}"));
            }
        }
        if values || self.rng.chance(25) {
            parts.push(self.value(v));
        }
        if self.rng.chance(30) {
            parts.push(self.range(v));
        }
        parts
    }

    /// A range of a number or of a date-time, narrow enough now and then to start from.
    fn range(&mut self, v: &str) -> Part {
        let from = self.rng.below(100);
        let to = from + self.rng.pick(&[0, 1, 3, 10, 60]);
        let month = self.rng.below(12) + 1;
        let range = match self.rng.below(6) {
            0..=2 => format!("?{v} ex:km ?k{v} . FILTER(?k{v} >= {from} && ?k{v} <= {to}.5)"),
            3 => format!("?{v} ex:km ?k{v} . FILTER(?k{v} > {from})"),
            4 => format!("?{v} ex:num ?k{v} . FILTER({} < ?k{v})", from / 10),
            _ => format!(
                "?{v} ex:since ?k{v} . FILTER(?k{v} >= \"2024-{month:02}-05T00:00:00Z\"^^xsd:dateTime \
                 && ?k{v} < \"2024-{month:02}-15T12:00:00\"^^xsd:dateTime)"
            ),
        };
        // A group of its own, half the time: a filter on other parts of the query stays apart.
        if self.rng.chance(50) {
            text(format!("{{ {range} }}"))
        } else {
            text(range)
        }
    }

    fn value(&mut self, v: &str) -> Part {
        let triple = text(match self.rng.below(5) {
            0..=2 => format!("?{v} ex:num ?n{v} ."),
            3 => format!("?{v} ex:code ?n{v} ."),
            _ => format!("?{v} ex:day ?n{v} ."),
        });
        match self.rng.below(5) {
            0 => group("OPTIONAL {", vec![triple], "}"),
            _ => triple,
        }
    }

    fn distance(&mut self) -> String {
        let (a, b) = self.rng.pick(&[("?wa", "?wb"), ("?wb", "?wa")]);
        format!("geof:distance({a}, {b}, uom:metre)")
    }

    /// A distance in metres that some of the pairs lie within, or few, or nearly all.
    fn metres(&mut self) -> String {
        let share = self.rng.pick(&[0.0, 0.01, 0.03, 0.1, 0.1, 0.3, 1.5]);
        format!("{}", (share * self.extent * 100_000.0).round())
    }

    /// What joins the two sides, and whether it binds the distance `?d`.
    fn join(&mut self, spatial: bool) -> (Vec<Part>, bool) {
        if !spatial {
            let f = match self.rng.below(8) {
                0..=2 => "?na = ?nb".to_owned(),
                3 => "sameTerm(?na, ?nb)".to_owned(),
                4 => "?na = ?nb && ?a != ?b".to_owned(),
                5 => "?na = ?nb || ?wa = ?wb".to_owned(),
                6 => "?wa = ?wb".to_owned(),
                _ => "?na < ?nb && ?nb <= 5".to_owned(),
            };
            return (vec![text(format!("FILTER({f})"))], false);
        }
        let d = self.distance();
        let within = self.metres();
        let op = self.rng.pick(&["<", "<=", "<="]);
        match self.rng.below(12) {
            0..=6 => {
                let mut parts = vec![text(format!("BIND({d} AS ?d)"))];
                let filter = match self.rng.below(6) {
                    0..=2 => format!("?d {op} {within}"),
                    3 => format!("?d {op} {within} && ?d > {}", self.metres()),
                    4 => format!("{d} {op} {within}"),
                    _ => format!("{within} >= ?d"),
                };
                let filter = text(format!("FILTER({filter})"));
                if self.rng.chance(20) {
                    parts.insert(0, filter);
                } else {
                    parts.push(filter);
                }
                if self.rng.chance(25) {
                    let from = self.metres();
                    parts.push(text(format!("FILTER(?d >= {from})")));
                }
                if self.rng.chance(20) {
                    parts.push(text("BIND(?d / 1000 AS ?km)"));
                }
                if self.rng.chance(10) {
                    let d = self.distance();
                    parts.push(text(format!("BIND({d} AS ?again)")));
                }
                (parts, true)
            }
            7 => (vec![text(format!("FILTER({d} {op} {within})"))], false),
            8 => {
                let relation = self.relation();
                let mut parts = vec![text(format!("FILTER({relation})"))];
                parts.push(text(format!("BIND({d} AS ?d)")));
                (parts, true)
            }
            9 => {
                let relation = self.relation();
                (
                    vec![text(format!("FILTER({d} {op} {within} || {relation})"))],
                    false,
                )
            }
            _ => {
                let relation = self.relation();
                (vec![text(format!("FILTER({relation})"))], false)
            }
        }
    }

    fn relation(&mut self) -> String {
        let name = self.rng.pick(&[
            "sfIntersects",
            "sfIntersects",
            "sfWithin",
            "sfContains",
            "sfTouches",
            "sfEquals",
            "sfOverlaps",
            "sfCrosses",
            "sfDisjoint",
            "ehCoveredBy",
        ]);
        let not = if self.rng.chance(10) { "!" } else { "" };
        format!("{not}geof:{name}(?wa, ?wb)")
    }

    /// A test of one side against a constant geometry.
    fn near_constant(&mut self) -> Part {
        let (x, y) = (
            4.0 + self.extent * self.rng.unit(),
            50.0 + self.extent * self.rng.unit(),
        );
        let v = self.rng.pick(&["a", "b"]);
        let m = self.metres();
        text(format!(
            "FILTER(geof:distance(?w{v}, \"POINT({x} {y})\"^^geo:wktLiteral, uom:metre) < {m})"
        ))
    }

    /// Something beside the join that keeps, adds or drops rows.
    fn beside(&mut self) -> Part {
        let v = self.rng.pick(&["a", "b"]);
        match self.rng.below(8) {
            0 => group("OPTIONAL {", vec![text(format!("?{v} ex:ref ?r ."))], "}"),
            1 => group("MINUS {", vec![text(format!("?{v} ex:code \"c1\" ."))], "}"),
            2 => group(
                "FILTER NOT EXISTS {",
                vec![text(format!("?{v} ex:ref ex:B1 ."))],
                "}",
            ),
            3 => group(
                "FILTER EXISTS {",
                vec![text(format!("?{v} ex:num ?x ."))],
                "}",
            ),
            4 => text(format!("VALUES ?{v} {{ ex:A1 ex:B1 ex:A2 ex:B2 ex:A3 }}")),
            5 => text("FILTER(?a != ?b)"),
            6 => self.near_constant(),
            _ => {
                // The other side again, under names of its own.
                let near = self.metres();
                group(
                    "OPTIONAL {",
                    vec![
                        text("?z a ex:B ; geo:asWKT ?wz ."),
                        text(format!(
                            "FILTER(geof:distance(?wa, ?wz, uom:metre) < {near})"
                        )),
                    ],
                    "}",
                )
            }
        }
    }

    fn query(&mut self) -> Query {
        let spatial = self.rng.chance(75);
        let (first, second) = self
            .rng
            .pick(&[("A", "B"), ("A", "B"), ("B", "A"), ("A", "A")]);
        let one = self.side("a", first, !spatial);
        let two = self.side("b", second, !spatial);
        let (join, distance) = self.join(spatial);
        let mut parts = Vec::new();
        match self.rng.below(12) {
            // The second side joined in an OPTIONAL, or taken away.
            0 | 1 => {
                let word = self
                    .rng
                    .pick(&["OPTIONAL {", "FILTER EXISTS {", "FILTER NOT EXISTS {"]);
                parts.extend(one);
                let inner = two.into_iter().chain(join).collect();
                parts.push(group(word, inner, "}"));
            }
            2 => {
                // MINUS sees only its own group: the join is whole in there.
                parts.push(text(format!("?a a ex:{first} .")));
                let inner = one.into_iter().chain(two).chain(join).collect();
                parts.push(group("MINUS {", inner, "}"));
            }
            3 => {
                let (other, _) = self.join(spatial);
                let mut left = String::new();
                write_all(&[one.clone(), two.clone(), join].concat(), &mut left);
                let mut right = String::new();
                write_all(&[one, two, other].concat(), &mut right);
                parts.push(text(format!("{{ {left} }} UNION {{ {right} }}")));
            }
            4 => {
                let inner = one.into_iter().chain(two).chain(join).collect();
                parts.push(group("{", inner, "}"));
            }
            _ => {
                parts.extend(one);
                parts.extend(two);
                parts.extend(join);
            }
        }
        while self.rng.chance(30) {
            parts.push(self.beside());
        }
        let (select, modifiers, ordered) = self.select(distance);
        Query {
            select,
            parts,
            modifiers,
            ordered,
        }
    }

    /// What the query returns of its rows, and in what order.
    fn select(&mut self, distance: bool) -> (String, String, bool) {
        let d = if distance { " ?d" } else { "" };
        let by = if distance { "?d " } else { "" };
        // Ties in value (`1` and `1.0`) are told apart by the text.
        let every = format!("ORDER BY {by}STR(?a) STR(?b) STR(?wa) STR(?wb)");
        let plain = |s: String| (s, String::new(), false);
        match self.rng.below(13) {
            0 | 1 => plain(format!("SELECT ?a ?b{d}")),
            2 => plain("SELECT ?a ?b".to_owned()),
            3 => plain(format!("SELECT DISTINCT ?a{d}")),
            4 => plain("SELECT DISTINCT ?b".to_owned()),
            5 => plain("SELECT (COUNT(*) AS ?n)".to_owned()),
            6 => (
                "SELECT ?a (COUNT(*) AS ?n) (COUNT(DISTINCT ?b) AS ?k)".to_owned(),
                "GROUP BY ?a".to_owned(),
                false,
            ),
            7 if distance => (
                "SELECT ?a (MIN(?d) AS ?least) (MAX(?d) AS ?most) (COUNT(?d) AS ?n)".to_owned(),
                "GROUP BY ?a".to_owned(),
                false,
            ),
            8 if distance => plain("SELECT (MIN(?d) AS ?least) (COUNT(?d) AS ?n)".to_owned()),
            9 => (format!("SELECT ?a ?b ?wa ?wb{d}"), every, true),
            10 => {
                let k = self.rng.pick(&[1, 5, 40]);
                let from = self.rng.pick(&[0, 0, 3]);
                (
                    format!("SELECT ?a ?b ?wa ?wb{d}"),
                    format!("{every} LIMIT {k} OFFSET {from}"),
                    true,
                )
            }
            _ => plain("SELECT *".to_owned()),
        }
    }
}

// ---------- the comparison ----------

/// The answer to `query`: its rows, each as its sorted cells, sorted unless `ordered`; or the
/// error.
fn answer(engine: &Engine, query: &str, ordered: bool) -> Result<Vec<String>, String> {
    let QueryResults::Solutions(solutions) = engine.query(query).map_err(|e| e.to_string())? else {
        return Err("not a SELECT".to_owned());
    };
    let mut rows = Vec::new();
    for s in solutions {
        let s = s.map_err(|e| e.to_string())?;
        let mut cells: Vec<String> = s.iter().map(|(v, t)| format!("{v}={t}")).collect();
        cells.sort();
        rows.push(cells.join(" "));
    }
    if !ordered {
        rows.sort();
    }
    Ok(rows)
}

type Answer = Result<Vec<String>, String>;

fn same(a: &Answer, b: &Answer) -> bool {
    match (a, b) {
        (Ok(a), Ok(b)) => a == b,
        (Err(_), Err(_)) => true,
        _ => false,
    }
}

/// The query as it is written, evaluated by the evaluator alone.
fn written(engine: &Engine, q: &Query) -> Answer {
    let mut text = format!("{NO_CACHE}#pragma tt.executor spareval\n");
    for r in REWRITES {
        writeln!(text, "#pragma {r}").unwrap();
    }
    answer(engine, &format!("{text}{PREFIXES}{}", q.text()), q.ordered)
}

fn usual(engine: &Engine, q: &Query, hints: &str) -> Answer {
    let text = format!("{NO_CACHE}{hints}{PREFIXES}{}", q.text());
    answer(engine, &text, q.ordered)
}

fn differs(engine: &Engine, q: &Query) -> bool {
    !same(&usual(engine, q, ""), &written(engine, q))
}

/// The query with every part taken out that the mismatch does not need.
fn shrink_query(engine: &Engine, q: &Query, end: Instant) -> Query {
    let mut q = q.clone();
    let mut n = 0;
    while Instant::now() < end {
        let Some(parts) = without(&q.parts, &mut n.clone()) else {
            break;
        };
        let smaller = Query { parts, ..q.clone() };
        if differs(engine, &smaller) {
            q = smaller;
        } else {
            n += 1;
        }
    }
    q
}

/// The fewest features found that still show the mismatch, taking out ever smaller runs of them.
fn shrink_data(features: &[String], q: &Query, end: Instant) -> Vec<String> {
    let mut left = features.to_vec();
    if !differs(&engine(&left), q) {
        return left; // it takes the writes, too
    }
    let mut run = left.len() / 2;
    while run > 0 && Instant::now() < end {
        let mut from = 0;
        while from < left.len() && Instant::now() < end {
            let mut fewer = left.clone();
            fewer.drain(from..(from + run).min(left.len()));
            if differs(&engine(&fewer), q) {
                left = fewer;
            } else {
                from += run;
            }
        }
        run /= 2;
    }
    left
}

fn few(a: &Answer) -> String {
    match a {
        Ok(rows) => {
            let first: Vec<&str> = rows.iter().take(3).map(String::as_str).collect();
            let first: String = first.join(" | ").chars().take(500).collect();
            format!("{} rows: {first}", rows.len())
        }
        Err(e) => format!("error: {e}"),
    }
}

/// What a run saw, to tell that it tests something.
#[derive(Default)]
struct Seen {
    queries: usize,
    with_rows: usize,
    rewritten: usize,
    mismatches: Vec<String>,
}

fn check_seed(seed: u64, queries: usize, seen: &mut Seen) {
    let mut rng = Rng::new(seed);
    let shape = Shape::new(&mut rng);
    let mut features = shape.features(&mut rng);
    let engine_now = engine(&features);
    let mut generator = Generator {
        extent: shape.extent,
        rng: &mut rng,
    };
    let queries: Vec<Query> = (0..queries).map(|_| generator.query()).collect();
    for round in ["before", "after"] {
        if round == "after" {
            // Some features go, and others come: the indexes follow.
            for _ in 0..4 {
                let gone = features.remove(rng.below(features.len()));
                let class = rng.pick(&["A", "B"]);
                let i = 1000 + rng.below(1000);
                let new = shape.feature(&mut rng, class, i);
                for (verb, f) in [("DELETE", &gone), ("INSERT", &new)] {
                    let data = f
                        .replace("ex:g1 {", "GRAPH ex:g1 {")
                        .replace("ex:g2 {", "GRAPH ex:g2 {");
                    engine_now
                        .update(&format!("{PREFIXES}{verb} DATA {{ {data} }}"))
                        .unwrap();
                }
                features.push(new);
            }
        }
        // After the writes a few of them again.
        let again = if round == "before" {
            queries.len()
        } else {
            queries.len() / 3
        };
        for q in &queries[..again] {
            let (a, b) = (usual(&engine_now, q, ""), written(&engine_now, q));
            seen.queries += 1;
            let stats = engine_now.last_spatial_stats();
            seen.rewritten += usize::from(stats.filters + stats.joins > 0);
            seen.with_rows += usize::from(matches!(&b, Ok(rows) if !rows.is_empty()));
            if same(&a, &b) {
                continue;
            }
            let end = Instant::now() + SHRINK;
            let small = shrink_query(&engine_now, q, end);
            let data = shrink_data(&features, &small, end + SHRINK);
            let by: Vec<&str> = REWRITES
                .into_iter()
                .chain(["tt.executor spareval"])
                .filter(|r| {
                    same(
                        &usual(&engine_now, &small, &format!("#pragma {r}\n")),
                        &written(&engine_now, &small),
                    )
                })
                .collect();
            let shown = if data.len() > 6 {
                format!("{} features", data.len())
            } else {
                data.join("\n    ")
            };
            let report = format!(
                "seed {seed}, {round} the writes, {} A and {} B in {} degrees\n  query: {}\n  smaller: {}\n  \
                 as usual:   {}\n  as written: {}\n  right with: {by:?}\n  data left: {shown}\n",
                shape.a,
                shape.b,
                shape.extent,
                q.text(),
                small.text(),
                few(&usual(&engine_now, &small, "")),
                few(&written(&engine_now, &small)),
            );
            eprintln!("{report}");
            seen.mismatches.push(report);
        }
    }
}

#[test]
fn a_rewritten_query_answers_as_the_written_one() {
    let setting = |name: &str| {
        std::env::var(name).ok().map(|v| {
            v.parse::<u64>()
                .unwrap_or_else(|_| panic!("{name} is a number"))
        })
    };
    let queries = setting("REWRITE_DIFF_QUERIES").unwrap_or(12) as usize;
    let first = setting("REWRITE_DIFF_FIRST").unwrap_or(1);
    let mut seen = Seen::default();
    let start = Instant::now();
    if let Some(seed) = setting("REWRITE_DIFF_SEED") {
        check_seed(seed, queries, &mut seen);
    } else if let Some(seconds) = setting("REWRITE_DIFF_SECONDS") {
        let mut seed = first;
        while start.elapsed() < Duration::from_secs(seconds) {
            check_seed(seed, queries, &mut seen);
            seed += 1;
        }
        eprintln!("seeds {first} to {}", seed - 1);
    } else {
        let seeds = match setting("REWRITE_DIFF_SEEDS") {
            Some(n) => (first..first + n).collect(),
            None => SHORT.to_vec(),
        };
        for seed in seeds {
            check_seed(seed, queries, &mut seen);
        }
    }
    eprintln!(
        "{} queries, {} with rows, {} on the spatial index, {} mismatches, {:.0?}",
        seen.queries,
        seen.with_rows,
        seen.rewritten,
        seen.mismatches.len(),
        start.elapsed()
    );
    assert!(
        seen.mismatches.is_empty(),
        "{} mismatches (REWRITE_DIFF_SEED=n reruns one seed):\n{}",
        seen.mismatches.len(),
        seen.mismatches.join("\n")
    );
    // Most queries must find something, and many must take the index, or the test compares
    // nothing with nothing.
    if std::env::var_os("REWRITE_DIFF_SEED").is_none() {
        assert!(
            seen.with_rows * 5 > seen.queries * 2 && seen.rewritten * 5 > seen.queries,
            "of {} queries only {} had rows, and {} used the spatial index",
            seen.queries,
            seen.with_rows,
            seen.rewritten
        );
    }
}
