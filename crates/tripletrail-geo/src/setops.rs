//! Intersection, union, difference and symmetric difference of geometries of any dimension.
//!
//! The semantics are those of PostGIS and OGC. An intersection is everything the two inputs share:
//! areas, and the lines and points where they only touch. A difference keeps the parts of the
//! first input outside the second, and a union or symmetric difference of inputs of different
//! dimensions is a collection of the higher-dimensional input and the parts of the other outside
//! it.
//!
//! Polygons against polygons go through `geo`'s boolean operations, which give areas only. Lines
//! are cut in segments.rs.

use crate::fast::{Position, Prepared, position_on_line};
use crate::literal::Geom;
use crate::ordinates::{Ordinates, in_steps};
use crate::overlay::{Overlay, few_in_runs, overlay};
use crate::segments::{self, Segments, clip, is_beside, key};
use crate::valid::turns_before;
use geo::orient::Direction;
use geo::{BoundingRect, Contains, Coord, Geometry, GeometryCollection, Intersects, LineString};
use geo::{CoordsIter, Line, MapCoordsInPlace};
use geo::{MultiLineString, MultiPoint, MultiPolygon, Orient, Point, Polygon, Rect};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SetOp {
    Intersection,
    Union,
    Difference,
    SymDifference,
}

pub(crate) use crate::overlay::dissolve;

fn rings(m: &MultiPolygon<f64>) -> impl Iterator<Item = &LineString<f64>> {
    m.0.iter()
        .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
}

/// The points, lines and areas of a geometry, each without what a higher dimension covers.
struct Set<'a> {
    points: Vec<Point<f64>>,
    lines: Vec<LineString<f64>>,
    areas: MultiPolygon<f64>,
    /// The edges of `areas`: those kept with the geometry, or indexed here.
    kept: Option<&'a Prepared>,
    own: Option<Prepared>,
    /// The highest dimension of its members, empty ones too.
    dimension: u8,
}

fn add_members(g: &Geometry<f64>, set: &mut Set) {
    let dimension = match g {
        Geometry::Point(p) => {
            // An empty point has no coordinates.
            if !p.x().is_nan() {
                set.points.push(*p);
            }
            0
        }
        Geometry::MultiPoint(m) => {
            set.points.extend(&m.0);
            0
        }
        Geometry::Line(l) => {
            set.lines.push(LineString(vec![l.start, l.end]));
            1
        }
        Geometry::LineString(l) => {
            set.lines.push(l.clone());
            1
        }
        Geometry::MultiLineString(m) => {
            set.lines.extend(m.0.iter().cloned());
            1
        }
        Geometry::Polygon(p) => {
            set.areas.0.push(p.clone());
            2
        }
        Geometry::MultiPolygon(m) => {
            set.areas.0.extend(m.0.iter().cloned());
            2
        }
        Geometry::Rect(r) => {
            set.areas.0.push(r.to_polygon());
            2
        }
        Geometry::Triangle(t) => {
            set.areas.0.push(t.to_polygon());
            2
        }
        Geometry::GeometryCollection(c) => {
            c.0.iter().for_each(|g| add_members(g, set));
            0
        }
    };
    set.dimension = set.dimension.max(dimension);
}

impl<'a> Set<'a> {
    fn members(g: &Geometry<f64>) -> Self {
        let mut set = Set {
            points: Vec::new(),
            lines: Vec::new(),
            areas: MultiPolygon(Vec::new()),
            kept: None,
            own: None,
            dimension: 0,
        };
        add_members(g, &mut set);
        set
    }

    fn new(g: &'a Geom) -> Self {
        let mut set = Self::members(&g.geometry);
        // Before anything is cut: a cut is not exactly on its line.
        set.lines = segments::once(&set.lines);
        if !matches!(g.geometry, Geometry::GeometryCollection(_)) {
            set.kept = g.prepared();
            return set;
        }
        // The members of a collection may overlap.
        let several = set.areas.0.len() > 1;
        set.leave_out_covered(several);
        if set.own.is_none() {
            set.own = Prepared::new(&Geometry::MultiPolygon(set.areas.clone()));
        }
        set
    }

    /// Dissolves the areas when `overlap` says that they may overlap, and leaves out the lines
    /// and points that a higher dimension covers.
    fn leave_out_covered(&mut self, overlap: bool) {
        let given = if overlap {
            let none = MultiPolygon(Vec::new());
            let one = MultiPolygon(tidy_areas(dissolve(&self.areas.0), &self.areas, &none));
            std::mem::replace(&mut self.areas, one)
        } else {
            MultiPolygon(Vec::new())
        };
        if self.lines.is_empty() && self.points.is_empty() {
            return;
        }
        self.own = Prepared::new(&Geometry::MultiPolygon(self.areas.clone()));
        // A new vertex is rounded, so the edges next to it are not exactly on the edges given.
        let given = Segments::new(rings(&given));
        let on_lines = Segments::new(&self.lines);
        let mut points = std::mem::take(&mut self.points);
        points.retain(|p| !on_lines.holds(p.0) && !given.holds(p.0) && !self.in_area(*p));
        self.points = points;
        if let Some(area) = &self.own {
            self.lines = clip(area, &segments::without(&self.lines, &given)).outside;
        }
    }

    fn edges(&self) -> Option<&Prepared> {
        self.kept.or(self.own.as_ref())
    }

    fn in_area(&self, p: Point<f64>) -> bool {
        self.edges()
            .is_some_and(|a| a.position(p.0) != Position::Exterior)
    }

    /// The points that are not on this set's areas or lines.
    fn points_apart(&self, points: &[Point<f64>]) -> Vec<Point<f64>> {
        points
            .iter()
            .filter(|p| !self.in_area(**p) && !on_lines(&self.lines, **p))
            .copied()
            .collect()
    }

    /// `points` without those on this set.
    fn points_outside(&self, points: &[Point<f64>]) -> Vec<Point<f64>> {
        let mut out = self.points_apart(points);
        let own = keys(&self.points);
        out.retain(|p| !own.contains(&key(p.0)));
        out
    }

    /// The parts of `lines` that are not on this set.
    fn lines_outside(&self, lines: &[LineString<f64>]) -> Vec<LineString<f64>> {
        let apart = if self.lines.is_empty() || lines.is_empty() {
            Cow::Borrowed(lines)
        } else {
            Cow::Owned(segments::without(lines, &Segments::new(&self.lines)))
        };
        match self.edges() {
            Some(area) => clip(area, &apart).outside,
            None => apart.into_owned(),
        }
    }
}

/// The pieces of a result, written as the simplest geometry that holds them.
#[derive(Default)]
struct Out {
    points: Vec<Point<f64>>,
    lines: Vec<LineString<f64>>,
    areas: Vec<geo::Polygon<f64>>,
}

impl Out {
    /// `empty` is the dimension of an empty result: 0, 1 or 2.
    fn geometry(mut self, empty: u8) -> Geometry<f64> {
        let mut seen = HashSet::new();
        self.points.retain(|p| seen.insert(key(p.0)));
        let kinds = usize::from(!self.points.is_empty())
            + usize::from(!self.lines.is_empty())
            + usize::from(!self.areas.is_empty());
        if kinds > 1 {
            let mut c = Vec::new();
            if !self.areas.is_empty() {
                c.push(areas_geometry(self.areas));
            }
            if !self.lines.is_empty() {
                c.push(lines_geometry(self.lines));
            }
            if !self.points.is_empty() {
                c.push(points_geometry(self.points));
            }
            return Geometry::GeometryCollection(GeometryCollection(c));
        }
        if !self.areas.is_empty() || (kinds == 0 && empty == 2) {
            return areas_geometry(self.areas);
        }
        if !self.lines.is_empty() {
            return lines_geometry(self.lines);
        }
        if !self.points.is_empty() {
            return points_geometry(self.points);
        }
        match empty {
            1 => Geometry::MultiLineString(MultiLineString(Vec::new())),
            _ => Geometry::MultiPoint(MultiPoint(Vec::new())),
        }
    }
}

/// Twice the signed area (shoelace) of a closed ring: positive for counter-clockwise.
fn area_two(ring: &[Coord<f64>]) -> f64 {
    // From its first point: the products of map coordinates in metres would leave few digits.
    let Some(&o) = ring.first() else { return 0.0 };
    ring.windows(2)
        .map(|w| (w[0].x - o.x) * (w[1].y - o.y) - (w[1].x - o.x) * (w[0].y - o.y))
        .sum()
}

/// `ring` without the corners where it goes back along the edge it came by, within `tolerance`.
fn without_spikes(ring: &mut LineString<f64>, tolerance: f64) {
    let is_spike = |a: Coord<f64>, tip: Coord<f64>, b: Coord<f64>| {
        let ((dx, dy), (ex, ey)) = ((a - tip).x_y(), (b - tip).x_y());
        // The nearer one of `a` and `b` is on the edge to the other one.
        let farther = dx.hypot(dy).max(ex.hypot(ey));
        dx * ex + dy * ey > 0.0 && (dx * ey - dy * ex).abs() <= tolerance * farther
    };
    ring.0.pop();
    let mut out: Vec<Coord<f64>> = Vec::with_capacity(ring.0.len() + 1);
    for c in ring.0.drain(..) {
        while let [.., a, tip] = out[..]
            && is_spike(a, tip, c)
        {
            out.pop();
        }
        if out.last() != Some(&c) {
            out.push(c);
        }
    }
    // Around the start.
    while let [first, second, .., before, last] = out[..] {
        if first == last || is_spike(before, last, first) {
            out.pop();
        } else if is_spike(last, first, second) {
            out.remove(0);
        } else {
            break;
        }
    }
    ring.0 = out;
    ring.close();
}

/// `m` with each corner that lies on an edge, or within `tolerance` of one, on that edge too,
/// as PostGIS does: but for the rounding it may lie just past it. Two corners that close become
/// one. `None` when there are none.
fn corners_on_edges(m: &MultiPolygon<f64>, tolerance: f64) -> Option<MultiPolygon<f64>> {
    // Each edge ends at a corner, and every corner is the end of one. So a corner that is beside an
    // edge is found from two edges near each other.
    let edges: Vec<Line<f64>> = rings(m).flat_map(LineString::lines).collect();
    let by = Coord {
        x: tolerance,
        y: tolerance,
    };
    let around = |l: &Line<f64>| {
        let r = l.bounding_rect();
        Rect::new(r.min() - by, r.max() + by)
    };
    let boxes: Vec<_> = edges.iter().map(around).collect();
    let mut found: Vec<(usize, usize)> = Vec::new();
    let mut look = |i: usize, j: usize| {
        for (edge, corner) in [(i, j), (j, i)] {
            let at = edges[corner].end;
            if boxes[edge].intersects(&at) && is_beside(&edges[edge], at, tolerance) {
                found.push((edge, corner));
            }
        }
        false
    };
    if few_in_runs(&boxes, 0, &mut look).is_none() {
        found.clear();
        let all = Segments::new(rings(m));
        let mut corners: Vec<usize> = (0..edges.len()).collect();
        corners.sort_unstable_by_key(|j| (key(edges[*j].end), *j));
        // Many corners may be one place, as of areas around it.
        corners.dedup_by_key(|j| key(edges[*j].end));
        for j in corners {
            all.beside(edges[j].end, tolerance, |i| found.push((i, j)));
        }
    }
    if found.is_empty() {
        return None;
    }
    found.sort_unstable();
    // On an edge that ends beside it, a corner would make a spike, and two corners that are each
    // on the edges of the other one would change places (#2591).
    let mut same: HashMap<[u64; 2], Coord<f64>> = HashMap::new();
    let mut stay: HashSet<[u64; 2]> = HashSet::new();
    let apart = |a: Coord<f64>, b: Coord<f64>| (a.x - b.x).hypot(a.y - b.y);
    found.retain(|&(i, j)| {
        let (l, c) = (edges[i], edges[j].end);
        let end = if apart(l.start, c) < apart(l.end, c) {
            l.start
        } else {
            l.end
        };
        if apart(end, c) > tolerance {
            return true;
        }
        // Not farther than the tolerance: a chain of corners does not become one.
        let to = same.get(&key(end)).copied().unwrap_or(end);
        if key(to) != key(c)
            && apart(to, c) <= tolerance
            && !stay.contains(&key(c))
            && !same.contains_key(&key(c))
        {
            same.insert(key(c), to);
            stay.insert(key(to));
        }
        false
    });
    let moved = |c: Coord<f64>| same.get(&key(c)).copied().unwrap_or(c);
    let mut found = found.into_iter().map(|(i, j)| (i, edges[j].end)).peekable();
    let mut number = 0;
    let mut add = |r: &mut LineString<f64>| {
        let mut out = Vec::with_capacity(r.0.len() + 1);
        for l in r.lines() {
            out.push(moved(l.start));
            let mut on = Vec::new();
            while let Some((_, c)) = found.next_if(|(i, _)| *i == number) {
                on.push(c);
            }
            let along = |c: &Coord<f64>| {
                let ((dx, dy), (ex, ey)) = ((l.end - l.start).x_y(), (*c - l.start).x_y());
                dx * ex + dy * ey
            };
            on.sort_by(|a, b| along(a).total_cmp(&along(b)));
            out.extend(on.into_iter().map(moved));
            number += 1;
        }
        out.extend(r.0.last().copied().map(moved));
        out.dedup();
        r.0 = out;
    };
    let mut m = m.clone();
    for p in &mut m.0 {
        p.exterior_mut(&mut add);
        p.interiors_mut(|rings| rings.iter_mut().for_each(&mut add));
    }
    Some(m)
}

/// The rings that `ring` is made of, each passing a place once.
fn loops(ring: Vec<Coord<f64>>) -> Vec<LineString<f64>> {
    let mut out = Vec::new();
    let mut path: Vec<Coord<f64>> = Vec::new();
    let mut at = HashMap::new();
    for c in ring {
        if let Some(from) = at.get(&key(c)).copied() {
            let mut one = path.split_off(from);
            for c in &one {
                at.remove(&key(*c));
            }
            one.push(c);
            out.push(LineString(one));
        }
        at.insert(key(c), path.len());
        path.push(c);
    }
    out
}

/// `m` with its rings joined where they run along each other, and cut where they pass a place
/// twice (#2435). `geo` keeps areas that touch, or nearly do, a grid step or two apart or
/// together, which is no width once their vertices are put back. `None` when no rings meet, or
/// when a hole is in none of the areas after it.
fn joined_and_cut(m: &MultiPolygon<f64>) -> Option<MultiPolygon<f64>> {
    let mut places: Vec<(Coord<f64>, usize)> = Vec::new();
    let mut count = 0;
    for r in rings(m) {
        let corners = r.0.get(1..).unwrap_or_default();
        places.extend(corners.iter().map(|c| (*c, count)));
        count += 1;
    }
    let place = |(c, _): &(Coord<f64>, usize)| key(*c);
    in_steps(&mut places, |(c, _)| c.x, |a, b| place(a).cmp(&place(b)));
    // Whether a ring passes a place twice, or one of another ring. The others stay as they are.
    let mut meets = vec![false; count];
    for two in places.windows(2) {
        if place(&two[0]) == place(&two[1]) {
            meets[two[0].1] = true;
            meets[two[1].1] = true;
        }
    }
    drop(places);
    if !meets.contains(&true) {
        return None;
    }
    // Every edge with the area on its left; an edge there and back has the area on both sides, or
    // on none.
    let mut edges: Vec<(Coord<f64>, Coord<f64>)> = Vec::new();
    let (mut shells, mut holes) = (Vec::new(), Vec::new());
    let mut meets = meets.into_iter();
    let mut ring_of = |r: &LineString<f64>, ccw: bool| {
        let forward = (area_two(&r.0) > 0.0) == ccw;
        if meets.next() == Some(false) {
            let mut r = r.clone();
            if !forward {
                r.0.reverse();
            }
            let area = area_two(&r.0);
            if area == 0.0 {
                return;
            }
            if ccw {
                shells.push((area, Polygon::new(r, Vec::new())));
            } else {
                holes.push(r);
            }
            return;
        }
        edges.extend(r.lines().filter(|l| key(l.start) != key(l.end)).map(|l| {
            if forward {
                (l.start, l.end)
            } else {
                (l.end, l.start)
            }
        }));
    };
    for p in &m.0 {
        ring_of(p.exterior(), true);
        p.interiors().iter().for_each(|r| ring_of(r, false));
    }
    let either = |(a, b): &(Coord<f64>, Coord<f64>)| {
        let (a, b) = (key(*a), key(*b));
        if a < b { (a, b, true) } else { (b, a, false) }
    };
    edges.sort_unstable_by_key(either);
    let mut kept: Vec<(Coord<f64>, Coord<f64>)> = Vec::with_capacity(edges.len());
    for e in edges {
        if kept
            .last()
            .is_some_and(|l| key(l.0) == key(e.1) && key(l.1) == key(e.0))
        {
            kept.pop();
        } else {
            kept.push(e);
        }
    }
    // Around each area: at every place the edge farthest to the left.
    let mut from: HashMap<[u64; 2], Vec<Coord<f64>>> = HashMap::with_capacity(kept.len());
    for (a, b) in &kept {
        from.entry(key(*a)).or_default().push(*b);
    }
    for (start, _) in &kept {
        while from.get(&key(*start)).is_some_and(|n| !n.is_empty()) {
            let mut ring = vec![*start];
            let (mut last, mut here) = (None, *start);
            while let Some(next) = from.get_mut(&key(here)).filter(|n| !n.is_empty()) {
                let mut best = 0;
                if let Some(last) = last {
                    for i in 1..next.len() {
                        if turns_before(here, last, next[best], next[i]) {
                            best = i;
                        }
                    }
                }
                let to = next.swap_remove(best);
                ring.push(to);
                last = Some(here);
                here = to;
            }
            for l in loops(ring) {
                let area = area_two(&l.0);
                if area > 0.0 {
                    shells.push((area, Polygon::new(l, Vec::new())));
                } else if area < 0.0 {
                    holes.push(l);
                }
            }
        }
    }
    // The smallest first, so that a hole goes to the innermost shell around it.
    shells.sort_by(|(a, _), (b, _)| f64::total_cmp(a, b));
    let mut shells: Vec<Polygon<f64>> = shells.into_iter().map(|(_, p)| p).collect();
    let boxes: Vec<_> = shells.iter().map(|p| p.bounding_rect()).collect();
    for hole in holes {
        let near = hole.bounding_rect();
        let around = (0..shells.len()).find(|&i| {
            boxes[i].zip(near).is_some_and(|(a, b)| a.contains(&b))
                && encloses(shells[i].exterior(), &hole)
        });
        shells[around?].interiors_push(hole);
    }
    Some(MultiPolygon(shells))
}

/// Whether the areas of `a` and `b` differ by no more than moving the edges by `tolerance` does.
fn is_as_large(a: &MultiPolygon<f64>, b: &MultiPolygon<f64>, tolerance: f64) -> bool {
    let size = |m: &MultiPolygon<f64>| -> f64 {
        m.0.iter()
            .map(|p| {
                let holes = p.interiors().iter().map(|r| area_two(&r.0).abs());
                area_two(&p.exterior().0).abs() - holes.sum::<f64>()
            })
            .sum()
    };
    let around: f64 = rings(b)
        .flat_map(LineString::lines)
        .map(|l| l.delta().x.hypot(l.delta().y))
        .sum();
    (size(a) - size(b)).abs() <= 4.0 * tolerance * around
}

/// Whether `hole`, which does not cross `shell`, lies inside it.
fn encloses(shell: &LineString<f64>, hole: &LineString<f64>) -> bool {
    use geo::coordinate_position::{CoordPos, coord_pos_relative_to_ring};
    // Its corners may all be on the shell, the middle of an edge then is not.
    let middles = hole.lines().map(|l| (l.start + l.end) / 2.0);
    hole.0
        .iter()
        .copied()
        .chain(middles)
        .map(|c| coord_pos_relative_to_ring(c, shell))
        .find(|at| *at != CoordPos::OnBoundary)
        == Some(CoordPos::Inside)
}

/// The result of a boolean operation on areas, cleaned up. `geo`'s boolean operations work
/// on integers scaled to the inputs' extent, which moves a vertex by up to about
/// extent / 2^31 (`-83.6` came back as `-83.60000000018627`): each ordinate that close to an
/// ordinate of an input is put back on it, and a new vertex on the crossing of the two edges it
/// comes from. Shells are then clockwise and holes
/// counter-clockwise, as GEOS and JTS write them.
fn tidy_areas(
    mut m: MultiPolygon<f64>,
    a: &MultiPolygon<f64>,
    b: &MultiPolygon<f64>,
) -> Vec<Polygon<f64>> {
    // The inputs' vertices, also by ordinate, and their extent.
    let rings = || {
        a.0.iter()
            .chain(&b.0)
            .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
    };
    let n: usize = rings().map(|r| r.0.len()).sum();
    let (mut by_x, mut ys) = (Vec::with_capacity(n), Vec::with_capacity(n));
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for r in rings() {
        for c in &r.0 {
            by_x.push(*c);
            ys.push(c.y);
            lo = [lo[0].min(c.x), lo[1].min(c.y)];
            hi = [hi[0].max(c.x), hi[1].max(c.y)];
        }
    }
    let tolerance = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(0.0) * 1e-8;
    // Few output vertices against few input ones: a scan per ordinate is cheaper than
    // sorting the inputs for a binary search.
    let out: usize =
        m.0.iter()
            .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
            .map(|r| r.0.len())
            .sum();
    let sorted = out * n > 1024;
    let by_x = Ordinates::new(by_x, |c: &Coord<f64>| c.x, sorted);
    let ys = Ordinates::new(ys, |y: &f64| *y, sorted);
    let snap_x = |v: &mut f64| *v = by_x.snapped(*v, tolerance);
    let snap_y = |v: &mut f64| *v = ys.snapped(*v, tolerance);
    let is_input = |c: Coord<f64>| by_x.between(c.x, c.x).any(|d| *d == c);
    m.map_coords_in_place(|mut c| {
        snap_x(&mut c.x);
        snap_y(&mut c.y);
        c
    });
    // The other vertices are where two edges cross, rounded.
    let crossings: Vec<Coord<f64>> = m.coords_iter().filter(|c| !is_input(*c)).collect();
    if !crossings.is_empty() {
        let mut exact = segments::exact_crossings(crossings, rings(), tolerance);
        for (_, at) in &mut exact {
            let mut near = *at;
            snap_x(&mut near.x);
            snap_y(&mut near.y);
            if is_input(near) {
                *at = near;
            }
        }
        m.map_coords_in_place(|c| {
            let at = exact.partition_point(|(rounded, _)| segments::by_x_y(rounded, &c).is_lt());
            match exact.get(at) {
                Some((rounded, exact)) if *rounded == c => *exact,
                _ => c,
            }
        });
    }
    for p in &mut m.0 {
        p.exterior_mut(|r| without_spikes(r, tolerance));
        p.interiors_mut(|rings| {
            rings.iter_mut().for_each(|r| without_spikes(r, tolerance));
        });
    }
    let with_corners = corners_on_edges(&m, tolerance);
    // An area that is not valid is better than a valid one of another size (#2591).
    if let Some(joined) = joined_and_cut(with_corners.as_ref().unwrap_or(&m))
        && is_as_large(&joined, &m, tolerance)
    {
        m = joined;
    }
    // Without repeated vertices, wound clockwise (`cw`) or counter-clockwise.
    let tidy = |r: &mut LineString<f64>, cw: bool| {
        r.0.dedup();
        if (area_two(&r.0) > 0.0) == cw {
            r.0.reverse();
        }
    };
    for p in &mut m.0 {
        p.exterior_mut(|r| tidy(r, true));
        p.interiors_mut(|rings| {
            for r in rings.iter_mut() {
                tidy(r, false);
            }
        });
        if p.interiors().iter().any(|r| r.0.len() < 4) {
            let empty = geo::Polygon::new(LineString(Vec::new()), Vec::new());
            let (exterior, mut interiors) = std::mem::replace(p, empty).into_inner();
            interiors.retain(|r| r.0.len() >= 4);
            *p = geo::Polygon::new(exterior, interiors);
        }
    }
    m.0.retain(|p| p.exterior().0.len() >= 4);
    m.0
}

fn areas_geometry(mut areas: Vec<Polygon<f64>>) -> Geometry<f64> {
    if areas.len() == 1
        && let Some(one) = areas.pop()
    {
        Geometry::Polygon(one)
    } else {
        Geometry::MultiPolygon(MultiPolygon(areas))
    }
}

fn lines_geometry(mut lines: Vec<LineString<f64>>) -> Geometry<f64> {
    if lines.len() == 1
        && let Some(one) = lines.pop()
    {
        Geometry::LineString(one)
    } else {
        Geometry::MultiLineString(MultiLineString(lines))
    }
}

fn points_geometry(mut points: Vec<Point<f64>>) -> Geometry<f64> {
    if points.len() == 1
        && let Some(one) = points.pop()
    {
        Geometry::Point(one)
    } else {
        Geometry::MultiPoint(MultiPoint(points))
    }
}

fn keys(points: &[Point<f64>]) -> HashSet<[u64; 2]> {
    points.iter().map(|p| key(p.0)).collect()
}

fn on_lines(lines: &[LineString<f64>], p: Point<f64>) -> bool {
    lines
        .iter()
        .any(|l| position_on_line(l, p.0) != Position::Exterior)
}

/// Every ring of `m` that may meet `near`, with the area on its left.
fn rings_near(m: &MultiPolygon<f64>, near: Rect<f64>) -> Vec<LineString<f64>> {
    let mut out = Vec::new();
    for p in &m.0 {
        if !p.bounding_rect().is_some_and(|r| r.intersects(&near)) {
            continue;
        }
        let p = p.orient(Direction::Default);
        let (exterior, interiors) = p.into_inner();
        out.extend(
            std::iter::once(exterior)
                .chain(interiors)
                .filter(|r| r.bounding_rect().is_some_and(|r| r.intersects(&near))),
        );
    }
    out
}

/// `ring` cut off at the sides of `window`. What lies inside the window stays as it is; where
/// the ring leaves it, the new ring runs along its sides.
fn cut_ring(ring: &LineString<f64>, window: Rect<f64>) -> LineString<f64> {
    let (lo, hi) = (window.min(), window.max());
    let mut points = ring.0.clone();
    points.pop();
    // Per side: how far inside it a point is, and the point put on it.
    type Side = (fn(Coord<f64>, f64) -> f64, bool, f64);
    let sides: [Side; 4] = [
        (|c, v| c.x - v, true, lo.x),
        (|c, v| v - c.x, true, hi.x),
        (|c, v| c.y - v, false, lo.y),
        (|c, v| v - c.y, false, hi.y),
    ];
    for (inside_by, is_x, v) in sides {
        let Some(mut last) = points.last().copied() else {
            break;
        };
        let mut kept = Vec::with_capacity(points.len());
        for c in points {
            let (a, b) = (inside_by(last, v), inside_by(c, v));
            if (a >= 0.0) != (b >= 0.0) {
                let mut on = last + (c - last) * (a / (a - b));
                if is_x {
                    on.x = v;
                } else {
                    on.y = v;
                }
                kept.push(on);
            }
            if b >= 0.0 {
                kept.push(c);
            }
            last = c;
        }
        points = kept;
    }
    let mut out = LineString(points);
    out.close();
    out
}

/// `m` as far as it matters near `other`, when it is much larger: `geo` puts both inputs on
/// one grid of whole numbers, and a small area beside a very large one gets few of them (#2360).
fn cut_near<'m>(m: &'m MultiPolygon<f64>, other: &MultiPolygon<f64>) -> Cow<'m, MultiPolygon<f64>> {
    let (Some(large), Some(small)) = (m.bounding_rect(), other.bounding_rect()) else {
        return Cow::Borrowed(m);
    };
    let size = |r: Rect<f64>| r.width().max(r.height());
    let margin = size(small);
    if margin == 0.0 || size(large) < 16.0 * margin {
        return Cow::Borrowed(m);
    }
    let by = Coord {
        x: margin,
        y: margin,
    };
    let window = Rect::new(small.min() - by, small.max() + by);
    let polygons = m.0.iter().filter_map(|p| {
        let exterior = cut_ring(p.exterior(), window);
        let interiors = p.interiors().iter().map(|r| cut_ring(r, window));
        (exterior.0.len() >= 4)
            .then(|| Polygon::new(exterior, interiors.filter(|r| r.0.len() >= 4).collect()))
    });
    Cow::Owned(MultiPolygon(polygons.collect()))
}

/// The area both cover, the lines where they only touch, and the points where their edges meet.
fn shared_areas(x: &MultiPolygon<f64>, y: &MultiPolygon<f64>, out: &mut Out) {
    let (Some(rx), Some(ry)) = (x.bounding_rect(), y.bounding_rect()) else {
        return;
    };
    if !rx.intersects(&ry) {
        return;
    }
    let (low, high) = (rx.min(), rx.max());
    let common = Rect::new(
        Coord {
            x: low.x.max(ry.min().x),
            y: low.y.max(ry.min().y),
        },
        Coord {
            x: high.x.min(ry.max().x),
            y: high.y.min(ry.max().y),
        },
    );
    let touching = segments::touching(&rings_near(x, ry), &rings_near(y, rx), common);
    let (cut_x, cut_y) = (cut_near(x, y), cut_near(y, x));
    out.areas = tidy_areas(
        overlay(Overlay::Intersection, &cut_x, &cut_y),
        &cut_x,
        &cut_y,
    );
    out.lines = touching.lines;
    out.points = touching.points.into_iter().map(Point).collect();
}

/// The points of an intersection that are not on its areas or lines. Its areas have rounded
/// vertices (see [`tidy_areas`]): `tolerance` is more than that.
fn points_alone(out: &Out, tolerance: f64) -> Vec<Point<f64>> {
    let mut points = out.points.clone();
    if points.is_empty() {
        return points;
    }
    points.sort_by(|a, b| segments::by_x_y(&a.0, &b.0));
    points.dedup();
    points.retain(|p| !on_lines(&out.lines, *p));
    if !out.areas.is_empty() && !points.is_empty() {
        let rings = out.areas.iter();
        let rings = rings.flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()));
        let edges = Segments::new(rings.chain(&out.lines));
        points.retain(|p| !edges.within(p.0, tolerance));
    }
    points
}

/// PostGIS `ST_UnaryUnion`: areas dissolved, lines cut where they meet, each part and each point
/// once, and what an area covers left out.
pub(crate) fn unary_union(g: &Geometry<f64>) -> Geometry<f64> {
    let mut set = Set::members(g);
    set.lines = segments::apart(&set.lines);
    set.leave_out_covered(true);
    let out = Out {
        points: set.points,
        // Last: a cut is not exactly on its line.
        lines: segments::cut_at_crossings(&set.lines),
        areas: set.areas.0,
    };
    match out.geometry(set.dimension) {
        // Every part by itself, as PostGIS writes it.
        g @ Geometry::GeometryCollection(_) => {
            Geometry::GeometryCollection(GeometryCollection(crate::postgis::parts(&g)))
        }
        g => g,
    }
}

/// `a op b`.
pub(crate) fn set_operation(op: SetOp, ga: &Geom, gb: &Geom) -> Geometry<f64> {
    use SetOp::*;
    let (a, b) = (Set::new(ga), Set::new(gb));
    let mut out = Out::default();
    let (x, y) = (&a.areas, &b.areas);
    let both = !x.0.is_empty() && !y.0.is_empty();
    match op {
        Intersection => {
            if both {
                shared_areas(x, y, &mut out);
            }
            for (set, lines) in [(&a, &b.lines), (&b, &a.lines)] {
                if let Some(area) = set.edges()
                    && !lines.is_empty()
                {
                    let clipped = clip(area, lines);
                    out.lines.extend(clipped.inside);
                    out.points.extend(clipped.touches.into_iter().map(Point));
                }
            }
            if !a.lines.is_empty() && !b.lines.is_empty() {
                let others = Segments::new(&b.lines);
                out.lines.extend(segments::shared(&a.lines, &others));
                out.points.extend(
                    segments::crossings(&a.lines, &others)
                        .into_iter()
                        .map(Point),
                );
            }
            for (set, points) in [(&a, &b.points), (&b, &a.points)] {
                let own = keys(&set.points);
                out.points.extend(points.iter().filter(|p| {
                    own.contains(&key(p.0)) || set.in_area(**p) || on_lines(&set.lines, **p)
                }));
            }
            let size = |m: &MultiPolygon<f64>| {
                m.bounding_rect().map_or(0.0, |r| r.width().max(r.height()))
            };
            out.points = points_alone(&out, size(x).min(size(y)) * 1e-7);
            return out.geometry(a.dimension.min(b.dimension));
        }
        Difference => {
            out.areas = if both {
                let y = cut_near(y, x);
                tidy_areas(overlay(Overlay::Difference, x, &y), x, &y)
            } else {
                x.0.clone()
            };
            out.lines = b.lines_outside(&a.lines);
            out.points = b.points_outside(&a.points);
        }
        Union | SymDifference => {
            out.areas = match (both, op) {
                (true, Union) => tidy_areas(overlay(Overlay::Union, x, y), x, y),
                (true, _) => tidy_areas(overlay(Overlay::SymDifference, x, y), x, y),
                (false, _) => x.0.iter().chain(&y.0).cloned().collect(),
            };
            if op == Union {
                out.lines = match b.edges() {
                    Some(area) => clip(area, &a.lines).outside,
                    None => a.lines.clone(),
                };
                out.lines.extend(a.lines_outside(&b.lines));
                out.points = b.points_apart(&a.points);
                out.points.extend(a.points_apart(&b.points));
            } else {
                out.lines = b.lines_outside(&a.lines);
                out.lines.extend(a.lines_outside(&b.lines));
                out.points = b.points_outside(&a.points);
                out.points.extend(a.points_outside(&b.points));
            }
        }
    }
    let empty = match op {
        Difference => a.dimension,
        _ => a.dimension.max(b.dimension),
    };
    out.geometry(empty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn g(w: &str) -> Geom {
        Geom::new(
            Geometry::try_from(wkt::Wkt::<f64>::from_str(w).unwrap()).unwrap(),
            crate::literal::Crs::Crs84,
        )
    }

    fn text(g: &Geometry<f64>) -> String {
        wkt::ToWkt::wkt_string(g)
    }

    #[test]
    fn areas_that_touch_in_a_point_stay_apart() {
        let a = g(
            "POLYGON((171617.58 174383.78,171631.09 174388.86,171609.18 174423.88,\
                   171595.96 174419.45,171617.58 174383.78))",
        );
        let b = g(
            "POLYGON((171582.76 174464.46,171594.71 174467.87,171620.88 174427.78,\
                   171608.61 174423.69,171582.76 174464.46))",
        );
        let both = geo::Area::unsigned_area(&a.geometry) + geo::Area::unsigned_area(&b.geometry);
        let of_all = unary_union(&Geometry::GeometryCollection(GeometryCollection(vec![
            a.geometry.clone(),
            b.geometry.clone(),
        ])));
        for u in [
            set_operation(SetOp::Union, &a, &b),
            set_operation(SetOp::SymDifference, &a, &b),
            of_all,
        ] {
            assert!(crate::valid::is_valid(&u), "{}", text(&u));
            assert!((geo::Area::unsigned_area(&u) - both).abs() < 0.01);
        }
    }

    /// Parcels with sloping edges in centimetres: rectangles, turned, with corners on the edges of
    /// others.
    #[test]
    fn sets_of_touching_areas_are_valid() {
        let mut state = 9_u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1_u64 << 53) as f64
        };
        let cm = |c: Coord<f64>| Coord {
            x: (c.x * 100.0).round() / 100.0,
            y: (c.y * 100.0).round() / 100.0,
        };
        let mut bad = Vec::new();
        for turn in 0..3_000 {
            let angle = random() * std::f64::consts::TAU;
            let (u, v) = (
                Coord {
                    x: angle.cos(),
                    y: angle.sin(),
                },
                Coord {
                    x: -angle.sin(),
                    y: angle.cos(),
                },
            );
            let area = |from: Coord<f64>, w: f64, h: f64| {
                let corners = [from, from + u * w, from + u * w + v * h, from + v * h, from];
                Polygon::new(LineString(corners.map(cm).to_vec()), vec![])
            };
            let mut parcels = vec![area(
                Coord {
                    x: 171_600.0,
                    y: 174_400.0,
                },
                20.0,
                35.0,
            )];
            for _ in 0..1 + turn % 8 {
                // On an edge of one of them, on either side of it.
                let on = &parcels[(random() * parcels.len() as f64) as usize];
                let e = (random() * 4.0) as usize;
                let (from, to) = (on.exterior().0[e], on.exterior().0[e + 1]);
                let at = cm(from + (to - from) * random());
                let side = |r: f64, size: f64| if r < 0.5 { size } else { -size };
                let (w, h) = (side(random(), 5.0 + random() * 30.0), side(random(), 12.0));
                parcels.push(area(at, w, h));
            }
            let geom = |p: &[Polygon<f64>]| {
                Geom::new(
                    Geometry::MultiPolygon(MultiPolygon(p.to_vec())),
                    crate::literal::Crs::Crs84,
                )
            };
            let whole = Geom::new(
                unary_union(&geom(&parcels[1..]).geometry),
                crate::literal::Crs::Crs84,
            );
            let first = geom(&parcels[..1]);
            for op in [
                SetOp::Union,
                SetOp::SymDifference,
                SetOp::Difference,
                SetOp::Intersection,
            ] {
                let r = set_operation(op, &first, &whole);
                if !crate::valid::is_valid(&r) {
                    bad.push(format!("{op:?} {turn}: {}", text(&r)));
                }
            }
            if !crate::valid::is_valid(&whole.geometry) {
                bad.push(format!("all {turn}: {}", text(&whole.geometry)));
            }
        }
        assert!(
            bad.is_empty(),
            "{} {:#?}",
            bad.len(),
            &bad[..bad.len().min(6)]
        );
    }

    /// An area on one side of a straight border and four on the other. This fails with the
    /// published i_overlay 4.5.2, so also when `[patch.crates-io]` no longer applies: see
    /// vendor/i_overlay/TRIPLETRAIL.md.
    #[test]
    fn a_long_straight_border_goes() {
        for lean in [0.0, 0.25] {
            let at = move |i: u32| {
                let x = f64::from(i) / 1024.0;
                Coord { x, y: x * lean }
            };
            let area = move |from: u32, to: u32, up: f64| {
                let sawtooth = (from..=to).rev().map(|i| {
                    let c = at(i);
                    Coord {
                        x: c.x,
                        y: c.y + up * (1.0 + f64::from(i % 2)),
                    }
                });
                let ring: Vec<_> = [at(from), at(to)].into_iter().chain(sawtooth).collect();
                Polygon::new(LineString(ring), vec![])
            };
            let parts = [
                area(0, 10_240, 1.0),
                area(0, 1000, -1.0),
                area(1000, 4000, -1.0),
                area(4000, 7000, -1.0),
                area(7000, 10_240, -1.0),
            ];
            // On a thread of its own: without the correction it has no end.
            let (done, union) = std::sync::mpsc::channel();
            std::thread::spawn(move || done.send(dissolve(&parts)));
            let union = union
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("a union that ends");
            assert_eq!((union.0.len(), union.0[0].interiors().len()), (1, 0));
            assert!((geo::Area::unsigned_area(&union) - 30.0).abs() < 1e-6);
        }
    }

    #[test]
    fn line_and_polygon() {
        let square = g("POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))");
        let line = g("LINESTRING(-5 5, 15 5)");
        let i = set_operation(SetOp::Intersection, &line, &square);
        assert_eq!(text(&i), "LINESTRING(0 5,10 5)");
        let i = set_operation(SetOp::Intersection, &square, &line);
        assert_eq!(text(&i), "LINESTRING(0 5,10 5)");
        let d = set_operation(SetOp::Difference, &line, &square);
        assert_eq!(text(&d), "MULTILINESTRING((-5 5,0 5),(10 5,15 5))");
        let d = set_operation(SetOp::Difference, &square, &line);
        assert!(matches!(d, Geometry::Polygon(_)));
        let inside = g("LINESTRING(1 1, 2 2, 3 1)");
        let i = set_operation(SetOp::Intersection, &inside, &square);
        assert_eq!(text(&i), "LINESTRING(1 1,2 2,3 1)");
        let d = set_operation(SetOp::Difference, &inside, &square);
        assert_eq!(text(&d), "MULTILINESTRING EMPTY");
        let u = set_operation(SetOp::Union, &line, &square);
        assert!(
            matches!(u, Geometry::GeometryCollection(ref c) if c.0.len() == 2),
            "{}",
            text(&u)
        );
        let away = g("LINESTRING(20 20, 30 30)");
        let i = set_operation(SetOp::Intersection, &away, &square);
        assert_eq!(text(&i), "MULTILINESTRING EMPTY");
    }

    #[test]
    fn point_cases() {
        let square = g("POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))");
        let i = set_operation(SetOp::Intersection, &g("POINT(5 5)"), &square);
        assert_eq!(text(&i), "POINT(5 5)");
        let i = set_operation(SetOp::Intersection, &g("POINT(50 5)"), &square);
        assert_eq!(text(&i), "MULTIPOINT EMPTY");
        let d = set_operation(SetOp::Difference, &g("MULTIPOINT((5 5),(50 5))"), &square);
        assert_eq!(text(&d), "POINT(50 5)");
        let line = g("LINESTRING(0 0, 10 0)");
        let i = set_operation(SetOp::Intersection, &line, &g("POINT(5 0)"));
        assert_eq!(text(&i), "POINT(5 0)");
        let u = set_operation(SetOp::Union, &g("POINT(1 1)"), &g("POINT(2 2)"));
        assert_eq!(text(&u), "MULTIPOINT((1 1),(2 2))");
    }

    #[test]
    fn lines_and_lines() {
        let a = g("LINESTRING(0 0, 10 0)");
        let b = g("LINESTRING(5 0, 15 0)");
        let i = set_operation(SetOp::Intersection, &a, &b);
        assert_eq!(text(&i), "LINESTRING(5 0,10 0)");
        let d = set_operation(SetOp::Difference, &a, &b);
        assert_eq!(text(&d), "LINESTRING(0 0,5 0)");
        let cross = g("LINESTRING(3 -1, 3 1)");
        let i = set_operation(SetOp::Intersection, &a, &cross);
        assert_eq!(text(&i), "POINT(3 0)");
        let d = set_operation(SetOp::Difference, &a, &cross);
        assert_eq!(text(&d), "LINESTRING(0 0,10 0)");
        let s = set_operation(SetOp::SymDifference, &a, &b);
        assert_eq!(text(&s), "MULTILINESTRING((0 0,5 0),(10 0,15 0))");
    }

    fn op(op: SetOp, a: &str, b: &str) -> String {
        text(&set_operation(op, &g(a), &g(b)))
    }

    /// The answers of GEOS: what touches is part of the intersection too (#2345).
    #[test]
    fn intersections_where_geometries_touch() {
        let square = "POLYGON((0 0,2 0,2 2,0 2,0 0))";
        for (a, b, expected) in [
            (
                square,
                "POLYGON((2 0,4 0,4 2,2 2,2 0))",
                "LINESTRING(2 0,2 2)",
            ),
            (
                square,
                "POLYGON((2 0,2 2,4 2,4 0,2 0))",
                "LINESTRING(2 0,2 2)",
            ),
            (square, "POLYGON((2 2,4 2,4 4,2 4,2 2))", "POINT(2 2)"),
            (square, "LINESTRING(2 2,9 9)", "POINT(2 2)"),
            (
                square,
                "LINESTRING(1 3,3 1,1 1)",
                "GEOMETRYCOLLECTION(LINESTRING(2 1,1 1),POINT(2 2))",
            ),
            (
                "POLYGON((0 0,6 0,6 2,2 2,2 6,0 6,0 0))",
                "POLYGON((2 2,6 2,6 6,1 6,1 5,2 5,2 2))",
                "GEOMETRYCOLLECTION(POLYGON((1 6,2 6,2 5,1 5,1 6)),LINESTRING(6 2,2 2,2 5))",
            ),
            // A hole, and what fills it.
            (
                "POLYGON((0 0,9 0,9 9,0 9,0 0),(3 3,3 6,6 6,6 3,3 3))",
                "POLYGON((3 3,6 3,6 6,3 6,3 3))",
                "LINESTRING(3 3,3 6,6 6,6 3,3 3)",
            ),
            // One part of each touches, another part overlaps.
            (
                "MULTIPOLYGON(((0 0,2 0,2 2,0 2,0 0)),((5 5,7 5,7 7,5 7,5 5)))",
                "MULTIPOLYGON(((2 1,4 1,4 3,2 3,2 1)),((6 6,8 6,8 8,6 8,6 6)))",
                "GEOMETRYCOLLECTION(POLYGON((6 7,7 7,7 6,6 6,6 7)),LINESTRING(2 1,2 2))",
            ),
            // The edge both parts of the first have is inside it, and no line of its own.
            (
                "MULTIPOLYGON(((0 0,2 0,2 2,0 2,0 0)),((2 0,4 0,4 2,2 2,2 0)))",
                "POLYGON((2 0,4 0,4 2,2 2,2 0))",
                "POLYGON((2 2,4 2,4 0,2 0,2 2))",
            ),
            (square, "POLYGON((5 5,6 5,6 6,5 5))", "MULTIPOLYGON EMPTY"),
        ] {
            assert_eq!(op(SetOp::Intersection, a, b), expected, "{a} {b}");
        }
    }

    /// A collection is an argument as any other (#2349).
    #[test]
    fn collections() {
        let c = "GEOMETRYCOLLECTION(POINT(1 1),LINESTRING(0 0,5 5))";
        let p = "POLYGON((0 0,2 0,2 2,0 2,0 0))";
        assert_eq!(
            op(SetOp::Union, c, p),
            "GEOMETRYCOLLECTION(POLYGON((0 0,2 0,2 2,0 2,0 0)),LINESTRING(2 2,5 5))"
        );
        assert_eq!(op(SetOp::Difference, c, p), "LINESTRING(2 2,5 5)");
        assert_eq!(op(SetOp::Difference, p, c), p);
        assert_eq!(op(SetOp::Intersection, c, p), "LINESTRING(0 0,2 2)");
        assert_eq!(
            op(SetOp::SymDifference, p, c),
            "GEOMETRYCOLLECTION(POLYGON((0 0,2 0,2 2,0 2,0 0)),LINESTRING(2 2,5 5))"
        );
        assert_eq!(
            op(SetOp::Intersection, "GEOMETRYCOLLECTION(POINT(1 1))", p),
            "POINT(1 1)"
        );
        // Overlapping members are one area.
        let two =
            "GEOMETRYCOLLECTION(POLYGON((0 0,2 0,2 2,0 2,0 0)),POLYGON((1 0,3 0,3 2,1 2,1 0)))";
        assert_eq!(
            op(SetOp::Intersection, two, "LINESTRING(-1 1,9 1)"),
            "LINESTRING(0 1,3 1)"
        );
        assert_eq!(
            op(SetOp::Difference, "GEOMETRYCOLLECTION EMPTY", p),
            "MULTIPOINT EMPTY"
        );
    }

    /// Lines that run over themselves or each other count once.
    #[test]
    fn repeated_lines() {
        let back = "LINESTRING(0 0,4 0,2 0)";
        assert_eq!(
            op(SetOp::Union, back, "LINESTRING(3 0,5 0)"),
            "MULTILINESTRING((0 0,4 0),(4 0,5 0))"
        );
        assert_eq!(
            op(SetOp::Intersection, back, "LINESTRING(1 0,9 0)"),
            "LINESTRING(1 0,4 0)"
        );
    }

    /// New vertices are the crossings, and a small area beside a very large one stays exact
    /// (#2360). The areas are PostGIS's.
    #[test]
    fn a_small_and_a_very_large_area() {
        use geo::Area;
        let small = "POLYGON((0.3 0.3,1.3 0.35,1.2 1.3,0.33 1.3,0.3 0.3))";
        for s in ["1e5", "1e6", "1e7", "1e9"] {
            let large = format!("POLYGON((0.77 -{s},{s} -{s},{s} {s},0.87 {s},0.77 -{s}))");
            for (a, b, o, expected) in [
                (small, large.as_str(), SetOp::Intersection, 0.41426),
                (large.as_str(), small, SetOp::Intersection, 0.41426),
                (small, large.as_str(), SetOp::Difference, 0.49824),
            ] {
                let area = set_operation(o, &g(a), &g(b)).unsigned_area();
                assert!((area - expected).abs() < 2e-5, "{o:?} {s}: {area}");
            }
        }
        assert_eq!(
            op(
                SetOp::Intersection,
                "POLYGON((0 0,3 0,0 4,0 0))",
                "POLYGON((0 0,4 0,4 1.6,0 1.6,0 0))"
            ),
            "POLYGON((0 1.6,1.7999999999999998 1.6,3 0,0 0,0 1.6))"
        );
    }

    /// On random shapes of a small grid, where touching is common, two geometries intersect when
    /// and only when their intersection is not empty, and the areas and lengths of the four
    /// operations add up.
    #[test]
    fn random_shapes_agree_with_the_relations() {
        use geo::{Area, HasDimensions, Length};
        let length = |g: &Geometry<f64>| -> f64 {
            crate::postgis_processing::lines_of(g)
                .iter()
                .map(|l| geo::Euclidean.length(l))
                .sum()
        };
        let mut state = 7u64;
        let mut next = move |n: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % n
        };
        let mut shape = move || loop {
            let n = 3 + next(5);
            let mut c: Vec<Coord<f64>> = (0..n)
                .map(|_| Coord {
                    x: next(7) as f64,
                    y: next(7) as f64,
                })
                .collect();
            c.dedup();
            if c.len() < 3 {
                continue;
            }
            let shape = if next(3) == 0 {
                Geometry::LineString(LineString(c))
            } else {
                Geometry::Polygon(Polygon::new(LineString(c), vec![]))
            };
            if crate::valid::is_valid(&shape)
                && (shape.unsigned_area() > 0.0 || length(&shape) > 0.0)
            {
                return Geom::new(shape, crate::literal::Crs::Crs84);
            }
        };
        for _ in 0..3000 {
            let (a, b) = (shape(), shape());
            let all = [
                SetOp::Intersection,
                SetOp::Union,
                SetOp::Difference,
                SetOp::SymDifference,
            ];
            let [i, u, d, x] = all.map(|o| set_operation(o, &a, &b));
            let shown = || format!("{} {}\n{}", text(&a.geometry), text(&b.geometry), text(&i));
            assert_eq!(
                crate::fast::intersects(&a, &b),
                !i.is_empty(),
                "{}",
                shown()
            );
            for (r, back) in [
                (&i, SetOp::Intersection),
                (&u, SetOp::Union),
                (&x, SetOp::SymDifference),
            ] {
                let r = r.unsigned_area() + length(r);
                let back = set_operation(back, &b, &a);
                let back = back.unsigned_area() + length(&back);
                assert!((r - back).abs() < 1e-6, "{}", shown());
            }
            let near = |v: f64, w: f64| assert!((v - w).abs() < 1e-6, "{v} {w} {}", shown());
            near(u.unsigned_area(), i.unsigned_area() + x.unsigned_area());
            near(
                a.geometry.unsigned_area(),
                i.unsigned_area() + d.unsigned_area(),
            );
        }
    }

    #[test]
    fn unions_of_many() {
        let union = |members: &str| {
            let group = g(&format!("GEOMETRYCOLLECTION({members})"));
            text(&unary_union(&group.geometry))
        };
        for (members, expected) in [
            (
                "LINESTRING(0 0,10 0),LINESTRING(5 0,15 0),LINESTRING(0 0,10 0)",
                "MULTILINESTRING((0 0,5 0),(5 0,10 0),(10 0,15 0))",
            ),
            (
                "LINESTRING(0 0,10 10),LINESTRING(0 10,10 0)",
                "MULTILINESTRING((0 0,5 5),(5 5,10 10),(0 10,5 5),(5 5,10 0))",
            ),
            // A line that meets itself, one that goes back, and one that only bends.
            (
                "LINESTRING(0 0,10 0,10 10,5 10,5 -5)",
                "MULTILINESTRING((0 0,5 0),(5 0,10 0,10 10,5 10,5 0),(5 0,5 -5))",
            ),
            (
                "LINESTRING(0 0,10 0,5 0)",
                "MULTILINESTRING((0 0,5 0),(5 0,10 0))",
            ),
            ("LINESTRING(0 0,5 5,5 5,10 0)", "LINESTRING(0 0,5 5,10 0)"),
            ("POINT(1 1),POINT(1 1)", "POINT(1 1)"),
            ("POINT(1 1),MULTIPOINT(2 2,1 1)", "MULTIPOINT((1 1),(2 2))"),
            (
                "POINT(1 1),LINESTRING(0 0,3 3),POINT(1 2)",
                "GEOMETRYCOLLECTION(LINESTRING(0 0,3 3),POINT(1 2))",
            ),
            (
                "POLYGON((0 0,10 0,10 10,0 10,0 0)),LINESTRING(5 5,15 5),POINT(1 1)",
                "GEOMETRYCOLLECTION(POLYGON((0 10,10 10,10 0,0 0,0 10)),LINESTRING(10 5,15 5))",
            ),
            // The line runs along an edge that has a new, rounded, vertex.
            (
                "POLYGON((4 5,0 4,5 4,6 6,4 5)),POLYGON((3 6,3.1 1,3.2 6,3 6)),LINESTRING(4 5,0 4)",
                "",
            ),
            ("POINT EMPTY", "MULTIPOINT EMPTY"),
            ("LINESTRING EMPTY", "MULTILINESTRING EMPTY"),
        ] {
            let got = union(members);
            if expected.is_empty() {
                assert!(got.starts_with("POLYGON"), "{members}: {got}");
            } else {
                assert_eq!(got, expected, "{members}");
            }
        }
    }

    /// An area and another version of it, such as one with rounded coordinates, whose holes touch
    /// the outline, in sets of any extent (#2591).
    #[test]
    fn two_versions_of_an_area_keep_its_holes() {
        let mut state = 5_u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1_u64 << 53) as f64
        };
        let at = |x: f64, y: f64| Coord { x, y };
        let mut bad = Vec::new();
        for turn in 0..2_000 {
            let corners = 4 + turn % 5;
            let start = random();
            let mut shell: Vec<Coord<f64>> = (0..corners)
                .map(|i| {
                    let angle = (start + f64::from(i) / f64::from(corners)) * std::f64::consts::TAU;
                    let far = 35.0 + 15.0 * random();
                    at(150_000.0 + far * angle.cos(), 170_000.0 + far * angle.sin())
                })
                .collect();
            // The hole touches a corner, or an edge where the outline has a vertex.
            if turn % 2 == 0 {
                let on = shell[0] + (shell[1] - shell[0]) * (0.2 + 0.6 * random());
                shell.insert(1, on);
            }
            let touch = shell[1];
            let inwards = (at(150_000.0, 170_000.0) - touch) * (0.3 + 0.4 * random());
            let aside = at(-inwards.y, inwards.x) * 0.2;
            let hole = [
                touch,
                touch + inwards + aside,
                touch + inwards - aside,
                touch,
            ];
            shell.push(shell[0]);
            let area = Polygon::new(LineString(shell), vec![LineString(hole.to_vec())]);
            // Millimetres, a corner moved by some of them, or as good as the same.
            let mut other = area.clone();
            let (by, moved) = match turn % 3 {
                0 => (0.0005, at(0.0, 0.0)),
                1 => (0.0005, at(random() * 0.0005, random() * 0.0005)),
                _ => (0.000_000_5, at(0.0, 0.0)),
            };
            other.map_coords_in_place(|c| {
                let round = |v: f64| (v / (2.0 * by)).round() * (2.0 * by);
                match turn % 3 {
                    1 if c == touch => c + moved,
                    1 => c,
                    _ => at(round(c.x), round(c.y)),
                }
            });
            let far = [0.0, 3_000.0, 30_000.0, 300_000.0][(random() * 4.0) as usize];
            let apart = Rect::new(
                at(150_100.0 + far, 170_100.0 + far),
                at(150_200.0 + far, 170_200.0 + far),
            );
            let expected = geo::Area::unsigned_area(&area) + 10_000.0;
            let of_all = unary_union(&Geometry::MultiPolygon(MultiPolygon(vec![
                area,
                other,
                apart.to_polygon(),
            ])));
            let got = geo::Area::unsigned_area(&of_all);
            // The edges are less than 500 m together.
            if (got - expected).abs() > 1.0 || !crate::valid::is_valid(&of_all) {
                bad.push(format!(
                    "{turn} {far}: {got}, not {expected}: {}",
                    text(&of_all)
                ));
            }
        }
        assert!(
            bad.is_empty(),
            "{} {:#?}",
            bad.len(),
            &bad[..bad.len().min(4)]
        );
    }

    /// The hole's corner in one version is within the tolerance of the outline's in the other.
    #[test]
    fn a_corner_moved_by_less_than_a_millimetre_keeps_the_hole() {
        for by in ["", ".00001", ".0001", ".0003", ".0005", ".001", ".01"] {
            let of_all = unary_union(
                &g(&format!(
                    "GEOMETRYCOLLECTION(\
                     POLYGON((150000 170000,150100 170000,150100 170100,150000 170100,\
                     150000 170000),(150000 170000,150060 170020,150020 170060,150000 170000)),\
                     POLYGON((150000{by} 170000{by},150100 170000,150100 170100,150000 170100,\
                     150000{by} 170000{by}),(150000{by} 170000{by},150060 170020,150020 170060,\
                     150000{by} 170000{by})),\
                     POLYGON((290000 240000,290100 240000,290100 240100,290000 240100,\
                     290000 240000)))"
                ))
                .geometry,
            );
            let area = geo::Area::unsigned_area(&of_all);
            assert!((area - 18_400.0).abs() < 0.7, "{by}: {area}");
            assert!(crate::valid::is_valid(&of_all), "{by}: {}", text(&of_all));
        }
    }
}
