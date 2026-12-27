//! Voronoi diagrams for `ST_VoronoiPolygons` and `ST_VoronoiLines` (#2206). The diagram of the
//! `geo` crate leaves cells out for some evenly spaced points, has no answer for points in a row,
//! and is wrong by a few percent for cells of points nearly in a row (#2442). So every cell is
//! computed on its own: the extent, cut by the half-plane between its point and each neighbour.
//! The triangulation says which points are neighbours.

use crate::ticking::{tick, tick_over};
use geo::{BoundingRect, Coord, Line, LineString, MultiPoint, Polygon, Rect};
use rstar::RTree;
use rstar::primitives::GeomWithData;
use std::collections::{BTreeSet, HashMap};

type Site = GeomWithData<[f64; 2], usize>;

fn tree(sites: &[Coord<f64>]) -> RTree<Site> {
    RTree::bulk_load(
        sites
            .iter()
            .enumerate()
            .map(|(i, c)| GeomWithData::new([c.x, c.y], i))
            .collect(),
    )
}

/// The distinct points of `points`: of those within `tolerance` of each other, the first one.
/// None when a coordinate is no finite number.
fn distinct(mut points: Vec<Coord<f64>>, tolerance: f64) -> Option<Vec<Coord<f64>>> {
    points
        .iter()
        .all(|c| c.x.is_finite() && c.y.is_finite())
        .then_some(())?;
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if tolerance > 0.0 {
        let near = tree(&points);
        let mut dropped = vec![false; points.len()];
        for i in 0..points.len() {
            if dropped[i] {
                continue;
            }
            let at = [points[i].x, points[i].y];
            for other in near.locate_within_distance(at, tolerance * tolerance) {
                tick();
                dropped[other.data] |= other.data > i;
            }
        }
        let mut dropped = dropped.into_iter();
        points.retain(|_| !dropped.next().unwrap_or(false));
    }
    Some(points)
}

/// The longer side of the box of a diagram, at least and at most: the distances in it are
/// squared and compared, and its corners are told apart at 1e-12 of it (#2454).
const SIDES: std::ops::Range<f64> = 1e-150..1e150;

/// The box a diagram fills: that of the points, wider by half its longer side, and `extend`.
/// None when it is too narrow or too wide to compute with.
fn extent(sites: &[Coord<f64>], extend: Option<Rect<f64>>) -> Option<Rect<f64>> {
    let r = MultiPoint::from(sites.to_vec()).bounding_rect()?;
    let pad = r.width().max(r.height()) / 2.0;
    let (mut min, mut max) = (r.min(), r.max());
    min = min - Coord { x: pad, y: pad };
    max = max + Coord { x: pad, y: pad };
    if let Some(e) = extend {
        min.x = min.x.min(e.min().x);
        min.y = min.y.min(e.min().y);
        max.x = max.x.max(e.max().x);
        max.y = max.y.max(e.max().y);
    }
    SIDES
        .contains(&(max.x - min.x).max(max.y - min.y))
        .then(|| Rect::new(min, max))
}

/// The corners are kept by squares of so many times the difference that rounding makes: nearly all
/// lie well inside of one.
const SQUARE: f64 = 256.0;

/// Gives corners that differ by rounding only one position, so that cells meet exactly.
struct Corners {
    size: f64,
    seen: HashMap<(i64, i64), Vec<usize>>,
    at: Vec<Coord<f64>>,
}

impl Corners {
    fn id(&mut self, c: Coord<f64>, origin: Coord<f64>) -> usize {
        let key = |v: f64| (v / (SQUARE * self.size)).floor() as i64;
        let at = c - origin;
        let (left, right) = (key(at.x - self.size), key(at.x + self.size));
        let (low, high) = (key(at.y - self.size), key(at.y + self.size));
        for square in (left..=right).flat_map(|x| (low..=high).map(move |y| (x, y))) {
            for &i in self.seen.get(&square).into_iter().flatten() {
                tick();
                let d = self.at[i] - c;
                if d.x.abs() <= self.size && d.y.abs() <= self.size {
                    return i;
                }
            }
        }
        self.at.push(c);
        self.seen
            .entry((key(at.x), key(at.y)))
            .or_default()
            .push(self.at.len() - 1);
        self.at.len() - 1
    }
}

/// A cell as its corners, each with whether the edge that starts there lies between two points
/// (and not on the extent's border).
type Cell = Vec<(usize, bool)>;

/// For each point the points next to it in the Delaunay triangulation, the nearest first: they, and
/// no others, cut something off its cell. `None` when the triangulation leaves a point out, as it
/// does with points in a row.
fn neighbours(sites: &[Coord<f64>]) -> Option<Vec<Vec<usize>>> {
    // `+ 0.0`: a negative zero is a zero.
    let key = |c: Coord<f64>| ((c.x + 0.0).to_bits(), (c.y + 0.0).to_bits());
    let at: HashMap<_, usize> = sites.iter().map(|c| key(*c)).zip(0..).collect();
    let mut next: Vec<Vec<usize>> = vec![Vec::new(); sites.len()];
    for t in crate::triangles::delaunay(sites.to_vec())? {
        tick();
        let [a, b, c] = t.to_array().map(|c| at.get(&key(c)).copied());
        let (a, b, c) = (a?, b?, c?);
        next[a].extend([b, c]);
        next[b].extend([a, c]);
        next[c].extend([a, b]);
    }
    for (i, next) in next.iter_mut().enumerate() {
        tick();
        let far = |j: usize| {
            let d = sites[j] - sites[i];
            d.x * d.x + d.y * d.y
        };
        next.sort_unstable_by(|a, b| far(*a).total_cmp(&far(*b)).then(a.cmp(b)));
        next.dedup();
    }
    next.iter().all(|n| !n.is_empty()).then_some(next)
}

/// Every cell on its own. None when the query was cancelled.
fn cut(sites: &[Coord<f64>], extent: Rect<f64>) -> Option<(Vec<Cell>, Vec<Coord<f64>>)> {
    let neighbours = neighbours(sites);
    let near = if neighbours.is_none() {
        tree(sites)
    } else {
        RTree::new()
    };
    let mut corners = Corners {
        size: extent.width().max(extent.height()) * 1e-12,
        seen: HashMap::new(),
        at: Vec::new(),
    };
    let mut cells = Vec::with_capacity(sites.len());
    for (i, &p) in sites.iter().enumerate() {
        // Around the point as origin, which keeps the digits of small cells.
        let (lo, hi) = (extent.min() - p, extent.max() - p);
        let mut cell = vec![
            (lo, false),
            (Coord { x: hi.x, y: lo.y }, false),
            (hi, false),
            (Coord { x: lo.x, y: hi.y }, false),
        ];
        let reach = |cell: &[(Coord<f64>, bool)]| {
            cell.iter()
                .map(|(c, _)| c.x * c.x + c.y * c.y)
                .fold(0.0, f64::max)
        };
        let mut farthest = reach(&cell);
        for &q in neighbours.iter().flat_map(|n| &n[i]) {
            tick_over(cell.len());
            let d = sites[q] - p;
            if let Some(smaller) = keep_nearer(&cell, d, (d.x * d.x + d.y * d.y) / 2.0) {
                cell = smaller;
            }
        }
        for q in near.nearest_neighbor_iter([p.x, p.y]) {
            tick_over(cell.len());
            if crate::cancel::stopped() {
                return None;
            }
            if q.data == i {
                continue;
            }
            let d = sites[q.data] - p;
            let square = d.x * d.x + d.y * d.y;
            // A point more than twice as far as the farthest corner cuts nothing off.
            if square > 4.0 * farthest {
                break;
            }
            if let Some(smaller) = keep_nearer(&cell, d, square / 2.0) {
                cell = smaller;
                farthest = reach(&cell);
            }
        }
        let mut ids: Cell = Vec::with_capacity(cell.len());
        for (c, inner) in cell {
            let id = corners.id(c + p, extent.min());
            match ids.last_mut() {
                // An edge that rounding made: the next one takes its place.
                Some(last) if last.0 == id => last.1 = inner,
                _ => ids.push((id, inner)),
            }
        }
        while ids.len() > 1 && ids.first().map(|f| f.0) == ids.last().map(|l| l.0) {
            ids.pop();
        }
        cells.push(ids);
    }
    Some((cells, corners.at))
}

/// The part of the convex `cell` where `c · d <= half`, or None when that is all of it.
fn keep_nearer(
    cell: &[(Coord<f64>, bool)],
    d: Coord<f64>,
    half: f64,
) -> Option<Vec<(Coord<f64>, bool)>> {
    let side: Vec<f64> = cell
        .iter()
        .map(|(c, _)| c.x * d.x + c.y * d.y - half)
        .collect();
    side.iter().any(|&s| s > 0.0).then_some(())?;
    let mut kept = Vec::with_capacity(cell.len() + 1);
    for (k, &(a, inner)) in cell.iter().enumerate() {
        let next = (k + 1) % cell.len();
        let (b, _) = cell[next];
        let (sa, sb) = (side[k], side[next]);
        let crossing = || a + (b - a) * (sa / (sa - sb));
        if sa <= 0.0 {
            kept.push((a, inner));
            if sb > 0.0 {
                kept.push((crossing(), true));
            }
        } else if sb <= 0.0 {
            kept.push((crossing(), inner));
        }
    }
    Some(kept)
}

/// The Voronoi cells of the distinct points among `points`, one for each. None for fewer than
/// two points.
pub(crate) fn polygons(
    points: Vec<Coord<f64>>,
    tolerance: f64,
    extend: Option<Rect<f64>>,
) -> Option<Vec<Polygon<f64>>> {
    let sites = distinct(points, tolerance)?;
    (sites.len() >= 2).then_some(())?;
    let extent = extent(&sites, extend)?;
    let (cells, at) = cut(&sites, extent)?;
    let ring = |cell: Cell| LineString::new(cell.into_iter().map(|(i, _)| at[i]).collect());
    Some(
        cells
            .into_iter()
            .map(|cell| Polygon::new(ring(cell), Vec::new()))
            .collect(),
    )
}

/// The lines between the cells of [`polygons`].
pub(crate) fn lines(
    points: Vec<Coord<f64>>,
    tolerance: f64,
    extend: Option<Rect<f64>>,
) -> Option<Vec<Line<f64>>> {
    let sites = distinct(points, tolerance)?;
    (sites.len() >= 2).then_some(())?;
    let extent = extent(&sites, extend)?;
    let (cells, at) = cut(&sites, extent)?;
    let mut edges = BTreeSet::new();
    for cell in &cells {
        for (k, &(a, inner)) in cell.iter().enumerate() {
            let (b, _) = cell[(k + 1) % cell.len()];
            if inner && a != b {
                edges.insert((a.min(b), a.max(b)));
            }
        }
    }
    Some(
        edges
            .into_iter()
            .map(|(a, b)| Line::new(at[a], at[b]))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo::{Area, Euclidean, Intersects, Length};

    fn coords(points: &[(f64, f64)]) -> Vec<Coord<f64>> {
        points.iter().map(|&(x, y)| Coord { x, y }).collect()
    }

    /// One cell for each point, which lies in it, and the cells fill the extent.
    fn check(points: Vec<Coord<f64>>) {
        let sites = distinct(points.clone(), 0.0).unwrap();
        let whole = extent(&sites, None).unwrap().unsigned_area();
        let cells = polygons(points, 0.0, None).unwrap();
        assert_eq!(cells.len(), sites.len(), "{sites:?}");
        let filled: f64 = cells.iter().map(Area::unsigned_area).sum();
        assert!((filled - whole).abs() < 1e-9 * whole, "{sites:?}");
        for s in &sites {
            let n = cells.iter().filter(|c| c.intersects(s)).count();
            assert_eq!(n, 1, "{s:?} of {sites:?}");
        }
    }

    /// Cells that are far longer than wide, as along a straight border: each is what every other
    /// point leaves of the extent (#2442).
    #[test]
    fn points_nearly_in_a_row() {
        let sites: Vec<_> = (0..60_u32)
            .map(|i| Coord {
                x: -141.0 - f64::from(i * i % 17) * 1e-6,
                y: 60.0 + f64::from(i) * 0.01 + f64::from(i * 7 % 5) * 1e-3,
            })
            .collect();
        let sites = distinct(sites, 0.0).unwrap();
        assert!(neighbours(&sites).is_some());
        let extent = extent(&sites, None).unwrap();
        let cells = polygons(sites.clone(), 0.0, None).unwrap();
        for (p, cell) in sites.iter().zip(&cells) {
            let corners = extent.to_polygon().exterior().0[..4].to_vec();
            let mut own: Vec<_> = corners.into_iter().map(|c| (c - *p, false)).collect();
            for q in sites.iter().filter(|q| *q != p) {
                let d = *q - *p;
                own = keep_nearer(&own, d, (d.x * d.x + d.y * d.y) / 2.0).unwrap_or(own);
            }
            let own = Polygon::new(own.into_iter().map(|(c, _)| c).collect(), vec![]);
            let (own, cell) = (own.unsigned_area(), cell.unsigned_area());
            assert!((own - cell).abs() < 1e-9 * own, "{own} {cell} at {p:?}");
        }
    }

    /// A diagram too narrow or too wide to compute with is no diagram (#2454): the first one
    /// here is what the fuzz job found.
    #[test]
    fn an_extreme_extent_has_no_diagram() {
        let tiny = f64::from_le_bytes([b'i', b's', b'j', 0xff, 0, 0, 0, 0]);
        let wide = Rect::new((-1e200, -1e200), (1e200, 1e200));
        for (points, extend) in [
            (vec![(tiny, 0.0), (0.0, 0.0)], None),
            (vec![(0.0, 0.0), (1e-160, 0.0), (0.0, 1e-160)], None),
            (vec![(-1e300, 0.0), (1e300, 0.0), (0.0, 1e300)], None),
            (vec![(-1.7e308, 0.0), (1.7e308, 1.0)], None),
            (vec![(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)], Some(wide)),
        ] {
            let points = coords(&points);
            assert_eq!(polygons(points.clone(), 0.0, extend), None, "{points:?}");
            assert_eq!(lines(points.clone(), 0.0, extend), None, "{points:?}");
        }
    }

    /// Far from where maps are, but not too far, and the smallest steps between coordinates.
    #[test]
    fn large_and_small_extents_have_a_diagram() {
        for size in [1e-140, 1e-20, 1e20, 1e140] {
            check(coords(&[
                (0.0, 0.0),
                (size, 0.0),
                (0.0, size),
                (size, size * 0.7),
            ]));
        }
        let next = 1e9_f64.next_up();
        for points in [
            [(1e9, 1e9), (next, 1e9), (1e9, next)],
            [(1e100, 0.0), (1e100_f64.next_up(), 0.0), (1e100, 1e84)],
        ] {
            assert!(polygons(coords(&points), 0.0, None).is_some(), "{points:?}");
            assert!(lines(coords(&points), 0.0, None).is_some(), "{points:?}");
        }
    }

    #[test]
    fn one_cell_for_every_point() {
        let table: [&[(f64, f64)]; 5] = [
            &[
                (4.0, 50.0),
                (4.0, 50.4),
                (4.1, 50.0),
                (4.1, 50.1),
                (4.1, 50.3),
                (4.2, 50.3),
                (4.3, 50.2),
                (4.4, 50.1),
                (4.4, 50.2),
                (4.5, 50.0),
            ],
            &[(0.0, 0.0), (1.0, 1.0)],
            &[(4.0, 50.0), (4.1, 50.0), (4.2, 50.0)],
            &[(4.3, 50.2), (4.4, 50.1), (4.5, 50.0)],
            &[(4.0, 50.0), (4.1, 50.1), (4.0, 50.1), (4.1, 50.0)],
        ];
        for points in table {
            check(coords(points));
        }
    }

    #[test]
    fn random_points_on_a_raster() {
        let mut state = 2206_u64;
        let mut next = |n: u64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            (state >> 33) % n
        };
        for round in 0..600 {
            let n = 2 + next(30);
            let side = 2 + next(9);
            let (x0, y0, step) = match round % 3 {
                0 => (4.0, 50.0, 0.1),
                1 => (155_000.0, 463_000.0, 25.0),
                _ => (0.0, 0.0, 1.0),
            };
            let points: Vec<Coord<f64>> = (0..n)
                .map(|_| Coord {
                    x: x0 + step * next(side) as f64,
                    y: y0 + step * next(side) as f64,
                })
                .collect();
            if distinct(points.clone(), 0.0).unwrap().len() >= 2 {
                check(points);
            }
        }
    }

    #[test]
    fn lines_have_a_length() {
        let square = coords(&[(4.0, 50.0), (4.1, 50.1), (4.0, 50.1), (4.1, 50.0)]);
        let length = |l: &[Line<f64>]| l.iter().map(|l| Euclidean.length(l)).sum::<f64>();
        let l = lines(square, 0.0, None).unwrap();
        assert_eq!(l.len(), 4);
        assert!((length(&l) - 0.4).abs() < 1e-9);
        // Points in a row have parallel lines between them.
        let row = coords(&[(0.0, 0.0), (1.0, 0.0), (3.0, 0.0)]);
        let l = lines(row, 0.0, None).unwrap();
        assert_eq!(l.len(), 2);
        assert!((length(&l) - 6.0).abs() < 1e-9);
    }

    #[test]
    fn near_points_are_one_with_a_tolerance() {
        let points = coords(&[(0.0, 0.0), (0.1, 0.0), (5.0, 0.0), (5.0, 5.0)]);
        assert_eq!(polygons(points.clone(), 0.0, None).unwrap().len(), 4);
        assert_eq!(polygons(points, 0.5, None).unwrap().len(), 3);
        assert_eq!(polygons(coords(&[(1.0, 1.0)]), 0.0, None), None);
        assert_eq!(
            polygons(coords(&[(1.0, 1.0), (f64::NAN, 1.0)]), 0.0, None),
            None
        );
    }
}
