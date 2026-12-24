//! SPARQL-based constraints run on the store's own engine (#1706) and give the report the
//! validator's own evaluator gives: the same random data and shapes in TripleTrail's store and
//! in Oxigraph's, whose constraints always run on the evaluator, in the default graph and in a
//! named one beside a graph with other data.

use std::fmt::Write;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::{GraphNameRef, NamedNode, Term};

const SHAPES: &str = r#"
@prefix ex: <http://example.org/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:p sh:declare [ sh:prefix "ex" ; sh:namespace "http://example.org/"^^xsd:anyURI ] .

ex:Joins a sh:NodeShape ; sh:targetClass ex:Node ; sh:sparql [ sh:prefixes ex:p ; sh:select """
    SELECT DISTINCT $this ?value WHERE {
      { ?a ex:from $this ; ex:to ?m } UNION { ?a ex:to $this ; ex:from ?m }
      { ?b ex:from ?m ; ex:to ?value } UNION { ?b ex:to ?m ; ex:from ?value }
      FILTER (STR($this) < STR(?value))
      FILTER EXISTS { ?c ex:from $this ; ex:to ?value } }""" ] .
ex:Optional a sh:NodeShape ; sh:targetClass ex:Node ; sh:sparql [ sh:prefixes ex:p ;
    sh:message "level {?l} of {$this}" ; sh:select """
    SELECT $this (?l AS ?value) ?l WHERE {
      $this a ex:Node . OPTIONAL { $this ex:level ?l } FILTER (!BOUND(?l) || ?l > 7) }""" ] .
ex:Counted a sh:NodeShape ; sh:targetClass ex:Node ; sh:sparql [ sh:prefixes ex:p ; sh:select """
    SELECT $this (COUNT(?e) AS ?value) WHERE { ?e ex:from $this } GROUP BY $this
    HAVING (COUNT(?e) > 2)""" ] .
ex:SubSelect a sh:NodeShape ; sh:targetClass ex:Node ; sh:sparql [ sh:prefixes ex:p ; sh:select """
    SELECT $this ?value WHERE {
      { SELECT $this (MAX(?x) AS ?value) WHERE { ?e ex:from $this ; ex:to/ex:level ?x }
        GROUP BY $this } FILTER (?value > 6) }""" ] .
ex:Missing a sh:NodeShape ; sh:targetClass ex:Node ; sh:sparql [ sh:prefixes ex:p ; sh:select """
    SELECT $this WHERE { FILTER NOT EXISTS { $this ^ex:from/ex:to ?next }
      FILTER NOT EXISTS { $this ex:level 3 } }""" ] .
ex:Path a sh:NodeShape ; sh:targetClass ex:Node ;
    sh:property [ sh:path ex:level ; sh:sparql [ sh:prefixes ex:p ; sh:select """
    SELECT $this ?value WHERE { $this $PATH ?value . FILTER (?value = 5) }""" ] ] .
ex:First a sh:NodeShape ; sh:targetClass ex:Few ; sh:sparql [ sh:prefixes ex:p ; sh:select """
    SELECT $this ?value WHERE { $this ex:level ?value } ORDER BY ?value LIMIT 1""" ] .

ex:Below a sh:ConstraintComponent ; sh:parameter [ sh:path ex:below ] ;
    sh:validator [ a sh:SPARQLAskValidator ; sh:prefixes ex:p ;
        sh:ask "ASK { FILTER ($value < $below) }" ] .
ex:AskShape a sh:NodeShape ; sh:targetClass ex:Node ;
    sh:property [ sh:path ex:level ; ex:below 8 ] .
"#;

/// Edges between nodes, a few of them blank, with levels that some lack.
fn data(mut seed: u64, nodes: u64) -> String {
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let name = |i: u64| {
        if i.is_multiple_of(9) {
            format!("_:n{i}")
        } else {
            format!("ex:n{i}")
        }
    };
    let mut ttl = String::from("@prefix ex: <http://example.org/> .\n");
    for i in 0..nodes {
        writeln!(ttl, "{} a ex:Node .", name(i)).unwrap();
        // The one focus node of the constraint with a `LIMIT`: among several, a tie between
        // them would leave open which one is reported.
        if i == 1 {
            writeln!(ttl, "{} a ex:Few ; ex:level 9 .", name(i)).unwrap();
        }
        for _ in 0..next(3) {
            writeln!(ttl, "{} ex:level {} .", name(i), next(10)).unwrap();
        }
    }
    for e in 0..nodes * 3 / 2 {
        let (a, b) = (name(next(nodes)), name(next(nodes)));
        writeln!(ttl, "ex:e{e} ex:from {a} ; ex:to {b} .").unwrap();
    }
    ttl
}

/// The results, in one order, with every blank node written alike.
fn report(e: &Engine, graph: GraphNameRef<'_>) -> Vec<String> {
    let term = |t: &Term| match t {
        Term::BlankNode(_) => "_:".to_owned(),
        t => t.to_string(),
    };
    let mut out = Vec::new();
    e.validate_results(&NamedNode::new_unchecked("urn:shapes"), graph, &mut |r| {
        let messages: Vec<String> = r
            .messages
            .iter()
            .map(|m| match m {
                Term::Literal(l) if l.value().contains("_:") => "of a blank node".to_owned(),
                m => m.to_string(),
            })
            .collect();
        out.push(format!(
            "{} {} {:?} {messages:?}",
            r.source_shape_iri,
            term(&r.focus_node),
            r.value.as_ref().map(term),
        ));
    })
    .unwrap();
    out.sort();
    out
}

#[test]
fn constraints_on_the_engine_report_as_on_the_evaluator() {
    let named = NamedNode::new_unchecked("urn:data");
    for seed in 1..=12u64 {
        let (one, other) = (data(seed * 7919, 20 + seed * 15), data(seed * 104_729, 60));
        let load = |e: Engine| {
            e.load(RdfFormat::Turtle, one.as_bytes()).unwrap();
            e.load_into(named.clone(), RdfFormat::Turtle, other.as_bytes())
                .unwrap();
            e.load_into(
                NamedNode::new_unchecked("urn:shapes"),
                RdfFormat::Turtle,
                SHAPES.as_bytes(),
            )
            .unwrap();
            e
        };
        let ours = load(Engine::new_tripletrail());
        let evaluator = load(Engine::new_oxigraph().unwrap());
        for graph in [GraphNameRef::DefaultGraph, named.as_ref().into()] {
            let (a, b) = (report(&ours, graph), report(&evaluator, graph));
            for shape in [
                "Joins",
                "Optional",
                "Counted",
                "SubSelect",
                "Missing",
                "First",
            ] {
                let of = format!("<http://example.org/{shape}>");
                assert!(
                    shape == "Joins" || b.iter().any(|r| r.starts_with(&of)),
                    "seed {seed}, {graph}: {shape} finds nothing"
                );
            }
            assert_eq!(a, b, "seed {seed}, {graph}");
        }
    }
}

/// More focus nodes than one batch of the evaluator, with blank nodes among them.
#[test]
fn many_focus_nodes_report_the_same() {
    let turtle = data(42, 9_000);
    let load = |e: Engine| {
        e.load(RdfFormat::Turtle, turtle.as_bytes()).unwrap();
        e.load_into(
            NamedNode::new_unchecked("urn:shapes"),
            RdfFormat::Turtle,
            SHAPES.as_bytes(),
        )
        .unwrap();
        report(&e, GraphNameRef::DefaultGraph)
    };
    let ours = load(Engine::new_tripletrail());
    assert!(ours.len() > 5_000);
    assert_eq!(ours, load(Engine::new_oxigraph().unwrap()));
}

/// A write while a validation runs changes nothing in its report: it reads one snapshot, also
/// for the constraints that have not run yet.
#[test]
fn a_write_during_a_validation_is_not_seen() {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, data(7, 200).as_bytes()).unwrap();
    let shapes = NamedNode::new_unchecked("urn:shapes");
    e.load_into(shapes.clone(), RdfFormat::Turtle, SHAPES.as_bytes())
        .unwrap();
    let count = |write: bool| {
        let mut results = 0;
        e.validate_results(&shapes, GraphNameRef::DefaultGraph, &mut |_| {
            results += 1;
            if write && results == 1 {
                e.update("DELETE WHERE { ?s ?p ?o }").unwrap();
            }
        })
        .unwrap();
        results
    };
    let before = count(false);
    assert!(before > 100);
    assert_eq!(count(true), before);
    assert_eq!(count(false), 0);
}
