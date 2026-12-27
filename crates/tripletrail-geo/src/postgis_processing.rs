//! PostGIS processing, validation, overlay, linear referencing and format functions under
//! their `st:ST_*` names. As in [`crate::postgis`], semantics follow PostGIS for `geometry`:
//! planar, in the units of the CRS.

use crate::functions::{Func, ST, boolean, double, func, geom, integer, num, one_space};
use crate::heights::moved;
use crate::literal::{Crs, Geom, Zm, geom_literal};
use crate::postgis::{collect, crs_of_srid, envelope, int, line, out, parts, srid, string};
use crate::simplify::Simplify;
use crate::ticking::{grows, plain, tick, tick_over, ticking_coord};
use crate::valid::is_valid;
use crate::vertical::Part;
use geo::line_intersection::{LineIntersection, line_intersection};
use geo::line_measures::{Distance, Euclidean, InterpolateLine, Length};
use geo::{
    BoundingRect, Contains, Coord, CoordsIter, Geometry, GeometryCollection, HasDimensions, Line,
    LineString, MakeValid, MapCoords, MinimumRotatedRect, MultiLineString, MultiPoint,
    MultiPolygon, Point, Polygon, Rect, Winding,
};
use oxigraph::model::{Literal, Term};
use std::f64::consts::PI;
use std::sync::Arc;

pub(crate) const HEX_BINARY: &str = "http://www.w3.org/2001/XMLSchema#hexBinary";

pub(crate) fn text(t: &Term) -> Option<&str> {
    match t {
        Term::Literal(l) => Some(l.value()),
        _ => None,
    }
}

/// A geometry with Z and M, as a literal.
pub(crate) fn out_zm(g: Geometry<f64>, crs: Crs, zm: Option<Zm>) -> Option<Term> {
    Some(geom_literal(&Geom {
        geometry: g,
        crs,
        zm: zm.map(Arc::new),
        surface: None,
        prepared: Default::default(),
    }))
}

// --- Generic coordinate and line rewriting -------------------------------------------------

/// Rewrites the points of a line or (with `true`) a ring.
pub(crate) type LineRewrite<'a> = dyn Fn(&[Coord<f64>], bool) -> Vec<Coord<f64>> + 'a;

/// Rewrites every line and ring with `f`. A line `f` empties is dropped, as is a ring left
/// with fewer than four points (a polygon whose shell collapses goes with it).
pub(crate) fn map_lines(g: &Geometry<f64>, f: &LineRewrite) -> Geometry<f64> {
    let ring = |r: &LineString<f64>| -> Option<LineString<f64>> {
        let c = f(&r.0, true);
        (c.len() >= 4).then(|| LineString::new(c))
    };
    let poly = |p: &Polygon<f64>| -> Option<Polygon<f64>> {
        Some(Polygon::new(
            ring(p.exterior())?,
            p.interiors().iter().filter_map(ring).collect(),
        ))
    };
    let line = |l: &LineString<f64>| -> Option<LineString<f64>> {
        let c = f(&l.0, false);
        (c.len() >= 2).then(|| LineString::new(c))
    };
    match g {
        Geometry::Point(_) => g.clone(),
        Geometry::MultiPoint(m) => {
            let c = f(&m.0.iter().map(|p| p.0).collect::<Vec<_>>(), false);
            Geometry::MultiPoint(MultiPoint(c.into_iter().map(Point).collect()))
        }
        Geometry::Line(l) => line(&LineString::new(vec![l.start, l.end]))
            .map_or_else(empty_collection, Geometry::LineString),
        Geometry::LineString(l) => line(l).map_or_else(empty_collection, Geometry::LineString),
        Geometry::MultiLineString(m) => {
            Geometry::MultiLineString(MultiLineString(m.0.iter().filter_map(line).collect()))
        }
        Geometry::Polygon(p) => poly(p).map_or_else(empty_collection, Geometry::Polygon),
        Geometry::Rect(r) => poly(&r.to_polygon()).map_or_else(empty_collection, Geometry::Polygon),
        Geometry::Triangle(t) => {
            poly(&t.to_polygon()).map_or_else(empty_collection, Geometry::Polygon)
        }
        Geometry::MultiPolygon(m) => {
            Geometry::MultiPolygon(MultiPolygon(m.0.iter().filter_map(poly).collect()))
        }
        Geometry::GeometryCollection(c) => Geometry::GeometryCollection(GeometryCollection(
            c.0.iter()
                .map(|g| map_lines(g, f))
                .filter(|g| !g.is_empty())
                .collect(),
        )),
    }
}

pub(crate) fn empty_collection() -> Geometry<f64> {
    Geometry::GeometryCollection(GeometryCollection(Vec::new()))
}

/// Drops consecutive points closer than `tol` (equal points when `tol` is 0). A ring keeps its
/// closing point; a multipoint drops points closer than `tol` to one it kept.
pub(crate) fn remove_repeated(c: &[Coord<f64>], tol: f64, ring: bool) -> Vec<Coord<f64>> {
    let close = |a: Coord<f64>, b: Coord<f64>| {
        if tol == 0.0 {
            a == b
        } else {
            Euclidean.distance(a, b) <= tol
        }
    };
    let mut out: Vec<Coord<f64>> = Vec::with_capacity(c.len());
    for (i, &p) in c.iter().enumerate() {
        let last = ring && i + 1 == c.len();
        match out.last() {
            Some(&q) if close(p, q) && !last => {}
            Some(&q) if last && close(p, q) && out.len() > 1 => {
                // The closing point replaces a near-duplicate before it.
                if let Some(q) = out.last_mut() {
                    *q = p;
                }
            }
            _ => out.push(p),
        }
    }
    out
}

/// PostGIS `ST_RemoveRepeatedPoints` for a line or ring: without the points that are `close` to
/// the one before. The first and the last point stay, and at least `least` points.
fn thinned<T: Copy>(points: &[T], least: usize, close: impl Fn(T, T) -> bool) -> Vec<T> {
    let mut out: Vec<T> = Vec::with_capacity(points.len());
    for (i, &p) in points.iter().enumerate() {
        if let Some(&before) = out.last()
            && points.len() - i + out.len() > least
            && close(before, p)
        {
            if i + 1 < points.len() {
                continue;
            }
            // The last point takes the place of the one before it.
            if out.len() > 1 {
                out.pop();
            }
        }
        out.push(p);
    }
    out
}

/// PostGIS `ST_RemoveRepeatedPoints` for a multipoint: without the points within `tol` of an
/// earlier one that stays.
fn spread<T: Copy>(points: &[T], at: impl Fn(T) -> Coord<f64>, tol: f64) -> Vec<T> {
    // The points that stay, by the square of `tol` wide that they are in: a few in each.
    let mut kept: std::collections::HashMap<[u64; 2], Vec<Coord<f64>>> = Default::default();
    let square = |c: Coord<f64>, dx: f64, dy: f64| {
        let place = |v: f64, d: f64| {
            let v = if tol > 0.0 { (v / tol).floor() + d } else { v };
            (v + 0.0).to_bits()
        };
        [place(c.x, dx), place(c.y, dy)]
    };
    let around: &[f64] = if tol > 0.0 { &[-1.0, 0.0, 1.0] } else { &[0.0] };
    let mut out = Vec::with_capacity(points.len());
    for &p in points {
        let c = at(p);
        let near = around.iter().any(|&dx| {
            around.iter().any(|&dy| {
                let there = kept.get(&square(c, dx, dy)).into_iter().flatten();
                there.into_iter().any(|&k| Euclidean.distance(k, c) <= tol)
            })
        });
        if !near {
            kept.entry(square(c, 0.0, 0.0)).or_default().push(c);
            out.push(p);
        }
    }
    out
}

/// `g` with every coordinate moved by `f`, the points of a collection too, and consecutive
/// repeated points removed. Each moved coordinate keeps the Z and M of the coordinate it came
/// from (the first one, where several land on one position), as PostGIS keeps them when it
/// snaps X and Y.
pub(crate) fn move_keeping_zm(
    g: &Geom,
    f: impl Fn(Coord<f64>) -> Coord<f64>,
) -> (Geometry<f64>, Option<Zm>) {
    let moved = map_lines(&geo::MapCoords::map_coords(&g.geometry, &f), &|c, ring| {
        remove_repeated(c, 0.0, ring)
    });
    let zm = g.zm.as_deref().filter(|z| z.has_z || z.has_m).map(|zm| {
        Zm::from_pairs(
            zm.has_z,
            zm.has_m,
            g.geometry
                .coords_iter()
                .filter_map(|c| Some((f(c), zm.at(c)?))),
        )
    });
    (moved, zm)
}

fn snap_coord(c: Coord<f64>, origin: Coord<f64>, size: Coord<f64>) -> Coord<f64> {
    let snap = |v: f64, o: f64, s: f64| {
        if s > 0.0 {
            let n = ((v - o) / s).round();
            // A size such as 0.000001 has no exact double, but its inverse is a whole number:
            // dividing by that gives the double nearest to the decimal (#1798).
            let inverse = (1.0 / s).round();
            if inverse > 1.0 && 1.0 / inverse == s {
                o + n / inverse
            } else {
                o + n * s
            }
        } else {
            v
        }
    };
    Coord {
        x: snap(c.x, origin.x, size.x),
        y: snap(c.y, origin.y, size.y),
    }
}

/// Segments of every line and ring of a geometry.
pub(crate) fn segments(g: &Geometry<f64>) -> Vec<Line<f64>> {
    let mut out = Vec::new();
    each_line(g, &mut |l| out.extend(l.lines()));
    out
}

/// Every line and ring of a geometry.
pub(crate) fn each_line(g: &Geometry<f64>, out: &mut dyn FnMut(&LineString<f64>)) {
    match g {
        Geometry::Line(l) => out(&(*l).into()),
        Geometry::LineString(l) => out(l),
        Geometry::MultiLineString(m) => m.0.iter().for_each(out),
        Geometry::Polygon(p) => {
            out(p.exterior());
            p.interiors().iter().for_each(out);
        }
        Geometry::MultiPolygon(m) => m.0.iter().for_each(|p| {
            out(p.exterior());
            p.interiors().iter().for_each(&mut *out);
        }),
        Geometry::Rect(r) => out(r.to_polygon().exterior()),
        Geometry::Triangle(t) => out(t.to_polygon().exterior()),
        Geometry::GeometryCollection(c) => c.0.iter().for_each(|g| each_line(g, out)),
        Geometry::Point(_) | Geometry::MultiPoint(_) => {}
    }
}

pub(crate) fn lines_of(g: &Geometry<f64>) -> Vec<LineString<f64>> {
    match g {
        Geometry::Line(l) => vec![LineString::new(vec![l.start, l.end])],
        Geometry::LineString(l) => vec![l.clone()],
        Geometry::MultiLineString(m) => m.0.clone(),
        Geometry::GeometryCollection(c) => c.0.iter().flat_map(lines_of).collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn polygons_of(g: &Geometry<f64>) -> Vec<Polygon<f64>> {
    match g {
        Geometry::Polygon(p) => vec![p.clone()],
        Geometry::MultiPolygon(m) => m.0.clone(),
        Geometry::Rect(r) => vec![r.to_polygon()],
        Geometry::Triangle(t) => vec![t.to_polygon()],
        Geometry::GeometryCollection(c) => c.0.iter().flat_map(polygons_of).collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn points_of(g: &Geometry<f64>) -> Vec<Point<f64>> {
    match g {
        Geometry::Point(p) => vec![*p],
        Geometry::MultiPoint(m) => m.0.clone(),
        Geometry::GeometryCollection(c) => c.0.iter().flat_map(points_of).collect(),
        _ => Vec::new(),
    }
}

/// One polygon as a Polygon, several as a MultiPolygon.
pub(crate) fn polygons(mut p: Vec<Polygon<f64>>) -> Geometry<f64> {
    if p.len() == 1 {
        Geometry::Polygon(p.remove(0))
    } else {
        Geometry::MultiPolygon(MultiPolygon(p))
    }
}

// --- Splitting and noding ------------------------------------------------------------------

/// Cuts a line at the given points (those within `eps` of it), in order along the line.
fn split_line(l: &LineString<f64>, cuts: &[Coord<f64>], eps: f64) -> Vec<LineString<f64>> {
    let mut pieces = Vec::new();
    let mut current: Vec<Coord<f64>> = l.0.first().copied().into_iter().collect();
    for seg in l.lines() {
        let len = Euclidean.length(&seg);
        let mut on: Vec<(f64, Coord<f64>)> = cuts
            .iter()
            .filter(|&&c| {
                tick();
                Euclidean.distance(&seg, &Point(c)) <= eps
            })
            .map(|&c| {
                let t = if len == 0.0 {
                    0.0
                } else {
                    ((c - seg.start).x * seg.dx() + (c - seg.start).y * seg.dy()) / (len * len)
                };
                (t.clamp(0.0, 1.0), c)
            })
            .filter(|(t, _)| *t > 0.0)
            .collect();
        on.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (t, c) in on {
            let c = if t >= 1.0 { seg.end } else { c };
            if current.last() != Some(&c) {
                current.push(c);
            }
            if current.len() >= 2 {
                pieces.push(LineString::new(std::mem::take(&mut current)));
                grows(&pieces);
            }
            current = vec![c];
        }
        if current.last() != Some(&seg.end) {
            current.push(seg.end);
        }
    }
    if current.len() >= 2 {
        pieces.push(LineString::new(current));
    }
    pieces
}

/// The pieces that `blade` cuts `g` into: lines by anything, polygons by lines only. `None` when
/// there is nothing to cut that way.
fn split(g: &Geometry<f64>, blade: &Geometry<f64>, out: &mut Vec<Geometry<f64>>) -> Option<()> {
    let (lines, areas) = (lines_of(g), polygons_of(g));
    (!lines.is_empty() || !areas.is_empty()).then_some(())?;
    if !lines.is_empty() {
        let cuts: Vec<Coord<f64>> = match blade {
            Geometry::Point(_) | Geometry::MultiPoint(_) => blade.coords_iter().collect(),
            other => {
                let blade = segments(other);
                (!blade.is_empty()).then_some(())?;
                let own: Vec<Line<f64>> = lines.iter().flat_map(|l| l.lines()).collect();
                crossings(&own, &blade)
            }
        };
        let size = g.bounding_rect().map_or(1.0, |r| r.width().max(r.height()));
        let eps = 1e-9 * size.max(1.0);
        let pieces = lines.iter().flat_map(|l| split_line(l, &cuts, eps));
        out.extend(pieces.map(Geometry::LineString));
    }
    if !areas.is_empty() {
        let cuts = lines_of(blade);
        (!cuts.is_empty() && polygons_of(blade).is_empty()).then_some(())?;
        for area in areas {
            out.extend(
                split_polygon(area, &cuts)
                    .into_iter()
                    .map(Geometry::Polygon),
            );
        }
    }
    Some(())
}

/// The faces that the rings of a polygon and the lines form inside the polygon.
fn split_polygon(p: Polygon<f64>, cuts: &[LineString<f64>]) -> Vec<Polygon<f64>> {
    use geo::{Contains, InteriorPoint, Intersects};
    let near = |l: &&LineString<f64>| p.bounding_rect().is_some_and(|r| r.intersects(*l));
    let cuts: Vec<LineString<f64>> = cuts.iter().filter(near).cloned().collect();
    if cuts.is_empty() {
        return vec![p];
    }
    let rings = std::iter::once(p.exterior()).chain(p.interiors()).cloned();
    let all = MultiLineString(rings.chain(cuts).collect());
    let faces = crate::postgis_shapes::polygonize(&all.into());
    let faces: Vec<Polygon<f64>> = polygons_of(&faces)
        .into_iter()
        .filter(|f| f.interior_point().is_some_and(|at| p.contains(&at)))
        .collect();
    if faces.is_empty() { vec![p] } else { faces }
}

/// Points where segments of `a` and `b` cross or touch (shared stretches give their ends).
fn crossings(a: &[Line<f64>], b: &[Line<f64>]) -> Vec<Coord<f64>> {
    let mut out = Vec::new();
    for sa in a {
        let ra = sa.bounding_rect();
        grows(&out);
        for sb in b {
            tick();
            let rb = sb.bounding_rect();
            if ra.max().x < rb.min().x
                || rb.max().x < ra.min().x
                || ra.max().y < rb.min().y
                || rb.max().y < ra.min().y
            {
                continue;
            }
            match line_intersection(*sa, *sb) {
                Some(LineIntersection::SinglePoint { intersection, .. }) => out.push(intersection),
                Some(LineIntersection::Collinear { intersection }) => {
                    out.push(intersection.start);
                    out.push(intersection.end);
                }
                None => {}
            }
        }
    }
    out
}

// --- Offset curve --------------------------------------------------------------------------

/// The line at `d` to its left (right when negative), with mitred joins, for a track or a lane
/// next to a line (`ST_OffsetCurve` is in offset.rs). Bends whose mitre
/// would reach more than five times `d` are bevelled. Loops on the inner side of bends sharper
/// than the offset are not removed.
pub(crate) fn offset_curve(l: &LineString<f64>, d: f64) -> Option<LineString<f64>> {
    let mut pts: Vec<Coord<f64>> = remove_repeated(&l.0, 0.0, false);
    if pts.len() < 2 {
        return None;
    }
    let normal = |a: Coord<f64>, b: Coord<f64>| {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len = dx.hypot(dy);
        Coord {
            x: -dy / len * d,
            y: dx / len * d,
        }
    };
    let mut out = Vec::with_capacity(pts.len());
    let n0 = normal(pts[0], pts[1]);
    out.push(pts[0] + n0);
    for i in 1..pts.len() - 1 {
        let (a, b, c) = (pts[i - 1], pts[i], pts[i + 1]);
        let (n1, n2) = (normal(a, b), normal(b, c));
        let l1 = Line::new(a + n1, b + n1);
        let l2 = Line::new(b + n2, c + n2);
        let (d1, d2) = (l1.delta(), l2.delta());
        let denom = d1.x * d2.y - d1.y * d2.x;
        if denom.abs() < 1e-12 {
            out.push(b + n1);
            continue;
        }
        let w = l2.start - l1.start;
        let t = (w.x * d2.y - w.y * d2.x) / denom;
        let m = l1.start + d1 * t;
        if Euclidean.distance(m, b) > 5.0 * d.abs() {
            out.push(b + n1);
            out.push(b + n2);
        } else {
            out.push(m);
        }
    }
    let k = pts.len();
    out.push(pts[k - 1] + normal(pts[k - 2], pts[k - 1]));
    pts = out;
    Some(LineString::new(pts))
}

// --- Subdivide -----------------------------------------------------------------------------

fn clip_to(g: &Geometry<f64>, r: Rect<f64>, first: bool) -> Vec<Geometry<f64>> {
    let rp = r.to_polygon();
    let mut out = Vec::new();
    let polys = polygons_of(g);
    if !polys.is_empty() {
        let m = crate::overlay::overlay(
            crate::overlay::Overlay::Intersection,
            &MultiPolygon(polys),
            &MultiPolygon(vec![rp.clone()]),
        );
        out.extend(m.0.into_iter().map(Geometry::Polygon));
    }
    let lines = lines_of(g);
    if !lines.is_empty() {
        let m = crate::overlay::clip_lines(
            &MultiPolygon(vec![rp.clone()]),
            &MultiLineString(lines),
            false,
        );
        out.extend(m.0.into_iter().map(Geometry::LineString));
    }
    // A point on the line between the halves goes to the second half.
    let (min, max) = (r.min(), r.max());
    let pts: Vec<Point<f64>> = points_of(g)
        .into_iter()
        .filter(|p| {
            let inside = min.x <= p.x() && p.x() <= max.x && min.y <= p.y() && p.y() <= max.y;
            inside
                && !(first && (p.x() == max.x && max.x > min.x || p.y() == max.y && max.y > min.y))
        })
        .collect();
    if !pts.is_empty() {
        out.push(Geometry::MultiPoint(MultiPoint(pts)));
    }
    out
}

/// The place to cut a geometry at along one axis, from `lo` to `hi`: the middle, or for a polygon
/// the corner nearest to it, so that a cut goes along edges where it can. A polygon with most of
/// its corners in holes is cut at a corner of the largest hole.
fn cut_place(g: &Geometry<f64>, along: fn(&Coord<f64>) -> f64, lo: f64, hi: f64) -> f64 {
    use geo::Area;
    let middle = f64::midpoint(lo, hi);
    let Geometry::Polygon(p) = g else {
        return middle;
    };
    let area = |r: &&LineString<f64>| Polygon::new((*r).clone(), Vec::new()).unsigned_area();
    let mut ring = p.exterior();
    if p.coords_count() >= 2 * ring.0.len()
        && let Some(hole) = p
            .interiors()
            .iter()
            .max_by(|a, b| area(a).total_cmp(&area(b)))
    {
        ring = hole;
    }
    let near = |at: f64| (at - middle).abs();
    ring.0
        .iter()
        .map(along)
        .min_by(|a, b| near(*a).total_cmp(&near(*b)))
        .filter(|at| lo < *at && *at < hi)
        .unwrap_or(middle)
}

fn subdivide(mut g: Geometry<f64>, max: usize, depth: usize, out: &mut Vec<Geometry<f64>>) {
    let coords = g.coords_count();
    if crate::cancel::stopped_after(coords) {
        return;
    }
    if coords <= max || depth > 50 {
        crate::cancel::hold(size_of::<Geometry<f64>>() + coords * size_of::<Coord<f64>>());
        out.push(g);
        return;
    }
    // Each member on its own, so that one is not cut because of another.
    if !matches!(g, Geometry::MultiPoint(_)) {
        let mut members = parts(&g);
        if members.len() > 1 {
            for member in members {
                subdivide(member, max, depth, out);
            }
            return;
        }
        let Some(only) = members.pop() else { return };
        g = only;
    }
    let Some(r) = g.bounding_rect() else { return };
    let (lo, hi) = (r.min(), r.max());
    let halves = if r.width() > r.height() {
        let x = cut_place(&g, |c| c.x, lo.x, hi.x);
        [
            Rect::new(lo, Coord { x, y: hi.y }),
            Rect::new(Coord { x, y: lo.y }, hi),
        ]
    } else {
        let y = cut_place(&g, |c| c.y, lo.y, hi.y);
        [
            Rect::new(lo, Coord { x: hi.x, y }),
            Rect::new(Coord { x: lo.x, y }, hi),
        ]
    };
    for (i, h) in halves.into_iter().enumerate() {
        for part in clip_to(&g, h, i == 0) {
            if !part.is_empty() {
                subdivide(part, max, depth + 1, out);
            }
        }
    }
}

/// The parts of `g` cut until each has at most `max` vertices.
pub(crate) fn subdivide_parts(g: &Geometry<f64>, max: usize) -> Vec<Geometry<f64>> {
    let mut pieces = Vec::new();
    subdivide(g.clone(), max, 0, &mut pieces);
    pieces.iter().flat_map(parts).collect()
}

// --- Geohash and encoded polylines ---------------------------------------------------------

const BASE32: &[u8; 32] = b"0123456789bcdefghjkmnpqrstuvwxyz";

fn geohash(c: Coord<f64>, precision: usize) -> Option<String> {
    if !(-180.0..=180.0).contains(&c.x) || !(-90.0..=90.0).contains(&c.y) {
        return None;
    }
    let (mut lon, mut lat) = ((-180.0, 180.0), (-90.0, 90.0));
    let mut out = String::with_capacity(precision);
    let (mut bits, mut ch, mut even) = (0, 0usize, true);
    while out.len() < precision {
        let (range, v) = if even {
            (&mut lon, c.x)
        } else {
            (&mut lat, c.y)
        };
        let mid = (range.0 + range.1) / 2.0;
        ch <<= 1;
        if v >= mid {
            ch |= 1;
            range.0 = mid;
        } else {
            range.1 = mid;
        }
        even = !even;
        bits += 1;
        if bits == 5 {
            out.push(BASE32[ch] as char);
            bits = 0;
            ch = 0;
        }
    }
    Some(out)
}

/// The box of a geohash: (min, max).
fn geohash_box(hash: &str, precision: Option<usize>) -> Option<(Coord<f64>, Coord<f64>)> {
    let (mut lon, mut lat) = ((-180.0f64, 180.0f64), (-90.0f64, 90.0f64));
    let mut even = true;
    let hash = &hash[..precision.unwrap_or(hash.len()).min(hash.len())];
    (!hash.is_empty()).then_some(())?;
    for b in hash.bytes() {
        let v = BASE32.iter().position(|&x| x == b.to_ascii_lowercase())?;
        for i in (0..5).rev() {
            let range = if even { &mut lon } else { &mut lat };
            let mid = (range.0 + range.1) / 2.0;
            if v >> i & 1 == 1 {
                range.0 = mid;
            } else {
                range.1 = mid;
            }
            even = !even;
        }
    }
    Some((Coord { x: lon.0, y: lat.0 }, Coord { x: lon.1, y: lat.1 }))
}

/// `coords` as an encoded polyline; `None` when a coordinate, or the step from the one before
/// it, does not fit 64 bits (#1990).
fn encode_polyline(coords: &[Coord<f64>], precision: i32) -> Option<String> {
    let factor = 10f64.powi(precision);
    let mut out = String::new();
    let (mut plat, mut plon) = (0i64, 0i64);
    let mut put = |v: i64| {
        let mut v = if v < 0 { !(v << 1) } else { v << 1 } as u64;
        while v >= 0x20 {
            out.push((((v & 0x1f) | 0x20) as u8 + 63) as char);
            v >>= 5;
        }
        out.push((v as u8 + 63) as char);
    };
    // A cast alone would take the nearest number that fits, and 0 for NaN. `i64::MIN` is a power
    // of two, so it is exact as a float.
    let scaled = |v: f64| {
        let v = (v * factor).round();
        (v >= i64::MIN as f64 && v < -(i64::MIN as f64)).then_some(v as i64)
    };
    for c in coords {
        let (lat, lon) = (scaled(c.y)?, scaled(c.x)?);
        put(lat.checked_sub(plat)?);
        put(lon.checked_sub(plon)?);
        (plat, plon) = (lat, lon);
    }
    Some(out)
}

/// The coordinates of an encoded polyline; `None` for a text that is not one, or whose steps
/// or coordinates do not fit 64 bits (#1993).
fn decode_polyline(s: &str, precision: i32) -> Option<Vec<Coord<f64>>> {
    let factor = 10f64.powi(precision);
    let bytes = s.as_bytes();
    let mut i = 0;
    fn next(bytes: &[u8], i: &mut usize) -> Option<i64> {
        let (mut v, mut shift) = (0u64, 0);
        loop {
            let b = u64::from(bytes.get(*i)?.checked_sub(63)?);
            *i += 1;
            let bits = b & 0x1f;
            // The last of 13 characters has room for four bits.
            (shift < 60 || bits < 16).then_some(())?;
            v |= bits << shift;
            shift += 5;
            if b < 0x20 {
                break;
            }
            (shift < 64).then_some(())?;
        }
        Some(if v & 1 == 1 {
            !(v >> 1) as i64
        } else {
            (v >> 1) as i64
        })
    }
    let (mut lat, mut lon) = (0i64, 0i64);
    let mut out = Vec::new();
    while i < bytes.len() {
        lat = lat.checked_add(next(bytes, &mut i)?)?;
        lon = lon.checked_add(next(bytes, &mut i)?)?;
        out.push(Coord {
            x: lon as f64 / factor,
            y: lat as f64 / factor,
        });
    }
    Some(out)
}

// --- WKB -----------------------------------------------------------------------------------

struct WkbWriter<'a> {
    out: Vec<u8>,
    zm: Option<&'a Zm>,
    ewkb: bool,
}

impl WkbWriter<'_> {
    fn has_z(&self) -> bool {
        self.zm.is_some_and(|z| z.has_z)
    }
    fn has_m(&self) -> bool {
        self.zm.is_some_and(|z| z.has_m)
    }
    fn header(&mut self, kind: u32, srid: Option<u32>) {
        self.out.push(1);
        let t = if self.ewkb {
            kind | if self.has_z() { 0x8000_0000 } else { 0 }
                | if self.has_m() { 0x4000_0000 } else { 0 }
                | if srid.is_some() { 0x2000_0000 } else { 0 }
        } else {
            kind + if self.has_z() { 1000 } else { 0 } + if self.has_m() { 2000 } else { 0 }
        };
        self.out.extend(t.to_le_bytes());
        if let Some(s) = srid {
            self.out.extend(s.to_le_bytes());
        }
    }
    fn coord(&mut self, c: Coord<f64>) {
        self.out.extend(c.x.to_le_bytes());
        self.out.extend(c.y.to_le_bytes());
        let (z, m) = self
            .zm
            .and_then(|zm| zm.at(c))
            .unwrap_or((f64::NAN, f64::NAN));
        if self.has_z() {
            self.out.extend(z.to_le_bytes());
        }
        if self.has_m() {
            self.out.extend(m.to_le_bytes());
        }
    }
    fn coords(&mut self, l: &LineString<f64>) {
        self.out.extend((l.0.len() as u32).to_le_bytes());
        for &c in &l.0 {
            self.coord(c);
        }
    }
    fn polygon(&mut self, p: &Polygon<f64>) {
        if p.exterior().0.is_empty() {
            self.out.extend(0u32.to_le_bytes());
            return;
        }
        self.out
            .extend((1 + p.interiors().len() as u32).to_le_bytes());
        self.coords(p.exterior());
        for r in p.interiors() {
            self.coords(r);
        }
    }
    fn geometry(&mut self, g: &Geometry<f64>, srid: Option<u32>) {
        match g {
            Geometry::Point(p) => {
                self.header(1, srid);
                self.coord(p.0);
            }
            Geometry::Line(l) => {
                self.header(2, srid);
                self.coords(&LineString::new(vec![l.start, l.end]));
            }
            Geometry::LineString(l) => {
                self.header(2, srid);
                self.coords(l);
            }
            Geometry::Polygon(p) => {
                self.header(3, srid);
                self.polygon(p);
            }
            Geometry::Rect(r) => self.geometry(&Geometry::Polygon(r.to_polygon()), srid),
            Geometry::Triangle(t) => self.geometry(&Geometry::Polygon(t.to_polygon()), srid),
            Geometry::MultiPoint(m) => {
                self.header(4, srid);
                self.out.extend((m.0.len() as u32).to_le_bytes());
                m.0.iter()
                    .for_each(|p| self.geometry(&Geometry::Point(*p), None));
            }
            Geometry::MultiLineString(m) => {
                self.header(5, srid);
                self.out.extend((m.0.len() as u32).to_le_bytes());
                m.0.iter()
                    .for_each(|l| self.geometry(&Geometry::LineString(l.clone()), None));
            }
            Geometry::MultiPolygon(m) => {
                self.header(6, srid);
                self.out.extend((m.0.len() as u32).to_le_bytes());
                m.0.iter()
                    .for_each(|p| self.geometry(&Geometry::Polygon(p.clone()), None));
            }
            Geometry::GeometryCollection(c) => {
                self.header(7, srid);
                self.out.extend((c.0.len() as u32).to_le_bytes());
                c.0.iter().for_each(|g| self.geometry(g, None));
            }
        }
    }
}

fn to_wkb(g: &Geom, ewkb: bool) -> Vec<u8> {
    if let Some(s) = &g.surface {
        let id = srid(&g.crs);
        return s.to_wkb(ewkb, (ewkb && id > 0).then_some(id as u32));
    }
    let mut w = WkbWriter {
        out: Vec::new(),
        zm: g.zm.as_deref(),
        ewkb,
    };
    let s = srid(&g.crs);
    w.geometry(&g.geometry, (ewkb && s > 0).then_some(s as u32));
    w.out
}

struct WkbReader<'a> {
    bytes: &'a [u8],
    pos: usize,
    zm: Vec<(f64, f64)>,
    has_z: bool,
    has_m: bool,
    srid: Option<u32>,
}

impl WkbReader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let b = self.bytes.get(self.pos..self.pos + N)?.try_into().ok()?;
        self.pos += N;
        Some(b)
    }
    fn u32(&mut self, le: bool) -> Option<u32> {
        let b = self.take::<4>()?;
        Some(if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }
    fn f64(&mut self, le: bool) -> Option<f64> {
        let b = self.take::<8>()?;
        Some(if le {
            f64::from_le_bytes(b)
        } else {
            f64::from_be_bytes(b)
        })
    }
    fn coord(&mut self, le: bool, z: bool, m: bool) -> Option<Coord<f64>> {
        let c = Coord {
            x: self.f64(le)?,
            y: self.f64(le)?,
        };
        let zv = if z { self.f64(le)? } else { f64::NAN };
        let mv = if m { self.f64(le)? } else { f64::NAN };
        self.zm.push((zv, mv));
        Some(c)
    }
    fn ring(&mut self, le: bool, z: bool, m: bool) -> Option<LineString<f64>> {
        let n = self.u32(le)? as usize;
        (n <= self.bytes.len()).then_some(())?;
        (0..n)
            .map(|_| self.coord(le, z, m))
            .collect::<Option<Vec<_>>>()
            .map(LineString::new)
    }
    fn geometry(&mut self, depth: usize) -> Option<Geometry<f64>> {
        (depth < 32).then_some(())?;
        let le = match self.take::<1>()?[0] {
            0 => false,
            1 => true,
            _ => return None,
        };
        let raw = self.u32(le)?;
        let (mut z, mut m) = (raw & 0x8000_0000 != 0, raw & 0x4000_0000 != 0);
        if raw & 0x2000_0000 != 0 {
            self.srid = Some(self.u32(le)?);
        }
        let mut kind = raw & 0x0fff_ffff;
        match kind / 1000 {
            1 => z = true,
            2 => m = true,
            3 => (z, m) = (true, true),
            _ => {}
        }
        kind %= 1000;
        self.has_z |= z;
        self.has_m |= m;
        let count = |r: &mut Self| -> Option<usize> {
            let n = r.u32(le)? as usize;
            (n <= r.bytes.len()).then_some(n)
        };
        Some(match kind {
            1 => {
                let c = self.coord(le, z, m)?;
                if c.x.is_nan() && c.y.is_nan() {
                    self.zm.pop();
                    Geometry::MultiPoint(MultiPoint(Vec::new()))
                } else {
                    Geometry::Point(Point(c))
                }
            }
            2 => Geometry::LineString(self.ring(le, z, m)?),
            3 => {
                let n = count(self)?;
                let mut rings = (0..n)
                    .map(|_| self.ring(le, z, m))
                    .collect::<Option<Vec<_>>>()?
                    .into_iter();
                match rings.next() {
                    Some(shell) => Geometry::Polygon(Polygon::new(shell, rings.collect())),
                    None => {
                        Geometry::Polygon(Polygon::new(LineString::new(Vec::new()), Vec::new()))
                    }
                }
            }
            4..=7 => {
                let n = count(self)?;
                let parts = (0..n)
                    .map(|_| self.geometry(depth + 1))
                    .collect::<Option<Vec<_>>>()?;
                match kind {
                    4 => Geometry::MultiPoint(MultiPoint(
                        parts
                            .into_iter()
                            .map(Point::try_from)
                            .collect::<Result<_, _>>()
                            .ok()?,
                    )),
                    5 => Geometry::MultiLineString(MultiLineString(
                        parts
                            .into_iter()
                            .map(LineString::try_from)
                            .collect::<Result<_, _>>()
                            .ok()?,
                    )),
                    6 => Geometry::MultiPolygon(MultiPolygon(
                        parts
                            .into_iter()
                            .map(Polygon::try_from)
                            .collect::<Result<_, _>>()
                            .ok()?,
                    )),
                    _ => Geometry::GeometryCollection(GeometryCollection(parts)),
                }
            }
            _ => return None,
        })
    }
}

pub(crate) fn from_hex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim().strip_prefix("\\x").unwrap_or(s.trim());
    (s.len().is_multiple_of(2)).then_some(())?;
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

pub(crate) fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// A geometry from (E)WKB in hex; `srid` overrides the one in the data.
pub(crate) fn from_wkb(hex: &str, srid: Option<i64>) -> Option<Term> {
    let crs = match srid {
        None => None,
        Some(0) => Some(Crs::Crs84),
        Some(s) => Some(crs_of_srid(s)?),
    };
    wkb_literal(&from_hex(hex)?, crs)
}

/// The ISO WKB of a geometry (Z and M ordinates included), without an SRID.
pub fn wkb(g: &Geom) -> Vec<u8> {
    to_wkb(g, false)
}

/// The geometry literal of ISO WKB or EWKB bytes. `crs` overrides the SRID of EWKB data; with
/// neither, the geometry is CRS84.
pub fn wkb_literal(bytes: &[u8], crs: Option<Crs>) -> Option<Term> {
    let crs_of = |data_srid: Option<u32>| match crs.clone() {
        Some(c) => Some(c),
        None => match data_srid.map_or(4326, i64::from) {
            0 => Some(Crs::Crs84),
            s => crs_of_srid(s),
        },
    };
    if let Some(parsed) = crate::solid::parse_wkb(bytes) {
        let (s, data_srid) = parsed?;
        return Some(geom_literal(&Geom::from_surface(s, crs_of(data_srid)?)));
    }
    let mut r = WkbReader {
        bytes,
        pos: 0,
        zm: Vec::new(),
        has_z: false,
        has_m: false,
        srid: None,
    };
    let g = r.geometry(0)?;
    (r.pos == bytes.len()).then_some(())?;
    let crs = crs_of(r.srid)?;
    let zm = (r.has_z || r.has_m).then(|| Zm::from_coords(&g, r.has_z, r.has_m, r.zm));
    out_zm(g, crs, zm)
}

// --- SVG and lat/lon text ------------------------------------------------------------------

fn fmt_num(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        s
    };
    if s == "-0" { "0".into() } else { s }
}

fn svg(g: &Geometry<f64>, rel: bool, dec: usize) -> String {
    let n = |v: f64| fmt_num(v, dec);
    let path = |c: &[Coord<f64>], close: bool| -> String {
        let pts = if close && c.len() > 1 {
            &c[..c.len() - 1]
        } else {
            c
        };
        let mut s = String::new();
        if let Some(first) = pts.first() {
            if rel {
                s.push_str(&format!("m {} {} l", n(first.x), n(-first.y)));
                for w in pts.windows(2) {
                    s.push_str(&format!(
                        " {} {}",
                        n(w[1].x - w[0].x),
                        n(-(w[1].y - w[0].y))
                    ));
                }
                if close {
                    s.push_str(" z");
                }
            } else {
                s.push_str(&format!("M {} {} L", n(first.x), n(-first.y)));
                for c in &pts[1..] {
                    s.push_str(&format!(" {} {}", n(c.x), n(-c.y)));
                }
                if close {
                    s.push_str(" Z");
                }
            }
        }
        s
    };
    let point = |p: &Point<f64>| {
        if rel {
            format!("x=\"{}\" y=\"{}\"", n(p.x()), n(-p.y()))
        } else {
            format!("cx=\"{}\" cy=\"{}\"", n(p.x()), n(-p.y()))
        }
    };
    let poly = |p: &Polygon<f64>| {
        std::iter::once(p.exterior())
            .chain(p.interiors())
            .map(|r| path(&r.0, true))
            .collect::<Vec<_>>()
            .join(" ")
    };
    match g {
        Geometry::Point(p) => point(p),
        Geometry::MultiPoint(m) => m.0.iter().map(point).collect::<Vec<_>>().join(","),
        Geometry::Line(l) => path(&[l.start, l.end], false),
        Geometry::LineString(l) => path(&l.0, false),
        Geometry::MultiLineString(m) => {
            m.0.iter()
                .map(|l| path(&l.0, false))
                .collect::<Vec<_>>()
                .join(" ")
        }
        Geometry::Polygon(p) => poly(p),
        Geometry::Rect(r) => poly(&r.to_polygon()),
        Geometry::Triangle(t) => poly(&t.to_polygon()),
        Geometry::MultiPolygon(m) => m.0.iter().map(poly).collect::<Vec<_>>().join(" "),
        Geometry::GeometryCollection(c) => {
            c.0.iter()
                .map(|g| svg(g, rel, dec))
                .collect::<Vec<_>>()
                .join(";")
        }
    }
}

/// One coordinate in a PostGIS ST_AsLatLonText format: `D`, `M` and `S` runs (with `.` and
/// more letters for decimals) and `C` for the cardinal letter; other characters are copied.
fn lat_lon_text(v: f64, format: &str, pos: char, neg: char) -> String {
    #[derive(Clone, Copy, PartialEq)]
    enum F {
        D,
        M,
        S,
    }
    let chars: Vec<char> = format.chars().collect();
    let has = |c: char| chars.contains(&c);
    let last = if has('S') {
        F::S
    } else if has('M') {
        F::M
    } else {
        F::D
    };
    let a = v.abs();
    let (mut d, mut m, mut s) = (a, 0.0, 0.0);
    if last != F::D {
        d = a.trunc();
        m = (a - d) * 60.0;
        if last == F::S {
            let mi = m.trunc();
            s = (m - mi) * 60.0;
            m = mi;
        }
    }
    let mut out = String::new();
    if !has('C') && v < 0.0 {
        out.push('-');
    }
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let f = match c {
            'D' => Some(F::D),
            'M' => Some(F::M),
            'S' => Some(F::S),
            _ => None,
        };
        if let Some(f) = f {
            while i < chars.len() && chars[i] == c {
                i += 1;
            }
            let mut decimals = 0;
            if i + 1 < chars.len() && chars[i] == '.' && chars[i + 1] == c {
                i += 1;
                while i < chars.len() && chars[i] == c {
                    decimals += 1;
                    i += 1;
                }
            }
            let val = match f {
                F::D => d,
                F::M => m,
                F::S => s,
            };
            let val = if f == last { val } else { val.trunc() };
            out.push_str(&format!("{val:.decimals$}"));
            continue;
        }
        if c == 'C' {
            out.push(if v < 0.0 { neg } else { pos });
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

// --- Small numeric helpers -----------------------------------------------------------------

/// Clockwise angle from north of the vector a -> b, in [0, 2π).
fn azimuth(a: Coord<f64>, b: Coord<f64>) -> f64 {
    (b.x - a.x).atan2(b.y - a.y).rem_euclid(2.0 * PI)
}

fn point_arg(t: &Term) -> Option<Coord<f64>> {
    match geom(t)?.geometry {
        Geometry::Point(p) => Some(p.0),
        _ => None,
    }
}

/// Deterministic pseudo-random numbers (xorshift64*), so seeded calls repeat.
struct Rng(u64);

impl Rng {
    fn next_f64(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn is_oriented(g: &Geometry<f64>, cw_shell: bool) -> bool {
    polygons_of(g).iter().all(|p| {
        let ok = |r: &LineString<f64>, cw: bool| {
            r.0.is_empty() || if cw { r.is_cw() } else { r.is_ccw() }
        };
        ok(p.exterior(), cw_shell) && p.interiors().iter().all(|r| ok(r, !cw_shell))
    })
}

pub(crate) fn make_valid(g: &Geometry<f64>) -> Option<Geometry<f64>> {
    if is_valid(g) {
        return Some(g.clone());
    }
    Some(match g {
        Geometry::Polygon(_)
        | Geometry::MultiPolygon(_)
        | Geometry::Rect(_)
        | Geometry::Triangle(_) => {
            let areas = MultiPolygon(polygons_of(g)).map_coords(ticking_coord);
            polygons(in_order(areas.make_valid().ok()?.map_coords(plain).0))
        }
        Geometry::LineString(l) => {
            let c = remove_repeated(&l.0, 0.0, false);
            match c.len() {
                0 => empty_collection(),
                1 => Geometry::Point(Point(c[0])),
                _ => Geometry::LineString(LineString::new(c)),
            }
        }
        Geometry::MultiLineString(m) => {
            let mut lines = Vec::new();
            let mut pts = Vec::new();
            for l in &m.0 {
                match make_valid(&Geometry::LineString(l.clone()))? {
                    Geometry::LineString(l) => lines.push(Geometry::LineString(l)),
                    Geometry::Point(p) => pts.push(Geometry::Point(p)),
                    _ => {}
                }
            }
            lines.extend(pts);
            collect(lines)
        }
        Geometry::GeometryCollection(c) => Geometry::GeometryCollection(GeometryCollection(
            c.0.iter().map(make_valid).collect::<Option<Vec<_>>>()?,
        )),
        // Points, lines and multipoints with finite coordinates are valid.
        other => other.clone(),
    })
}

/// `polys` in one order whatever order they came in (#911): each ring starts at its least
/// vertex (by x, then y), the holes of a polygon and the polygons by their first vertex. geo's
/// `MakeValid` traces its rings from a hash set, so the same polygon came back starting at
/// another vertex, or its parts in another order, from one call to the next: a map tile of
/// it then had other bytes on each request.
fn in_order(polys: Vec<Polygon<f64>>) -> Vec<Polygon<f64>> {
    fn cmp(a: &Coord<f64>, b: &Coord<f64>) -> std::cmp::Ordering {
        a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y))
    }
    fn ring(r: &LineString<f64>) -> LineString<f64> {
        let open = match r.0.split_last() {
            Some((last, rest)) if rest.first() == Some(last) => rest,
            _ => &r.0[..],
        };
        let Some(start) = (0..open.len()).min_by(|&a, &b| cmp(&open[a], &open[b])) else {
            return r.clone();
        };
        let mut c: Vec<Coord<f64>> = open[start..]
            .iter()
            .chain(&open[..start])
            .copied()
            .collect();
        c.push(c[0]);
        LineString::new(c)
    }
    let first = |r: &LineString<f64>| r.0.first().copied();
    let by_first = |a: &LineString<f64>, b: &LineString<f64>| match (first(a), first(b)) {
        (Some(a), Some(b)) => cmp(&a, &b),
        (a, b) => a.is_some().cmp(&b.is_some()),
    };
    let mut polys: Vec<Polygon<f64>> = polys
        .iter()
        .map(|p| {
            let mut holes: Vec<LineString<f64>> = p.interiors().iter().map(ring).collect();
            holes.sort_by(by_first);
            Polygon::new(ring(p.exterior()), holes)
        })
        .collect();
    polys.sort_by(|a, b| by_first(a.exterior(), b.exterior()));
    polys
}

/// Douglas-Peucker for a line. One that ends where it starts keeps at least four points, as in
/// GEOS: while there are fewer, a stretch is split at its farthest point also when that is near.
fn simplify_line(l: &LineString<f64>, tol: f64) -> LineString<f64> {
    if !l.is_closed() || l.0.len() <= 4 {
        return if l.is_closed() {
            l.clone()
        } else {
            l.simplified(tol)
        };
    }
    let mut out = vec![l.0[0]];
    // Stretches still to do, the first one last, each with how often it was split.
    let mut stretches = vec![(0, l.0.len() - 1, 1_usize)];
    while let Some((from, to, depth)) = stretches.pop() {
        tick_over(to - from);
        let base = Line::new(l.0[from], l.0[to]);
        let far = (from + 1..to)
            .map(|i| (Euclidean.distance(&base, &Point(l.0[i])), i))
            .fold((-1.0, from), |a, b| if b.0 > a.0 { b } else { a });
        // The points kept so far, and those to come if no stretch is split further.
        let enough = out.len() >= 4 || depth + 1 >= 4;
        if to - from < 2 || far.0 <= tol && enough {
            out.push(l.0[to]);
        } else {
            stretches.push((far.1, to, depth + 1));
            stretches.push((from, far.1, depth + 1));
        }
    }
    LineString::new(out)
}

/// Douglas-Peucker per ring and line, keeping a part as it is where simplifying would make it
/// invalid or collapse it.
fn simplify_preserve(g: &Geometry<f64>, tol: f64) -> Geometry<f64> {
    let poly = |p: &Polygon<f64>| {
        let s = p.simplified(tol);
        if s.exterior().0.len() >= 4
            && s.interiors().len() == p.interiors().len()
            && is_valid(&Geometry::Polygon(s.clone()))
        {
            s
        } else {
            p.clone()
        }
    };
    match g {
        Geometry::LineString(l) => Geometry::LineString(simplify_line(l, tol)),
        Geometry::MultiLineString(m) => Geometry::MultiLineString(MultiLineString(
            m.0.iter().map(|l| simplify_line(l, tol)).collect(),
        )),
        Geometry::Polygon(p) => Geometry::Polygon(poly(p)),
        Geometry::MultiPolygon(m) => {
            let s = Geometry::MultiPolygon(MultiPolygon(m.0.iter().map(poly).collect()));
            if is_valid(&s) { s } else { g.clone() }
        }
        Geometry::GeometryCollection(c) => Geometry::GeometryCollection(GeometryCollection(
            c.0.iter().map(|g| simplify_preserve(g, tol)).collect(),
        )),
        other => other.clone(),
    }
}

/// Snaps the vertices and segments of `g` to the vertices of `to` nearer than `tol`, as PostGIS
/// (GEOS) does: see [`snap_line`].
fn snap(g: &Geometry<f64>, to: &Geometry<f64>, tol: f64) -> Geometry<f64> {
    // Each vertex once.
    let mut seen = std::collections::HashSet::new();
    let targets: Vec<Coord<f64>> = to
        .coords_iter()
        .filter(|c| seen.insert([(c.x + 0.0).to_bits(), (c.y + 0.0).to_bits()]))
        .collect();
    snap_to(g, &targets, tol)
}

fn snap_to(g: &Geometry<f64>, targets: &[Coord<f64>], tol: f64) -> Geometry<f64> {
    if g.is_empty() {
        return g.clone();
    }
    let point = |p: &Point<f64>| {
        let mut c = vec![p.0];
        snap_line(&mut c, targets, tol, false);
        Point(c[0])
    };
    match g {
        Geometry::Point(p) => Geometry::Point(point(p)),
        Geometry::MultiPoint(m) => {
            Geometry::MultiPoint(MultiPoint(m.0.iter().map(point).collect()))
        }
        Geometry::GeometryCollection(c) => Geometry::GeometryCollection(GeometryCollection(
            c.0.iter().map(|g| snap_to(g, targets, tol)).collect(),
        )),
        other => map_lines(other, &|c, ring| {
            let mut c = c.to_vec();
            let closed = ring || (c.len() > 1 && c.first() == c.last());
            snap_line(&mut c, targets, tol, closed);
            remove_repeated(&c, 0.0, ring)
        }),
    }
}

/// Snaps a line to `targets`. First each target takes the place of the nearest vertex within
/// the tolerance. Then each target that is no vertex yet becomes one, in the nearest segment
/// within the tolerance. `closed` lines stay closed.
fn snap_line(line: &mut Vec<Coord<f64>>, targets: &[Coord<f64>], tol: f64, closed: bool) {
    if line.is_empty() {
        return;
    }
    let nearest = |distances: &mut dyn Iterator<Item = f64>| {
        distances
            .enumerate()
            .filter(|(_, d)| *d < tol)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };
    for &t in targets {
        tick();
        let open = line.len() - usize::from(closed);
        let mut distances = line[..open].iter().map(|&c| Euclidean.distance(c, t));
        if let Some(i) = nearest(&mut distances) {
            line[i] = t;
            if i == 0 && closed {
                line[open] = t;
            }
        }
    }
    for &t in targets {
        tick();
        if line.contains(&t) {
            continue;
        }
        let to_segment = |c: Coord<f64>, a: Coord<f64>, b: Coord<f64>| {
            Euclidean.distance(&Point(c), &Line::new(a, b))
        };
        let mut distances = line.windows(2).map(|s| to_segment(t, s[0], s[1]));
        let Some(i) = nearest(&mut distances) else {
            continue;
        };
        let (a, b) = (line[i], line[i + 1]);
        let along = b - a;
        let at = ((t.x - a.x) * along.x + (t.y - a.y) * along.y)
            / (along.x * along.x + along.y * along.y);
        if at > 0.0 && at < 1.0 {
            line.insert(i + 1, t);
            continue;
        }
        // Beyond an end of the segment, which another target has taken: this target gets the
        // end, and that one the nearer of the two segments that meet there.
        let end = if at >= 1.0 { i + 1 } else { i };
        let old = line[end];
        line[end] = t;
        let last = line.len() - 1;
        if closed && (end == 0 || end == last) {
            line[0] = t;
            line[last] = t;
        }
        // The segments before and after the end, by where they start.
        let before = match end {
            0 if closed => Some(last - 1),
            0 => None,
            end => Some(end - 1),
        };
        let after = match end {
            end if end < last => Some(end),
            _ if closed => Some(0),
            _ => None,
        };
        let distance = |s: usize| to_segment(old, line[s], line[s + 1]);
        let (own, other) = if at >= 1.0 {
            (before, after)
        } else {
            (after, before)
        };
        let into = match (own, other) {
            (Some(own), Some(other)) if distance(other) < distance(own) => other,
            (Some(own), _) => own,
            (None, _) => continue,
        };
        line.insert(into + 1, old);
    }
}

fn geometric_median(pts: &[Coord<f64>], tol: f64, max_iter: usize) -> Option<Coord<f64>> {
    (!pts.is_empty()).then_some(())?;
    let n = pts.len() as f64;
    let mut y = Coord {
        x: pts.iter().map(|p| p.x).sum::<f64>() / n,
        y: pts.iter().map(|p| p.y).sum::<f64>() / n,
    };
    for _ in 0..max_iter {
        if crate::cancel::stopped_now() {
            return None;
        }
        let (mut num, mut den) = (Coord { x: 0.0, y: 0.0 }, 0.0);
        let mut at_point = false;
        for &p in pts {
            let d = Euclidean.distance(p, y);
            if d < 1e-15 {
                at_point = true;
                continue;
            }
            num = num + p / d;
            den += 1.0 / d;
        }
        if den == 0.0 {
            break;
        }
        let next = num / den;
        let moved = Euclidean.distance(next, y);
        y = next;
        if moved <= tol || at_point && moved < tol * 10.0 {
            break;
        }
    }
    Some(y)
}

/// The geometry of a WKT text, of one of the types `expected` (any for none), in the CRS of
/// `srid_arg`. SRID 0 is PostGIS's "not given": the text's own CRS, or CRS84.
pub(crate) fn typed_text(text: &str, expected: &[&str], srid_arg: Option<&Term>) -> Option<Term> {
    let text = crate::literal::with_dimension(text);
    let t: Term = Literal::new_typed_literal(text, crate::literal::WKT_LITERAL).into();
    let g = geom(&t)?;
    let kind = crate::postgis::postgis_type(&g.geometry);
    (expected.is_empty() || expected.contains(&kind)).then_some(())?;
    let crs = match srid_arg.map(int) {
        None | Some(Some(0)) => g.crs.clone(),
        Some(s) => crs_of_srid(s?)?,
    };
    Some(geom_literal(&Geom {
        geometry: g.geometry.clone(),
        crs,
        zm: g.zm.clone(),
        surface: None,
        prepared: Default::default(),
    }))
}

/// Registers the functions of this module.
pub(crate) fn add_functions(add: &mut dyn FnMut(&str, &str, Func)) {
    // --- Constructors from text and binary ----------------------------------------------
    for (name, kinds) in [
        ("ST_GeomFromText", &[][..]),
        ("ST_GeometryFromText", &[][..]),
        ("ST_WKTToSQL", &[][..]),
        ("ST_PointFromText", &["POINT"][..]),
        ("ST_LineFromText", &["LINESTRING"][..]),
        ("ST_PolygonFromText", &["POLYGON"][..]),
        ("ST_MPointFromText", &["MULTIPOINT"][..]),
        ("ST_MLineFromText", &["MULTILINESTRING"][..]),
        ("ST_MPolyFromText", &["MULTIPOLYGON"][..]),
        ("ST_GeomCollFromText", &["GEOMETRYCOLLECTION"][..]),
    ] {
        add(
            ST,
            name,
            func(move |args| match args {
                [t] => typed_text(text(t)?, kinds, None),
                [t, s] => typed_text(text(t)?, kinds, Some(s)),
                _ => None,
            }),
        );
    }
    add(
        ST,
        "ST_GeomFromEWKT",
        func(|args| {
            let [t] = args else { return None };
            let t = text(t)?.trim();
            match t.split_once(';') {
                Some((s, wkt)) if s.trim().to_ascii_uppercase().starts_with("SRID=") => {
                    let s: Term = Literal::from(s.trim()[5..].trim().parse::<i64>().ok()?).into();
                    typed_text(wkt, &[], Some(&s))
                }
                _ => typed_text(t, &[], None),
            }
        }),
    );
    add(
        ST,
        "ST_AsEWKT",
        func(|args| {
            let (a, decimals) = crate::postgis::value_and_decimals(args)?;
            let g = geom(a)?;
            let body = decimals(crate::literal::postgis_text(&g, true));
            string(match srid(&g.crs) {
                0 => body,
                s => format!("SRID={s};{body}"),
            })
        }),
    );
    for (name, ewkb) in [
        ("ST_AsBinary", false),
        ("ST_AsWKB", false),
        ("ST_AsEWKB", true),
    ] {
        add(
            ST,
            name,
            func(move |args| {
                let [a] = args else { return None };
                let g = geom(a)?;
                Some(
                    Literal::new_typed_literal(
                        to_hex(&to_wkb(&g, ewkb)),
                        oxigraph::model::NamedNodeRef::new_unchecked(HEX_BINARY),
                    )
                    .into(),
                )
            }),
        );
    }
    add(
        ST,
        "ST_AsHEXEWKB",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            string(to_hex(&to_wkb(&g, true)))
        }),
    );
    for name in ["ST_GeomFromWKB", "ST_GeomFromEWKB", "ST_WKBToSQL"] {
        add(
            ST,
            name,
            func(|args| match args {
                [h] => from_wkb(text(h)?, None),
                [h, s] => from_wkb(text(h)?, Some(int(s)?)),
                _ => None,
            }),
        );
    }
    add(
        ST,
        "ST_MakeBox2D",
        func(|args| {
            let [a, b] = args else { return None };
            let (ga, gb) = (geom(a)?, geom(b)?);
            one_space(&ga, &gb).then_some(())?;
            let (Geometry::Point(p), Geometry::Point(q)) = (&ga.geometry, &gb.geometry) else {
                return None;
            };
            let r = Rect::new(p.0, q.0);
            out(envelope(r.min(), r.max()), &ga.crs)
        }),
    );
    add(
        ST,
        "ST_Polygon",
        func(|args| {
            let [l, s] = args else { return None };
            let g = geom(l)?;
            let ring = line(&g.geometry)?;
            (ring.is_closed() && ring.0.len() >= 4).then_some(())?;
            out(
                Geometry::Polygon(Polygon::new(ring.clone(), Vec::new())),
                &crs_of_srid(int(s)?)?,
            )
        }),
    );
    add(
        ST,
        "ST_TileEnvelope",
        func(|args| {
            let (z, x, y) = match args {
                [z, x, y] => (int(z)?, int(x)?, int(y)?),
                _ => return None,
            };
            (0..=32).contains(&z).then_some(())?;
            let tiles = 1i64 << z;
            ((0..tiles).contains(&x) && (0..tiles).contains(&y)).then_some(())?;
            const HALF: f64 = 20_037_508.342_789_244;
            let size = 2.0 * HALF / tiles as f64;
            let min = Coord {
                x: -HALF + x as f64 * size,
                y: HALF - (y + 1) as f64 * size,
            };
            let max = Coord {
                x: min.x + size,
                y: min.y + size,
            };
            out(envelope(min, max), &crs_of_srid(3857)?)
        }),
    );
    // --- Geohash and encoded polylines -----------------------------------------------------
    add(
        ST,
        "ST_GeoHash",
        func(|args| {
            let (a, precision) = match args {
                [a] => (a, None),
                [a, p] => (a, Some(int(p)?)),
                _ => return None,
            };
            let g = geom(a)?;
            g.crs.is_geographic().then_some(())?;
            let r = g.geometry.bounding_rect()?;
            if let Some(p) = precision {
                (1..=20).contains(&p).then_some(())?;
                return string(geohash(r.center(), p as usize)?);
            }
            if r.width() == 0.0 && r.height() == 0.0 {
                return string(geohash(r.min(), 20)?);
            }
            // The longest hash whose cell holds the whole box.
            let (a, b) = (geohash(r.min(), 20)?, geohash(r.max(), 20)?);
            let common = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
            string(&a[..common])
        }),
    );
    add(
        ST,
        "ST_PointFromGeoHash",
        func(|args| {
            let (h, p) = match args {
                [h] => (h, None),
                [h, p] => (h, Some(int(p)? as usize)),
                _ => return None,
            };
            let (min, max) = geohash_box(text(h)?, p)?;
            out(
                Geometry::Point(Point(Coord {
                    x: (min.x + max.x) / 2.0,
                    y: (min.y + max.y) / 2.0,
                })),
                &Crs::Crs84,
            )
        }),
    );
    for name in ["ST_GeomFromGeoHash", "ST_Box2dFromGeoHash"] {
        add(
            ST,
            name,
            func(|args| {
                let (h, p) = match args {
                    [h] => (h, None),
                    [h, p] => (h, Some(int(p)? as usize)),
                    _ => return None,
                };
                let (min, max) = geohash_box(text(h)?, p)?;
                out(envelope(min, max), &Crs::Crs84)
            }),
        );
    }
    add(
        ST,
        "ST_AsEncodedPolyline",
        func(|args| {
            let (a, p) = match args {
                [a] => (a, 5),
                [a, p] => (a, int(p)?),
                _ => return None,
            };
            (0..=10).contains(&p).then_some(())?;
            let g = geom(a)?;
            g.crs.is_geographic().then_some(())?;
            string(encode_polyline(&line(&g.geometry)?.0, p as i32)?)
        }),
    );
    add(
        ST,
        "ST_LineFromEncodedPolyline",
        func(|args| {
            let (s, p) = match args {
                [s] => (s, 5),
                [s, p] => (s, int(p)?),
                _ => return None,
            };
            (0..=10).contains(&p).then_some(())?;
            let c = decode_polyline(text(s)?, p as i32)?;
            (c.len() >= 2).then_some(())?;
            out(Geometry::LineString(LineString::new(c)), &Crs::Crs84)
        }),
    );
    // --- Output formats ------------------------------------------------------------------
    add(
        ST,
        "ST_AsSVG",
        func(|args| {
            let (a, rel, dec) = match args {
                [a] => (a, 0, 15),
                [a, r] => (a, int(r)?, 15),
                [a, r, d] => (a, int(r)?, int(d)?),
                _ => return None,
            };
            (0..=15).contains(&dec).then_some(())?;
            string(svg(&geom(a)?.geometry, rel != 0, dec as usize))
        }),
    );
    add(
        ST,
        "ST_AsLatLonText",
        func(|args| {
            let (a, f) = match args {
                [a] => (a, "D°M'S.SSS\"C"),
                [a, f] => (a, text(f)?),
                _ => return None,
            };
            let g = geom(a)?;
            g.crs.is_geographic().then_some(())?;
            let Geometry::Point(p) = g.geometry else {
                return None;
            };
            // Longitudes are normalised to [-180, 180] and latitudes to [-90, 90] as in PostGIS.
            let mut lon = (p.x() + 180.0).rem_euclid(360.0) - 180.0;
            let mut lat = p.y();
            if !(-90.0..=90.0).contains(&lat) {
                lat = lat.clamp(-270.0, 270.0);
                lat = if lat > 90.0 {
                    180.0 - lat
                } else {
                    -180.0 - lat
                };
                lon += 180.0;
                lon = (lon + 180.0).rem_euclid(360.0) - 180.0;
            }
            string(format!(
                "{} {}",
                lat_lon_text(lat, f, 'N', 'S'),
                lat_lon_text(lon, f, 'E', 'W')
            ))
        }),
    );
    // --- Accessors -----------------------------------------------------------------------
    add(
        ST,
        "ST_Z",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            let Geometry::Point(p) = g.geometry else {
                return None;
            };
            let zm = g.zm.as_ref().filter(|z| z.has_z)?;
            double(zm.at(p.0)?.0)
        }),
    );
    add(
        ST,
        "ST_M",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            let Geometry::Point(p) = g.geometry else {
                return None;
            };
            let zm = g.zm.as_ref().filter(|z| z.has_m)?;
            double(zm.at(p.0)?.1)
        }),
    );
    add(
        ST,
        "ST_Zmflag",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            let (z, m) =
                g.zm.as_ref()
                    .map_or((false, false), |zm| (zm.has_z, zm.has_m));
            integer(i64::from(m) + 2 * i64::from(z))
        }),
    );
    add(
        ST,
        "ST_HasArc",
        func(|args| {
            let [a] = args else { return None };
            geom(a)?;
            boolean(false)
        }),
    );
    add(
        ST,
        "ST_NRings",
        func(|args| {
            let [a] = args else { return None };
            let p = polygons_of(&geom(a)?.geometry);
            let filled = p.iter().filter(|p| !p.is_empty());
            integer(filled.map(|p| 1 + p.interiors().len() as i64).sum())
        }),
    );
    add(
        ST,
        "ST_IsPolygonCW",
        func(|args| {
            let [a] = args else { return None };
            boolean(is_oriented(&geom(a)?.geometry, true))
        }),
    );
    add(
        ST,
        "ST_IsPolygonCCW",
        func(|args| {
            let [a] = args else { return None };
            boolean(is_oriented(&geom(a)?.geometry, false))
        }),
    );
    // --- Relationships and measures ------------------------------------------------------
    add(
        ST,
        "ST_ContainsProperly",
        func(|args| {
            let [a, b] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            boolean(crate::fast::relate(&a, &b).matches("T**FF*FF*").ok()?)
        }),
    );
    add(
        ST,
        "ST_RelateMatch",
        func(|args| {
            let [m, p] = args else { return None };
            let (m, p) = (text(m)?, text(p)?);
            (m.len() == 9 && p.len() == 9).then_some(())?;
            let ok = m
                .chars()
                .zip(p.chars())
                .all(|(m, p)| match p.to_ascii_uppercase() {
                    '*' => true,
                    'T' => matches!(m, '0' | '1' | '2'),
                    'F' => m.eq_ignore_ascii_case(&'F'),
                    d => m == d,
                });
            boolean(ok)
        }),
    );
    add(
        ST,
        "ST_PointInsideCircle",
        func(|args| {
            let [p, x, y, r] = args else { return None };
            let c = point_arg(p)?;
            boolean(
                Euclidean.distance(
                    c,
                    Coord {
                        x: num(x)?,
                        y: num(y)?,
                    },
                ) <= num(r)?,
            )
        }),
    );
    add(
        ST,
        "ST_Angle",
        func(|args| {
            let a = match args {
                [l1, l2] if !matches!(geom(l1)?.geometry, Geometry::Point(_)) => {
                    let (g1, g2) = (geom(l1)?, geom(l2)?);
                    let (a, b) = (line(&g1.geometry)?, line(&g2.geometry)?);
                    azimuth(*b.0.first()?, *b.0.last()?) - azimuth(*a.0.first()?, *a.0.last()?)
                }
                [p1, p2, p3] => {
                    let (p1, p2, p3) = (point_arg(p1)?, point_arg(p2)?, point_arg(p3)?);
                    azimuth(p2, p3) - azimuth(p2, p1)
                }
                [p1, p2, p3, p4] => {
                    let (p1, p2, p3, p4) = (
                        point_arg(p1)?,
                        point_arg(p2)?,
                        point_arg(p3)?,
                        point_arg(p4)?,
                    );
                    azimuth(p3, p4) - azimuth(p1, p2)
                }
                _ => return None,
            };
            double(a.rem_euclid(2.0 * PI))
        }),
    );
    add(
        ST,
        "ST_LongestLine",
        func(|args| {
            let [a, b] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            let mut best: Option<(f64, Coord<f64>, Coord<f64>)> = None;
            for p in a.geometry.coords_iter() {
                for q in b.geometry.coords_iter() {
                    tick();
                    let d = Euclidean.distance(p, q);
                    if best.is_none_or(|(bd, _, _)| d > bd) {
                        best = Some((d, p, q));
                    }
                }
            }
            let (_, p, q) = best?;
            out(Geometry::LineString(LineString::new(vec![p, q])), &a.crs)
        }),
    );
    // --- Editors and affine transforms ---------------------------------------------------
    add(
        ST,
        "ST_ForceCollection",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            let c = match &g.geometry {
                Geometry::GeometryCollection(_) => g.geometry.clone(),
                other => Geometry::GeometryCollection(GeometryCollection(vec![other.clone()])),
            };
            out(c, &g.crs)
        }),
    );
    add(
        ST,
        "ST_RemoveRepeatedPoints",
        func(|args| {
            let (a, tol) = match args {
                [a] => (a, 0.0),
                [a, t] => (a, num(t)?),
                _ => return None,
            };
            (tol >= 0.0).then_some(())?;
            let g = geom(a)?;
            let least = |ring| if ring { 4 } else { 2 };
            let vertical = crate::vertical::rewritten(&g, |points, part| {
                if part == Part::Points && tol == 0.0 {
                    // Points above each other are not the same point.
                    let mut seen = std::collections::HashSet::new();
                    let same = |p: &&[f64; 3]| seen.insert(p.map(|v| (v + 0.0).to_bits()));
                    return points.iter().filter(same).copied().collect();
                }
                if part == Part::Points {
                    return spread(points, |p| Coord { x: p[0], y: p[1] }, tol);
                }
                thinned(points, least(part == Part::Ring), |a, b| {
                    a == b || (tol > 0.0 && (a[0] - b[0]).hypot(a[1] - b[1]) <= tol)
                })
            });
            if vertical.is_some() {
                return vertical;
            }
            if let Geometry::MultiPoint(m) = &g.geometry {
                let points = MultiPoint(spread(&m.0, |p| p.0, tol));
                return out(Geometry::MultiPoint(points), &g.crs);
            }
            let close = |a, b| a == b || Euclidean.distance(a, b) <= tol;
            let thinner = map_lines(&g.geometry, &|c, ring| thinned(c, least(ring), close));
            out(thinner, &g.crs)
        }),
    );
    add(
        ST,
        "ST_SnapToGrid",
        func(|args| {
            let (a, origin, size) = match args {
                [a, s] => (
                    a,
                    Coord { x: 0.0, y: 0.0 },
                    Coord {
                        x: num(s)?,
                        y: num(s)?,
                    },
                ),
                [a, sx, sy] => (
                    a,
                    Coord { x: 0.0, y: 0.0 },
                    Coord {
                        x: num(sx)?,
                        y: num(sy)?,
                    },
                ),
                [a, ox, oy, sx, sy] => (
                    a,
                    Coord {
                        x: num(ox)?,
                        y: num(oy)?,
                    },
                    Coord {
                        x: num(sx)?,
                        y: num(sy)?,
                    },
                ),
                _ => return None,
            };
            let g = geom(a)?;
            let snap = |c| snap_coord(c, origin, size);
            if let Some(vertical) = crate::vertical::moved(&g, snap) {
                return Some(vertical);
            }
            let (snapped, zm) = move_keeping_zm(&g, snap);
            out_zm(snapped, g.crs.clone(), zm)
        }),
    );
    add(
        ST,
        "ST_Snap",
        func(|args| {
            let [a, b, tol] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            out(snap(&a.geometry, &b.geometry, num(tol)?), &a.crs)
        }),
    );
    add(
        ST,
        "ST_Affine",
        func(|args| {
            let v: Vec<f64> = args.get(1..)?.iter().map(num).collect::<Option<_>>()?;
            // The 2-D form (a, b, d, e, xoff, yoff), which leaves Z as it is, or the 3-D one.
            let [a, b, c, d, e, f, g, h, i, xo, yo, zo] = match *v.as_slice() {
                [a, b, d, e, xo, yo] => [a, b, 0.0, d, e, 0.0, 0.0, 0.0, 1.0, xo, yo, 0.0],
                [a, b, c, d, e, f, g, h, i, xo, yo, zo] => [a, b, c, d, e, f, g, h, i, xo, yo, zo],
                _ => return None,
            };
            Some(moved(&*geom(args.first()?)?, |[x, y, z]| {
                [
                    a * x + b * y + c * z + xo,
                    d * x + e * y + f * z + yo,
                    g * x + h * y + i * z + zo,
                ]
            }))
        }),
    );
    add(
        ST,
        "ST_TransScale",
        func(|args| {
            let [a, dx, dy, sx, sy] = args else {
                return None;
            };
            let (dx, dy, sx, sy) = (num(dx)?, num(dy)?, num(sx)?, num(sy)?);
            Some(moved(&*geom(a)?, |[x, y, z]| {
                [(x + dx) * sx, (y + dy) * sy, z]
            }))
        }),
    );
    add(
        ST,
        "ST_ShiftLongitude",
        func(|args| {
            let [a] = args else { return None };
            Some(moved(&*geom(a)?, |[x, y, z]| {
                let x = if x < 0.0 {
                    x + 360.0
                } else if x > 180.0 {
                    x - 360.0
                } else {
                    x
                };
                [x, y, z]
            }))
        }),
    );
    // --- Validation ----------------------------------------------------------------------
    add(
        ST,
        "ST_MakeValid",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            out(make_valid(&g.geometry)?, &g.crs)
        }),
    );
    // --- Processing ----------------------------------------------------------------------
    add(
        ST,
        "ST_SimplifyPreserveTopology",
        func(|args| {
            let [a, t] = args else { return None };
            let g = geom(a)?;
            out(simplify_preserve(&g.geometry, num(t)?), &g.crs)
        }),
    );
    add(
        ST,
        "ST_OrientedEnvelope",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            let r = g.geometry.bounding_rect()?;
            if r.width() == 0.0 && r.height() == 0.0 {
                return out(Geometry::Point(Point(r.min())), &g.crs);
            }
            match g.geometry.minimum_rotated_rect() {
                Some(p) if geo::Area::unsigned_area(&p) > 0.0 => out(Geometry::Polygon(p), &g.crs),
                // Collinear input: the line between its extreme points.
                _ => {
                    let pts: Vec<Coord<f64>> = g.geometry.coords_iter().collect();
                    let first = *pts.first()?;
                    let far = |from: Coord<f64>| {
                        pts.iter()
                            .copied()
                            .max_by(|a, b| {
                                Euclidean
                                    .distance(*a, from)
                                    .total_cmp(&Euclidean.distance(*b, from))
                            })
                            .unwrap_or(from)
                    };
                    let p = far(first);
                    let q = far(p);
                    let (p, q) = if (p.x, p.y) <= (q.x, q.y) {
                        (p, q)
                    } else {
                        (q, p)
                    };
                    out(Geometry::LineString(LineString::new(vec![p, q])), &g.crs)
                }
            }
        }),
    );
    add(
        ST,
        "ST_DelaunayTriangles",
        func(|args| {
            let (a, tol, flags) = match args {
                [a] => (a, 0.0, 0),
                [a, t] => (a, num(t)?, 0),
                [a, t, f] => (a, num(t)?, int(f)?),
                _ => return None,
            };
            let g = geom(a)?;
            let mut pts: Vec<Coord<f64>> = g.geometry.coords_iter().collect();
            if tol > 0.0 {
                let size = Coord { x: tol, y: tol };
                pts.iter_mut()
                    .for_each(|c| *c = snap_coord(*c, Coord { x: 0.0, y: 0.0 }, size));
            }
            pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
            pts.dedup();
            let tris = crate::triangles::delaunay(pts)?;
            match flags {
                0 => out(
                    Geometry::GeometryCollection(GeometryCollection(
                        tris.into_iter()
                            .map(|t| Geometry::Polygon(t.to_polygon()))
                            .collect(),
                    )),
                    &g.crs,
                ),
                1 => {
                    let bits = |c: Coord<f64>| (c.x.to_bits(), c.y.to_bits());
                    let mut seen = std::collections::HashSet::new();
                    let mut edges: Vec<(Coord<f64>, Coord<f64>)> = Vec::new();
                    for t in &tris {
                        for (p, q) in [(t.v1(), t.v2()), (t.v2(), t.v3()), (t.v3(), t.v1())] {
                            let (p, q) = if (p.x, p.y) <= (q.x, q.y) {
                                (p, q)
                            } else {
                                (q, p)
                            };
                            tick();
                            if seen.insert((bits(p), bits(q))) {
                                edges.push((p, q));
                            }
                        }
                    }
                    out(
                        Geometry::MultiLineString(MultiLineString(
                            edges
                                .into_iter()
                                .map(|(p, q)| LineString::new(vec![p, q]))
                                .collect(),
                        )),
                        &g.crs,
                    )
                }
                _ => None,
            }
        }),
    );
    for (name, cells) in [("ST_VoronoiPolygons", true), ("ST_VoronoiLines", false)] {
        add(
            ST,
            name,
            func(move |args| {
                let (a, tol, extend) = match args {
                    [a] => (a, 0.0, None),
                    [a, t] => (a, num(t)?, None),
                    [a, t, e] => (a, num(t)?, Some(geom(e)?)),
                    _ => return None,
                };
                let g = geom(a)?;
                let points = g.geometry.coords_iter().collect();
                let extend = extend.and_then(|e| e.geometry.bounding_rect());
                let answer = if cells {
                    let c = crate::voronoi::polygons(points, tol, extend)?;
                    Geometry::GeometryCollection(GeometryCollection(
                        c.into_iter().map(Geometry::Polygon).collect(),
                    ))
                } else {
                    let l = crate::voronoi::lines(points, tol, extend)?;
                    Geometry::MultiLineString(MultiLineString(
                        l.into_iter()
                            .map(|l| LineString::new(vec![l.start, l.end]))
                            .collect(),
                    ))
                };
                out(answer, &g.crs)
            }),
        );
    }
    add(
        ST,
        "ST_OffsetCurve",
        func(|args| {
            let (a, d, style) = match args {
                [a, d] => (a, num(d)?, None),
                [a, d, style] => (a, num(d)?, Some(style)),
                _ => return None,
            };
            d.is_finite().then_some(())?;
            let mitred = matches!(style, Some(Term::Literal(s))
                if s.value().split_whitespace().any(|w| w == "join=mitre" || w == "join=miter"));
            let g = geom(a)?;
            if d == 0.0 {
                return out(g.geometry.clone(), &g.crs);
            }
            let lines = lines_of(&g.geometry);
            (!lines.is_empty() && polygons_of(&g.geometry).is_empty()).then_some(())?;
            let mut offs: Vec<LineString<f64>> = Vec::new();
            for l in &lines {
                if mitred {
                    offs.extend(offset_curve(l, d));
                } else {
                    offs.extend(crate::offset::round(l, d)?);
                }
            }
            if offs.len() == 1 {
                out(Geometry::LineString(offs.remove(0)), &g.crs)
            } else {
                out(Geometry::MultiLineString(MultiLineString(offs)), &g.crs)
            }
        }),
    );
    add(
        ST,
        "ST_LineInterpolatePoints",
        func(|args| {
            let (l, f, repeat) = match args {
                [l, f] => (l, num(f)?, true),
                [l, f, r] => (
                    l,
                    num(f)?,
                    match r {
                        Term::Literal(x) => x.value() == "true" || x.value() == "1",
                        _ => return None,
                    },
                ),
                _ => return None,
            };
            (0.0..=1.0).contains(&f).then_some(())?;
            let g = geom(l)?;
            let ls = line(&g.geometry)?;
            let mut fractions = vec![f];
            if repeat && f > 0.0 {
                // As many points as ST_GeneratePoints allows, not 10^12 for a tiny fraction.
                (1.0 / f <= 1_000_000.0).then_some(())?;
                let mut k = 2.0;
                while k * f <= 1.0 + 1e-12 {
                    fractions.push((k * f).min(1.0));
                    k += 1.0;
                }
            }
            let pts: Vec<Point<f64>> = fractions
                .into_iter()
                .filter_map(|f| Euclidean.point_at_ratio_from_start(ls, f))
                .collect();
            if pts.len() == 1 {
                out(Geometry::Point(pts[0]), &g.crs)
            } else {
                out(Geometry::MultiPoint(MultiPoint(pts)), &g.crs)
            }
        }),
    );
    // --- Overlay -------------------------------------------------------------------------
    add(
        ST,
        "ST_Split",
        func(|args| {
            let [a, b] = args else { return None };
            let (a, b) = (geom(a)?, geom(b)?);
            one_space(&a, &b).then_some(())?;
            let mut pieces = Vec::new();
            if b.geometry.is_empty() {
                pieces.extend(parts(&a.geometry));
            } else {
                split(&a.geometry, &b.geometry, &mut pieces)?;
            }
            out(
                Geometry::GeometryCollection(GeometryCollection(pieces)),
                &a.crs,
            )
        }),
    );
    add(
        ST,
        "ST_Node",
        func(|args| {
            let [a] = args else { return None };
            let g = geom(a)?;
            let lines = lines_of(&g.geometry);
            (!lines.is_empty()).then_some(())?;
            out(
                Geometry::MultiLineString(MultiLineString(crate::segments::node(&lines))),
                &g.crs,
            )
        }),
    );
    add(
        ST,
        "ST_UnaryUnion",
        func(|args| {
            let a = match args {
                [a] | [a, _] => a,
                _ => return None,
            };
            let g = geom(a)?;
            out(crate::setops::unary_union(&g.geometry), &g.crs)
        }),
    );
    add(
        ST,
        "ST_Subdivide",
        func(|args| {
            let (a, max) = match args {
                [a] => (a, 256),
                [a, m] => (a, int(m)?),
                _ => return None,
            };
            (max >= 5).then_some(())?;
            let g = geom(a)?;
            let mut pieces = Vec::new();
            subdivide(g.geometry.clone(), max as usize, 0, &mut pieces);
            let flat: Vec<Geometry<f64>> = pieces.iter().flat_map(parts).collect();
            out(
                Geometry::GeometryCollection(GeometryCollection(flat)),
                &g.crs,
            )
        }),
    );
    // --- Generators ----------------------------------------------------------------------
    add(
        ST,
        "ST_GeneratePoints",
        func(|args| {
            let (a, n, seed) = match args {
                [a, n] => (a, int(n)?, 0x9E37_79B9_7F4A_7C15),
                [a, n, s] => (a, int(n)?, int(s)? as u64),
                _ => return None,
            };
            (0..=1_000_000).contains(&n).then_some(())?;
            let g = geom(a)?;
            let polys = MultiPolygon(polygons_of(&g.geometry));
            (!polys.0.is_empty()).then_some(())?;
            let r = polys.bounding_rect()?;
            let mut rng = Rng(seed.max(1));
            let mut pts = Vec::with_capacity(n as usize);
            let mut tries = 0usize;
            while pts.len() < n as usize && tries < 1000 * n as usize + 1000 {
                if crate::cancel::stopped() {
                    return None;
                }
                tries += 1;
                let p = Point::new(
                    r.min().x + rng.next_f64() * r.width(),
                    r.min().y + rng.next_f64() * r.height(),
                );
                if polys.contains(&p) {
                    pts.push(p);
                }
            }
            out(Geometry::MultiPoint(MultiPoint(pts)), &g.crs)
        }),
    );
    add(
        ST,
        "ST_GeometricMedian",
        func(|args| {
            let (a, tol, iter) = match args {
                [a] => (a, None, 10_000),
                [a, t] => (a, Some(num(t)?), 10_000),
                [a, t, i] | [a, t, i, _] => (a, Some(num(t)?), int(i)?),
                _ => return None,
            };
            let g = geom(a)?;
            let pts: Vec<Coord<f64>> = g.geometry.coords_iter().collect();
            let r = g.geometry.bounding_rect()?;
            let tol = tol.unwrap_or(1e-6 * r.width().max(r.height()).max(f64::MIN_POSITIVE));
            // A NaN or negative tolerance is never reached, so every iteration would run.
            if !(tol.is_finite() && tol >= 0.0) {
                return None;
            }
            let m = geometric_median(&pts, tol, iter.max(1) as usize)?;
            out(Geometry::Point(Point(m)), &g.crs)
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two points on the equator, as an encoded polyline without decimals.
    fn encoded(x0: f64, x1: f64) -> Option<String> {
        encode_polyline(&[Coord { x: x0, y: 0.0 }, Coord { x: x1, y: 0.0 }], 0)
    }

    #[test]
    fn a_polyline_of_coordinates_that_do_not_fit_is_none() {
        // The coordinate itself does not fit, before or after the decimals are counted in.
        for x in [1e300, -1e300, 2f64.powi(63), f64::INFINITY, f64::NAN] {
            assert_eq!(encoded(0.0, x), None, "{x}");
        }
        assert_eq!(
            encode_polyline(&[Coord { x: 1e15, y: 0.0 }], 5),
            None,
            "1e15 with 5 decimals"
        );
        // Each coordinate fits, and the step between them does not.
        assert_eq!(encoded(-6e18, 6e18), None);
        assert_eq!(encoded(6e18, -6e18), None);
    }

    #[test]
    fn a_polyline_whose_steps_do_not_fit_is_not_read() {
        // `encoded` writes a step for y and one for x per point: here the second x again.
        let step = encoded(0.0, 2f64.powi(62)).unwrap();
        let twice = format!("{step}{}", &step[2..]);
        assert!(decode_polyline(&step, 0).is_some());
        assert_eq!(decode_polyline(&twice, 0), None, "2^62 and 2^62 more");
        // A step of 65 bits: 12 characters that go on, and a last one with all five bits.
        let wide = format!("?{}^", "_".repeat(12));
        assert_eq!(decode_polyline(&wide, 0), None);
        let fits = format!("?{}N", "_".repeat(12));
        assert!(decode_polyline(&fits, 0).is_some());
    }

    #[test]
    fn a_polyline_of_the_largest_coordinates_that_fit_is_read_back() {
        for (x0, x1) in [(0.0, 9e18), (0.0, -(2f64.powi(63))), (4e18, -4e18)] {
            let read = decode_polyline(&encoded(x0, x1).unwrap(), 0).unwrap();
            assert_eq!(read.iter().map(|c| c.x).collect::<Vec<_>>(), [x0, x1]);
        }
    }
}
