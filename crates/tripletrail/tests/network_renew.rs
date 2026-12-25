//! A write that touches some edges of a cached network replaces those edges (#1732): after any
//! writes the network has the rows of one built from nothing.

use oxigraph::model::{BlankNode, GraphName, Literal, NamedNode, Quad, Term};
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use spargebra::algebra::GraphPattern;
use tripletrail::Engine;
use tripletrail::pgr::{Network, Renewed, predicates_read};

const EDGES: u64 = 24;

/// Numbers that are the same in every run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }
}

fn ex(name: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("http://example.com/{name}"))
}

/// Edge `i`: some are blank nodes.
fn edge(i: u64) -> oxigraph::model::NamedOrBlankNode {
    if i % 5 == 4 {
        BlankNode::new_unchecked(format!("e{i}")).into()
    } else {
        ex(&format!("e{i}")).into()
    }
}

/// A quad that some edge query reads, from few enough values that writes often meet.
fn quad(dice: &mut Dice) -> Quad {
    let e = edge(dice.below(EDGES));
    let node = |dice: &mut Dice| Term::from(ex(&format!("n{}", dice.below(8))));
    let class = |dice: &mut Dice| ex(&format!("c{}", dice.below(4)));
    let number = |dice: &mut Dice| Term::from(Literal::from(dice.below(4) as i64));
    let (s, p, o): (oxigraph::model::NamedOrBlankNode, _, Term) = match dice.below(12) {
        0 => (e, "from", node(dice)),
        1 => (e, "to", node(dice)),
        2 | 3 => (e, "len", number(dice)),
        4 => (e, "speed", number(dice)),
        5 => (e, "class", class(dice).into()),
        6 => (class(dice).into(), "factor", number(dice)),
        7 => (
            class(dice).into(),
            "closed",
            Literal::from(dice.below(2) == 0).into(),
        ),
        8 => (e, "part", Term::from(edge(dice.below(EDGES)))),
        9 => (e, "nr", number(dice)),
        10 => (ex("all").into(), "scale", number(dice)),
        _ => (e, "note", number(dice)),
    };
    let graph = if dice.below(4) == 0 {
        ex(&format!("g{}", dice.below(2))).into()
    } else {
        GraphName::DefaultGraph
    };
    Quad::new(s, ex(p), o, graph)
}

fn pattern(query: &str) -> GraphPattern {
    let query = format!("PREFIX ex: <http://example.com/> {query}");
    match spargebra::SparqlParser::new().parse_query(&query).unwrap() {
        spargebra::Query::Select { pattern, .. } => pattern,
        _ => panic!("not a SELECT"),
    }
}

/// The rows of a network as text, sorted.
fn rows(n: &Network) -> Vec<String> {
    let g = &n.graph;
    let mut used = vec![false; g.vertices.len()];
    let mut rows: Vec<String> = g
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            used[r.source as usize] = true;
            used[r.target as usize] = true;
            format!(
                "{} {} {} {} {:?} {:?} {:?} {:?}",
                g.edges[r.id as usize],
                g.vertices[r.source as usize],
                g.vertices[r.target as usize],
                r.cost,
                r.reverse_cost,
                n.capacities.as_ref().map(|c| c[i]),
                n.geoms.as_ref().map(|x| &x[i]),
                n.extras.as_ref().map(|x| x.row(i)),
            )
        })
        .collect();
    rows.sort();
    assert!(used.iter().all(|u| *u), "a vertex of no row");
    assert_eq!(g.vertices.len(), g.graph.num_vertices());
    for (i, v) in g.vertices.iter().enumerate() {
        assert_eq!(g.vertex_id(v), Some(i as u32));
    }
    rows.push(format!(
        "{} arcs, {} edges",
        g.graph.num_arcs(),
        g.edges.len()
    ));
    rows
}

/// Edge queries, each with whether its edges can be followed from the data.
const QUERIES: &[(&str, bool)] = &[
    ("SELECT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target ; ex:len ?cost }", true),
    ("SELECT ?id ?source ?target ?cost ?geom ?c_n { ?id ex:from ?source ; ex:to ?target ; ex:len ?cost
        OPTIONAL { ?id ex:note ?c_n } OPTIONAL { ?id ex:nr ?geom } }", true),
    // A cost two links away, and one that is not there for every edge.
    ("SELECT ?id ?source ?target (?l * COALESCE(?f, 1) AS ?cost) { ?id ex:from ?source ; ex:to ?target ; ex:len ?l ;
        ex:class ?c OPTIONAL { ?c ex:factor ?f } }", true),
    ("SELECT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target ; ex:len ?cost
        MINUS { ?id ex:class ?c . ?c ex:closed true } }", true),
    ("SELECT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target ; ex:len ?cost
        FILTER NOT EXISTS { ?id ex:part ?p . ?p ex:class ?c . ?c ex:closed true } }", true),
    ("SELECT ?id ?source ?target (IF(EXISTS { ?id ex:class/ex:closed true }, 9, ?l) AS ?cost)
        { ?id ex:from ?source ; ex:to ?target ; ex:len ?l }", true),
    ("SELECT ?id ?source ?target ?cost { { ?id ex:from ?source ; ex:to ?target ; ex:len ?cost }
        UNION { ?id ex:to ?source ; ex:from ?target ; ex:speed ?cost } }", true),
    ("SELECT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target .
        { ?id ex:len ?cost } UNION { ?id ex:class ?c . ?c ex:factor ?cost } }", true),
    ("SELECT DISTINCT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target ; ex:len|ex:speed|^ex:part ?cost
        FILTER(isNumeric(?cost)) } ORDER BY ?id", true),
    ("SELECT (?e AS ?id) ?source ?target ?cost { ?e ex:from ?source ; ex:to ?target ; ex:part/ex:len ?cost }", true),
    // The id is a value of the edge.
    ("SELECT ?id ?source ?target ?cost { ?e ex:nr ?id ; ex:from ?source ; ex:to ?target ; ex:len ?cost }", true),
    ("SELECT ?id ?source ?target ?cost { GRAPH ?g { ?id ex:len ?cost } ?id ex:from ?source ; ex:to ?target }", true),
    ("SELECT ?id ?source ?target ?cost { GRAPH ex:g0 { ?id ex:len ?cost } ?id ex:from ?source ; ex:to ?target }", true),
    // The OPTIONAL's variable is joined afterwards: its first value takes rows away from edges
    // that have nothing to do with it.
    ("SELECT ?id ?source ?target ?cost { ?p ex:class ?c OPTIONAL { ?c ex:factor ?cost } ?id ex:len ?cost ;
        ex:from ?source ; ex:to ?target }", true),
    ("SELECT ?id ?source ?target ?cost { ?p ex:part ?q MINUS { ?p ex:nr ?cost ; ex:class ?c } ?id ex:len ?cost ;
        ex:from ?source ; ex:to ?target }", true),
    ("SELECT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target ; ex:len ?cost
        OPTIONAL { ?id ex:part ?p OPTIONAL { ?p ex:speed ?v } } OPTIONAL { ?x ex:nr ?v ; ex:note ?w } }", true),
    // Every edge depends on one value.
    ("SELECT ?id ?source ?target (?l * ?s AS ?cost) { ?id ex:from ?source ; ex:to ?target ; ex:len ?l .
        ex:all ex:scale ?s }", true),
    // Built from nothing each time.
    ("SELECT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target ; ex:part+/ex:len ?cost }", false),
    ("SELECT ?id ?source ?target (MIN(?l) AS ?cost) { ?id ex:from ?source ; ex:to ?target ; ex:len ?l }
        GROUP BY ?id ?source ?target", false),
    ("SELECT ?id ?source ?target ?cost { ?e ex:from ?source ; ex:to ?target ; ex:len ?cost BIND(STR(?e) AS ?id) }", false),
    ("SELECT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target ; ex:len ?cost } LIMIT 5", false),
];

#[test]
fn a_renewed_network_is_as_one_built_from_nothing() {
    let rounds = std::env::var("TRIPLETRAIL_RENEW_ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(150);
    let seed = std::env::var("TRIPLETRAIL_RENEW_SEED")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0x9e37_79b9_7f4a_7c15);
    let mut dice = Dice(seed);
    let engine = Engine::new_tripletrail();
    for _ in 0..150 {
        engine.insert(&quad(&mut dice)).unwrap();
    }
    let patterns: Vec<GraphPattern> = QUERIES.iter().map(|(q, _)| pattern(q)).collect();
    let mut renewed = vec![0; QUERIES.len()];
    for round in 0..rounds {
        let mut writes = Vec::new();
        for _ in 0..=dice.below(4) {
            // One quad, or a transaction of several.
            let quads: Vec<(bool, Quad)> = (0..=dice.below(3))
                .map(|_| (dice.below(2) == 0, quad(&mut dice)))
                .collect();
            engine.change_quads(quads.clone()).unwrap();
            writes.push(quads);
        }
        for (i, pattern) in patterns.iter().enumerate() {
            let fresh =
                Network::build(engine.store(), &SparqlEvaluator::new, pattern, true).unwrap();
            let (network, _) = engine
                .networks()
                .get_or_build(
                    i.to_string(),
                    true,
                    predicates_read(pattern),
                    false,
                    |old| {
                        if let Some(new) = old.and_then(|old| {
                            old.renew(
                                engine.store(),
                                None,
                                &SparqlEvaluator::new,
                                pattern,
                                true,
                                "",
                            )
                        }) {
                            renewed[i] += 1;
                            return Ok(new);
                        }
                        Network::build(engine.store(), &SparqlEvaluator::new, pattern, true)
                            .map(|n| Renewed::Changed(Box::new(n)))
                    },
                )
                .unwrap();
            assert_eq!(
                rows(&network),
                rows(&fresh),
                "seed {seed}, round {round}, {}\nafter {writes:#?}",
                QUERIES[i].0
            );
        }
    }
    for ((query, can), n) in QUERIES.iter().zip(&renewed) {
        assert_eq!(
            *can,
            *n > rounds / 10,
            "renewed {n} times in {rounds}: {query}"
        );
    }
}

const ROUTE: &str = r#"PREFIX ex: <http://example.com/> PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
    PREFIX tt: <http://w3id.org/tripletrail/fn#>
    SELECT ?agg { SERVICE <http://w3id.org/tripletrail/pgr> { [] tt:function pgr:pgr_dijkstraCost ;
      pgr:start_vid ex:n0 ; pgr:end_vid ex:n9 ; tt:engine "ENGINE" ; pgr:agg_cost ?agg .
      { SELECT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target ; ex:len ?cost } } } }"#;

fn route(engine: &Engine, contracted: bool) -> Option<f64> {
    let query = ROUTE.replace("ENGINE", if contracted { "ch" } else { "dijkstra" });
    let QueryResults::Solutions(mut s) = engine.query(&query).unwrap() else {
        panic!("not a SELECT")
    };
    let row = s.next()?.unwrap();
    let Some(Term::Literal(l)) = row.get("agg") else {
        panic!("not a number")
    };
    Some(l.value().parse().unwrap())
}

/// Through the SERVICE, with and without the contraction hierarchy, in memory and with the
/// networks kept on disk: a changed cost, a closed road, a new one.
#[test]
fn routes_follow_the_writes() {
    let dir = std::env::temp_dir().join(format!("tt-renew-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for contracted in [false, true] {
        for on_disk in [false, true] {
            let place = dir.join(contracted.to_string());
            let open = || {
                if on_disk {
                    Engine::open_tripletrail(&place).unwrap()
                } else {
                    Engine::new_tripletrail()
                }
            };
            let engine = open();
            let update = |u: &str| {
                engine
                    .update(&format!("PREFIX ex: <http://example.com/> {u}"))
                    .unwrap()
            };
            let mut data = String::from("INSERT DATA {");
            for i in 0..9 {
                data += &format!("ex:e{i} ex:from ex:n{i} ; ex:to ex:n{} ; ex:len 1 .", i + 1);
            }
            update(&(data + "}"));
            assert_eq!(route(&engine, contracted), Some(9.0));
            assert_eq!(engine.last_routing_stats().build.renewed, None);
            update("DELETE DATA { ex:e3 ex:len 1 } ; INSERT DATA { ex:e3 ex:len 5 }");
            assert_eq!(route(&engine, contracted), Some(13.0));
            assert_eq!(engine.last_routing_stats().build.renewed, Some(1));
            // A road that skips two, then the closing of another.
            update("INSERT DATA { ex:new ex:from ex:n2 ; ex:to ex:n5 ; ex:len 2 }");
            assert_eq!(route(&engine, contracted), Some(8.0));
            assert_eq!(engine.last_routing_stats().build.renewed, Some(1));
            update("DELETE DATA { ex:e7 ex:len 1 }");
            assert_eq!(route(&engine, contracted), None);
            update("INSERT DATA { ex:e7 ex:len 4 }");
            assert_eq!(route(&engine, contracted), Some(11.0));
            assert!(engine.last_routing_stats().build.renewed.is_some());
            // An edge without a cost that is a number is the error it always was.
            update("INSERT DATA { ex:e7 ex:len \"far\" }");
            assert!(
                engine.query(&ROUTE.replace("ENGINE", "dijkstra")).is_err() || {
                    let QueryResults::Solutions(mut s) =
                        engine.query(&ROUTE.replace("ENGINE", "dijkstra")).unwrap()
                    else {
                        panic!("not a SELECT")
                    };
                    s.any(|r| r.is_err())
                }
            );
            update("DELETE DATA { ex:e7 ex:len \"far\" }");
            assert_eq!(route(&engine, contracted), Some(11.0));
            drop(engine);
            if on_disk {
                assert_eq!(route(&open(), contracted), Some(11.0));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
