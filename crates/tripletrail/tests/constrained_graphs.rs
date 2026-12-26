//! `tt:constraint` on the functions over a whole network (#2261): each answers as it does for an
//! edge sub-select with the same condition as a `FILTER`.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

/// Two rings joined by a line and a switch, with a dead end behind another switch: `open` as
/// text, as CIM files have it.
fn engine() -> Engine {
    let mut data = String::from("@prefix ex: <http://example.org/> .\n");
    for (i, (a, b, kv, open)) in [
        ("A", "B", "15", ""),
        ("B", "C", "15", ""),
        ("C", "A", "15", "false"),
        ("C", "D", "15", ""),
        ("C", "D", "150", "true"),
        ("D", "E", "0.4", ""),
        ("E", "F", "0.4", ""),
        ("F", "D", "0.4", "true"),
        ("F", "G", "15", "true"),
        ("H", "I", "15", ""),
        ("I", "A", "15", "true"),
    ]
    .iter()
    .enumerate()
    {
        data += &format!(
            "ex:l{i:02} ex:from ex:{a} ; ex:to ex:{b} ; ex:kv \"{kv}\" ; ex:cost {} .\n",
            i % 4 + 1
        );
        if !open.is_empty() {
            data += &format!("ex:l{i:02} ex:open \"{open}\" .\n");
        }
    }
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    e
}

/// The rows of `call`, with `constraint` as `tt:constraint` or as a `FILTER`.
fn rows(e: &Engine, call: &str, columns: &str, constraint: &str, filter: bool) -> Vec<String> {
    let (given, filter) = if filter {
        (String::new(), format!("FILTER({constraint})"))
    } else {
        let text = constraint.replace('"', "\\\"");
        (format!("; tt:constraint \"{text}\""), String::new())
    };
    let outputs: String = columns
        .split(' ')
        .map(|c| format!("; pgr:{c} ?o_{c} "))
        .collect();
    let q = format!(
        "PREFIX ex: <http://example.org/> PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
         PREFIX tt: <http://w3id.org/tripletrail/fn#> PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
         SELECT * WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
           [] tt:function pgr:{call} {given} {outputs} .
           {{ SELECT ?id ?source ?target ?cost (?cost AS ?capacity) ?c_kv ?c_open WHERE {{
              ?id ex:from ?source ; ex:to ?target ; ex:cost ?cost ; ex:kv ?c_kv
              OPTIONAL {{ ?id ex:open ?c_open }} {filter} }} }} }} }}"
    );
    let found = match e.query(&q) {
        Ok(QueryResults::Solutions(found)) => found,
        Ok(_) => panic!("not a SELECT"),
        Err(e) => panic!("{call}: {e}"),
    };
    found
        .map(|r| {
            let r = r.unwrap();
            let mut cells: Vec<String> = r.iter().map(|(v, t)| format!("{v}={t}")).collect();
            cells.sort();
            cells.join(" ")
        })
        .collect()
}

const CLOSED: &str = "COALESCE(?c_open, \"false\") != \"true\"";

#[test]
fn a_constraint_gives_what_the_filter_gives() {
    let e = engine();
    let both = "; pgr:directed false";
    let calls = [
        ("pgr_connectedComponents", "seq component node"),
        ("pgr_connectedComponents", "seq component size"),
        ("pgr_strongComponents", "seq component node"),
        ("pgr_articulationPoints", "seq node"),
        ("pgr_bridges", "seq edge"),
        ("pgr_biconnectedComponents", "seq edge component"),
        ("pgr_kruskal", "seq edge cost agg_cost"),
        ("pgr_prim", "seq edge cost agg_cost"),
        (
            "pgr_kruskalBFS ; pgr:root_vid ex:A",
            "seq node edge agg_cost",
        ),
        (
            "pgr_primDD ; pgr:root_vid ex:A ; pgr:distance 6",
            "seq node edge",
        ),
        (
            "pgr_breadthFirstSearch ; pgr:root_vid ex:A",
            "seq node edge",
        ),
        ("pgr_depthFirstSearch ; pgr:root_vid ex:A", "seq node edge"),
        (
            "pgr_lengauerTarjanDominatorTree ; pgr:root_vid ex:A",
            "seq vid idom",
        ),
        ("pgr_floydWarshall", "start_vid end_vid agg_cost"),
        ("pgr_degree", "node degree"),
        ("pgr_extractVertices", "id in_edges out_edges"),
        ("pgr_makeConnected", "seq start_vid end_vid"),
        ("pgr_maxCardinalityMatch", "seq edge source target"),
        ("pgr_stoerWagner", "seq edge cost"),
        ("pgr_topologicalSort", "seq sorted_v"),
        ("pgr_transitiveClosure", "seq vid target_array"),
        ("pgr_sequentialVertexColoring", "vertex_id color_id"),
        ("pgr_bipartite", "vertex_id color_id"),
        ("pgr_edgeColoring", "edge_id color_id"),
        (
            "pgr_contraction ; pgr:methods 1",
            "type id contracted_vertices",
        ),
        ("pgr_lineGraph", "seq source target"),
        ("pgr_hawickCircuits", "seq node edge"),
        (
            "pgr_edgeDisjointPaths ; pgr:start_vid ex:A ; pgr:end_vid ex:F",
            "seq node edge",
        ),
        (
            "pgr_edmondsKarp ; pgr:start_vid ex:A ; pgr:end_vid ex:D",
            "seq edge flow",
        ),
        (
            "pgr_dijkstra ; pgr:start_vid ex:A ; pgr:end_vid ex:F",
            "seq node edge",
        ),
    ];
    let mut some = 0;
    for constraint in [CLOSED, "xsd:decimal(?c_kv) >= 15", "?c_kv = \"none\""] {
        for (call, columns) in calls {
            for call in [call.to_owned(), format!("{call} {both}")] {
                let filtered = rows(&e, &call, columns, constraint, true);
                assert_eq!(
                    rows(&e, &call, columns, constraint, false),
                    filtered,
                    "{call} with {constraint}"
                );
                some += usize::from(!filtered.is_empty());
            }
        }
    }
    assert!(some > 80, "only {some} calls have rows");
}

#[test]
fn the_constraint_is_kept_with_the_network() {
    let e = engine();
    let bridges = |constraint| rows(&e, "pgr_bridges", "edge", constraint, false);
    let closed = bridges(CLOSED);
    assert_eq!(closed.len(), 4, "{closed:?}");
    // The whole network after it: nothing is left out of the one that is kept.
    assert_eq!(bridges("true").len(), 3, "{:?}", bridges("true"));
    assert_eq!(bridges(CLOSED), closed);
}

#[test]
fn a_function_without_a_network_refuses_a_constraint() {
    let e = engine();
    let q = "PREFIX pgr: <http://w3id.org/tripletrail/pgr#> PREFIX tt: <http://w3id.org/tripletrail/fn#>
        SELECT * { SERVICE <http://w3id.org/tripletrail/pgr> {
          [] tt:function tt:networkInfo ; tt:constraint \"true\" ; tt:edges ?n .
          { SELECT ?id ?source ?target { ?id <http://example.org/from> ?source ; <http://example.org/to> ?target } } } }";
    let error = match e.query(q) {
        Ok(QueryResults::Solutions(mut rows)) => rows.next().unwrap().unwrap_err().to_string(),
        Ok(_) => panic!("not a SELECT"),
        Err(e) => e.to_string(),
    };
    assert!(error.contains("tt:constraint applies to"), "{error}");
}
