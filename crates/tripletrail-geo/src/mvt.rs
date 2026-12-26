//! Mapbox Vector Tiles: `st:ST_AsMVTGeom` (a geometry in tile coordinates) and the encoder of
//! `ST_AsMVT` (a Mapbox Vector Tile 2.1 protobuf, written by hand), used by the `st:ST_AsMVT`
//! aggregate and the `ST_AsMVT` function of the `st` SERVICE.
//!
//! Tiles are returned as `xsd:hexBinary`, like `ST_AsBinary`; the hex of two tiles concatenated
//! is a tile with the layers of both, as with PostGIS's `||` on `bytea`.

use crate::functions::{Func, ST, func, geom, num, same_space};
use crate::literal::{Crs, Geom, geom_literal};
use crate::postgis_processing::{
    HEX_BINARY, lines_of, make_valid, points_of, polygons, polygons_of, remove_repeated, to_hex,
};
use crate::simplify::Simplify;
use geo::orient::{Direction, Orient};
use geo::{
    Area, BoundingRect, Coord, Geometry, LineString, MapCoordsInPlace, MultiLineString, MultiPoint,
    MultiPolygon, Point, Polygon, Rect,
};
use oxigraph::model::vocab::xsd;
use oxigraph::model::{Literal, Term};
use oxigraph::sparql::AggregateFunctionAccumulator;

/// The parts of the highest dimension of a geometry, as PostGIS keeps for a tile.
fn basic(g: &Geometry<f64>) -> Option<Geometry<f64>> {
    let polys = polygons_of(g);
    if !polys.is_empty() {
        return Some(Geometry::MultiPolygon(MultiPolygon(polys)));
    }
    let lines = lines_of(g);
    if !lines.is_empty() {
        return Some(Geometry::MultiLineString(MultiLineString(lines)));
    }
    let points = points_of(g);
    (!points.is_empty()).then_some(Geometry::MultiPoint(MultiPoint(points)))
}

fn round(c: Coord<f64>) -> Coord<f64> {
    Coord {
        x: c.x.round() + 0.0,
        y: c.y.round() + 0.0,
    }
}

/// Points of a ring snapped to the grid, or `None` when it collapses.
fn snap_ring(r: &LineString<f64>) -> Option<LineString<f64>> {
    let c: Vec<Coord<f64>> = r.0.iter().map(|&c| round(c)).collect();
    let c = remove_repeated(&c, 0.0, true);
    let ring = LineString::new(c);
    (ring.0.len() >= 4 && Polygon::new(ring.clone(), vec![]).unsigned_area() > 0.0).then_some(ring)
}

fn snap_polygons(polys: &[Polygon<f64>]) -> Vec<Polygon<f64>> {
    polys
        .iter()
        .filter_map(|p| {
            Some(Polygon::new(
                snap_ring(p.exterior())?,
                p.interiors().iter().filter_map(snap_ring).collect(),
            ))
        })
        .collect()
}

/// Whether box `b` lies within `w`, edges included.
fn within(b: &Rect<f64>, w: &Rect<f64>) -> bool {
    b.min().x >= w.min().x
        && b.min().y >= w.min().y
        && b.max().x <= w.max().x
        && b.max().y <= w.max().y
}

/// Whether boxes `b` and `w` share a point.
fn meets(b: &Rect<f64>, w: &Rect<f64>) -> bool {
    b.min().x <= w.max().x
        && b.max().x >= w.min().x
        && b.min().y <= w.max().y
        && b.max().y >= w.min().y
}

/// The parts of `m` within `window`, as PostGIS's `lwgeom_clip_by_rect` gives them (#594): a
/// line within it as it is, one outside it dropped, and one that crosses its edge cut where it
/// does, its vertices in their order. A general polygon clip cut lines inside the window at a
/// vertex and gave the parts in another order.
fn clip_lines(m: MultiLineString<f64>, window: &Rect<f64>) -> MultiLineString<f64> {
    let mut out = Vec::with_capacity(m.0.len());
    for line in m.0 {
        let Some(b) = line.bounding_rect() else {
            continue;
        };
        if within(&b, window) {
            out.push(line);
            continue;
        }
        if !meets(&b, window) {
            continue;
        }
        let mut run: Vec<Coord<f64>> = Vec::new();
        for segment in line.0.windows(2) {
            let (a, z) = (segment[0], segment[1]);
            let Some((t0, t1)) = clip_segment(a, z, window) else {
                if run.len() >= 2 {
                    out.push(LineString::new(std::mem::take(&mut run)));
                }
                run.clear();
                continue;
            };
            let at = |t: f64| Coord {
                x: a.x + t * (z.x - a.x),
                y: a.y + t * (z.y - a.y),
            };
            let start = if t0 == 0.0 { a } else { at(t0) };
            let end = if t1 == 1.0 { z } else { at(t1) };
            if run.last() != Some(&start) {
                if run.len() >= 2 {
                    out.push(LineString::new(std::mem::take(&mut run)));
                }
                run = vec![start];
            }
            run.push(end);
            if t1 < 1.0 {
                // The line leaves the window here.
                if run.len() >= 2 {
                    out.push(LineString::new(std::mem::take(&mut run)));
                }
                run.clear();
            }
        }
        if run.len() >= 2 {
            out.push(LineString::new(run));
        }
    }
    MultiLineString(out)
}

/// Liang–Barsky: the part `t0..=t1` of the segment from `a` to `z` within `window`, if any.
fn clip_segment(a: Coord<f64>, z: Coord<f64>, window: &Rect<f64>) -> Option<(f64, f64)> {
    let (dx, dy) = (z.x - a.x, z.y - a.y);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [
        (-dx, a.x - window.min().x),
        (dx, window.max().x - a.x),
        (-dy, a.y - window.min().y),
        (dy, window.max().y - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
        }
    }
    (t0 <= t1).then_some((t0, t1))
}

/// PostGIS `ST_AsMVTGeom`: `g` in the coordinate space of a tile covering `bounds`, `extent`
/// units wide, y pointing down; clipped to the tile plus `buffer` when `clip` is set, snapped to
/// integers, with parts that collapse dropped. Polygons have their exterior rings clockwise as
/// drawn in tile coordinates (positive area by the surveyor's formula), as the MVT spec wants.
pub fn tile_geometry(
    g: &Geometry<f64>,
    bounds: Rect<f64>,
    extent: f64,
    buffer: f64,
    clip: bool,
) -> Option<Geometry<f64>> {
    tile_geometry_simplified(g, bounds, extent, buffer, clip, 0.0)
}

/// [`tile_geometry`], with lines and polygon rings first simplified (Douglas–Peucker) to
/// `tolerance` tile units, so a low zoom tile does not carry detail it cannot show. A polygon
/// the simplification makes invalid is repaired as any other.
pub fn tile_geometry_simplified(
    g: &Geometry<f64>,
    bounds: Rect<f64>,
    extent: f64,
    buffer: f64,
    clip: bool,
    tolerance: f64,
) -> Option<Geometry<f64>> {
    tile_geometry_moved(g, |c| c, false, bounds, extent, buffer, clip, tolerance)
}

/// [`tile_geometry_simplified`] of `g` with `moved` applied to each coordinate first, in the
/// same pass that maps it to tile units (#871): no copy of `g` in the CRS of the tile. With
/// `finite`, `None` when a moved coordinate is not finite.
#[allow(clippy::too_many_arguments)]
fn tile_geometry_moved(
    g: &Geometry<f64>,
    moved: impl Fn(Coord<f64>) -> Coord<f64> + Copy,
    finite: bool,
    bounds: Rect<f64>,
    extent: f64,
    buffer: f64,
    clip: bool,
    tolerance: f64,
) -> Option<Geometry<f64>> {
    let (w, h) = (bounds.width(), bounds.height());
    if !(w > 0.0 && h > 0.0 && extent > 0.0 && buffer >= 0.0) {
        return None;
    }
    let (sx, sy) = (extent / w, extent / h);
    let (x0, y1) = (bounds.min().x, bounds.max().y);
    let ok = std::cell::Cell::new(true);
    let ok = &ok;
    let mut t = basic(g)?;
    t.map_coords_in_place(move |c| {
        let c = moved(c);
        if finite && !(c.x.is_finite() && c.y.is_finite()) {
            ok.set(false);
        }
        Coord {
            x: (c.x - x0) * sx,
            y: (y1 - c.y) * sy,
        }
    });
    if !ok.get() {
        return None;
    }
    if tolerance > 0.0 {
        t = match t {
            Geometry::MultiLineString(m) => Geometry::MultiLineString(m.simplified(tolerance)),
            Geometry::MultiPolygon(m) => Geometry::MultiPolygon(m.simplified(tolerance)),
            other => other,
        };
    }
    let (lo, hi) = (-buffer, extent + buffer);
    let window = Rect::new(Coord { x: lo, y: lo }, Coord { x: hi, y: hi });
    match t {
        Geometry::MultiPoint(m) => {
            let mut pts: Vec<Point<f64>> = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for p in m.0 {
                let inside = (lo..=hi).contains(&p.x()) && (lo..=hi).contains(&p.y());
                let p = Point(round(p.0));
                if (inside || !clip) && seen.insert(crate::segments::key(p.0)) {
                    pts.push(p);
                }
            }
            match pts.len() {
                0 => None,
                1 => Some(Geometry::Point(pts[0])),
                _ => Some(Geometry::MultiPoint(MultiPoint(pts))),
            }
        }
        Geometry::MultiLineString(m) => {
            let m = if clip { clip_lines(m, &window) } else { m };
            let lines: Vec<LineString<f64>> =
                m.0.iter()
                    .map(|l| {
                        let c: Vec<Coord<f64>> = l.0.iter().map(|&c| round(c)).collect();
                        LineString::new(remove_repeated(&c, 0.0, false))
                    })
                    .filter(|l| l.0.len() >= 2)
                    .collect();
            match lines.len() {
                0 => None,
                1 => Some(Geometry::LineString(lines.into_iter().next()?)),
                _ => Some(Geometry::MultiLineString(MultiLineString(lines))),
            }
        }
        Geometry::MultiPolygon(m) => {
            // Within the window (nearly every polygon of a tile): as it is; wholly outside:
            // nothing; else cut to it (#594).
            let m = match m.bounding_rect() {
                Some(b) if clip && !meets(&b, &window) => return None,
                Some(b) if clip && !within(&b, &window) => crate::overlay::overlay(
                    crate::overlay::Overlay::Intersection,
                    &m,
                    &MultiPolygon(vec![window.to_polygon()]),
                ),
                _ => m,
            };
            let mut polys = snap_polygons(&m.0);
            let multi = MultiPolygon(polys.clone());
            let multi = Geometry::MultiPolygon(multi);
            if !crate::ticking::is_valid(&multi) {
                polys = snap_polygons(&crate::postgis_processing::polygons_of(&make_valid(
                    &multi,
                )?));
            }
            if polys.is_empty() {
                return None;
            }
            // Positive area for exterior rings, negative for holes.
            let polys: Vec<Polygon<f64>> = polys
                .into_iter()
                .map(|p| p.orient(Direction::Default))
                .collect();
            Some(polygons(polys))
        }
        _ => None,
    }
}

/// [`tile_geometry`] for the tile whose bounds are the box of `bounds`; `g` is transformed to
/// the CRS of `bounds` first if they differ.
pub fn as_mvt_geom(
    g: &Geom,
    bounds: &Geom,
    extent: f64,
    buffer: f64,
    clip: bool,
) -> Option<Geometry<f64>> {
    as_mvt_geom_simplified(g, bounds, extent, buffer, clip, 0.0)
}

/// [`as_mvt_geom`] with [`tile_geometry_simplified`]'s `tolerance`, in tile units.
///
/// A geometry in another CRS than the tile's is moved to it coordinate by coordinate while it
/// is mapped to tile units, without a moved copy (#871); a geometry collection or a surface is
/// still copied into the tile's CRS first.
pub fn as_mvt_geom_simplified(
    g: &Geom,
    bounds: &Geom,
    extent: f64,
    buffer: f64,
    clip: bool,
    tolerance: f64,
) -> Option<Geometry<f64>> {
    if same_space(g, bounds) {
        return tile_geometry_simplified(
            &g.geometry,
            bounds.geometry.bounding_rect()?,
            extent,
            buffer,
            clip,
            tolerance,
        );
    }
    // Moved to the tile's CRS as it is mapped to tile units, unless a part that `basic` drops
    // could make the move fail, or the geometry is a surface (#871).
    if g.surface.is_none() && !matches!(g.geometry, Geometry::GeometryCollection(_)) {
        let (moved, finite) = crate::crs::coord_transform(&g.crs, &bounds.crs)?;
        return tile_geometry_moved(
            &g.geometry,
            moved,
            finite,
            bounds.geometry.bounding_rect()?,
            extent,
            buffer,
            clip,
            tolerance,
        );
    }
    let g = &crate::crs::transform_geom(g, &bounds.crs)?;
    tile_geometry_simplified(
        &g.geometry,
        bounds.geometry.bounding_rect()?,
        extent,
        buffer,
        clip,
        tolerance,
    )
}

fn boolean_arg(t: &Term) -> Option<bool> {
    let Term::Literal(l) = t else { return None };
    match l.value() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

pub(crate) fn add_functions(add: &mut dyn FnMut(&str, &str, Func)) {
    add(
        ST,
        "ST_AsMVTGeom",
        func(|args| {
            let (g, b, rest) = match args {
                [g, b, rest @ ..] if rest.len() <= 3 => (g, b, rest),
                _ => return None,
            };
            let extent = rest.first().map(num).unwrap_or(Some(4096.0))?;
            let buffer = rest.get(1).map(num).unwrap_or(Some(256.0))?;
            let clip = rest.get(2).map(boolean_arg).unwrap_or(Some(true))?;
            let t = as_mvt_geom(&*geom(g)?, &*geom(b)?, extent, buffer, clip)?;
            // Tile coordinates have no CRS; the literal is written without one.
            Some(geom_literal(&Geom::new(t, Crs::Crs84)))
        }),
    );
}

// --- Protobuf encoding ---------------------------------------------------------------------

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn key(out: &mut Vec<u8>, field: u32, wire: u8) {
    varint(out, (u64::from(field) << 3) | u64::from(wire));
}

fn bytes_field(out: &mut Vec<u8>, field: u32, data: &[u8]) {
    key(out, field, 2);
    varint(out, data.len() as u64);
    out.extend_from_slice(data);
}

fn varint_field(out: &mut Vec<u8>, field: u32, v: u64) {
    key(out, field, 0);
    varint(out, v);
}

fn packed(out: &mut Vec<u8>, field: u32, values: &[u32]) {
    let mut data = Vec::with_capacity(values.len() * 2);
    for &v in values {
        varint(&mut data, u64::from(v));
    }
    bytes_field(out, field, &data);
}

fn zigzag(n: i64) -> u32 {
    let n = n.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    ((n << 1) ^ (n >> 31)) as u32
}

fn command(id: u32, count: usize) -> u32 {
    (id & 0x7) | ((count as u32) << 3)
}

const MOVE_TO: u32 = 1;
const LINE_TO: u32 = 2;
const CLOSE_PATH: u32 = 7;

/// The MVT geometry type and command stream of a geometry in tile coordinates.
fn encode_geometry(g: &Geometry<f64>) -> Option<(u64, Vec<u32>)> {
    let g = basic(g)?;
    let mut cmds = Vec::new();
    let mut cursor = (0i64, 0i64);
    let mut step = |cmds: &mut Vec<u32>, c: (i64, i64)| {
        cmds.push(zigzag(c.0 - cursor.0));
        cmds.push(zigzag(c.1 - cursor.1));
        cursor = c;
    };
    let ints = |cs: &[Coord<f64>]| -> Vec<(i64, i64)> {
        let mut out: Vec<(i64, i64)> = Vec::with_capacity(cs.len());
        for c in cs {
            let p = (c.x.round() as i64, c.y.round() as i64);
            if out.last() != Some(&p) {
                out.push(p);
            }
        }
        out
    };
    let kind = match &g {
        Geometry::MultiPoint(m) => {
            cmds.push(command(MOVE_TO, m.0.len()));
            for p in &m.0 {
                step(&mut cmds, (p.x().round() as i64, p.y().round() as i64));
            }
            1
        }
        Geometry::MultiLineString(m) => {
            for l in &m.0 {
                let pts = ints(&l.0);
                if pts.len() < 2 {
                    continue;
                }
                cmds.push(command(MOVE_TO, 1));
                step(&mut cmds, pts[0]);
                cmds.push(command(LINE_TO, pts.len() - 1));
                for &p in &pts[1..] {
                    step(&mut cmds, p);
                }
            }
            2
        }
        Geometry::MultiPolygon(m) => {
            for p in &m.0 {
                // Exterior with positive area in tile coordinates, holes negative.
                let p = p.orient(Direction::Default);
                let mut rings = vec![p.exterior()];
                rings.extend(p.interiors());
                for (i, r) in rings.into_iter().enumerate() {
                    let mut pts = ints(&r.0);
                    if pts.len() > 1 && pts.first() == pts.last() {
                        pts.pop();
                    }
                    if pts.len() < 3 {
                        if i == 0 {
                            break;
                        }
                        continue;
                    }
                    cmds.push(command(MOVE_TO, 1));
                    step(&mut cmds, pts[0]);
                    cmds.push(command(LINE_TO, pts.len() - 1));
                    for &q in &pts[1..] {
                        step(&mut cmds, q);
                    }
                    cmds.push(command(CLOSE_PATH, 1));
                }
            }
            3
        }
        _ => return None,
    };
    (!cmds.is_empty()).then_some((kind, cmds))
}

/// The encoded `Value` message for an attribute, or `None` for a term that has none.
fn value_message(t: &Term) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    match t {
        Term::Literal(l) => {
            let dt = l.datatype();
            let integer = [
                xsd::INTEGER,
                xsd::INT,
                xsd::LONG,
                xsd::SHORT,
                xsd::BYTE,
                xsd::NON_NEGATIVE_INTEGER,
                xsd::NON_POSITIVE_INTEGER,
                xsd::POSITIVE_INTEGER,
                xsd::NEGATIVE_INTEGER,
                xsd::UNSIGNED_INT,
                xsd::UNSIGNED_LONG,
                xsd::UNSIGNED_SHORT,
                xsd::UNSIGNED_BYTE,
            ]
            .contains(&dt);
            if dt == xsd::BOOLEAN {
                varint_field(&mut out, 7, u64::from(matches!(l.value(), "true" | "1")));
            } else if integer && let Ok(v) = l.value().parse::<i64>() {
                if v >= 0 {
                    varint_field(&mut out, 5, v as u64);
                } else {
                    varint_field(&mut out, 6, ((v << 1) ^ (v >> 63)) as u64);
                }
            } else if (dt == xsd::DOUBLE || dt == xsd::FLOAT || dt == xsd::DECIMAL)
                && let Ok(v) = l.value().parse::<f64>()
            {
                key(&mut out, 3, 1);
                out.extend_from_slice(&v.to_le_bytes());
            } else {
                bytes_field(&mut out, 1, l.value().as_bytes());
            }
        }
        Term::NamedNode(n) => bytes_field(&mut out, 1, n.as_str().as_bytes()),
        _ => return None,
    }
    Some(out)
}

/// One feature of a layer: a geometry in tile coordinates, an optional id and attributes.
pub struct Feature {
    pub geometry: Geometry<f64>,
    pub id: Option<u64>,
    pub properties: Vec<(String, Term)>,
}

/// A tile holding one layer with the given features. Features whose geometry is empty are
/// left out; a layer with no feature gives an empty tile, as in PostGIS.
pub fn encode_tile(name: &str, extent: u32, features: &[Feature]) -> Vec<u8> {
    let mut keys: Vec<String> = Vec::new();
    let mut values: Vec<Vec<u8>> = Vec::new();
    let mut key_index = std::collections::HashMap::<String, u32>::new();
    let mut value_index = std::collections::HashMap::<Vec<u8>, u32>::new();
    let mut encoded = Vec::new();
    for f in features {
        if crate::cancel::stopped_after(geo::CoordsIter::coords_count(&f.geometry)) {
            break;
        }
        let Some((kind, geometry)) = encode_geometry(&f.geometry) else {
            continue;
        };
        let mut tags = Vec::new();
        for (k, v) in &f.properties {
            let Some(v) = value_message(v) else { continue };
            let ki = *key_index.entry(k.clone()).or_insert_with(|| {
                keys.push(k.clone());
                (keys.len() - 1) as u32
            });
            let vi = *value_index.entry(v.clone()).or_insert_with(|| {
                values.push(v);
                (values.len() - 1) as u32
            });
            tags.push(ki);
            tags.push(vi);
        }
        let mut feature = Vec::new();
        if let Some(id) = f.id {
            varint_field(&mut feature, 1, id);
        }
        if !tags.is_empty() {
            packed(&mut feature, 2, &tags);
        }
        varint_field(&mut feature, 3, kind);
        packed(&mut feature, 4, &geometry);
        encoded.push(feature);
    }
    if encoded.is_empty() {
        return Vec::new();
    }
    let mut layer = Vec::new();
    varint_field(&mut layer, 15, 2);
    bytes_field(&mut layer, 1, name.as_bytes());
    for f in &encoded {
        bytes_field(&mut layer, 2, f);
    }
    for k in &keys {
        bytes_field(&mut layer, 3, k.as_bytes());
    }
    for v in &values {
        bytes_field(&mut layer, 4, v);
    }
    varint_field(&mut layer, 5, u64::from(extent));
    let mut tile = Vec::new();
    bytes_field(&mut tile, 3, &layer);
    tile
}

/// A tile as an `xsd:hexBinary` literal.
pub fn tile_literal(bytes: &[u8]) -> Term {
    Literal::new_typed_literal(
        to_hex(bytes),
        oxigraph::model::NamedNodeRef::new_unchecked(HEX_BINARY),
    )
    .into()
}

/// `st:ST_AsMVT(?geom)`: the geometries of a group (from `ST_AsMVTGeom`) as a one-layer tile
/// named `default`, extent 4096, without attributes.
pub(crate) struct MvtAccumulator {
    features: Vec<Feature>,
    /// About the bytes of the features besides their list.
    bytes: usize,
    failed: bool,
}

impl MvtAccumulator {
    pub(crate) fn boxed() -> Box<dyn AggregateFunctionAccumulator + Send + Sync> {
        Box::new(Self {
            features: Vec::new(),
            bytes: 0,
            failed: false,
        })
    }
}

impl AggregateFunctionAccumulator for MvtAccumulator {
    fn accumulate(&mut self, element: Term) {
        match geom(&element) {
            Some(g) => {
                self.bytes += size_of::<Geom>() + g.heap_size();
                self.features.push(Feature {
                    geometry: g.geometry.clone(),
                    id: None,
                    properties: Vec::new(),
                });
            }
            None => self.failed = true,
        }
    }

    fn held_bytes(&self) -> usize {
        self.features.capacity() * size_of::<Feature>() + self.bytes
    }

    fn finish(&mut self) -> Option<Term> {
        if self.failed {
            return None;
        }
        Some(tile_literal(&encode_tile("default", 4096, &self.features)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_and_zigzag() {
        let mut v = Vec::new();
        varint(&mut v, 300);
        assert_eq!(v, [0xAC, 0x02]);
        assert_eq!(zigzag(0), 0);
        assert_eq!(zigzag(-1), 1);
        assert_eq!(zigzag(1), 2);
        assert_eq!(zigzag(-2), 3);
    }

    #[test]
    fn spec_examples() {
        // MVT 2.1 spec, 4.3.5.1 point and 4.3.5.3 line.
        let p = Geometry::Point(Point::new(25.0, 17.0));
        assert_eq!(encode_geometry(&p).unwrap(), (1, vec![9, 50, 34]));
        let l = Geometry::LineString(LineString::from(vec![
            (2.0, 2.0),
            (2.0, 10.0),
            (10.0, 10.0),
        ]));
        assert_eq!(
            encode_geometry(&l).unwrap(),
            (2, vec![9, 4, 4, 18, 0, 16, 16, 0])
        );
        // 4.3.5.5: polygon, exterior with positive area in tile coordinates.
        let poly = Geometry::Polygon(Polygon::new(
            LineString::from(vec![(3.0, 6.0), (8.0, 12.0), (20.0, 34.0), (3.0, 6.0)]),
            vec![],
        ));
        assert_eq!(
            encode_geometry(&poly).unwrap(),
            (3, vec![9, 6, 12, 18, 10, 12, 24, 44, 15])
        );
    }

    #[test]
    fn tile_space() {
        let b = Rect::new(
            Coord { x: 0.0, y: 0.0 },
            Coord {
                x: 4096.0,
                y: 4096.0,
            },
        );
        let g = Geometry::Point(Point::new(10.2, 4000.0));
        assert_eq!(
            tile_geometry(&g, b, 4096.0, 0.0, true),
            Some(Geometry::Point(Point::new(10.0, 96.0)))
        );
        let far = Geometry::Point(Point::new(-10.0, 10.0));
        assert_eq!(tile_geometry(&far, b, 4096.0, 0.0, true), None);
        assert!(tile_geometry(&far, b, 4096.0, 0.0, false).is_some());
    }

    #[test]
    fn a_line_within_the_tile_is_kept_whole_and_one_that_crosses_is_cut_in_order() {
        // A tile whose world coordinates are its own, but with y up.
        let b = Rect::new(
            Coord { x: 0.0, y: 0.0 },
            Coord {
                x: 4096.0,
                y: 4096.0,
            },
        );
        // Points given in tile coordinates (y down); `line` makes the world line of them.
        let tile = |pts: &[(f64, f64)]| -> Vec<(f64, f64)> { pts.to_vec() };
        let line = |pts: &[(f64, f64)]| {
            Geometry::LineString(LineString::from(
                pts.iter()
                    .map(|&(x, y)| (x, 4096.0 - y))
                    .collect::<Vec<_>>(),
            ))
        };
        // A line of 12 points that turns back near its start, as RINF's
        // sectionOfLine/aaaf2faf8b in z9 268/179: a general polygon clip cut it in two at
        // (18, 2148) and gave the parts in the other order (#594).
        let pts = [
            (53.0, 2075.0),
            (40.0, 2090.0),
            (25.0, 2110.0),
            (18.0, 2148.0),
            (20.0, 2190.0),
            (30.0, 2230.0),
            (45.0, 2260.0),
            (60.0, 2290.0),
            (75.0, 2310.0),
            (90.0, 2330.0),
            (100.0, 2342.0),
            (115.0, 2350.0),
        ];
        assert_eq!(
            tile_geometry(&line(&pts), b, 4096.0, 64.0, true),
            Some(Geometry::LineString(LineString::from(tile(&pts))))
        );
        // A line that leaves the window (with its buffer of 64) and comes back: two parts, each
        // in the line's direction, cut at the window's edge.
        let out_and_back = [
            (100.0, 100.0),
            (100.0, -200.0),
            (300.0, -200.0),
            (300.0, 100.0),
        ];
        assert_eq!(
            tile_geometry(&line(&out_and_back), b, 4096.0, 64.0, true),
            Some(Geometry::MultiLineString(MultiLineString(vec![
                LineString::from(tile(&[(100.0, 100.0), (100.0, -64.0)])),
                LineString::from(tile(&[(300.0, -64.0), (300.0, 100.0)])),
            ])))
        );
        // Wholly outside: nothing; not clipped: as it is.
        let outside = [(-500.0, -500.0), (-300.0, -300.0)];
        assert_eq!(tile_geometry(&line(&outside), b, 4096.0, 64.0, true), None);
        assert!(tile_geometry(&line(&outside), b, 4096.0, 64.0, false).is_some());
        // A polygon within the tile is kept as it is; one over its edge is cut.
        let square = |x0: f64, y0: f64, s: f64| {
            Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    (x0, y0),
                    (x0 + s, y0),
                    (x0 + s, y0 + s),
                    (x0, y0 + s),
                    (x0, y0),
                ]),
                vec![],
            ))
        };
        let inside = tile_geometry(&square(100.0, 100.0, 50.0), b, 4096.0, 0.0, true).unwrap();
        assert_eq!(inside.bounding_rect().unwrap().width(), 50.0);
        let cut = tile_geometry(&square(-50.0, 100.0, 100.0), b, 4096.0, 0.0, true).unwrap();
        assert_eq!(cut.bounding_rect().unwrap().width(), 50.0);
        assert_eq!(
            tile_geometry(&square(-500.0, 100.0, 100.0), b, 4096.0, 0.0, true),
            None
        );
    }

    #[test]
    fn simplified_to_a_tolerance() {
        let b = Rect::new(
            Coord { x: 0.0, y: 0.0 },
            Coord {
                x: 4096.0,
                y: 4096.0,
            },
        );
        // A line with a wiggle of a third of a unit every 10 units.
        let wiggly: Vec<Coord<f64>> = (0..=100)
            .map(|i| Coord {
                x: f64::from(i) * 10.0,
                y: 2000.0 + if i % 2 == 0 { 0.0 } else { 0.3 },
            })
            .collect();
        let g = Geometry::LineString(LineString::new(wiggly));
        let points = |g: Option<Geometry<f64>>| match g {
            Some(Geometry::LineString(l)) => l.0.len(),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            points(tile_geometry_simplified(&g, b, 4096.0, 0.0, true, 1.0)),
            2
        );
        // Without a tolerance only snapping applies: the wiggle rounds away, the points stay.
        assert_eq!(points(tile_geometry(&g, b, 4096.0, 0.0, true)), 101);
    }

    #[test]
    fn a_polygon_made_valid_is_drawn_the_same_each_time() {
        // A level crossing near Vienna in tile 10/558/355 (#911): snapped to the grid it is
        // not valid, and made valid it started at another vertex from one call to the next.
        let mercator = Crs::Other("http://www.opengis.net/def/crs/EPSG/0/3857".to_owned());
        let half = 20_037_508.342_789_244;
        let size = 2.0 * half / 1024.0;
        let (x1, y2) = (-half + 558.0 * size, half - 355.0 * size);
        let tile = Geom::new(
            Geometry::Rect(Rect::new(
                Coord {
                    x: x1,
                    y: y2 - size,
                },
                Coord {
                    x: x1 + size,
                    y: y2,
                },
            )),
            mercator,
        );
        let ring: LineString<f64> = [
            (16.5021244851783, 48.1599468491987),
            (16.5021706231555, 48.1600699986753),
            (16.5021712916219, 48.1600761989917),
            (16.5021630760081, 48.1601301031876),
            (16.5021603476159, 48.160148002251),
            (16.5021068431492, 48.1601443513328),
            (16.5021095716145, 48.1601264531696),
            (16.5021173083465, 48.1600756870703),
            (16.502072316429, 48.159955598036),
            (16.5020657788938, 48.1599381461678),
            (16.5021179462833, 48.15992939737),
            (16.5021244851783, 48.1599468491987),
        ]
        .into_iter()
        .collect();
        let g = Geom::new(Geometry::Polygon(Polygon::new(ring, vec![])), Crs::Crs84);
        let drawn: std::collections::BTreeSet<String> = (0..50)
            .map(|_| {
                let d = as_mvt_geom_simplified(&g, &tile, 4096.0, 64.0, true, 1.0);
                format!("{:?}", d.expect("drawn"))
            })
            .collect();
        assert_eq!(drawn.len(), 1, "{drawn:?}");
    }

    #[test]
    fn moved_while_mapped_as_when_moved_first() {
        // A z10 tile near Vienna, in Web Mercator; geometries in CRS84 (#871).
        let mercator = Crs::Other("http://www.opengis.net/def/crs/EPSG/0/3857".to_owned());
        let (x1, y1, x2, y2) = (1_800_000.0, 6_124_000.0, 1_839_135.0, 6_163_135.0);
        let tile = Geom::new(
            Geometry::Rect(Rect::new(Coord { x: x1, y: y1 }, Coord { x: x2, y: y2 })),
            mercator.clone(),
        );
        let wiggly = |x0: f64, y0: f64, n: u32| -> LineString<f64> {
            (0..=n)
                .map(|i| Coord {
                    x: x0 + f64::from(i) * 0.0013,
                    y: y0 + if i % 2 == 0 { 0.0 } else { 0.00017 } + f64::from(i) * 0.0002,
                })
                .collect()
        };
        let ring = |x0: f64, y0: f64| {
            let mut r = wiggly(x0, y0, 40);
            r.0.push(Coord {
                x: x0,
                y: y0 + 0.03,
            });
            r.close();
            r
        };
        let shapes = [
            Geometry::Point(Point::new(16.3, 48.2)),
            Geometry::LineString(wiggly(16.2, 48.15, 300)),
            Geometry::Polygon(Polygon::new(ring(16.25, 48.1), vec![])),
            // Crosses the tile's edge, so it is cut.
            Geometry::Polygon(Polygon::new(ring(16.5, 48.25), vec![])),
            Geometry::MultiPoint(MultiPoint(vec![
                Point::new(16.21, 48.21),
                Point::new(10.0, 40.0),
            ])),
            // Not finite in Web Mercator.
            Geometry::Point(Point::new(16.3, 90.0)),
        ];
        let mut drawn = 0;
        for g in shapes {
            let g = Geom::new(g, Crs::Crs84);
            for tolerance in [0.0, 1.0] {
                let first = crate::crs::transform_geom(&g, &mercator).and_then(|m| {
                    tile_geometry_simplified(
                        &m.geometry,
                        tile.geometry.bounding_rect().unwrap(),
                        4096.0,
                        256.0,
                        true,
                        tolerance,
                    )
                });
                let fused = as_mvt_geom_simplified(&g, &tile, 4096.0, 256.0, true, tolerance);
                assert_eq!(fused, first, "{:?}", g.geometry);
                drawn += usize::from(fused.is_some());
            }
        }
        // All but the point at the pole, at both tolerances.
        assert_eq!(drawn, 10);
    }
}
