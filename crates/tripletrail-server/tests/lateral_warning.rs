//! A sub-select under `LATERAL` that uses an outer variable without selecting it answers as
//! before, with a `TripleTrail-Warning` that names the variable (#1997).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:o1 a ex:Occurrence ; geo:hasGeometry [ geo:asWKT "POINT(4.4 51.2)"^^geo:wktLiteral ] .
ex:far a ex:Station ; geo:hasGeometry [ geo:asWKT "POINT(3.7 50.0)"^^geo:wktLiteral ] .
ex:near a ex:Station ; geo:hasGeometry [ geo:asWKT "POINT(4.4 51.3)"^^geo:wktLiteral ] .
"#;

/// The warning and the rows of the nearest station with `select`.
fn nearest(base: &str, select: &str) -> (Option<String>, String) {
    let query = format!(
        "PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#>
         PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
         PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
         SELECT ?s (BOUND(?d) AS ?measured) {{ ?occ a ex:Occurrence ; geo:hasGeometry/geo:asWKT ?w .
           LATERAL {{ SELECT {select} WHERE {{
             ?s a ex:Station ; geo:hasGeometry/geo:asWKT ?sw .
             BIND(geof:distance(?w, ?sw, uom:metre) AS ?d) }} ORDER BY ?d LIMIT 1 }} }}"
    );
    let answer = ureq::get(&format!("{base}/ds/sparql"))
        .query("query", &query)
        .set("Accept", "text/csv")
        .call()
        .unwrap();
    let warning = answer.header("TripleTrail-Warning").map(str::to_owned);
    (warning, answer.into_string().unwrap())
}

#[test]
fn an_outer_variable_that_the_sub_select_does_not_select_is_named() {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let options = Options {
        threads: 2,
        ..Options::default()
    };
    let server = Server::bind("127.0.0.1:0", [("ds".to_owned(), engine)], options).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();

    // The second answer may come from the result cache: it has the warning too.
    for _ in 0..2 {
        let (warning, rows) = nearest(&base, "?s ?d");
        let warning = warning.expect("a warning");
        assert!(warning.contains("LATERAL uses ?w "), "{warning}");
        assert!(rows.trim_end().ends_with(",false"), "{rows}");
    }
    let (warning, rows) = nearest(&base, "?w ?s ?d");
    assert_eq!(warning, None);
    assert_eq!(rows, "s,measured\r\nhttp://example.com/near,true\r\n");
}
