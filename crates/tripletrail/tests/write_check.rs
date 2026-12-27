//! Refusing writes that add a violation of the shapes (#1659).

use std::sync::Arc;
use std::time::{Duration, Instant};
use tripletrail::oxigraph::io::{RdfFormat, RdfParser};
use tripletrail::oxigraph::model::{
    Graph, GraphName, GraphNameRef, Literal, NamedNode, Quad, Term, Triple,
};
use tripletrail::oxigraph::sparql::{CancellationToken, QueryResults};
use tripletrail::shacl::Slow;
use tripletrail::store::Dataset;
use tripletrail::{Engine, Error, Replace, WriteRefused, WriteShapes};

const PREFIXES: &str = "PREFIX ex: <http://example.com/>
PREFIX sh: <http://www.w3.org/ns/shacl#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
";

/// A person has a name, and at most one email, which nobody else has.
const SHAPES: &str = "ex:PersonShape a sh:NodeShape ; sh:targetClass ex:Person ;
    sh:property [ sh:path ex:name ; sh:minCount 1 ] ;
    sh:property [ sh:path ex:email ; sh:maxCount 1 ] ;
    sh:uniqueValuesFor ex:email .";

fn graph(turtle: &str) -> Graph {
    RdfParser::from_format(RdfFormat::Turtle)
        .for_slice(format!("{PREFIXES}{turtle}").as_bytes())
        .map(|q| Triple::from(q.unwrap()))
        .collect()
}

fn quads(turtle: &str) -> Vec<Quad> {
    let g = graph(turtle);
    g.iter()
        .map(|t| t.into_owned().in_graph(GraphName::DefaultGraph))
        .collect()
}

fn update(e: &Engine, update: &str) -> Result<(), Error> {
    e.update(&format!("{PREFIXES}{update}"))
}

fn checked(shapes: &str, data: &str) -> Engine {
    let e = Engine::new_tripletrail();
    e.load_quads(quads(data)).unwrap();
    e.check_writes(Some(&graph(shapes))).unwrap();
    e
}

/// The violations a write was refused for, as `focus node: component`, sorted.
fn violations(r: Result<(), Error>) -> Vec<String> {
    let e = r.expect_err("the write is refused");
    let Some(WriteRefused::Violations(found)) = e.write_refused() else {
        panic!("{e}")
    };
    assert_eq!(found.count, found.violations.len());
    let local = |t: &Term| {
        let t = t.to_string();
        let t = t.trim_end_matches('>').rsplit(['/', '#']).next().unwrap();
        t.trim_end_matches("ConstraintComponent").to_owned()
    };
    let mut out: Vec<String> = found
        .violations
        .iter()
        .map(|v| format!("{}: {}", local(&v.focus_node), local(&v.component)))
        .collect();
    out.sort();
    out
}

/// Every quad, sorted.
fn all(e: &Engine) -> Vec<String> {
    let mut out: Vec<String> = e.store().iter().map(|q| q.unwrap().to_string()).collect();
    out.sort();
    out
}

const PEOPLE: &str = r#"ex:a a ex:Person ; ex:name "A" ; ex:email "a@x" .
    ex:b a ex:Person ; ex:name "B" ."#;

#[test]
fn every_way_to_write_is_checked() {
    let e = checked(SHAPES, PEOPLE);
    let before = all(&e);
    let bad = quads("ex:c a ex:Person .");
    let name = quads(r#"ex:a ex:name "A" ."#).remove(0);
    let nt = b"<http://example.com/c> a <http://example.com/Person> .";
    let ways: Vec<(&str, Result<(), Error>)> = vec![
        ("update", update(&e, "INSERT DATA { ex:c a ex:Person }")),
        (
            "delete where",
            update(&e, "DELETE WHERE { ex:a ex:name ?n }"),
        ),
        ("insert", e.insert(&bad[0])),
        ("remove", e.remove(&name)),
        ("write_quads", e.write_quads(Replace::Nothing, bad.clone())),
        (
            "replace a graph",
            e.write_quads(Replace::Graph(GraphNameRef::DefaultGraph), bad.clone()),
        ),
        ("replace all", e.write_quads(Replace::All, bad.clone())),
        (
            "change_quads",
            e.change_quads(bad.iter().map(|q| (true, q.clone()))),
        ),
        ("load", e.load(RdfFormat::Turtle, &nt[..])),
        ("load_quads", e.load_quads(bad.clone())),
        (
            "load_quad_batches",
            e.store()
                .load_quad_batches([bad.clone()])
                .map_err(Error::from),
        ),
        (
            "store insert",
            e.store().insert(&bad[0]).map_err(Error::from),
        ),
        ("store remove", e.store().remove(&name).map_err(Error::from)),
    ];
    for (way, result) in ways {
        let found = violations(result);
        assert_eq!(found.len(), 1, "{way}: {found:?}");
        assert!(found[0].ends_with(": MinCount"), "{way}: {found:?}");
        assert_eq!(all(&e), before, "{way} left something behind");
    }
    // The same ways let a write pass that adds none.
    let good = quads(r#"ex:c a ex:Person ; ex:name "C" ."#);
    e.load_quads(good.clone()).unwrap();
    e.change_quads(good.iter().map(|q| (false, q.clone())))
        .unwrap();
    e.write_quads(Replace::Nothing, good).unwrap();
    // Not checked any more.
    e.check_writes(None).unwrap();
    e.insert(&quads("ex:d a ex:Person .")[0]).unwrap();
}

#[test]
fn a_refusal_names_what_the_write_adds() {
    let e = checked(SHAPES, PEOPLE);
    assert_eq!(
        violations(update(&e, r#"INSERT DATA { ex:b ex:email "a@x" }"#)),
        ["a: UniqueValuesFor", "b: UniqueValuesFor"]
    );
    let err = update(&e, r#"INSERT DATA { ex:a ex:email "a2@x" }"#).unwrap_err();
    let Some(WriteRefused::Violations(found)) = err.write_refused() else {
        panic!("{err}")
    };
    assert_eq!(found.count, 1);
    assert_eq!(
        found.all()[0].path().as_deref(),
        Some("<http://example.com/email>")
    );
    assert!(err.to_string().contains("adds 1 violation of the shapes"));
    // Both changes in one update: only its result counts.
    update(
        &e,
        r#"DELETE DATA { ex:a ex:email "a@x" } ; INSERT DATA { ex:b ex:email "a@x" }"#,
    )
    .unwrap();
}

#[test]
fn old_violations_refuse_nothing() {
    let e = checked(
        SHAPES,
        r#"ex:a a ex:Person ; ex:email "1" , "2" . ex:b a ex:Person ."#,
    );
    // Repaired in two steps, with another write between them.
    update(&e, r#"INSERT DATA { ex:a ex:name "A" }"#).unwrap();
    update(&e, r#"INSERT DATA { ex:c a ex:Person ; ex:name "C" }"#).unwrap();
    update(&e, r#"DELETE DATA { ex:a ex:email "1" }"#).unwrap();
    assert_eq!(
        violations(update(&e, r#"INSERT DATA { ex:a ex:email "3" }"#)),
        ["a: MaxCount"]
    );
}

#[test]
fn a_refused_write_leaves_nothing_on_disk() {
    let dir = tripletrail_testdir::tempdir("write-check");
    let before = {
        let e = Engine::open_tripletrail(dir.path()).unwrap();
        e.load_quads(quads(PEOPLE)).unwrap();
        e.check_writes(Some(&graph(SHAPES))).unwrap();
        update(&e, r#"INSERT DATA { ex:c a ex:Person ; ex:name "C" }"#).unwrap();
        let before = all(&e);
        assert_eq!(
            violations(update(&e, "INSERT DATA { ex:d a ex:Person }")),
            ["d: MinCount"]
        );
        assert_eq!(
            violations(e.load_quads(quads("ex:e a ex:Person ."))),
            ["e: MinCount"]
        );
        before
    };
    let e = Engine::open_tripletrail(dir.path()).unwrap();
    assert_eq!(all(&e), before);
    // The check is not kept with the store.
    assert!(!e.checks_writes());
}

#[test]
fn what_a_follower_applies_is_not_checked() {
    let e = checked(SHAPES, PEOPLE);
    let q = quads("ex:c a ex:Person .").remove(0);
    e.apply_logged([Ok((true, q.clone()))]).unwrap();
    assert!(all(&e).contains(&q.to_string()));
    // Nor what a fork writes.
    let tripletrail::store::Dataset::TripleTrail(store) = e.store() else {
        panic!()
    };
    let d = quads("ex:d a ex:Person .").remove(0);
    store.fork().insert(&d).unwrap();
    assert!(violations(e.insert(&d)) == ["d: MinCount"]);
}

#[test]
fn a_load_is_one_transaction_or_none() {
    let note = |i: usize| {
        Quad::new(
            NamedNode::new_unchecked(format!("http://example.com/n{i}")),
            NamedNode::new_unchecked("http://example.com/note"),
            Literal::from(i as i64),
            GraphName::DefaultGraph,
        )
    };
    for data in ["", PEOPLE] {
        let e = checked(SHAPES, data);
        let before = all(&e);
        let err = e.load_quads((0..100_001).map(note)).unwrap_err();
        assert!(err.to_string().contains("too large to be checked"), "{err}");
        assert_eq!(all(&e), before);
        e.load_quads((0..100_000).map(note)).unwrap();
        assert_eq!(e.store().len().unwrap(), before.len() + 100_000);
    }
}

#[test]
fn a_named_graph_is_checked_only_as_part_of_the_default_graph() {
    let write = "INSERT DATA { GRAPH ex:g { ex:c a ex:Person } }";
    let e = checked(SHAPES, PEOPLE);
    update(&e, write).unwrap();
    // Moved into the default graph, it is.
    assert_eq!(
        violations(update(&e, "MOVE ex:g TO DEFAULT")).first(),
        Some(&"c: MinCount".to_owned())
    );
    let e = checked(SHAPES, PEOPLE);
    e.set_union_default_graph(true);
    assert_eq!(violations(update(&e, write)), ["c: MinCount"]);
    // Its name in another graph is the same data.
    update(
        &e,
        r#"INSERT DATA { GRAPH ex:h { ex:c ex:name "C" } GRAPH ex:g { ex:c a ex:Person } }"#,
    )
    .unwrap();
}

#[test]
fn the_kept_entailment_is_checked_with_the_write() {
    let e = Engine::new_tripletrail();
    e.load_quads(quads(&format!(
        "{PEOPLE} ex:Driver rdfs:subPropertyOf ex:x . ex:drives rdfs:domain ex:Person ."
    )))
    .unwrap();
    e.set_union_default_graph(true);
    let into = NamedNode::new_unchecked("urn:tripletrail:inferred");
    e.set_rdfs_entailment(Some(into)).unwrap();
    e.check_writes(Some(&graph(SHAPES))).unwrap();
    let before = all(&e);
    // Who drives is a person, by the entailment.
    assert_eq!(
        violations(update(&e, "INSERT DATA { ex:c ex:drives ex:car }")),
        ["c: MinCount"]
    );
    assert_eq!(
        violations(e.load_quads(quads("ex:c ex:drives ex:car ."))),
        ["c: MinCount"]
    );
    assert_eq!(all(&e), before);
    e.load_quads(quads(r#"ex:c ex:drives ex:car ; ex:name "C" ."#))
        .unwrap();
}

#[test]
fn queries_of_shapes_read_the_data_with_and_without_the_write() {
    // The function reads the data on its own: `ex:limit` as the write leaves it.
    let shapes = r#"
        ex:prefixes sh:declare [ sh:prefix "ex" ; sh:namespace "http://example.com/"^^xsd:anyURI ] .
        ex:limitOf a sh:SPARQLFunction ; sh:prefixes ex:prefixes ;
            sh:parameter [ sh:path ex:of ; sh:order 1 ] ; sh:returnType xsd:integer ;
            sh:select "SELECT (MAX(?l) AS ?m) WHERE { $of ex:limit ?l }" .
        ex:S a sh:NodeShape ; sh:targetClass ex:Train ; sh:sparql [ sh:prefixes ex:prefixes ;
            sh:select "SELECT $this ?value WHERE { $this ex:speed ?value ; ex:line ?line . FILTER(?value > ex:limitOf(?line)) }" ] ."#;
    let e = checked(
        shapes,
        "ex:l ex:limit 100 . ex:t a ex:Train ; ex:line ex:l ; ex:speed 120 .
        ex:u a ex:Train ; ex:line ex:l ; ex:speed 80 .",
    );
    // A write of only what the function reads.
    assert_eq!(
        violations(update(
            &e,
            "DELETE DATA { ex:l ex:limit 100 } ; INSERT DATA { ex:l ex:limit 70 }"
        )),
        ["u: SPARQL"]
    );
    // `ex:t` was too fast already.
    update(&e, "INSERT DATA { ex:t ex:note 1 }").unwrap();
    assert_eq!(
        violations(update(
            &e,
            "DELETE DATA { ex:u ex:speed 80 } ; INSERT DATA { ex:u ex:speed 110 }"
        )),
        ["u: SPARQL"]
    );
    update(
        &e,
        "DELETE DATA { ex:u ex:speed 80 . ex:l ex:limit 100 } ;
         INSERT DATA { ex:u ex:speed 110 . ex:l ex:limit 115 }",
    )
    .unwrap();
}

#[test]
fn what_rules_infer_is_checked() {
    let shapes = "ex:S a sh:NodeShape ; sh:targetClass ex:Person ;
        sh:rule [ a sh:TripleRule ; sh:subject sh:this ; sh:predicate ex:label ;
            sh:object [ sh:path ex:name ] ] ;
        sh:property [ sh:path ex:label ; sh:minCount 1 ] .";
    let e = checked(shapes, PEOPLE);
    update(&e, r#"INSERT DATA { ex:c a ex:Person ; ex:name "C" }"#).unwrap();
    assert_eq!(
        violations(update(&e, "DELETE WHERE { ex:a ex:name ?n }")),
        ["a: MinCount"]
    );
}

#[test]
fn the_check_follows_the_time_limit_of_the_write() {
    let e = checked(SHAPES, PEOPLE);
    let token = CancellationToken::new();
    let limited = e.with_cancellation_token(token.clone());
    let quad = quads(r#"ex:a ex:email "b" ."#).remove(0);
    token.cancel();
    let started = Instant::now();
    let err = limited.insert(&quad).unwrap_err();
    assert!(
        matches!(err.write_refused(), Some(WriteRefused::Cancelled)),
        "{err}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    // The limit was of that write only.
    assert_eq!(violations(e.insert(&quad)), ["a: MaxCount"]);
}

#[test]
fn a_dataset_closes_while_its_writes_are_checked() {
    let dir = tripletrail_testdir::tempdir("write-check-close");
    for _ in 0..2 {
        let e = Engine::open_tripletrail(dir.path()).unwrap();
        e.check_writes(Some(&graph(SHAPES))).unwrap();
        let clone = e.clone();
        drop(e);
        assert_eq!(
            violations(update(&clone, "INSERT DATA { ex:c a ex:Person }")),
            ["c: MinCount"]
        );
        // The store's lock goes with the last engine, so the next can open it.
    }
    // A store whose engines are gone has nobody left to check its writes.
    let e = checked(SHAPES, PEOPLE);
    let store = e.store().clone();
    drop(e);
    assert!(store.insert(&quads("ex:c ex:note 1 .")[0]).is_err());
    assert!(matches!(
        Engine::from_store(store).query("ASK { ?s ?p ?o }").unwrap(),
        QueryResults::Boolean(true)
    ));
}

/// The shapes of a dataset: a fixed part, which `set` changes, and those the data holds.
#[derive(Default)]
struct Source {
    own: std::sync::Mutex<(u64, Graph)>,
}

impl Source {
    fn set(&self, shapes: &str) {
        let mut own = self.own.lock().unwrap();
        *own = (own.0 + 1, graph(shapes));
    }
}

impl WriteShapes for Source {
    fn version(&self) -> u64 {
        self.own.lock().unwrap().0
    }

    fn shapes(&self, data: &Graph) -> Result<Graph, String> {
        let mut all = self.own.lock().unwrap().1.clone();
        all.extend(data);
        Ok(all)
    }
}

/// An engine with [`PEOPLE`] and the shapes `model` in a graph of its data.
fn with_model(model: &str) -> (Engine, Arc<Source>) {
    let e = Engine::new_tripletrail();
    e.load_quads(quads(PEOPLE)).unwrap();
    update(
        &e,
        &format!("INSERT DATA {{ GRAPH ex:model {{ {model} }} }}"),
    )
    .unwrap();
    let source = Arc::new(Source::default());
    let slow = e.check_writes_with(source.clone()).unwrap();
    assert!(slow.is_empty(), "{slow:?}");
    (e, source)
}

const NAMED: &str = "ex:S a sh:NodeShape ; sh:targetClass ex:Person ; sh:property ex:NameShape .
    ex:NameShape sh:path ex:name ; sh:minCount 1 .";

fn compiled(e: &Engine) -> u64 {
    e.write_check_work().unwrap().1
}

#[test]
fn an_update_is_judged_as_a_whole() {
    let e = checked(SHAPES, PEOPLE);
    // Between its operations `ex:a` has no name.
    update(
        &e,
        r#"DELETE DATA { ex:a ex:name "A" } ; INSERT DATA { ex:a ex:name "A2" }"#,
    )
    .unwrap();
}

#[test]
fn the_check_follows_the_shapes_in_the_data() {
    let (e, _) = with_model(NAMED);
    assert_eq!(
        violations(update(&e, "INSERT DATA { ex:c a ex:Person }")),
        ["c: MinCount"]
    );
    for i in 0..3 {
        update(&e, &format!("INSERT DATA {{ ex:a ex:note {i} }}")).unwrap();
    }
    assert_eq!(compiled(&e), 1, "an ordinary write reads no shapes");

    // The write that changes a shape is judged by the shapes it finds, the next by the new.
    update(
        &e,
        "INSERT DATA { GRAPH ex:model { ex:S sh:property ex:MailShape .
            ex:MailShape sh:path ex:email ; sh:minCount 1 } ex:a ex:email \"a3@x\" }",
    )
    .unwrap();
    assert_eq!(
        violations(update(&e, "DELETE WHERE { ex:a ex:email ?m }")),
        ["a: MinCount"]
    );
    // A property shape that no quad had as its subject before, and a new shape.
    update(
        &e,
        "INSERT DATA { GRAPH ex:model { ex:S sh:property ex:Later } } ;
         INSERT DATA { GRAPH ex:other { ex:T sh:targetClass ex:Car ; sh:nodeKind sh:BlankNode } }",
    )
    .unwrap();
    assert_eq!(
        violations(update(&e, "INSERT DATA { ex:car a ex:Car }")),
        ["car: NodeKind"]
    );
    // Without them, nothing is refused.
    update(&e, "DROP GRAPH ex:model ; DROP GRAPH ex:other").unwrap();
    update(&e, "INSERT DATA { ex:c a ex:Person , ex:Car }").unwrap();
}

#[test]
fn a_write_that_breaks_the_shapes_in_the_data_is_refused() {
    let (e, _) = with_model(NAMED);
    let before = all(&e);
    let refused = update(
        &e,
        "INSERT DATA { GRAPH ex:model { ex:NameShape sh:minCount \"many\" } }",
    )
    .unwrap_err();
    assert!(
        matches!(refused.write_refused(), Some(WriteRefused::Shapes(_))),
        "{refused}"
    );
    assert_eq!(all(&e), before);
    assert_eq!(
        violations(update(&e, "INSERT DATA { ex:c a ex:Person }")),
        ["c: MinCount"]
    );
    // Nor can the check start with such shapes.
    e.check_writes(None).unwrap();
    update(
        &e,
        "INSERT DATA { GRAPH ex:model { ex:NameShape sh:minCount \"many\" } }",
    )
    .unwrap();
    assert!(e.check_writes_with(Arc::new(Source::default())).is_err());
    assert!(!e.checks_writes());
    update(&e, "INSERT DATA { ex:c a ex:Person }").unwrap();
    // A dataset that opens with them takes no write until they are repaired.
    e.check_writes_from_now(Arc::new(Source::default()))
        .unwrap();
    let refused = update(&e, "INSERT DATA { ex:a ex:note 1 }").unwrap_err();
    assert!(
        matches!(refused.write_refused(), Some(WriteRefused::Failed(_))),
        "{refused}"
    );
}

#[test]
fn the_check_follows_the_shapes_outside_the_data() {
    let (e, source) = with_model(NAMED);
    source.set("ex:Own sh:targetClass ex:Car ; sh:nodeKind sh:BlankNode .");
    assert_eq!(
        violations(update(&e, "INSERT DATA { ex:car a ex:Car }")),
        ["car: NodeKind"]
    );
    source.set("");
    update(&e, "INSERT DATA { ex:car a ex:Car }").unwrap();
}

#[test]
fn shapes_that_a_leader_wrote_are_noticed() {
    let (e, _) = with_model(NAMED);
    update(&e, "INSERT DATA { ex:a ex:note 1 }").unwrap();
    let Dataset::TripleTrail(store) = e.store() else {
        unreachable!()
    };
    let quad = Quad::new(
        NamedNode::new_unchecked("http://example.com/NameShape"),
        NamedNode::new_unchecked("http://www.w3.org/ns/shacl#deactivated"),
        Literal::from(true),
        NamedNode::new_unchecked("http://example.com/model"),
    );
    store
        .transaction_from_leader(|t| {
            t.insert(&quad);
            Ok::<_, tripletrail::store::StoreError>(())
        })
        .unwrap();
    update(&e, "INSERT DATA { ex:c a ex:Person }").unwrap();
}

#[test]
fn rules_run_only_for_a_write_that_needs_them() {
    let shapes = "ex:S a sh:NodeShape ; sh:targetClass ex:Person ;
        sh:rule [ a sh:TripleRule ; sh:subject sh:this ; sh:predicate ex:label ;
            sh:object [ sh:path ex:name ] ] ;
        sh:property [ sh:path ex:label ; sh:minCount 1 ; sh:maxCount 1 ] ;
        sh:property [ sh:path ex:email ; sh:maxCount 1 ] .";
    let e = checked(shapes, PEOPLE);
    let runs = |e: &Engine| e.write_check_work().unwrap().0;
    // No shape and no rule reads the predicate.
    update(&e, "INSERT DATA { ex:a ex:note 1 }").unwrap();
    assert_eq!(runs(&e), 0);
    // A shape does.
    assert_eq!(
        violations(update(&e, r#"INSERT DATA { ex:a ex:email "second" }"#)),
        ["a: MaxCount"]
    );
    assert_eq!(runs(&e), 1);
    // A rule does.
    assert_eq!(
        violations(update(&e, "DELETE WHERE { ex:a ex:name ?n }")),
        ["a: MinCount"]
    );
    assert_eq!(runs(&e), 3);
    // What a rule infers already, written as data: the same one label, before and after.
    update(&e, r#"INSERT DATA { ex:a ex:label "A" }"#).unwrap();
    update(&e, r#"DELETE DATA { ex:a ex:label "A" }"#).unwrap();
    assert_eq!(runs(&e), 5);
    assert_eq!(
        violations(update(&e, r#"INSERT DATA { ex:a ex:label "B" }"#)),
        ["a: MaxCount"]
    );
}

#[test]
fn the_shapes_that_make_writes_slow_are_named() {
    let e = Engine::new_tripletrail();
    let source = Source::default();
    source.set(
        r#"ex:Plain a sh:NodeShape ; sh:targetClass ex:Person .
        ex:Query a sh:NodeShape ; sh:targetClass ex:Person ;
            sh:sparql [ sh:select "SELECT $this WHERE { $this <urn:p> 1 }" ] .
        ex:Rule a sh:NodeShape ; sh:targetClass ex:Person ;
            sh:rule [ a sh:TripleRule ; sh:subject sh:this ; sh:predicate ex:p ; sh:object 1 ] ."#,
    );
    let iri = |s: &str| NamedNode::new_unchecked(format!("http://example.com/{s}"));
    assert_eq!(
        e.check_writes_with(Arc::new(source)).unwrap(),
        [(iri("Query"), Slow::Sparql), (iri("Rule"), Slow::Rules)]
    );
}

/// What a reader of some graphs sees of a refusal.
#[test]
fn a_refusal_shows_only_what_the_write_names() {
    let e = checked(SHAPES, PEOPLE);
    let refused = |text: &str| {
        let err = update(&e, text).unwrap_err();
        let Some(WriteRefused::Violations(found)) = err.write_refused() else {
            panic!("{err}")
        };
        assert!(!err.to_string().contains("example.com/a"), "{err}");
        found.clone()
    };
    let seen = |found: &tripletrail::AddedViolations, reads: bool| -> Vec<String> {
        let mut out: Vec<String> = found
            .seen_by(&|_| reads)
            .iter()
            .map(|v| v.focus_node.map_or("-".to_owned(), Term::to_string))
            .collect();
        out.sort();
        out
    };
    // `ex:a` has the email already: who writes did not name it.
    let found = refused(r#"INSERT DATA { ex:b ex:email "a@x" }"#);
    assert_eq!(seen(&found, false), ["-", "<http://example.com/b>"]);
    // The report leaves it out too.
    let mut triples = Vec::new();
    found.report(&found.seen_by(&|_| false), &mut |t| triples.push(t));
    let text: String = triples.iter().map(|t| format!("{t}\n")).collect();
    assert!(text.contains("example.com/b>"), "{text}");
    assert!(!text.contains("example.com/a>"), "{text}");
    assert_eq!(text.matches("#sourceConstraintComponent>").count(), 2);
    // What a write removes says something only to who reads the graph.
    let found = refused("DELETE WHERE { ?s ex:name ?n }");
    assert_eq!(seen(&found, false), ["-", "-"]);
    assert_eq!(
        seen(&found, true),
        ["<http://example.com/a>", "<http://example.com/b>"]
    );
}

#[test]
fn a_refusal_names_the_node_that_was_judged() {
    let e = checked(
        "ex:S a sh:NodeShape ; sh:targetClass ex:Person ;
            sh:property [ sh:path ex:car ; sh:property [ sh:path ex:plate ; sh:minCount 1 ] ] .",
        "ex:a a ex:Person . ex:car1 a ex:Car .",
    );
    let err = update(&e, "INSERT DATA { ex:a ex:car ex:car1 }").unwrap_err();
    let Some(WriteRefused::Violations(found)) = err.write_refused() else {
        panic!("{err}")
    };
    let v = &found.violations[0];
    assert!(v.focus_node.to_string().ends_with("car1>"), "{v:?}");
    assert!(
        v.judged_node.as_ref().unwrap().to_string().ends_with("/a>"),
        "{v:?}"
    );
}

/// A shape that refers to itself (#2559): links that close a circle are no violation, and a
/// write is refused for the nodes that lead to what it breaks.
#[test]
fn shapes_that_refer_to_themselves() {
    let shapes = "ex:Person a sh:NodeShape ; sh:targetClass ex:Person ;
        sh:property [ sh:path ex:name ; sh:minCount 1 ] ;
        sh:property [ sh:path ex:knows ; sh:node ex:Person ] .";
    let data = "ex:a a ex:Person ; ex:name \"A\" ; ex:knows ex:b .
        ex:b a ex:Person ; ex:name \"B\" ; ex:knows ex:c .
        ex:c a ex:Person ; ex:name \"C\" .";
    let e = checked(shapes, data);
    update(&e, "INSERT DATA { ex:c ex:knows ex:a }").unwrap();
    let found = violations(update(&e, "DELETE DATA { ex:c ex:name \"C\" }"));
    assert_eq!(found, ["a: Node", "b: Node", "c: MinCount", "c: Node"]);
}
