//! One operation on large geometries keeps to the memory limit of its query, wherever it is
//! asked for. A test file of its own: no test here sets a limit for the process.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use std::time::{Duration, Instant};
use tripletrail::Engine;

const PREFIXES: &str = "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX st: <http://w3id.org/tripletrail/st#>
";

/// Points here and there in a square of 5 by 5 degrees.
fn spread(n: usize) -> String {
    let mut x: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % 500_000) as f64 / 1e5
    };
    let points: Vec<_> = (0..n).map(|_| format!("{} {}", next(), next())).collect();
    points.join(", ")
}

fn wkt(text: &str) -> String {
    format!("\"{text}\"^^geo:wktLiteral")
}

/// The first row's `?r`, or the query's error.
fn value(engine: &Engine, query: &str) -> Result<String, String> {
    let results = engine
        .query(&format!("{PREFIXES}{query}"))
        .map_err(|e| e.to_string())?;
    let QueryResults::Solutions(rows) = results else {
        panic!("{query}")
    };
    let rows = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows
        .first()
        .and_then(|row| row.get("r"))
        .map_or_else(String::new, ToString::to_string))
}

/// The query ends soon, because of its memory.
fn refused(engine: &Engine, query: &str) {
    let started = Instant::now();
    let error = value(engine, query);
    let what = format!("{}: {:?} {error:?}", &query[..80], started.elapsed());
    assert!(started.elapsed() < Duration::from_secs(20), "{what}");
    assert!(
        error.is_err_and(|e| e.contains("more memory than its limit")),
        "{what}"
    );
}

#[test]
fn an_operation_on_large_geometries_keeps_to_the_memory_limit() {
    let n = 700;
    let line = wkt(&format!("LINESTRING({})", spread(n)));
    let points = wkt(&format!("MULTIPOINT({})", spread(n)));
    let ring = spread(1500);
    let first = ring.split(", ").next().unwrap();
    let area = wkt(&format!("POLYGON(({ring}, {first}))"));
    let small = wkt("POLYGON((1 1, 2 1, 2 2, 1 2, 1 1))");
    for engine in [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()] {
        let data = format!(
            "PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
             <urn:a> geo:asWKT {small} . <urn:b> geo:asWKT {line} ."
        );
        engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
        let engine = engine.with_query_memory(16 << 20);
        let stored = |filter: &str| {
            format!("SELECT (COUNT(*) AS ?r) {{ ?g geo:asWKT ?w FILTER({filter}) }}")
        };
        for query in [
            format!("SELECT (geof:intersection({area}, {area}) AS ?r) {{}}"),
            format!("SELECT (st:ST_Union({area}, {area}) AS ?r) {{}}"),
            // Whatever is around it.
            format!("SELECT (COALESCE(geof:sfCrosses({area}, {area}), 1) AS ?r) {{}}"),
            format!("SELECT (st:ST_Relate({area}, {area}) AS ?r) {{}}"),
        ] {
            refused(&engine, &query);
        }
        // Lines are related with less: 60 bytes or so for each place where they meet.
        let little = engine.clone().with_query_memory(2 << 20);
        for query in [
            format!("SELECT (COALESCE(geof:sfCrosses({line}, {line}), 1) AS ?r) {{}}"),
            format!("SELECT (st:ST_Relate({line}, {line}) AS ?r) {{}}"),
            stored(&format!("geof:sfWithin(?w, {line})")),
            stored(&format!("geof:relate(?w, {line}, 'T*F**F***')")),
            "SELECT (COUNT(*) AS ?r) { ?g geo:asWKT ?w . ?h geo:asWKT ?v \
             FILTER(geof:sfTouches(?w, ?v)) }"
                .to_owned(),
        ] {
            refused(&little, &query);
        }
        let engine = engine.with_query_memory(128 << 20);
        // What is not too much has its answer, also a buffer, which is made in parts.
        for buffer in [format!("{points}, 200000"), format!("{line}, 20000")] {
            let query = format!("SELECT (geof:buffer({buffer}, uom:metre) AS ?r) {{}}");
            assert!(value(&engine, &query).unwrap().contains("POLYGON"));
        }
        let query = format!("SELECT (geof:sfIntersects({small}, {area}) AS ?r) {{}}");
        assert!(value(&engine, &query).unwrap().contains("true"));
        let query = stored(&format!("geof:sfIntersects(?w, {small})"));
        assert!(value(&engine, &query).unwrap().contains("\"2\""));
    }
}
