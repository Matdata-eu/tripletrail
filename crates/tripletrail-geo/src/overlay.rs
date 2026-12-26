//! `geo`'s boolean operations and buffers within the limits of a call (enterprise #288).
//!
//! `geo` hands them to a library that can't be stopped, and which keeps every place where two edges
//! cross. How many there are is known before: with few, or where the places fit in the memory of
//! the call, the library does the work at once, in about the time it took to count them. A union or
//! a buffer of many parts that overlap is made of smaller ones, so that what is inside is gone
//! early.

use crate::postgis_processing::segments;
use crate::ticking::{fits, tick, tick_now};
use geo::kernels::{Kernel, RobustKernel};
use geo::orient::{Direction, Orient};
use geo::{
    BooleanOps, BoundingRect, Buffer, Coord, Geometry, Line, LineString, MultiLineString,
    MultiPoint, MultiPolygon, Orientation, Polygon, Rect,
};
use rstar::primitives::{GeomWithData, Rectangle};
use rstar::{AABB, RTree};
use std::hash::{BuildHasher, RandomState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Overlay {
    Intersection,
    Union,
    Difference,
    SymDifference,
}

/// The memory a crossing takes in the library: 16 million of them took 4 GB.
const CROSSING_BYTES: usize = 256;
/// Crossings that take no more are no matter: less than half a second.
const FEW_BYTES: usize = 64 << 20;
/// The memory an edge takes there.
pub(crate) const EDGE_BYTES: usize = 160;
/// Many areas over nearly the same place take the library far longer than their crossings say, so
/// a union takes no more than this at once.
const FEW_IN_UNION: usize = 1 << 14;
/// The memory for the buffer of one segment: sixteen corners.
const BUFFERED_BYTES: usize = 16 * EDGE_BYTES;

/// `a op b`, each of polygons that do not overlap one another.
#[expect(clippy::disallowed_methods, reason = "after counting the crossings")]
pub(crate) fn overlay(
    op: Overlay,
    a: &MultiPolygon<f64>,
    b: &MultiPolygon<f64>,
) -> MultiPolygon<f64> {
    check(&edges(a.0.iter().chain(&b.0)));
    match op {
        Overlay::Intersection => a.intersection(b),
        Overlay::Union => a.union(b),
        Overlay::Difference => a.difference(b),
        Overlay::SymDifference => a.xor(b),
    }
}

/// `lines` cut to the inside of `area`, or to its outside.
#[expect(clippy::disallowed_methods, reason = "after counting the crossings")]
pub(crate) fn clip_lines(
    area: &MultiPolygon<f64>,
    lines: &MultiLineString<f64>,
    outside: bool,
) -> MultiLineString<f64> {
    let mut all = edges(area.0.iter());
    all.extend(lines.0.iter().flat_map(LineString::lines));
    check(&all);
    area.clip(lines, outside)
}

pub(crate) fn edges<'a>(polygons: impl Iterator<Item = &'a Polygon<f64>>) -> Vec<Line<f64>> {
    polygons
        .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
        .flat_map(LineString::lines)
        .collect()
}

/// At least as many as the pairs of `boxes` that meet, found quickly: the boxes are counted in the
/// cells of a grid. Stops counting past `few`.
fn pairs_at_most(boxes: &[Rect<f64>], few: usize) -> usize {
    let n = boxes.len();
    if n * n / 2 <= few {
        return n * n / 2;
    }
    let Some(all) = MultiPoint::from_iter(
        boxes
            .iter()
            .flat_map(|b| [geo::Point(b.min()), geo::Point(b.max())]),
    )
    .bounding_rect() else {
        return 0;
    };
    let side = (n as f64).sqrt().ceil().min(512.0);
    let cell = |c: Coord<f64>| {
        let at = |v: f64, low: f64, size: f64| {
            if size > 0.0 {
                ((v - low) / size * side).clamp(0.0, side - 1.0) as usize
            } else {
                0
            }
        };
        (
            at(c.x, all.min().x, all.width()),
            at(c.y, all.min().y, all.height()),
        )
    };
    let side = side as usize;
    let mut counts = vec![0_usize; side * side];
    let mut pairs = 0_usize;
    for b in boxes {
        let ((x0, y0), (x1, y1)) = (cell(b.min()), cell(b.max()));
        for y in y0..=y1 {
            for count in &mut counts[y * side + x0..=y * side + x1] {
                tick();
                pairs = pairs.saturating_add(*count);
                *count += 1;
            }
        }
        if pairs > few {
            break;
        }
    }
    pairs
}

/// Whether at most `few` pairs of `edges`, whose boxes are `boxes`, are `near`: by a count that is
/// quick and may be too high, else by one of some of the edges.
fn few_pairs(boxes: &[Rect<f64>], few: usize, near: impl Fn(usize, usize) -> bool) -> bool {
    if pairs_at_most(boxes, few) <= few {
        return true;
    }
    let tree = tree(boxes);
    // Any edge that is in many pairs is found from the other edges of those pairs too, so a part
    // of the edges, another one each time, tells enough.
    let part = (boxes.len() / 512).clamp(1, 64) as u64;
    let mut found = 0_usize;
    let random = RandomState::new();
    for i in (0..boxes.len()).filter(|i| random.hash_one(i).is_multiple_of(part)) {
        for other in tree.locate_in_envelope_intersecting(envelope(&boxes[i])) {
            tick();
            if other.data != i && near(i, other.data) {
                found += 1;
                if found * part as usize / 2 > few {
                    return false;
                }
            }
        }
    }
    true
}

type Boxes = RTree<GeomWithData<Rectangle<[f64; 2]>, usize>>;

fn envelope(b: &Rect<f64>) -> AABB<[f64; 2]> {
    AABB::from_corners(b.min().into(), b.max().into())
}

fn tree(boxes: &[Rect<f64>]) -> Boxes {
    let leaf =
        |(i, b): (usize, &Rect<f64>)| GeomWithData::new(Rectangle::from_aabb(envelope(b)), i);
    RTree::bulk_load(boxes.iter().enumerate().map(leaf).collect())
}

/// Whether two edges meet elsewhere than where one follows the other.
fn cross(a: &Line<f64>, b: &Line<f64>) -> bool {
    if a.end == b.start || a.start == b.end {
        return false;
    }
    let side = |l: &Line<f64>, c: Coord<f64>| RobustKernel::orient2d(l.start, l.end, c);
    let apart = |p: Orientation, q: Orientation| p == q && p != Orientation::Collinear;
    !apart(side(a, b.start), side(a, b.end)) && !apart(side(b, a.start), side(b, a.end))
}

/// Stops the call when the places where `edges` cross don't fit in its memory.
pub(crate) fn check(edges: &[Line<f64>]) {
    crossings_fit(edges, EDGE_BYTES, CROSSING_BYTES);
}

/// [`check`] where an edge takes `edge` bytes and a crossing `crossing`. `true` when there are so
/// few that they are no matter.
pub(crate) fn crossings_fit(edges: &[Line<f64>], edge: usize, crossing: usize) -> bool {
    tick_now();
    fits(edges.len() * edge);
    let boxes: Vec<Rect<f64>> = edges.iter().map(BoundingRect::bounding_rect).collect();
    let few = FEW_BYTES / crossing;
    if few_pairs(&boxes, few, |i, j| cross(&edges[i], &edges[j])) {
        return true;
    }
    let tree = tree(&boxes);
    let mut crossings = 0_usize;
    for (i, a) in edges.iter().enumerate() {
        for found in tree.locate_in_envelope_intersecting(envelope(&boxes[i])) {
            tick();
            // Each pair once.
            if found.data > i && cross(a, &edges[found.data]) {
                crossings += 1;
                if crossings.is_multiple_of(1 << 12) {
                    fits(crossings * crossing);
                }
            }
        }
    }
    fits(crossings * crossing);
    false
}

/// The union of any number of polygons. `geo`'s `unary_union` counts how often rings wind around a
/// place, in the direction of the first ring: a polygon drawn the other way is taken off, and a
/// hole drawn as its outer ring is filled (#2310). So every outer ring is brought to one direction
/// and every hole to the other; what a ring means does not depend on how it is drawn.
pub(crate) fn dissolve(polygons: &[Polygon<f64>]) -> MultiPolygon<f64> {
    union_of(
        polygons
            .iter()
            .map(|p| p.orient(Direction::Default))
            .collect(),
    )
}

/// The union of polygons whose rings have their directions.
#[expect(
    clippy::disallowed_methods,
    reason = "with every ring in its direction, after counting the crossings"
)]
fn union_of(mut polygons: Vec<Polygon<f64>>) -> MultiPolygon<f64> {
    let all = edges(polygons.iter());
    let boxes: Vec<Rect<f64>> = all.iter().map(BoundingRect::bounding_rect).collect();
    if polygons.len() < 2 || few_pairs(&boxes, FEW_IN_UNION, |i, j| cross(&all[i], &all[j])) {
        check(&all);
        return geo::algorithm::unary_union(&polygons);
    }
    // Two halves, side by side along the longer side of the whole.
    let center = |p: &Polygon<f64>| {
        p.bounding_rect()
            .map_or_else(Coord::default, |r| r.center())
    };
    let extent =
        MultiPoint::from_iter(polygons.iter().map(|p| geo::Point(center(p)))).bounding_rect();
    if extent.is_some_and(|r| r.width() >= r.height()) {
        polygons.sort_by(|a, b| center(a).x.total_cmp(&center(b).x));
    } else {
        polygons.sort_by(|a, b| center(a).y.total_cmp(&center(b).y));
    }
    let second = polygons.split_off(polygons.len() / 2);
    overlay(Overlay::Union, &union_of(polygons), &union_of(second))
}

/// `g.buffer(r)`.
#[expect(
    clippy::disallowed_methods,
    reason = "with few segments near each other"
)]
pub(crate) fn buffer(g: &Geometry<f64>, r: f64) -> MultiPolygon<f64> {
    let by = Coord {
        x: r.abs(),
        y: r.abs(),
    };
    let wider = |b: Rect<f64>| Rect::new(b.min() - by, b.max() + by);
    let mut boxes: Vec<Rect<f64>> = segments(g)
        .iter()
        .map(|s| wider(s.bounding_rect()))
        .collect();
    let mut points = Vec::new();
    add_points(g, &mut points);
    boxes.extend(points.iter().map(|p| wider(p.bounding_rect())));
    fits(boxes.len() * BUFFERED_BYTES);
    // Each part of a buffer has an arc of some twenty edges at every end.
    if r == 0.0 || !r.is_finite() || few_pairs(&boxes, FEW_BYTES / CROSSING_BYTES, |_, _| true) {
        return g.buffer(r);
    }
    let mut areas = Vec::new();
    let mut parts = Vec::new();
    let mut around = |lines: &[LineString<f64>]| {
        for l in lines {
            for piece in
                l.0.chunks(PIECE)
                    .enumerate()
                    .map(|(i, _)| &l.0[i * PIECE..((i + 1) * PIECE + 1).min(l.0.len())])
            {
                tick_now();
                parts.extend(LineString(piece.to_vec()).buffer(r.abs()).0);
            }
        }
    };
    let polygons = crate::postgis_processing::polygons_of(g);
    for p in &polygons {
        around(std::slice::from_ref(p.exterior()));
        around(p.interiors());
    }
    areas.extend(polygons);
    if r > 0.0 {
        let mut lines = Vec::new();
        add_lines(g, &mut lines);
        around(&lines);
        for piece in points.chunks(PIECE) {
            tick_now();
            parts.extend(MultiPoint(piece.to_vec()).buffer(r).0);
        }
        parts.append(&mut areas);
        dissolve(&parts)
    } else {
        overlay(Overlay::Difference, &dissolve(&areas), &dissolve(&parts))
    }
}

/// A buffer of many lines or points is made of buffers of so many segments or points.
const PIECE: usize = 16;

fn add_points(g: &Geometry<f64>, out: &mut Vec<geo::Point<f64>>) {
    match g {
        Geometry::Point(p) => out.push(*p),
        Geometry::MultiPoint(m) => out.extend(&m.0),
        Geometry::GeometryCollection(c) => c.0.iter().for_each(|g| add_points(g, out)),
        _ => {}
    }
}

fn add_lines(g: &Geometry<f64>, out: &mut Vec<LineString<f64>>) {
    match g {
        Geometry::Line(l) => out.push(LineString(vec![l.start, l.end])),
        Geometry::LineString(l) => out.push(l.clone()),
        Geometry::MultiLineString(MultiLineString(m)) => out.extend(m.iter().cloned()),
        Geometry::GeometryCollection(c) => c.0.iter().for_each(|g| add_lines(g, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cancel::{Budget, Control};
    use std::sync::Arc;

    /// Whether the sides of thin triangles, `n` lying and `n` standing ones that cross or, with
    /// `apart`, are far from each other, may go on to the library with 200 MB.
    fn may_go_on(n: usize, apart: bool) -> bool {
        let triangle = |i: usize, standing: bool| {
            let at = i as f64;
            let corners = [(0.0, at), (n as f64, at), (0.0, at + 0.5)].map(|(x, y)| {
                let x = if apart { x / 1e6 + at } else { x };
                if standing { (y, x) } else { (x, y) }
            });
            Polygon::new(LineString::from(corners.to_vec()), vec![])
        };
        let all: Vec<_> = (0..n)
            .flat_map(|i| [triangle(i, false), triangle(i, true)])
            .collect();
        let budget = Budget::new(200_000_000);
        let control = Control::new(Arc::new(|| false)).with_budget(budget);
        crate::limited(control, || check(&edges(all.iter()))).is_some()
    }

    #[test]
    fn crossings_are_counted_before() {
        assert!(may_go_on(1_500, true));
        assert!(may_go_on(100, false));
        for _ in 0..5 {
            assert!(!may_go_on(1_500, false));
        }
    }
}
