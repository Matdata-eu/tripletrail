//! Whether areas are valid, by an index of all their edges: `geo` compares every edge of a ring
//! with every other one, and every area with every other one (#2443).
//!
//! The rules and their names are `geo`'s. A ring that goes back along itself is invalid here too,
//! as in PostGIS.

use crate::fast::{Position, Prepared};
use crate::segments::{Segments, key};
use geo::algorithm::validation::{
    CoordIndex, GeometryIndex, InvalidGeometry, InvalidGeometryCollection, InvalidMultiPolygon,
    InvalidPolygon, RingRole,
};
use geo::coordinate_position::CoordPos;
use geo::dimensions::Dimensions;
use geo::kernels::{Kernel, Orientation, RobustKernel};
use geo::line_intersection::LineIntersection;
use geo::{
    BoundingRect, Coord, Geometry, Intersects, Line, LineString, MultiPolygon, Polygon, Rect,
};
use rstar::primitives::{GeomWithData, Rectangle};
use rstar::{AABB, RTree};

/// Whether `g` is valid.
pub(crate) fn is_valid(g: &Geometry<f64>) -> bool {
    first_error(g).is_none()
}

/// The first thing that is wrong with `g`.
pub(crate) fn first_error(g: &Geometry<f64>) -> Option<InvalidGeometry> {
    use geo::Validation;
    match g {
        Geometry::Polygon(p) => {
            let (_, e) = polygon_error(&[p])?;
            Some(InvalidGeometry::InvalidPolygon(e))
        }
        Geometry::MultiPolygon(m) => {
            multi_polygon_error(m).map(InvalidGeometry::InvalidMultiPolygon)
        }
        Geometry::GeometryCollection(c) => c.0.iter().enumerate().find_map(|(i, g)| {
            let e = Box::new(first_error(g)?);
            Some(InvalidGeometry::InvalidGeometryCollection(
                InvalidGeometryCollection::InvalidGeometry(GeometryIndex(i), e),
            ))
        }),
        _ => g.check_validation().err(),
    }
}

/// A ring without repeated points.
struct Ring {
    polygon: usize,
    role: RingRole,
    line: LineString<f64>,
    /// The number of its first edge.
    first: usize,
    bounds: Rect<f64>,
}

/// The polygon and the error, for areas of which each is looked at alone.
fn polygon_error(polygons: &[&Polygon<f64>]) -> Option<(usize, InvalidPolygon)> {
    match error(polygons)? {
        Error::Polygon(i, e) => Some((i, e)),
        Error::Pair(..) => None,
    }
}

fn multi_polygon_error(m: &MultiPolygon<f64>) -> Option<InvalidMultiPolygon> {
    let polygons: Vec<&Polygon<f64>> = m.0.iter().collect();
    Some(match error(&polygons)? {
        Error::Polygon(i, e) => InvalidMultiPolygon::InvalidPolygon(GeometryIndex(i), e),
        Error::Pair(i, j, on_a_line) => {
            let (i, j) = (GeometryIndex(i), GeometryIndex(j));
            if on_a_line {
                InvalidMultiPolygon::ElementsTouchOnALine(i, j)
            } else {
                InvalidMultiPolygon::ElementsOverlaps(i, j)
            }
        }
    })
}

/// Whether polygons of `m`, each valid, share an edge or overlap.
pub(crate) fn parts_meet(m: &MultiPolygon<f64>) -> bool {
    // Most have parts that lie apart, which a look at their boxes and at a few edges tells.
    let boxed = |p| Some((BoundingRect::<f64>::bounding_rect(p)?, p));
    let mut parts: Vec<(Rect<f64>, &Polygon<f64>)> = m.0.iter().filter_map(boxed).collect();
    parts.sort_by(|(a, _), (b, _)| a.min().x.total_cmp(&b.min().x));
    let near = parts.iter().enumerate().any(|(i, a)| {
        let beside = parts[i + 1..].iter();
        beside
            .inspect(|_| crate::ticking::tick())
            .take_while(|(b, _)| b.min().x <= a.0.max().x)
            .any(|b| can_meet(a, b))
    });
    near && matches!(
        multi_polygon_error(m),
        Some(
            InvalidMultiPolygon::ElementsTouchOnALine(..)
                | InvalidMultiPolygon::ElementsOverlaps(..)
        )
    )
}

/// `false` when two polygons with these boxes have no place in common.
fn can_meet(
    (of_a, a): &(Rect<f64>, &Polygon<f64>),
    (of_b, b): &(Rect<f64>, &Polygon<f64>),
) -> bool {
    /// So many pairs of edges are looked at one by one.
    const FEW: usize = 1 << 12;
    if !of_a.intersects(of_b) {
        return false;
    }
    let (p, q) = ((of_a.min(), of_a.max()), (of_b.min(), of_b.max()));
    let common = Rect::new(
        (p.0.x.max(q.0.x), p.0.y.max(q.0.y)),
        (p.1.x.min(q.1.x), p.1.y.min(q.1.y)),
    );
    // The edges of both can only meet where the boxes do.
    let edges = |p: &Polygon<f64>| -> Vec<(Rect<f64>, Line<f64>)> {
        crate::ticking::tick_over(p.exterior().0.len());
        let rings = std::iter::once(p.exterior()).chain(p.interiors());
        let boxed = |l: Line<f64>| (Rect::new(l.start, l.end), l);
        let edges = rings.flat_map(|r| r.lines().map(boxed));
        edges.filter(|(e, _)| e.intersects(&common)).collect()
    };
    let (ea, eb) = (edges(a), edges(b));
    if ea.len().saturating_mul(eb.len()) > FEW
        || ea.iter().any(|x| {
            eb.iter()
                .any(|y| x.0.intersects(&y.0) && x.1.intersects(&y.1))
        })
    {
        return true;
    }
    // Their edges don't meet: one of them lies in the other, or they have nothing in common.
    let inside = |inner: &Polygon<f64>, outer: &Polygon<f64>| {
        let first = inner.exterior().0.first();
        first.is_some_and(|c| {
            use geo::coordinate_position::CoordinatePosition;
            common.intersects(c) && outer.coordinate_position(c) != CoordPos::Outside
        })
    };
    inside(a, b) || inside(b, a)
}

enum Error {
    Polygon(usize, InvalidPolygon),
    /// Two polygons that share more than points; whether that is only a line.
    Pair(usize, usize, bool),
}

/// What two rings, or one, do that they may not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    Itself(usize),
    Rings(usize, usize),
    Polygons(usize, usize),
}

/// The first error of polygons that are the parts of one geometry.
fn error(polygons: &[&Polygon<f64>]) -> Option<Error> {
    let mut rings: Vec<Ring> = Vec::new();
    let mut edges = 0;
    let mut few = None;
    let mut not_finite = None;
    for (polygon, p) in polygons.iter().enumerate() {
        if p.exterior().0.is_empty() {
            continue;
        }
        for (i, r) in std::iter::once(p.exterior())
            .chain(p.interiors())
            .enumerate()
        {
            let role = i
                .checked_sub(1)
                .map_or(RingRole::Exterior, RingRole::Interior);
            if let Some(at) =
                r.0.iter()
                    .position(|c| !(c.x.is_finite() && c.y.is_finite()))
            {
                let e = InvalidPolygon::NonFiniteCoord(role, CoordIndex(at));
                not_finite.get_or_insert(Error::Polygon(polygon, e));
                continue;
            }
            let mut line = r.clone();
            line.0.dedup();
            let Some(bounds) = line.bounding_rect() else {
                continue;
            };
            if line.0.len() < 4 {
                few.get_or_insert((polygon, role));
                continue;
            }
            let first = edges;
            edges += line.0.len() - 1;
            rings.push(Ring {
                polygon,
                role,
                line,
                first,
                bounds,
            });
        }
    }
    if not_finite.is_some() {
        return not_finite;
    }
    let first = Edges::new(&rings).first_fault();
    // In `geo`'s order: a ring with too few points comes before the later rings.
    if let Some((polygon, role)) = few {
        let place = |polygon: usize, role: RingRole| match role {
            RingRole::Exterior => (polygon, 0),
            RingRole::Interior(i) => (polygon, i + 1),
        };
        let before = first.is_some_and(|(f, _)| match f {
            Fault::Itself(r) => place(rings[r].polygon, rings[r].role) < place(polygon, role),
            Fault::Rings(r, _) => rings[r].polygon < polygon,
            Fault::Polygons(p, _) => p < polygon,
        });
        if !before {
            return Some(Error::Polygon(
                polygon,
                InvalidPolygon::TooFewPointsInRing(role),
            ));
        }
    }
    let (fault, on_a_line) = first?;
    Some(match fault {
        Fault::Itself(r) => Error::Polygon(
            rings[r].polygon,
            InvalidPolygon::SelfIntersection(rings[r].role),
        ),
        Fault::Rings(a, b) => {
            let area =
                |r: usize| Geometry::Polygon(Polygon::new(rings[r].line.clone(), Vec::new()));
            let (role_a, role_b) = (rings[a].role, rings[b].role);
            let e = if role_a == RingRole::Exterior {
                // A hole on the edge of its area is still in it.
                if on_a_line && crate::fast::relate_geometries(&area(a), &area(b)).is_contains() {
                    InvalidPolygon::IntersectingRingsOnALine(role_a, role_b)
                } else {
                    InvalidPolygon::InteriorRingNotContainedInExteriorRing(role_b)
                }
            } else if on_a_line && !overlap(&area(a), &area(b)) {
                InvalidPolygon::IntersectingRingsOnALine(role_a, role_b)
            } else {
                InvalidPolygon::IntersectingRingsOnAnArea(role_a, role_b)
            };
            Error::Polygon(rings[a].polygon, e)
        }
        Fault::Polygons(i, j) => {
            let area = |p: usize| Geometry::Polygon(polygons[p].clone());
            Error::Pair(i, j, on_a_line && !overlap(&area(i), &area(j)))
        }
    })
}

fn overlap(a: &Geometry<f64>, b: &Geometry<f64>) -> bool {
    crate::fast::relate_geometries(a, b).get(CoordPos::Inside, CoordPos::Inside)
        == Dimensions::TwoDimensional
}

struct Edges<'a> {
    rings: &'a [Ring],
    /// The ring of each edge.
    ring_of: Vec<usize>,
    all: Segments,
}

impl<'a> Edges<'a> {
    fn new(rings: &'a [Ring]) -> Self {
        let ring_of = rings
            .iter()
            .enumerate()
            .flat_map(|(i, r)| std::iter::repeat_n(i, r.line.0.len() - 1))
            .collect();
        Self {
            rings,
            ring_of,
            all: Segments::new(rings.iter().map(|r| &r.line)),
        }
    }

    /// The first fault, and whether the rings share a line there.
    fn first_fault(&self) -> Option<(Fault, bool)> {
        let mut first: Option<(Fault, bool)> = None;
        let mut found = |fault: Fault, on_a_line: bool| match &mut first {
            Some((f, line)) if *f == fault => *line |= on_a_line,
            Some((f, _)) if self.order(*f) < self.order(fault) => {}
            _ => first = Some((fault, on_a_line)),
        };
        let mut number = 0;
        for (a, ring) in self.rings.iter().enumerate() {
            for s in ring.line.lines() {
                let i = number;
                number += 1;
                self.all.meeting(s, |j, t, shared| {
                    if j <= i {
                        return;
                    }
                    let b = self.ring_of[j];
                    let on_a_line = matches!(shared, LineIntersection::Collinear { .. });
                    let wrong = match shared {
                        LineIntersection::Collinear { .. } => true,
                        LineIntersection::SinglePoint { intersection, .. } if a == b => {
                            // Edges that follow each other share their common end.
                            let next = j == i + 1 && intersection == s.end;
                            let around = i == ring.first
                                && j + 2 == ring.first + ring.line.0.len()
                                && intersection == s.start;
                            !(next || around)
                        }
                        LineIntersection::SinglePoint {
                            is_proper: true, ..
                        } => true,
                        LineIntersection::SinglePoint { intersection, .. } => {
                            self.cross_at(intersection, (a, i, s), (b, j, t))
                        }
                    };
                    if wrong {
                        found(self.fault(a, b), on_a_line);
                    }
                });
            }
        }
        self.nested(&mut found);
        first
    }

    fn fault(&self, a: usize, b: usize) -> Fault {
        let (p, q) = (self.rings[a].polygon, self.rings[b].polygon);
        if a == b {
            Fault::Itself(a)
        } else if p == q {
            Fault::Rings(a, b)
        } else {
            Fault::Polygons(p, q)
        }
    }

    /// The order of `geo`'s checks: a polygon's own rings, how they lie, and then the polygon and
    /// each later one.
    fn order(&self, f: Fault) -> (usize, u8, usize, usize) {
        match f {
            Fault::Itself(r) => (self.rings[r].polygon, 0, r, r),
            // Each hole with the exterior, and then with the later holes.
            Fault::Rings(a, b) if self.rings[a].role == RingRole::Exterior => {
                (self.rings[a].polygon, 1, b, 0)
            }
            Fault::Rings(a, b) => (self.rings[a].polygon, 1, a, b),
            Fault::Polygons(p, q) => (p, 2, p, q),
        }
    }

    /// The points before and after `at` on the way around a ring, of which `s` is edge `i`. Only
    /// for the edge that leaves `at`, or that has it between its ends.
    fn around(
        &self,
        at: Coord<f64>,
        (r, i, s): (usize, usize, Line<f64>),
    ) -> Option<[Coord<f64>; 2]> {
        if at == s.end {
            return None;
        }
        if at != s.start {
            return Some([s.start, s.end]);
        }
        let ring = &self.rings[r];
        let before = (i - ring.first).checked_sub(1);
        // The last point is the first one again.
        let before = before.unwrap_or(ring.line.0.len() - 2);
        Some([ring.line.0[before], s.end])
    }

    /// Whether two rings that touch in `at` change sides there.
    fn cross_at(
        &self,
        at: Coord<f64>,
        a: (usize, usize, Line<f64>),
        b: (usize, usize, Line<f64>),
    ) -> bool {
        let (Some([from, to]), Some([before, after])) = (self.around(at, a), self.around(at, b))
        else {
            return false;
        };
        turns_before(at, from, before, to) != turns_before(at, from, after, to)
    }

    /// Finds holes outside their area, holes in holes and areas in areas. The rings that are given
    /// here do not cross, or there is an earlier or equal fault already.
    fn nested(&self, found: &mut impl FnMut(Fault, bool)) {
        // The rings of each polygon follow each other, its exterior first.
        let mut parts: Vec<std::ops::Range<usize>> = Vec::new();
        for (i, r) in self.rings.iter().enumerate() {
            match parts.last_mut() {
                Some(p) if self.rings[p.start].polygon == r.polygon => p.end = i + 1,
                _ => parts.push(i..i + 1),
            }
        }
        let tree = |rings: &mut dyn Iterator<Item = usize>| {
            RTree::bulk_load(
                rings
                    .map(|i| {
                        let b = self.rings[i].bounds;
                        let corners = Rectangle::from_corners(b.min().into(), b.max().into());
                        GeomWithData::new(corners, i)
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let within = |tree: &RTree<GeomWithData<Rectangle<[f64; 2]>, usize>>, r: usize| {
            let b = self.rings[r].bounds;
            let mut inner: Vec<usize> = tree
                .locate_in_envelope(AABB::from_corners(b.min().into(), b.max().into()))
                .map(|x| x.data)
                .filter(|i| *i != r)
                .collect();
            inner.sort_unstable();
            inner
        };
        let shells = tree(&mut parts.iter().map(|p| p.start));
        for part in &parts {
            let shell = part.start;
            let inner = within(&shells, shell);
            if part.len() == 1 && inner.is_empty() {
                continue;
            }
            let of = Area::new(&self.rings[shell]);
            let holes = (part.len() > 1).then(|| tree(&mut (part.start + 1..part.end)));
            let is_shell = self.rings[shell].role == RingRole::Exterior;
            if is_shell {
                for hole in part.start + 1..part.end {
                    if !of.holds(&self.rings[hole]) {
                        found(Fault::Rings(shell, hole), false);
                    }
                }
            }
            // Holes and the rings within their boxes.
            let mut in_a_hole = std::collections::HashSet::new();
            if let Some(holes) = &holes {
                for hole in part.start + 1..part.end {
                    let inside = within(holes, hole);
                    let others = within(&shells, hole);
                    if inside.is_empty() && others.is_empty() {
                        continue;
                    }
                    let of = Area::new(&self.rings[hole]);
                    for i in inside {
                        if of.holds(&self.rings[i]) {
                            found(Fault::Rings(hole.min(i), hole.max(i)), false);
                        }
                    }
                    in_a_hole.extend(others.into_iter().filter(|i| of.holds(&self.rings[*i])));
                }
            }
            for i in inner {
                if !in_a_hole.contains(&i) && of.holds(&self.rings[i]) {
                    found(self.fault(shell.min(i), shell.max(i)), false);
                }
            }
        }
    }
}

/// The area in a ring.
struct Area {
    bounds: Rect<f64>,
    edges: Option<Prepared>,
}

impl Area {
    fn new(ring: &Ring) -> Self {
        let area = Geometry::Polygon(Polygon::new(ring.line.clone(), Vec::new()));
        Self {
            bounds: ring.bounds,
            edges: Prepared::new(&area),
        }
    }

    /// Whether `ring`, which does not cross this one, lies in it.
    fn holds(&self, ring: &Ring) -> bool {
        let (outer, inner) = (self.bounds, ring.bounds);
        let within = outer.min().x <= inner.min().x
            && outer.min().y <= inner.min().y
            && outer.max().x >= inner.max().x
            && outer.max().y >= inner.max().y;
        let Some(edges) = self.edges.as_ref().filter(|_| within) else {
            return false;
        };
        // Its corners may all be on the other ring; the middle of an edge then is not.
        let middles = ring.line.lines().map(|l| (l.start + l.end) / 2.0);
        ring.line
            .0
            .iter()
            .copied()
            .chain(middles)
            .map(|c| edges.position(c))
            .find(|at| *at != Position::Boundary)
            // The same ring twice.
            != Some(Position::Exterior)
    }
}

/// Whether `a` comes before `b` when turning counter-clockwise around `o` from the ray to `from`,
/// which itself is last.
pub(crate) fn turns_before(o: Coord<f64>, from: Coord<f64>, a: Coord<f64>, b: Coord<f64>) -> bool {
    let half = |c: Coord<f64>| match RobustKernel::orient2d(o, from, c) {
        Orientation::CounterClockwise => 0,
        Orientation::Clockwise => 2,
        Orientation::Collinear => {
            let (d, e) = (from - o, c - o);
            if d.x * e.x + d.y * e.y < 0.0 { 1 } else { 3 }
        }
    };
    let (x, y) = (half(a), half(b));
    x < y || (x == y && RobustKernel::orient2d(o, a, b) == Orientation::CounterClockwise)
}

/// Where two sets of rings meet: an overlap or a proper crossing first, then any contact.
pub(crate) fn contact(a: &[&LineString<f64>], b: &[&LineString<f64>]) -> Option<Coord<f64>> {
    let edges = Segments::new(b.iter().copied());
    let (mut any, mut best) = (None, None);
    for s in a.iter().flat_map(|r| r.lines()) {
        // The first one of `b`, in whatever order they are found.
        let mut touch: Option<(usize, Coord<f64>)> = None;
        let mut cross: Option<(usize, Coord<f64>)> = None;
        edges.meeting(s, |j, _, shared| {
            let (of, at) = match shared {
                LineIntersection::Collinear { intersection } => (&mut cross, intersection.start),
                LineIntersection::SinglePoint {
                    intersection,
                    is_proper,
                } => {
                    let of = if is_proper { &mut cross } else { &mut touch };
                    (of, intersection)
                }
            };
            if of.is_none_or(|(i, _)| j < i) {
                *of = Some((j, at));
            }
        });
        best = cross;
        any = any.or(touch);
        if best.is_some() {
            break;
        }
    }
    best.or(any).map(|(_, at)| at)
}

/// Where a ring first meets itself.
pub(crate) fn self_contact(ring: &LineString<f64>) -> Option<Coord<f64>> {
    let mut ring = ring.clone();
    ring.0.dedup();
    let edges = Segments::new([&ring]);
    let last = ring.0.len().checked_sub(2)?;
    for (i, s) in ring.lines().enumerate() {
        let mut first: Option<(usize, Coord<f64>)> = None;
        edges.meeting(s, |j, _, shared| {
            if j <= i || first.is_some_and(|(k, _)| k < j) {
                return;
            }
            let at = match shared {
                LineIntersection::Collinear { intersection } => intersection.start,
                LineIntersection::SinglePoint { intersection, .. } => {
                    let next = j == i + 1 && key(intersection) == key(s.end);
                    let around = i == 0 && j == last && key(intersection) == key(s.start);
                    if next || around {
                        return;
                    }
                    intersection
                }
            };
            first = Some((j, at));
        });
        if let Some((_, at)) = first {
            return Some(at);
        }
    }
    None
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "small")]
mod tests {
    use super::*;
    use geo::Validation;

    fn ring(points: &[(i32, i32)]) -> LineString<f64> {
        let mut l: LineString<f64> = points
            .iter()
            .map(|(x, y)| (f64::from(*x), f64::from(*y)))
            .collect();
        l.close();
        l
    }

    /// Small shapes on a small grid touch, cross and share edges in every way.
    #[test]
    fn as_geo_answers() {
        let mut state = 7_u64;
        let mut random = move |n: i32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            i32::try_from((state >> 20) % u64::from(n.unsigned_abs())).unwrap()
        };
        let mut counts = [0; 2];
        for turn in 0..60_000 {
            let mut one = |size: i32, corners: i32| {
                let (x, y) = (random(8), random(8));
                let n = 3 + random(corners);
                let all: Vec<_> = (0..n)
                    .map(|_| (x + random(size), y + random(size)))
                    .collect();
                ring(&all)
            };
            let g = if turn % 3 == 0 {
                let outer = one(12, 1 + turn % 2 * 2);
                Geometry::Polygon(Polygon::new(outer, vec![one(3, 1), one(3, 1)]))
            } else {
                let n = 1 + turn % 4;
                let parts = (0..n).map(|i| {
                    let big = i == 0 && turn % 8 > 3;
                    let holes = if big { vec![one(5, 1)] } else { vec![] };
                    Polygon::new(one(if big { 14 } else { 5 }, 1 + turn % 2), holes)
                });
                Geometry::MultiPolygon(MultiPolygon(parts.collect()))
            };
            let (ours, theirs) = (first_error(&g), g.check_validation().err());
            counts[usize::from(ours.is_none())] += 1;
            let polygons = crate::postgis_processing::polygons_of(&g);
            // `geo` lets a ring go back along the edge it came by.
            let back = polygons.iter().any(|p| {
                std::iter::once(p.exterior())
                    .chain(p.interiors())
                    .any(goes_back)
            });
            assert!(
                back || ours.is_none() == theirs.is_none(),
                "{g:?}: {ours:?}"
            );
            assert!(ours.is_some() || theirs.is_none(), "{g:?}: {theirs:?}");
            // How an invalid area lies to others means little.
            if !back && (polygons.len() == 1 || polygons.iter().all(Validation::is_valid)) {
                assert_eq!(ours, theirs, "{g:?}");
            }
        }
        assert!(counts.iter().all(|n| *n > 2_000), "{counts:?}");
    }

    fn goes_back(ring: &LineString<f64>) -> bool {
        let mut r = ring.0.clone();
        r.dedup();
        r.extend(r.get(1).copied());
        r.windows(3).any(|w| {
            let (d, e) = (w[0] - w[1], w[2] - w[1]);
            d.x * e.y == d.y * e.x && d.x * e.x + d.y * e.y > 0.0
        })
    }

    #[test]
    fn areas_in_areas() {
        let square = |from: i32, to: i32| ring(&[(from, from), (to, from), (to, to), (from, to)]);
        let outer = Polygon::new(square(0, 100), vec![square(10, 90)]);
        let valid =
            |parts: Vec<Polygon<f64>>| is_valid(&Geometry::MultiPolygon(MultiPolygon(parts)));
        let island = |from, to| Polygon::new(square(from, to), vec![]);
        // An island in a lake, also where it touches the shore, and in an area.
        assert!(valid(vec![outer.clone(), island(20, 30)]));
        assert!(valid(vec![island(20, 30), outer.clone()]));
        let corner = Polygon::new(ring(&[(10, 40), (20, 30), (20, 50)]), vec![]);
        assert!(valid(vec![outer.clone(), corner]));
        assert!(!valid(vec![outer.clone(), island(2, 6)]));
        assert!(!valid(vec![outer.clone(), island(5, 30)]));
        // The lake itself, filled in, shares its shore.
        assert!(!valid(vec![outer, island(10, 90)]));
    }

    #[test]
    fn detailed_borders_go() {
        let circle = |x: f64, r: f64, n: i32| -> LineString<f64> {
            let mut l: LineString<f64> = (0..n)
                .map(|i| {
                    let a = f64::from(i) / f64::from(n) * std::f64::consts::TAU;
                    (x + r * a.cos(), r * a.sin())
                })
                .collect();
            l.close();
            l
        };
        let mut parts = vec![Polygon::new(circle(0.0, 50.0, 100_000), vec![])];
        parts.extend(
            (0..2_000).map(|i| Polygon::new(circle(60.0 + 3.0 * f64::from(i), 1.0, 40), vec![])),
        );
        let start = std::time::Instant::now();
        assert!(is_valid(&Geometry::MultiPolygon(MultiPolygon(parts))));
        // Every edge with every other one is 10,000,000,000 pairs.
        assert!(start.elapsed().as_secs() < 30);
    }

    /// The look at a few edges before the full check: it never leaves out a pair that shares an
    /// edge or overlaps, also when one part lies in the other or fills its hole.
    #[test]
    fn parts_that_meet_are_found() {
        let square = |x: i32, y: i32, n: i32| -> LineString<f64> {
            let at = |x: i32, y: i32| (f64::from(x), f64::from(y));
            let (r, t) = (x + n, y + n);
            vec![at(x, y), at(r, y), at(r, t), at(x, t), at(x, y)].into()
        };
        let hole = Polygon::new(square(0, 0, 8), vec![square(2, 2, 4)]);
        let whole = Polygon::new(square(0, 0, 8), Vec::new());
        let slope: LineString<f64> = vec![(0.0, 0.0), (8.0, 0.0), (0.0, 8.0), (0.0, 0.0)].into();
        let slope = Polygon::new(slope, Vec::new());
        let (mut meet, mut not) = (0, 0);
        for first in [hole, whole, slope] {
            for i in 0..13 * 13 * 5 {
                let (x, y, n) = (i % 13 - 2, i / 13 % 13 - 2, i / 169 + 1);
                let second = Polygon::new(square(x, y, n), Vec::new());
                let error = |m: &MultiPolygon<f64>| {
                    matches!(
                        multi_polygon_error(m),
                        Some(
                            InvalidMultiPolygon::ElementsTouchOnALine(..)
                                | InvalidMultiPolygon::ElementsOverlaps(..)
                        )
                    )
                };
                let m = MultiPolygon(vec![first.clone(), second.clone()]);
                assert_eq!(parts_meet(&m), error(&m), "{m:?}");
                let turned = MultiPolygon(vec![second, first.clone()]);
                assert_eq!(parts_meet(&turned), error(&m), "{turned:?}");
                *if error(&m) { &mut meet } else { &mut not } += 1;
            }
        }
        assert!(meet > 500 && not > 500, "{meet} {not}");
    }
}
