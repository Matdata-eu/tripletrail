//! More PostGIS functions under their `st:ST_*` names: constructors, accessors, editors,
//! affine transforms, measures and CRS handling. Semantics follow PostGIS for `geometry`
//! (planar, in the units of the CRS) unless a function says otherwise.

use crate::functions::{
    Func, FunctionTable, GEOF, ST, boolean, double, func, geom, integer, nothing_near, num,
    one_space,
};
use crate::heights::moved;
use crate::literal::{Crs, crs_from_iri, wkt_literal};
use crate::solid::P3;
use crate::ticking::{tick, tick_now};
use crate::vertical::Part;
use geo::HasDimensions;
use geo::line_measures::{Densify, Destination, Euclidean, Geodesic};
use geo::{
    BoundingRect, Closest, ClosestPoint, Contains, Coord, CoordsIter, Geometry, GeometryCollection,
    InteriorPoint, Intersects, Line, LineString, LinesIter, MultiLineString, MultiPoint,
    MultiPolygon, Orient, Point, Polygon, Rect, orient::Direction,
};
use oxigraph::model::NamedNode;
use oxigraph::model::{Literal, Term};
use spareval::custom_function_value_fits;
use std::f64::consts::PI;
use std::sync::Arc;

pub(crate) fn string(v: impl Into<String>) -> Option<Term> {
    Some(Literal::new_simple_literal(v).into())
}

pub(crate) fn int(t: &Term) -> Option<i64> {
    let v = num(t)?;
    (v.fract() == 0.0).then_some(v as i64)
}

/// The geometry of a function that writes one as text, and what its second argument, the number of
/// decimals, makes of that text (#2440). Without one the text stays as it is.
pub(crate) fn value_and_decimals(args: &[Term]) -> Option<(&Term, impl Fn(String) -> String)> {
    let (value, decimals) = match args {
        [value] => (value, None),
        // Less than none is none.
        [value, n] => (value, Some(usize::try_from(int(n)?.max(0)).ok()?)),
        _ => return None,
    };
    let write = move |text: String| match decimals {
        Some(n) => crate::wkt_out::with_decimals(&text, n),
        None => text,
    };
    Some((value, write))
}

/// The EPSG code of a CRS, as PostGIS's SRID (CRS84 is 4326, unknown is 0).
pub(crate) fn srid(crs: &Crs) -> i64 {
    match crs {
        Crs::Crs84 | Crs::Epsg4326 => 4326,
        Crs::Epsg4258 => 4258,
        Crs::Epsg4937 => 4937,
        Crs::Other(iri) => iri
            .rsplit_once("/EPSG/0/")
            .and_then(|(_, code)| code.parse().ok())
            .unwrap_or(0),
    }
}

/// The CRS of an SRID. 4326 becomes CRS84: PostGIS keeps 4326 data in longitude, latitude
/// order, which is what CRS84 literals hold.
pub(crate) fn crs_of_srid(srid: i64) -> Option<Crs> {
    if srid == 4326 {
        return Some(Crs::Crs84);
    }
    (srid > 0).then(|| crs_from_iri(&format!("http://www.opengis.net/def/crs/EPSG/0/{srid}")))
}

/// A box as PostGIS writes it: from the lower-left corner, up the left side first.
pub(crate) fn envelope(min: Coord<f64>, max: Coord<f64>) -> Geometry<f64> {
    let ring = vec![
        min,
        Coord { x: min.x, y: max.y },
        max,
        Coord { x: max.x, y: min.y },
        min,
    ];
    Geometry::Polygon(Polygon::new(LineString::new(ring), Vec::new()))
}

pub(crate) fn out(g: Geometry<f64>, crs: &Crs) -> Option<Term> {
    Some(wkt_literal(&g, crs))
}

fn points(g: &Geometry<f64>) -> Vec<Coord<f64>> {
    g.coords_iter().collect()
}

/// A geometry as one line: a LineString, or a single-part MultiLineString.
pub(crate) fn line(g: &Geometry<f64>) -> Option<&LineString<f64>> {
    match g {
        Geometry::LineString(l) => Some(l),
        Geometry::MultiLineString(m) if m.0.len() == 1 => m.0.first(),
        _ => None,
    }
}

pub(crate) fn polygon(g: &Geometry<f64>) -> Option<&Polygon<f64>> {
    match g {
        Geometry::Polygon(p) => Some(p),
        Geometry::MultiPolygon(m) if m.0.len() == 1 => m.0.first(),
        _ => None,
    }
}

pub(crate) fn parts(g: &Geometry<f64>) -> Vec<Geometry<f64>> {
    match g {
        Geometry::MultiPoint(m) => m.0.iter().map(|p| Geometry::Point(*p)).collect(),
        Geometry::MultiLineString(m) => m.0.iter().cloned().map(Geometry::LineString).collect(),
        Geometry::MultiPolygon(m) => m.0.iter().cloned().map(Geometry::Polygon).collect(),
        Geometry::GeometryCollection(c) => c.0.iter().flat_map(parts).collect(),
        other => vec![other.clone()],
    }
}

/// Parts of one kind as a multi-geometry, or a collection when they are mixed.
pub(crate) fn collect(parts: Vec<Geometry<f64>>) -> Geometry<f64> {
    if !parts.is_empty() && parts.iter().all(|g| matches!(g, Geometry::Point(_))) {
        return Geometry::MultiPoint(MultiPoint(
            parts
                .into_iter()
                .filter_map(|g| Point::try_from(g).ok())
                .collect(),
        ));
    }
    if !parts.is_empty() && parts.iter().all(|g| matches!(g, Geometry::LineString(_))) {
        return Geometry::MultiLineString(MultiLineString(
            parts
                .into_iter()
                .filter_map(|g| LineString::try_from(g).ok())
                .collect(),
        ));
    }
    if !parts.is_empty() && parts.iter().all(|g| matches!(g, Geometry::Polygon(_))) {
        return Geometry::MultiPolygon(MultiPolygon(
            parts
                .into_iter()
                .filter_map(|g| Polygon::try_from(g).ok())
                .collect(),
        ));
    }
    Geometry::GeometryCollection(GeometryCollection(parts))
}

pub(crate) fn postgis_type(g: &Geometry<f64>) -> &'static str {
    match g {
        Geometry::Point(_) => "POINT",
        Geometry::Line(_) | Geometry::LineString(_) => "LINESTRING",
        Geometry::Polygon(_) | Geometry::Rect(_) | Geometry::Triangle(_) => "POLYGON",
        Geometry::MultiPoint(_) => "MULTIPOINT",
        Geometry::MultiLineString(_) => "MULTILINESTRING",
        Geometry::MultiPolygon(_) => "MULTIPOLYGON",
        Geometry::GeometryCollection(_) => "GEOMETRYCOLLECTION",
    }
}

/// Whether every line of `g` ends where it starts, also in height: `z` gives the Z of each of its
/// coordinates in turn (NaN for none). Points and polygons are closed, an empty geometry is not.
fn is_closed(g: &Geometry<f64>, z: &mut impl Iterator<Item = f64>) -> bool {
    let mut line = |l: &LineString<f64>| {
        let heights: Vec<f64> = z.by_ref().take(l.0.len()).collect();
        let same = |a: f64, b: f64| a == b || a.is_nan() && b.is_nan();
        !l.0.is_empty()
            && l.is_closed()
            && matches!((heights.first(), heights.last()), (Some(a), Some(b)) if same(*a, *b))
    };
    match g {
        Geometry::LineString(l) => line(l),
        Geometry::MultiLineString(m) => !m.0.is_empty() && m.0.iter().all(line),
        Geometry::GeometryCollection(c) => !c.0.is_empty() && c.0.iter().all(|g| is_closed(g, z)),
        other => {
            z.by_ref().take(other.coords_count()).for_each(drop);
            !other.is_empty()
        }
    }
}

/// Merges lines that share end points into longer lines (PostGIS ST_LineMerge, without
/// direction changes across degree-3 nodes: a line continues only where exactly two lines
/// meet).
fn line_merge(lines: Vec<LineString<f64>>) -> Vec<LineString<f64>> {
    use std::collections::HashMap;
    let key = |c: Coord<f64>| (c.x.to_bits(), c.y.to_bits());
    let mut degree: HashMap<(u64, u64), usize> = HashMap::new();
    for l in &lines {
        if let (Some(a), Some(b)) = (l.0.first(), l.0.last()) {
            *degree.entry(key(*a)).or_default() += 1;
            *degree.entry(key(*b)).or_default() += 1;
        }
    }
    let mut used = vec![false; lines.len()];
    let mut merged = Vec::new();
    for start in 0..lines.len() {
        if used[start] || lines[start].0.len() < 2 {
            continue;
        }
        used[start] = true;
        let mut coords = lines[start].0.clone();
        // Extend forward, then backward, through nodes where exactly two lines meet.
        for _ in 0..2 {
            while let Some(&end) = coords.last() {
                if degree.get(&key(end)) != Some(&2) {
                    break;
                }
                let next = (0..lines.len()).find(|&i| {
                    !used[i]
                        && lines[i].0.len() >= 2
                        && (lines[i].0[0] == end || lines[i].0.last() == Some(&end))
                });
                let Some(i) = next else { break };
                used[i] = true;
                let mut part = lines[i].0.clone();
                if part[0] != end {
                    part.reverse();
                }
                coords.extend(part.into_iter().skip(1));
                if coords.first() == coords.last() {
                    break;
                }
            }
            coords.reverse();
        }
        merged.push(LineString::new(coords));
    }
    merged
}

fn max_distance(a: &Geometry<f64>, b: &Geometry<f64>) -> f64 {
    let (pa, pb) = (points(a), points(b));
    let mut best: f64 = 0.0;
    for p in &pa {
        for q in &pb {
            tick();
            best = best.max((p.x - q.x).hypot(p.y - q.y));
        }
    }
    best
}

fn closest_on(g: &Geometry<f64>, p: Point<f64>) -> Option<Point<f64>> {
    match g.closest_point(&p) {
        Closest::Intersection(q) | Closest::SinglePoint(q) => Some(q),
        Closest::Indeterminate => None,
    }
}

/// The part of `g` in the box: points on its edge are in it, and a line along its edge is not.
fn clipped(g: &Geometry<f64>, to: Rect<f64>) -> Geometry<f64> {
    if g.bounding_rect()
        .is_some_and(|r| to.contains(&r) || r == to)
    {
        return g.clone();
    }
    let area = MultiPolygon(vec![to.to_polygon()]);
    let shared = |m| {
        let how = crate::overlay::Overlay::Intersection;
        crate::overlay::overlay(how, m, &area)
    };
    let lines = |m: &MultiLineString<f64>| crate::overlay::clip_lines(&area, m, false);
    match g {
        Geometry::Point(p) if to.intersects(p) => g.clone(),
        Geometry::Point(_) => Geometry::MultiPoint(MultiPoint(Vec::new())),
        Geometry::MultiPoint(m) => {
            let inside = m.iter().filter(|p| to.intersects(*p));
            Geometry::MultiPoint(inside.copied().collect())
        }
        Geometry::Polygon(p) => Geometry::MultiPolygon(shared(&MultiPolygon(vec![p.clone()]))),
        Geometry::MultiPolygon(m) => Geometry::MultiPolygon(shared(m)),
        Geometry::LineString(l) => {
            Geometry::MultiLineString(lines(&MultiLineString(vec![l.clone()])))
        }
        Geometry::MultiLineString(m) => Geometry::MultiLineString(lines(m)),
        Geometry::GeometryCollection(c) => {
            let members = c.iter().map(|g| clipped(g, to));
            let filled = members.filter(|g| !geo::HasDimensions::is_empty(g));
            Geometry::GeometryCollection(filled.collect())
        }
        other => other.clone(),
    }
}

/// `g` with the points of each line and ring the other way round.
pub(crate) fn reversed(g: &Geometry<f64>) -> Geometry<f64> {
    let line = |l: &LineString<f64>| LineString(l.0.iter().rev().copied().collect());
    let polygon = |p: &Polygon<f64>| {
        Polygon::new(line(p.exterior()), p.interiors().iter().map(line).collect())
    };
    match g {
        Geometry::LineString(l) => Geometry::LineString(line(l)),
        Geometry::MultiLineString(m) => Geometry::MultiLineString(m.iter().map(line).collect()),
        Geometry::Polygon(p) => Geometry::Polygon(polygon(p)),
        Geometry::MultiPolygon(m) => Geometry::MultiPolygon(m.iter().map(polygon).collect()),
        Geometry::GeometryCollection(c) => {
            Geometry::GeometryCollection(c.iter().map(reversed).collect())
        }
        other => other.clone(),
    }
}

/// The two closest points of `a` and `b`: a vertex of one against the other geometry, or a place
/// where their lines cross.
pub(crate) fn shortest_line(a: &Geometry<f64>, b: &Geometry<f64>) -> Option<Line<f64>> {
    let mut best: Option<(f64, Line<f64>)> = None;
    let mut consider = |p: Point<f64>, q: Point<f64>, swap: bool| {
        let d = (p.x() - q.x()).hypot(p.y() - q.y());
        if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
            let l = if swap {
                Line::new(q.0, p.0)
            } else {
                Line::new(p.0, q.0)
            };
            best = Some((d, l));
        }
    };
    for c in points(a) {
        tick_now();
        if let Some(q) = closest_on(b, Point(c)) {
            consider(Point(c), q, false);
        }
    }
    for c in points(b) {
        tick_now();
        if let Some(q) = closest_on(a, Point(c)) {
            consider(Point(c), q, true);
        }
    }
    let (distance, line) = best?;
    if distance > 0.0
        && let Some(c) = crate::segments::common_point(&edges(a), edges(b))
    {
        return Some(Line::new(c, c));
    }
    Some(line)
}

/// PostGIS `ST_SimplifyVW`: a polygon keeps an outer ring of four points, and loses the holes
/// that have fewer left.
fn simplify_vw(g: &Geometry<f64>, tol: f64) -> Geometry<f64> {
    use crate::postgis_zm::simplify_vw as thinned;
    let line = |l: &LineString<f64>| LineString(thinned(&l.0, tol, 2));
    let polygon = |p: &Polygon<f64>| {
        let holes = p.interiors().iter().map(line).filter(|h| h.0.len() >= 4);
        Polygon::new(
            LineString(thinned(&p.exterior().0, tol, 4)),
            holes.collect(),
        )
    };
    match g {
        Geometry::LineString(l) => Geometry::LineString(line(l)),
        Geometry::MultiLineString(m) => Geometry::MultiLineString(m.iter().map(line).collect()),
        Geometry::Polygon(p) => Geometry::Polygon(polygon(p)),
        Geometry::MultiPolygon(m) => Geometry::MultiPolygon(m.iter().map(polygon).collect()),
        Geometry::GeometryCollection(c) => {
            Geometry::GeometryCollection(c.iter().map(|g| simplify_vw(g, tol)).collect())
        }
        other => other.clone(),
    }
}

/// PostGIS `ST_ChaikinSmoothing`, `n` times over.
fn smoothed(g: &Geometry<f64>, n: usize) -> Geometry<f64> {
    let once = |points: &[Coord<f64>], ring: bool| {
        let last = points.len().saturating_sub(2);
        let mut out = Vec::with_capacity(points.len() * 2);
        if !ring {
            out.extend(points.first());
        }
        for (i, w) in points.windows(2).enumerate() {
            let part = |t: f64| w[0] + (w[1] - w[0]) * t;
            // A line keeps its ends, and no point is cut from beside them.
            if ring || i > 0 {
                out.push(part(0.25));
            }
            if ring || i < last {
                out.push(part(0.75));
            }
        }
        if ring {
            out.extend(out.first().copied());
        } else {
            out.extend(points.last());
        }
        out
    };
    let line = |l: &LineString<f64>, ring: bool| {
        let mut points = l.0.clone();
        if points.len() > 2 {
            (0..n).for_each(|_| points = once(&points, ring));
        }
        LineString(points)
    };
    let polygon = |p: &Polygon<f64>| {
        let holes = p.interiors().iter().map(|r| line(r, true));
        Polygon::new(line(p.exterior(), true), holes.collect())
    };
    match g {
        Geometry::LineString(l) => Geometry::LineString(line(l, false)),
        Geometry::MultiLineString(m) => {
            Geometry::MultiLineString(m.iter().map(|l| line(l, false)).collect())
        }
        Geometry::Polygon(p) => Geometry::Polygon(polygon(p)),
        Geometry::MultiPolygon(m) => Geometry::MultiPolygon(m.iter().map(polygon).collect()),
        Geometry::GeometryCollection(c) => {
            Geometry::GeometryCollection(c.iter().map(|g| smoothed(g, n)).collect())
        }
        other => other.clone(),
    }
}

pub(crate) fn densify(g: &Geometry<f64>, max: f64) -> Geometry<f64> {
    match g {
        Geometry::LineString(l) => Geometry::LineString(Euclidean.densify(l, max)),
        Geometry::MultiLineString(l) => Geometry::MultiLineString(Euclidean.densify(l, max)),
        Geometry::Polygon(p) => Geometry::Polygon(Euclidean.densify(p, max)),
        Geometry::MultiPolygon(p) => Geometry::MultiPolygon(Euclidean.densify(p, max)),
        Geometry::GeometryCollection(c) => Geometry::GeometryCollection(GeometryCollection(
            c.0.iter().map(|g| densify(g, max)).collect(),
        )),
        other => other.clone(),
    }
}

/// [`densify`] with heights: a segment is as long as it is seen from above, as PostGIS has it.
fn segmentized(line: &[P3], max: f64) -> Vec<P3> {
    let mut out: Vec<P3> = line.first().copied().into_iter().collect();
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        let parts = ((b[0] - a[0]).hypot(b[1] - a[1]) / max).ceil();
        for i in 1..parts as usize {
            let t = i as f64 / parts;
            out.push([0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t));
        }
        out.push(b);
    }
    out
}

/// The edges of lines and rings.
pub(crate) fn edges(g: &Geometry<f64>) -> Vec<Line<f64>> {
    match g {
        Geometry::LineString(l) => l.lines().collect(),
        Geometry::MultiLineString(l) => l.iter().flat_map(LineString::lines).collect(),
        Geometry::Polygon(p) => p.lines_iter().collect(),
        Geometry::MultiPolygon(p) => p.lines_iter().collect(),
        Geometry::GeometryCollection(c) => c.0.iter().flat_map(edges).collect(),
        _ => Vec::new(),
    }
}

/// The length of `edges` together. Infinite or NaN for coordinates too large to add up.
pub(crate) fn edges_length(edges: &[Line<f64>]) -> f64 {
    edges.iter().map(|e| e.dx().hypot(e.dy())).sum()
}

/// The most points `ST_Segmentize` adds to one geometry.
const SEGMENTIZE_POINTS: f64 = 10_000_000.0;

fn orient(g: &Geometry<f64>, dir: Direction) -> Geometry<f64> {
    match g {
        Geometry::Polygon(p) => Geometry::Polygon(p.orient(dir)),
        Geometry::MultiPolygon(p) => Geometry::MultiPolygon(p.orient(dir)),
        other => other.clone(),
    }
}

fn edit_line(
    args: &[Term],
    f: impl Fn(&mut Vec<Coord<f64>>, &[Term]) -> Option<()>,
) -> Option<Term> {
    let (first, rest) = args.split_first()?;
    let g = geom(first)?;
    let mut coords = line(&g.geometry)?.0.clone();
    f(&mut coords, rest)?;
    out(Geometry::LineString(LineString::new(coords)), &g.crs)
}

fn point_arg(t: &Term) -> Option<Coord<f64>> {
    match geom(t)?.geometry {
        Geometry::Point(p) => Some(p.0),
        _ => None,
    }
}

/// Registers `st:` names for GeoSPARQL functions that PostGIS has under another name.
pub(crate) fn add_aliases(table: &mut FunctionTable) {
    for (st, existing) in [
        ("ST_Boundary", format!("{GEOF}boundary")),
        ("ST_MinimumBoundingCircle", format!("{GEOF}boundingCircle")),
        ("ST_ConcaveHull", format!("{GEOF}concaveHull")),
        ("ST_IsSimple", format!("{GEOF}isSimple")),
        ("ST_IsEmpty", format!("{GEOF}isEmpty")),
        ("ST_NumGeometries", format!("{GEOF}numGeometries")),
        ("ST_GeometryN", format!("{GEOF}geometryN")),
        ("ST_Dimension", format!("{GEOF}dimension")),
        ("ST_CoordDim", format!("{GEOF}coordinateDimension")),
        ("ST_NDims", format!("{GEOF}coordinateDimension")),
        ("ST_ZMin", format!("{GEOF}minZ")),
        ("ST_ZMax", format!("{GEOF}maxZ")),
        ("ST_AsGML", format!("{GEOF}asGML")),
        ("ST_AsKML", format!("{GEOF}asKML")),
        ("ST_NumPoints", format!("{ST}ST_NPoints")),
        ("ST_DistanceSpheroid", format!("{GEOF}distance")),
        ("ST_Length2D", format!("{ST}ST_Length")),
        ("ST_Perimeter2D", format!("{ST}ST_Perimeter")),
        ("ST_ForceRHR", format!("{ST}ST_ForcePolygonCW")),
        ("ST_GMLToSQL", format!("{ST}ST_GeomFromGML")),
    ] {
        let found = table.iter().find(|(n, _)| n.as_str() == existing);
        let Some((_, f)) = found else { continue };
        let f = Arc::clone(f);
        table.push((NamedNode::new_unchecked(format!("{ST}{st}")), f));
    }
}

/// Registers the functions of this module.
pub(crate) fn add_functions(add: &mut dyn FnMut(&str, &str, Func)) {
    add(
        ST,
        "ST_AsGeoJSON",
        func(|args| {
            let (a, decimals) = value_and_decimals(args)?;
            let text = decimals(crate::geosparql11::as_geojson(&*geom(a)?)?);
            crate::geosparql11::geojson_literal(text)
        }),
    );
    // --- Accessors ---------------------------------------------------------------------
    add(
        ST,
        "ST_GeometryType",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            match g.surface.as_deref().map(|s| s.kind) {
                Some(crate::literal::SurfaceKind::PolyhedralSurface) => {
                    return string("ST_PolyhedralSurface");
                }
                Some(crate::literal::SurfaceKind::Tin) => return string("ST_Tin"),
                Some(crate::literal::SurfaceKind::Triangle) => {
                    return string("ST_Triangle");
                }
                _ => {}
            }
            let t = postgis_type(&g.geometry);
            let mut name = String::from("ST_");
            let mut upper = true;
            for c in t.chars() {
                name.push(if upper { c } else { c.to_ascii_lowercase() });
                upper = false;
            }
            // ST_MultiLineString, ST_GeometryCollection, ...
            let name = name
                .replace("Multipoint", "MultiPoint")
                .replace("Multilinestring", "MultiLineString")
                .replace("Multipolygon", "MultiPolygon")
                .replace("Linestring", "LineString")
                .replace("Geometrycollection", "GeometryCollection");
            string(name)
        }),
    );
    add(
        ST,
        "GeometryType",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            let name = match g.surface.as_deref().map(|s| s.kind) {
                Some(crate::literal::SurfaceKind::PolyhedralSurface) => "POLYHEDRALSURFACE",
                Some(crate::literal::SurfaceKind::Tin) => "TIN",
                Some(crate::literal::SurfaceKind::Triangle) => "TRIANGLE",
                _ => postgis_type(&g.geometry),
            };
            // M without Z is part of the name.
            let only_m = g.zm.as_deref().is_some_and(|zm| zm.has_m && !zm.has_z);
            string(format!("{name}{}", if only_m { "M" } else { "" }))
        }),
    );
    add(
        ST,
        "ST_SRID",
        func(|args| {
            let [a] = args else { return None };
            integer(srid(&geom(a)?.crs))
        }),
    );
    add(
        ST,
        "ST_PointN",
        func(|args| {
            let [a, n] = args else { return None };
            let g = geom(a)?;
            let l = line(&g.geometry)?;
            let n = int(n)?;
            let i = if n > 0 { n - 1 } else { l.0.len() as i64 + n };
            crate::vertical::vertex(&g, usize::try_from(i).ok()?)
        }),
    );
    add(
        ST,
        "ST_ExteriorRing",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            out(
                Geometry::LineString(polygon(&g.geometry)?.exterior().clone()),
                &g.crs,
            )
        }),
    );
    add(
        ST,
        "ST_NumInteriorRings",
        func(|args| {
            let [a] = args else { return None };
            integer(polygon(&geom(a)?.geometry)?.interiors().len() as i64)
        }),
    );
    add(
        ST,
        "ST_InteriorRingN",
        func(|args| {
            let [a, n] = args else { return None };
            let g = geom(a)?;
            let i = usize::try_from(int(n)?).ok()?.checked_sub(1)?;
            out(
                Geometry::LineString(polygon(&g.geometry)?.interiors().get(i)?.clone()),
                &g.crs,
            )
        }),
    );
    add(
        ST,
        "ST_IsClosed",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            if let Some(s) = &g.surface {
                return boolean(crate::postgis_3d::surface_closed(s));
            }
            let z = crate::vertical::heights(&g).into_iter().map(|(z, _)| z);
            boolean(is_closed(&g.geometry, &mut z.into_iter()))
        }),
    );
    add(
        ST,
        "ST_IsRing",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            let l = line(&g.geometry)?;
            boolean(l.is_closed() && crate::geosparql11::is_simple(&g.geometry))
        }),
    );
    add(
        ST,
        "ST_IsValid",
        func(|args| {
            let [a] = args else { return None };
            match geom(a) {
                Some(g) => boolean(crate::valid::is_valid(&g.geometry)),
                None => crate::literal::has_a_place_that_is_no_number(a)
                    .then(|| Literal::from(false).into()),
            }
        }),
    );
    add(
        ST,
        "ST_IsValidReason",
        func(|args| {
            let [a] = args else { return None };
            let Some(g) = geom(a) else {
                crate::literal::has_a_place_that_is_no_number(a).then_some(())?;
                return string("Invalid Coordinate");
            };
            let fault = crate::sets::validity(&g.geometry);
            string(fault.map_or_else(|| "Valid Geometry".to_owned(), |(why, _)| why))
        }),
    );
    add(
        ST,
        "ST_IsValidDetail",
        func(|args| {
            // The reason of PostGIS's (valid, reason, location) row; unbound when valid. The
            // whole row is in the `st` SERVICE. PostGIS's flags argument changes nothing here.
            let a = args.first()?;
            (args.len() <= 2).then_some(())?;
            string(crate::sets::is_valid_detail(a)?.1?)
        }),
    );
    add(
        ST,
        "ST_IsCollection",
        func(|args| {
            let [a] = args else { return None };
            boolean(matches!(
                geom(a)?.geometry,
                Geometry::MultiPoint(_)
                    | Geometry::MultiLineString(_)
                    | Geometry::MultiPolygon(_)
                    | Geometry::GeometryCollection(_)
            ))
        }),
    );
    add(
        ST,
        "ST_OrderingEquals",
        func(|args| {
            let [a, b] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            boolean(a.geometry == b.geometry)
        }),
    );

    // --- Constructors ------------------------------------------------------------------
    for (name, datatype) in [
        ("ST_GeomFromGeoJSON", crate::literal::GEOJSON_LITERAL),
        ("ST_GeomFromGML", crate::literal::GML_LITERAL),
        ("ST_GeomFromKML", crate::literal::KML_LITERAL),
    ] {
        add(
            ST,
            name,
            func(move |args| {
                let [Term::Literal(l)] = args else {
                    return None;
                };
                let t: Term = Literal::new_typed_literal(l.value(), datatype).into();
                Some(crate::literal::geom_literal(&*geom(&t)?))
            }),
        );
    }
    add(
        ST,
        "ST_MakeLine",
        func(|args| {
            let [a, b] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            let vertical = crate::vertical::joined([&*a, &*b].into_iter(), &a.crs);
            if vertical.is_some() {
                return vertical;
            }
            let mut coords = points(&a.geometry);
            for c in points(&b.geometry) {
                if coords.last() != Some(&c) {
                    coords.push(c);
                }
            }
            if coords.len() == 1 {
                // Two equal points make a line without length, one point makes none.
                (!a.geometry.is_empty() && !b.geometry.is_empty()).then_some(())?;
                coords.push(coords[0]);
            }
            out(Geometry::LineString(LineString::new(coords)), &a.crs)
        }),
    );
    add(
        ST,
        "ST_LineFromMultiPoint",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            let Geometry::MultiPoint(m) = &g.geometry else {
                return None;
            };
            out(
                Geometry::LineString(LineString::new(m.0.iter().map(|p| p.0).collect())),
                &g.crs,
            )
        }),
    );
    add(
        ST,
        "ST_MakePolygon",
        func(|args| {
            let (shell, holes) = args.split_first()?;
            let g = geom(shell)?;
            let exterior = line(&g.geometry)?.clone();
            exterior.is_closed().then_some(())?;
            let interiors = holes
                .iter()
                .map(|h| {
                    let h = geom(h)?;
                    let l = line(&h.geometry)?.clone();
                    l.is_closed().then_some(l)
                })
                .collect::<Option<Vec<_>>>()?;
            out(Geometry::Polygon(Polygon::new(exterior, interiors)), &g.crs)
        }),
    );
    add(
        ST,
        "ST_MakeEnvelope",
        func(|args| {
            let (xmin, ymin, xmax, ymax, crs) = match args {
                [a, b, c, d] => (num(a)?, num(b)?, num(c)?, num(d)?, Crs::Crs84),
                [a, b, c, d, s] => (num(a)?, num(b)?, num(c)?, num(d)?, crs_of_srid(int(s)?)?),
                _ => return None,
            };
            let r = Rect::new(Coord { x: xmin, y: ymin }, Coord { x: xmax, y: ymax });
            out(envelope(r.min(), r.max()), &crs)
        }),
    );
    add(
        ST,
        "ST_Collect",
        func(|args| {
            let geoms = args.iter().map(geom).collect::<Option<Vec<_>>>()?;
            let first = geoms.first()?;
            geoms.iter().all(|g| one_space(first, g)).then_some(())?;
            let parts: Vec<Geometry<f64>> = geoms.iter().map(|g| g.geometry.clone()).collect();
            out(collect(parts), &first.crs)
        }),
    );
    add(
        ST,
        "ST_Multi",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            out(collect(parts(&g.geometry)), &g.crs)
        }),
    );
    add(
        ST,
        "ST_CollectionExtract",
        func(|args| {
            let (a, kind) = match args {
                [a] => (a, None),
                [a, kind] => (a, Some(int(kind)?)),
                _ => return None,
            };
            let g = geom(a)?;
            let kind = match (kind, &g.geometry) {
                (Some(kind), _) => kind,
                (None, Geometry::GeometryCollection(_)) => {
                    // The members with the most dimensions.
                    let of = |p: &Geometry<f64>| match p {
                        Geometry::Point(_) => 1,
                        Geometry::LineString(_) | Geometry::Line(_) => 2,
                        _ => 3,
                    };
                    let members = parts(&g.geometry);
                    let filled = members.iter().filter(|p| !geo::HasDimensions::is_empty(*p));
                    match filled.map(of).max() {
                        Some(kind) => kind,
                        None => return out(g.geometry.clone(), &g.crs),
                    }
                }
                (None, one) => return out(one.clone(), &g.crs),
            };
            let picked: Vec<Geometry<f64>> = parts(&g.geometry)
                .into_iter()
                .filter(|p| match kind {
                    1 => matches!(p, Geometry::Point(_)),
                    2 => matches!(p, Geometry::LineString(_) | Geometry::Line(_)),
                    3 => matches!(p, Geometry::Polygon(_) | Geometry::Rect(_)),
                    _ => false,
                })
                .collect();
            let empty = match kind {
                1 => Geometry::MultiPoint(MultiPoint(Vec::new())),
                2 => Geometry::MultiLineString(MultiLineString(Vec::new())),
                3 => Geometry::MultiPolygon(MultiPolygon(Vec::new())),
                _ => return None,
            };
            out(
                if picked.is_empty() {
                    empty
                } else {
                    collect(picked)
                },
                &g.crs,
            )
        }),
    );
    add(
        ST,
        "ST_Points",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            out(
                Geometry::MultiPoint(MultiPoint(
                    points(&g.geometry).into_iter().map(Point).collect(),
                )),
                &g.crs,
            )
        }),
    );
    add(
        ST,
        "ST_BoundingDiagonal",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            let r = g.geometry.bounding_rect()?;
            out(
                Geometry::LineString(LineString::new(vec![r.min(), r.max()])),
                &g.crs,
            )
        }),
    );
    add(
        ST,
        "ST_PointOnSurface",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            out(Geometry::Point(g.geometry.interior_point()?), &g.crs)
        }),
    );
    add(
        ST,
        "ST_LineMerge",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            // The rings of polygons are lines too.
            let mut lines = crate::postgis_processing::lines_of(&g.geometry);
            for p in crate::postgis_processing::polygons_of(&g.geometry) {
                let (shell, holes) = p.into_inner();
                lines.push(shell);
                lines.extend(holes);
            }
            let mut merged = line_merge(lines);
            let result = if merged.len() == 1 {
                Geometry::LineString(merged.pop()?)
            } else {
                Geometry::MultiLineString(MultiLineString(merged))
            };
            out(result, &g.crs)
        }),
    );
    add(
        ST,
        "ST_ShortestLine",
        func(|args| {
            let [a, b] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            let l = shortest_line(&a.geometry, &b.geometry)?;
            out(
                Geometry::LineString(LineString::new(vec![l.start, l.end])),
                &a.crs,
            )
        }),
    );
    add(
        ST,
        "ST_ClipByBox2D",
        func(|args| {
            let [a, b] = args else { return None };
            let (g, b) = (geom(a)?, geom(b)?);
            one_space(&g, &b).then_some(())?;
            if geo::HasDimensions::is_empty(&g.geometry) {
                return out(g.geometry.clone(), &g.crs);
            }
            out(clipped(&g.geometry, b.geometry.bounding_rect()?), &g.crs)
        }),
    );

    // --- Editors -----------------------------------------------------------------------
    add(
        ST,
        "ST_AddPoint",
        func(|args| {
            edit_line(args, |coords, rest| {
                let c = point_arg(rest.first()?)?;
                match rest.get(1) {
                    None => coords.push(c),
                    Some(pos) => {
                        let pos = int(pos)?;
                        let i = if pos < 0 {
                            coords.len() as i64 + 1 + pos
                        } else {
                            pos
                        };
                        let i = usize::try_from(i).ok().filter(|&i| i <= coords.len())?;
                        coords.insert(i, c);
                    }
                }
                Some(())
            })
        }),
    );
    add(
        ST,
        "ST_RemovePoint",
        func(|args| {
            edit_line(args, |coords, rest| {
                let i = usize::try_from(int(rest.first()?)?).ok()?;
                (i < coords.len() && coords.len() > 2).then_some(())?;
                coords.remove(i);
                Some(())
            })
        }),
    );
    add(
        ST,
        "ST_SetPoint",
        func(|args| {
            edit_line(args, |coords, rest| {
                let [pos, p] = rest else { return None };
                let pos = int(pos)?;
                let i = if pos < 0 {
                    coords.len() as i64 + pos
                } else {
                    pos
                };
                let i = usize::try_from(i).ok().filter(|&i| i < coords.len())?;
                coords[i] = point_arg(p)?;
                Some(())
            })
        }),
    );
    add(
        ST,
        "ST_SetSRID",
        func(|args| {
            let [a, s] = args else { return None };
            let g = geom(a)?;
            out(g.geometry.clone(), &crs_of_srid(int(s)?)?)
        }),
    );
    add(
        ST,
        "ST_Transform",
        func(|args| {
            let [a, s] = args else { return None };
            let g = geom(a)?;
            let to = crs_of_srid(int(s)?)?;
            Some(crate::literal::geom_literal(
                &crate::crs::transform_for_query(&g, &to, None)?,
            ))
        }),
    );
    add(
        ST,
        "ST_FlipCoordinates",
        func(|args| {
            let [a] = args else { return None };
            Some(moved(&*geom(a)?, |[x, y, z]| [y, x, z]))
        }),
    );
    add(
        ST,
        "ST_Force2D",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            out(g.geometry.clone(), &g.crs)
        }),
    );
    add(
        ST,
        "ST_ForcePolygonCCW",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            out(orient(&g.geometry, Direction::Default), &g.crs)
        }),
    );
    add(
        ST,
        "ST_ForcePolygonCW",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            out(orient(&g.geometry, Direction::Reversed), &g.crs)
        }),
    );
    add(
        ST,
        "ST_Segmentize",
        func(|args| {
            let [a, d] = args else { return None };
            let g = geom(a)?;
            let d = num(d)?;
            // Not for a length that is not a number either.
            let added = edges_length(&edges(&g.geometry)) / d;
            (d > 0.0 && added <= SEGMENTIZE_POINTS).then_some(())?;
            // A point takes 16 bytes or more, here and in the text.
            custom_function_value_fits(added as usize * 16).then_some(())?;
            let vertical = crate::vertical::rewritten(&g, |line, part| match part {
                Part::Points => line.to_vec(),
                _ => segmentized(line, d),
            });
            if vertical.is_some() {
                return vertical;
            }
            out(densify(&g.geometry, d), &g.crs)
        }),
    );
    add(
        ST,
        "ST_SimplifyVW",
        func(|args| {
            let [a, tol] = args else { return None };
            let g = geom(a)?;
            out(simplify_vw(&g.geometry, num(tol)?), &g.crs)
        }),
    );
    add(
        ST,
        "ST_ChaikinSmoothing",
        func(|args| {
            let (a, n) = match args {
                [a] => (a, 1),
                [a, n] => (a, int(n)?),
                _ => return None,
            };
            let g = geom(a)?;
            (1..=5).contains(&n).then_some(())?;
            out(smoothed(&g.geometry, n as usize), &g.crs)
        }),
    );

    // --- Affine transforms (about the origin, as in PostGIS) ---------------------------
    add(
        ST,
        "ST_Rotate",
        func(|args| {
            let (a, angle, origin) = match args {
                [a, r] => (a, num(r)?, Coord { x: 0.0, y: 0.0 }),
                [a, r, o] => (a, num(r)?, point_arg(o)?),
                [a, r, x, y] => (
                    a,
                    num(r)?,
                    Coord {
                        x: num(x)?,
                        y: num(y)?,
                    },
                ),
                _ => return None,
            };
            let g = geom(a)?;
            let (sin, cos) = angle.sin_cos();
            Some(moved(&g, |[x, y, z]| {
                let (x, y) = (x - origin.x, y - origin.y);
                [
                    origin.x + x * cos - y * sin,
                    origin.y + x * sin + y * cos,
                    z,
                ]
            }))
        }),
    );
    add(
        ST,
        "ST_Expand",
        func(|args| {
            let [a, d] = args else { return None };
            let g = geom(a)?;
            let d = num(d)?;
            let r = g.geometry.bounding_rect()?;
            let min = Coord {
                x: r.min().x - d,
                y: r.min().y - d,
            };
            let max = Coord {
                x: r.max().x + d,
                y: r.max().y + d,
            };
            out(envelope(min, max), &g.crs)
        }),
    );

    // --- Measures ----------------------------------------------------------------------
    add(
        ST,
        "ST_Perimeter",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            // From 0, as the sum of nothing is -0.
            fn outlines(g: &Geometry<f64>) -> f64 {
                use geo::line_measures::Length;
                let polygon = |p: &geo::Polygon<f64>| {
                    std::iter::once(p.exterior())
                        .chain(p.interiors())
                        .fold(0.0, |sum, r| sum + Euclidean.length(r))
                };
                match g {
                    Geometry::Polygon(p) => polygon(p),
                    Geometry::MultiPolygon(m) => m.0.iter().fold(0.0, |sum, p| sum + polygon(p)),
                    Geometry::GeometryCollection(c) => {
                        c.0.iter().fold(0.0, |sum, g| sum + outlines(g))
                    }
                    _ => 0.0,
                }
            }
            double(outlines(&g.geometry))
        }),
    );
    add(
        ST,
        "ST_Azimuth",
        func(|args| {
            let [a, b] = args else { return None };
            let (pa, pb) = (point_arg(a)?, point_arg(b)?);
            (pa != pb).then_some(())?;
            // Radians clockwise from north (the positive y axis).
            let az = (pb.x - pa.x).atan2(pb.y - pa.y);
            double(if az < 0.0 { az + 2.0 * PI } else { az })
        }),
    );
    add(
        ST,
        "ST_Project",
        func(|args| {
            let [a, d, az] = args else { return None };
            let g = geom(a)?;
            let Geometry::Point(p) = g.geometry else {
                return None;
            };
            let (d, az) = (num(d)?, num(az)?);
            let q = if g.crs.is_geographic() {
                // Metres along the geodesic, as PostGIS does for geography.
                Geodesic.destination(p, az.to_degrees(), d)
            } else {
                Point::new(p.x() + d * az.sin(), p.y() + d * az.cos())
            };
            out(Geometry::Point(q), &g.crs)
        }),
    );
    add(
        ST,
        "ST_HausdorffDistance",
        func(|args| {
            let (a, b, densify) = match args {
                [a, b] => (geom(a)?, geom(b)?, None),
                [a, b, f] => (geom(a)?, geom(b)?, Some(num(f)?)),
                _ => return None,
            };
            one_space(&a, &b).then_some(())?;
            (!nothing_near(&a, &b)).then_some(())?;
            double(crate::hausdorff::distance(
                &a.geometry,
                &b.geometry,
                densify,
            )?)
        }),
    );
    add(
        ST,
        "ST_FrechetDistance",
        func(|args| {
            let [a, b] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            // The discrete distance, over the points of any geometry in their order.
            let (a, b) = (points(&a.geometry), points(&b.geometry));
            (!a.is_empty() && !b.is_empty()).then_some(())?;
            double(crate::segments::frechet(&LineString(a), &LineString(b)))
        }),
    );
    add(
        ST,
        "ST_MaxDistance",
        func(|args| {
            let [a, b] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            (!nothing_near(&a, &b)).then_some(())?;
            double(max_distance(&a.geometry, &b.geometry))
        }),
    );
    add(
        ST,
        "ST_DFullyWithin",
        func(|args| {
            let [a, b, d] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            let d = num(d)?;
            boolean(!nothing_near(&a, &b) && max_distance(&a.geometry, &b.geometry) <= d)
        }),
    );
    add(
        ST,
        "ST_Relate",
        func(|args| {
            let (a, b) = match args {
                [a, b] => (geom(a)?, geom(b)?),
                [a, b, Term::Literal(p)] => {
                    let (a, b) = (geom(a)?, geom(b)?);
                    one_space(&a, &b).then_some(())?;
                    return boolean(crate::fast::matrix_of(&a, &b).matches(p.value()).ok()?);
                }
                _ => return None,
            };
            one_space(&a, &b).then_some(())?;
            string(crate::fast::text(&crate::fast::matrix_of(&a, &b)))
        }),
    );
}
