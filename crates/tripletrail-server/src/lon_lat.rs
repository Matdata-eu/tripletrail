//! Geometries and their boxes in longitude/latitude (CRS84), for the map, the tiles, the OGC
//! extents and the search results (#670, decision record 0011 decision 9).
//!
//! A box is read from the store when the literal is in it: a geographic geometry's own box,
//! and a projected one's frame box (#522), the box of its edges in the lon/lat frame, saved
//! with the checkpoint, so that neither is parsed nor transformed. The frame box follows the
//! edges between the vertices (a straight edge in Lambert 72 is an arc in longitude and
//! latitude), and is padded by at least 1e-6 degrees (about 10 cm): it holds the geometry, a
//! little wider, never narrower, so a box transformed back into the geometry's CRS still
//! holds it whatever the round trip rounds (#521).

use geo::BoundingRect;
use tripletrail::Engine;
use tripletrail::geo::{Crs, Geom, frame_box, parse_wkt_literal_uncached, transform};
use tripletrail::oxigraph::model::Term;
use tripletrail::store::Dataset;

/// `[min lon, min lat, max lon, max lat]` of a geometry literal, None for one that is not a
/// geometry, is empty, or has no way to longitude/latitude here. A geographic geometry's box
/// is its own; a projected one's holds its edges in longitude/latitude, a little wider.
pub(crate) fn lon_lat_box(engine: &Engine, term: &Term) -> Option<[f64; 4]> {
    if let Dataset::TripleTrail(store) = engine.store()
        && let Some(id) = store.term_id(term.as_ref())
        && let Some((crs, b)) = store.geometry_bbox(id)
    {
        let b = if crs.is_geographic() {
            b
        } else {
            store
                .geometry_frame_box(id)
                .map(|b| b.map(f64::from))
                .or_else(|| parsed_box(term))
        };
        return b.filter(|b| b.iter().all(|v| v.is_finite()));
    }
    parsed_box(term)
}

/// [`lon_lat_box`] of a literal parsed here: one not in the store (another store, a literal
/// of a query), or whose frame box is not known (one that spans more than 180 degrees).
fn parsed_box(term: &Term) -> Option<[f64; 4]> {
    let g = parse_wkt_literal_uncached(term)?;
    let b = if g.crs.is_geographic() {
        g.geometry.bounding_rect().map(corners)
    } else {
        frame_box(&g.geometry, &g.crs).or_else(|| {
            let [x1, y1, x2, y2] = corners(lon_lat(&g)?.bounding_rect()?);
            Some([x1 - PAD, y1 - PAD, x2 + PAD, y2 + PAD])
        })
    };
    b.filter(|b| b.iter().all(|v| v.is_finite()))
}

/// A parsed geometry in longitude/latitude, for drawing it: None when its CRS has no
/// transform here, or a point leaves the globe.
pub(crate) fn lon_lat(g: &Geom) -> Option<geo::Geometry<f64>> {
    transform(&g.geometry, &g.crs, &Crs::Crs84)
}

/// A WKT literal's geometry in longitude/latitude: see [`lon_lat`].
pub(crate) fn lon_lat_of(term: &Term) -> Option<geo::Geometry<f64>> {
    lon_lat(&*parse_wkt_literal_uncached(term)?)
}

/// Degrees a projected box whose frame box is not known is widened by, as a frame box is.
const PAD: f64 = 1e-6;

fn corners(r: geo::Rect<f64>) -> [f64; 4] {
    [r.min().x, r.min().y, r.max().x, r.max().y]
}

#[cfg(test)]
mod tests {
    use super::*;
    use tripletrail::oxigraph::model::{Literal, NamedNode};

    const WKT: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";
    const LAMBERT: &str = "http://www.opengis.net/def/crs/EPSG/0/31370";

    fn wkt(s: &str) -> Term {
        Literal::new_typed_literal(s, NamedNode::new_unchecked(WKT)).into()
    }

    /// A long Lambert 72 edge is an arc in longitude/latitude: its box holds the arc, which
    /// the box of its transformed corners leaves out (#521).
    #[test]
    fn a_projected_box_holds_the_arc_of_its_edges() {
        let line = wkt(&format!(
            "<{LAMBERT}> LINESTRING(20000 160000, 280000 160000)"
        ));
        let corners = lon_lat_of(&line)
            .and_then(|g| g.bounding_rect())
            .map(corners)
            .unwrap();
        // The edge's middle, transformed: north of both ends.
        let middle = lon_lat_of(&wkt(&format!("<{LAMBERT}> POINT(150000 160000)")))
            .and_then(|g| g.bounding_rect())
            .unwrap();
        assert!(middle.max().y > corners[3] + 1e-4, "{middle:?} {corners:?}");
        let engines = [Engine::new_oxigraph().unwrap(), Engine::new_tripletrail()];
        let ttl =
            format!("<http://example.com/l> <http://www.opengis.net/ont/geosparql#asWKT> {line} .");
        for engine in &engines {
            engine
                .load(tripletrail::oxigraph::io::RdfFormat::Turtle, ttl.as_bytes())
                .unwrap();
            let b = lon_lat_box(engine, &line).unwrap();
            assert!(b[3] >= middle.max().y, "{b:?} {middle:?}");
            // A little wider than the corners, not much.
            assert!(b[0] <= corners[0] && b[2] >= corners[2] && b[1] <= corners[1]);
            assert!(b[0] > corners[0] - 1e-4 && b[2] < corners[2] + 1e-4);
        }
    }

    #[test]
    fn a_geographic_box_is_its_own() {
        let line = wkt("LINESTRING(4.3 50.8, 4.4 50.9)");
        let engine = Engine::new_tripletrail();
        engine
            .load(
                tripletrail::oxigraph::io::RdfFormat::NTriples,
                format!("<http://example.com/l> <http://example.com/p> {line} .\n").as_bytes(),
            )
            .unwrap();
        assert_eq!(lon_lat_box(&engine, &line), Some([4.3, 50.8, 4.4, 50.9]));
        assert_eq!(parsed_box(&line), Some([4.3, 50.8, 4.4, 50.9]));
        // EPSG:4326 is written latitude first: its box is still longitude first.
        let swapped =
            wkt("<http://www.opengis.net/def/crs/EPSG/0/4326> LINESTRING(50.8 4.3, 50.9 4.4)");
        engine
            .load(
                tripletrail::oxigraph::io::RdfFormat::NTriples,
                format!("<http://example.com/m> <http://example.com/p> {swapped} .\n").as_bytes(),
            )
            .unwrap();
        assert_eq!(lon_lat_box(&engine, &swapped), Some([4.3, 50.8, 4.4, 50.9]));
        // Not a geometry; one with no transform.
        assert_eq!(lon_lat_box(&engine, &wkt("not wkt")), None);
        assert_eq!(
            lon_lat_box(&engine, &wkt("<http://example.com/crs/x> POINT(1 2)")),
            None
        );
    }
}
