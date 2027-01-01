//! Fast paths for the topological relations, ahead of the full DE-9IM `relate()`.
//!
//! `relate()` builds a topology graph of both geometries for every call. Most spatial joins
//! and selections test a point against a polygon, or ask only whether two geometries
//! intersect; both are answered here with a point-in-polygon test and a segment crossing test
//! against a [`Prepared`] polygon, which indexes the polygon's edges once and is kept with its
//! parsed geometry ([`Geom::prepared`]), so a polygon met by many candidates is prepared once.

use crate::literal::Geom;
use crate::overlay::crossings_fit;
use crate::postgis_processing::{each_line, segments};
use crate::ticking::{Ticking, fits, tick, tick_over, ticking};
use geo::coordinate_position::CoordPos;
use geo::dimensions::Dimensions;
use geo::kernels::{Kernel, Orientation, RobustKernel};
use geo::relate::IntersectionMatrix;
use geo::{
    BoundingRect, Coord, CoordsIter, Geometry, Intersects, Line, LineString, Point, Rect, Relate,
};
use std::str::FromStr;
use std::sync::LazyLock;

/// Where a point lies relative to a geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Position {
    Interior,
    Boundary,
    Exterior,
}

/// The edges of a polygonal geometry (every ring of every polygon), bucketed by horizontal
/// band, for point-in-polygon tests and segment crossing tests that look at the edges near the
/// tested point or segment only.
#[derive(Debug)]
pub struct Prepared {
    edges: Vec<[Coord<f64>; 2]>,
    min: Coord<f64>,
    max: Coord<f64>,
    band_height: f64,
    /// Edge indexes of band `i` are `members[offsets[i]..offsets[i + 1]]`.
    offsets: Vec<u32>,
    members: Vec<u32>,
    valid: std::sync::OnceLock<bool>,
}

/// Edges per band, on average; a polygon with fewer edges has one band.
const EDGES_PER_BAND: usize = 8;
const MAX_BANDS: usize = 1 << 16;
/// How many bands an edge may lie in, on average. Tall edges get fewer bands for it: a
/// band then lists hardly more edges than the ones that any line at its height goes through.
const BANDS_PER_EDGE: usize = 16;

impl Prepared {
    /// The edges of `g`, if it is a non-empty polygon, multipolygon, rectangle or triangle.
    pub(crate) fn new(g: &Geometry<f64>) -> Option<Self> {
        let mut edges = Vec::new();
        let mut ring = |l: &LineString<f64>| {
            edges.extend(l.0.windows(2).map(|w| [w[0], w[1]]));
            // An unclosed ring is closed, as a polygon's ring always is.
            if let (Some(a), Some(b)) = (l.0.first(), l.0.last())
                && a != b
            {
                edges.push([*b, *a]);
            }
        };
        match g {
            Geometry::Polygon(p) => {
                ring(p.exterior());
                p.interiors().iter().for_each(&mut ring);
            }
            Geometry::MultiPolygon(m) => {
                for p in &m.0 {
                    ring(p.exterior());
                    p.interiors().iter().for_each(&mut ring);
                }
            }
            Geometry::Rect(r) => ring(r.to_polygon().exterior()),
            Geometry::Triangle(t) => ring(t.to_polygon().exterior()),
            _ => return None,
        }
        let rect = g.bounding_rect()?;
        if edges.is_empty() {
            return None;
        }
        let tall = rect.max().y - rect.min().y;
        tick_over(edges.len());
        let mut bands = (edges.len() / EDGES_PER_BAND).clamp(1, MAX_BANDS);
        if bands > 1 {
            // How many edges a horizontal line goes through, on average.
            let met = edges.iter().map(|e| (e[1].y - e[0].y).abs()).sum::<f64>() / tall;
            let most = (edges.len() * BANDS_PER_EDGE) as f64 / met;
            bands = bands.min(most as usize).max(1);
        }
        let height = tall / bands as f64;
        let mut prepared = Self {
            edges,
            min: rect.min(),
            max: rect.max(),
            band_height: if height > 0.0 { height } else { 1.0 },
            offsets: vec![0; bands + 1],
            members: Vec::new(),
            valid: std::sync::OnceLock::new(),
        };
        let mut counts = vec![0u32; bands];
        for e in &prepared.edges {
            tick();
            let (lo, hi) = prepared.bands_of(e[0].y.min(e[1].y), e[0].y.max(e[1].y));
            for c in &mut counts[lo..=hi] {
                *c += 1;
            }
        }
        let mut total = 0u32;
        for (i, c) in counts.iter().enumerate() {
            prepared.offsets[i] = total;
            total += c;
        }
        prepared.offsets[bands] = total;
        fits(size_of_val(prepared.edges.as_slice()) + total as usize * size_of::<u32>());
        prepared.members = vec![0; total as usize];
        let mut fill = prepared.offsets.clone();
        for (k, e) in prepared.edges.iter().enumerate() {
            tick();
            let (lo, hi) = prepared.bands_of(e[0].y.min(e[1].y), e[0].y.max(e[1].y));
            for slot in &mut fill[lo..=hi] {
                prepared.members[*slot as usize] = k as u32;
                *slot += 1;
            }
        }
        Some(prepared)
    }

    /// Whether `g`, the geometry of these edges, is valid: every edge then has the inside on one
    /// side only. Parts that share an edge, overlap, or fill each other's holes are not.
    fn is_valid(&self, g: &Geometry<f64>) -> bool {
        *self.valid.get_or_init(|| crate::valid::is_valid(g))
    }

    fn band_count(&self) -> usize {
        self.offsets.len() - 1
    }

    fn band(&self, y: f64) -> usize {
        let b = ((y - self.min.y) / self.band_height).floor();
        if b.is_nan() || b < 0.0 {
            0
        } else {
            (b as usize).min(self.band_count() - 1)
        }
    }

    /// The bands an edge or segment spanning `lo..=hi` in y falls in.
    fn bands_of(&self, lo: f64, hi: f64) -> (usize, usize) {
        (self.band(lo), self.band(hi))
    }

    fn edges_in(&self, band: usize) -> impl Iterator<Item = &[Coord<f64>; 2]> {
        let (s, e) = (self.offsets[band] as usize, self.offsets[band + 1] as usize);
        self.members[s..e].iter().map(|&k| &self.edges[k as usize])
    }

    /// Where `p` lies: inside, on an edge, or outside (even-odd rule over all rings, which is
    /// the polygon's interior for valid polygons and multipolygons).
    pub(crate) fn position(&self, p: Coord<f64>) -> Position {
        if p.x < self.min.x || p.x > self.max.x || p.y < self.min.y || p.y > self.max.y {
            return Position::Exterior;
        }
        let mut inside = false;
        let edges = self.edges_in(self.band(p.y));
        tick_over(edges.size_hint().0);
        for [a, b] in edges {
            let (a, b) = (*a, *b);
            // On the edge: collinear and within its bounding box.
            if p.x >= a.x.min(b.x)
                && p.x <= a.x.max(b.x)
                && p.y >= a.y.min(b.y)
                && p.y <= a.y.max(b.y)
                && RobustKernel::orient2d(a, b, p) == Orientation::Collinear
            {
                return Position::Boundary;
            }
            // Ray to +x, half-open in y so a vertex on the ray counts once.
            if (a.y > p.y) != (b.y > p.y) {
                let o = RobustKernel::orient2d(a, b, p);
                let right = if b.y > a.y {
                    o == Orientation::CounterClockwise
                } else {
                    o == Orientation::Clockwise
                };
                if right {
                    inside = !inside;
                }
            }
        }
        if inside {
            Position::Interior
        } else {
            Position::Exterior
        }
    }

    /// Whether segment `s` meets an edge of the polygon (touching counts).
    pub(crate) fn segment_meets_edge(&self, s: Line<f64>) -> bool {
        let (lo, hi) = (s.start.y.min(s.end.y), s.start.y.max(s.end.y));
        if hi < self.min.y || lo > self.max.y {
            return false;
        }
        if s.start.x.max(s.end.x) < self.min.x || s.start.x.min(s.end.x) > self.max.x {
            return false;
        }
        let (b0, b1) = self.bands_of(lo, hi);
        // An edge spanning several bands is met once per band: fine for a yes/no answer.
        (b0..=b1).any(|b| {
            let mut edges = self.edges_in(b);
            tick_over(edges.size_hint().0);
            edges.any(|[a, c]| Line::new(*a, *c).intersects(&s))
        })
    }

    /// Calls `f` with the edges in the bands of `s`: every edge that meets `s` is among them,
    /// some more than once.
    pub(crate) fn edges_near(&self, s: Line<f64>, mut f: impl FnMut(Line<f64>)) {
        let (lo, hi) = (s.start.y.min(s.end.y), s.start.y.max(s.end.y));
        if hi < self.min.y
            || lo > self.max.y
            || s.start.x.max(s.end.x) < self.min.x
            || s.start.x.min(s.end.x) > self.max.x
        {
            return;
        }
        let (b0, b1) = self.bands_of(lo, hi);
        for band in b0..=b1 {
            let edges = self.edges_in(band);
            tick_over(edges.size_hint().0);
            for [a, b] in edges {
                f(Line::new(*a, *b));
            }
        }
    }

    /// How segment `s` meets the edges of the polygon.
    fn meeting(&self, s: Line<f64>) -> Meeting {
        let (lo, hi) = (s.start.y.min(s.end.y), s.start.y.max(s.end.y));
        let (left, right) = (s.start.x.min(s.end.x), s.start.x.max(s.end.x));
        if hi < self.min.y || lo > self.max.y || right < self.min.x || left > self.max.x {
            return Meeting::default();
        }
        let mut found = Meeting::default();
        let (b0, b1) = self.bands_of(lo, hi);
        for [a, b] in (b0..=b1).flat_map(|band| self.edges_in(band)) {
            tick();
            let edge = Line::new(*a, *b);
            if !edge.intersects(&s) {
                continue;
            }
            use Orientation::Collinear;
            let of = |l: Line<f64>, p| RobustKernel::orient2d(l.start, l.end, p);
            let (a_of_s, b_of_s) = (of(s, *a), of(s, *b));
            let (s_of_e, e_of_e) = (of(edge, s.start), of(edge, s.end));
            let ends = [a_of_s, b_of_s, s_of_e, e_of_e];
            if ends.iter().all(|o| *o == Collinear) {
                found.along = true;
            } else if ends.contains(&Collinear) {
                found.touches = true;
            } else {
                found.crosses = true;
            }
        }
        found
    }

    /// Whether some edge of the polygon meets some edge of `other`.
    fn edges_meet(&self, other: &Prepared) -> bool {
        let (small, large) = if self.edges.len() <= other.edges.len() {
            (self, other)
        } else {
            (other, self)
        };
        small
            .edges
            .iter()
            .any(|[a, b]| large.segment_meets_edge(Line::new(*a, *b)))
    }

    /// The corners of the box around the edges.
    pub(crate) fn corners(&self) -> (Coord<f64>, Coord<f64>) {
        (self.min, self.max)
    }

    /// One vertex of each ring: if no edges cross, each ring lies wholly on one side.
    fn ring_vertices(&self) -> impl Iterator<Item = Coord<f64>> + '_ {
        // Every edge's start is a vertex; checking all of them is cheap and covers every ring.
        self.edges.iter().map(|e| e[0])
    }
}

/// How a line meets the edges of a polygon.
#[derive(Default, Clone, Copy)]
struct Meeting {
    /// It goes through an edge, between the ends of both: from the inside to the outside.
    crosses: bool,
    /// It meets an edge at an end of one of the two.
    touches: bool,
    /// It lies on the same line as an edge that it meets.
    along: bool,
}

/// Position of `p` relative to a line string: its boundary is its two end points unless it is
/// closed (then it has none).
pub(crate) fn position_on_line(l: &LineString<f64>, p: Coord<f64>) -> Position {
    let n = l.0.len();
    if n == 0 {
        return Position::Exterior;
    }
    tick_over(n);
    let closed = n > 1 && l.0[0] == l.0[n - 1];
    if !closed && (p == l.0[0] || p == l.0[n - 1]) {
        return Position::Boundary;
    }
    if n == 1 {
        return if p == l.0[0] {
            Position::Interior
        } else {
            Position::Exterior
        };
    }
    let on = l.0.windows(2).any(|w| {
        let (a, b) = (w[0], w[1]);
        p.x >= a.x.min(b.x)
            && p.x <= a.x.max(b.x)
            && p.y >= a.y.min(b.y)
            && p.y <= a.y.max(b.y)
            && RobustKernel::orient2d(a, b, p) == Orientation::Collinear
    });
    if on {
        Position::Interior
    } else {
        Position::Exterior
    }
}

#[allow(
    clippy::expect_used,
    reason = "called only with constant DE-9IM patterns"
)]
pub(crate) fn matrix(s: &str) -> IntersectionMatrix {
    IntersectionMatrix::from_str(s).expect("valid DE-9IM matrix")
}

/// The matrix as text, row by row: the interior, boundary and exterior of the first geometry.
pub(crate) fn text(m: &IntersectionMatrix) -> String {
    let places = [CoordPos::Inside, CoordPos::OnBoundary, CoordPos::Outside];
    let cells = places.iter().flat_map(|i| places.map(|j| m.get(*i, j)));
    cells.map(letter).collect()
}

/// A dimension as DE-9IM writes it.
fn letter(d: Dimensions) -> char {
    match d {
        Dimensions::Empty => 'F',
        Dimensions::ZeroDimensional => '0',
        Dimensions::OneDimensional => '1',
        Dimensions::TwoDimensional => '2',
    }
}

/// DE-9IM matrices of a point (first) against a polygon, a line and a point.
static POINT_POLYGON: LazyLock<[IntersectionMatrix; 3]> = LazyLock::new(|| {
    [
        matrix("0FFFFF212"),
        matrix("F0FFFF212"),
        matrix("FF0FFF212"),
    ]
});
static POINT_LINE: LazyLock<[IntersectionMatrix; 3]> = LazyLock::new(|| {
    [
        matrix("0FFFFF102"),
        matrix("F0FFFF102"),
        matrix("FF0FFF102"),
    ]
});
/// A closed line string has no boundary.
static POINT_RING: LazyLock<[IntersectionMatrix; 3]> = LazyLock::new(|| {
    [
        matrix("0FFFFF1F2"),
        matrix("0FFFFF1F2"),
        matrix("FF0FFF1F2"),
    ]
});
static POINT_POINT: LazyLock<[IntersectionMatrix; 2]> =
    LazyLock::new(|| [matrix("0FFFFFFF2"), matrix("FF0FFF0F2")]);

fn pick(m: &[IntersectionMatrix; 3], p: Position) -> IntersectionMatrix {
    m[match p {
        Position::Interior => 0,
        Position::Boundary => 1,
        Position::Exterior => 2,
    }]
    .clone()
}

fn transpose(m: IntersectionMatrix) -> IntersectionMatrix {
    let cells: Vec<char> = text(&m).chars().collect();
    let turned: String = [0, 3, 6, 1, 4, 7, 2, 5, 8]
        .map(|i| cells[i])
        .iter()
        .collect();
    matrix(&turned)
}

/// The DE-9IM matrix of a point against `other`, if a fast path covers `other`.
/// Where `c` lies in the union of polygons; `None` on the edge of two, which can be inside.
fn position_in_parts(parts: &[Geom], c: Coord<f64>) -> Option<Position> {
    let mut edges = 0;
    for p in parts.iter().filter_map(Geom::prepared) {
        match p.position(c) {
            Position::Interior => return Some(Position::Interior),
            Position::Boundary => edges += 1,
            Position::Exterior => {}
        }
    }
    match edges {
        0 => Some(Position::Exterior),
        1 => Some(Position::Boundary),
        _ => None,
    }
}

fn point_matrix(p: Point<f64>, other: &Geom) -> Option<IntersectionMatrix> {
    let c = p.0;
    Some(match &other.geometry {
        Geometry::Point(q) => POINT_POINT[usize::from(q.0 != c)].clone(),
        Geometry::LineString(l) if l.0.len() >= 2 => {
            let closed = l.0[0] == l.0[l.0.len() - 1];
            let table = if closed { &POINT_RING } else { &POINT_LINE };
            pick(table, position_on_line(l, c))
        }
        Geometry::Polygon(_) | Geometry::MultiPolygon(_) | Geometry::Rect(_) => {
            let at = match other.parts() {
                None => other.prepared()?.position(c),
                Some(parts) => position_in_parts(parts, c)?,
            };
            pick(&POINT_POLYGON, at)
        }
        _ => return None,
    })
}

/// Whether `geo`'s `relate` can be wrong for `g`: it mixes up the members of a collection
/// (#2391), and cuts lines at rounded crossings (#2400).
fn needs_own_relate(g: &Geometry<f64>) -> bool {
    matches!(
        g,
        Geometry::GeometryCollection(_)
            | Geometry::Line(_)
            | Geometry::LineString(_)
            | Geometry::MultiLineString(_)
    )
}

/// The DE-9IM matrix of two geometries, for the functions that show it: [`relate`], but an area
/// that is not valid is the union of its parts, also where they share an edge.
pub(crate) fn matrix_of(a: &Geom, b: &Geom) -> IntersectionMatrix {
    let valid = |g: &Geom| polygonal(g).is_none_or(|p| p.is_valid(&g.geometry));
    if a.parts().is_some() || b.parts().is_some() || (valid(a) && valid(b)) {
        return relate(a, b);
    }
    let (a, b) = (&a.geometry, &b.geometry);
    if needs_own_relate(a) || needs_own_relate(b) {
        return crate::collections::relate(a, b);
    }
    relate_geometries(a, b)
}

/// `a.relate(b)`, through a fast path when one side is a point.
pub(crate) fn relate(a: &Geom, b: &Geom) -> IntersectionMatrix {
    if let Geometry::Point(p) = &a.geometry
        && let Some(m) = point_matrix(*p, b)
    {
        return m;
    }
    if let Geometry::Point(p) = &b.geometry
        && let Some(m) = point_matrix(*p, a)
    {
        return transpose(m);
    }
    // `geo` counts an end that two lines share as boundary.
    let of_lines = |g: &Geom| {
        matches!(
            g.geometry,
            Geometry::MultiLineString(_) | Geometry::GeometryCollection(_)
        )
    };
    if crate::predicate::apart(a, b) && !of_lines(a) && !of_lines(b) {
        return disjoint(a, b);
    }
    if a.parts().is_some() || b.parts().is_some() {
        return crate::collections::relate_geoms(a, b);
    }
    if let Some(m) = apart_rings(a, b) {
        return m;
    }
    // Exact, also for a line, and without a graph.
    if let Some(m) = line_matrix(a, b) {
        return m;
    }
    if let Some(m) = line_matrix(b, a) {
        return transpose(m);
    }
    if needs_own_relate(&a.geometry) || needs_own_relate(&b.geometry) {
        return crate::collections::relate_geoms(a, b);
    }
    let (na, nb) = (a.geometry.coords_count(), b.geometry.coords_count());
    if na.max(nb) >= PREPARE_COORDS {
        if let Some(m) = nearby_parts(a, b) {
            return m;
        }
        if let Some(m) = nearby_parts(b, a) {
            return transpose(m);
        }
        return if na >= nb {
            with_graph(a, &b.geometry)
        } else {
            transpose(with_graph(b, &a.geometry))
        };
    }
    a.geometry.relate(&b.geometry)
}

/// Whether two geometries share a point: `geo` compares all parts of one with those of the other,
/// [`relate_geometries`] only those near each other.
pub(crate) fn meet(a: &Geometry<f64>, b: &Geometry<f64>) -> bool {
    let pairs = a.coords_count().saturating_mul(b.coords_count());
    tick_over(pairs);
    if pairs <= 1 << 20 {
        a.intersects(b)
    } else {
        relate_geometries(a, b).is_intersects()
    }
}

/// `a.relate(b)` in the plane, which stops with the call it runs in.
pub(crate) fn relate_geometries(a: &Geometry<f64>, b: &Geometry<f64>) -> IntersectionMatrix {
    if a.coords_count().max(b.coords_count()) < PREPARE_COORDS {
        return a.relate(b);
    }
    graph_fits(a);
    graph_fits(b);
    pair_fits(a, b);
    ticking(a).relate(&ticking(b))
}

/// What `geo` holds of an edge, and of a place where two cross, while it relates.
const EDGE_BYTES: usize = 600;
const CROSSING_BYTES: usize = 800;

/// So many pairs of edges are no matter, even when all of them cross.
const FEW_PAIRS: usize = (128 << 20) / CROSSING_BYTES;

/// Stops the call when the places where `g` crosses itself don't fit in its memory. `true` when
/// they are no matter.
fn graph_fits(g: &Geometry<f64>) -> bool {
    let n = g.coords_count();
    n.saturating_mul(n) / 2 <= FEW_PAIRS || crossings_fit(&segments(g), EDGE_BYTES, CROSSING_BYTES)
}

/// [`graph_fits`] for where `a` and `b` cross.
fn pair_fits(a: &Geometry<f64>, b: &Geometry<f64>) {
    let (na, nb) = (a.coords_count(), b.coords_count());
    if na.saturating_mul(nb) <= FEW_PAIRS {
        return;
    }
    let (small, large) = if na <= nb { (a, b) } else { (b, a) };
    let Some(place) = small.bounding_rect() else {
        return;
    };
    // Only what lies near the smaller one can cross it. Counted first: a large geometry is related
    // with many small ones.
    let (min, max) = (place.min(), place.max());
    let is_near = |s: &[Coord<f64>]| {
        let (a, b) = (s[0], s[1]);
        (a.x.min(b.x) <= max.x)
            & (a.x.max(b.x) >= min.x)
            & (a.y.min(b.y) <= max.y)
            & (a.y.max(b.y) >= min.y)
    };
    let mut count = 0;
    each_line(large, &mut |l| {
        count +=
            l.0.windows(2)
                .map(|s| usize::from(is_near(s)))
                .sum::<usize>();
    });
    if count.saturating_mul(na.min(nb)) <= FEW_PAIRS {
        return;
    }
    let mut near = segments(small);
    each_line(large, &mut |l| {
        let found = l.0.windows(2).filter(|s| is_near(s));
        near.extend(found.map(|s| Line::new(s[0], s[1])));
    });
    crossings_fit(&near, EDGE_BYTES, CROSSING_BYTES);
}

/// The DE-9IM matrix of two geometries whose bounding boxes do not meet: each lies in the
/// exterior of the other.
fn disjoint(a: &Geom, b: &Geom) -> IntersectionMatrix {
    use geo::HasDimensions;
    let (a, b) = (&a.geometry, &b.geometry);
    let s: String = [
        'F',
        'F',
        letter(a.dimensions()),
        'F',
        'F',
        letter(a.boundary_dimensions()),
        letter(b.dimensions()),
        letter(b.boundary_dimensions()),
        '2',
    ]
    .into_iter()
    .collect();
    matrix(&s)
}

/// The DE-9IM matrix of a line string against a polygonal geometry, when the line stays clear
/// of its edges or goes through one (#2273). A line that only touches the boundary, or runs
/// along it, gives `None`: the caller computes the relation. So does an area that is not valid:
/// a line that goes through an edge between two parts stays inside.
fn line_matrix(line: &Geom, area: &Geom) -> Option<IntersectionMatrix> {
    let Geometry::LineString(l) = &line.geometry else {
        return None;
    };
    let (first, last) = (*l.0.first()?, *l.0.last()?);
    // A line of one place only is a point.
    l.0.iter().any(|c| *c != first).then_some(())?;
    let p = polygonal(area)?;
    let mut crosses = false;
    let mut touches = false;
    for s in l.lines() {
        let m = p.meeting(s);
        if m.along {
            return None;
        }
        crosses |= m.crosses;
        touches |= m.touches;
    }
    if (touches && !crosses) || !p.is_valid(&area.geometry) {
        return None;
    }
    let ends = [p.position(first), p.position(last)];
    // A closed line has no boundary.
    let end = |at: Position| {
        if first != last && ends.contains(&at) {
            '0'
        } else {
            'F'
        }
    };
    let inside = crosses || ends[0] == Position::Interior;
    let outside = crosses || ends[0] == Position::Exterior;
    let s: String = [
        if inside { '1' } else { 'F' },
        if crosses { '0' } else { 'F' },
        if outside { '1' } else { 'F' },
        end(Position::Interior),
        end(Position::Boundary),
        end(Position::Exterior),
        '2',
        '1',
        '2',
    ]
    .into_iter()
    .collect();
    Some(matrix(&s))
}

/// The DE-9IM matrix of `a` against a multipolygon, from the parts whose bounding box meets that
/// of `a` (#2273). The others lie in the exterior of `a`, which changes two cells only. `None`
/// when no part is left out.
fn nearby_parts(a: &Geom, b: &Geom) -> Option<IntersectionMatrix> {
    let Geometry::MultiPolygon(parts) = &b.geometry else {
        return None;
    };
    let r = a.geometry.bounding_rect()?;
    let near: Vec<geo::Polygon<f64>> = parts
        .iter()
        .filter(|p| p.bounding_rect().is_some_and(|q| q.intersects(&r)))
        .cloned()
        .collect();
    if near.len() == parts.0.len() {
        return None;
    }
    let near = Geom::new(
        Geometry::MultiPolygon(geo::MultiPolygon(near)),
        b.crs.clone(),
    );
    let m = if near.geometry.bounding_rect().is_none() {
        disjoint(a, b)
    } else {
        relate_geometries(&a.geometry, &near.geometry)
    };
    let mut s = text(&m);
    s.replace_range(6..8, "21");
    Some(matrix(&s))
}

/// Geometries with at least this many coordinates keep their topology graph for `relate`.
const PREPARE_COORDS: usize = 256;
/// Topology graphs kept per thread.
const GRAPHS_KEPT: usize = 8;

enum Graph {
    Plain(geo::PreparedGeometry<'static, Geometry<f64>, f64>),
    /// Of a geometry with at least [`LARGE`] coordinates.
    Ticking(geo::PreparedGeometry<'static, Geometry<Ticking>, Ticking>),
}

const LARGE: usize = 1 << 12;

/// A geometry by its address, with its graph and [`stretches`].
struct Kept {
    key: usize,
    geometry: Geometry<f64>,
    graph: Graph,
    stretches: Vec<Rect<f64>>,
}

thread_local! {
    /// The topology graphs of the large geometries this thread related last, by address
    /// (#703): a spatial join relates one large polygon with many candidates, and `relate`
    /// would build its graph, with an index of its segments, every time. A graph is not
    /// `Send`, hence per thread. The address only finds the entry: it is used only if its
    /// geometry is equal, so a geometry dropped and another allocated at its address is
    /// never mistaken for it: each entry has a copy of its geometry beside the graph.
    static GRAPHS: std::cell::RefCell<Vec<Kept>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// So many edges in a row have one box in [`stretches`].
const STRETCH: usize = 64;

/// The boxes of the parts of a geometry's lines: a large geometry is related with many small ones,
/// and these tell quickly that few of its edges are near.
fn stretches(g: &Geometry<f64>) -> Vec<Rect<f64>> {
    let mut out = Vec::new();
    each_line(g, &mut |l| {
        let mut at = 0;
        while at + 1 < l.0.len() {
            let end = (at + STRETCH).min(l.0.len() - 1);
            out.extend(coordinates_box(&l.0[at..=end]));
            at = end;
        }
    });
    out
}

fn coordinates_box(all: &[Coord<f64>]) -> Option<Rect<f64>> {
    let first = *all.first()?;
    let (min, max) = all.iter().fold((first, first), |(min, max), c| {
        let low = geo::coord! { x: min.x.min(c.x), y: min.y.min(c.y) };
        let high = geo::coord! { x: max.x.max(c.x), y: max.y.max(c.y) };
        (low, high)
    });
    Some(Rect::new(min, max))
}

/// `g.relate(other)` through the graph kept of `g`.
fn with_graph(g: &Geom, other: &Geometry<f64>) -> IntersectionMatrix {
    let key = std::ptr::from_ref(g) as usize;
    graph_fits(other);
    GRAPHS.with_borrow_mut(|graphs| {
        let at = graphs
            .iter()
            .position(|kept| kept.key == key && kept.geometry == g.geometry);
        let at = match at {
            Some(i) => i,
            None if !graph_fits(&g.geometry) => {
                // Too much to keep after the call.
                pair_fits(&g.geometry, other);
                return ticking(&g.geometry).relate(&ticking(other));
            }
            None => {
                let graph = if g.geometry.coords_count() < LARGE {
                    Graph::Plain(geo::PreparedGeometry::from(g.geometry.clone()))
                } else {
                    Graph::Ticking(geo::PreparedGeometry::from(ticking(&g.geometry)))
                };
                if graphs.len() == GRAPHS_KEPT {
                    graphs.remove(0);
                }
                graphs.push(Kept {
                    key,
                    geometry: g.geometry.clone(),
                    graph,
                    stretches: stretches(&g.geometry),
                });
                graphs.len() - 1
            }
        };
        let near = |place: Rect<f64>| {
            let near = graphs[at].stretches.iter().filter(|r| r.intersects(&place));
            near.count() * STRETCH
        };
        let near = other.bounding_rect().map_or(0, near);
        if near.saturating_mul(other.coords_count()) > FEW_PAIRS {
            pair_fits(&g.geometry, other);
        }
        match &graphs[at].graph {
            Graph::Plain(graph) if other.coords_count() < LARGE => graph.relate(other),
            Graph::Plain(_) => ticking(&g.geometry).relate(&ticking(other)),
            Graph::Ticking(graph) => graph.relate(&ticking(other)),
        }
    })
}

fn polygonal(g: &Geom) -> Option<&Prepared> {
    match &g.geometry {
        Geometry::Polygon(_) | Geometry::MultiPolygon(_) | Geometry::Rect(_) => g.prepared(),
        _ => None,
    }
}

/// The DE-9IM matrix of two polygonal geometries whose boundaries do not meet (#703): every
/// ring then lies wholly inside or outside the other geometry, so the positions of the rings'
/// vertices give the matrix. In a spatial join of two coverages most candidate pairs are a
/// polygon inside a much larger one, and `relate` would build a graph of the large one each
/// time. `None` when the boundaries meet, or a geometry is not polygonal.
fn apart_rings(a: &Geom, b: &Geom) -> Option<IntersectionMatrix> {
    let (pa, pb) = (polygonal(a)?, polygonal(b)?);
    if pa.edges_meet(pb) {
        return None;
    }
    // Where each geometry's rings lie relative to the other: in its interior, outside it.
    let sides = |p: &Prepared, other: &Prepared| {
        let (mut inside, mut outside) = (false, false);
        for c in p.ring_vertices() {
            match other.position(c) {
                Position::Interior => inside = true,
                Position::Exterior => outside = true,
                // A vertex on the other's boundary: the boundaries meet after all.
                Position::Boundary => return None,
            }
        }
        Some((inside, outside))
    };
    let (a_in, a_out) = sides(pa, pb)?;
    let (b_in, b_out) = sides(pb, pa)?;
    let d = |yes: bool, dim: char| if yes { dim } else { 'F' };
    let s: String = [
        d(a_in || b_in, '2'),
        d(b_in, '1'),
        d(a_out || b_in, '2'),
        d(a_in, '1'),
        'F',
        d(a_out, '1'),
        d(b_out || a_in, '2'),
        d(b_out, '1'),
        '2',
    ]
    .into_iter()
    .collect();
    Some(matrix(&s))
}

/// Whether `a` and `b` intersect, without the full DE-9IM matrix when one of them is a
/// polygon and the other a point, a line or a polygon.
pub(crate) fn intersects(a: &Geom, b: &Geom) -> bool {
    if let Some(parts) = a.parts() {
        let mut near = parts.iter().filter(|p| !crate::predicate::apart(p, b));
        return near.any(|p| intersects(p, b));
    }
    if b.parts().is_some() {
        return intersects(b, a);
    }
    if let Some(v) = intersects_fast(a, b).or_else(|| intersects_fast(b, a)) {
        return v;
    }
    relate(a, b).is_intersects()
}

/// Whether some vertex of `inner` lies outside the polygonal `outer` (false if `outer` is not
/// a polygon): then `inner` is not within, nor covered by, `outer`.
pub(crate) fn vertex_outside(inner: &Geom, outer: &Geom) -> bool {
    if let Some(parts) = outer.parts() {
        let outside = |c| position_in_parts(parts, c) == Some(Position::Exterior);
        return inner.geometry.coords_iter().any(outside);
    }
    let Some(p) = (match &outer.geometry {
        Geometry::Polygon(_) | Geometry::MultiPolygon(_) | Geometry::Rect(_) => outer.prepared(),
        _ => None,
    }) else {
        return false;
    };
    inner
        .geometry
        .coords_iter()
        .any(|c| p.position(c) == Position::Exterior)
}

/// Whether the points or lines `inner` lie in the interior of the polygonal `outer`: every
/// vertex inside, and no segment meeting an edge of `outer` (touching counts), so no part of
/// `inner` reaches the boundary or the outside. Then `outer` contains and covers `inner`.
/// False when that is not shown (polygonal or empty `inner`, a vertex on or outside the
/// boundary, a segment meeting an edge): the caller then computes the relation.
pub(crate) fn in_interior(inner: &Geom, outer: &Geom) -> bool {
    if let Some(parts) = outer.parts() {
        return parts.iter().any(|p| in_interior(inner, p));
    }
    let Some(p) = (match &outer.geometry {
        Geometry::Polygon(_) | Geometry::MultiPolygon(_) | Geometry::Rect(_) => outer.prepared(),
        _ => None,
    }) else {
        return false;
    };
    let line = |l: &LineString<f64>| {
        !l.0.is_empty()
            && l.0.iter().all(|c| p.position(*c) == Position::Interior)
            && !l.lines().any(|s| p.segment_meets_edge(s))
    };
    match &inner.geometry {
        Geometry::Point(q) => p.position(q.0) == Position::Interior,
        Geometry::MultiPoint(m) => {
            !m.0.is_empty() && m.0.iter().all(|q| p.position(q.0) == Position::Interior)
        }
        Geometry::Line(l) => {
            p.position(l.start) == Position::Interior
                && p.position(l.end) == Position::Interior
                && !p.segment_meets_edge(*l)
        }
        Geometry::LineString(l) => line(l),
        Geometry::MultiLineString(m) => !m.0.is_empty() && m.0.iter().all(line),
        _ => false,
    }
}

/// `a` against a polygonal `b`, if a fast path covers them.
fn intersects_fast(a: &Geom, b: &Geom) -> Option<bool> {
    let pb = match &b.geometry {
        Geometry::Polygon(_) | Geometry::MultiPolygon(_) | Geometry::Rect(_) => b.prepared()?,
        _ => return None,
    };
    let lines = |ls: &mut dyn Iterator<Item = &LineString<f64>>| {
        for l in ls {
            if l.0.iter().any(|c| pb.position(*c) != Position::Exterior) {
                return true;
            }
            if l.lines().any(|s| pb.segment_meets_edge(s)) {
                return true;
            }
        }
        false
    };
    Some(match &a.geometry {
        Geometry::Point(p) => pb.position(p.0) != Position::Exterior,
        Geometry::MultiPoint(m) => m.0.iter().any(|p| pb.position(p.0) != Position::Exterior),
        Geometry::Line(l) => {
            pb.position(l.start) != Position::Exterior || pb.segment_meets_edge(*l)
        }
        Geometry::LineString(l) => lines(&mut std::iter::once(l)),
        Geometry::MultiLineString(m) => lines(&mut m.0.iter()),
        Geometry::Polygon(_) | Geometry::MultiPolygon(_) | Geometry::Rect(_) => {
            let pa = a.prepared()?;
            pa.ring_vertices()
                .any(|c| pb.position(c) != Position::Exterior)
                || pb
                    .ring_vertices()
                    .any(|c| pa.position(c) != Position::Exterior)
                || pa.edges_meet(pb)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::literal::{Crs, Geom};

    fn g(wkt: &str) -> Geom {
        use std::str::FromStr;
        let w = wkt::Wkt::<f64>::from_str(wkt).unwrap();
        Geom::new(Geometry::try_from(w).unwrap(), Crs::Crs84)
    }

    /// An area of `n` rectangles, each from its lower left to its upper right corner.
    fn rectangles(n: u32, corners: impl Fn(f64) -> [f64; 4]) -> Geometry<f64> {
        let rectangle = |i| {
            let [x0, y0, x1, y1] = corners(f64::from(i));
            geo::Rect::new((x0, y0), (x1, y1)).to_polygon()
        };
        Geometry::MultiPolygon((0..n).map(rectangle).collect())
    }

    /// An edge lies in a few bands on average, however tall the edges are.
    #[test]
    fn edges_lie_in_few_bands() {
        let strips = rectangles(2_000, |i| [i * 1e-4, 0.0, i * 1e-4 + 5e-5, 1.0]);
        let stacked = rectangles(2_000, |i| [i * 1e-7, i * 1e-7, 1.0 + i * 1e-7, 1.0]);
        for g in [&strips, &stacked] {
            let p = Prepared::new(g).unwrap();
            assert!(p.members.len() <= p.edges.len() * (BANDS_PER_EDGE + 2));
        }
        let p = Prepared::new(&strips).unwrap();
        for i in (0..2_000).step_by(97).map(f64::from) {
            for y in [0.001, 0.5, 0.999] {
                let at = |x: f64| p.position(Coord { x, y });
                assert!(matches!(at(i * 1e-4 + 2e-5), Position::Interior));
                assert!(matches!(at(i * 1e-4), Position::Boundary));
                assert!(matches!(at(i * 1e-4 + 7e-5), Position::Exterior));
                let from = Coord {
                    x: i * 1e-4 + 2e-5,
                    y,
                };
                let to = |x| Line::new(from, Coord { x, y });
                assert!(p.segment_meets_edge(to(i * 1e-4 + 7e-5)));
                assert!(!p.segment_meets_edge(to(i * 1e-4 + 3e-5)));
            }
        }
        // Edges that are not tall keep their bands.
        let squares = rectangles(2_000, |i| {
            let (x, y) = (i % 100.0, (i / 100.0).floor());
            [x, y, x + 0.5, y + 0.5]
        });
        let p = Prepared::new(&squares).unwrap();
        assert_eq!(p.band_count(), p.edges.len() / EDGES_PER_BAND);
    }

    /// Every fast path against `relate()` on a grid of points and a few shapes.
    #[test]
    fn fast_paths_agree_with_relate() {
        let shapes = [
            "POLYGON((0 0, 10 0, 10 10, 0 10, 0 0), (3 3, 6 3, 6 6, 3 6, 3 3))",
            "MULTIPOLYGON(((0 0, 4 0, 4 4, 0 4, 0 0)), ((6 6, 9 6, 9 9, 6 9, 6 6)))",
            "POLYGON((0 0, 10 0, 5 8, 0 0))",
            "LINESTRING(0 0, 5 5, 10 0)",
            "LINESTRING(0 0, 10 0, 10 10, 0 0)",
            "POINT(5 5)",
        ];
        let probes: Vec<Geom> = (-2..=12)
            .flat_map(|x| (-2..=12).map(move |y| (x, y)))
            .map(|(x, y)| g(&format!("POINT({} {})", f64::from(x), f64::from(y))))
            .chain(
                [
                    "LINESTRING(-1 -1, 11 11)",
                    "LINESTRING(4 4, 5 5)",
                    "LINESTRING(20 20, 30 30)",
                    "LINESTRING(1 1, 2 2)",
                    "LINESTRING(-5 5, -1 5)",
                    "POLYGON((4 4, 5 4, 5 5, 4 5, 4 4))",
                    "POLYGON((-5 -5, 20 -5, 20 20, -5 20, -5 -5))",
                    "POLYGON((20 20, 30 20, 30 30, 20 20))",
                    "POLYGON((9 9, 12 9, 12 12, 9 12, 9 9))",
                    "MULTIPOINT((1 1), (50 50))",
                    "MULTIPOINT((1 1), (2 2))",
                    "LINESTRING(1 1, 1 9, 2 9)",
                    "LINESTRING(1 1, 8 1, 8 8)",
                    "LINESTRING(2 2, 7 7)",
                    "LINESTRING(1 3, 9 3)",
                    "LINESTRING(0 1, 0 9)",
                    "LINESTRING(1 1, 3 3)",
                    "LINESTRING(2 5, 8 5.5)",
                    "LINESTRING(1 7, 9 7)",
                    "MULTILINESTRING((1 1, 2 1), (8 8, 9 8))",
                    "MULTILINESTRING((1 1, 2 1), (8 8, 11 8))",
                    // Polygons whose boundaries do not meet the shapes' (#703).
                    "POLYGON((1 1, 2 1, 2 2, 1 2, 1 1))",
                    "POLYGON((2 2, 7 2, 7 7, 2 7, 2 2))",
                    "POLYGON((2 2, 7 2, 7 7, 2 7, 2 2), (2.5 2.5, 6.5 2.5, 6.5 6.5, 2.5 6.5, 2.5 2.5))",
                    "POLYGON((1 1, 9 1, 9 9, 1 9, 1 1), (2 2, 8 2, 8 8, 2 8, 2 2))",
                    "POLYGON((-1 -1, 11 -1, 11 11, -1 11, -1 -1), (-0.5 -0.5, 10.5 -0.5, 10.5 10.5, -0.5 10.5, -0.5 -0.5))",
                    "MULTIPOLYGON(((1 1, 2 1, 2 2, 1 2, 1 1)), ((20 20, 21 20, 21 21, 20 21, 20 20)))",
                    "MULTIPOLYGON(((4.5 4.5, 5.5 4.5, 5.5 5.5, 4.5 5.5, 4.5 4.5)), ((1 1, 2 1, 2 2, 1 2, 1 1)))",
                ]
                .iter()
                .map(|w| g(w)),
            )
            .collect();
        for s in shapes {
            let s = g(s);
            for p in &probes {
                let full = p.geometry.relate(&s.geometry);
                assert_eq!(
                    format!("{:?}", relate(p, &s)),
                    format!("{full:?}"),
                    "{:?} {:?}",
                    p.geometry,
                    s.geometry
                );
                assert_eq!(
                    format!("{:?}", relate(&s, p)),
                    format!("{:?}", s.geometry.relate(&p.geometry)),
                );
                assert_eq!(intersects(p, &s), full.is_intersects(), "{:?}", p.geometry);
                assert_eq!(intersects(&s, p), full.is_intersects(), "{:?}", p.geometry);
                // Every relation, shortcuts included, against the full matrix.
                for (x, y) in [(p, &s), (&s, p)] {
                    let m = x.geometry.relate(&y.geometry);
                    for (name, expected) in [
                        ("ST_Within", m.is_within()),
                        ("ST_Contains", m.is_contains()),
                        ("ST_Covers", m.is_covers()),
                        ("ST_CoveredBy", m.is_coveredby()),
                        ("ST_Touches", m.is_touches()),
                        ("ST_Disjoint", m.is_disjoint()),
                    ] {
                        assert_eq!(
                            crate::predicate::simple_features(name, x, y),
                            Some(expected),
                            "{name} {:?} {:?}",
                            x.geometry,
                            y.geometry
                        );
                    }
                    for (name, patterns) in crate::geosparql11::RELATIONS {
                        let expected = patterns.iter().any(|q| m.matches(q).unwrap());
                        assert_eq!(
                            crate::predicate::patterns(patterns, x, y),
                            Some(expected),
                            "{name} {:?} {:?}",
                            x.geometry,
                            y.geometry
                        );
                    }
                }
            }
        }
    }

    /// Lines and points strictly inside a polygon take the fast "true" path.
    #[test]
    fn interior_shortcut() {
        let poly = g("POLYGON((0 0, 10 0, 10 10, 0 10, 0 0), (3 3, 6 3, 6 6, 3 6, 3 3))");
        for (wkt, inside) in [
            ("POINT(1 1)", true),
            ("POINT(0 5)", false),
            ("POINT(4 4)", false),
            ("MULTIPOINT((1 1), (9 9))", true),
            ("LINESTRING(1 1, 1 9, 9 9)", true),
            ("LINESTRING(1 1, 9 9)", false),
            ("LINESTRING(0 1, 0 9)", false),
            ("LINESTRING(1 1, 3 3)", false),
            ("LINESTRING(1 1, 11 1)", false),
            ("MULTILINESTRING((1 1, 2 1), (8 8, 9 8))", true),
            ("MULTILINESTRING((1 1, 2 1), (8 8, 11 8))", false),
            ("POLYGON((1 1, 2 1, 2 2, 1 1))", false),
        ] {
            let x = g(wkt);
            assert_eq!(in_interior(&x, &poly), inside, "{wkt}");
            if inside {
                assert!(x.geometry.relate(&poly.geometry).is_within(), "{wkt}");
            }
        }
        // A concave polygon: both vertices inside, the segment leaves it.
        let notch = g("POLYGON((0 0, 10 0, 10 10, 5 2, 0 10, 0 0))");
        assert!(!in_interior(&g("LINESTRING(1 8, 9 8)"), &notch));
        assert!(in_interior(&g("LINESTRING(1 1, 9 1)"), &notch));
        // Not a polygon: no shortcut.
        assert!(!in_interior(&g("POINT(1 1)"), &g("LINESTRING(0 0, 2 2)")));
    }

    #[test]
    fn many_edges() {
        // A 2000-gon around (0, 0): many bands.
        let n = 2000;
        let ring: Vec<String> = (0..=n)
            .map(|i| {
                let a = 2.0 * std::f64::consts::PI * f64::from(i % n) / f64::from(n);
                format!("{} {}", 10.0 * a.cos(), 10.0 * a.sin())
            })
            .collect();
        let poly = g(&format!("POLYGON(({}))", ring.join(",")));
        for (x, y) in [
            (0.0, 0.0),
            (9.9, 0.0),
            (10.1, 0.0),
            (7.0, 7.0),
            (7.2, 7.2),
            (0.0, -9.99),
        ] {
            let p = g(&format!("POINT({x} {y})"));
            assert_eq!(
                intersects(&p, &poly),
                p.geometry.relate(&poly.geometry).is_intersects(),
                "{x} {y}"
            );
        }
    }

    /// A large polygon keeps its topology graph between calls (#703): the matrices are those
    /// of `relate()`, in both orders, from the first call and from the kept graph, and a
    /// different polygon at the same address is not taken for it.
    #[test]
    fn kept_graphs_agree_with_relate() {
        let gon = |n: u32, r: f64, dx: f64| {
            let ring: Vec<String> = (0..=n)
                .map(|i| {
                    let a = 2.0 * std::f64::consts::PI * f64::from(i % n) / f64::from(n);
                    format!("{} {}", dx + r * a.cos(), r * a.sin())
                })
                .collect();
            g(&format!("POLYGON(({}))", ring.join(",")))
        };
        let probes = [
            "POLYGON((-1 -1, 1 -1, 1 1, -1 1, -1 -1))",
            "POLYGON((8 -1, 12 -1, 12 1, 8 1, 8 -1))",
            "POLYGON((20 20, 21 20, 21 21, 20 20))",
            "LINESTRING(-20 0, 20 0)",
            "LINESTRING(0 0, 5 5)",
            "POINT(10 0)",
            "MULTIPOLYGON(((-1 -1, 1 -1, 1 1, -1 1, -1 -1)), ((30 0, 31 0, 31 1, 30 0)))",
        ];
        for (n, dx) in [(700, 0.0), (900, 3.0)] {
            let big = gon(n, 10.0, dx);
            let other = gon(300, 4.0, 2.0);
            for p in probes.iter().map(|w| g(w)).chain([other]) {
                for _ in 0..2 {
                    assert_eq!(
                        format!("{:?}", relate(&big, &p)),
                        format!("{:?}", big.geometry.relate(&p.geometry)),
                        "{:?}",
                        p.geometry
                    );
                    assert_eq!(
                        format!("{:?}", relate(&p, &big)),
                        format!("{:?}", p.geometry.relate(&big.geometry)),
                        "{:?}",
                        p.geometry
                    );
                }
            }
        }
    }

    /// Lines, points and polygons on whole coordinates, so that they often touch, against a
    /// multipolygon with holes: the shortcuts give the matrix that `relate()` gives (#2273), but
    /// for one cell. Where a line crosses itself on an edge, `relate()` says that it runs along the
    /// edge there; the shortcut says that they meet in points, as GEOS does.
    #[test]
    fn matrices_of_lines_and_parts_agree_with_relate() {
        let mut state = 7u64;
        let mut next = |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n) as i64
        };
        let ring = |x: i64, y: i64, n: i64| {
            let (r, t) = (x + n, y + n);
            format!(
                "({x} {y}, {r} {y}, {r} {t}, {} {t}, {x} {}, {x} {y})",
                x + 1,
                t - 1
            )
        };
        let parts: Vec<String> = (0..16)
            .map(|i| {
                let (x, y) = (i % 4 * 8, i / 4 * 8);
                format!("({}, {})", ring(x, y, 6), ring(x + 1, y + 1, 3))
            })
            .collect();
        let area = g(&format!("MULTIPOLYGON({})", parts.join(", ")));
        let (mut by_line, mut by_parts, mut disjoints) = (0, 0, 0);
        for i in 0..1500 {
            let (x, y) = (next(38) - 3, next(38) - 3);
            let (mut px, mut py) = (x, y);
            let mut points = vec![format!("{x} {y}")];
            for _ in 0..1 + next(3) {
                let step = 1 + next(6);
                (px, py) = match next(4) {
                    0 => (px + step, py),
                    1 => (px, py - step),
                    2 => (px - step, py + step),
                    _ => (px + step, py + step),
                };
                points.push(format!("{px} {py}"));
            }
            let wkt = match i % 4 {
                0 | 1 => format!("LINESTRING({})", points.join(", ")),
                2 => {
                    let (r, t) = (px.max(x + 1), y + px.max(x + 1) - x);
                    format!("LINESTRING({x} {y}, {r} {y}, {r} {t}, {x} {y})")
                }
                _ => format!("POLYGON({})", ring(x, y, 2 + next(5))),
            };
            let shape = g(&wkt);
            let full = text(&shape.geometry.relate(&area.geometry));
            let mut right = full.clone();
            if let Some(m) = line_matrix(&shape, &area) {
                by_line += 1;
                let m = text(&m);
                assert!(
                    m == full || m == full.replacen("11", "10", 1),
                    "{wkt}: {m} {full}"
                );
                right = m;
            }
            if let Some(m) = nearby_parts(&shape, &area) {
                by_parts += 1;
                assert_eq!(text(&m), full, "{wkt}");
            }
            if crate::predicate::apart(&shape, &area) {
                disjoints += 1;
                assert_eq!(text(&disjoint(&shape, &area)), full, "{wkt}");
            }
            assert_eq!(text(&relate(&shape, &area)), right, "{wkt}");
            let back = text(&transpose(relate(&area, &shape)));
            assert_eq!(back, right, "{wkt}");
        }
        assert!(
            by_line > 300 && by_parts > 300 && disjoints > 5,
            "{by_line} {by_parts} {disjoints}"
        );
    }

    /// Zones whose parts share an edge or a piece of one, fill a hole or overlap (#2492), and the
    /// same places as one valid polygon.
    const ZONES: [(&str, &str); 7] = [
        (
            "((0 0, 4 0, 4 4, 0 4, 0 0)), ((4 0, 8 0, 8 4, 4 4, 4 0))",
            "POLYGON((0 0, 8 0, 8 4, 0 4, 0 0))",
        ),
        (
            "((0 0, 4 0, 4 4, 0 4, 0 0)), ((4 1, 8 1, 8 3, 4 3, 4 1))",
            "POLYGON((0 0, 4 0, 4 1, 8 1, 8 3, 4 3, 4 4, 0 4, 0 0))",
        ),
        (
            "((0 0, 8 0, 8 4, 0 4, 0 0), (3 1, 3 3, 5 3, 5 1, 3 1)), ((3 1, 5 1, 5 3, 3 3, 3 1))",
            "POLYGON((0 0, 8 0, 8 4, 0 4, 0 0))",
        ),
        (
            "((0 0, 5 0, 5 4, 0 4, 0 0)), ((3 0, 8 0, 8 4, 3 4, 3 0))",
            "POLYGON((0 0, 8 0, 8 4, 0 4, 0 0))",
        ),
        (
            "((0 0, 4 0, 4 2, 0 2, 0 0)), ((4 0, 8 0, 8 2, 4 2, 4 0)), \
             ((0 2, 4 2, 4 4, 0 4, 0 2)), ((4 2, 8 2, 8 4, 4 4, 4 2))",
            "POLYGON((0 0, 8 0, 8 4, 0 4, 0 0))",
        ),
        // A part across the edge of a hole, over another part.
        (
            "((0 0, 10 0, 10 10, 0 10, 0 0), (2 2, 8 2, 8 8, 2 8, 2 2)), \
             ((2 2, 5 2, 5 8, 2 8, 2 2)), ((4 3, 9 3, 9 6, 4 6, 4 3)), \
             ((10 10, 14 10, 14 14, 10 14, 10 10))",
            "MULTIPOLYGON(((0 0, 10 0, 10 10, 0 10, 0 0), (5 2, 8 2, 8 3, 5 3, 5 2), \
             (5 6, 8 6, 8 8, 5 8, 5 6)), ((10 10, 14 10, 14 14, 10 14, 10 10)))",
        ),
        // Three in a chain.
        (
            "((0 0, 4 0, 4 3, 0 3, 0 0)), ((3 1, 7 1, 7 4, 3 4, 3 1)), ((6 0, 9 0, 9 2, 6 2, 6 0))",
            "POLYGON((0 0, 4 0, 4 1, 6 1, 6 0, 9 0, 9 2, 7 2, 7 4, 3 4, 3 3, 0 3, 0 0))",
        ),
    ];

    /// A zone made of parts that share edges or overlap is their union, for every relation and
    /// both ways round: it answers as the same place drawn as one polygon.
    #[test]
    fn parts_that_meet_are_one_area() {
        let half = |n: i32| f64::from(n) / 2.0;
        let mut shapes: Vec<Geom> = Vec::new();
        for i in 0..18 * 10 {
            let (x, y) = (half(i % 18 - 1), half(i / 18 - 1));
            shapes.push(g(&format!("POINT({x} {y})")));
            for k in 1..4 {
                let (r, t) = (
                    half((i * 7 + k * 5) % 19 - 1),
                    half((i * 5 + k * 3) % 11 - 1),
                );
                if (x, y) != (r, t) {
                    shapes.push(g(&format!("LINESTRING({x} {y}, {r} {t})")));
                    shapes.push(g(&format!("MULTIPOINT(({x} {y}), ({r} {t}))")));
                }
                if x != r && y != t {
                    let ring = format!("({x} {y}, {r} {y}, {r} {t}, {x} {t}, {x} {y})");
                    shapes.push(g(&format!("POLYGON({ring})")));
                    shapes.push(g(&format!("LINESTRING{ring}")));
                }
            }
        }
        for (parts, one) in ZONES {
            let (zone, one) = (g(&format!("MULTIPOLYGON({parts})")), g(one));
            assert!(zone.parts().is_some(), "{parts}");
            assert!(matrix_of(&zone, &one).is_equal_topo(), "{parts}");
            for shape in &shapes {
                let right = matrix_of(shape, &one);
                let ours = matrix_of(shape, &zone);
                assert_eq!(text(&ours), text(&right), "{shape:?} {parts}");
                assert_eq!(
                    text(&relate(shape, &zone)),
                    text(&right),
                    "{shape:?} {parts}"
                );
                let back = relate(&zone, shape);
                assert_eq!(text(&transpose(back)), text(&right), "{shape:?} {parts}");
                for local in [
                    "sfWithin",
                    "sfIntersects",
                    "sfDisjoint",
                    "sfTouches",
                    "sfCrosses",
                    "sfOverlaps",
                    "sfContains",
                ] {
                    let named = |a, b| crate::predicate::simple_features(local, a, b);
                    assert_eq!(
                        named(shape, &zone),
                        named(shape, &one),
                        "{local} {shape:?} {parts}"
                    );
                    assert_eq!(
                        named(&zone, shape),
                        named(&one, shape),
                        "{local} {shape:?} {parts}"
                    );
                }
            }
        }
    }

    /// Rectangles and frames that overlap in every way, against their union.
    #[test]
    fn random_parts_are_one_area() {
        let mut state = 11u64;
        let mut next = |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            i32::try_from((state >> 20) % n).unwrap()
        };
        let mut compared = 0;
        for turn in 0..RANDOM_ZONES {
            // Whole coordinates, and those of a national grid, which are rounded: there the shapes
            // lie beside the corners, as only rounding would say on which side of one they are.
            let place = |x: i32, y: i32, beside: f64| match turn % 2 {
                0 => format!("{} {}", f64::from(x) / 2.0, f64::from(y) / 2.0),
                _ => format!(
                    "{} {}",
                    150_000.1 + (f64::from(x) + beside) * 0.3,
                    170_000.7 + (f64::from(y) + beside * beside) * 0.3
                ),
            };
            let at = |x: i32, y: i32| place(x, y, 0.0);
            let ring = |x: i32, y: i32, r: i32, t: i32| {
                let corners = [(x, y), (r, y), (r, t), (x, t), (x, y)];
                format!("({})", corners.map(|(x, y)| at(x, y)).join(", "))
            };
            let parts: Vec<String> = (0..2 + next(4))
                .map(|_| {
                    let (x, y) = (next(8) * 2, next(8) * 2);
                    let (w, h) = (2 + next(5) * 2, 2 + next(5) * 2);
                    let outer = ring(x, y, x + w, y + h);
                    match w > 4 && h > 4 && next(2) == 0 {
                        true => format!("({outer}, {})", ring(x + 2, y + 2, x + w - 2, y + h - 2)),
                        false => format!("({outer})"),
                    }
                })
                .collect();
            let zone = g(&format!("MULTIPOLYGON({})", parts.join(", ")));
            if zone.parts().is_none() {
                continue;
            }
            let one = Geom::new(crate::setops::unary_union(&zone.geometry), Crs::Crs84);
            let members: Vec<String> = parts.iter().map(|p| format!("POLYGON{p}")).collect();
            let members = g(&format!("GEOMETRYCOLLECTION({})", members.join(", ")));
            assert!(crate::valid::is_valid(&one.geometry), "{parts:?}");
            let at = |x: i32, y: i32| place(x, y, 0.137);
            let ring = |x: i32, y: i32, r: i32, t: i32| {
                let corners = [(x, y), (r, y), (r, t), (x, t), (x, y)];
                format!("({})", corners.map(|(x, y)| at(x, y)).join(", "))
            };
            for i in 0..40 {
                let (x, y, r, t) = (next(28) - 1, next(28) - 1, next(28) - 1, next(28) - 1);
                let shape = match i % 4 {
                    0 => format!("POINT({})", at(x, y)),
                    1 if x != r && y != t => format!("POLYGON({})", ring(x, y, r, t)),
                    2 if x != r && y != t => {
                        format!(
                            "POLYGON(({}, {}, {}, {}))",
                            at(x, y),
                            at(r, y),
                            at(r, t),
                            at(x, y)
                        )
                    }
                    _ if (x, y) != (r, t) => format!("LINESTRING({}, {})", at(x, y), at(r, t)),
                    _ => continue,
                };
                let shape = g(&shape);
                let right = text(&matrix_of(&shape, &one));
                let ours = text(&matrix_of(&shape, &zone));
                assert_eq!(ours, right, "{:?} {parts:?}", shape.geometry);
                let back = text(&transpose(relate(&zone, &shape)));
                assert_eq!(back, right, "{:?} {parts:?}", shape.geometry);
                let ours = text(&relate(&shape, &members));
                assert_eq!(ours, right, "{:?} {parts:?}", shape.geometry);
                compared += 1;
            }
        }
        assert!(compared > 20 * RANDOM_ZONES, "{compared}");
    }

    const RANDOM_ZONES: usize = 200;

    /// Only parts that meet in more than points: any other multipolygon keeps its edges.
    #[test]
    fn valid_areas_have_no_parts_of_their_own() {
        for area in [
            "MULTIPOLYGON(((0 0, 4 0, 4 4, 0 4, 0 0)), ((4 4, 8 4, 8 8, 4 8, 4 4)))",
            "MULTIPOLYGON(((0 0, 9 0, 0 9, 0 0)), ((8 8, 9 8, 9 9, 8 9, 8 8)))",
            "MULTIPOLYGON(((0 0, 4 0, 4 4, 0 4, 0 0)))",
            "POLYGON((0 0, 4 4, 4 0, 0 4, 0 0))",
        ] {
            assert!(g(area).parts().is_none(), "{area}");
        }
    }
}
