//! A `LIMIT` or `OFFSET` in the SPARQL of a shape counts the rows of one focus node, however
//! many focus nodes run together (#1860).

use std::collections::BTreeSet;
use std::fmt::Write;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::{GraphNameRef, NamedNode, Term};
use tripletrail::{Engine, InferOptions};

const PREFIXES: &str = r#"
@prefix ex: <http://example.org/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:p sh:declare [ sh:prefix "ex" ; sh:namespace "http://example.org/"^^xsd:anyURI ] .
"#;

/// More nodes than one batch of the validator; node `i` has the levels `i`, `i + 1`, `i + 2`.
/// Every 100th is a blank node.
const NODES: usize = 5_000;

fn data() -> String {
    let mut ttl = String::from("@prefix ex: <http://example.org/> .\n");
    for i in 0..NODES {
        let node = if i % 100 == 0 { "_:" } else { "ex:" };
        let (a, b) = (i + 1, i + 2);
        writeln!(ttl, "{node}n{i} a ex:N ; ex:level {b}, {i}, {a} .").unwrap();
    }
    ttl
}

fn engines(shapes: &str) -> [Engine; 2] {
    [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()].map(|e| {
        e.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
        let ttl = format!("{PREFIXES}{shapes}");
        let graph = NamedNode::new_unchecked("urn:shapes");
        e.load_into(graph, RdfFormat::Turtle, ttl.as_bytes())
            .unwrap();
        e
    })
}

fn number(t: &Term) -> usize {
    match t {
        Term::Literal(l) => l.value().parse().unwrap(),
        t => panic!("{t}"),
    }
}

/// The values reported on both stores, sorted.
fn values(shapes: &str) -> Vec<usize> {
    let [a, b] = engines(shapes).map(|e| {
        let mut out = Vec::new();
        let shapes = NamedNode::new_unchecked("urn:shapes");
        e.validate_results(&shapes, GraphNameRef::DefaultGraph, &mut |r| {
            out.push(number(r.value.as_ref().unwrap()));
        })
        .unwrap();
        out.sort_unstable();
        out
    });
    assert_eq!(a, b);
    a
}

fn constraint(select: &str) -> String {
    format!(
        "ex:S a sh:NodeShape ; sh:targetClass ex:N ; sh:sparql [ sh:prefixes ex:p ;\n\
         sh:select \"\"\"{select}\"\"\" ] ."
    )
}

#[test]
fn a_constraint_limits_the_rows_of_each_focus_node() {
    let first: Vec<usize> = (0..NODES).collect();
    let second: Vec<usize> = (1..=NODES).collect();
    let q = "SELECT $this ?value WHERE { $this ex:level ?value } ORDER BY ?value";
    assert_eq!(values(&constraint(&format!("{q} LIMIT 1"))), first);
    assert_eq!(
        values(&constraint(&format!("{q} LIMIT 1 OFFSET 1"))),
        second
    );
    let mut last_two: Vec<usize> = (1..=NODES).chain(2..NODES + 2).collect();
    last_two.sort_unstable();
    assert_eq!(values(&constraint(&format!("{q} OFFSET 1"))), last_two);
    assert!(values(&constraint(&format!("{q} LIMIT 0"))).is_empty());
    // `$this` left out of the projection, and rows that are the same but for their level.
    let q = "SELECT DISTINCT ?value WHERE { $this ex:level ?value, ?other } ORDER BY ?value";
    assert_eq!(
        values(&constraint(&format!("{q} LIMIT 1 OFFSET 1"))),
        second
    );
}

#[test]
fn a_sub_select_limits_the_rows_of_each_focus_node() {
    let q = "SELECT $this ?value WHERE { { SELECT $this ?value WHERE { $this ex:level ?value }
        ORDER BY DESC(?value) LIMIT 1 } }";
    let last: Vec<usize> = (2..NODES + 2).collect();
    assert_eq!(values(&constraint(q)), last);
}

#[test]
fn an_ask_validator_limits_the_rows_of_each_value() {
    let shapes = |ask: &str| {
        format!(
            "ex:Below a sh:ConstraintComponent ; sh:parameter [ sh:path ex:below ] ;
             sh:validator [ a sh:SPARQLAskValidator ; sh:prefixes ex:p ; sh:ask \"\"\"{ask}\"\"\" ] .
             ex:S a sh:NodeShape ; sh:targetClass ex:N ;
             sh:property [ sh:path ex:level ; ex:below 5000 ] ."
        )
    };
    let above = [5000, 5000, 5001];
    let ask = "ASK { $this ex:level $value FILTER ($value < $below) }";
    assert_eq!(values(&shapes(ask)), above);
    assert_eq!(values(&shapes(&format!("{ask} LIMIT 1"))), above);
    let ask = "ASK { { SELECT $this $value WHERE { $this ex:level $value } LIMIT 1 }
        FILTER ($value < $below) }";
    assert_eq!(values(&shapes(ask)), above);
}

#[test]
fn a_rule_limits_the_rows_of_each_focus_node() {
    let rule = |construct: &str| {
        format!(
            "ex:S a sh:NodeShape ; sh:targetClass ex:N ; sh:rule [ a sh:SPARQLRule ;
             sh:prefixes ex:p ; sh:construct \"\"\"{construct}\"\"\" ] ."
        )
    };
    let top = "CONSTRUCT { $this ex:top ?v } WHERE { $this ex:level ?v } ORDER BY DESC(?v) LIMIT 1";
    let nested = "CONSTRUCT { $this ex:top ?v } WHERE { { SELECT $this ?v WHERE {
        $this ex:level ?v } ORDER BY DESC(?v) LIMIT 1 } }";
    for construct in [top, nested] {
        for e in engines(&rule(construct)) {
            for in_store in [false, true] {
                let options = InferOptions {
                    in_store,
                    ..InferOptions::default()
                };
                let inferred = e
                    .infer_with(
                        &NamedNode::new_unchecked("urn:shapes"),
                        GraphNameRef::DefaultGraph,
                        None,
                        &options,
                        &|_| {},
                    )
                    .unwrap();
                let tops: Vec<usize> = inferred
                    .iter()
                    .filter(|t| t.predicate.as_str() == "http://example.org/top")
                    .map(|t| number(&t.object))
                    .collect();
                assert_eq!(tops.len(), NODES, "{construct}");
                let distinct: BTreeSet<usize> = tops.into_iter().collect();
                assert!(distinct.into_iter().eq(2..NODES + 2), "{construct}");
            }
        }
    }
}
