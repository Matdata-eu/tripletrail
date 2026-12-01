//! `GRAPH` in the query of a caller limited to some graphs (#201) reads only the named graphs
//! of its grant, with the id executor on and off.

use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::NamedNode;
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::{Engine, QueryOptions, ReadableGraphs};

/// Three triples in the default graph, two in `<g0>`, one in `<g1>`.
const DATA: &str = "<http://ex/d1> <http://ex/p> 1 .
<http://ex/d2> <http://ex/p> 2 .
<http://ex/d3> <http://ex/p> 3 .
<http://ex/g0> { <http://ex/a> <http://ex/p> 10 . <http://ex/b> <http://ex/p> 11 . }
<http://ex/g1> { <http://ex/c> <http://ex/p> 20 . }
";

fn answer(engine: &Engine, readable: &ReadableGraphs, query: &str) -> String {
    let options = QueryOptions {
        readable: Some(readable.clone()),
        ..QueryOptions::default()
    };
    match engine.query_with_options(query, options).unwrap() {
        QueryResults::Solutions(mut s) => match s.next() {
            Some(row) => row
                .unwrap()
                .get("n")
                .map_or("unbound".into(), ToString::to_string),
            None => "none".into(),
        },
        _ => panic!("not a SELECT"),
    }
}

fn n(v: u32) -> String {
    format!("\"{v}\"^^<http://www.w3.org/2001/XMLSchema#integer>")
}

#[test]
fn graph_patterns_read_only_the_granted_named_graphs() {
    let g0 = || NamedNode::new("http://ex/g0").unwrap();
    let callers = [
        // (grant, triples in its named graphs, its named graphs)
        (
            ReadableGraphs {
                default_graph: true,
                named: Vec::new(),
            },
            0,
            0,
        ),
        (
            ReadableGraphs {
                default_graph: true,
                named: vec![g0()],
            },
            2,
            1,
        ),
        (
            ReadableGraphs {
                default_graph: false,
                named: vec![g0()],
            },
            2,
            1,
        ),
        (ReadableGraphs::default(), 0, 0),
    ];
    for on_disk in [false, true] {
        for union in [false, true] {
            for ids in [true, false] {
                Engine::set_default_executor_ids(ids);
                let dir = on_disk.then(|| tripletrail_testdir::tempdir("graph-grant-graphs"));
                let engine = match &dir {
                    Some(dir) => Engine::open_tripletrail(&**dir).unwrap(),
                    None => Engine::new_tripletrail(),
                };
                engine.load(RdfFormat::TriG, DATA.as_bytes()).unwrap();
                engine.set_union_default_graph(union);
                for (grant, triples, graphs) in &callers {
                    let at = format!("disk {on_disk}, union {union}, ids {ids}, {grant:?}");
                    let q = |text: &str| answer(&engine, grant, text);
                    assert_eq!(
                        q("SELECT (COUNT(*) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } }"),
                        n(*triples),
                        "{at}"
                    );
                    assert_eq!(
                        q("SELECT (COUNT(DISTINCT ?g) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } }"),
                        n(*graphs),
                        "{at}"
                    );
                    assert_eq!(
                        q(
                            "SELECT (COUNT(*) AS ?n) WHERE { { SELECT ?s WHERE { GRAPH ?g { ?s ?p ?o } } } }"
                        ),
                        n(*triples),
                        "{at}"
                    );
                    assert_eq!(
                        q("SELECT (COUNT(*) AS ?n) WHERE { GRAPH <http://ex/g1> { ?s ?p ?o } }"),
                        n(0),
                        "{at}"
                    );
                    // No subject of an ungranted graph.
                    let subjects =
                        q("SELECT (GROUP_CONCAT(STR(?s)) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } }");
                    assert!(!subjects.contains("http://ex/c"), "{at}: {subjects}");
                    if *triples == 0 {
                        assert!(!subjects.contains("http://ex/a"), "{at}: {subjects}");
                    }
                }
            }
        }
    }
    Engine::set_default_executor_ids(true);
}
