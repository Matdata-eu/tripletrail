//! The sub-selects inside the built-in services are planned as a query of its own is, and
//! answered by the id executor where it covers them, with the rows the evaluator gives: for a
//! caller who sees everything, on the graphs of `FROM`, on the union of all graphs, for a
//! caller of some graphs only, and under row rules.

use oxigraph::io::RdfFormat;
use oxigraph::model::{NamedNode, NamedOrBlankNode};
use oxigraph::sparql::{QueryDataset, QueryResults};
use std::fmt::Write;
use std::sync::Arc;
use tripletrail::{Engine, QueryOptions, ReadableGraphs};

const PREFIXES: &str = "PREFIX ex: <http://example.com/> \
    PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
    PREFIX pgr: <http://w3id.org/tripletrail/pgr#> PREFIX tt: <http://w3id.org/tripletrail/fn#> \
    PREFIX st: <http://w3id.org/tripletrail/st#> PREFIX win: <http://w3id.org/tripletrail/window#> \
    PREFIX path: <http://w3id.org/tripletrail/path#> ";

/// Trips of eight stop times over a few stops: trip `t` in the default graph, in `ex:g1` or
/// in `ex:g2`, some triples in two of them.
fn engine() -> Engine {
    let mut data = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for t in 0..12 {
        let mut trip = String::new();
        for s in 0..8 {
            writeln!(
                trip,
                "ex:t{t}s{s} ex:trip ex:t{t} ; ex:seq {s} ; ex:stop ex:p{} ; ex:time {} ; \
                 geo:asWKT \"POINT({s} {t})\"^^geo:wktLiteral .",
                (t + s) % 10,
                t * 5 + s * (2 + t % 3),
            )
            .unwrap();
        }
        match t % 4 {
            0 => writeln!(data, "{trip}"),
            1 => writeln!(data, "ex:g1 {{ {trip} }}"),
            2 => writeln!(data, "ex:g2 {{ {trip} }}"),
            _ => writeln!(data, "{trip} ex:g1 {{ {trip} }} ex:g2 {{ {trip} }}"),
        }
        .unwrap();
    }
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::TriG, data.as_bytes()).unwrap();
    e
}

/// Each stop time joined with the next of its trip over a computed number.
const NEXT: &str = "?id ex:trip ?t ; ex:seq ?i ; ex:stop ?source ; ex:time ?a . BIND(?i + 1 AS ?j) \
    ?n ex:trip ?t ; ex:seq ?j ; ex:stop ?target ; ex:time ?b BIND(?b - ?a AS ?cost)";

/// A query of each service. The results do not depend on the order of the sub-select's rows.
fn queries() -> Vec<(&'static str, String)> {
    let service = |name: &str, body: String| {
        format!("SELECT * {{ SERVICE <http://w3id.org/tripletrail/{name}> {{ {body} }} }}")
    };
    vec![
        (
            "pgr edges",
            service(
                "pgr",
                format!(
                    "[] tt:function pgr:pgr_drivingDistance ; tt:start_vid ex:p0 ; tt:distance 9 ; tt:node ?v ; \
                     tt:agg_cost ?c . {{ SELECT ?id ?source ?target ?cost {{ {NEXT} }} }}"
                ),
            ),
        ),
        (
            "pgr edges of a union",
            service(
                "pgr",
                format!(
                    "[] tt:function pgr:pgr_drivingDistance ; tt:start_vid ex:p0 ; tt:distance 9 ; tt:node ?v ; \
                     tt:agg_cost ?c . {{ SELECT ?id ?source ?target ?cost {{ {{ {NEXT} }} UNION {{ \
                     ?id ex:stop ?source ; ex:trip ?target ; ex:time ?cost }} }} }}"
                ),
            ),
        ),
        (
            "st rows",
            service(
                "st",
                "[] st:function st:ST_DumpPoints ; st:geom ?part . \
                 { SELECT ?s ?geom { ?s ex:seq ?i ; geo:asWKT ?geom FILTER(?i > 2) } }"
                    .to_owned(),
            ),
        ),
        (
            "window rows",
            service(
                "window",
                "[] win:partitionBy ?t ; win:orderBy ?i ; win:rowNumber ?n ; win:lag (?i ?p) . \
                 { SELECT ?s ?t ?i { ?s ex:trip ?t ; ex:seq ?i } }"
                    .to_owned(),
            ),
        ),
        (
            "path edges",
            service(
                "path",
                format!(
                    "[] path:source ex:p0 ; path:end ?e ; path:length ?l . \
                     {{ SELECT ?source ?target {{ {NEXT} }} }}"
                ),
            ),
        ),
    ]
}

fn rows(e: &Engine, query: &str, options: QueryOptions) -> Vec<String> {
    let QueryResults::Solutions(solutions) = e.query_with_options(query, options).unwrap() else {
        panic!("not a SELECT")
    };
    let mut out: Vec<String> = solutions
        .map(|s| {
            let s = s.unwrap();
            let mut cells: Vec<String> = s.iter().map(|(v, t)| format!("{v}={t}")).collect();
            cells.sort();
            cells.join(" ")
        })
        .collect();
    out.sort();
    out
}

fn graph(name: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("http://example.com/{name}"))
}

/// Asks each query as `options` says, on ids and of the evaluator: the same rows, and the
/// sub-select took the engine's shortcuts; not each does over `several` graphs, where some
/// joins are the evaluator's, as in a query of its own. Returns the rows.
fn check(
    union: bool,
    several: bool,
    options: impl Fn(&Engine) -> QueryOptions,
) -> Vec<Vec<String>> {
    let store = engine();
    queries()
        .into_iter()
        .map(|(name, query)| {
            let fresh = || {
                let e = Engine::from_store(store.store().clone());
                e.set_union_default_graph(union);
                e
            };
            let plain = fresh();
            let want = rows(
                &plain,
                &format!("#pragma tt.executor spareval\n{PREFIXES}{query}"),
                options(&plain),
            );
            let e = fresh();
            let got = rows(&e, &format!("{PREFIXES}{query}"), options(&e));
            assert_eq!(got, want, "{name}");
            assert!(!got.is_empty(), "{name}: no rows");
            assert!(
                several || e.view_shortcuts_taken() > 0,
                "{name}: planned nothing"
            );
            got
        })
        .collect()
}

#[test]
fn on_ids_for_every_caller() {
    let all = check(false, false, |_| QueryOptions::default());
    let union = check(true, true, |_| QueryOptions::default());
    assert_ne!(all, union);

    let from = |graphs: &'static [&str]| {
        move |_: &Engine| {
            let mut dataset = QueryDataset::new();
            dataset.set_default_graph(graphs.iter().map(|g| graph(g).into()).collect());
            QueryOptions {
                dataset: Some(dataset),
                ..Default::default()
            }
        }
    };
    let one = check(false, false, from(&["g1"]));
    let two = check(false, true, from(&["g1", "g2"]));
    assert_ne!(one, all);
    assert_ne!(one, two);

    // A caller of `ex:g1` alone, on the union of what they may read: the rows of `FROM` it.
    let readable = check(true, false, |_| QueryOptions {
        readable: Some(ReadableGraphs {
            default_graph: false,
            named: vec![graph("g1")],
        }),
        ..Default::default()
    });
    assert_eq!(readable, one);

    // Under row rules that hide a trip's stop times.
    let hidden: Vec<NamedOrBlankNode> = (0..8).map(|s| graph(&format!("t4s{s}")).into()).collect();
    let ruled = check(false, false, |e| QueryOptions {
        rows: Some(Arc::new(e.row_filter(&hidden, true, &[], &[]).unwrap())),
        ..Default::default()
    });
    assert_ne!(ruled, all);
    assert!(!format!("{ruled:?}").contains("/t4s"));
}

/// The stored default graph by its name is the evaluator's alone to read (#706).
#[test]
fn stored_default_graph_by_name() {
    let e = engine();
    e.set_union_default_graph(true);
    let q = "SELECT * { SERVICE <http://w3id.org/tripletrail/window> { [] win:orderBy ?s ; \
        win:rowNumber ?n . { SELECT ?s { GRAPH <urn:x-arq:DefaultGraph> { ?s ex:seq 0 } } } } }";
    assert_eq!(
        rows(&e, &format!("{PREFIXES}{q}"), QueryOptions::default()).len(),
        6
    );
}
