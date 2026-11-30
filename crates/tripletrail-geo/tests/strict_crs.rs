//! `set_strict_crs` (#525): GeoSPARQL functions of two geometries in different CRSs are an
//! error again, as before they computed in the first one's CRS. A process-wide setting, so
//! tested in a process of its own.

use oxigraph::model::{Literal, NamedNode, Term};

fn wkt(s: &str) -> Term {
    Literal::new_typed_literal(
        s,
        NamedNode::new_unchecked("http://www.opengis.net/ont/geosparql#wktLiteral"),
    )
    .into()
}

#[test]
fn strict_crs_makes_two_crss_an_error_again() {
    let point = wkt("<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)");
    let area = wkt("POLYGON((4.30 50.80, 4.40 50.80, 4.40 50.90, 4.30 50.90, 4.30 50.80))");
    let within = tripletrail_geo::function(&format!("{}sfWithin", tripletrail_geo::GEOF)).unwrap();
    let distance =
        tripletrail_geo::function(&format!("{}distance", tripletrail_geo::GEOF)).unwrap();
    let predicate =
        tripletrail_geo::geom_predicate(&format!("{}sfWithin", tripletrail_geo::GEOF)).unwrap();
    let parsed = |t: &Term| tripletrail_geo::parse_wkt_literal(t).unwrap();
    assert!(!tripletrail_geo::strict_crs());
    assert_eq!(
        within(&[point.clone(), area.clone()]),
        Some(Literal::from(true).into())
    );
    assert!(distance(&[point.clone(), area.clone()]).is_some());
    assert_eq!(predicate(&parsed(&point), &parsed(&area), &[]), Some(1.0));
    tripletrail_geo::set_strict_crs(true);
    assert!(within(&[point.clone(), area.clone()]).is_none());
    assert!(distance(&[point.clone(), area.clone()]).is_none());
    assert_eq!(predicate(&parsed(&point), &parsed(&area), &[]), None);
    tripletrail_geo::set_strict_crs(false);
    assert!(within(&[point, area]).is_some());
}
