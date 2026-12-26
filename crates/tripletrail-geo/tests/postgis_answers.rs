//! The `st:` and `geof:` functions against the answers of PostGIS in `tests/postgis/`, where the
//! README says how they are made and how to add a function (#2361).

use geo::line_measures::{Distance, Euclidean};
use geo::{BoundingRect, Coord, CoordsIter, Geometry, Line, Point};
use oxigraph::model::{Literal, NamedNode, Term};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tripletrail_geo::{ST, function_table, parse_wkt_literal};

const ANSWERS: &str = include_str!("postgis/answers.txt");
const DIFFERENCES: &str = include_str!("postgis/differences.txt");
const NOT_COMPARED: &str = include_str!("postgis/not_compared.txt");
const GEOF: &str = "http://www.opengis.net/def/function/geosparql/";

fn wkt(text: &str) -> Term {
    let datatype = NamedNode::new_unchecked("http://www.opengis.net/ont/geosparql#wktLiteral");
    Literal::new_typed_literal(text, datatype).into()
}

/// The lines of a file that say something, each in two parts.
fn lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            l.split_once('\t')
                .unwrap_or_else(|| panic!("no tab in {l:?}"))
        })
}

/// The calls of differences.txt, each with the reason above it in brackets.
fn differences() -> Vec<&'static str> {
    let mut reason = None;
    let mut out = Vec::new();
    for line in DIFFERENCES.lines().map(str::trim) {
        if line.starts_with('[') {
            reason = Some(line);
        } else if !line.is_empty() && !line.starts_with('#') {
            assert!(reason.is_some(), "no reason above {line}");
            out.push(line);
        }
    }
    out
}

/// The arguments of a call: the names of shapes, numbers, and texts in quotes.
fn arguments(text: &str, shapes: &HashMap<&str, &str>) -> Vec<Term> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let end = match rest.strip_prefix('\'') {
            Some(quoted) => quoted.find('\'').expect("a closing quote") + 2,
            None => rest.find(',').unwrap_or(rest.len()),
        };
        let word = rest[..end].trim();
        rest = rest[end..].trim_start_matches(',').trim_start();
        out.push(if let Some(shape) = shapes.get(word) {
            wkt(shape)
        } else if let Some(text) = word.strip_prefix('\'') {
            Literal::from(text.trim_end_matches('\'')).into()
        } else if let Ok(n) = word.parse::<i64>() {
            Literal::from(n).into()
        } else {
            Literal::from(word.parse::<f64>().expect(word)).into()
        });
    }
    out
}

/// The points, lines and rings of a geometry, and its area.
#[derive(Default)]
struct Drawn {
    points: Vec<Coord<f64>>,
    lines: Vec<Line<f64>>,
    area: f64,
}

impl Drawn {
    fn new(g: &Geometry<f64>) -> Self {
        let mut out = Self::default();
        out.add(g);
        out
    }

    fn add(&mut self, g: &Geometry<f64>) {
        use geo::Area;
        match g {
            Geometry::GeometryCollection(c) => c.iter().for_each(|g| self.add(g)),
            Geometry::LineString(l) => self.lines.extend(l.lines()),
            Geometry::MultiLineString(m) => self.lines.extend(m.iter().flat_map(|l| l.lines())),
            Geometry::Polygon(p) => {
                self.area += p.unsigned_area();
                for ring in std::iter::once(p.exterior()).chain(p.interiors()) {
                    self.lines.extend(ring.lines());
                }
            }
            Geometry::MultiPolygon(m) => {
                m.iter()
                    .for_each(|p| self.add(&Geometry::Polygon(p.clone())));
            }
            other => self.points.extend(other.coords_iter()),
        }
    }

    fn length(&self) -> f64 {
        self.lines.iter().map(|l| l.dx().hypot(l.dy())).sum()
    }

    /// Whether every point of this is on `other`, seen by the ends and middles of the lines.
    fn is_on(&self, other: &Self, near: f64) -> bool {
        let middle = |l: &Line<f64>| (l.start + l.end) / 2.0;
        let ends = self.lines.iter().flat_map(|l| [l.start, middle(l)]);
        ends.chain(self.points.iter().copied()).all(|c| {
            let to_line = |l: &Line<f64>| Euclidean.distance(l, &Point(c)) <= near;
            let to_point = |p: &Coord<f64>| Euclidean.distance(*p, c) <= near;
            other.lines.iter().any(to_line) || other.points.iter().any(to_point)
        })
    }
}

fn close(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= 1e-7 * (1.0 + b.abs())
}

/// Whether two answers are the same: numbers nearly, geometries as what they draw in 2-D, so
/// that the order of points and a multi-geometry of one member make no difference.
fn same(ours: Option<&str>, theirs: &str) -> bool {
    let Some(ours) = ours else {
        return theirs == "NULL";
    };
    let read = |text: &str| parse_wkt_literal(&wkt(text)).filter(|_| text.contains(['(', 'Y']));
    if let Some(measures) = theirs.strip_prefix("MEASURES ") {
        let theirs: Vec<f64> = measures.split(' ').map(|n| n.parse().expect(n)).collect();
        let Some(g) = read(ours) else { return false };
        let drawn = Drawn::new(&g.geometry);
        let Some(r) = g.geometry.bounding_rect() else {
            return false;
        };
        let (min, max) = (r.min(), r.max());
        let ours = [drawn.area, drawn.length(), min.x, min.y, max.x, max.y];
        // Curves are drawn with as many points, but not the same ones.
        return ours
            .iter()
            .zip(theirs)
            .all(|(a, b)| (a - b).abs() <= 0.01 * (1.0 + b.abs()));
    }
    if ours.replace('\n', "\\n") == theirs {
        return true;
    }
    if let (Ok(a), Ok(b)) = (ours.parse::<f64>(), theirs.parse::<f64>()) {
        return close(a, b);
    }
    let (Some(a), Some(b)) = (read(ours), read(theirs)) else {
        return false;
    };
    let (a, b) = (Drawn::new(&a.geometry), Drawn::new(&b.geometry));
    let far = |d: &Drawn| {
        let ends = d.lines.iter().map(|l| l.start);
        ends.chain(d.points.iter().copied())
            .fold(0.0, |m: f64, c| m.max(c.x.abs()).max(c.y.abs()))
    };
    let near = 1e-7 * (1.0 + b.length()) + 1e-9 * far(&b);
    close(a.area, b.area) && close(a.length(), b.length()) && a.is_on(&b, near) && b.is_on(&a, near)
}

/// Whether `call` is one that `pattern` stands for: a `*` in it is any text.
fn matches(pattern: &str, call: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = call.strip_prefix(first) else {
        return false;
    };
    let mut last = None;
    for part in parts {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
        last = Some(part);
    }
    match last {
        None => rest.is_empty(),
        Some(end) => call.ends_with(end),
    }
}

#[test]
fn answers_as_postgis() {
    let shapes: HashMap<&str, &str> = ANSWERS
        .lines()
        .filter_map(|l| l.strip_prefix("# ")?.split_once(" = "))
        .collect();
    let functions: HashMap<String, _> = function_table()
        .into_iter()
        .map(|(name, f)| {
            let name = name.as_str();
            let short = name.strip_prefix(ST).map(ToOwned::to_owned);
            let geof = || name.strip_prefix(GEOF).map(|n| format!("geof:{n}"));
            (short.or_else(geof).unwrap_or_else(|| name.to_owned()), f)
        })
        .collect();
    let differences = differences();
    let mut used = BTreeSet::new();
    let mut compared = BTreeSet::new();
    let mut wrong = Vec::new();
    for (call, theirs) in lines(ANSWERS) {
        let (name, args) = call.split_once('(').expect(call);
        let args = args.strip_suffix(')').expect(call);
        compared.insert(name);
        let ours = match functions.get(name) {
            Some(f) => f(&arguments(args, &shapes)),
            None => panic!("no function {name}"),
        };
        let ours = match &ours {
            Some(Term::Literal(l)) => {
                let text = l.value();
                let plain = text.strip_prefix('<').and_then(|t| t.split_once("> "));
                Some(plain.map_or(text, |(_, wkt)| wkt))
            }
            _ => None,
        };
        if same(ours, theirs) {
            continue;
        }
        let known = differences
            .iter()
            .position(|pattern| matches(pattern, call));
        match known {
            Some(i) => _ = used.insert(i),
            None => wrong.push(format!(
                "{call}\n  ours   {}\n  theirs {theirs}",
                ours.unwrap_or("NULL")
            )),
        }
    }
    println!(
        "{} calls of {} functions",
        lines(ANSWERS).count(),
        compared.len()
    );
    assert!(
        wrong.is_empty(),
        "{} answers differ from PostGIS's. Fix them, or name them with the reason in \
         tests/postgis/differences.txt:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    let stale: Vec<&str> = (differences.iter().enumerate())
        .filter(|(i, _)| !used.contains(i))
        .map(|(_, pattern)| *pattern)
        .collect();
    assert!(
        stale.is_empty(),
        "no longer different, take them out of differences.txt: {stale:#?}"
    );

    // Every function is compared, or it says why not.
    let not_compared: BTreeMap<&str, &str> = lines(NOT_COMPARED).collect();
    let mut missing: Vec<&String> = functions
        .keys()
        .filter(|n| n.starts_with("ST_") || n.starts_with("geof:"))
        .filter(|n| !compared.contains(n.as_str()) && !not_compared.contains_key(n.as_str()))
        .collect();
    missing.sort();
    assert!(
        missing.is_empty(),
        "add these to tests/postgis/compare.py or, with the reason, to not_compared.txt: {missing:?}"
    );
    let both: Vec<_> = not_compared
        .keys()
        .filter(|n| compared.contains(*n))
        .collect();
    assert!(
        both.is_empty(),
        "in not_compared.txt, but compared: {both:?}"
    );
}
