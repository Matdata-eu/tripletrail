//! One spatial index tree in the lon/lat frame for every geometry that transforms to CRS84
//! (#669, decision record 0011): CRS84, Belgian Lambert 72 and UTM 31N geometries over the
//! same area, and some in a CRS with no transform, give the same answers through the index
//! as a full scan, on the id executor and the evaluator, with and without strict CRSs, for
//! `geof:` and `st:` tests, joins and nearest geometries.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = r#"
PREFIX ex: <http://example.com/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX st: <http://w3id.org/tripletrail/st#>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
"#;

const LAMBERT: &str = "http://www.opengis.net/def/crs/EPSG/0/31370";
const UTM: &str = "http://www.opengis.net/def/crs/EPSG/0/32631";
/// ETRS89-LAEA Europe and WGS 84 / North Pole LAEA Europe: equal-area, so their scale along
/// one axis drops far below 1 away from their centres.
const LAEA_EUROPE: &str = "http://www.opengis.net/def/crs/EPSG/0/3035";
const LAEA_NORTH: &str = "http://www.opengis.net/def/crs/EPSG/0/3575";
/// A CRS this build has no definition of: its geometries keep a tree of their own.
const LOCAL: &str = "http://example.com/crs/site-grid";

/// Points and squares around Brussels in CRS84, Lambert 72 and UTM 31N, and a few in a CRS
/// without a transform.
fn data() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..12 {
        for j in 0..12 {
            let (x, y) = (4.30 + i as f64 * 0.0103, 50.80 + j as f64 * 0.0061);
            let (d, e) = (x + 0.006, y + 0.004);
            ttl += &format!(
                "ex:p{i}_{j} a ex:Point84 ; geo:hasGeometry [ geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral ] .\n\
                 ex:s{i}_{j} a ex:Square84 ; geo:hasGeometry [ geo:asWKT \"POLYGON(({x} {y}, {d} {y}, {d} {e}, {x} {e}, {x} {y}))\"^^geo:wktLiteral ] .\n"
            );
            let (x, y) = (145_000 + i * 710, 165_000 + j * 690);
            let (d, e) = (x + 300, y + 250);
            ttl += &format!(
                "ex:q{i}_{j} a ex:PointL ; geo:hasGeometry [ geo:asWKT \"<{LAMBERT}> POINT({x} {y})\"^^geo:wktLiteral ] .\n\
                 ex:t{i}_{j} a ex:SquareL ; geo:hasGeometry [ geo:asWKT \"<{LAMBERT}> POLYGON(({x} {y}, {d} {y}, {d} {e}, {x} {e}, {x} {y}))\"^^geo:wktLiteral ] .\n"
            );
            let (x, y) = (591_000 + i * 730, 5_628_000 + j * 680);
            ttl += &format!(
                "ex:u{i}_{j} a ex:PointU ; geo:hasGeometry [ geo:asWKT \"<{UTM}> POINT({x} {y})\"^^geo:wktLiteral ] .\n"
            );
        }
    }
    // Points along longitude 10 near latitude -20 in two equal-area CRSs, far from where
    // their scale is 1: a distance in their metres is far shorter than on the ground. And
    // CRS84 points beside them.
    for (class, crs) in [("PointA", LAEA_EUROPE), ("PointN", LAEA_NORTH)] {
        for k in 0..200 {
            let lat = -21.0 + f64::from(k) * 0.01;
            let wkt = tripletrail::oxigraph::model::Literal::new_typed_literal(
                format!("POINT(10 {lat})"),
                tripletrail::oxigraph::model::NamedNode::new_unchecked(
                    "http://www.opengis.net/ont/geosparql#wktLiteral",
                ),
            )
            .into();
            let to = tripletrail::geo::Crs::Other(crs.to_owned());
            let g = tripletrail::geo::parse_wkt_literal_uncached(&wkt).unwrap();
            let moved = tripletrail::geo::transform_geom(&g, &to).unwrap();
            let literal = tripletrail::geo::wkt_literal(&moved.geometry, &to);
            ttl += &format!(
                "ex:{class}{k} a ex:{class} ; geo:hasGeometry [ geo:asWKT {literal} ] .\n"
            );
        }
    }
    for k in 0..40 {
        ttl += &format!(
            "ex:south{k} a ex:South ; geo:hasGeometry [ geo:asWKT \"POINT(10.05 {})\"^^geo:wktLiteral ] .\n",
            -20.5 + f64::from(k) * 0.025
        );
    }
    for i in 0..5 {
        ttl += &format!(
            "ex:k{i} a ex:Local ; geo:hasGeometry [ geo:asWKT \"<{LOCAL}> POINT({} 20)\"^^geo:wktLiteral ] .\n",
            i * 10
        );
    }
    ttl
}

fn sorted(e: &Engine, q: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = e.query(&format!("{PREFIXES}{q}")).unwrap() else {
        panic!()
    };
    let mut out: Vec<String> = s
        .map(|r| {
            r.unwrap()
                .iter()
                .map(|(_, t)| t.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    out.sort();
    out
}

/// Pins the evaluator, without the id rewrites.
const EVALUATOR: &str = "#pragma tt.executor spareval\n#pragma tt.id-rewrites off\n";

#[test]
fn the_frame_tree_answers_as_a_full_scan() {
    let lenient = Engine::new().unwrap();
    lenient.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    full_scan(&lenient);
}

#[test]
fn saved_frame_boxes_answer_as_a_full_scan() {
    // Reopened from its checkpoint, the store has the frame boxes saved: the index reads
    // them, and joins on term ids across CRSs sweep them with no transform.
    let dir = tripletrail_testdir::tempdir("frame-tree");
    {
        let engine = Engine::open_tripletrail(&dir).unwrap();
        engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    }
    full_scan(&Engine::open_tripletrail(&dir).unwrap());
}

fn full_scan(lenient: &Engine) {
    let strict = lenient.with_strict_crs(true);
    let box84 = r#""POLYGON((4.33 50.82, 4.39 50.82, 4.39 50.86, 4.33 50.86, 4.33 50.82))"^^geo:wktLiteral"#;
    let box_l = format!(
        r#""<{LAMBERT}> POLYGON((147000 166500, 151000 166500, 151000 170500, 147000 170500, 147000 166500))"^^geo:wktLiteral"#
    );
    let box_u = format!(
        r#""<{UTM}> POLYGON((593000 5630000, 597000 5630000, 597000 5634000, 593000 5634000, 593000 5630000))"^^geo:wktLiteral"#
    );
    let box_local =
        format!(r#""<{LOCAL}> POLYGON((5 0, 25 0, 25 40, 5 40, 5 0))"^^geo:wktLiteral"#);
    let p84 = r#""POINT(4.3517 50.8466)"^^geo:wktLiteral"#;
    let p_l = format!(r#""<{LAMBERT}> POINT(149123 170456)"^^geo:wktLiteral"#);
    let p_u = format!(r#""<{UTM}> POINT(595000 5632000)"^^geo:wktLiteral"#);
    let any = "?f geo:hasGeometry/geo:asWKT ?w";
    let mut queries: Vec<String> = Vec::new();
    for b in [
        box84.to_owned(),
        box_l.clone(),
        box_u.clone(),
        box_local.clone(),
    ] {
        queries.push(format!(
            "SELECT ?f WHERE {{ {any} FILTER(geof:sfIntersects(?w, {b})) }}"
        ));
        queries.push(format!(
            "SELECT ?f WHERE {{ {any} FILTER(st:ST_Intersects(?w, {b})) }}"
        ));
    }
    for p in [p84.to_owned(), p_l.clone(), p_u.clone()] {
        queries.push(format!(
            "SELECT ?f WHERE {{ {any} FILTER(geof:distance({p}, ?w, uom:metre) < 900) }}"
        ));
        queries.push(format!(
            "SELECT ?f WHERE {{ {any} FILTER(geof:distance(?w, {p}, uom:metre) < 900) }}"
        ));
        queries.push(format!(
            "SELECT ?f WHERE {{ {any} }} ORDER BY (geof:distance(?w, {p})) LIMIT 9"
        ));
    }
    // Far from the equal-area CRSs' centres (#669 review): a distance in their metres.
    let south = r#""POINT(10 -20)"^^geo:wktLiteral"#;
    for d in [5000, 8500, 20000] {
        queries.push(format!(
            "SELECT ?f WHERE {{ {any} FILTER(geof:distance(?w, {south}, uom:metre) < {d}) }}"
        ));
        queries.push(format!(
            "SELECT ?f WHERE {{ {any} FILTER(geof:distance({south}, ?w, uom:metre) < {d}) }}"
        ));
    }
    queries.push(format!(
        "SELECT ?f WHERE {{ {any} FILTER(st:ST_DWithin(?w, {p_l}, 900)) }}"
    ));
    queries.push(format!(
        "SELECT ?f WHERE {{ {any} FILTER(st:ST_DWithin(?w, {p84}, 0.01)) }}"
    ));
    for (a, b, test) in [
        ("Square84", "PointL", "geof:sfIntersects(?x, ?y)"),
        ("SquareL", "PointU", "geof:sfIntersects(?x, ?y)"),
        (
            "SquareL",
            "Point84",
            "geof:distance(?x, ?y, uom:metre) < 120",
        ),
        (
            "PointU",
            "SquareL",
            "geof:distance(?x, ?y, uom:metre) < 150",
        ),
        ("SquareL", "PointL", "st:ST_Intersects(?x, ?y)"),
        ("SquareL", "PointL", "st:ST_DWithin(?x, ?y, 100)"),
        ("Square84", "PointL", "st:ST_Intersects(?x, ?y)"),
        ("PointN", "South", "geof:distance(?x, ?y, uom:metre) < 8500"),
        (
            "South",
            "PointA",
            "geof:distance(?y, ?x, uom:metre) < 20000",
        ),
        (
            "PointA",
            "PointN",
            "geof:distance(?x, ?y, uom:metre) < 5000",
        ),
    ] {
        queries.push(format!(
            "SELECT ?a ?b WHERE {{ ?a a ex:{a} ; geo:hasGeometry/geo:asWKT ?x . ?b a ex:{b} ; geo:hasGeometry/geo:asWKT ?y FILTER({test}) }}"
        ));
    }
    for e in [lenient, &strict] {
        for q in &queries {
            // Under strict CRSs the distances to the other CRSs' geometries are errors, which
            // tie at the head of the order: which of them a LIMIT keeps is not defined.
            if e.strict_crs() && q.contains("ORDER BY") {
                continue;
            }
            e.set_spatial_rewrite(false);
            let scan = sorted(e, q);
            e.set_spatial_rewrite(true);
            for sweep in [true, false] {
                e.set_sweep_join(sweep);
                let ids = sorted(e, q);
                assert_eq!(
                    scan,
                    ids,
                    "ids, strict {}, sweep {sweep}: {q}",
                    e.strict_crs()
                );
                let evaluator = sorted(e, &format!("{EVALUATOR}{q}"));
                assert_eq!(
                    scan,
                    evaluator,
                    "evaluator, strict {}, sweep {sweep}: {q}",
                    e.strict_crs()
                );
            }
            e.set_sweep_join(true);
        }
    }
    // The tests reach every CRS with a transform, and the one without stays findable in
    // its own tree.
    let reached = |q: &str, prefixes: &[&str]| {
        let rows = sorted(lenient, q);
        for p in prefixes {
            assert!(rows.iter().any(|r| r.contains(p)), "{p} in {q}: {rows:?}");
        }
    };
    reached(
        &format!("SELECT ?f WHERE {{ {any} FILTER(geof:sfIntersects(?w, {box_l})) }}"),
        &["/p", "/s", "/q", "/t", "/u"],
    );
    reached(
        &format!("SELECT ?f WHERE {{ {any} FILTER(geof:sfIntersects(?w, {box_local})) }}"),
        &["/k1", "/k2"],
    );
    assert!(lenient.last_spatial_stats().filters > 0);
}

#[test]
fn the_frame_tree_follows_writes() {
    let e = Engine::new().unwrap();
    e.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    let box84 = r#""POLYGON((4.33 50.82, 4.39 50.82, 4.39 50.86, 4.33 50.86, 4.33 50.82))"^^geo:wktLiteral"#;
    let q = format!(
        "SELECT ?f WHERE {{ ?f geo:hasGeometry/geo:asWKT ?w FILTER(geof:sfIntersects(?w, {box84})) }}"
    );
    let check = |e: &Engine| {
        e.set_spatial_rewrite(false);
        let scan = sorted(e, &q);
        e.set_spatial_rewrite(true);
        let fast = sorted(e, &q);
        assert_eq!(scan, fast);
        fast
    };
    let before = check(&e);
    // A Lambert 72 point moved into the box, and one moved out; a local one added.
    e.update(&format!(
        "PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#>
         INSERT DATA {{
           ex:new1 geo:hasGeometry [ geo:asWKT \"<{LAMBERT}> POINT(149000 168000)\"^^geo:wktLiteral ] .
           ex:new2 geo:hasGeometry [ geo:asWKT \"<{LOCAL}> POINT(3 3)\"^^geo:wktLiteral ] .
         }}"
    ))
    .unwrap();
    let after = check(&e);
    assert!(after.iter().any(|f| f.contains("new1")), "{after:?}");
    assert_eq!(after.len(), before.len() + 1);
    e.update(
        "PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#>
         DELETE WHERE { ex:new1 geo:hasGeometry ?g . ?g geo:asWKT ?w }",
    )
    .unwrap();
    assert_eq!(check(&e), before);
}
