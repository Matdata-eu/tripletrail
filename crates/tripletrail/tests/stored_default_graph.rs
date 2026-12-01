//! `<urn:x-arq:DefaultGraph>` names the stored default graph in a query's dataset and in
//! `GRAPH`, as in Jena (#706): `FROM`, `FROM NAMED`, `GRAPH` and the protocol's datasets read
//! it, with and without a union default graph.

use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::NamedNode;
use tripletrail::oxigraph::sparql::{QueryDataset, QueryResults};
use tripletrail::{Engine, QueryOptions};

/// Three triples in the default graph, two in `<g0>`, one in `<g1>`.
const DATA: &str = "<http://ex/d1> <http://ex/p> 1 .
<http://ex/d2> <http://ex/p> 2 .
<http://ex/d3> <http://ex/p> 3 .
<http://ex/g0> { <http://ex/a> <http://ex/p> 10 . <http://ex/b> <http://ex/p> 11 . }
<http://ex/g1> { <http://ex/c> <http://ex/p> 20 . }
";

fn engine(on_disk: bool, union: bool) -> (Engine, Option<tripletrail_testdir::TestDir>) {
    let (engine, dir) = if on_disk {
        let dir = tripletrail_testdir::tempdir("stored-default-graph");
        (Engine::open_tripletrail(&*dir).unwrap(), Some(dir))
    } else {
        (Engine::new_tripletrail(), None)
    };
    engine.load(RdfFormat::TriG, DATA.as_bytes()).unwrap();
    engine.set_union_default_graph(union);
    (engine, dir)
}

fn count(engine: &Engine, query: &str, options: QueryOptions) -> String {
    match engine.query_with_options(query, options).unwrap() {
        QueryResults::Solutions(mut s) => {
            let row = s.next().unwrap().unwrap();
            row.get("n").map_or("unbound".into(), ToString::to_string)
        }
        _ => panic!("not a SELECT"),
    }
}

/// The protocol's dataset: `default-graph-uri` and `named-graph-uri`.
fn dataset(default: &[&str], named: &[&str]) -> QueryDataset {
    let mut d = QueryDataset::new();
    d.set_default_graph(
        default
            .iter()
            .map(|g| NamedNode::new(*g).unwrap().into())
            .collect(),
    );
    d.set_available_named_graphs(
        named
            .iter()
            .map(|g| NamedNode::new(*g).unwrap().into())
            .collect(),
    );
    d
}

fn n(v: u32) -> String {
    format!("\"{v}\"^^<http://www.w3.org/2001/XMLSchema#integer>")
}

#[test]
fn the_stored_default_graph_is_named_by_urn_x_arq_default_graph() {
    for (on_disk, union) in [(false, false), (false, true), (true, false), (true, true)] {
        for executor_ids in [true, false] {
            Engine::set_default_executor_ids(executor_ids);
            let (engine, _dir) = engine(on_disk, union);
            let at = format!("on disk {on_disk}, union {union}, ids {executor_ids}");
            let q = |text: &str| count(&engine, text, QueryOptions::default());
            // FROM: the stored default graph, whatever the default graph is otherwise.
            assert_eq!(
                q("SELECT (COUNT(*) AS ?n) FROM <urn:x-arq:DefaultGraph> WHERE { ?s ?p ?o }"),
                n(3),
                "{at}"
            );
            // With a named graph: their merge.
            assert_eq!(
                q(
                    "SELECT (COUNT(*) AS ?n) FROM <urn:x-arq:DefaultGraph> FROM <http://ex/g0> WHERE { ?s ?p ?o }"
                ),
                n(5),
                "{at}"
            );
            // GRAPH: the stored default graph, not the union.
            assert_eq!(
                q("SELECT (COUNT(*) AS ?n) WHERE { GRAPH <urn:x-arq:DefaultGraph> { ?s ?p ?o } }"),
                n(3),
                "{at}"
            );
            // FROM NAMED: a graph of that name, which GRAPH ?g finds.
            assert_eq!(
                q(
                    "SELECT (COUNT(*) AS ?n) FROM NAMED <urn:x-arq:DefaultGraph> FROM NAMED <http://ex/g1> WHERE { GRAPH ?g { ?s ?p ?o } }"
                ),
                n(4),
                "{at}"
            );
            assert_eq!(
                q(
                    "SELECT (COUNT(*) AS ?n) FROM NAMED <urn:x-arq:DefaultGraph> WHERE { GRAPH ?g { ?s ?p ?o } FILTER(?g = <urn:x-arq:DefaultGraph>) }"
                ),
                n(3),
                "{at}"
            );
            // A GRAPH ?g bound to the name by VALUES.
            assert_eq!(
                q(
                    "SELECT (COUNT(*) AS ?n) WHERE { VALUES ?g { <urn:x-arq:DefaultGraph> } GRAPH ?g { ?s ?p ?o } }"
                ),
                n(3),
                "{at}"
            );
            // Without a dataset, the default graph is as before: the union, or the stored one.
            assert_eq!(
                q("SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }"),
                n(if union { 6 } else { 3 }),
                "{at}"
            );
            // GRAPH ?g over the store's own named graphs does not list it.
            assert_eq!(
                q("SELECT (COUNT(DISTINCT ?g) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } }"),
                n(2),
                "{at}"
            );
            // The protocol's default-graph-uri and named-graph-uri.
            let with = |default: &[&str], named: &[&str], text: &str| {
                count(
                    &engine,
                    text,
                    QueryOptions {
                        dataset: Some(dataset(default, named)),
                        ..QueryOptions::default()
                    },
                )
            };
            assert_eq!(
                with(
                    &["urn:x-arq:DefaultGraph"],
                    &[],
                    "SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }"
                ),
                n(3),
                "{at}"
            );
            assert_eq!(
                with(
                    &[],
                    &["urn:x-arq:DefaultGraph"],
                    "SELECT (COUNT(*) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } }"
                ),
                n(3),
                "{at}"
            );
        }
    }
    Engine::set_default_executor_ids(true);
}

#[test]
fn a_caller_reads_the_stored_default_graph_by_name_only_when_granted() {
    use tripletrail::ReadableGraphs;
    for union in [false, true] {
        let (engine, _dir) = engine(false, union);
        let as_caller = |readable: &ReadableGraphs, text: &str| {
            count(
                &engine,
                text,
                QueryOptions {
                    readable: Some(readable.clone()),
                    ..QueryOptions::default()
                },
            )
        };
        let g0 = || NamedNode::new("http://ex/g0").unwrap();
        let default = ReadableGraphs {
            default_graph: true,
            named: Vec::new(),
        };
        let default_and_g0 = ReadableGraphs {
            default_graph: true,
            named: vec![g0()],
        };
        let only_g0 = ReadableGraphs {
            default_graph: false,
            named: vec![g0()],
        };
        let from = "SELECT (COUNT(*) AS ?n) FROM <urn:x-arq:DefaultGraph> WHERE { ?s ?p ?o }";
        let graph = "SELECT (COUNT(*) AS ?n) WHERE { GRAPH <urn:x-arq:DefaultGraph> { ?s ?p ?o } }";
        let named = "SELECT (COUNT(*) AS ?n) FROM NAMED <urn:x-arq:DefaultGraph> WHERE { GRAPH ?g { ?s ?p ?o } }";
        let graphs = "SELECT (COUNT(DISTINCT ?g) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } }";
        for caller in [&default, &default_and_g0] {
            let at = format!("union {union}, {caller:?}");
            assert_eq!(as_caller(caller, from), n(3), "{at}");
            assert_eq!(as_caller(caller, graph), n(3), "{at}");
            assert_eq!(as_caller(caller, named), n(3), "{at}");
        }
        // GRAPH ?g lists the real graphs only.
        assert_eq!(as_caller(&default, graphs), n(0));
        assert_eq!(as_caller(&default_and_g0, graphs), n(1));
        // Not granted the default graph: nothing of it, by any name.
        for text in [from, graph, named] {
            assert_eq!(as_caller(&only_g0, text), n(0), "union {union}: {text}");
        }
    }
}
