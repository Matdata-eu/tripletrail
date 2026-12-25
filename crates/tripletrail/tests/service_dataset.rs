//! The built-in services read the dataset of the query that calls them (#2033): `FROM`, the
//! protocol's dataset, `USING` and `WITH`, on a store with and without a union default graph,
//! and never more than a limited caller may read.

use oxigraph::io::RdfFormat;
use oxigraph::model::NamedNode;
use oxigraph::sparql::{QueryDataset, QueryResults};
use tripletrail::{Engine, QueryOptions, ReadableGraphs, UpdateOptions};

/// The network as built in the default graph (A, B, C over two edges), the planned one in
/// `ex:planned` (one edge from A to C), and one that nobody may see in `ex:secret`.
const NET: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix tt: <http://w3id.org/tripletrail/fn#> .
ex:c1 ex:from ex:A ; ex:to ex:B ; ex:len 1 ; geo:asWKT "POINT(0 0)"^^geo:wktLiteral .
ex:c2 ex:from ex:B ; ex:to ex:C ; ex:len 1 ; geo:asWKT "POINT(1 1)"^^geo:wktLiteral .
ex:net tt:edgeQuery "SELECT ?id ?source ?target ?cost WHERE { ?id <http://example.com/from> ?source ; <http://example.com/to> ?target ; <http://example.com/len> ?cost }" .
ex:planned { ex:p1 ex:from ex:A ; ex:to ex:C ; ex:len 5 ; geo:asWKT "POINT(2 2)"^^geo:wktLiteral . }
ex:secret { ex:s1 ex:from ex:A ; ex:to ex:C ; ex:len 0 ; geo:asWKT "POINT(3 3)"^^geo:wktLiteral . }
"#;

const PREFIXES: &str = "PREFIX ex: <http://example.com/> \
    PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
    PREFIX pgr: <http://w3id.org/tripletrail/pgr#> PREFIX tt: <http://w3id.org/tripletrail/fn#> \
    PREFIX st: <http://w3id.org/tripletrail/st#> PREFIX win: <http://w3id.org/tripletrail/window#> \
    PREFIX path: <http://w3id.org/tripletrail/path#> ";

const ROUTE: &str = "SERVICE <http://w3id.org/tripletrail/pgr> { [] tt:function pgr:pgr_dijkstra ; \
    tt:start_vid ex:A ; tt:end_vid ex:C ; tt:edge ?x . \
    { SELECT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target ; ex:len ?cost } } }";
const NAMED: &str = "SERVICE <http://w3id.org/tripletrail/pgr> { [] tt:function pgr:pgr_dijkstra ; \
    tt:start_vid ex:A ; tt:end_vid ex:C ; tt:edge ?x ; tt:network ex:net }";
const ST: &str = "SERVICE <http://w3id.org/tripletrail/st> { [] st:function st:ST_DumpPoints ; \
    st:geom ?part . { SELECT ?x ?geom { ?x geo:asWKT ?geom } } }";
const WINDOW: &str = "SERVICE <http://w3id.org/tripletrail/window> { [] win:orderBy ?x ; \
    win:rowNumber ?n . { SELECT ?x { ?x ex:len ?len } } }";
const PATH: &str = "SERVICE <http://w3id.org/tripletrail/path> { [] path:source ?e ; path:end ?x ; \
    path:predicate ex:to ; path:minLength 1 ; path:maxLength 1 . VALUES ?e { ex:c1 ex:c2 ex:p1 ex:s1 } }";

/// Each service, and what `?x` is on the default graph and on `ex:planned`.
const SERVICES: [(&str, &str, &str); 4] = [
    (ROUTE, "c1 c2", "p1"),
    (NAMED, "c1 c2", "p1"),
    (ST, "c1 c2", "p1"),
    (WINDOW, "c1 c2", "p1"),
];

fn engine() -> Engine {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::TriG, NET.as_bytes()).unwrap();
    e
}

fn names(engine: &Engine, query: &str, options: QueryOptions) -> String {
    let QueryResults::Solutions(solutions) = engine
        .query_with_options(&format!("{PREFIXES}{query}"), options)
        .unwrap_or_else(|e| panic!("{query}: {e}"))
    else {
        panic!("not a SELECT")
    };
    let mut out: Vec<String> = solutions
        .filter_map(|s| s.unwrap().get("x").map(ToString::to_string))
        .map(|x| {
            x.trim_start_matches("<http://example.com/")
                .replace('>', "")
        })
        .collect();
    out.sort();
    out.dedup();
    out.join(" ")
}

fn graph(name: &str) -> NamedNode {
    NamedNode::new(format!("http://example.com/{name}")).unwrap()
}

fn protocol(graphs: &[&str]) -> QueryOptions {
    let mut dataset = QueryDataset::new();
    dataset.set_default_graph(graphs.iter().map(|g| graph(g).into()).collect());
    QueryOptions {
        dataset: Some(dataset),
        ..Default::default()
    }
}

fn readable(graphs: &[&str]) -> QueryOptions {
    QueryOptions {
        readable: Some(ReadableGraphs {
            default_graph: true,
            named: graphs.iter().map(|g| graph(g)).collect(),
        }),
        ..Default::default()
    }
}

#[test]
fn services_read_the_dataset_of_the_query() {
    for union in [false, true] {
        let e = engine();
        e.set_union_default_graph(union);
        // Each twice, in turns: networks are cached apart by dataset.
        for _ in 0..2 {
            for (service, stored, planned) in SERVICES {
                let plain = format!("SELECT ?x {{ {service} }}");
                let from = format!("SELECT ?x FROM ex:planned {{ {service} }}");
                if !union {
                    assert_eq!(
                        names(&e, &plain, QueryOptions::default()),
                        stored,
                        "{plain}"
                    );
                }
                assert_eq!(names(&e, &from, QueryOptions::default()), planned, "{from}");
                assert_eq!(
                    names(&e, &plain, protocol(&["planned"])),
                    planned,
                    "{plain}"
                );
                // The protocol's dataset comes before the query's own.
                let other = format!("SELECT ?x FROM ex:secret {{ {service} }}");
                assert_eq!(
                    names(&e, &other, protocol(&["planned"])),
                    planned,
                    "{other}"
                );
                // The stored default graph by its name.
                let named = format!("SELECT ?x FROM <urn:x-arq:DefaultGraph> {{ {service} }}");
                assert_eq!(
                    names(&e, &named, QueryOptions::default()),
                    stored,
                    "{named}"
                );
            }
        }
        let both = format!("SELECT ?x FROM ex:planned FROM ex:secret {{ {WINDOW} }}");
        assert_eq!(names(&e, &both, QueryOptions::default()), "p1 s1");
        // No default graph: nothing to read, as in the rest of the query.
        let none = format!("SELECT ?x FROM NAMED ex:planned {{ {WINDOW} }}");
        assert_eq!(names(&e, &none, QueryOptions::default()), "");
    }
}

#[test]
fn path_search_reads_the_dataset_of_the_query() {
    for union in [false, true] {
        let e = engine();
        e.set_union_default_graph(union);
        let on = |from: &str, extra: &str| {
            let q = format!(
                "SELECT ?x {from} {{ {} }}",
                PATH.replace("path:maxLength", extra)
            );
            names(&e, &q, QueryOptions::default())
        };
        let max = "path:maxLength";
        assert_eq!(on("", max), "B C");
        assert_eq!(on("FROM ex:planned", max), "C");
        assert_eq!(on("FROM <urn:x-arq:DefaultGraph>", max), "B C");
        let in_planned = "path:graph ex:planned ; path:maxLength";
        assert_eq!(on("", in_planned), "C");
        assert_eq!(on("FROM NAMED ex:planned", in_planned), "C");
        assert_eq!(on("FROM NAMED ex:secret", in_planned), "");
    }
}

#[test]
fn a_caller_reads_no_graph_more_with_from() {
    let e = engine();
    for (service, ..) in SERVICES {
        let mine = readable(&["planned"]);
        for from in ["FROM ex:secret", "FROM NAMED ex:secret"] {
            let q = format!("SELECT ?x {from} {{ {service} }}");
            // The named network is not found: its definition is in the default graph.
            let result = e.query_with_options(&format!("{PREFIXES}{q}"), mine.clone());
            match result {
                Ok(QueryResults::Solutions(s)) => assert_eq!(s.flatten().count(), 0, "{q}"),
                Ok(_) => panic!("not a SELECT"),
                Err(_) => assert_eq!(service, NAMED),
            }
        }
        if service != NAMED {
            let q = format!("SELECT ?x FROM ex:planned FROM ex:secret {{ {service} }}");
            assert_eq!(names(&e, &q, mine), "p1", "{q}");
        }
    }
}

#[test]
fn updates_read_the_graphs_of_each_operation() {
    for union in [false, true] {
        for store in [Engine::new_tripletrail as fn() -> Engine, || {
            Engine::new().unwrap()
        }] {
            let e = store();
            e.load(RdfFormat::TriG, NET.as_bytes()).unwrap();
            e.set_union_default_graph(union);
            let written = |name: &str| {
                let q = format!("SELECT ?x {{ GRAPH ex:{name} {{ ?x a ex:Used }} }}");
                names(&e, &q, QueryOptions::default())
            };
            let run = |update: &str| e.update(&format!("{PREFIXES}{update}"));
            run(&format!(
                "INSERT {{ GRAPH ex:a {{ ?x a ex:Used }} }} USING ex:planned WHERE {{ {ROUTE} }}"
            ))
            .unwrap();
            assert_eq!(written("a"), "p1");
            run(&format!(
                "WITH ex:planned INSERT {{ GRAPH ex:b {{ ?x a ex:Used }} }} WHERE {{ {ROUTE} }}"
            ))
            .unwrap();
            assert_eq!(written("b"), "p1");
            // The start given by the pattern before the SERVICE, read before the update runs.
            let bound = ROUTE.replace("tt:start_vid ex:A", "tt:start_vid ?s");
            run(&format!(
                "INSERT {{ GRAPH ex:c {{ ?x a ex:Used }} }} USING ex:planned \
                 WHERE {{ ?e ex:from ?s {bound} }}"
            ))
            .unwrap();
            assert_eq!(written("c"), "p1");
            let options = UpdateOptions {
                using: Some((vec![graph("planned")], Vec::new())),
                ..Default::default()
            };
            e.update_with_options(
                &format!(
                    "{PREFIXES}INSERT {{ GRAPH ex:d {{ ?x a ex:Used }} }} WHERE {{ {ROUTE} }}"
                ),
                &options,
            )
            .unwrap();
            assert_eq!(written("d"), "p1");
            // Operations that read different graphs.
            let two = run(&format!(
                "INSERT {{ GRAPH ex:e {{ ?x a ex:Used }} }} USING ex:planned WHERE {{ {ROUTE} }} ; \
                 INSERT {{ GRAPH ex:f {{ ?x a ex:Used }} }} USING ex:secret WHERE {{ {ROUTE} }}"
            ));
            if e.store().kind() == "tripletrail" {
                two.unwrap();
                assert_eq!((written("e"), written("f")), ("p1".into(), "s1".into()));
            } else {
                assert!(
                    two.unwrap_err()
                        .to_string()
                        .contains("must read the same graphs")
                );
            }
        }
    }
}

/// The shapes and the data they check: a shape that `ex:p1` meets and `ex:c2` does not.
#[test]
fn shapes_are_checked_in_the_graph_of_the_query() {
    let e = engine();
    e.update(&format!(
        "{PREFIXES}PREFIX sh: <http://www.w3.org/ns/shacl#> INSERT DATA {{ \
         GRAPH ex:planned {{ ex:p2 ex:from ex:A ; ex:to ex:C ; ex:len 1 ; ex:closed true }} \
         GRAPH ex:shapes {{ ex:Open a sh:NodeShape ; sh:targetSubjectsOf ex:from ; \
           sh:property [ sh:path ex:closed ; sh:maxCount 0 ] }} }}"
    ))
    .unwrap();
    let checked = ROUTE.replace("tt:edge ?x", "tt:edge ?x ; tt:shapes ex:shapes");
    let on = |from: &str| {
        e.query(&format!("{PREFIXES}SELECT ?x {from} {{ {checked} }}"))
            .and_then(|r| match r {
                QueryResults::Solutions(s) => Ok(s
                    .filter_map(|s| s.map(|s| s.get("x").map(ToString::to_string)).transpose())
                    .collect::<Result<Vec<_>, _>>()?),
                _ => unreachable!(),
            })
            .map_err(|e| e.to_string())
    };
    assert_eq!(on("FROM ex:planned").unwrap(), ["<http://example.com/p1>"]);
    let several = on("FROM ex:planned FROM ex:secret").unwrap_err();
    assert!(several.contains("tt:data_graph"), "{several}");
}

#[test]
fn explain_reads_the_dataset_of_the_query() {
    let e = engine();
    let rows = |from: &str| {
        let json = e
            .explain(&format!("{PREFIXES}SELECT ?x {from} {{ {ROUTE} }}"))
            .unwrap();
        let at = json.find("\"rows\":").unwrap() + 7;
        json[at..].chars().next().unwrap()
    };
    let (stored, planned) = (rows(""), rows("FROM ex:planned"));
    assert_ne!(stored, planned);
}
