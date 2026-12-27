//! Measures across, and on both sides of, the 180 degree meridian (#2348).

use tripletrail::Engine;
use tripletrail::oxigraph::model::Term;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = "PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
    PREFIX geo: <http://www.opengis.net/ont/geosparql#>
    PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
    PREFIX st: <http://w3id.org/tripletrail/st#>";

fn number(e: &Engine, expression: &str) -> f64 {
    let query = format!("{PREFIXES} SELECT ({expression} AS ?v) {{}}");
    let QueryResults::Solutions(mut rows) = e.query(&query).unwrap() else {
        panic!()
    };
    match rows.next().unwrap().unwrap().get("v") {
        Some(Term::Literal(l)) => l.value().parse().unwrap(),
        _ => panic!("{expression}: no value"),
    }
}

fn wkt(g: &str) -> String {
    format!("\"{g}\"^^geo:wktLiteral")
}

fn assert_close(got: f64, expected: f64, within: f64, what: &str) {
    assert!(
        (got - expected).abs() <= expected.abs() * within + 1e-3,
        "{what}: {got}, not {expected}"
    );
}

/// A kind of geometry with its vertices as (longitude from the meridian, latitude), one list
/// for each line or ring.
type Shape = (&'static str, &'static [&'static [(f64, f64)]]);

/// The WKT of a shape with its longitudes counted from `meridian`, between -180 and 180.
fn at((kind, rings): Shape, meridian: f64) -> String {
    let ring = |r: &&[(f64, f64)]| {
        let points: Vec<String> = r
            .iter()
            .map(|(x, y)| {
                let x = x + meridian;
                format!("{} {y}", if x > 180.0 { x - 360.0 } else { x })
            })
            .collect();
        format!("({})", points.join(","))
    };
    let body: Vec<String> = rings.iter().map(ring).collect();
    match kind {
        "POINT" | "LINESTRING" => format!("{kind}{}", body[0]),
        "MULTIPOLYGON" => format!("{kind}(({}))", body.join("),(")),
        _ => format!("{kind}({})", body.join(",")),
    }
}

const AREAS: [Shape; 3] = [
    // Across the meridian, with a hole on one side of it; and one part on each side.
    (
        "POLYGON",
        &[
            &[
                (-2.0, 10.0),
                (1.0, 10.0),
                (1.0, 12.0),
                (-2.0, 12.0),
                (-2.0, 10.0),
            ],
            &[(0.2, 11.0), (0.8, 11.0), (0.8, 11.5), (0.2, 11.0)],
        ],
    ),
    (
        "POLYGON",
        &[&[
            (-0.1, 10.0),
            (0.1, 10.0),
            (0.1, 11.0),
            (-0.1, 11.0),
            (-0.1, 10.0),
        ]],
    ),
    (
        "MULTIPOLYGON",
        &[
            &[(-1.0, 13.0), (-0.1, 13.0), (-0.1, 14.0), (-1.0, 13.0)],
            &[(0.1, 13.0), (0.9, 13.0), (0.1, 14.0), (0.1, 13.0)],
        ],
    ),
];

/// The ellipsoid is round: what holds at Greenwich holds at 180 degrees.
#[test]
fn measures_are_the_same_at_every_meridian() {
    let e = Engine::new().unwrap();
    for shape in AREAS {
        let [here, there] =
            [0.0, 180.0].map(|m| number(&e, &format!("geof:metricArea({})", wkt(&at(shape, m)))));
        assert_close(there, here, 1e-9, &at(shape, 180.0));
    }
    let others: [Shape; 7] = [
        ("POINT", &[&[(-0.1, 10.0)]]),
        ("POINT", &[&[(0.5, 11.1)]]),
        ("POINT", &[&[(3.0, 9.0)]]),
        ("LINESTRING", &[&[(-3.0, 8.0), (-0.1, 9.0)]]),
        ("LINESTRING", &[&[(-0.5, 9.0), (0.5, 9.5)]]),
        (
            "POLYGON",
            &[&[(0.1, 9.0), (1.0, 9.0), (1.0, 9.9), (0.1, 9.0)]],
        ),
        (
            "POLYGON",
            &[&[(-1.0, 9.0), (-0.1, 9.0), (-0.1, 9.9), (-1.0, 9.0)]],
        ),
    ];
    let all: Vec<Shape> = AREAS.into_iter().chain(others).collect();
    for a in &all {
        for b in &all {
            let [here, there] = [0.0, 180.0].map(|m| {
                let (a, b) = (wkt(&at(*a, m)), wkt(&at(*b, m)));
                number(&e, &format!("geof:distance({a}, {b}, uom:metre)"))
            });
            let what = format!("{} and {}", at(*a, 180.0), at(*b, 180.0));
            assert_close(there, here, 1e-6, &what);
        }
    }
}

#[test]
fn answers_of_postgis() {
    let e = Engine::new().unwrap();
    for ring in [
        "179.9 10,-179.9 10,-179.9 11,179.9 11,179.9 10",
        "179.9 10,179.9 11,-179.9 11,-179.9 10,179.9 10",
    ] {
        let area = format!("geof:metricArea({})", wkt(&format!("POLYGON(({ring}))")));
        assert_close(number(&e, &area), 2.42e9, 2e-3, ring);
    }
    let point = wkt("POINT(179.9 10)");
    let polygon = wkt("POLYGON((-179.9 9,-179 9,-179 11,-179.9 11,-179.9 9))");
    for (a, b) in [(&point, &polygon), (&polygon, &point)] {
        let distance = number(&e, &format!("geof:distance({a}, {b}, uom:metre)"));
        assert_close(distance, 21_928.0, 1e-3, "point and polygon");
    }
}

/// A ring around a pole encloses the pole, and a box around the world is not a line.
#[test]
fn poles_and_the_world() {
    let e = Engine::new().unwrap();
    let area = |g: &str| number(&e, &format!("geof:metricArea({})", wkt(g)));
    let ring: Vec<String> = (0..=36)
        .map(|i| format!("{} 80", if i > 18 { i * 10 - 360 } else { i * 10 }))
        .collect();
    let quarter = |x: i32| {
        let edge: Vec<String> = (0..=9).map(|i| format!("{} 80", x + i * 10)).collect();
        area(&format!("POLYGON(({},{x} 90,{x} 80))", edge.join(",")))
    };
    assert_close(
        area(&format!("POLYGON(({}))", ring.join(","))),
        4.0 * quarter(0),
        1e-6,
        "around the pole",
    );
    // An edge of 360 degrees is not a short one: this box holds every point.
    let world = wkt("POLYGON((-180 -90,180 -90,180 90,-180 90,-180 -90))");
    let point = wkt("POINT(12 50)");
    let distance = format!("geof:distance({point}, {world}, uom:metre)");
    assert_eq!(number(&e, &distance), 0.0);
}

/// A filter on a distance finds what is on the other side.
#[test]
fn filters_look_over_the_meridian() {
    let e = Engine::new().unwrap();
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{
            <urn:near> geo:asWKT {} . <urn:across> geo:asWKT {} . <urn:far> geo:asWKT {} }}",
        wkt("POINT(179.95 10)"),
        wkt("POLYGON((-179.9 9,-179 9,-179 11,-179.9 11,-179.9 9))"),
        wkt("POINT(-170 10)")
    ))
    .unwrap();
    let found = |query: &str| -> Vec<String> {
        let QueryResults::Solutions(rows) = e.query(&format!("{PREFIXES} {query}")).unwrap() else {
            panic!()
        };
        rows.map(|r| r.unwrap().get("s").unwrap().to_string())
            .collect()
    };
    let point = wkt("POINT(179.9 10)");
    assert_eq!(
        found(&format!(
            "SELECT ?s {{ ?s geo:asWKT ?g
             FILTER(geof:distance(?g, {point}, uom:metre) < 30000) }} ORDER BY ?s"
        )),
        ["<urn:across>", "<urn:near>"]
    );
    // Joined with each other.
    assert_eq!(
        found(
            "SELECT ?s { ?s geo:asWKT ?g . ?t geo:asWKT ?h
             FILTER(?s != ?t && geof:distance(?g, ?h, uom:metre) < 30000) } ORDER BY ?s"
        ),
        ["<urn:across>", "<urn:near>"]
    );
    // The nearest first: 0.07 degrees over the meridian, not 0.08 on this side.
    let point = wkt("POINT(-179.98 10)");
    assert_eq!(
        found(&format!(
            "SELECT ?s {{ ?s geo:asWKT ?g }} ORDER BY geof:distance(?g, {point}, uom:metre) LIMIT 1"
        )),
        ["<urn:near>"]
    );
}

#[test]
fn filters_look_over_the_meridian_in_mercator() {
    let e = Engine::new().unwrap();
    let mercator = |x: f64| {
        let x = x * 20_037_508.342_789_244 / 180.0;
        wkt(&format!(
            "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT({x} 1118889.97)"
        ))
    };
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ <urn:near> geo:asWKT {} . <urn:far> geo:asWKT {} }}",
        mercator(-179.95),
        mercator(-170.0)
    ))
    .unwrap();
    let query = format!(
        "{PREFIXES} SELECT ?s {{ ?s geo:asWKT ?g
            FILTER(geof:distance(?g, {}, uom:metre) < 30000) }}",
        mercator(179.9)
    );
    let QueryResults::Solutions(rows) = e.query(&query).unwrap() else {
        panic!()
    };
    assert_eq!(rows.count(), 1);
}

/// A geometry wider than half the world is a narrow one across the meridian for a distance:
/// the index, whose boxes are as drawn, finds it from both sides.
#[test]
fn wide_boxes_are_found_by_their_short_side() {
    let e = Engine::new().unwrap();
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{
            <urn:strip> geo:asWKT {} . <urn:point> geo:asWKT {} . <urn:far> geo:asWKT {} }}",
        wkt("POLYGON((170 9,-170 9,-170 11,170 11,170 9))"),
        wkt("POINT(175 10)"),
        wkt("POINT(12 10)"),
    ))
    .unwrap();
    let found = |query: &str| -> Vec<String> {
        let QueryResults::Solutions(rows) = e.query(&format!("{PREFIXES} {query}")).unwrap() else {
            panic!()
        };
        rows.map(|r| r.unwrap().get("s").unwrap().to_string())
            .collect()
    };
    let near = |g: &str| {
        found(&format!(
            "SELECT ?s {{ ?s geo:asWKT ?g
             FILTER(geof:distance(?g, {}, uom:metre) < 1000) }} ORDER BY ?s",
            wkt(g)
        ))
    };
    let both = ["<urn:point>", "<urn:strip>"];
    assert_eq!(near("POINT(175 10)"), both);
    assert_eq!(near("POLYGON((170 9,-170 9,-170 11,170 11,170 9))"), both);
    assert_eq!(near("POINT(12 10)"), ["<urn:far>"]);
    assert_eq!(
        found(
            "SELECT ?s { ?s geo:asWKT ?g . ?t geo:asWKT ?h
             FILTER(?s != ?t && geof:distance(?g, ?h, uom:metre) < 1000) } ORDER BY ?s"
        ),
        both
    );
}

/// Relations and planar measures take a box as it is drawn, however wide.
#[test]
fn relations_take_wide_boxes_as_drawn() {
    let e = Engine::new().unwrap();
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{
            <urn:west> geo:asWKT {} . <urn:middle> geo:asWKT {} . <urn:east> geo:asWKT {} }}",
        wkt("POINT(-175 10)"),
        wkt("LINESTRING(4 50,5 51)"),
        wkt("POINT(175 10)"),
    ))
    .unwrap();
    let boxed = |west: i32, east: i32| {
        wkt(&format!(
            "POLYGON(({west} -80,{east} -80,{east} 80,{west} 80,{west} -80))"
        ))
    };
    for (area, expected) in [
        (boxed(-170, 170), vec!["<urn:middle>"]),
        (
            boxed(-180, 180),
            vec!["<urn:east>", "<urn:middle>", "<urn:west>"],
        ),
    ] {
        for test in [
            "geof:sfWithin(?g, AREA)",
            "geof:sfIntersects(?g, AREA)",
            "geof:sfContains(AREA, ?g)",
            "!geof:sfDisjoint(?g, AREA)",
            "st:ST_Within(?g, AREA)",
            "st:ST_Intersects(AREA, ?g)",
        ] {
            let query = format!(
                "{PREFIXES} SELECT ?s {{ ?s geo:asWKT ?g FILTER({}) }} ORDER BY ?s",
                test.replace("AREA", &area)
            );
            let QueryResults::Solutions(rows) = e.query(&query).unwrap() else {
                panic!()
            };
            let found: Vec<String> = rows
                .map(|r| r.unwrap().get("s").unwrap().to_string())
                .collect();
            assert_eq!(found, expected, "{test}");
        }
    }
    let planar = format!("st:ST_Area({})", boxed(-170, 170));
    assert_eq!(number(&e, &planar), 340.0 * 160.0);
}

/// Edges over exactly 180 or 360 degrees follow the map (#2493): the areas of boxes and bands,
/// from the authalic latitudes of the ellipsoid.
#[test]
fn areas_with_edges_over_half_the_earth_or_all_of_it() {
    let engine = Engine::new().unwrap();
    let (e2, half) = (0.006_694_379_990_141_f64, 255_032_810_862_044.2);
    let q = |lat: f64| {
        let (s, e) = (lat.to_radians().sin(), e2.sqrt());
        (1.0 - e2) * (s / (1.0 - e2 * s * s) + (e * s).atanh() / e)
    };
    // The area of a box from one latitude to another, `width` degrees wide.
    let area =
        |south: f64, north: f64, width: f64| half * (q(north) - q(south)) / q(90.0) * width / 360.0;
    let world = "-180 -90,180 -90,180 90,-180 90,-180 -90";
    let band = "-180 10,180 10,180 20,-180 20,-180 10";
    for (rings, expected) in [
        (format!("({world})"), area(-90.0, 90.0, 360.0)),
        (format!("({band})"), area(10.0, 20.0, 360.0)),
        (
            "(-180 20,180 20,180 10,-180 10,-180 20)".into(),
            area(10.0, 20.0, 360.0),
        ),
        (
            "(0 10,360 10,360 20,0 20,0 10)".into(),
            area(10.0, 20.0, 360.0),
        ),
        (
            "(-180 10,0 10,0 20,-180 20,-180 10)".into(),
            area(10.0, 20.0, 180.0),
        ),
        (
            "(-180 10,0 10,180 10,180 20,0 20,-180 20,-180 10)".into(),
            area(10.0, 20.0, 360.0),
        ),
        ("(0 0,180 0,180 50,0 50,0 0)".into(), area(0.0, 50.0, 180.0)),
        (
            "(-180 60,180 60,180 90,-180 90,-180 60)".into(),
            area(60.0, 90.0, 360.0),
        ),
        (
            "(-180 -80,180 -80,180 80,-180 80,-180 -80)".into(),
            area(-80.0, 80.0, 360.0),
        ),
        (
            "(-180 -90,0 -90,0 90,-180 90,-180 -90)".into(),
            area(-90.0, 90.0, 180.0),
        ),
        // A hole of the same kind.
        (
            format!("({world}),({band})"),
            area(-90.0, 90.0, 360.0) - area(10.0, 20.0, 360.0),
        ),
    ] {
        let polygon = wkt(&format!("POLYGON({rings})"));
        for call in [
            format!("geof:metricArea({polygon})"),
            format!("geof:area({polygon}, uom:squareMetre)"),
        ] {
            let got = number(&engine, &call);
            assert!(
                (got / expected - 1.0).abs() < 1e-3,
                "{call}: {got}, not {expected}"
            );
        }
    }
}
