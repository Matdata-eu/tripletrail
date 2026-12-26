//! `ST_HausdorffDistance` as PostGIS (GEOS) measures it (#2213): from each vertex of one
//! geometry to the nearest point of the other, also in the middle of a segment.

use geo::{Coord, Geometry, LineString, Polygon};
use rstar::{AABB, PointDistance, RTree, RTreeObject};

/// At most this many points are measured from, those `densify` adds included.
const MAX_POINTS: f64 = 10_000_000.0;

/// A segment, or a point when both ends are the same.
#[derive(Clone, Copy)]
struct Segment {
    a: Coord<f64>,
    b: Coord<f64>,
}

impl RTreeObject for Segment {
    type Envelope = AABB<[f64; 2]>;

    fn envelope(&self) -> Self::Envelope {
        AABB::from_corners([self.a.x, self.a.y], [self.b.x, self.b.y])
    }
}

impl PointDistance for Segment {
    fn distance_2(&self, p: &[f64; 2]) -> f64 {
        let along = self.b - self.a;
        let to = Coord { x: p[0], y: p[1] } - self.a;
        let square = along.x * along.x + along.y * along.y;
        let t = if square > 0.0 {
            ((to.x * along.x + to.y * along.y) / square).clamp(0.0, 1.0)
        } else {
            0.0
        };
        // From the nearer end, so that a vertex on the other end is at exactly 0.
        let d = if t == 1.0 {
            Coord { x: p[0], y: p[1] } - self.b
        } else {
            to - along * t
        };
        d.x * d.x + d.y * d.y
    }
}

/// The points and segments of a geometry; a polygon is its rings.
fn segments(g: &Geometry<f64>, out: &mut Vec<Segment>) {
    fn line(l: &LineString<f64>, out: &mut Vec<Segment>) {
        match l.0[..] {
            [a] => out.push(Segment { a, b: a }),
            _ => out.extend(l.lines().map(|l| Segment {
                a: l.start,
                b: l.end,
            })),
        }
    }
    fn polygon(p: &Polygon<f64>, out: &mut Vec<Segment>) {
        line(p.exterior(), out);
        p.interiors().iter().for_each(|r| line(r, out));
    }
    match g {
        Geometry::Point(p) => out.push(Segment { a: p.0, b: p.0 }),
        Geometry::MultiPoint(m) => out.extend(m.iter().map(|p| Segment { a: p.0, b: p.0 })),
        Geometry::Line(l) => out.push(Segment {
            a: l.start,
            b: l.end,
        }),
        Geometry::LineString(l) => line(l, out),
        Geometry::MultiLineString(m) => m.iter().for_each(|l| line(l, out)),
        Geometry::Polygon(p) => polygon(p, out),
        Geometry::MultiPolygon(m) => m.iter().for_each(|p| polygon(p, out)),
        Geometry::Rect(r) => polygon(&r.to_polygon(), out),
        Geometry::Triangle(t) => polygon(&t.to_polygon(), out),
        Geometry::GeometryCollection(c) => c.iter().for_each(|g| segments(g, out)),
    }
}

/// The largest distance (squared) from a point of `from` to the nearest of `to`, each segment
/// of `from` in `parts` equal parts.
fn directed(from: &[Segment], to: &RTree<Segment>, parts: f64) -> Option<f64> {
    let mut largest = 0.0_f64;
    for s in from {
        let mut measure = |c: Coord<f64>| -> Option<()> {
            (!crate::cancel::stopped()).then_some(())?;
            let p = [c.x, c.y];
            largest = largest.max(to.nearest_neighbor(p)?.distance_2(&p));
            Some(())
        };
        measure(s.a)?;
        if s.a != s.b {
            measure(s.b)?;
            let mut i = 1.0;
            while i < parts {
                measure(s.a + (s.b - s.a) * (i / parts))?;
                i += 1.0;
            }
        }
    }
    Some(largest)
}

/// The Hausdorff distance between two geometries. With `densify`, a fraction above 0 and up to
/// 1, also from points at that part of each segment. None for an empty geometry, another
/// fraction, a coordinate that is no finite number, or more than ten million points.
pub(crate) fn distance(a: &Geometry<f64>, b: &Geometry<f64>, densify: Option<f64>) -> Option<f64> {
    let parts = match densify {
        Some(f) if f > 0.0 && f <= 1.0 => (1.0 / f).round(),
        Some(_) => return None,
        None => 1.0,
    };
    let (mut sa, mut sb) = (Vec::new(), Vec::new());
    segments(a, &mut sa);
    segments(b, &mut sb);
    ((sa.len() + sb.len()) as f64 * parts <= MAX_POINTS || parts == 1.0).then_some(())?;
    let finite = |s: &Segment| [s.a.x, s.a.y, s.b.x, s.b.y].iter().all(|v| v.is_finite());
    sa.iter().chain(&sb).all(finite).then_some(())?;
    let (ta, tb) = (RTree::bulk_load(sa.clone()), RTree::bulk_load(sb.clone()));
    Some(
        directed(&sa, &tb, parts)?
            .max(directed(&sb, &ta, parts)?)
            .sqrt(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use wkt::TryFromWkt;

    fn of(a: &str, b: &str, densify: Option<f64>) -> Option<f64> {
        let g = |s| Geometry::<f64>::try_from_wkt_str(s).unwrap();
        let there = distance(&g(a), &g(b), densify);
        assert_eq!(there, distance(&g(b), &g(a), densify));
        there
    }

    /// The values are those of GEOS.
    #[test]
    fn measures_to_the_middle_of_a_segment() {
        let square = "POLYGON((0 0,100 0,100 50,0 50,0 0))";
        let more = "POLYGON((0 0,50 0,100 0,100 50,0 50,0 0))";
        assert_eq!(of(square, more, None), Some(0.0));
        let line = "LINESTRING(0 0,100 0)";
        assert_eq!(of(line, "LINESTRING(0 1,50 1,100 1)", None), Some(1.0));
        // A hole counts as its ring.
        let hole = "POLYGON((0 0,100 0,100 50,0 50,0 0),(40 20,60 20,60 30,40 30,40 20))";
        assert_eq!(of(square, hole, None), Some(20.0));
        assert_eq!(of("POINT(3 4)", "MULTIPOINT(0 0,3 0)", None), Some(5.0));
    }

    #[test]
    fn densify_measures_from_more_points() {
        // The example of PostGIS's documentation.
        let (a, b) = (
            "LINESTRING(130 0,0 0,0 150)",
            "LINESTRING(10 10,10 150,130 10)",
        );
        assert!((of(a, b, None).unwrap() - 14.142135623730951).abs() < 1e-12);
        assert_eq!(of(a, b, Some(0.5)), Some(70.0));
        for f in [0.0, -1.0, 1.5, f64::NAN, 1e-12] {
            assert_eq!(of(a, b, Some(f)), None);
        }
    }
}
