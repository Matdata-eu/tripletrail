//! An `OPTIONAL` in `GRAPH ?g` beside another pattern (#2585).

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

fn rows(engine: &Engine, query: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = engine.query(query).unwrap() else {
        panic!()
    };
    let mut rows: Vec<String> = s
        .map(|row| {
            let row = row.unwrap();
            let mut cells: Vec<String> = row.iter().map(|(v, t)| format!("{v}={t}")).collect();
            cells.sort();
            cells.join(" ")
        })
        .collect();
    rows.sort();
    rows
}

/// Parts of a `GRAPH ?g` that share a variable which an `OPTIONAL` binds: the `OPTIONAL` is not to
/// see the value of the other part, also where the parts are looked up row by row, as they are for
/// `LIMIT`, `ASK` and `EXISTS` (#2585).
#[test]
fn an_optional_does_not_see_the_parts_beside_it() {
    let data = r#"<urn:n1> <urn:q> <urn:n2> <urn:g1> .
        <urn:n1> <urn:p> "x" <urn:g1> .
        <urn:g2> <urn:p> <urn:n1> <urn:g2> .
        <urn:n1> <urn:q> <urn:n3> <urn:g2> ."#;
    for engine in [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()] {
        engine.load(RdfFormat::NQuads, data.as_bytes()).unwrap();
        for (pattern, expected) in [
            // `urn:g1`: its OPTIONAL gives `?e = "x"` for another `?g`, so there is no row.
            (
                "GRAPH ?g { OPTIONAL { ?g <urn:p> ?e } ?e <urn:q> ?b }",
                vec!["?b=<urn:n3>"],
            ),
            (
                "GRAPH ?g { ?e <urn:q> ?b { OPTIONAL { ?g <urn:p> ?e } } }",
                vec!["?b=<urn:n3>"],
            ),
            (
                "GRAPH ?g { OPTIONAL { ?g <urn:p> ?e } ?e <urn:q> ?b } FILTER(?g = <urn:g1>)",
                vec![],
            ),
        ] {
            let query = format!("SELECT ?b {{ {pattern} }}");
            assert_eq!(rows(&engine, &query), expected, "{query}");
            let limited = format!("{query} LIMIT 5");
            assert_eq!(rows(&engine, &limited), expected, "{limited}");
            for query in [
                format!("ASK {{ {pattern} }}"),
                format!("ASK {{ FILTER EXISTS {{ {pattern} }} }}"),
            ] {
                let QueryResults::Boolean(found) = engine.query(&query).unwrap() else {
                    panic!()
                };
                assert_eq!(found, !expected.is_empty(), "{query}");
            }
        }
    }
}
