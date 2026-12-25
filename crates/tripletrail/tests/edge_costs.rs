//! What a routing function does with the cost of an edge row (#741): a bound `?cost` or
//! `?reverse_cost` that is not a number is refused, naming the edge, as pgRouting refuses a
//! cost column that is not numeric; an unbound one skips the row, or the reverse arc. A cost
//! taken from the wrong property used to drop every row, and the route came back empty with
//! no hint.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

/// a -s1- b -s2- c, and a slower a -s3- c. Each section has a label and a length, each in
/// another XSD numeric type.
const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:s1 a ex:Section ; ex:from ex:a ; ex:to ex:b ; rdfs:label "a to b" ; ex:len 1 ;
  ex:back "1.5"^^xsd:decimal .
ex:s2 a ex:Section ; ex:from ex:b ; ex:to ex:c ; rdfs:label "b to c" ; ex:len "1.0E0"^^xsd:double ;
  ex:back "not this way" .
ex:s3 a ex:Section ; ex:from ex:a ; ex:to ex:c ; rdfs:label "a to c" ; ex:len "5"^^xsd:float .
"#;

fn engine() -> Engine {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    e
}

/// The route's rows from a to c (`seq node agg_cost`), or the error, with `edges` the edge
/// sub-select's pattern.
fn route(e: &Engine, edges: &str, columns: &str, directed: bool) -> Result<Vec<String>, String> {
    let q = format!(
        "PREFIX ex: <http://example.com/> PREFIX pgr: <http://w3id.org/tripletrail/pgr#> PREFIX tt: <http://w3id.org/tripletrail/fn#>
        PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
        SELECT ?seq ?node ?cost WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
          [] tt:function pgr:pgr_dijkstra ; pgr:start_vid ex:a ; pgr:end_vid ex:c ;
             pgr:directed {directed} ; pgr:seq ?seq ; pgr:node ?node ; pgr:agg_cost ?cost .
          {{ SELECT {columns} WHERE {{ {edges} }} }} }} }} ORDER BY ?seq"
    );
    let QueryResults::Solutions(rows) = e.query(&q).map_err(|e| e.to_string())? else {
        panic!("not a SELECT")
    };
    rows.map(|r| {
        let r = r.map_err(|e| e.to_string())?;
        Ok(r.iter()
            .map(|(_, t)| match t {
                tripletrail::oxigraph::model::Term::Literal(l) => l.value().to_owned(),
                t => t
                    .to_string()
                    .replace("<http://example.com/", "")
                    .replace('>', ""),
            })
            .collect::<Vec<_>>()
            .join(" "))
    })
    .collect()
}

const EDGE: &str = "?id a ex:Section ; ex:from ?source ; ex:to ?target";

#[test]
fn a_cost_that_is_not_a_number_is_refused_naming_the_edge() {
    let e = engine();
    let err = route(
        &e,
        &format!("{EDGE} ; rdfs:label ?cost"),
        "?id ?source ?target ?cost",
        false,
    )
    .unwrap_err();
    assert!(
        err.contains("?cost of edge <http://example.com/s") && err.contains("is not a number"),
        "{err}"
    );
    assert!(err.contains(" to "), "the value is given: {err}");
}

#[test]
fn a_reverse_cost_that_is_not_a_number_is_refused_naming_the_edge() {
    let e = engine();
    let err = route(
        &e,
        &format!("{EDGE} ; ex:len ?cost OPTIONAL {{ ?id ex:back ?reverse_cost }}"),
        "?id ?source ?target ?cost ?reverse_cost",
        true,
    )
    .unwrap_err();
    assert!(
        err.contains("?reverse_cost of edge <http://example.com/s2> is not a number")
            && err.contains("not this way"),
        "{err}"
    );
}

#[test]
fn numbers_of_any_numeric_type_are_costs_and_unbound_costs_are_skipped() {
    let e = engine();
    // Integer, double and float lengths: a-b-c (2) beats a-c (5).
    assert_eq!(
        route(
            &e,
            &format!("{EDGE} ; ex:len ?cost"),
            "?id ?source ?target ?cost",
            false
        )
        .unwrap(),
        ["1 a 0", "2 b 1", "3 c 2"]
    );
    // s2 has no cost: its row is skipped, and the route takes s3.
    assert_eq!(
        route(
            &e,
            &format!("{EDGE} OPTIONAL {{ ?id ex:len ?cost FILTER(?id != ex:s2) }}"),
            "?id ?source ?target ?cost",
            false
        )
        .unwrap(),
        ["1 a 0", "2 c 5"]
    );
    // An unbound reverse cost leaves that arc out; a decimal one is used.
    assert_eq!(
        route(
            &e,
            &format!("{EDGE} ; ex:len ?cost OPTIONAL {{ ?id ex:back ?reverse_cost FILTER(isNumeric(?reverse_cost)) }}"),
            "?id ?source ?target ?cost ?reverse_cost",
            true
        )
        .unwrap(),
        ["1 a 0", "2 b 1", "3 c 2"]
    );
}
