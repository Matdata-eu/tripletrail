//! A `LIMIT` (with or without an `OFFSET`) and no `ORDER BY` over one triple pattern, the shape
//! of an export read page by page, is answered on ids from the first rows of the index (#722):
//! the same rows, in the same order, as the evaluator, which stops after them too. Rows whose
//! terms hardly repeat stay on the evaluator.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

const PREFIX: &str = "PREFIX ex: <http://example.org/>";

/// The rows in order, each as its cells.
fn rows(engine: &Engine, query: &str) -> Vec<String> {
    let QueryResults::Solutions(solutions) = engine.query(query).unwrap() else {
        panic!("not a SELECT")
    };
    solutions
        .map(|s| {
            let s = s.unwrap();
            s.iter()
                .map(|(v, t)| format!("{v}={t}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

fn executor(engine: &Engine, query: &str) -> String {
    let plan = engine.explain(query).unwrap();
    let at = plan.find(r#""executor":""#).expect("an executor") + 12;
    plan[at..].split('"').next().unwrap().to_owned()
}

fn engine() -> Engine {
    let mut ttl = String::from("@prefix ex: <http://example.org/> .\n");
    for i in 0..2000 {
        ttl.push_str(&format!("ex:s{} ex:p ex:o{} .\n", i % 300, i % 40));
        ttl.push_str(&format!("ex:s{} ex:q \"v{}\"@en .\n", i % 300, i % 25));
        if i % 9 == 0 {
            ttl.push_str(&format!("ex:s{} ex:p ex:s{} .\n", i % 300, i % 300));
        }
        // A text per row, none repeated.
        ttl.push_str(&format!("ex:t{i} ex:text \"text number {i}\" .\n"));
    }
    ttl.push_str("_:b ex:p ex:o1 .\n");
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    engine
}

#[test]
fn first_rows_of_one_pattern_on_ids_are_the_evaluators() {
    let engine = engine();
    for body in [
        "?s ?p ?o",
        "?s ex:p ?o",
        "?s ?p ex:o3",
        "ex:s7 ?p ?o",
        "?s ex:p ?s",
        "?s ex:missing ?o",
        "?s ex:q ?label",
    ] {
        for slice in [
            "LIMIT 1",
            "LIMIT 25",
            "LIMIT 700 OFFSET 13",
            "LIMIT 100000",
            "LIMIT 10 OFFSET 100000",
            "LIMIT 0",
            "OFFSET 5 LIMIT 3",
        ] {
            for select in ["*", "?s", "?o ?s", "?nothing ?s"] {
                let query = format!("{PREFIX} SELECT {select} WHERE {{ {body} }} {slice}");
                let ids = rows(&engine, &format!("#pragma tt.executor ids\n{query}"));
                let evaluated = rows(&engine, &format!("#pragma tt.executor spareval\n{query}"));
                assert_eq!(ids, evaluated, "{query}");
            }
        }
    }
}

#[test]
fn which_executor_takes_a_limit_without_an_order() {
    let engine = engine();
    let on = |q: &str| executor(&engine, &format!("{PREFIX} {q}"));
    assert_eq!(on("SELECT * WHERE { ?s ?p ?o } LIMIT 1000"), "ids");
    assert_eq!(
        on("SELECT ?s WHERE { ?s ex:p ?o } LIMIT 50 OFFSET 20"),
        "ids"
    );
    // Terms that hardly repeat: the evaluator streams them.
    assert_eq!(
        on("SELECT * WHERE { ?t ex:text ?x } LIMIT 1000"),
        "spareval"
    );
    // DISTINCT, and two patterns, keep to the evaluator under a limit without an order.
    assert_eq!(
        on("SELECT DISTINCT ?s WHERE { ?s ?p ?o } LIMIT 1000"),
        "spareval"
    );
    assert_eq!(
        on("SELECT * WHERE { ?s ex:p ?o . ?s ex:q ?l } LIMIT 1000"),
        "spareval"
    );
}
