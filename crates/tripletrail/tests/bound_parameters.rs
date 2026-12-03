//! Routing and path parameters given as variables bound around the SERVICE (#785).

use oxigraph::model::Term;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

const P: &str = "PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
PREFIX path: <http://w3id.org/tripletrail/path#>
PREFIX ex: <http://example.com/>
";

const EDGES: &str =
    "{ SELECT ?id ?source ?target ?cost { ?id ex:from ?source ; ex:to ?target ; ex:cost ?cost } }";

fn engine() -> Engine {
    let e = Engine::new().unwrap();
    e.update(&format!(
        "{P} INSERT DATA {{ ex:e1 ex:from ex:a ; ex:to ex:b ; ex:cost 1 .
           ex:e2 ex:from ex:b ; ex:to ex:c ; ex:cost 1 .
           ex:e3 ex:from ex:c ; ex:to ex:d ; ex:cost 1 .
           ex:e4 ex:from ex:a ; ex:to ex:d ; ex:cost 5 .
           ex:a a ex:Start . ex:a ex:next ex:b . ex:b ex:next ex:c .
           ex:b a ex:Other . ex:a ex:label \"A\" . }}"
    ))
    .unwrap();
    e
}

/// The rows of `query` over `vars`, local names of IRIs and literal values, sorted.
fn rows(e: &Engine, query: &str, vars: &[&str]) -> Vec<Vec<String>> {
    let QueryResults::Solutions(s) = e.query(&format!("{P}{query}")).unwrap() else {
        panic!("not solutions")
    };
    let mut out: Vec<Vec<String>> = s
        .map(|r| {
            let r = r.unwrap();
            vars.iter()
                .map(|v| match r.get(*v) {
                    Some(Term::NamedNode(n)) => n.as_str().rsplit('/').next().unwrap().to_owned(),
                    Some(Term::Literal(l)) => l.value().to_owned(),
                    Some(t) => t.to_string(),
                    None => "-".to_owned(),
                })
                .collect()
        })
        .collect();
    out.sort();
    out
}

fn error(e: &Engine, query: &str) -> String {
    match e.query(&format!("{P}{query}")) {
        Ok(QueryResults::Solutions(s)) => match s.collect::<Result<Vec<_>, _>>() {
            Ok(rows) => panic!("answered {} rows", rows.len()),
            Err(e) => e.to_string(),
        },
        Ok(_) => panic!("not solutions"),
        Err(e) => e.to_string(),
    }
}

fn strings(rows: &[&[&str]]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = rows
        .iter()
        .map(|r| r.iter().map(|s| (*s).to_owned()).collect())
        .collect();
    out.sort();
    out
}

#[test]
fn the_issues_queries_answer() {
    let e = engine();
    assert_eq!(
        rows(
            &e,
            &format!(
                "SELECT ?s ?node {{ ?s a ex:Start .
                   SERVICE <http://w3id.org/tripletrail/pgr> {{ [] pgr:function pgr:pgr_dijkstra ;
                     pgr:start_vid ?s ; pgr:end_vid ex:c ; pgr:node ?node . {EDGES} }} }}"
            ),
            &["s", "node"]
        ),
        strings(&[&["a", "a"], &["a", "b"], &["a", "c"]])
    );
    assert_eq!(
        rows(
            &e,
            "SELECT ?s ?end { ?s a ex:Start .
               SERVICE <http://w3id.org/tripletrail/path> { [] path:source ?s ;
                 path:predicate ex:next ; path:end ?end ; path:maxLength 1 } }",
            &["s", "end"]
        ),
        strings(&[&["a", "a"], &["a", "b"]])
    );
}

#[test]
fn a_bound_variable_answers_as_its_constants() {
    let e = engine();
    let call = |start: &str| {
        format!(
            "SERVICE <http://w3id.org/tripletrail/pgr> {{ [] pgr:function pgr:pgr_dijkstraCost ;
               pgr:start_vid {start} ; pgr:end_vid ex:d ; pgr:start_vid ?s ; pgr:agg_cost ?c . {EDGES} }}"
        )
    };
    let constants = rows(
        &e,
        &format!("SELECT ?s ?c {{ {} }}", call("ex:a, ex:b")),
        &["s", "c"],
    );
    assert_eq!(constants, strings(&[&["a", "3"], &["b", "2"]]));
    // VALUES inside the SERVICE, before it, and a sub-select inside it.
    let inside = format!(
        "SELECT ?s ?c {{ SERVICE <http://w3id.org/tripletrail/pgr> {{ VALUES ?s {{ ex:a ex:b }}
           [] pgr:function pgr:pgr_dijkstraCost ; pgr:start_vid ?s ; pgr:end_vid ex:d ;
           pgr:agg_cost ?c . {EDGES} }} }}"
    );
    assert_eq!(rows(&e, &inside, &["s", "c"]), constants);
    let before = format!(
        "SELECT ?s ?c {{ VALUES ?s {{ ex:a ex:b }}
           SERVICE <http://w3id.org/tripletrail/pgr> {{ [] pgr:function pgr:pgr_dijkstraCost ;
           pgr:start_vid ?s ; pgr:end_vid ex:d ; pgr:agg_cost ?c . {EDGES} }} }}"
    );
    assert_eq!(rows(&e, &before, &["s", "c"]), constants);
    let select = format!(
        "SELECT ?s ?c {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
           {{ SELECT ?s {{ {{ ?s a ex:Start }} UNION {{ ?s a ex:Other }} }} }}
           [] pgr:function pgr:pgr_dijkstraCost ; pgr:start_vid ?s ; pgr:end_vid ex:d ;
           pgr:agg_cost ?c . {EDGES} }} }}"
    );
    assert_eq!(rows(&e, &select, &["s", "c"]), constants);
}

#[test]
fn two_variables_are_taken_as_pairs() {
    let e = engine();
    let q = format!(
        "SELECT ?s ?t ?c {{ VALUES (?s ?t) {{ (ex:a ex:c) (ex:b ex:d) }}
           SERVICE <http://w3id.org/tripletrail/pgr> {{ [] pgr:function pgr:pgr_dijkstraCost ;
           pgr:start_vid ?s ; pgr:end_vid ?t ; pgr:agg_cost ?c . {EDGES} }} }}"
    );
    // Not a -> d nor b -> c.
    assert_eq!(
        rows(&e, &q, &["s", "t", "c"]),
        strings(&[&["a", "c", "2"], &["b", "d", "2"]])
    );
    let q = "SELECT ?s ?t ?n { VALUES (?s ?t) { (ex:a ex:c) (ex:b ex:b) }
       SERVICE <http://w3id.org/tripletrail/path> { [] path:source ?s ; path:target ?t ;
         path:predicate ex:next ; path:length ?n } }";
    assert_eq!(
        rows(&e, q, &["s", "t", "n"]),
        strings(&[&["a", "c", "2"], &["b", "b", "0"]])
    );
}

#[test]
fn the_outer_rows_keep_their_other_values_and_optional_keeps_rows_without_answers() {
    let e = engine();
    // ?l comes along; c reaches nothing along ex:next.
    let q = "SELECT ?s ?l ?end { VALUES (?s ?l) { (ex:a \"one\") (ex:c \"two\") }
       OPTIONAL { SERVICE <http://w3id.org/tripletrail/path> { [] path:source ?s ;
         path:predicate ex:next ; path:end ?end ; path:minLength 1 } } }";
    assert_eq!(
        rows(&e, q, &["s", "l", "end"]),
        strings(&[&["a", "one", "b"], &["a", "one", "c"], &["c", "two", "-"]])
    );
}

#[test]
fn a_variable_nothing_binds_is_an_error_that_says_how_to_bind_it() {
    let e = engine();
    let message = error(
        &e,
        &format!(
            "SELECT ?node {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
               [] pgr:function pgr:pgr_dijkstra ; pgr:start_vid ?s ; pgr:end_vid ex:c ;
               pgr:node ?node . {EDGES} }} }}"
        ),
    );
    assert!(
        message.contains("pgr:start_vid ?s has no values") && message.contains("VALUES"),
        "{message}"
    );
    let message = error(
        &e,
        "SELECT ?end { SERVICE <http://w3id.org/tripletrail/path> { [] path:source ?s ;
           path:predicate ex:next ; path:end ?end } }",
    );
    assert!(
        message.contains("path:source ?s has no values"),
        "{message}"
    );
}

#[test]
fn a_shacl_rule_routes_from_each_focus_node() {
    use oxigraph::io::RdfFormat;
    use oxigraph::model::{GraphNameRef, NamedNode};
    let e = engine();
    let shapes = NamedNode::new("http://example.com/shapes").unwrap();
    e.load_into(
        shapes.clone(),
        RdfFormat::Turtle,
        format!(
            r#"@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <http://example.com/> .
ex:Reach a sh:NodeShape ; sh:targetClass ex:Start, ex:Other ;
  sh:rule [ a sh:SPARQLRule ; sh:construct """
    PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
    PREFIX ex: <http://example.com/>
    CONSTRUCT {{ $this ex:toD ?c }} WHERE {{
      SERVICE <http://w3id.org/tripletrail/pgr> {{ [] pgr:function pgr:pgr_dijkstraCost ;
        pgr:start_vid $this ; pgr:end_vid ex:d ; pgr:agg_cost ?c . {EDGES} }} }}""" ] .
"#
        )
        .as_bytes(),
    )
    .unwrap();
    e.infer(
        &shapes,
        GraphNameRef::DefaultGraph,
        Some(GraphNameRef::DefaultGraph),
        3,
    )
    .unwrap();
    assert_eq!(
        rows(&e, "SELECT ?s ?c { ?s ex:toD ?c }", &["s", "c"]),
        strings(&[&["a", "3"], &["b", "2"]])
    );
}

#[test]
fn more_values_before_the_service_than_one_call_takes_is_an_error_that_names_the_sub_select() {
    let e = engine();
    let values: Vec<String> = (0..10_001).map(|i| format!("ex:v{i}")).collect();
    let message = error(
        &e,
        &format!(
            "SELECT ?s ?c {{ VALUES ?s {{ {} }}
               SERVICE <http://w3id.org/tripletrail/pgr> {{ [] pgr:function pgr:pgr_dijkstraCost ;
               pgr:start_vid ?s ; pgr:end_vid ex:d ; pgr:agg_cost ?c . {EDGES} }} }}",
            values.join(" ")
        ),
    );
    assert!(
        message.contains("up to 10000 distinct values") && message.contains("sub-select"),
        "{message}"
    );
}

#[test]
fn a_variable_beside_constants_stays_a_result_column() {
    let e = engine();
    // ?s and ?t are result columns: the constants decide the search, and the pattern after
    // the SERVICE only joins with its rows, as before #785.
    let q = format!(
        "SELECT DISTINCT ?s ?t ?c {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
           [] pgr:function pgr:pgr_dijkstraCostMatrix ; pgr:start_vid ex:a, ex:c ;
           pgr:start_vid ?s ; pgr:end_vid ?t ; pgr:agg_cost ?c . {EDGES} }}
           ?s ?p ?o . ?r ?q ?t }}"
    );
    assert_eq!(rows(&e, &q, &["s", "t", "c"]), strings(&[&["a", "c", "2"]]));
}
