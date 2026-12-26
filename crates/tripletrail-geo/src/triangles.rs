//! `geo`'s triangulations and Voronoi diagrams, which stop with their call (enterprise #288).

use crate::ticking::{Ticking, plain, tick_now, ticking_coord};
use geo::{
    Coord, CoordsIter, Line, LineString, MapCoords, MultiPoint, MultiPolygon, Point, Polygon,
    Triangle, TriangulateDelaunay, TriangulateDelaunayUnconstrained, Voronoi, VoronoiClip,
    VoronoiParams,
};

/// So few coordinates need no numbers that stop.
const SMALL: usize = 1 << 11;

/// The Delaunay triangles of the points `points`, none of them twice.
#[expect(clippy::disallowed_methods, reason = "small or ticking")]
pub(crate) fn delaunay(points: Vec<Coord<f64>>) -> Option<Vec<Triangle<f64>>> {
    let small = points.len() <= SMALL;
    let points = MultiPoint(points.into_iter().map(Point).collect());
    tick_now();
    if small {
        points.unconstrained_triangulation().ok()
    } else {
        let found = points.map_coords(ticking_coord);
        found.unconstrained_triangulation().ok().map(back)
    }
}

/// The triangles that `area` is made of.
#[expect(clippy::disallowed_methods, reason = "small or ticking")]
pub(crate) fn of_area(area: &MultiPolygon<f64>) -> Option<Vec<Triangle<f64>>> {
    if area.coords_count() <= SMALL {
        area.constrained_triangulation(Default::default()).ok()
    } else {
        crate::overlay::check(&crate::overlay::edges(area.0.iter()));
        let area = area.map_coords(ticking_coord);
        area.constrained_triangulation(Default::default())
            .ok()
            .map(back)
    }
}

/// The Delaunay triangles between `lines`, which are sides of them.
#[expect(clippy::disallowed_methods, reason = "small or ticking")]
pub(crate) fn between(lines: &Vec<Line<f64>>) -> Option<Vec<Triangle<f64>>> {
    if lines.len() <= SMALL {
        lines
            .constrained_outer_triangulation(Default::default())
            .ok()
    } else {
        crate::overlay::check(lines);
        let lines: Vec<_> = lines.iter().map(|l| l.map_coords(ticking_coord)).collect();
        lines
            .constrained_outer_triangulation(Default::default())
            .ok()
            .map(back)
    }
}

/// The Voronoi cells of `points`, none of them twice, cut off at `clip`.
#[expect(
    clippy::disallowed_methods,
    reason = "about half a second for 60,000 points, and the values of a query have a longest size"
)]
pub(crate) fn voronoi_cells(
    points: Vec<Coord<f64>>,
    tolerance: f64,
    clip: Option<&Polygon<f64>>,
) -> Option<Vec<Polygon<f64>>> {
    let mut params = VoronoiParams::new().tolerance(tolerance);
    if let Some(clip) = clip {
        params = params.clip(VoronoiClip::Polygon(clip));
    }
    MultiPoint(points.into_iter().map(Point).collect())
        .voronoi_cells_with_params(params)
        .ok()
}

/// The edges of [`voronoi_cells`].
#[expect(clippy::disallowed_methods, reason = "small or ticking")]
pub(crate) fn voronoi_edges(
    points: Vec<Coord<f64>>,
    tolerance: f64,
    clip: Option<&Polygon<f64>>,
) -> Option<Vec<LineString<f64>>> {
    let small = points.len() <= SMALL;
    let points = MultiPoint(points.into_iter().map(Point).collect());
    let line = |l: Line<f64>| LineString::new(vec![l.start, l.end]);
    if small {
        let mut params = VoronoiParams::new().tolerance(tolerance);
        if let Some(clip) = clip {
            params = params.clip(VoronoiClip::Polygon(clip));
        }
        let edges = points.voronoi_edges_with_params(params).ok()?;
        return Some(edges.into_iter().map(line).collect());
    }
    let clip = clip.map(|c| c.map_coords(ticking_coord));
    let mut params = VoronoiParams::new().tolerance(Ticking(tolerance));
    if let Some(clip) = &clip {
        params = params.clip(VoronoiClip::Polygon(clip));
    }
    let edges = points
        .map_coords(ticking_coord)
        .voronoi_edges_with_params(params)
        .ok()?;
    Some(edges.iter().map(|l| line(l.map_coords(plain))).collect())
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the other list is gone when this one is there"
)]
fn back(triangles: Vec<Triangle<Ticking>>) -> Vec<Triangle<f64>> {
    triangles.iter().map(|t| t.map_coords(plain)).collect()
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "what `geo` answers")]
mod tests {
    use super::*;
    use crate::segments::{frechet, hausdorff};
    use geo::line_measures::FrechetDistance;
    use geo::{Euclidean, HausdorffDistance};

    fn points(n: usize, mut seed: u64) -> Vec<Coord<f64>> {
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 1_000_000) as f64 / 1000.0
        };
        (0..n)
            .map(|_| Coord {
                x: random(),
                y: random(),
            })
            .collect()
    }

    #[test]
    fn many_points_have_the_triangles_and_cells_of_geo() {
        let points = points(2 * SMALL, 5);
        let all = MultiPoint(points.iter().copied().map(Point).collect());
        let triangles = all.unconstrained_triangulation().unwrap();
        assert_eq!(delaunay(points.clone()).unwrap(), triangles);
        if cfg!(debug_assertions) {
            // An assertion in `geo` fails when a Voronoi edge starts outside the box around all.
            return;
        }
        let edges = all.voronoi_edges_with_params(VoronoiParams::new()).unwrap();
        let found = voronoi_edges(points, 0.0, None).unwrap();
        assert_eq!(found.len(), edges.len());
        assert!((found.iter().zip(&edges)).all(|(f, e)| f.0[0] == e.start && f.0[1] == e.end));
    }

    #[test]
    fn distances_between_lines_are_those_of_geo() {
        for (n, m) in [(1, 1), (1, 7), (2, 2), (9, 4), (40, 60)] {
            let (a, b) = (LineString(points(n, 7)), LineString(points(m, 11)));
            assert_eq!(hausdorff(&a, &b), a.hausdorff_distance(&b));
            assert_eq!(frechet(&a, &b), Euclidean.frechet_distance(&a, &b));
        }
        assert_eq!(frechet(&LineString(vec![]), &LineString(points(3, 3))), 0.0);
    }
}
