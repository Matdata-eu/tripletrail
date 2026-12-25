//! A misspelt `pgr:` parameter or result column is named as unknown, with the nearest
//! name when one is near (#467), as a misspelt function is (#723).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;

const DATA: &str = r#"
@prefix ex: <http://example.com/> .
ex:s1 a ex:Section ; ex:from ex:a ; ex:to ex:b ; ex:len 1 .
ex:s2 a ex:Section ; ex:from ex:b ; ex:to ex:c ; ex:len 2 .
"#;

/// The error of a Dijkstra call from a to c with `call` added to its parameters.
fn error(call: &str) -> String {
    error_of("pgr:pgr_dijkstra", call)
}

/// The error of a call of `function` from a to c with `call` added to its parameters.
fn error_of(function: &str, call: &str) -> String {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let q = format!(
        "PREFIX ex: <http://example.com/> PREFIX pgr: <http://w3id.org/tripletrail/pgr#> PREFIX tt: <http://w3id.org/tripletrail/fn#>
        PREFIX rail: <http://w3id.org/tripletrail/rail#>
        SELECT * WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
          [] tt:function {function} ; pgr:end_vid ex:c ; pgr:seq ?seq ; {call} .
          {{ SELECT ?id ?source ?target ?cost WHERE {{
            ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:len ?cost }} }} }} }}"
    );
    match e.query(&q) {
        Ok(tripletrail::oxigraph::sparql::QueryResults::Solutions(rows)) => {
            for row in rows {
                if let Err(e) = row {
                    return e.to_string();
                }
            }
            panic!("{call}: answered")
        }
        Ok(_) => panic!("not a SELECT"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn a_misspelt_parameter_is_named_with_the_nearest_one() {
    // The issue's query: an IRI value.
    let message = error("pgr:start_vd ex:a");
    assert!(
        message.contains("unknown parameter pgr:start_vd; did you mean pgr:start_vid?"),
        "{message}"
    );
    // A literal value, and a name near none.
    let message = error("pgr:start_vid ex:a ; pgr:directd false");
    assert!(
        message.contains("unknown parameter pgr:directd; did you mean pgr:directed?"),
        "{message}"
    );
    let message = error("pgr:start_vid ex:a ; pgr:nothing_like_it 3");
    assert!(
        message.contains("unknown parameter pgr:nothing_like_it"),
        "{message}"
    );
    assert!(!message.contains("did you mean"), "{message}");
    // A known parameter with a value it does not take keeps its own message.
    let message = error("pgr:start_vid ex:a ; pgr:strict ex:a");
    assert!(
        message.contains("unexpected IRI for pgr:strict"),
        "{message}"
    );
    // A variable makes a result column: the nearest column, or the parameter meant.
    let message = error("pgr:start_vid ex:a ; pgr:nod ?n");
    assert!(
        message.contains("unknown result column nod; did you mean pgr:node?"),
        "{message}"
    );
}

#[test]
fn a_misspelt_function_is_named_with_the_nearest_one() {
    // The issue's query (#1440): one letter missing.
    let message = error_of("pgr:pgr_dijkstr", "pgr:start_vid ex:a");
    assert!(
        message.contains("unknown function pgr:pgr_dijkstr; did you mean pgr:pgr_dijkstra?"),
        "{message}"
    );
    let message = error_of("tt:rout", "pgr:start_vid ex:a");
    assert!(
        message.contains("unknown function tt:rout; did you mean tt:route?"),
        "{message}"
    );
    // TripleTrail's own functions are in tt: (rail: is an alias).
    let message = error_of("rail:rout", "pgr:start_vid ex:a");
    assert!(
        message.contains("unknown function rail:rout; did you mean tt:route?"),
        "{message}"
    );
    // A pgRouting function TripleTrail lacks is named as one, not as misspelt.
    let message = error_of("pgr:pgr_cuthillMckeeOrdering", "pgr:start_vid ex:a");
    assert!(
        message.contains(
            "pgr:pgr_cuthillMckeeOrdering is a pgRouting function TripleTrail does not have"
        ),
        "{message}"
    );
    assert!(!message.contains("did you mean"), "{message}");
    // The right name still runs.
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let q = "PREFIX ex: <http://example.com/> PREFIX pgr: <http://w3id.org/tripletrail/pgr#> PREFIX tt: <http://w3id.org/tripletrail/fn#>
        SELECT * WHERE { SERVICE <http://w3id.org/tripletrail/pgr> {
          [] tt:function pgr:pgr_dijkstra ; pgr:start_vid ex:a ; pgr:end_vid ex:c ; pgr:seq ?seq .
          { SELECT ?id ?source ?target ?cost WHERE {
            ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:len ?cost } } } }";
    let Ok(tripletrail::oxigraph::sparql::QueryResults::Solutions(rows)) = e.query(q) else {
        panic!("not a SELECT")
    };
    assert_eq!(rows.map(Result::unwrap).count(), 3);
}
