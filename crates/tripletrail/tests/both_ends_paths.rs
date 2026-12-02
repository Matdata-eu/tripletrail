//! Transitive paths whose two ends the rows bind (#729): each row's search stops at its end,
//! with the evaluator's rows.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

fn data() -> String {
    let mut ttl = String::from("@prefix ex: <http://example.org/> .\n");
    // A chain long enough for the id rewrite, side edges, a cycle and a self-loop.
    for i in 0..4000 {
        ttl.push_str(&format!("ex:n{i} ex:next ex:n{} .\n", i + 1));
        if i % 7 == 0 {
            ttl.push_str(&format!("ex:n{i} ex:side ex:s{i} .\n"));
        }
    }
    ttl.push_str("ex:c1 ex:next ex:c2 . ex:c2 ex:next ex:c3 . ex:c3 ex:next ex:c1 .\n");
    ttl.push_str("ex:self ex:next ex:self .\n");
    ttl.push_str("ex:alone ex:side ex:s0 .\n");
    // A term the store knows only as a predicate.
    ttl.push_str("ex:alone ex:tag ex:s0 .\n");
    ttl.push_str("GRAPH ex:g { ex:n3 ex:next ex:elsewhere . }\n");
    ttl
}

fn rows(e: &Engine, q: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = e.query(q).unwrap() else {
        panic!()
    };
    let mut out: Vec<String> = s
        .map(|r| {
            r.unwrap()
                .iter()
                .map(|(v, t)| format!("{v}={t}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    out.sort();
    out
}

#[test]
fn both_ends_bound_give_the_evaluators_rows() {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::TriG, data().as_bytes()).unwrap();
    for (body, some) in [
        ("VALUES (?s ?o) { (ex:n0 ex:n5) } ?s ex:next+ ?o", true),
        (
            "VALUES (?s ?o) { (ex:n0 ex:n5) (ex:n10 ex:n20) } ?s ex:next+ ?o",
            true,
        ),
        // Not linked, linked the other way, and the same node.
        (
            "VALUES (?s ?o) { (ex:n5 ex:n0) (ex:n0 ex:alone) (ex:n7 ex:n7) } ?s ex:next+ ?o",
            false,
        ),
        (
            "VALUES (?s ?o) { (ex:n5 ex:n0) (ex:n7 ex:n7) (ex:n0 ex:n2) } ?s ex:next* ?o",
            true,
        ),
        (
            "VALUES (?s ?o) { (ex:alone ex:alone) (ex:nowhere ex:nowhere) } ?s ex:next* ?o",
            true,
        ),
        ("VALUES (?s ?o) { (ex:s0 ex:s0) } ?s ex:next+ ?o", false),
        // Cycles: a start reached again is an end for `+`.
        (
            "VALUES (?s ?o) { (ex:c1 ex:c1) (ex:c1 ex:c3) (ex:self ex:self) } ?s ex:next+ ?o",
            true,
        ),
        (
            "VALUES (?s ?o) { (ex:c2 ex:c1) (ex:c1 ex:n0) } ?s ex:next* ?o",
            true,
        ),
        // Backwards, and many rows sharing a start or an end.
        (
            "VALUES (?s ?o) { (ex:n9 ex:n2) (ex:n9 ex:n4) } ?s ^ex:next+ ?o",
            true,
        ),
        (
            "VALUES (?s ?o) { (ex:n0 ex:n1) (ex:n0 ex:n3) (ex:n0 ex:n40) (ex:n0 ex:c1) (ex:n30 ex:n40) (ex:n39 ex:n40) } ?s ex:next+ ?o",
            true,
        ),
        // Too far both ways for the searches: the closure, joined on the end, as before.
        (
            "VALUES (?s ?o) { (ex:n0 ex:n100) (ex:n0 ex:n3) (ex:n50 ex:n100) } ?s ex:next+ ?o",
            true,
        ),
        // Ends that other patterns give.
        (
            "VALUES ?s { ex:n0 ex:n1000 ex:n2000 } ?s ex:side ?x . ?s ex:next/ex:next ?o . ?s ex:next+ ?o",
            true,
        ),
        (
            "?s ex:side ex:s7 . ?o ex:side ex:s14 . ?s ex:next+ ?o",
            true,
        ),
        (
            "?s ex:side ex:s14 . ?o ex:side ex:s7 . ?s ex:next* ?o",
            false,
        ),
        ("VALUES ?o { ex:n12 ex:n0 } ex:n3 ex:next+ ?o", true),
        ("VALUES ?o { ex:n3 ex:n0 } ex:n3 ex:next* ?o", true),
        // A constant matches itself for `*`, though no node of the graph.
        ("VALUES ?o { ex:tag } ex:tag ex:next* ?o", true),
        ("VALUES ?o { ex:tag ex:n0 } ex:tag ex:next+ ?o", false),
        ("VALUES ?s { ex:tag } ?s ex:next* ex:tag", true),
        ("VALUES (?s ?o) { (ex:tag ex:tag) } ?s ex:next* ?o", false),
        // Many rows: as before.
        (
            "?s ex:side ?x . ?s ex:next/ex:next ?o . ?s ex:next+ ?o",
            true,
        ),
        // A named graph's edges.
        (
            "GRAPH ex:g { VALUES (?s ?o) { (ex:n3 ex:elsewhere) } ?s ex:next+ ?o }",
            true,
        ),
        (
            "VALUES (?s ?o) { (ex:n3 ex:elsewhere) } ?s ex:next+ ?o",
            false,
        ),
    ] {
        let q = format!("PREFIX ex: <http://example.org/> SELECT * WHERE {{ {body} }}");
        let off = format!("#pragma tt.id-rewrites off\n{q}");
        let (got, want) = (rows(&e, &q), rows(&e, &off));
        assert_eq!(!want.is_empty(), some, "{body}: {want:?}");
        assert_eq!(got, want, "{body}");
    }
}

/// The evidence of #729 on a 300,000-edge chain, timed: `cargo test --release -p tripletrail
/// --test both_ends_paths -- --ignored --nocapture`.
#[test]
#[ignore]
fn both_ends_bound_on_a_long_chain_are_timed() {
    let mut ttl = String::from("@prefix ex: <http://example.org/> .\n");
    for i in 0..300_000 {
        ttl.push_str(&format!("ex:n{i} ex:next ex:n{} .\n", i + 1));
        if i % 20 == 0 {
            ttl.push_str(&format!("ex:n{i} ex:side ex:s{i} .\n"));
        }
    }
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let time = |body: &str| {
        let q = format!("PREFIX ex: <http://example.org/> {body}");
        let n = || match e.query(&q).unwrap() {
            QueryResults::Solutions(s) => s.count(),
            QueryResults::Boolean(b) => usize::from(b),
            QueryResults::Graph(_) => 0,
        };
        n();
        let mut best = f64::MAX;
        let mut rows = 0;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            rows = n();
            best = best.min(t.elapsed().as_secs_f64() * 1000.0);
        }
        eprintln!("{best:8.2} ms  {rows} rows  {body}");
    };
    time("ASK { ex:n0 ex:next+ ex:n5 }");
    time("SELECT * { VALUES (?s ?o) {(ex:n0 ex:n5)} ?s ex:next+ ?o }");
    time("SELECT * { VALUES (?s ?o) {(ex:n0 ex:n5) (ex:n10 ex:n20)} ?s ex:next+ ?o }");
    time(
        "SELECT * { VALUES ?s {ex:n0 ex:n1000 ex:n2000} ?s ex:side ?x . ?s ex:next/ex:next ?o . ?s ex:next+ ?o }",
    );
    time("SELECT * { VALUES (?s ?o) {(ex:n5 ex:n0)} ?s ex:next+ ?o }");
    time("SELECT * { VALUES (?s ?o) {(ex:n0 ex:n5000)} ?s ex:next+ ?o }");
    time("SELECT * { ?s ex:side ?x . ?s ex:next/ex:next ?o . ?s ex:next+ ?o }");
}
