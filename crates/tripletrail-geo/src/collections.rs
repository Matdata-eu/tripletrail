//! The DE-9IM matrix of a geometry collection with another geometry (#2391), and of lines with
//! lines or polygons (#2400).
//!
//! `geo` puts every member of a collection in one graph, and members of different kinds then
//! change each other's labels. It also cuts lines at rounded crossings, and what is left of a line
//! is then no longer on it. Here a collection is the union of its members, as in JTS and GEOS 3.13: a place that a polygon has is inside or on the edge of the area, whatever else is there;
//! a place on lines only is their end when an odd number of lines ends there. All segments of
//! both geometries are cut where they meet, and each piece, each side of a piece and each end
//! says where it lies in both.

use crate::fast::{Position, Prepared, matrix};
use crate::literal::Geom;
use crate::segments::{Cut, Segments, Stretch, key, stretch};
use crate::ticking::{fits, tick, tick_over};
use geo::kernels::{Kernel, Orientation, RobustKernel};
use geo::line_intersection::{LineIntersection, line_intersection};
use geo::relate::IntersectionMatrix;
use geo::winding_order::{Winding, WindingOrder};
use geo::{BoundingRect, Coord, CoordsIter, Geometry, Intersects, Line, LineString, Polygon, Rect};
use rstar::primitives::{GeomWithData, Rectangle};
use rstar::{AABB, RTree};
use std::collections::{HashMap, HashSet};

/// What a segment is part of.
#[derive(Clone, Copy)]
enum Part {
    Line,
    /// An edge of the polygon with this number. Its area lies on the left of the edge, on the
    /// right, or on neither side of the edge of a flat ring.
    Edge(usize, [bool; 2]),
}

/// Coordinates in a stretch of [`Boxes`].
const STRETCH: usize = 32;

/// The boxes of the stretches of the lines or rings of a large geometry, in their order, and the
/// side of each ring that its area is on: a join relates one large geometry with many small ones,
/// which each meet a few stretches.
pub struct Boxes(Vec<(Vec<Rect<f64>>, [bool; 2])>);

impl Boxes {
    /// `None` for a small geometry, and for one that is not of lines or of polygons alone.
    pub(crate) fn new(g: &Geometry<f64>) -> Option<Self> {
        let rings = |p: &Polygon<f64>| -> Vec<(Vec<Rect<f64>>, [bool; 2])> {
            rings(p)
                .map(|(r, o)| (boxes(r, STRETCH), sides(r, o)))
                .collect()
        };
        let line = |l: &LineString<f64>| (boxes(l, STRETCH), [false; 2]);
        if g.coords_count() < 4 * STRETCH {
            return None;
        }
        Some(Self(match g {
            Geometry::LineString(l) => vec![line(l)],
            Geometry::MultiLineString(m) => m.0.iter().map(line).collect(),
            Geometry::Polygon(p) => rings(p),
            Geometry::MultiPolygon(m) => m.0.iter().flat_map(rings).collect(),
            _ => return None,
        }))
    }
}

/// The box of each `step` segments of `l`.
fn boxes(l: &LineString<f64>, step: usize) -> Vec<Rect<f64>> {
    let last = l.0.len().saturating_sub(1);
    (0..last)
        .step_by(step)
        .filter_map(|i| {
            let part = &l.0[i..=(i + step).min(last)];
            // A coordinate that is no number has no box: this one is always looked at.
            let known = part.iter().all(|c| c.x.is_finite() && c.y.is_finite());
            let everywhere = Rect::new((f64::MIN, f64::MIN), (f64::MAX, f64::MAX));
            match known {
                true => part.iter().copied().map(|c| Rect::new(c, c)).reduce(around),
                false => Some(everywhere),
            }
        })
        .collect()
}

/// The box around two boxes.
fn around(a: Rect<f64>, b: Rect<f64>) -> Rect<f64> {
    let ((a, c), (b, d)) = ((a.min(), a.max()), (b.min(), b.max()));
    Rect::new((a.x.min(b.x), a.y.min(b.y)), (c.x.max(d.x), c.y.max(d.y)))
}

/// The rings of a polygon, and whether each is the outer one.
fn rings(p: &Polygon<f64>) -> impl Iterator<Item = (&LineString<f64>, bool)> {
    std::iter::once((p.exterior(), true)).chain(p.interiors().iter().map(|r| (r, false)))
}

/// Whether the area is on the left and on the right of the edges of `ring`.
fn sides(ring: &LineString<f64>, outer: bool) -> [bool; 2] {
    match ring.winding_order() {
        Some(order) => {
            let left = (order == WindingOrder::CounterClockwise) == outer;
            [left, !left]
        }
        None => [false; 2],
    }
}

/// The edges of a polygon, or of all polygons of a geometry, for looking up places in it.
enum Area<'a> {
    Own(Prepared),
    Kept(&'a Prepared),
}

impl std::ops::Deref for Area<'_> {
    type Target = Prepared;

    fn deref(&self) -> &Prepared {
        match self {
            Self::Own(p) => p,
            Self::Kept(p) => p,
        }
    }
}

/// The members of both geometries. The first geometry is number 0, the second 1.
#[derive(Default)]
struct Members<'a> {
    lines: Vec<LineString<f64>>,
    /// For each segment of `lines`, the geometry it is of and what it is there.
    parts: Vec<(usize, Part)>,
    /// The geometry that each polygon is of.
    areas: Vec<(usize, Area<'a>)>,
    points: [HashMap<[u64; 2], Coord<f64>>; 2],
    /// Where an odd number of lines ends.
    ends: [HashSet<[u64; 2]>; 2],
    /// For a geometry of lines alone or of polygons alone, where the other one lies: what is
    /// outside of that only meets the other's outside, and is not looked at further.
    window: [Option<Window>; 2],
    cells: Cells,
}

/// Where a geometry lies.
struct Window {
    all: Rect<f64>,
    /// For lines next to a large geometry, the boxes of their segments or stretches.
    parts: Vec<Rect<f64>>,
    /// The segment in each of `parts`, when each holds one.
    segments: Vec<Line<f64>>,
}

impl Window {
    /// Where `g` lies, for the parts of a large geometry or of a small one; `None` when it is
    /// empty.
    fn new(g: &Geometry<f64>, large: bool) -> Option<Self> {
        let lines: &[LineString<f64>] = match g {
            Geometry::LineString(l) if large => std::slice::from_ref(l),
            Geometry::MultiLineString(m) if large => &m.0,
            _ => &[],
        };
        let few = g.coords_count() <= STRETCH;
        let step = if few { 1 } else { STRETCH };
        let segments = lines.iter().filter(|_| few).flat_map(LineString::lines);
        Some(Self {
            all: g.bounding_rect()?,
            parts: lines.iter().flat_map(|l| boxes(l, step)).collect(),
            segments: segments.collect(),
        })
    }

    /// Makes room around it, so that all that leads to a place of the other geometry is inside.
    fn widen(&mut self) -> Rect<f64> {
        let (min, max) = (self.all.min(), self.all.max());
        let size = (max.x - min.x).max(max.y - min.y);
        let far = [min.x, min.y, max.x, max.y].map(f64::abs);
        let room = (size / 2.0).max(far.into_iter().fold(1.0, f64::max) * 1e-9);
        let room = Coord { x: room, y: room };
        self.all = Rect::new(min - room, max + room);
        self.all
    }

    /// Whether what lies in `b` is outside.
    fn leaves_out(&self, b: Rect<f64>) -> bool {
        tick_over(self.parts.len());
        apart(self.all, b)
            || (!self.parts.is_empty() && self.parts.iter().all(|part| apart(*part, b)))
    }

    /// Whether the segment from `a` to `b` is outside.
    fn leaves_out_segment(&self, a: Coord<f64>, b: Coord<f64>) -> bool {
        let around = Rect::new(a, b);
        if self.segments.is_empty() {
            return self.leaves_out(around);
        }
        let side = |s: &Line<f64>, c| RobustKernel::orient2d(s.start, s.end, c);
        // Outside of a segment is also what lies on one side of it.
        apart(self.all, around)
            || self.parts.iter().zip(&self.segments).all(|(part, s)| {
                apart(*part, around) || {
                    let of_a = side(s, a);
                    of_a != Orientation::Collinear && of_a == side(s, b)
                }
            })
    }
}

/// Whether two boxes have no point in common. With a coordinate that is no number they may.
fn apart(a: Rect<f64>, b: Rect<f64>) -> bool {
    let ((a, c), (b, d)) = ((a.min(), a.max()), (b.min(), b.max()));
    d.x < a.x || b.x > c.x || d.y < a.y || b.y > c.y
}

impl<'a> Members<'a> {
    /// `boxes` holds the box of each stretch of the line, when they are known.
    fn add_line(&mut self, of: usize, line: &LineString<f64>, part: Part, boxes: &[Rect<f64>]) {
        let Some(window) = self.window[of].take() else {
            let mut line = line.clone();
            line.0.dedup();
            self.parts.extend(line.lines().map(|_| (of, part)));
            self.lines.push(line);
            return;
        };
        let mut far = false;
        let mut run: Vec<Coord<f64>> = Vec::new();
        let last = line.0.len().saturating_sub(1);
        for (number, i) in (0..last).step_by(STRETCH).enumerate() {
            let stretch = &line.0[i..=(i + STRETCH).min(last)];
            let known = boxes.get(number);
            if known.is_some_and(|b| window.leaves_out(*b)) {
                far = true;
                self.add_run(of, &mut run, part);
                continue;
            }
            for w in stretch.windows(2).filter(|w| w[0] != w[1]) {
                if window.leaves_out_segment(w[0], w[1]) {
                    far = true;
                    self.add_run(of, &mut run, part);
                    continue;
                }
                if run.is_empty() {
                    run.push(w[0]);
                }
                run.push(w[1]);
            }
        }
        self.add_run(of, &mut run, part);
        self.window[of] = Some(window);
        if far {
            let place = match part {
                Part::Line => Position::Interior,
                Part::Edge(_, sides) => {
                    if sides != [false; 2] {
                        self.meets_outside(of, Position::Interior, 2);
                    }
                    Position::Boundary
                }
            };
            self.meets_outside(of, place, 1);
        }
    }

    /// Segments of a line that follow each other.
    fn add_run(&mut self, of: usize, run: &mut Vec<Coord<f64>>, part: Part) {
        if !run.is_empty() {
            self.parts.extend((1..run.len()).map(|_| (of, part)));
            self.lines.push(LineString(std::mem::take(run)));
        }
    }

    /// A place in geometry `of` lies outside the other one.
    fn meets_outside(&mut self, of: usize, place: Position, dimension: u8) {
        let mut places = [Position::Exterior; 2];
        places[of] = place;
        self.cells.meet(places, dimension);
    }

    /// The ends of lines that lie outside the box of the other geometry.
    fn add_far_ends(&mut self) {
        for of in 0..2 {
            let Some(window) = &self.window[of] else {
                continue;
            };
            let far = self.ends[of].iter().any(|end| {
                let at: Coord<f64> = end.map(f64::from_bits).into();
                window.leaves_out_segment(at, at)
            });
            if far {
                self.meets_outside(of, Position::Boundary, 0);
            }
        }
    }

    fn add_polygon(&mut self, of: usize, p: &Polygon<f64>) {
        let Some(prepared) = Prepared::new(&Geometry::Polygon(p.clone())) else {
            return;
        };
        let number = self.areas.len();
        self.areas.push((of, Area::Own(prepared)));
        self.add_edges(of, p, number, &mut [].iter());
    }

    /// Polygons with edges of their own, of which only those near the other geometry are read.
    fn add_parts(&mut self, of: usize, parts: &'a [Geom]) {
        for part in parts {
            tick();
            let (Geometry::Polygon(p), Some(edges)) = (&part.geometry, part.prepared()) else {
                continue;
            };
            let (min, max) = edges.corners();
            let window = self.window[of].as_ref();
            if window.is_some_and(|w| apart(w.all, Rect::new(min, max))) {
                // The union reaches past the other's box here, and so does its edge.
                self.meets_outside(of, Position::Interior, 2);
                self.meets_outside(of, Position::Boundary, 1);
                continue;
            }
            let number = self.areas.len();
            self.areas.push((of, Area::Kept(edges)));
            self.add_edges(of, p, number, &mut [].iter());
        }
    }

    fn add_edges(
        &mut self,
        of: usize,
        p: &Polygon<f64>,
        number: usize,
        known: &mut std::slice::Iter<'_, (Vec<Rect<f64>>, [bool; 2])>,
    ) {
        for (ring, outer) in rings(p) {
            let (boxes, sides) = match known.next() {
                Some((boxes, sides)) => (boxes.as_slice(), *sides),
                None => ([].as_slice(), sides(ring, outer)),
            };
            self.add_line(of, ring, Part::Edge(number, sides), boxes);
        }
    }

    fn add_line_string(&mut self, of: usize, l: &LineString<f64>, boxes: &[Rect<f64>]) {
        let (Some(first), Some(last)) = (l.0.first(), l.0.last()) else {
            return;
        };
        if l.0.iter().all(|c| c == first) {
            self.points[of].insert(key(*first), *first);
            return;
        }
        for end in [first, last] {
            if !self.ends[of].insert(key(*end)) {
                self.ends[of].remove(&key(*end));
            }
        }
        self.add_line(of, l, Part::Line, boxes);
    }

    fn add(&mut self, of: usize, g: &Geometry<f64>) {
        match g {
            Geometry::Point(p) => {
                // An empty point has no coordinates.
                if !p.x().is_nan() {
                    self.points[of].insert(key(p.0), p.0);
                }
            }
            Geometry::MultiPoint(m) => m.0.iter().for_each(|p| self.add(of, &(*p).into())),
            Geometry::Line(l) => self.add(of, &LineString(vec![l.start, l.end]).into()),
            Geometry::LineString(l) => self.add_line_string(of, l, &[]),
            Geometry::MultiLineString(m) => {
                m.0.iter().for_each(|l| self.add(of, &l.clone().into()));
            }
            Geometry::Polygon(p) => self.add_polygon(of, p),
            Geometry::MultiPolygon(m) => m.0.iter().for_each(|p| self.add_polygon(of, p)),
            Geometry::Rect(r) => self.add_polygon(of, &r.to_polygon()),
            Geometry::Triangle(t) => self.add_polygon(of, &t.to_polygon()),
            Geometry::GeometryCollection(c) => c.0.iter().for_each(|g| self.add(of, g)),
        }
    }
}

/// Where a piece of a segment, or its end, lies in one geometry.
#[derive(Clone, Copy, Default)]
struct Place {
    /// Whether the area is on the left and on the right.
    sides: [bool; 2],
    on_edge: bool,
    on_line: bool,
}

impl Place {
    fn in_area(self) -> bool {
        self.sides == [true; 2]
    }

    fn on_area_edge(self) -> bool {
        !self.in_area() && (self.on_edge || self.sides != [false; 2])
    }

    fn position(self) -> Position {
        if self.on_area_edge() {
            Position::Boundary
        } else if self.in_area() || self.on_line {
            Position::Interior
        } else {
            Position::Exterior
        }
    }
}

/// How far apart two crossings on `s` can be computed that are at one place; 0 when `s` itself is
/// hardly longer.
fn rounding(s: Line<f64>) -> f64 {
    let largest = [s.start.x, s.start.y, s.end.x, s.end.y]
        .into_iter()
        .fold(0.0, |a: f64, b| a.max(b.abs()));
    let (gap, d) = (largest * 1e-13, s.delta());
    if d.x.abs().max(d.y.abs()) > 1e3 * gap {
        gap
    } else {
        0.0
    }
}

/// Where `s` enters and leaves `r`.
fn cuts_at(s: Line<f64>, r: Rect<f64>) -> impl Iterator<Item = Cut> {
    let (d, min, max) = (s.delta(), r.min(), r.max());
    let at = [
        (min.x - s.start.x) / d.x,
        (max.x - s.start.x) / d.x,
        (min.y - s.start.y) / d.y,
        (max.y - s.start.y) / d.y,
    ];
    // A division by zero gives no number, or none in between.
    let inside = at.into_iter().filter(|t| *t > 0.0 && *t < 1.0);
    inside.map(move |t| Cut {
        t,
        at: s.start + d * t,
    })
}

/// What the pieces that end at a place say about it, for one geometry.
#[derive(Clone, Copy, Default)]
struct Node {
    on_area_edge: bool,
    in_area: bool,
    on_line: bool,
}

/// The memory a node takes while they are gathered.
const NODE_BYTES: usize = 3 * size_of::<([u64; 2], [Node; 2])>();

/// The highest dimension met in each cell, from 0 for nothing to 3 for an area.
#[derive(Default)]
struct Cells([u8; 9]);

impl Cells {
    fn meet(&mut self, [a, b]: [Position; 2], dimension: u8) {
        let at = |p| match p {
            Position::Interior => 0,
            Position::Boundary => 1,
            Position::Exterior => 2,
        };
        let cell = &mut self.0[3 * at(a) + at(b)];
        *cell = (*cell).max(dimension + 1);
    }
}

/// Finds the polygons that a place is in.
struct Areas<'a> {
    all: &'a [(usize, Area<'a>)],
    tree: RTree<GeomWithData<Rectangle<[f64; 2]>, usize>>,
}

impl<'a> Areas<'a> {
    fn new(all: &'a [(usize, Area<'a>)]) -> Self {
        let boxes = all.iter().enumerate().map(|(i, (_, p))| {
            let (min, max) = p.corners();
            GeomWithData::new(Rectangle::from_corners(min.into(), max.into()), i)
        });
        Self {
            all,
            tree: RTree::bulk_load(boxes.collect()),
        }
    }

    /// The number of each polygon that has `p` inside, and of its geometry.
    fn around(&self, p: Coord<f64>) -> Vec<(usize, usize)> {
        let near = AABB::from_point(p.into());
        let found = self.tree.locate_in_envelope_intersecting(near);
        found
            .filter(|f| {
                tick();
                self.all[f.data].1.position(p) == Position::Interior
            })
            .map(|f| (f.data, self.all[f.data].0))
            .collect()
    }
}

/// The DE-9IM matrix of two geometries, each taken as the union of its members.
pub(crate) fn relate(a: &Geometry<f64>, b: &Geometry<f64>) -> IntersectionMatrix {
    relate_kept([(a, None, None), (b, None, None)], [None; 2])
}

/// As [`relate`], with what the geometries keep.
pub(crate) fn relate_geoms(a: &Geom, b: &Geom) -> IntersectionMatrix {
    // The boxes of a line would leave out edges between two parts as if they were of the edge.
    let boxes = a.parts().is_none() && b.parts().is_none();
    let kept = |g| {
        let g: &Geom = g;
        let boxes = if boxes { g.boxes() } else { None };
        (&g.geometry, g.prepared(), boxes)
    };
    relate_kept([kept(a), kept(b)], [a.parts(), b.parts()])
}

/// A geometry, its edges when it is polygonal, and the boxes of its stretches when it is large.
type KeptGeometry<'a> = (&'a Geometry<f64>, Option<&'a Prepared>, Option<&'a Boxes>);

/// `parts`: the polygons of a geometry whose polygons share edges or overlap ([`Geom::parts`]).
fn relate_kept(both: [KeptGeometry<'_>; 2], parts: [Option<&[Geom]>; 2]) -> IntersectionMatrix {
    let mut members = Members::default();
    // Polygons that overlap cross each other's edges, also those far from the other geometry,
    // which are left out: there it is not known what is inside of what.
    let mut clip: [Option<Rect<f64>>; 2] = [None; 2];
    let collection = |(g, ..): &KeptGeometry<'_>| matches!(g, Geometry::GeometryCollection(_));
    let can_overlap = parts.iter().any(Option::is_some) || both.iter().any(collection);
    for (of, (g, ..)) in both.iter().enumerate() {
        if !matches!(g, Geometry::GeometryCollection(_)) {
            // Without a box the other one is empty, and all of this one is looked at.
            members.window[of] = Window::new(both[1 - of].0, both[of].2.is_some());
            if parts[of].is_some() {
                clip[of] = members.window[of].as_mut().map(Window::widen);
            }
        }
    }
    for (of, (g, edges, boxes)) in both.into_iter().enumerate() {
        if let Some(parts) = parts[of] {
            members.add_parts(of, parts);
            continue;
        }
        let mut boxes = boxes.map_or(&[][..], |b| &b.0).iter();
        let polygons: &[Polygon<f64>] = match g {
            Geometry::Polygon(p) => std::slice::from_ref(p),
            Geometry::MultiPolygon(m) => &m.0,
            _ => &[],
        };
        let lines: &[LineString<f64>] = match g {
            Geometry::LineString(l) => std::slice::from_ref(l),
            Geometry::MultiLineString(m) => &m.0,
            _ => &[],
        };
        match edges {
            Some(edges) if !polygons.is_empty() => {
                let number = members.areas.len();
                members.areas.push((of, Area::Kept(edges)));
                for p in polygons {
                    members.add_edges(of, p, number, &mut boxes);
                }
            }
            _ if !lines.is_empty() => {
                for l in lines {
                    members.add_line_string(of, l, boxes.next().map_or(&[], |b| &b.0));
                }
            }
            _ => members.add(of, g),
        }
    }
    members.add_far_ends();
    let areas = Areas::new(&members.areas);
    let segments = Segments::new(&members.lines);
    // A point on a segment cuts it, which says where the point lies.
    let mut at_points: HashMap<usize, Vec<Coord<f64>>> = HashMap::new();
    for p in members.points.iter().flat_map(HashMap::values) {
        segments.holding(*p, |i| at_points.entry(i).or_default().push(*p));
    }

    let mut cells = std::mem::take(&mut members.cells);
    cells.meet([Position::Exterior; 2], 2);
    let mut nodes: HashMap<[u64; 2], [Node; 2]> = HashMap::new();
    let all = members.lines.iter().flat_map(|l| {
        let first = l.0.first().copied();
        l.lines().map(move |s| (s, Some(s.start) == first))
    });
    // The polygons that the last piece was inside, while that is known. An edge crossed changes it
    // for its polygon; where an edge is only touched, it is looked up again.
    let mut around: Option<Vec<(usize, usize)>> = None;
    for (number, (s, starts)) in all.enumerate() {
        if starts {
            around = None;
        }
        let (own, part) = members.parts[number];
        // Where lines of one geometry meet, or the edges of one polygon, nothing changes.
        let other = |i: usize| {
            let (of, other) = members.parts[i];
            of != own
                || match (part, other) {
                    (Part::Line, Part::Line) => false,
                    (Part::Edge(p, _), Part::Edge(q, _)) => p != q,
                    _ => true,
                }
        };
        let mut cuts = vec![Cut::new(s, s.start), Cut::new(s, s.end)];
        let points = at_points.remove(&number).unwrap_or_default();
        cuts.extend(points.into_iter().map(|p| Cut::new(s, p)));
        let mut along: Vec<(Stretch, usize, bool)> = vec![((cuts[0], cuts[1]), number, true)];
        let (mut touched, mut crossed) = (Vec::new(), Vec::new());
        segments.meeting_some(s, other, |i, t, shared| match shared {
            LineIntersection::Collinear { intersection } => {
                let part = stretch(s, intersection);
                cuts.extend([part.0, part.1]);
                touched.extend([part.0.t, part.1.t]);
                let (d, e) = (s.delta(), t.delta());
                along.push((part, i, d.x * e.x + d.y * e.y > 0.0));
            }
            LineIntersection::SinglePoint {
                intersection,
                is_proper,
            } => {
                // Both segments get the same point.
                let same = if is_proper && i < number {
                    line_intersection(t, s)
                } else {
                    None
                };
                let at = match same {
                    Some(LineIntersection::SinglePoint { intersection, .. }) => intersection,
                    _ => intersection,
                };
                let cut = Cut::new(s, at);
                if let (of, Part::Edge(polygon, _)) = members.parts[i] {
                    if is_proper {
                        crossed.push((cut.t, (polygon, of)));
                    } else {
                        touched.push(cut.t);
                    }
                }
                cuts.push(cut);
            }
        });
        if let Some(known) = clip[own] {
            cuts.extend(cuts_at(s, known));
        }
        cuts.sort_by(|a, b| a.t.total_cmp(&b.t));
        touched.sort_by(f64::total_cmp);
        crossed.sort_by(|a, b| a.0.total_cmp(&b.0));
        let pass = |place: &[Cut], around: &mut Option<Vec<(usize, usize)>>| {
            let (from, to) = (place[0].t, place[place.len() - 1].t);
            let at = touched.partition_point(|t| *t < from);
            if touched.get(at).is_some_and(|t| *t <= to) {
                *around = None;
            }
            let Some(inside) = around else { return };
            let first = crossed.partition_point(|c| c.0 < from);
            for (_, polygon) in crossed[first..].iter().take_while(|c| c.0 <= to) {
                match inside.iter().position(|p| p == polygon) {
                    Some(at) => _ = inside.swap_remove(at),
                    None => inside.push(*polygon),
                }
            }
        };
        // Cuts at one place may have coordinates that differ in the last digit. Where `s` goes from
        // one polygon into the next, their edges are crossed at one place, though rounding can
        // leave a gap.
        let gap = if can_overlap { rounding(s) } else { 0.0 };
        let one_place = |a: &Cut, b: &Cut| {
            let d = b.at - a.at;
            a.t == b.t || d.x.abs().max(d.y.abs()) < gap
        };
        let groups: Vec<&[Cut]> = cuts.chunk_by(one_place).collect();
        for w in groups.windows(2) {
            tick_over(along.len());
            let (from, to) = (w[0][w[0].len() - 1], w[1][0]);
            let middle = (from.at + to.at) / 2.0;
            if clip[own].is_some_and(|known| !known.intersects(&middle)) {
                // The union reaches past the other geometry here, and so does its edge.
                for (place, dimension) in [(Position::Interior, 2), (Position::Boundary, 1)] {
                    let mut places = [Position::Exterior; 2];
                    places[own] = place;
                    cells.meet(places, dimension);
                }
                around = None;
                continue;
            }
            let mut places = [Place::default(); 2];
            let mut edge_of = Vec::new();
            for (part, i, same_way) in &along {
                if part.0.t > from.t || part.1.t < to.t {
                    continue;
                }
                let (of, part) = members.parts[*i];
                match part {
                    Part::Line => places[of].on_line = true,
                    Part::Edge(polygon, [left, right]) => {
                        let sides = if *same_way {
                            [left, right]
                        } else {
                            [right, left]
                        };
                        places[of].on_edge = true;
                        places[of].sides[0] |= sides[0];
                        places[of].sides[1] |= sides[1];
                        edge_of.push(polygon);
                    }
                }
            }
            pass(w[0], &mut around);
            let inside = around.get_or_insert_with(|| areas.around(middle));
            tick_over(inside.len());
            for (polygon, of) in inside.iter() {
                if !edge_of.contains(polygon) {
                    places[*of].sides = [true; 2];
                }
            }
            cells.meet(places.map(Place::position), 1);
            for side in 0..2 {
                let inside = |p: Place| match p.sides[side] {
                    true => Position::Interior,
                    false => Position::Exterior,
                };
                cells.meet(places.map(inside), 2);
            }
            for cut in w[0].iter().chain(w[1]) {
                let node = nodes.entry(key(cut.at)).or_default();
                for (node, place) in node.iter_mut().zip(places) {
                    node.on_area_edge |= place.on_area_edge();
                    node.in_area |= place.in_area();
                    node.on_line |= place.on_line;
                }
            }
            if nodes.len().is_multiple_of(1 << 10) {
                fits(nodes.capacity() * NODE_BYTES);
            }
        }
        pass(groups[groups.len() - 1], &mut around);
    }
    for p in members.points.iter().flat_map(HashMap::values) {
        nodes.entry(key(*p)).or_insert_with(|| {
            let mut node = [Node::default(); 2];
            for (_, of) in areas.around(*p) {
                node[of].in_area = true;
            }
            node
        });
    }
    for (at, node) in &nodes {
        let position = |of: usize| {
            let n = node[of];
            if n.on_area_edge {
                Position::Boundary
            } else if n.in_area {
                Position::Interior
            } else if n.on_line && members.ends[of].contains(at) {
                Position::Boundary
            } else if n.on_line || members.points[of].contains_key(at) {
                Position::Interior
            } else {
                Position::Exterior
            }
        };
        cells.meet([position(0), position(1)], 0);
    }
    let text: String = cells
        .0
        .iter()
        .map(|d| ['F', '0', '1', '2'][usize::from(*d)])
        .collect();
    matrix(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn relation(a: &str, b: &str) -> String {
        let g = |s: &str| Geometry::try_from(wkt::Wkt::<f64>::from_str(s).unwrap()).unwrap();
        crate::fast::text(&relate(&g(a), &g(b)))
    }

    const MIXED: &str = "GEOMETRYCOLLECTION(POINT(8 8),LINESTRING(0 0,4 4),\
                         POLYGON((5 0,7 0,7 2,5 2,5 0)))";

    #[test]
    fn mixed_members() {
        let areas = "MULTIPOLYGON(((0 0,2 0,2 2,0 2,0 0)),((4 4,6 4,6 6,4 6,4 4)))";
        assert_eq!(relation(MIXED, areas), "102F01212");
        assert_eq!(relation(areas, MIXED), "1F2001212");
        let lines = "MULTILINESTRING((0 0,4 0,4 4),(4 4,0 4,0 0))";
        assert_eq!(relation(MIXED, lines), "FF20F11F2");
        assert_eq!(relation(MIXED, MIXED), "2FFF1FFF2");
        assert_eq!(relation(MIXED, "GEOMETRYCOLLECTION EMPTY"), "FF2FF1FF2");
    }

    /// Members that lie next to or over each other are one area.
    #[test]
    fn members_together() {
        let halves = "GEOMETRYCOLLECTION(POLYGON((0 0,1 0,1 2,0 2,0 0)),\
                      POLYGON((1 0,2 0,2 2,1 2,1 0)))";
        assert_eq!(
            relation(halves, "POLYGON((0 0,2 0,2 2,0 2,0 0))"),
            "2FFF1FFF2"
        );
        assert_eq!(relation(halves, "LINESTRING(1 0,1 2)"), "1F2F01FF2");
        assert_eq!(relation(halves, "POINT(1 1)"), "0F2FF1FF2");
        // The line goes on outside the area: only its outer end is an end.
        let tail = "GEOMETRYCOLLECTION(POLYGON((0 0,2 0,2 2,0 2,0 0)),LINESTRING(1 1,3 1))";
        assert_eq!(relation(tail, "POINT(3 1)"), "FF20F1FF2");
        assert_eq!(relation(tail, "POINT(2 1)"), "FF20F1FF2");
        assert_eq!(relation(tail, "POINT(1 1)"), "0F2FF1FF2");
    }

    /// Crossings that are rounded do not move a line off itself (#2400).
    #[test]
    fn lines_at_rounded_crossings() {
        let (a, b) = (
            "MULTILINESTRING((1 2,6 5),(6 2,2 5))",
            "LINESTRING(2 5,6 2)",
        );
        assert_eq!(relation(a, b), "1F1F00FF2");
        let line = "LINESTRING(4 3,1 6,4 5,0 1,6 3)";
        let area = "POLYGON((3 6,3 0,4 0,4 6,3 6))";
        assert_eq!(relation(line, area), "101F00212");
    }

    /// What is left out of a large geometry, as far from the other one, changes nothing.
    #[test]
    fn large_geometries() {
        let round = |n: u32, r: f64| {
            let at = |i: u32| {
                let (y, x) = (f64::from(i % n) * std::f64::consts::TAU / f64::from(n)).sin_cos();
                let r = if i.is_multiple_of(2) { r } else { 0.9 * r };
                Coord::from(((r * x).round(), (r * y).round()))
            };
            LineString::from_iter((0..=n).map(at))
        };
        let (outer, inner) = (round(300, 1000.0), round(200, 500.0));
        let mut open = outer.clone();
        open.0.truncate(290);
        let large: [Geometry<f64>; 3] = [
            Polygon::new(outer, vec![inner.clone()]).into(),
            open.clone().into(),
            geo::MultiLineString(vec![open.clone(), inner]).into(),
        ];
        let geom = |g: Geometry<f64>| Geom::new(g, crate::Crs::Crs84);
        for large in large {
            let all = Geometry::GeometryCollection(geo::GeometryCollection(vec![large.clone()]));
            let large = geom(large);
            assert!(large.boxes().is_some());
            for i in 0..280 {
                // From a corner, or from next to it, to a place inside or outside.
                let from = open.0[i] + Coord::from(((i % 3) as f64, 0.0));
                let to = open.0[(7 * i) % 290] * if i % 2 == 0 { 0.4 } else { 1.2 };
                let mut small: Vec<Geometry<f64>> = vec![
                    LineString(vec![from, to]).into(),
                    LineString(vec![open.0[i], open.0[i + 1], open.0[i + 2], to]).into(),
                    LineString(vec![from, from]).into(),
                ];
                if !matches!(large.geometry, Geometry::Polygon(_)) {
                    small.push(Rect::new(from, to).into());
                }
                for small in small {
                    let whole = crate::fast::text(&relate(&all, &small));
                    let small = geom(small);
                    let ours = crate::fast::text(&relate_geoms(&large, &small));
                    assert_eq!(ours, whole, "{:?}", small.geometry);
                    let turned = crate::fast::text(&relate_geoms(&small, &large));
                    let turned: Vec<char> = turned.chars().collect();
                    let back = [0, 3, 6, 1, 4, 7, 2, 5, 8].map(|i| turned[i]);
                    assert_eq!(back.iter().collect::<String>(), whole);
                }
            }
        }
    }

    /// Random polygons relate as without a collection, and a rectangle in two halves as a whole.
    #[test]
    fn as_without_a_collection() {
        use geo::{Area, GeometryCollection, Relate, coord};
        let mut state = 11u64;
        let mut next = move |n: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % n
        };
        let mut shape = move || loop {
            let n = 3 + next(4);
            let mut c: Vec<Coord<f64>> = (0..n)
                .map(|_| coord! { x: next(7) as f64, y: next(7) as f64 })
                .collect();
            c.dedup();
            let shape = Polygon::new(LineString(c), vec![]);
            if crate::valid::is_valid(&shape.clone().into()) && shape.unsigned_area() > 0.0 {
                return Geometry::Polygon(shape);
            }
        };
        let left: Geometry<f64> = geo::Rect::new((-1.0, -1.0), (3.0, 7.0)).into();
        let right: Geometry<f64> = geo::Rect::new((3.0, -1.0), (7.0, 7.0)).into();
        let whole: Geometry<f64> = geo::Rect::new((-1.0, -1.0), (7.0, 7.0)).into();
        let halves = Geometry::GeometryCollection(GeometryCollection(vec![left, right]));
        for _ in 0..3000 {
            let (a, b) = (shape(), shape());
            let alone = crate::fast::text(&a.relate(&b));
            assert_eq!(crate::fast::text(&relate(&a, &b)), alone, "{a:?} {b:?}");
            assert_eq!(
                crate::fast::text(&relate(&halves, &b)),
                crate::fast::text(&whole.relate(&b)),
                "{b:?}"
            );
        }
    }
}
