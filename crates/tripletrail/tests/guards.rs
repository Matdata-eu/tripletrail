//! Mistakes in an application that uses the library are errors: a write from inside a transaction
//! of the same store does not wait for itself (#2236), and validation against a graph that is
//! not there does not say that the data conforms (#2240).

use oxigraph::io::RdfFormat;
use oxigraph::model::{GraphName, GraphNameRef, NamedNode, Quad};
use oxigraph::sparql::QueryResults;
use std::time::Duration;
use tripletrail::store::{Dataset, StoreError};
use tripletrail::{Engine, Error};

fn iri(s: &str) -> NamedNode {
    NamedNode::new(s).unwrap()
}

fn quad(n: usize) -> Quad {
    Quad::new(
        iri(&format!("urn:s{n}")),
        iri("urn:p"),
        iri("urn:o"),
        GraphName::DefaultGraph,
    )
}

/// Whether a query finds [`quad`] `n`.
fn has(engine: &Engine, n: usize) -> bool {
    match engine.query(&format!("ASK {{ <urn:s{n}> <urn:p> <urn:o> }}")) {
        Ok(QueryResults::Boolean(there)) => there,
        _ => panic!("no answer"),
    }
}

/// `f` on a thread of its own: a write that waits for itself fails the test rather than hang it.
fn in_time(f: impl FnOnce() + Send + 'static) {
    let (done, wait) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        f();
        done.send(()).unwrap();
    });
    if wait.recv_timeout(Duration::from_secs(60)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    {
        panic!("a write inside a transaction still waits after a minute");
    }
    thread.join().unwrap();
}

#[test]
fn a_write_inside_a_transaction_of_the_same_store_is_an_error() {
    let dir = tripletrail_testdir::tempdir("guards-transaction");
    for engine in [
        Engine::new_tripletrail(),
        Engine::open_tripletrail(dir.join("store")).unwrap(),
    ] {
        in_time(move || {
            let other = Engine::new_tripletrail();
            let Dataset::TripleTrail(store) = engine.store() else {
                panic!("not on the tripletrail store")
            };
            let refused = |r: Result<(), Error>| {
                let e = r.unwrap_err().to_string();
                assert!(e.contains("inside a transaction of this store"), "{e}");
            };
            store
                .transaction(|t| {
                    t.insert(&quad(1));
                    refused(engine.insert(&quad(2)));
                    refused(engine.remove(&quad(2)));
                    refused(engine.update("INSERT DATA { <urn:s2> <urn:p> <urn:o> }"));
                    refused(
                        engine.load(RdfFormat::Turtle, "<urn:s2> <urn:p> <urn:o> .".as_bytes()),
                    );
                    let nested = store.transaction(|_| Ok::<_, StoreError>(()));
                    assert!(matches!(nested, Err(StoreError::InTransaction)));
                    assert!(matches!(store.checkpoint(), Err(StoreError::InTransaction)));
                    // Another store is written to, and a write from inside its transaction still
                    // finds the first one busy.
                    other.insert(&quad(3)).unwrap();
                    let Dataset::TripleTrail(second) = other.store() else {
                        unreachable!()
                    };
                    second.transaction(|t| {
                        t.insert(&quad(4));
                        refused(engine.insert(&quad(2)));
                        Ok::<_, StoreError>(())
                    })?;
                    // Queries see the data from before the transaction.
                    assert!(!has(&engine, 1));
                    t.insert(&quad(5));
                    Ok::<_, StoreError>(())
                })
                .unwrap();
            for (n, there) in [(1, true), (2, false), (5, true)] {
                assert_eq!(has(&engine, n), there, "{n}");
            }
            assert!(has(&other, 4));
            // One that fails is rolled back, and the thread writes again.
            let failed = store.transaction(|t| {
                t.insert(&quad(6));
                store.transaction(|_| Ok::<_, StoreError>(()))
            });
            assert!(matches!(failed, Err(StoreError::InTransaction)));
            assert!(!has(&engine, 6));
            engine.insert(&quad(2)).unwrap();
        });
    }
}

#[test]
fn validation_of_a_graph_that_is_not_there_is_an_error() {
    let shapes = "<urn:shapes> { <urn:S> a <http://www.w3.org/ns/shacl#NodeShape> ;
        <http://www.w3.org/ns/shacl#targetClass> <urn:C> ;
        <http://www.w3.org/ns/shacl#property> [ <http://www.w3.org/ns/shacl#path> <urn:p> ;
            <http://www.w3.org/ns/shacl#minCount> 1 ] . }
        <urn:data> { <urn:x> a <urn:C> . }";
    for engine in [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()] {
        engine.load(RdfFormat::TriG, shapes.as_bytes()).unwrap();
        let (good, typo) = (iri("urn:shapes"), iri("urn:shapse"));
        let data = iri("urn:data");
        let data = GraphNameRef::from(data.as_ref());
        let missing = GraphNameRef::from(typo.as_ref());
        let all = |shapes: &NamedNode, data: GraphNameRef<'_>, lookups: &[NamedNode]| {
            let mut answers: Vec<Result<bool, Error>> = Vec::new();
            if lookups.is_empty() {
                answers.push(engine.validate(shapes, data, &mut |_| {}));
                answers.push(engine.validate_report(shapes, data, true, &mut |_| {}));
                let mut n = 0;
                let done = engine.validate_results(shapes, data, &mut |_| n += 1);
                answers.push(done.map(|()| n == 0));
                let mut n = 0;
                let done = engine.validate_counted(shapes, data, true, &mut |_| n += 1);
                answers.push(done.map(|_| n == 0));
            }
            answers.push(engine.validate_report_with(shapes, data, lookups, false, &mut |_| {}));
            answers
        };
        for answer in all(&good, data, &[]) {
            assert!(!answer.unwrap());
        }
        // A default graph is always there, if empty.
        for answer in all(&good, GraphNameRef::DefaultGraph, &[]) {
            assert!(answer.unwrap());
        }
        for wrong in [
            all(&typo, data, &[]),
            all(&good, missing, &[]),
            all(&good, data, std::slice::from_ref(&typo)),
        ] {
            for answer in wrong {
                let e = answer.unwrap_err().to_string();
                assert!(e.contains("No graph <urn:shapse>"), "{e}");
            }
        }
        // The one that also says what it checked answers.
        let (conforms, checked) = engine
            .validate_report_checked(&typo, data, &[], false, &mut |_| {})
            .unwrap();
        assert!(conforms);
        assert_eq!(checked.shapes, 0);
    }
}
