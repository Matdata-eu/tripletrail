//! Networks stay cached under writes to predicates that their edge query does not read, also
//! writes that come while the network is built (#2060).

use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use std::sync::atomic::{AtomicBool, Ordering};
use tripletrail::Engine;
use tripletrail::pgr::{Network, Renewed, predicates_read};

const ROUTE: &str = r#"PREFIX ex: <http://example.com/> PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
    PREFIX tt: <http://w3id.org/tripletrail/fn#>
    SELECT ?agg { SERVICE <http://w3id.org/tripletrail/pgr> { [] tt:function pgr:pgr_dijkstraCost ;
      pgr:start_vid ex:n0 ; pgr:end_vid ex:n9 ; pgr:agg_cost ?agg .
      { SELECT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target ; ex:len ?cost } } } }"#;

fn chain(engine: &Engine) {
    let mut data = String::from("PREFIX ex: <http://example.com/> INSERT DATA { ex:v ex:seen 0 .");
    for i in 0..9 {
        data += &format!("ex:e{i} ex:from ex:n{i} ; ex:to ex:n{} ; ex:len 1 .", i + 1);
    }
    engine.update(&(data + "}")).unwrap();
}

fn route(engine: &Engine) -> f64 {
    let QueryResults::Solutions(mut s) = engine.query(ROUTE).unwrap() else {
        panic!("not a SELECT")
    };
    let row = s.next().unwrap().unwrap();
    let oxigraph::model::Term::Literal(l) = row.get("agg").unwrap() else {
        panic!("not a number")
    };
    l.value().parse().unwrap()
}

fn seen(engine: &Engine, i: usize) {
    engine
        .update(&format!(
            "PREFIX ex: <http://example.com/> DELETE {{ ex:v ex:seen ?o }} \
             INSERT {{ ex:v ex:seen {i} }} WHERE {{ ex:v ex:seen ?o }}"
        ))
        .unwrap();
}

/// A network of the engine's cache, built while `during` runs: whether it was cached already.
fn build(engine: &Engine, during: impl FnOnce()) -> bool {
    let query = "PREFIX ex: <http://example.com/> SELECT ?id ?source ?target ?cost \
        { ?id ex:from ?source ; ex:to ?target ; ex:len ?cost }";
    let spargebra::Query::Select { pattern, .. } =
        spargebra::SparqlParser::new().parse_query(query).unwrap()
    else {
        panic!("not a SELECT")
    };
    engine
        .networks()
        .get_or_build("net".into(), true, predicates_read(&pattern), false, |_| {
            let network = Network::build(engine.store(), &SparqlEvaluator::new, &pattern, true);
            during();
            network.map(|n| Renewed::Changed(Box::new(n)))
        })
        .unwrap()
        .1
}

#[test]
fn a_write_during_the_build_drops_only_what_it_changes() {
    let on_disk = std::env::temp_dir().join(format!("tt-networks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&on_disk);
    for engine in [
        Engine::new_tripletrail(),
        Engine::open_tripletrail(&on_disk).unwrap(),
    ] {
        chain(&engine);
        // Another predicate: the network is kept, and later writes to it keep it too.
        assert!(!build(&engine, || seen(&engine, 1)));
        assert!(build(&engine, || ()));
        seen(&engine, 2);
        assert!(build(&engine, || ()));
        // One that the edge query reads: the network is built again.
        let len = |l| {
            let update = format!(
                "PREFIX ex: <http://example.com/> DELETE {{ ex:e0 ex:len ?o }} \
                 INSERT {{ ex:e0 ex:len {l} }} WHERE {{ ex:e0 ex:len ?o }}"
            );
            engine.update(&update).unwrap();
        };
        len(2);
        assert!(!build(&engine, || len(3)));
        assert!(!build(&engine, || engine.invalidate()));
        assert!(!build(&engine, || ()));
        assert!(build(&engine, || ()));
    }
    let _ = std::fs::remove_dir_all(&on_disk);
}

#[test]
fn a_build_that_fails_leaves_nothing_behind() {
    let engine = Engine::new_tripletrail();
    let failed = engine
        .networks()
        .get_or_build("net".into(), true, None, false, |_| {
            Err(tripletrail::pgr::PgrError::Cancelled)
        });
    assert!(failed.is_err());
    chain(&engine);
    assert!(!build(&engine, || ()));
    assert!(build(&engine, || ()));
}

#[test]
fn routes_under_constant_writes_use_the_cached_network() {
    let engine = Engine::new_tripletrail();
    chain(&engine);
    assert_eq!(route(&engine), 9.0);
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            for i in 0.. {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                seen(&engine, i);
            }
        });
        let built = (0..500)
            .filter(|_| {
                assert_eq!(route(&engine), 9.0);
                !engine.last_routing_stats().cache_hit
            })
            .count();
        stop.store(true, Ordering::Relaxed);
        assert_eq!(built, 0, "routes that built the network again");
    });
}
