//! Discrete global grid literals (GeoSPARQL 1.1 `geof:asDGGS`), using H3 cells.
//!
//! The literal lists the cells covering a geometry, in the AusPIX `CELLLIST` style:
//! `"CELLLIST ((8a1f... 8a1f...))"^^<http://w3id.org/tripletrail/dggs#h3Literal>`. These literals are
//! geometries too: every `geof:` and `st:` function accepts them, as the outline of their cells.

use crate::functions::{Func, GEOF, ST, func, geom};
use crate::literal::{Crs, Geom};
use geo::{Coord, CoordsIter, Geometry, Line, LineString, MapCoords, MultiPolygon, Polygon, Rect};
use h3o::geom::{ContainmentMode, PlotterBuilder, SolventBuilder, TilerBuilder};
use h3o::{CellIndex, LatLng, Resolution};
use oxigraph::model::{Literal, NamedNodeRef, Term};

/// Datatype of H3 cell lists.
pub const H3_LITERAL: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://w3id.org/tripletrail/dggs#h3Literal");

/// Resolution used when `geof:asDGGS` is given none: about 0.1 km² cells, 200 m across.
const DEFAULT_RESOLUTION: u8 = 9;

/// Most cells a cell list may hold. Covering a large area at a fine resolution would
/// otherwise run for minutes and build a literal of hundreds of megabytes (a 4° square at the
/// default resolution is about two million cells), so such a call is an error instead.
const MAX_CELLS: f64 = 100_000.0;

/// The memory the tiler takes for a place where two rings of a polygon cross. A valid polygon has
/// none.
const CROSSING_BYTES: usize = 2560;

/// About how many cells of `resolution` cover the polygons of `g` (in lon/lat degrees), at
/// most. Holes are ignored.
fn estimated_cells(g: &Geometry<f64>, resolution: Resolution) -> f64 {
    fn shells(g: &Geometry<f64>) -> f64 {
        let shell = |p: &geo::Polygon<f64>| {
            crate::functions::geodesic_area(&Geometry::Polygon(geo::Polygon::new(
                p.exterior().clone(),
                vec![],
            )))
        };
        match g {
            Geometry::Polygon(p) => shell(p),
            Geometry::MultiPolygon(m) => m.0.iter().map(shell).sum(),
            Geometry::Rect(_) | Geometry::Triangle(_) => crate::functions::geodesic_area(g),
            Geometry::GeometryCollection(c) => c.0.iter().map(shells).sum(),
            _ => 0.0,
        }
    }
    shells(g) / 1e6 / resolution.area_km2()
}

/// Whether a polygon in longitude and latitude crosses the 180° meridian: the tiler's own rule, an
/// outer ring with an edge of over 180°.
fn crosses_meridian(p: &Polygon<f64>) -> bool {
    p.exterior()
        .lines()
        .any(|l| (l.start.x - l.end.x).to_radians().abs() > std::f64::consts::PI)
}

/// Whether a polygon that [`crosses_meridian`] by that rule goes all the way round instead, as the
/// rectangle around the world does: it has a side along −180° and another along 180° (#2551).
fn goes_round(p: &Polygon<f64>) -> bool {
    let along = |x: f64| {
        p.exterior()
            .lines()
            .any(|l| l.start.x == x && l.end.x == x && l.start.y != l.end.y)
    };
    along(-180.0) && along(180.0)
}

/// The parts of a polygon that crosses the 180° meridian, west and east of it: the same steps as
/// the tiler's, so the cells are the same. One that [`goes_round`] is cut at 0° too.
fn cut_at_meridian(p: &Polygon<f64>) -> Vec<Polygon<f64>> {
    // The part with negative longitudes comes after 180°, so that the polygon is in one piece;
    // one that goes round is in one piece already.
    let round = goes_round(p);
    let whole = MultiPolygon(vec![p.map_coords(|c| Coord {
        x: if c.x < 0.0 && !round {
            c.x + 360.0
        } else {
            c.x
        },
        y: c.y,
    })]);
    let side = |from: f64, shift: f64, meridian: f64| {
        let half = Rect::new((from, -90.0), (from + 180.0, 90.0)).to_polygon();
        let half = MultiPolygon(vec![half]);
        let parts = crate::overlay::overlay(crate::overlay::Overlay::Intersection, &whole, &half);
        parts.0.into_iter().map(move |part| {
            let part = part.map_coords(|c| Coord {
                x: c.x + shift,
                y: c.y,
            });
            let (outer, holes) = part.into_inner();
            let holes = holes.into_iter().map(|r| on_meridian(r, meridian));
            Polygon::new(on_meridian(outer, meridian), holes.collect())
        })
    };
    let (from, shift) = if round {
        (-180.0, 0.0)
    } else {
        (180.0, -360.0)
    };
    side(from, shift, -180.0)
        .chain(side(0.0, 0.0, 180.0))
        .collect()
}

/// A ring whose corners beside the meridian are on it. The overlay puts corners on a grid, so they
/// come out just beside it, and the cells there would be left out.
fn on_meridian(mut ring: LineString<f64>, meridian: f64) -> LineString<f64> {
    /// As the tiler has it: 1e-6 radians.
    const NEAR: f64 = 6e-5;
    for c in ring.coords_mut() {
        if (c.x - meridian).abs() <= NEAR {
            c.x = meridian;
        }
    }
    ring
}

/// The H3 cells covering a geometry given in longitude, latitude degrees, sorted.
pub(crate) fn cells(g: &Geometry<f64>, resolution: Resolution) -> Option<Vec<CellIndex>> {
    let mut out = Vec::new();
    let point = |c: Coord<f64>| LatLng::new(c.y, c.x).ok().map(|ll| ll.to_cell(resolution));
    fn walk(
        g: &Geometry<f64>,
        resolution: Resolution,
        out: &mut Vec<CellIndex>,
        point: &dyn Fn(Coord<f64>) -> Option<CellIndex>,
    ) -> Option<()> {
        match g {
            Geometry::Point(p) => out.push(point(p.0)?),
            Geometry::MultiPoint(m) => {
                for p in m {
                    out.push(point(p.0)?);
                }
            }
            Geometry::Line(_) | Geometry::LineString(_) | Geometry::MultiLineString(_) => {
                let mut plotter = PlotterBuilder::new(resolution).build();
                let lines: Vec<Line<f64>> = match g {
                    Geometry::Line(l) => vec![*l],
                    Geometry::LineString(l) => l.lines().collect(),
                    Geometry::MultiLineString(m) => m.iter().flat_map(|l| l.lines()).collect(),
                    _ => unreachable!(),
                };
                for l in lines {
                    if l.start == l.end {
                        out.push(point(l.start)?);
                    } else {
                        plotter.add(l).ok()?;
                    }
                }
                for c in plotter.plot() {
                    crate::ticking::tick();
                    crate::ticking::grows(out);
                    out.push(c.ok()?);
                }
            }
            Geometry::Polygon(_)
            | Geometry::MultiPolygon(_)
            | Geometry::Rect(_)
            | Geometry::Triangle(_) => {
                let polygons: Vec<geo::Polygon<f64>> = match g {
                    Geometry::Polygon(p) => vec![p.clone()],
                    Geometry::MultiPolygon(m) => m.0.clone(),
                    Geometry::Rect(r) => vec![r.to_polygon()],
                    Geometry::Triangle(t) => vec![t.to_polygon()],
                    _ => unreachable!(),
                };
                // Each by itself: the tiler keeps every place where the rings of its polygons
                // cross, and what covers one of them is part of what covers them all.
                for p in polygons {
                    let edges = crate::overlay::edges(std::iter::once(&p));
                    crate::overlay::crossings_fit(
                        &edges,
                        crate::overlay::EDGE_BYTES,
                        CROSSING_BYTES,
                    );
                    // Cut at the 180° meridian here: the tiler would do that with the overlays of
                    // `geo`, which don't stop.
                    let mut tiler = TilerBuilder::new(resolution)
                        .containment_mode(ContainmentMode::Covers)
                        .disable_transmeridian_heuristic()
                        .build();
                    if crosses_meridian(&p) {
                        // Only to have the tiler say whether it takes the polygon.
                        tiler.clone().add(p.clone()).ok()?;
                        for side in cut_at_meridian(&p) {
                            tiler.add(side).ok()?;
                        }
                    } else {
                        tiler.add(p).ok()?;
                    }
                    for cell in tiler.into_coverage() {
                        crate::ticking::tick();
                        crate::ticking::grows(out);
                        out.push(cell);
                    }
                }
            }
            Geometry::GeometryCollection(c) => {
                for g in c {
                    walk(g, resolution, out, point)?;
                }
            }
        }
        Some(())
    }
    walk(g, resolution, &mut out, &point)?;
    out.sort_unstable();
    out.dedup();
    Some(out)
}

/// The `CELLLIST` lexical form of a cell set.
fn cell_list(cells: &[CellIndex]) -> String {
    let list: Vec<String> = cells.iter().map(ToString::to_string).collect();
    format!("CELLLIST (({}))", list.join(" "))
}

/// Parses an H3 cell list: `CELLLIST ((a b c))`, or the cell indexes alone.
pub(crate) fn parse_h3(value: &str) -> Option<Geom> {
    let body = value.trim();
    let body = match body.strip_prefix("CELLLIST") {
        Some(rest) => rest.trim().strip_prefix("((")?.strip_suffix("))")?,
        None => body,
    };
    let mut cells = body
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<CellIndex>().ok())
        .collect::<Option<Vec<_>>>()?;
    cells.sort_unstable();
    cells.dedup();
    let finest = cells.iter().map(|c| c.resolution()).max()?;
    let outline: MultiPolygon<f64> = SolventBuilder::new()
        .enable_heterogeneous_support(finest)
        .build()
        .dissolve(cells)
        .ok()?;
    Some(Geom::new(Geometry::MultiPolygon(outline), Crs::Crs84))
}

pub(crate) fn add_functions(add: &mut dyn FnMut(&str, &str, Func)) {
    // geof:asDGGS(geometry, datatype [, resolution]); also st:ST_H3Cells(geometry [, resolution]).
    let as_dggs = |geometry: &Term, resolution: Option<&Term>| -> Option<Term> {
        let g = geom(geometry)?;
        let lonlat = if g.crs.is_geographic() {
            g.geometry.clone()
        } else {
            crate::crs::transform(&g.geometry, &g.crs, &Crs::Crs84)?
        };
        let resolution = match resolution {
            None => DEFAULT_RESOLUTION,
            Some(Term::Literal(l)) => l.value().parse().ok()?,
            Some(_) => return None,
        };
        let resolution = Resolution::try_from(resolution).ok()?;
        lonlat.coords_iter().next()?;
        // A latitude past a pole has no geodesic area (NaN), which no estimate can bound: the
        // tiler would then cover most of the globe.
        if lonlat
            .coords_iter()
            .any(|c| !c.x.is_finite() || !(-90.0..=90.0).contains(&c.y))
        {
            return None;
        }
        let estimate = estimated_cells(&lonlat, resolution);
        if estimate.is_nan() || estimate > MAX_CELLS {
            return None;
        }
        let cells = cells(&lonlat, resolution)?;
        Some(Literal::new_typed_literal(cell_list(&cells), H3_LITERAL).into())
    };
    add(
        GEOF,
        "asDGGS",
        func(move |args| match args {
            [g, Term::NamedNode(dt)] if dt.as_ref() == H3_LITERAL => as_dggs(g, None),
            [g, Term::NamedNode(dt), r] if dt.as_ref() == H3_LITERAL => as_dggs(g, Some(r)),
            _ => None,
        }),
    );
    add(
        ST,
        "ST_H3Cells",
        func(move |args| match args {
            [g] => as_dggs(g, None),
            [g, r] => as_dggs(g, Some(r)),
            _ => None,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cancel::{Budget, Control};
    use geo::{LineString, Polygon, Rect};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// `n` squares of one degree, spread over five.
    fn squares(n: u32) -> Vec<Polygon<f64>> {
        (0..n)
            .map(|i| {
                let at = |k: f64| (f64::from(i) * k).fract() * 5.0;
                let (x, y) = (at(0.618_034), at(0.414_214));
                Rect::new((x, y), (x + 1.0, y + 1.0)).to_polygon()
            })
            .collect()
    }

    fn within_limits(g: &Geometry<f64>) -> Option<Vec<CellIndex>> {
        let start = Instant::now();
        let control = Control::new(Arc::new(move || start.elapsed() > Duration::from_secs(60)))
            .with_budget(Budget::new(200_000_000));
        crate::limited(control, || cells(g, Resolution::Two)).flatten()
    }

    #[test]
    fn areas_that_overlap_are_covered_one_by_one() {
        let areas = MultiPolygon(squares(40));
        let mut tiler = TilerBuilder::new(Resolution::Two)
            .containment_mode(ContainmentMode::Covers)
            .build();
        areas.iter().for_each(|p| tiler.add(p.clone()).unwrap());
        let mut together: Vec<_> = tiler.into_coverage().collect();
        together.sort_unstable();
        together.dedup();
        assert_eq!(within_limits(&areas.into()), Some(together));

        assert!(within_limits(&MultiPolygon(squares(4000)).into()).is_some());
    }

    /// The cells of areas over the 180° meridian are those of the tiler's own way of cutting them.
    #[test]
    fn areas_over_the_meridian_have_the_cells_of_the_tiler() {
        let area = |outer: &[(f64, f64)], holes: &[&[(f64, f64)]]| {
            let holes = holes.iter().map(|h| LineString::from(h.to_vec()));
            Polygon::new(LineString::from(outer.to_vec()), holes.collect())
        };
        let small = [(179.0, 10.0), (-179.0, 10.3), (-178.8, 12.0), (179.2, 11.9)];
        let large = [(170.0, -20.0), (-165.0, -22.0), (-168.0, 8.0), (172.0, 9.0)];
        let areas = [
            area(&small, &[]),
            area(
                &large,
                &[&[(177.0, -9.0), (-176.0, -9.0), (-176.0, 2.0), (177.0, 2.0)]],
            ),
            // Corners on the meridian, written with either sign.
            area(
                &[(180.0, 0.0), (-170.0, 5.0), (180.0, 10.0), (170.0, 5.0)],
                &[],
            ),
            area(
                &[(-180.0, 0.0), (-170.0, 5.0), (-180.0, 10.0), (170.0, 5.0)],
                &[],
            ),
            area(
                &[(179.0, 60.0), (-179.0, 60.0), (-179.0, 85.0), (179.0, 85.0)],
                &[],
            ),
        ];
        for (n, area) in areas.iter().enumerate() {
            assert!(crosses_meridian(area), "{n}");
            for resolution in [Resolution::One, Resolution::Three] {
                let mut tiler = TilerBuilder::new(resolution)
                    .containment_mode(ContainmentMode::Covers)
                    .build();
                tiler.add(area.clone()).unwrap();
                let mut expected: Vec<_> = tiler.into_coverage().collect();
                expected.sort_unstable();
                expected.dedup();
                assert!(!expected.is_empty(), "{n}");
                let found = cells(&Geometry::Polygon(area.clone()), resolution).unwrap();
                assert_eq!(found.len(), expected.len(), "{n} at {resolution}");
                assert!(found == expected, "{n} at {resolution}");
            }
        }
    }

    /// An area that goes all the way round has the cells of its two halves (#2551). The tiler takes
    /// it for one that crosses the meridian, without a width.
    #[test]
    fn an_area_around_the_world_has_the_cells_of_its_halves() {
        let of = |areas: Vec<Polygon<f64>>, resolution| {
            let areas = Geometry::MultiPolygon(MultiPolygon(areas));
            cells(&areas, resolution).unwrap()
        };
        let world = Rect::new((-180.0, -90.0), (180.0, 90.0)).to_polygon();
        assert_eq!(of(vec![world.clone()], Resolution::Zero).len(), 122);
        for (south, north) in [(-90.0, 90.0), (-30.0, 20.0), (40.0, 90.0)] {
            let part = |west: f64, east: f64| Rect::new((west, south), (east, north)).to_polygon();
            for resolution in [Resolution::Zero, Resolution::Two] {
                let whole = of(vec![part(-180.0, 180.0)], resolution);
                let halves = of(vec![part(-180.0, 0.0), part(0.0, 180.0)], resolution);
                assert_eq!(
                    whole.len(),
                    halves.len(),
                    "{south} to {north} at {resolution}"
                );
                assert!(whole == halves, "{south} to {north} at {resolution}");
            }
        }
        // A hole stays one, and its size is known, so that a fine resolution is refused.
        let hole = Rect::new((-60.0, -40.0), (70.0, 40.0))
            .to_polygon()
            .into_inner()
            .0;
        let holed = Polygon::new(world.exterior().clone(), vec![hole]);
        let inside = LatLng::new(0.0, 5.0).unwrap().to_cell(Resolution::Two);
        let outside = LatLng::new(0.0, 100.0).unwrap().to_cell(Resolution::Two);
        let found = of(vec![holed], Resolution::Two);
        assert!(!found.contains(&inside) && found.contains(&outside));
        let world = Geometry::Polygon(world);
        assert!(estimated_cells(&world, Resolution::Nine) > MAX_CELLS);
        assert!(estimated_cells(&world, Resolution::Zero) < MAX_CELLS);
    }

    /// A hole beside the meridian stays where it is. The tiler's own way draws it out to the
    /// meridian, so that the cells between the two are missing.
    #[test]
    fn a_hole_beside_the_meridian_is_only_a_hole() {
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
            LineString::from(vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)])
        };
        let of = |areas: Vec<Polygon<f64>>| {
            cells(
                &Geometry::MultiPolygon(MultiPolygon(areas)),
                Resolution::Three,
            )
            .unwrap()
        };
        for (x0, x1) in [(172.0, 174.0), (-174.0, -172.0)] {
            let hole = rect(x0, -9.0, x1, 2.0);
            let over = Polygon::new(rect(170.0, -20.0, -168.0, 8.0), vec![hole.clone()]);
            assert!(crosses_meridian(&over));
            let (east, west) = if x0 > 0.0 {
                (vec![hole], vec![])
            } else {
                (vec![], vec![hole])
            };
            let by_hand = vec![
                Polygon::new(rect(170.0, -20.0, 180.0, 8.0), east),
                Polygon::new(rect(-180.0, -20.0, -168.0, 8.0), west),
            ];
            assert_eq!(of(vec![over]), of(by_hand));
        }
    }

    #[test]
    fn a_ring_that_crosses_others_too_often_has_no_cells() {
        let holes: Vec<LineString<f64>> = squares(4000)
            .into_iter()
            .map(|p| p.into_inner().0)
            .collect();
        let around = Rect::new((-1.0, -1.0), (7.0, 7.0)).to_polygon();
        let (around, _) = around.into_inner();
        assert!(within_limits(&Polygon::new(around, holes).into()).is_none());
    }
}
