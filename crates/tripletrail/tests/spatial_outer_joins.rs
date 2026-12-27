//! Spatial tests inside `OPTIONAL`, `EXISTS` and `NOT EXISTS` (#2437): joined through the index
//! as in a plain group, with the same answers as testing every pair.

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

/// 9 x 9 square parcels with a building in most of them, two in some and none in others. Two
/// parcels share a geometry literal, one has two geometries, one has none, and one is empty.
fn engine() -> Engine {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    let square = |x: f64, y: f64, d: f64| {
        let (a, b) = (x + d, y + d);
        format!("\"POLYGON(({x} {y}, {a} {y}, {a} {b}, {x} {b}, {x} {y}))\"^^geo:wktLiteral")
    };
    for i in 0..9 {
        for j in 0..9 {
            let (x, y) = (4.0 + i as f64 * 0.01, 50.0 + j as f64 * 0.01);
            let n = i * 9 + j;
            ttl += &format!(
                "ex:p{n} a ex:Parcel ; ex:nr {n} ; geo:hasGeometry [ geo:asWKT {} ] .\n",
                square(x, y, 0.01)
            );
            for k in 0..[1, 1, 2, 0, 1][n % 5] {
                ttl += &format!(
                    "ex:b{n}_{k} a ex:Building ; ex:floors {} ; geo:hasGeometry [ geo:asWKT {} ] .\n",
                    n % 7,
                    square(x + 0.001 + k as f64 * 0.004, y + 0.001, 0.003)
                );
            }
        }
    }
    ttl += &format!(
        "ex:twin a ex:Parcel ; ex:nr 1000 ; geo:hasGeometry [ geo:asWKT {} ] .\n\
         ex:both a ex:Parcel ; ex:nr 1001 ; geo:hasGeometry [ geo:asWKT {} ] , [ geo:asWKT {} ] .\n\
         ex:none a ex:Parcel ; ex:nr 1002 .\n\
         ex:empty a ex:Parcel ; ex:nr 1003 ; geo:hasGeometry [ geo:asWKT \"POLYGON EMPTY\"^^geo:wktLiteral ] .\n",
        square(4.0, 50.0, 0.01),
        square(4.02, 50.02, 0.02),
        square(4.03, 50.03, 0.02),
    );
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    e
}

fn sorted(e: &Engine, q: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = e.query(&format!("{PREFIXES}{q}")).unwrap() else {
        panic!()
    };
    let mut out: Vec<String> = s
        .map(|r| {
            r.unwrap()
                .iter()
                .map(|(v, t)| format!("{v}={t}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    out.sort();
    out
}

/// The rows, the same with and without the spatial rewrite, and the joins it answered.
fn check(e: &Engine, q: &str) -> (Vec<String>, usize) {
    e.set_spatial_rewrite(false);
    let scan = sorted(e, q);
    e.set_spatial_rewrite(true);
    let joined = sorted(e, q);
    assert_eq!(scan, joined, "different results for {q}");
    (joined, e.last_spatial_stats().joins)
}

const PARCELS: &str = "?p a ex:Parcel ; ex:nr ?nr ; geo:hasGeometry/geo:asWKT ?pg .";
const BUILDINGS: &str = "?b a ex:Building ; ex:floors ?f ; geo:hasGeometry/geo:asWKT ?bg .";

/// The spatial tests between a building and a parcel.
const TESTS: [&str; 5] = [
    "geof:sfWithin(?bg, ?pg)",
    "geof:sfIntersects(?pg, ?bg)",
    "geof:distance(?pg, ?bg, uom:metre) < 150",
    "st:ST_DWithin(?bg, ?pg, 0.002)",
    "geof:sfIntersects(?bg, geof:buffer(?pg, 100, uom:metre))",
];

#[test]
fn an_optional_an_exists_and_a_not_exists_are_joined() {
    let e = engine();
    for test in TESTS {
        for q in [
            format!("SELECT ?p ?b {{ {PARCELS} OPTIONAL {{ {BUILDINGS} FILTER({test}) }} }}"),
            format!("SELECT * {{ {PARCELS} OPTIONAL {{ {BUILDINGS} FILTER({test}) }} }}"),
            format!(
                "SELECT ?p (COUNT(?b) AS ?n) {{ {PARCELS} OPTIONAL {{ {BUILDINGS} FILTER({test}) }} }} \
                 GROUP BY ?p"
            ),
            format!("SELECT ?p {{ {PARCELS} FILTER EXISTS {{ {BUILDINGS} FILTER({test}) }} }}"),
            format!("SELECT * {{ {PARCELS} FILTER NOT EXISTS {{ {BUILDINGS} FILTER({test}) }} }}"),
        ] {
            let (rows, joins) = check(&e, &q);
            assert!(!rows.is_empty(), "{q}");
            assert_eq!(joins, 1, "{q}");
        }
    }
}

#[test]
fn with_other_tests_and_parts_beside_it() {
    let e = engine();
    let within = "geof:sfWithin(?bg, ?pg)";
    for (q, expected) in [
        // Tests of either side and of both, written with the spatial one.
        (
            format!(
                "SELECT ?p ?b {{ {PARCELS} OPTIONAL {{ {BUILDINGS} FILTER({within} && ?f > 2) }} }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?p ?b {{ {PARCELS} OPTIONAL {{ {BUILDINGS} FILTER({within} && ?nr > 20) }} }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?p ?b {{ {PARCELS} OPTIONAL {{ {BUILDINGS} FILTER({within} && ?f < ?nr) }} }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?p {{ {PARCELS} FILTER NOT EXISTS {{ {BUILDINGS} FILTER({within} && ?f < ?nr) }} }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?p {{ {PARCELS} FILTER EXISTS {{ {BUILDINGS} FILTER({within}) FILTER(?f > 2) }} }}"
            ),
            1,
        ),
        // A class with itself.
        (
            format!(
                "SELECT ?p ?q {{ {PARCELS} OPTIONAL {{ ?q a ex:Parcel ; geo:hasGeometry/geo:asWKT ?qg . \
                  FILTER(geof:sfOverlaps(?pg, ?qg) && ?p != ?q) }} }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?p {{ {PARCELS} FILTER NOT EXISTS {{ ?q a ex:Parcel ; geo:hasGeometry/geo:asWKT ?qg . \
                  FILTER(geof:sfIntersects(?pg, ?qg) && ?p != ?q) }} }}"
            ),
            1,
        ),
        // The rows of the outer side narrowed, before and after, by a test, VALUES or an OPTIONAL.
        (
            format!(
                "SELECT ?p ?b {{ {PARCELS} FILTER(?nr < 40) OPTIONAL {{ {BUILDINGS} FILTER({within}) }} }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?p ?b {{ VALUES ?nr {{ 1 2 3 1000 }} {PARCELS} OPTIONAL {{ {BUILDINGS} FILTER({within}) }} }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?p ?n ?b {{ {PARCELS} OPTIONAL {{ ?p ex:name ?n }} OPTIONAL {{ {BUILDINGS} FILTER({within}) }} }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?p ?x ?b {{ {PARCELS} BIND(?nr * 2 AS ?x) FILTER(?x > 9) OPTIONAL {{ {BUILDINGS} FILTER({within}) }} }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?p ?b {{ {{ SELECT ?p ?pg {{ {PARCELS} FILTER(?nr > 9) }} }} OPTIONAL {{ {BUILDINGS} FILTER({within}) }} }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?p ?n ?b {{ {{ SELECT ?p ?pg (COUNT(*) AS ?n) {{ {PARCELS} }} GROUP BY ?p ?pg }} OPTIONAL {{ {BUILDINGS} FILTER({within}) }} }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?p ?b {{ {{ {PARCELS} FILTER(?nr < 9) }} UNION {{ {PARCELS} FILTER(?nr > 70) }} OPTIONAL {{ {BUILDINGS} FILTER({within}) }} }}"
            ),
            1,
        ),
        // Two of them, and a group after it that reads what it binds.
        (
            format!(
                "SELECT ?p ?b ?q {{ {PARCELS} OPTIONAL {{ {BUILDINGS} FILTER({within}) }} \
                  OPTIONAL {{ ?q a ex:Parcel ; geo:hasGeometry/geo:asWKT ?qg . FILTER(geof:sfOverlaps(?pg, ?qg)) }} }}"
            ),
            2,
        ),
        (
            format!(
                "SELECT ?p {{ {PARCELS} FILTER EXISTS {{ {BUILDINGS} FILTER({within}) }} \
                  FILTER NOT EXISTS {{ ?q a ex:Parcel ; geo:hasGeometry/geo:asWKT ?qg . FILTER(geof:sfOverlaps(?pg, ?qg)) }} }}"
            ),
            2,
        ),
        (
            format!(
                "SELECT ?p (geof:area(?bg, uom:metre) AS ?m) {{ {PARCELS} OPTIONAL {{ {BUILDINGS} FILTER({within}) }} FILTER(!BOUND(?b) || ?f > 1) }}"
            ),
            1,
        ),
        // Optional values, a BIND and a MINUS of the inner side.
        (
            format!(
                "SELECT ?p ?b ?n ?x {{ {PARCELS} OPTIONAL {{ {BUILDINGS} OPTIONAL {{ ?b ex:name ?n }} \
                 BIND(?f + 1 AS ?x) MINUS {{ ?b ex:floors 3 }} FILTER({within} && ?x > 2) }} }}"
            ),
            1,
        ),
        // A spatial join in the outer group itself, and an OPTIONAL inside the OPTIONAL.
        (
            format!(
                "SELECT ?p ?q ?b {{ {PARCELS} ?q a ex:Parcel ; geo:hasGeometry/geo:asWKT ?qg . FILTER(geof:sfOverlaps(?pg, ?qg)) \
                  OPTIONAL {{ {BUILDINGS} FILTER(geof:sfWithin(?bg, ?qg)) }} }}"
            ),
            2,
        ),
        (
            format!(
                "SELECT ?p ?b ?q {{ {PARCELS} OPTIONAL {{ {BUILDINGS} FILTER({within}) \
                  OPTIONAL {{ ?q a ex:Parcel ; geo:hasGeometry/geo:asWKT ?qg . FILTER(geof:sfContains(?qg, ?bg)) }} }} }}"
            ),
            2,
        ),
    ] {
        let (rows, joins) = check(&e, &q);
        assert!(!rows.is_empty(), "{q}");
        assert_eq!(joins, expected, "{q}");
    }
}

/// Where the join would not give the same rows, or the rows are looked up from a shared
/// variable anyway, the query is evaluated as written.
#[test]
fn left_as_written() {
    let e = engine();
    let within = "geof:sfWithin(?bg, ?pg)";
    for q in [
        // The geometry may be unbound, shared, or cut off by a LIMIT.
        format!(
            "SELECT ?p ?b {{ ?p a ex:Parcel . OPTIONAL {{ ?p geo:hasGeometry/geo:asWKT ?pg }} OPTIONAL {{ {BUILDINGS} FILTER({within}) }} }}"
        ),
        format!(
            "SELECT ?p ?b {{ {PARCELS} OPTIONAL {{ ?b a ex:Building ; ex:floors ?nr ; geo:hasGeometry/geo:asWKT ?bg . FILTER({within}) }} }}"
        ),
        format!(
            "SELECT ?p ?b {{ {{ SELECT ?p ?pg {{ {PARCELS} }} ORDER BY ?p LIMIT 5 }} OPTIONAL {{ {BUILDINGS} FILTER({within}) }} }}"
        ),
        // Not a conjunct.
        format!(
            "SELECT ?p ?b {{ {PARCELS} OPTIONAL {{ {BUILDINGS} FILTER({within} || ?f = 3) }} }}"
        ),
        format!(
            "SELECT ?p {{ {PARCELS} FILTER(?nr < 9 || EXISTS {{ {BUILDINGS} FILTER({within}) }}) }}"
        ),
    ] {
        let (rows, joins) = check(&e, &q);
        assert!(!rows.is_empty(), "{q}");
        assert_eq!(joins, 0, "{q}");
    }
}
