//! `FROM` one graph is answered as `GRAPH` is (#1707): the same answers as on a dataset the
//! rewrite leaves alone, and by the same executor.

use oxigraph::io::RdfFormat;
use oxigraph::model::{GraphName, NamedNode};
use oxigraph::sparql::{QueryDataset, QueryResults};
use tripletrail::{Engine, QueryOptions};

/// `urn:g` has a chain, values and points; `urn:h` shares triples with it and has its own, as
/// the default graph has.
const DATA: &str = r#"
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
<urn:a> <urn:p> <urn:z> ; <urn:v> 100 .
<urn:g> {
    <urn:a> <urn:p> <urn:b> ; <urn:v> 1 ; <urn:name> "a"@en .
    <urn:b> <urn:p> <urn:c> ; <urn:v> 2 ; <urn:q> <urn:a> .
    <urn:c> <urn:p> <urn:a> ; <urn:v> 3 .
    <urn:a> geo:asWKT "POINT(0 0)"^^geo:wktLiteral .
    <urn:b> geo:asWKT "POINT(1 1)"^^geo:wktLiteral .
    <urn:c> geo:asWKT "POINT(9 9)"^^geo:wktLiteral .
}
<urn:h> {
    <urn:a> <urn:p> <urn:b> ; <urn:v> 1 , 50 .
    <urn:d> <urn:p> <urn:a> ; <urn:q> <urn:d> ; geo:asWKT "POINT(0.5 0.5)"^^geo:wktLiteral .
}
"#;

const PATTERNS: &[&str] = &[
    "SELECT ?x ?y @ { ?x <urn:p> ?y }",
    "SELECT * @ { ?x <urn:p> ?y . ?y <urn:p> ?z }",
    "SELECT ?x ?w @ { ?x <urn:p> ?y OPTIONAL { ?x <urn:q> ?w } }",
    "SELECT ?x @ { ?x <urn:p> ?y MINUS { ?x <urn:q> ?w } }",
    "SELECT ?x @ { ?x <urn:p> ?y FILTER NOT EXISTS { ?x <urn:q> ?w } }",
    "SELECT ?x (EXISTS { ?x <urn:q> ?w } AS ?e) @ { ?x <urn:p> ?y }",
    "SELECT ?x @ { ?x <urn:v> ?v } ORDER BY DESC(EXISTS { ?x <urn:q> ?w }) ?v",
    "SELECT (COUNT(*) AS ?n) @ { ?x <urn:p> ?y }",
    "SELECT ?x (SUM(?v) AS ?n) @ { ?x <urn:v> ?v } GROUP BY ?x HAVING (SUM(?v) > 1)",
    "SELECT (SUM(IF(EXISTS { ?x <urn:q> ?w }, 1, 0)) AS ?n) @ { ?x <urn:v> ?v }",
    "SELECT ?x ?v @ { ?x <urn:v> ?v } ORDER BY DESC(?v) LIMIT 2",
    "SELECT ?x ?y @ { ?x <urn:p>+ ?y }",
    "SELECT ?x ?y @ { ?x <urn:v> ?v . ?x <urn:p>* ?y }",
    "SELECT ?y @ { <urn:a> <urn:p>* ?y }",
    "SELECT ?y @ { <urn:nowhere> <urn:p>? ?y }",
    "SELECT ?x ?n @ { ?x <urn:v> ?v { SELECT (COUNT(*) AS ?n) { ?s ?p ?o } } }",
    "SELECT ?x ?g @ { ?x <urn:v> ?v OPTIONAL { GRAPH ?g { ?x <urn:q> ?w } } }",
    "SELECT ?x ?v @ { VALUES ?x { <urn:a> <urn:d> } OPTIONAL { ?x <urn:v> ?v } }",
    "SELECT ?x ?v @ { VALUES ?x { <urn:a> <urn:d> } ?x <urn:v> ?v }",
    "SELECT ?x ?t @ { ?x <urn:v> ?v BIND(?v * 2 AS ?t) FILTER(?t > 2) }",
    "SELECT ?x @ { { ?x <urn:q> ?y } UNION { BIND(1 AS ?x) } }",
    "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
     PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
     SELECT ?x @ { ?x geo:asWKT ?w
        FILTER(geof:sfWithin(?w, \"POLYGON((-1 -1, 2 -1, 2 2, -1 2, -1 -1))\"^^geo:wktLiteral)) }",
    "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
     PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
     PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
     SELECT ?x ?y @ { ?x geo:asWKT ?w . ?y geo:asWKT ?z
        FILTER(?x != ?y && geof:distance(?w, ?z, uom:metre) < 200000) }",
    "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
     PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
     PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
     SELECT ?x @ { ?x geo:asWKT ?w }
     ORDER BY geof:distance(?w, \"POINT(0.6 0.6)\"^^geo:wktLiteral, uom:metre) LIMIT 2",
    "ASK @ { ?x <urn:q> <urn:d> }",
    "ASK @ { }",
    "CONSTRUCT { ?y <urn:r> ?x } @ { ?x <urn:p> ?y }",
    "DESCRIBE ?x @ { ?x <urn:q> ?y }",
];

fn engine() -> Engine {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::TriG, DATA.as_bytes()).unwrap();
    engine
}

fn answer(engine: &Engine, query: &str, options: QueryOptions) -> Vec<String> {
    let mut rows: Vec<String> = match engine.query_with_options(query, options) {
        Ok(QueryResults::Solutions(s)) => s
            .map(|row| {
                let row = row.unwrap();
                let mut cells: Vec<String> = row.iter().map(|(v, t)| format!("{v}={t}")).collect();
                cells.sort();
                cells.join(" ")
            })
            .collect(),
        Ok(QueryResults::Graph(t)) => t.map(|t| t.unwrap().to_string()).collect(),
        Ok(QueryResults::Boolean(b)) => vec![b.to_string()],
        Err(e) => panic!("{query}: {e}"),
    };
    rows.sort();
    rows
}

fn protocol(graphs: &[&str]) -> QueryOptions {
    let mut dataset = QueryDataset::new();
    dataset.set_default_graph(
        graphs
            .iter()
            .map(|g| GraphName::from(NamedNode::new(*g).unwrap()))
            .collect(),
    );
    dataset.set_available_named_graphs(Vec::new());
    QueryOptions {
        dataset: Some(dataset),
        ..Default::default()
    }
}

#[test]
fn the_answers_are_those_of_the_dataset() {
    let engine = engine();
    for (graph, union) in [
        ("urn:g", false),
        ("urn:h", false),
        ("urn:nowhere", false),
        // A default graph that is the union of all: `FROM` still reads its graph alone.
        ("urn:g", true),
    ] {
        engine.set_union_default_graph(union);
        for query in PATTERNS {
            // Beside a graph that is not there the query keeps its dataset, and the evaluator
            // merges the two.
            let merged = query.replace('@', &format!("FROM <{graph}> FROM <urn:empty> WHERE"));
            let expected = answer(&engine, &merged, QueryOptions::default());
            let from = query.replace('@', &format!("FROM <{graph}> WHERE"));
            assert_eq!(
                answer(&engine, &from, QueryOptions::default()),
                expected,
                "{from}"
            );
            // The protocol's dataset, which replaces the query's own.
            for own in ["WHERE", "FROM <urn:other> WHERE"] {
                let query = query.replace('@', own);
                assert_eq!(
                    answer(&engine, &query, protocol(&[graph])),
                    expected,
                    "{query} on {graph}"
                );
            }
        }
    }
}

#[test]
fn several_graphs_give_each_triple_once() {
    let engine = engine();
    let query = "SELECT ?x ?y FROM <urn:g> FROM <urn:h> { ?x <urn:p> ?y }";
    let expected = [
        "?x=<urn:a> ?y=<urn:b>",
        "?x=<urn:b> ?y=<urn:c>",
        "?x=<urn:c> ?y=<urn:a>",
        "?x=<urn:d> ?y=<urn:a>",
    ];
    assert_eq!(answer(&engine, query, QueryOptions::default()), expected);
    assert_eq!(
        answer(
            &engine,
            "SELECT ?x ?y { ?x <urn:p> ?y }",
            protocol(&["urn:g", "urn:h"])
        ),
        expected
    );
}

#[test]
fn the_id_executor_answers_it() {
    let explained = engine()
        .explain("SELECT ?n ?m FROM <urn:g> { ?n <urn:p> ?m . ?m <urn:v> ?v }")
        .unwrap();
    assert!(explained.contains(r#""executor":"ids""#), "{explained}");
}
