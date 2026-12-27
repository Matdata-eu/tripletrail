//! `geo`'s boolean operations and buffers within the limits of a call (enterprise #288).
//!
//! `geo` hands them to a library that can't be stopped, and which keeps every place where two edges
//! cross. How many there are is known before: with few, or where the places fit in the memory of
//! the call, the library does the work at once, in about the time it took to count them. A union or
//! a buffer of many parts that overlap is made of smaller ones, so that what is inside is gone
//! early.

use crate::cancel::room;
use crate::postgis_processing::segments;
use crate::ticking::{fits, tick, tick_now, within_room};
use geo::kernels::{Kernel, RobustKernel};
use geo::orient::{Direction, Orient};
use geo::{
    BoundingRect, Coord, Geometry, GeometryCollection, Line, LineString, MultiLineString,
    MultiPoint, MultiPolygon, Orientation, Polygon, Rect,
};
use geo_overlay::{BooleanOps, Buffer};
use rstar::primitives::{GeomWithData, Rectangle};
use rstar::{AABB, RTree};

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
/// a union takes no more than this at once, or one for every other edge.
const FEW_IN_UNION: usize = 1 << 14;
/// The library makes a buffer at once when so many parts of it for each segment are near each
/// other, up to a second or two of work: made of smaller ones it takes far longer, and has more
/// corners.
const NEAR_IN_BUFFER: usize = 64;
const MOST_IN_BUFFER: usize = 1 << 24;
/// The same for one of the parts that a buffer is made of: smaller parts are quicker where many
/// lines are near each other, and larger ones where few are.
const NEAR_IN_PART: usize = 12;
const FEW_IN_PART: usize = 256;
/// The memory they take: most parts that are near each other don't cross.
const NEAR_BYTES: usize = 64;
/// The memory for the buffer of one segment, which has two sides, and for the arc around a point: a
/// corner has as much of it as the line turns there.
const BUFFERED_BYTES: usize = 4 * EDGE_BYTES;
const ARC_BYTES: f64 = (16 * EDGE_BYTES) as f64;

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

/// So many boxes, one after the other, are looked at as one: edges that follow each other are near
/// each other.
const RUN: usize = 16;

/// Whether at most `few` pairs of `boxes` that meet are `near`, found from runs of boxes: exact, and
/// quick for the edges of ordinary shapes. `None` when it takes too long, as many runs meet while
/// their boxes don't.
pub(crate) fn few_in_runs(
    boxes: &[Rect<f64>],
    few: usize,
    near: &mut impl FnMut(usize, usize) -> bool,
) -> Option<bool> {
    let meet = |a: &Rect<f64>, b: &Rect<f64>| {
        (a.min().x <= b.max().x)
            & (a.max().x >= b.min().x)
            & (a.min().y <= b.max().y)
            & (a.max().y >= b.min().y)
    };
    // Where each run starts, and the box around it. The next ring is somewhere else.
    let mut starts = Vec::with_capacity(boxes.len() / RUN + 2);
    let mut runs: Vec<Rect<f64>> = Vec::with_capacity(boxes.len() / RUN + 1);
    for (i, b) in boxes.iter().enumerate() {
        match runs.last_mut() {
            Some(all) if i - starts[starts.len() - 1] < RUN && meet(&boxes[i - 1], b) => {
                let (low, high) = (all.min(), all.max());
                *all = Rect::new(
                    (low.x.min(b.min().x), low.y.min(b.min().y)),
                    (high.x.max(b.max().x), high.y.max(b.max().y)),
                );
            }
            _ => {
                starts.push(i);
                runs.push(*b);
            }
        }
    }
    starts.push(boxes.len());
    let of = |run: usize| starts[run]..starts[run + 1];
    let mut left = (64 * boxes.len()).max(1 << 20) + 16 * few;
    let mut found = 0;
    let tree = tree(&runs);
    let mut ours = Vec::with_capacity(RUN);
    for (r, run) in runs.iter().enumerate() {
        for other in tree.locate_in_envelope_intersecting(envelope(run)) {
            tick();
            let other = other.data;
            if other < r {
                continue;
            }
            ours.clear();
            ours.extend(of(r).filter(|i| meet(&boxes[*i], &runs[other])));
            let mut looked = 2 * RUN;
            for b in of(other).filter(|b| meet(&boxes[*b], run)) {
                looked += ours.len();
                found += ours
                    .iter()
                    .filter(|&&a| a < b || other != r)
                    .filter(|&&a| a != b && meet(&boxes[a], &boxes[b]) && near(a, b))
                    .count();
            }
            if found > few {
                return Some(false);
            }
            left = left.checked_sub(looked)?;
        }
    }
    Some(true)
}

/// Whether at most `few` pairs of `edges`, whose boxes are `boxes`, are `near`: counted, or guessed
/// from some of the edges when that takes too long. The same edges always give the same answer.
fn few_pairs(boxes: &[Rect<f64>], few: usize, mut near: impl FnMut(usize, usize) -> bool) -> bool {
    let n = boxes.len();
    if n.saturating_mul(n) / 2 <= few {
        return true;
    }
    if let Some(is_few) = few_in_runs(boxes, few, &mut near) {
        return is_few;
    }
    let tree = tree(boxes);
    // Any edge that is in many pairs is found from the other edges of those pairs too, so a part
    // of the edges, spread over all of them, tells enough.
    let part = (n / 512).clamp(1, 64) as u64;
    let mut found = 0_usize;
    let spread = |i: usize| (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
    for i in (0..n).filter(|i| spread(*i).is_multiple_of(part)) {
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

pub(crate) type Boxes = RTree<GeomWithData<Rectangle<[f64; 2]>, usize>>;

fn envelope(b: &Rect<f64>) -> AABB<[f64; 2]> {
    AABB::from_corners(b.min().into(), b.max().into())
}

pub(crate) fn tree(boxes: &[Rect<f64>]) -> Boxes {
    let leaf =
        |(i, b): (usize, &Rect<f64>)| GeomWithData::new(Rectangle::from_aabb(envelope(b)), i);
    RTree::bulk_load(boxes.iter().enumerate().map(leaf).collect())
}

/// Whether two edges meet elsewhere than at an end that both have. The library cuts neither of them
/// there, however many edges come together in one corner.
fn cross(a: &Line<f64>, b: &Line<f64>) -> bool {
    if a.end == b.start || a.start == b.end || a.start == b.start || a.end == b.end {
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
    let few = FEW_IN_UNION.max(all.len() / 2);
    let is_few = few_pairs(&boxes, few, |i, j| cross(&all[i], &all[j]));
    if is_few {
        fits(all.len() * EDGE_BYTES + few * CROSSING_BYTES);
    } else if polygons.len() < 2 {
        check(&all);
    }
    if is_few || polygons.len() < 2 {
        return geo_overlay::unary_union(&polygons);
    }
    // Two halves, side by side along the longer side of the whole.
    let second = split_off_half(&mut polygons);
    overlay(Overlay::Union, &union_of(polygons), &union_of(second))
}

/// `g.buffer(r)`.
#[expect(
    clippy::disallowed_methods,
    reason = "with few segments near each other"
)]
pub(crate) fn buffer(g: &Geometry<f64>, r: f64) -> MultiPolygon<f64> {
    let mut points = Vec::new();
    add_points(g, &mut points);
    let boxes = boxes_around(g, &points, r.abs());
    let arcs = (turns(g) + 2.0 * points.len() as f64) * ARC_BYTES;
    fits(boxes.len() * BUFFERED_BYTES + arcs as usize);
    if r == 0.0 || !r.is_finite() {
        return g.buffer(r);
    }
    // Where many of them cross it takes far more memory than in parts.
    // Each part of a buffer has an arc of some twenty edges at every end.
    let few = (NEAR_IN_BUFFER * boxes.len()).clamp(FEW_BYTES / CROSSING_BYTES, MOST_IN_BUFFER);
    let few = few.min(room() / NEAR_BYTES);
    if few_pairs(&boxes, few, |_, _| true)
        && let Some(whole) = within_room(|| g.buffer(r))
    {
        return whole;
    }
    let polygons = crate::postgis_processing::polygons_of(g);
    if r < 0.0 && polygons.len() > 1 {
        // Each on its own: the border of one takes nothing from another that it lies in.
        let smaller = polygons
            .into_iter()
            .flat_map(|p| buffer(&Geometry::Polygon(p), r).0);
        return dissolve(&smaller.collect::<Vec<_>>());
    }
    let mut lines: Vec<LineString<f64>> = Vec::new();
    for p in &polygons {
        lines.push(p.exterior().clone());
        lines.extend(p.interiors().iter().cloned());
    }
    if r > 0.0 {
        add_lines(g, &mut lines);
        lines.extend(points.iter().map(|p| LineString(vec![p.0])));
    }
    let mut pieces = Vec::new();
    for l in &lines {
        add_pieces(&l.0, r.abs(), &mut pieces);
    }
    drop(lines);
    let mut parts = Vec::new();
    in_parts(pieces, r.abs(), &mut parts);
    if r > 0.0 {
        parts.extend(polygons);
        dissolve(&parts)
    } else {
        overlay(Overlay::Difference, &dissolve(&polygons), &dissolve(&parts))
    }
}

/// The boxes of the buffers of the segments and points of `g`.
fn boxes_around(g: &Geometry<f64>, points: &[geo::Point<f64>], r: f64) -> Vec<Rect<f64>> {
    let by = Coord { x: r, y: r };
    let wider = |b: Rect<f64>| Rect::new(b.min() - by, b.max() + by);
    let lines = segments(g).into_iter().map(|s| s.bounding_rect());
    let points = points.iter().map(BoundingRect::bounding_rect);
    lines.chain(points).map(wider).collect()
}

/// Adds the buffers by `r` of `pieces` of lines, some of a single point, to `parts`: of as many at
/// once as have few others near them and fit in the memory. Those that lie together go together,
/// so that few edges of one part cross those of another.
#[expect(clippy::disallowed_methods, reason = "with few pieces near each other")]
fn in_parts(mut pieces: Vec<LineString<f64>>, r: f64, parts: &mut Vec<Polygon<f64>>) {
    tick_now();
    let (points, lines): (Vec<_>, Vec<_>) = pieces.iter().cloned().partition(|l| l.0.len() == 1);
    let points: Vec<_> = points.iter().map(|l| geo::Point(l.0[0])).collect();
    let g = match (points.is_empty(), lines.is_empty()) {
        (true, true) => return,
        (true, false) => Geometry::MultiLineString(MultiLineString(lines)),
        (false, true) => Geometry::MultiPoint(MultiPoint(points.clone())),
        (false, false) => Geometry::GeometryCollection(GeometryCollection(vec![
            Geometry::MultiLineString(MultiLineString(lines)),
            Geometry::MultiPoint(MultiPoint(points.clone())),
        ])),
    };
    if pieces.len() == 1 {
        parts.extend(g.buffer(r).0);
        return;
    }
    let boxes = boxes_around(&g, &points, r);
    let few = (NEAR_IN_PART * boxes.len()).max(FEW_IN_PART);
    if few_pairs(&boxes, few.min(room() / NEAR_BYTES), |_, _| true)
        && let Some(whole) = within_room(|| g.buffer(r))
    {
        parts.extend(whole.0);
        return;
    }
    drop((g, boxes));
    let second = split_off_half(&mut pieces);
    in_parts(pieces, r, parts);
    in_parts(second, r, parts);
}

/// Takes the half of `parts` that lies furthest along the longer side of the place they are in.
fn split_off_half<T: BoundingRect<f64>>(parts: &mut Vec<T>) -> Vec<T> {
    let center = |p: &T| {
        let b: Option<Rect<f64>> = p.bounding_rect().into();
        b.map_or_else(Coord::default, |r| r.center())
    };
    let extent = MultiPoint::from_iter(parts.iter().map(|p| geo::Point(center(p)))).bounding_rect();
    if extent.is_some_and(|r| r.width() >= r.height()) {
        parts.sort_by(|a, b| center(a).x.total_cmp(&center(b).x));
    } else {
        parts.sort_by(|a, b| center(a).y.total_cmp(&center(b).y));
    }
    parts.split_off(parts.len() / 2)
}

/// How much the lines and rings of `g` turn at their corners, in half circles.
fn turns(g: &Geometry<f64>) -> f64 {
    let mut turns = 0.0;
    crate::postgis_processing::each_line(g, &mut |l| {
        for c in l.0.windows(3) {
            let (a, b) = (c[1] - c[0], c[2] - c[1]);
            turns += (a.x * b.y - a.y * b.x).atan2(a.x * b.x + a.y * b.y).abs();
        }
        turns += 2.0 * std::f64::consts::PI;
    });
    turns / std::f64::consts::PI
}

/// A long line is cut in pieces of so many segments, or more when few of them are near each other.
const PIECE: usize = 16;
const LONG_PIECE: usize = 1 << 10;

/// Adds the pieces of a line.
fn add_pieces(line: &[Coord<f64>], r: f64, pieces: &mut Vec<LineString<f64>>) {
    let n = line.len().saturating_sub(1);
    let by = Coord { x: r, y: r };
    let near = |line: &[Coord<f64>]| {
        let boxes: Vec<Rect<f64>> = line
            .windows(2)
            .map(|s| Line::new(s[0], s[1]).bounding_rect())
            .map(|b| Rect::new(b.min() - by, b.max() + by))
            .collect();
        few_pairs(&boxes, 8 * boxes.len(), |_, _| true)
    };
    if n <= PIECE || (n <= LONG_PIECE && near(line)) {
        tick_now();
        if !line.is_empty() {
            pieces.push(LineString(line.to_vec()));
        }
        return;
    }
    let middle = (n / 2).next_multiple_of(PIECE).min(n - 1);
    add_pieces(&line[..=middle], r, pieces);
    add_pieces(&line[middle..], r, pieces);
}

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
    use geo::Area;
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

    /// A closed line with `n` corners that goes round and to and fro, as a coast does.
    fn coast(n: u32) -> Vec<Coord<f64>> {
        let at = |i: u32| {
            let turn = f64::from(i % n) / f64::from(n) * std::f64::consts::TAU;
            let r = 1000.0 + 40.0 * (turn * 90.0).sin() + f64::from(i % n * 7919 % 13) * 0.05;
            Coord {
                x: r * turn.cos(),
                y: r * turn.sin(),
            }
        };
        (0..=n).map(at).collect()
    }

    /// `n` thin triangles around the corner that they have in common.
    fn around_a_corner(n: u32) -> Vec<Polygon<f64>> {
        let at = |i: f64| {
            let turn = i / f64::from(n) * std::f64::consts::TAU;
            (1000.0 * turn.cos(), 1000.0 * turn.sin())
        };
        (0..n)
            .map(|i| vec![(0.0, 0.0), at(f64::from(i)), at(f64::from(i) + 0.4)])
            .map(|ring| Polygon::new(LineString::from(ring), vec![]))
            .collect()
    }

    /// Areas with a corner in common, and no more, are all parts of their union.
    #[test]
    fn areas_around_a_corner_stay_apart() {
        for n in [400, 800] {
            let all = Geometry::MultiPolygon(MultiPolygon(around_a_corner(n)));
            let one = crate::setops::unary_union(&all);
            let Geometry::MultiPolygon(parts) = &one else {
                panic!("one area of {n}");
            };
            assert_eq!(parts.0.len(), n as usize);
            assert!(crate::valid::is_valid(&one), "{n}");
            let (area, whole) = (one.unsigned_area(), all.unsigned_area());
            assert!((area - whole).abs() < 1e-6 * whole, "{area} {whole}");
        }
        // However many there are, that is no reason to make the union of smaller ones.
        let edges = edges(around_a_corner(8_000).iter());
        let boxes: Vec<_> = edges.iter().map(BoundingRect::bounding_rect).collect();
        assert!(few_pairs(&boxes, 0, |i, j| cross(&edges[i], &edges[j])));
    }

    /// The count from runs is the count of the pairs (#2442).
    #[test]
    fn pairs_are_counted_from_runs() {
        let mut edges: Vec<Line<f64>> = LineString(coast(900)).lines().collect();
        edges.extend(LineString(coast(700)).lines());
        let boxes: Vec<_> = edges.iter().map(BoundingRect::bounding_rect).collect();
        let mut near = |i: usize, j: usize| cross(&edges[i], &edges[j]);
        let pairs = (0..edges.len())
            .flat_map(|i| (0..i).map(move |j| (i, j)))
            .filter(|(i, j)| near(*i, *j))
            .count();
        assert!(pairs > 100, "{pairs}");
        assert_eq!(few_in_runs(&boxes, pairs, &mut near), Some(true));
        assert_eq!(few_in_runs(&boxes, pairs - 1, &mut near), Some(false));
    }

    /// A detailed shape is not made of pieces, which takes far longer and has more corners (#2442).
    #[test]
    #[expect(clippy::disallowed_methods, reason = "what `geo` answers")]
    fn a_detailed_shape_is_done_at_once() {
        let g = Geometry::Polygon(Polygon::new(LineString(coast(20_000)), vec![]));
        for r in [2.0, -2.0] {
            assert_eq!(buffer(&g, r), g.buffer(r));
        }
        let parts: Vec<_> = (0..3)
            .map(|i| coast(8_000 + i).into())
            .map(|r| Polygon::new(r, vec![]).orient(Direction::Default))
            .collect();
        assert_eq!(dissolve(&parts), geo_overlay::unary_union(&parts));
    }
}
