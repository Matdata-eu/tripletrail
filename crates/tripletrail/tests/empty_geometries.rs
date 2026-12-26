//! Joins on `sfEquals` count two empty geometries as equal, as the function does (#1712):
//! empty geometries are in no spatial index, so a join finds them apart.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use std::fmt::Write as _;
use tripletrail::Engine;

const PREFIXES: &str = "PREFIX ex: <http://example.org/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX st: <http://w3id.org/tripletrail/st#> ";

/// `n` features of each class, every tenth with an empty geometry and one with an invalid one.
fn engine(n: usize) -> Engine {
    let mut trig = PREFIXES.to_owned();
    for class in ["A", "B"] {
        for i in 0..n {
            let wkt = match i % 10 {
                3 if i % 20 == 3 => "POINT EMPTY".to_owned(),
                3 => "LINESTRING EMPTY".to_owned(),
                7 if i == 7 => "POINT(nowhere)".to_owned(),
                _ => format!("POINT({} 50)", 4.0 + i as f64 / 100.0),
            };
            let feature = format!(
                "ex:{class}{i} a ex:{class} ; ex:n {i} ; geo:hasGeometry ex:{class}{i}g . \
                 ex:{class}{i}g geo:asWKT \"{wkt}\"^^geo:wktLiteral ."
            );
            writeln!(trig, "{feature} ex:g {{ {feature} }}").unwrap();
        }
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::TriG, trig.as_bytes()).unwrap();
    engine
}

fn rows(engine: &Engine, hints: &str, query: &str) -> Vec<String> {
    let text = format!("#pragma tt.result-cache off\n{hints}{PREFIXES}{query}");
    let QueryResults::Solutions(solutions) = engine.query(&text).unwrap() else {
        panic!("not a SELECT");
    };
    let mut rows: Vec<String> = solutions
        .map(|s| {
            let s = s.unwrap();
            let mut cells: Vec<String> = s.iter().map(|(v, t)| format!("{v}={t}")).collect();
            cells.sort();
            cells.join(" ")
        })
        .collect();
    rows.sort();
    rows
}

/// The rows of `query`, the same without the rewrite and with it, in both ways it joins.
fn check(engine: &Engine, query: &str) -> Vec<String> {
    let written = rows(engine, "#pragma tt.spatial-rewrite off\n", query);
    // The join on term ids, and the one on literals that probes the index.
    for sweep in [false, true] {
        engine.set_sweep_join(sweep);
        let usual = rows(engine, "", query);
        let stats = engine.last_spatial_stats();
        assert!(stats.joins > 0, "not rewritten: {query}");
        assert_eq!(usual, written, "sweep {sweep}: {query}");
    }
    written
}

const SIDES: &str =
    "?a a ex:A ; geo:hasGeometry/geo:asWKT ?x . ?b a ex:B ; geo:hasGeometry/geo:asWKT ?y .";

#[test]
fn a_join_on_equality_finds_the_pairs_of_empty_geometries() {
    for n in [10, 60] {
        let engine = engine(n);
        let empty = n / 10;
        let found = check(
            &engine,
            &format!("SELECT ?a ?b {{ {SIDES} FILTER(geof:sfEquals(?x, ?y)) }}"),
        );
        // Each point with its twin, and each empty geometry with those that are equal to it.
        let points = n - empty - 1;
        assert!(found.len() >= points + empty, "{} rows", found.len());
        // The triple form, which only the rewrite answers.
        let triples = "SELECT ?a ?b { ?a a ex:A . ?b a ex:B . ?a geo:sfEquals ?b }";
        assert_eq!(rows(&engine, "", triples), found);
        for q in [
            // One side tested against its own values, or cut by a sub-select.
            format!("SELECT ?a ?b {{ {SIDES} ?a ex:n ?n FILTER(?n < 5 && geof:sfEquals(?x, ?y)) }}"),
            "SELECT ?a ?b { { SELECT DISTINCT ?a { ?a a ex:A } } ?a geo:hasGeometry/geo:asWKT ?x . \
             ?b a ex:B ; geo:hasGeometry/geo:asWKT ?y FILTER(geof:sfEquals(?y, ?x)) }"
                .to_owned(),
            // PostGIS's name for it.
            format!("SELECT ?a ?b {{ {SIDES} FILTER(st:ST_Equals(?x, ?y)) }}"),
            // The geometries alone, and the sides linked by another variable.
            "SELECT * { ?a geo:asWKT ?x . ?b geo:asWKT ?y FILTER(geof:sfEquals(?x, ?y)) }".to_owned(),
            format!("SELECT * {{ {SIDES} ?a ex:n ?n . ?b ex:n ?n FILTER(geof:sfEquals(?x, ?y)) }}"),
            format!("SELECT * {{ GRAPH ex:g {{ {SIDES} FILTER(geof:sfEquals(?x, ?y)) }} }}"),
            // A test that no empty geometry passes, beside the join.
            format!(
                "SELECT ?a ?b {{ {SIDES} FILTER(geof:sfEquals(?x, ?y) && \
                 geof:sfIntersects(?x, \"POLYGON((3 49, 5 49, 5 51, 3 51, 3 49))\"^^geo:wktLiteral)) }}"
            ),
            // Joins that hold for no empty geometry stay as they are.
            format!("SELECT ?a ?b {{ {SIDES} FILTER(geof:sfIntersects(?x, ?y)) }}"),
        ] {
            check(&engine, &q);
        }
    }
}

/// The index follows writes: an empty geometry that comes or goes.
#[test]
fn empty_geometries_written_later_are_joined_too() {
    let engine = Engine::new_tripletrail();
    let query = "SELECT ?a ?b { ?a a ex:A ; geo:asWKT ?x . ?b a ex:B ; geo:asWKT ?y \
                 FILTER(geof:sfEquals(?x, ?y)) }";
    let write = |verb: &str, feature: &str, wkt: &str| {
        let class = &feature[..1];
        engine
            .update(&format!(
                "{PREFIXES} {verb} DATA {{ ex:{feature} a ex:{class} ; geo:asWKT \"{wkt}\"^^geo:wktLiteral }}"
            ))
            .unwrap();
    };
    write("INSERT", "A1", "POINT(4 50)");
    write("INSERT", "B1", "POINT(4 50)");
    assert_eq!(check(&engine, query).len(), 1);
    write("INSERT", "A2", "POINT EMPTY");
    write("INSERT", "B2", "POINT EMPTY");
    assert_eq!(check(&engine, query).len(), 2);
    write("DELETE", "B2", "POINT EMPTY");
    assert_eq!(check(&engine, query).len(), 1);
}

/// Nothing is near an empty geometry (#2276): no distance, and a distance test is false, as in
/// PostGIS. An empty part of a collection is left out.
#[test]
fn nothing_is_near_an_empty_geometry() {
    let engine = Engine::new().unwrap();
    let value = |expression: &str| {
        rows(&engine, "", &format!("SELECT ({expression} AS ?v) {{}}"))
            .concat()
            .replace("^^<http://www.w3.org/2001/XMLSchema#boolean>", "")
            .replace("^^<http://www.w3.org/2001/XMLSchema#double>", "")
    };
    let wkt = |text: &str| format!("\"{text}\"^^geo:wktLiteral");
    let point = wkt("POINT(5 5)");
    let metre = "<http://www.opengis.net/def/uom/OGC/1.0/metre>";
    for empty in [
        "POINT EMPTY",
        "LINESTRING EMPTY",
        "POLYGON EMPTY",
        "MULTIPOLYGON EMPTY",
        "GEOMETRYCOLLECTION EMPTY",
        "GEOMETRYCOLLECTION(POLYGON EMPTY)",
    ] {
        let empty = wkt(empty);
        for (a, b) in [(&empty, &point), (&point, &empty), (&empty, &empty)] {
            for no_value in [
                format!("st:ST_Distance({a}, {b})"),
                format!("st:ST_DistanceSphere({a}, {b})"),
                format!("st:ST_MaxDistance({a}, {b})"),
                format!("st:ST_HausdorffDistance({a}, {b})"),
                format!("st:ST_3DDistance({a}, {b})"),
                format!("geof:distance({a}, {b}, {metre})"),
            ] {
                assert_eq!(value(&no_value), "", "{no_value}");
            }
            for no in [
                format!("st:ST_DWithin({a}, {b}, 1000)"),
                format!("st:ST_DWithinSphere({a}, {b}, 1e9)"),
                format!("st:ST_DFullyWithin({a}, {b}, 1000)"),
                format!("st:ST_3DDWithin({a}, {b}, 1000)"),
            ] {
                assert_eq!(value(&no), "?v=\"false\"", "{no}");
            }
        }
    }
    let part = wkt("GEOMETRYCOLLECTION(POLYGON EMPTY, POINT(5 8))");
    assert_eq!(
        value(&format!("st:ST_Distance({part}, {point})")),
        "?v=\"3\""
    );
    assert_eq!(
        value(&format!("st:ST_DWithin({part}, {point}, 1)")),
        "?v=\"false\""
    );
}

/// `ST_Length` is that of lines and `ST_Perimeter` that of polygons, also in a collection, as in
/// PostGIS (#2276).
#[test]
fn lengths_and_perimeters_of_collections() {
    let engine = Engine::new().unwrap();
    let square = "POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))";
    for (wkt, length, perimeter) in [
        (square.to_owned(), "0", "40"),
        ("LINESTRING(0 0, 3 4)".to_owned(), "5", "0"),
        ("POINT(1 1)".to_owned(), "0", "0"),
        ("GEOMETRYCOLLECTION EMPTY".to_owned(), "0", "0"),
        (
            format!(
                "GEOMETRYCOLLECTION({square}, LINESTRING(0 0, 3 4), GEOMETRYCOLLECTION({square}))"
            ),
            "5",
            "80",
        ),
    ] {
        let found = rows(
            &engine,
            "",
            &format!(
                "SELECT (STR(st:ST_Length(?g)) AS ?a) (STR(st:ST_Length2D(?g)) AS ?b) \
                 (STR(st:ST_Perimeter(?g)) AS ?c) {{ VALUES ?g {{ \"{wkt}\"^^geo:wktLiteral }} }}"
            ),
        );
        assert_eq!(
            found,
            [format!(
                "?a=\"{length}\" ?b=\"{length}\" ?c=\"{perimeter}\""
            )],
            "{wkt}"
        );
    }
}

/// A search within a distance does not return the features without coordinates, with the index
/// or without.
#[test]
fn a_distance_search_leaves_out_empty_geometries() {
    let engine = engine(20);
    for test in [
        "st:ST_DWithin(?x, \"POINT(4 50)\"^^geo:wktLiteral, 100)",
        "geof:distance(?x, \"POINT(4 50)\"^^geo:wktLiteral, <http://www.opengis.net/def/uom/OGC/1.0/metre>) < 1e6",
    ] {
        for hints in ["", "#pragma tt.spatial-rewrite off\n"] {
            let query =
                format!("SELECT ?a {{ ?a a ex:A ; geo:hasGeometry/geo:asWKT ?x FILTER({test}) }}");
            // 20 without two empty ones and the one that is no geometry.
            assert_eq!(rows(&engine, hints, &query).len(), 17, "{hints}{test}");
        }
    }
}
