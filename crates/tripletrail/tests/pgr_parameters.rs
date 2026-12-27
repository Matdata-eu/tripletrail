//! Values of the routing parameters that would otherwise answer another question than the one
//! asked: a second value of a parameter that takes one (#1717) and a boolean parameter that is
//! neither true nor false (#1718).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

/// A low bridge, a weak bridge and a longer way round from A to B, and one road back.
const DATA: &str = r#"
@prefix ex: <http://example.org/> .
ex:low  ex:from ex:A ; ex:to ex:B ; ex:cost 1 ; ex:height 3.5 ; ex:weight 44 .
ex:weak ex:from ex:A ; ex:to ex:B ; ex:cost 2 ; ex:height 4.5 ; ex:weight 12 .
ex:good ex:from ex:A ; ex:to ex:B ; ex:cost 5 ; ex:height 4.5 ; ex:weight 44 .
ex:back ex:from ex:B ; ex:to ex:A ; ex:cost 9 ; ex:height 4.5 ; ex:weight 44 .
"#;

/// The first road of a route called with `call`, or the error.
fn road(call: &str) -> Result<String, String> {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let q = format!(
        "PREFIX ex: <http://example.org/> PREFIX pgr: <http://w3id.org/tripletrail/pgr#> PREFIX tt: <http://w3id.org/tripletrail/fn#>
        SELECT ?road WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
          [] pgr:edge ?road ; {call} .
          {{ SELECT ?id ?source ?target ?cost (-1 AS ?reverse_cost) ?c_h ?c_w WHERE {{
            ?id ex:from ?source ; ex:to ?target ; ex:cost ?cost ; ex:height ?c_h ; ex:weight ?c_w }} }} }}
          FILTER(BOUND(?road)) }}"
    );
    let QueryResults::Solutions(mut rows) = e.query(&q).map_err(|e| e.to_string())? else {
        panic!("not a SELECT");
    };
    let row = rows
        .next()
        .expect("a route")
        .map_err(|e: tripletrail::oxigraph::sparql::QueryEvaluationError| e.to_string())?;
    Ok(row.get("road").unwrap().to_string())
}

const FORTH: &str = "tt:function pgr:pgr_dijkstra ; pgr:start_vid ex:A ; pgr:end_vid ex:B";
const BACK: &str = "tt:function pgr:pgr_dijkstra ; pgr:start_vid ex:B ; pgr:end_vid ex:A";

#[test]
fn a_second_constraint_is_refused() {
    for (a, b) in [("?c_h >= 4", "?c_w >= 26"), ("?c_w >= 26", "?c_h >= 4")] {
        let message = road(&format!(
            "{FORTH} ; tt:constraint \"{a}\" ; tt:constraint \"{b}\""
        ))
        .unwrap_err();
        assert!(
            message.contains("tt:constraint is given two different values")
                && message.contains("join the conditions with &&"),
            "{message}"
        );
    }
    let both = road(&format!(
        "{FORTH} ; tt:constraint \"?c_h >= 4 && ?c_w >= 26\""
    ));
    assert_eq!(both.unwrap(), "<http://example.org/good>");
}

#[test]
fn a_parameter_that_takes_one_value_refuses_another() {
    for call in [
        "pgr:distance 1000 ; pgr:distance 0.5",
        "pgr:distance 1000 ; pgr:max_cost 0.5",
        "pgr:K 4 ; pgr:k 2",
        "pgr:directed true ; pgr:directed false",
        "tt:vehicle ex:v1, ex:v2",
        "tt:rules ex:r1, ex:r2",
        "tt:shapes ex:s1 ; tt:shapes ex:s2",
        "tt:function tt:isochrone",
    ] {
        let message = road(&format!("{FORTH} ; {call}")).unwrap_err();
        assert!(
            message.contains("is given two different values"),
            "{call}: {message}"
        );
    }
}

#[test]
fn the_same_value_twice_and_repeated_vertices_are_fine() {
    for call in [
        "pgr:directed true ; pgr:directed \"1\"",
        "pgr:heuristic 5 ; pgr:heuristic 5.0",
        "pgr:start_vid ex:B",
        "pgr:end_vid ex:A",
    ] {
        road(&format!("{FORTH} ; {call}")).unwrap_or_else(|e| panic!("{call}: {e}"));
    }
}

#[test]
fn a_boolean_parameter_is_true_or_false() {
    for value in ["true", "\"true\"", "1", "\"1\""] {
        let road = road(&format!("{BACK} ; pgr:directed {value}")).unwrap();
        assert_eq!(road, "<http://example.org/back>", "{value}");
    }
    for value in ["false", "\"false\"", "0", "\"0\""] {
        let road = road(&format!("{BACK} ; pgr:directed {value}")).unwrap();
        assert_eq!(road, "<http://example.org/low>", "{value}");
    }
    for name in [
        "directed",
        "strict",
        "U_turn_on_edge",
        "u_turn_on_edge",
        "wait",
        "heap_paths",
        "stop_on_first",
    ] {
        for value in ["yes", "True", "FALSE", "2", ""] {
            let message = road(&format!("{BACK} ; pgr:{name} \"{value}\"")).unwrap_err();
            assert!(
                message.contains(&format!(":{name} must be true or false")),
                "{message}"
            );
        }
    }
}

/// A parameter that counts takes a whole number, and a distance is not negative (#2017).
#[test]
fn a_number_that_would_be_cut_is_refused() {
    let ksp = "tt:function pgr:pgr_KSP ; pgr:start_vid ex:A ; pgr:end_vid ex:B";
    for (call, says) in [
        (format!("{ksp} ; pgr:K 1.9"), "pgr:K takes a whole number, not 1.9"),
        (format!("{ksp} ; pgr:K \"NaN\"^^<http://www.w3.org/2001/XMLSchema#double>"), "pgr:K takes a whole number, not NaN"),
        (format!("{FORTH} ; pgr:cap 1.5"), "pgr:cap takes a whole number, not 1.5"),
        ("tt:function pgr:pgr_breadthFirstSearch ; pgr:start_vid ex:A ; pgr:max_depth 1.5".into(), "pgr:max_depth takes a whole number, not 1.5"),
        ("tt:function pgr:pgr_drivingDistance ; pgr:start_vid ex:A ; pgr:distance -1".into(), "pgr:distance must be at least 0, not -1"),
        ("tt:function pgr:pgr_drivingDistance ; pgr:start_vid ex:A ; pgr:distance \"NaN\"^^<http://www.w3.org/2001/XMLSchema#double>".into(), "pgr:distance must be at least 0, not NaN"),
    ] {
        let message = road(&call).unwrap_err();
        assert!(message.contains(says), "{call}: {message}");
    }
    // A whole number may be written as a decimal.
    road(&format!("{ksp} ; pgr:K 2.0")).unwrap();
}

/// The searches from a root, with what else each needs.
const FROM_A_ROOT: [&str; 9] = [
    "pgr:pgr_breadthFirstSearch",
    "pgr:pgr_depthFirstSearch",
    "pgr:pgr_kruskalBFS",
    "pgr:pgr_kruskalDFS",
    "pgr:pgr_kruskalDD ; pgr:distance 9",
    "pgr:pgr_primBFS",
    "pgr:pgr_primDFS",
    "pgr:pgr_primDD ; pgr:distance 9",
    "pgr:pgr_lengauerTarjanDominatorTree",
];

/// The error of a call, or "answered".
fn refusal(call: &str) -> String {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let q = format!(
        "PREFIX ex: <http://example.org/> PREFIX pgr: <http://w3id.org/tripletrail/pgr#> PREFIX tt: <http://w3id.org/tripletrail/fn#>
        SELECT * WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
          [] pgr:seq ?seq ; {call} .
          {{ SELECT ?id ?source ?target ?cost ?c_h WHERE {{
            ?id ex:from ?source ; ex:to ?target ; ex:cost ?cost ; ex:height ?c_h }} }} }} }}"
    );
    let QueryResults::Solutions(rows) = (match e.query(&q) {
        Ok(rows) => rows,
        Err(e) => return e.to_string(),
    }) else {
        panic!("not a SELECT");
    };
    for row in rows {
        if let Err(e) = row {
            return e.to_string();
        }
    }
    "answered".into()
}

/// A filter that would be ignored is refused, naming it and the functions that take it (#2477).
#[test]
fn a_search_from_a_root_refuses_a_filter() {
    for function in FROM_A_ROOT {
        let call = format!("tt:function {function} ; pgr:start_vid ex:A");
        assert_eq!(refusal(&call), "answered", "{function}");
        for (parameter, value) in [
            ("tt:constraint", "\"?c_h >= 4\""),
            ("tt:shapes", "ex:shapes"),
            ("tt:vehicle", "ex:truck ; tt:rules ex:rules"),
        ] {
            let message = refusal(&format!("{call} ; {parameter} {value}"));
            assert!(
                message.contains(&format!("do not take {parameter}:"))
                    && message.contains("tt:reachable"),
                "{function}: {message}"
            );
        }
    }
    let both = refusal(
        "tt:function pgr:pgr_primBFS ; pgr:start_vid ex:A ; tt:constraint \"?c_h >= 4\" ; tt:shapes ex:s",
    );
    assert!(both.contains("tt:constraint or tt:shapes"), "{both}");
}

/// So is a parameter of one function on another: a departure would not change the route.
#[test]
fn a_parameter_of_another_function_is_refused() {
    for (parameter, value, function) in [
        ("tt:departure", "100", "tt:routeAt"),
        ("tt:wait", "false", "tt:routeAt"),
        ("tt:concavity", "3", "tt:isochrone"),
        ("tt:max_paths", "2", "tt:paretoRoutes"),
        ("tt:fine_start_vid", "ex:A", "tt:routeHierarchical"),
        ("tt:fine_end_vid", "ex:B", "tt:routeHierarchical"),
    ] {
        let message = refusal(&format!("{FORTH} ; {parameter} {value}"));
        assert!(
            message.contains(&format!("{parameter} is only for {function}")),
            "{message}"
        );
    }
}
