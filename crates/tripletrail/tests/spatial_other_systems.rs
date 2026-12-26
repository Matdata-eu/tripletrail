//! Relation triples and joins on another key, in a store that also holds geometries of another
//! coordinate system (#2439): the same answers as testing every pair, from the rows of the
//! query's own classes.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = r#"
PREFIX ex: <http://example.com/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
"#;

/// 12 x 12 buildings and four zones over them in Lambert 72, and an address in longitude and
/// latitude near each building. `extra` is more Turtle.
fn engine(extra: &str) -> Engine {
    const L: &str = "<http://www.opengis.net/def/crs/EPSG/0/31370> ";
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    let square = |x: i32, y: i32, d: i32| {
        let (a, b) = (x + d, y + d);
        // With points along the edges, as many as a transformed geometry is kept from.
        let edge: String = (1..20)
            .map(|i| format!("{} {y}, ", x + d * i / 20))
            .collect();
        format!(
            "\"{L}POLYGON(({x} {y}, {edge}{a} {y}, {a} {b}, {x} {b}, {x} {y}))\"^^geo:wktLiteral"
        )
    };
    for i in 0..144 {
        let (x, y) = (150_000 + i % 12 * 30, 170_000 + i / 12 * 30);
        ttl += &format!(
            "ex:b{i} a ex:Building ; ex:nr {i} ; geo:hasGeometry [ geo:asWKT {} ] .\n\
             ex:a{i} a ex:Address ; ex:nr {i} ; geo:hasGeometry [ geo:asWKT \"POINT({} {})\"^^geo:wktLiteral ] .\n",
            square(x + 5, y + 5, 12),
            4.36898 + f64::from(i % 12) * 0.000_425,
            50.84039 + f64::from(i / 12) * 0.000_27,
        );
    }
    for z in 0..4 {
        ttl += &format!(
            "ex:z{z} a ex:Zone ; ex:nr {z} ; geo:hasGeometry ex:zg{z} .\nex:zg{z} geo:asWKT {} .\n",
            square(150_000 + z * 70, 170_000 + z * 60, 100)
        );
    }
    ttl += extra;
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

/// The relation triple and the FILTER on the features' geometries give the same rows, over
/// features of either system, with constants, and with more triples.
#[test]
fn relation_triples_give_the_rows_of_the_filter() {
    // A feature whose default geometry is not its other one, a geometry of its own, and one
    // with two geometries.
    let more = "ex:d a ex:Building ; ex:nr 900 ; geo:hasGeometry ex:zg0 ; geo:hasDefaultGeometry ex:zg3 .\n\
                ex:own a ex:Building ; ex:nr 901 ; geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150050 170050)\"^^geo:wktLiteral .\n\
                ex:two a ex:Building ; ex:nr 902 ; geo:hasGeometry ex:zg1 , ex:zg2 .\n";
    for extra in ["", more] {
        let e = engine(extra);
        // As the Query Rewrite Extension reads a feature's geometry.
        let geometry = |f: &str, w: &str| {
            format!(
                "{{ {f} geo:asWKT ?{w} }} UNION {{ {f} geo:hasDefaultGeometry/geo:asWKT ?{w} }} UNION \
                 {{ {f} geo:hasGeometry/geo:asWKT ?{w} FILTER NOT EXISTS {{ {f} geo:hasDefaultGeometry ?d{w} }} }}"
            )
        };
        for (relation, a, b, triples) in [
            (
                "sfIntersects",
                "?a",
                "?b",
                "?a a ex:Building . ?b a ex:Zone .",
            ),
            (
                "sfIntersects",
                "?a",
                "?b",
                "?a a ex:Address . ?b a ex:Zone .",
            ),
            (
                "sfIntersects",
                "?b",
                "?a",
                "?a a ex:Address . ?b a ex:Zone .",
            ),
            (
                "sfWithin",
                "?a",
                "?b",
                "?a a ex:Building ; ex:nr ?n . ?b a ex:Zone .",
            ),
            ("sfWithin", "?a", "?b", "?b a ex:Zone ."),
            ("sfIntersects", "?a", "ex:z1", "?a a ex:Building ."),
            (
                "sfEquals",
                "?a",
                "?b",
                "?a a ex:Building ; ex:nr ?n . ?b a ex:Building ; ex:nr ?n .",
            ),
            (
                "sfIntersects",
                "?a",
                "?b",
                "?a a ex:Building ; ex:nr ?n . ?b a ex:Zone ; ex:nr ?n .",
            ),
            ("sfTouches", "?a", "?b", ""),
        ] {
            let (wa, wb) = (geometry(a, "wa"), geometry(b, "wb"));
            let names = [a, b, "?n"]
                .into_iter()
                .filter(|v| v.starts_with('?') && (*v != "?n" || triples.contains("?n")));
            let names = names.collect::<Vec<_>>().join(" ");
            let triple = format!("SELECT {names} {{ {triples} {a} geo:{relation} {b} }}");
            let filter = format!(
                "SELECT DISTINCT {names} {{ {triples} {wa} {wb} FILTER(geof:{relation}(?wa, ?wb)) }}"
            );
            e.set_spatial_rewrite(false);
            let expected = sorted(&e, &filter);
            e.set_spatial_rewrite(true);
            assert_eq!(sorted(&e, &filter), expected, "{filter}");
            assert_eq!(sorted(&e, &triple), expected, "{triple}");
            assert!(!expected.is_empty() || relation == "sfTouches", "{triple}");
        }
    }
}

/// Two sides that another key joins are compared row by row, not every geometry of the store
/// with every other.
#[test]
fn a_join_on_another_key_tests_its_rows() {
    let e = engine("");
    let q = "SELECT ?a ?b { ?a a ex:Building ; ex:nr ?n ; geo:hasGeometry/geo:asWKT ?g . \
             ?b a ex:Building ; ex:nr ?n ; geo:hasGeometry/geo:asWKT ?h . FILTER(geof:sfEquals(?g, ?h)) }";
    assert_eq!(sorted(&e, q).len(), 144);
    let stats = e.last_spatial_stats();
    assert_eq!((stats.joins, stats.candidates), (0, 0));
}

/// The rows of a relation triple between two classes come from those classes alone.
#[test]
fn a_relation_triple_reads_its_classes() {
    let e = engine("");
    let q = "SELECT ?a ?b { ?a a ex:Building ; geo:sfIntersects ?b . ?b a ex:Zone }";
    let rows = sorted(&e, q).len();
    assert!(rows > 30, "{rows}");
    assert_eq!(e.last_spatial_stats().candidates, rows);
}
