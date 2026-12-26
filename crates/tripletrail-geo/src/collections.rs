//! The DE-9IM matrix of a geometry collection with another geometry (#2391).
//!
//! `geo` puts every member of a collection in one graph, and members of different kinds then
//! change each other's labels. Here a collection is the union of its members, as in JTS and GEOS
//! 3.13: a place that a polygon has is inside or on the edge of the area, whatever else is there;
//! a place on lines only is their end when an odd number of lines ends there. All segments of
//! both geometries are cut where they meet, and each piece, each side of a piece and each end
//! says where it lies in both.

use crate::fast::{Position, Prepared, matrix};
use crate::segments::{Cut, Segments, Stretch, key, stretch};
use crate::ticking::{fits, tick, tick_over};
use geo::line_intersection::{LineIntersection, line_intersection};
use geo::relate::IntersectionMatrix;
use geo::winding_order::{Winding, WindingOrder};
use geo::{Coord, Geometry, LineString, Polygon};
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

/// The members of both geometries. The first geometry is number 0, the second 1.
#[derive(Default)]
struct Members {
    lines: Vec<LineString<f64>>,
    /// For each segment of `lines`, the geometry it is of and what it is there.
    parts: Vec<(usize, Part)>,
    /// The geometry that each polygon is of.
    areas: Vec<(usize, Prepared)>,
    points: [HashMap<[u64; 2], Coord<f64>>; 2],
    /// Where an odd number of lines ends.
    ends: [HashSet<[u64; 2]>; 2],
}

impl Members {
    fn add_line(&mut self, of: usize, mut line: LineString<f64>, part: Part) {
        line.0.dedup();
        self.parts.extend(line.lines().map(|_| (of, part)));
        self.lines.push(line);
    }

    fn add_polygon(&mut self, of: usize, p: &Polygon<f64>) {
        let Some(prepared) = Prepared::new(&Geometry::Polygon(p.clone())) else {
            return;
        };
        let number = self.areas.len();
        self.areas.push((of, prepared));
        let rings = std::iter::once((p.exterior(), true));
        for (ring, outer) in rings.chain(p.interiors().iter().map(|r| (r, false))) {
            let sides = match ring.winding_order() {
                Some(order) => {
                    let left = (order == WindingOrder::CounterClockwise) == outer;
                    [left, !left]
                }
                None => [false; 2],
            };
            self.add_line(of, ring.clone(), Part::Edge(number, sides));
        }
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
            Geometry::LineString(l) => {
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
                self.add_line(of, l.clone(), Part::Line);
            }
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
    all: &'a [(usize, Prepared)],
    tree: RTree<GeomWithData<Rectangle<[f64; 2]>, usize>>,
}

impl<'a> Areas<'a> {
    fn new(all: &'a [(usize, Prepared)]) -> Self {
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
    let mut members = Members::default();
    members.add(0, a);
    members.add(1, b);
    let areas = Areas::new(&members.areas);
    let segments = Segments::new(&members.lines);
    // A point on a segment cuts it, which says where the point lies.
    let mut at_points: HashMap<usize, Vec<Coord<f64>>> = HashMap::new();
    for p in members.points.iter().flat_map(HashMap::values) {
        segments.holding(*p, |i| at_points.entry(i).or_default().push(*p));
    }

    let mut cells = Cells::default();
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
        cuts.sort_by(|a, b| a.t.total_cmp(&b.t));
        touched.sort_by(f64::total_cmp);
        crossed.sort_by(|a, b| a.0.total_cmp(&b.0));
        let pass = |t: f64, around: &mut Option<Vec<(usize, usize)>>| {
            if touched.binary_search_by(|x| x.total_cmp(&t)).is_ok() {
                *around = None;
            }
            let Some(inside) = around else { return };
            let first = crossed.partition_point(|c| c.0 < t);
            for (_, polygon) in crossed[first..].iter().take_while(|c| c.0 == t) {
                match inside.iter().position(|p| p == polygon) {
                    Some(at) => _ = inside.swap_remove(at),
                    None => inside.push(*polygon),
                }
            }
        };
        // Cuts at one place may have coordinates that differ in the last digit.
        let groups: Vec<&[Cut]> = cuts.chunk_by(|a, b| a.t == b.t).collect();
        for w in groups.windows(2) {
            tick_over(along.len());
            let (from, to) = (w[0][0], w[1][0]);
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
            pass(from.t, &mut around);
            let inside = around.get_or_insert_with(|| areas.around((from.at + to.at) / 2.0));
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
        pass(1.0, &mut around);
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
            if crate::ticking::is_valid(&shape.clone().into()) && shape.unsigned_area() > 0.0 {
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
