//! Geometries across, or on both sides of, the 180 degree meridian.
//!
//! An edge between two longitudes more than 180 degrees apart goes the short way round, as in
//! PostGIS's `geography`. An edge over the whole 360 degrees stays as it is: that is how a box
//! around the world is written.

use geo::{BoundingRect, Coord, GeodesicArea, Geometry, GeometryCollection};
use geo::{
    LineString, MapCoords, MultiLineString, MultiPolygon, Orient, Polygon, orient::Direction,
};
use std::borrow::Cow;

/// Whether an edge goes over the 180 degree meridian.
fn is_crossed(l: &LineString<f64>) -> bool {
    let over = |w: &[Coord<f64>]| {
        let width = (w[1].x - w[0].x).abs();
        width > 180.0 && width < 360.0
    };
    l.0.windows(2).any(over)
}

/// `l` with longitudes that go on past 180 degrees where it crosses the meridian.
fn unwrapped(l: &LineString<f64>) -> LineString<f64> {
    let mut turns = 0.0;
    let mut last = f64::NAN;
    let on = l.0.iter().map(|c| {
        let step = c.x - last;
        if step.abs() > 180.0 && step.abs() < 360.0 {
            turns -= 360.0 * step.signum();
        }
        last = c.x;
        Coord {
            x: c.x + turns,
            y: c.y,
        }
    });
    LineString(on.collect())
}

/// `l`, an [`unwrapped`] line, with a point every degree on the edges over exactly 180 degrees, or
/// the whole 360. The shortest way between their ends goes over a pole, or nowhere: they mean the
/// line that is drawn on a map, such as a side of a box around the world (#2493).
fn with_wide_edges_drawn(l: LineString<f64>) -> LineString<f64> {
    let is_wide = |width: f64| width.abs() > 180.0 - 1e-9;
    if !l.lines().any(|e| is_wide(e.dx())) {
        return l;
    }
    let mut points: Vec<Coord<f64>> = l.0.first().copied().into_iter().collect();
    for edge in l.lines() {
        if is_wide(edge.dx()) {
            // Longitudes far outside their range get longer steps.
            let pieces = edge.dx().abs().ceil().min(3600.0);
            let mut at = 1.0;
            while at < pieces {
                points.push(edge.start + (edge.end - edge.start) * (at / pieces));
                at += 1.0;
            }
        }
        points.push(edge.end);
    }
    LineString(points)
}

/// Whether a ring still ends where it starts. One around a pole does not.
fn is_whole(ring: &LineString<f64>) -> bool {
    ring.0.first() == ring.0.last()
}

/// The area of the WGS 84 ellipsoid in m².
const EARTH: f64 = 510_065_621_724_088.4;

/// The area in m² that a ring encloses, whichever way it is drawn.
fn enclosed(ring: &LineString<f64>) -> f64 {
    let ring = with_wide_edges_drawn(unwrapped(ring));
    if !is_whole(&ring) {
        // Around a pole: the smaller side of the ring.
        let area = Polygon::new(ring, Vec::new());
        return area.geodesic_area_signed().abs();
    }
    let area = Polygon::new(ring, Vec::new()).orient(Direction::Default);
    let share = drawn_share(area.exterior());
    if share > 1.0 - 1e-12 {
        // A box around the world: its sides meet, and nothing is left between them.
        return EARTH;
    }
    // The smaller side of the ring, below zero if that is on its right. The edges are geodesics,
    // which bend away from the straight lines between the vertices, so in a thin ring they can
    // swap sides: only a ring that is drawn around much of the Earth means the larger side.
    let side = area.geodesic_area_signed();
    if side < 0.0 && share > 0.25 {
        return area.geodesic_area_unsigned();
    }
    side.abs()
}

/// The part of the Earth, from 0 to 1, inside a ring with straight edges between its
/// vertices. An estimate: on a sphere, in an equal-area projection.
fn drawn_share(ring: &LineString<f64>) -> f64 {
    let Some(first) = ring.0.first() else {
        return 0.0;
    };
    let height = |c: &Coord<f64>| c.y.to_radians().sin() - first.y.to_radians().sin();
    let twice: f64 = (ring.0.windows(2))
        .map(|w| (w[0].x - first.x) * height(&w[1]) - (w[1].x - first.x) * height(&w[0]))
        .sum();
    twice.abs() / 2.0 / (360.0 * 2.0)
}

/// The area in m² of a polygon, whichever way its rings are drawn: that of its shell without
/// its holes.
pub(crate) fn area(p: &Polygon<f64>) -> f64 {
    let holes: f64 = p.interiors().iter().map(enclosed).sum();
    (enclosed(p.exterior()) - holes).max(0.0)
}

/// A polygon or line as `unwrapped` writes its lines, unless it goes around a pole.
fn whole(g: Geometry<f64>) -> Geometry<f64> {
    match &g {
        Geometry::LineString(l) if is_crossed(l) => Geometry::LineString(unwrapped(l)),
        Geometry::Polygon(p) if is_crossed(p.exterior()) => {
            let shell = unwrapped(p.exterior());
            if !is_whole(&shell) {
                return g;
            }
            // A hole goes where its shell is.
            let reach = shell.bounding_rect();
            let holes = p.interiors().iter().map(|r| {
                let hole = unwrapped(r);
                let west = hole.bounding_rect().map(|h| h.min().x);
                let shift = match (reach, west) {
                    (Some(shell), Some(west)) => {
                        360.0 * ((shell.min().x - west - 1e-9) / 360.0).ceil()
                    }
                    _ => 0.0,
                };
                moved(&hole, shift)
            });
            Geometry::Polygon(Polygon::new(shell, holes.collect()))
        }
        _ => g,
    }
}

fn moved<G: MapCoords<f64, f64, Output = G>>(g: &G, by: f64) -> G {
    g.map_coords(|c| Coord {
        x: c.x + by,
        y: c.y,
    })
}

/// `g` with a point halfway each edge that would go the short way round over the 180 degree
/// meridian: for a measure too, the edge is then the one that is drawn on a map.
pub fn as_drawn(g: Geometry<f64>) -> Geometry<f64> {
    let line = |l: LineString<f64>| {
        if !is_crossed(&l) {
            return l;
        }
        let mut points: Vec<Coord<f64>> = l.0.first().copied().into_iter().collect();
        for edge in l.lines() {
            let width = edge.dx().abs();
            if width > 180.0 && width < 360.0 {
                points.push((edge.start + edge.end) / 2.0);
            }
            points.push(edge.end);
        }
        LineString(points)
    };
    let polygon = |p: Polygon<f64>| {
        let (shell, holes) = p.into_inner();
        Polygon::new(line(shell), holes.into_iter().map(line).collect())
    };
    match g {
        Geometry::LineString(l) => line(l).into(),
        Geometry::MultiLineString(m) => MultiLineString(m.into_iter().map(line).collect()).into(),
        Geometry::Polygon(p) => polygon(p).into(),
        Geometry::MultiPolygon(m) => MultiPolygon(m.into_iter().map(polygon).collect()).into(),
        Geometry::GeometryCollection(c) => {
            Geometry::GeometryCollection(c.into_iter().map(as_drawn).collect())
        }
        g => g,
    }
}

type Pair<'a> = (Cow<'a, Geometry<f64>>, Cow<'a, Geometry<f64>>);

/// Two geometries on longitudes and latitudes, such that the shortest way between them is the
/// shortest one in the plane as well. When they are more than 180 degrees apart in it, the way
/// over the meridian may be shorter: the second is then there three times, 360 degrees apart.
pub(crate) fn side_by_side<'a>(a: &'a Geometry<f64>, b: &'a Geometry<f64>) -> Pair<'a> {
    let apart = match (a.bounding_rect(), b.bounding_rect()) {
        (Some(a), Some(b)) => a.max().x.max(b.max().x) - a.min().x.min(b.min().x),
        _ => 0.0,
    };
    if apart <= 180.0 {
        return (Cow::Borrowed(a), Cow::Borrowed(b));
    }
    let parts = |g| crate::postgis::parts(g).into_iter().map(whole);
    let copies = parts(b).flat_map(|g| [moved(&g, -360.0), moved(&g, 360.0), g]);
    let copies = Geometry::GeometryCollection(GeometryCollection(copies.collect()));
    let a = match a {
        Geometry::Point(_) => Cow::Borrowed(a),
        _ => Cow::Owned(Geometry::GeometryCollection(GeometryCollection(
            parts(a).collect(),
        ))),
    };
    (a, Cow::Owned(copies))
}
