//! `DESCRIBE` reads every graph of the query's dataset, as Jena does (#2075).

use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::NamedNode;
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::{Engine, QueryOptions, ReadableGraphs};

const DATA: &str = r#"@prefix ex: <http://example.org/> .
ex:a ex:name "A" .
ex:g1 { ex:a ex:score 5 ; ex:name "A" ; ex:part [ ex:in ex:g1 ] }
ex:g2 { ex:x ex:p 1 . ex:a ex:score 5 }"#;

/// The predicates of the triples, sorted.
fn describe(engine: &Engine, query: &str, options: QueryOptions) -> Vec<String> {
    let query = format!("PREFIX ex: <http://example.org/>\n{query}");
    let QueryResults::Graph(triples) = engine.query_with_options(&query, options).unwrap() else {
        panic!("not a graph")
    };
    let mut out: Vec<String> = triples
        .map(|t| {
            t.unwrap()
                .predicate
                .as_str()
                .replace("http://example.org/", "")
        })
        .collect();
    out.sort();
    out
}

#[test]
fn describe_reads_the_named_graphs() {
    for engine in [Engine::new_tripletrail(), Engine::new().unwrap()] {
        engine.load(RdfFormat::TriG, DATA.as_bytes()).unwrap();
        let all = |q| describe(&engine, q, QueryOptions::default());
        // Each triple once, and what a blank node of a named graph says.
        assert_eq!(all("DESCRIBE ex:a"), ["in", "name", "part", "score"]);
        assert_eq!(all("DESCRIBE ex:x"), ["p"]);
        assert_eq!(all("DESCRIBE ?s { GRAPH ?g { ?s ex:p 1 } }"), ["p"]);
        // The query's own dataset decides.
        assert_eq!(all("DESCRIBE ex:a FROM ex:g2"), ["score"]);
        assert_eq!(all("DESCRIBE ex:x FROM ex:g1"), [""; 0]);
        assert_eq!(all("DESCRIBE ex:x FROM ex:g1 FROM NAMED ex:g2"), ["p"]);
        engine.set_union_default_graph(true);
        assert_eq!(all("DESCRIBE ex:a"), ["in", "name", "part", "score"]);
    }
}

#[test]
fn describe_leaves_out_graphs_the_caller_may_not_read() {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::TriG, DATA.as_bytes()).unwrap();
    let q = "DESCRIBE ex:a";
    for (default_graph, named, want) in [
        (true, vec![], "name"),
        (false, vec!["http://example.org/g2"], "score"),
    ] {
        let options = QueryOptions {
            readable: Some(ReadableGraphs {
                default_graph,
                named: named.into_iter().map(NamedNode::new_unchecked).collect(),
            }),
            ..QueryOptions::default()
        };
        assert_eq!(describe(&engine, q, options), [want]);
    }
}
