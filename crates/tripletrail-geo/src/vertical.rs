//! Geometries with vertices above each other: lifts, shafts, masts and walls.
//!
//! The Z and M of a geometry are kept by (x, y) ([`Zm`]), which cannot hold two heights at one
//! place. Such a geometry is read with its true 3-D form as well ([`Geom::surface`]). Functions
//! that need every height, or that rewrite vertices, take them from here.

use crate::literal::{Crs, Geom, Zm, geom_literal, z_conflicts};
use crate::solid::{P3, Patch, Surface, SurfaceKind, from_geometry};
use geo::{Coord, CoordsIter, Geometry, GeometryCollection};
use oxigraph::model::Term;
use std::sync::Arc;

/// The 3-D form, when its points are the vertices of the geometry, in the same order.
fn vertices(g: &Geom) -> Option<&Surface> {
    let s = g.surface.as_deref()?;
    matches!(
        s.kind,
        SurfaceKind::Point
            | SurfaceKind::MultiPoint
            | SurfaceKind::LineString
            | SurfaceKind::MultiLineString
            | SurfaceKind::Polygon
            | SurfaceKind::MultiPolygon
    )
    .then_some(s)
}

/// Z and M (NaN where absent) of each vertex, in the order of `coords_iter`.
pub(crate) fn heights(g: &Geom) -> Vec<(f64, f64)> {
    if let Some(s) = vertices(g) {
        let points = s.patches.iter().flatten().flatten();
        let heights: Vec<_> = points.map(|p| (p[2], f64::NAN)).collect();
        if heights.len() == g.geometry.coords_count() {
            return heights;
        }
    }
    let at = |c| g.zm.as_deref().and_then(|zm| zm.at(c));
    let coords = g.geometry.coords_iter();
    coords
        .map(|c| at(c).unwrap_or((f64::NAN, f64::NAN)))
        .collect()
}

/// The literal of `geometry` when its vertices are those of `sources`, one after the other or in
/// reverse, and some are above each other: then each height is known by its place in the order.
pub(crate) fn in_order(geometry: &Geometry<f64>, crs: &Crs, sources: &[Arc<Geom>]) -> Option<Term> {
    // One geometry with heights by (x, y) has no such vertices.
    (sources.len() > 1 || sources.first()?.surface.is_some()).then_some(())?;
    let only_z = |g: &Arc<Geom>| g.zm.as_ref().is_some_and(|zm| zm.has_z && !zm.has_m);
    sources.iter().all(only_z).then_some(())?;
    let count: usize = sources.iter().map(|g| g.geometry.coords_count()).sum();
    (count == geometry.coords_count()).then_some(())?;
    let given = || sources.iter().flat_map(|g| g.geometry.coords_iter());
    let mut values: Vec<(f64, f64)> = Vec::with_capacity(count);
    if given().eq(geometry.coords_iter()) {
        values.extend(sources.iter().flat_map(|g| heights(g)));
    } else {
        let mut reversed: Vec<_> = geometry.coords_iter().collect();
        reversed.reverse();
        given().eq(reversed).then_some(())?;
        values.extend(sources.iter().flat_map(|g| heights(g)));
        values.reverse();
    }
    z_conflicts(geometry, &values).then_some(())?;
    let z: Vec<f64> = values.iter().map(|v| v.0).collect();
    let surface = from_geometry(geometry, &z)?;
    Some(geom_literal(&Geom::from_surface(surface, crs.clone())))
}

/// Vertex `n` of a line, from 0, with its height.
pub(crate) fn vertex(g: &Geom, n: usize) -> Option<Term> {
    let c = g.geometry.coords_iter().nth(n)?;
    let zm =
        g.zm.as_deref()
            .map_or((false, false), |zm| (zm.has_z, zm.has_m));
    let point = Geometry::Point(c.into());
    if zm == (false, false) {
        return Some(geom_literal(&Geom::new(point, g.crs.clone())));
    }
    let values = heights(g).get(n).copied().into_iter().collect();
    Some(literal(point, g.crs.clone(), zm, values))
}

/// A geometry with a Z or M, or both, for each of its vertices in order.
pub(crate) fn literal(
    geometry: Geometry<f64>,
    crs: Crs,
    (z, m): (bool, bool),
    values: Vec<(f64, f64)>,
) -> Term {
    if z && !m && z_conflicts(&geometry, &values) {
        let z: Vec<f64> = values.iter().map(|v| v.0).collect();
        if let Some(s) = from_geometry(&geometry, &z) {
            return geom_literal(&Geom::from_surface(s, crs));
        }
    }
    let zm = Zm::from_coords(&geometry, z, m, values);
    let mut g = Geom::new(geometry, crs);
    g.zm = Some(Arc::new(zm));
    geom_literal(&g)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// The points of a multipoint, together.
    Points,
    Line,
    Ring,
}

/// `g` with the points of each of its parts rewritten by `f`, when it has vertices above each
/// other; `None` otherwise. A line left with one point is dropped, and a ring with fewer than
/// four.
pub(crate) fn rewritten(g: &Geom, f: impl Fn(&[P3], Part) -> Vec<P3>) -> Option<Term> {
    let s = vertices(g)?;
    let patches: Vec<Patch> = match s.kind {
        SurfaceKind::Point => s.patches.clone(),
        SurfaceKind::MultiPoint => {
            let points: Vec<P3> = s.patches.iter().flatten().flatten().copied().collect();
            f(&points, Part::Points)
                .into_iter()
                .map(|p| vec![vec![p]])
                .collect()
        }
        SurfaceKind::LineString | SurfaceKind::MultiLineString => {
            let lines = s.patches.iter().flatten().map(|l| f(l, Part::Line));
            lines.filter(|l| l.len() >= 2).map(|l| vec![l]).collect()
        }
        _ => {
            let polygons = s.patches.iter().filter_map(|p| {
                let mut rings = p.iter().map(|r| f(r, Part::Ring));
                let shell = rings.next().filter(|r| r.len() >= 4)?;
                let holes = rings.filter(|r| r.len() >= 4);
                Some(std::iter::once(shell).chain(holes).collect())
            });
            polygons.collect()
        }
    };
    if patches.is_empty() {
        let none = Geometry::GeometryCollection(GeometryCollection(Vec::new()));
        return Some(geom_literal(&Geom::new(none, g.crs.clone())));
    }
    let surface = Surface::new(s.kind, patches);
    Some(geom_literal(&Geom::from_surface(surface, g.crs.clone())))
}

/// [`rewritten`] with X and Y moved by `f`, and without the points that repeat the one before.
pub(crate) fn moved(g: &Geom, f: impl Fn(Coord<f64>) -> Coord<f64>) -> Option<Term> {
    rewritten(g, |points, part| {
        let to = |p: &P3| {
            let c = f(Coord { x: p[0], y: p[1] });
            [c.x, c.y, p[2]]
        };
        let mut out: Vec<P3> = points.iter().map(to).collect();
        if part != Part::Points {
            out.dedup();
        }
        out
    })
}

/// The line through the vertices of `parts`, in order, when some follow each other vertically.
pub(crate) fn joined<'a>(parts: impl Iterator<Item = &'a Geom>, crs: &Crs) -> Option<Term> {
    let mut line: Vec<P3> = Vec::new();
    for g in parts {
        g.zm.as_deref().filter(|zm| zm.has_z && !zm.has_m)?;
        for (c, (z, _)) in g.geometry.coords_iter().zip(heights(g)) {
            if line.last() != Some(&[c.x, c.y, z]) {
                line.push([c.x, c.y, z]);
            }
        }
    }
    let vertical = |w: &[P3]| w[0][..2] == w[1][..2];
    line.windows(2).any(vertical).then_some(())?;
    let surface = Surface::new(SurfaceKind::LineString, vec![vec![line]]);
    Some(geom_literal(&Geom::from_surface(surface, crs.clone())))
}
