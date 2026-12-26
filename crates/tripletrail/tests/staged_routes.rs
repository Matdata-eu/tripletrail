//! End-to-end tests of `tt:routeStaged` (#947): one route over several vehicles, with places
//! to change, on a small railway of two gauges.

use std::fmt::Write as _;
use std::time::Duration;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::{NamedNode, Term};
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = r#"
PREFIX ex: <http://example.com/>
PREFIX compat: <http://w3id.org/tripletrail/compat#>
PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
"#;

/// Tracks, usable both ways, with their length and gauge:
///
/// ```text
///   A -g1(3, 1520)- B -g2(2, 1520)- C -g3(4, 1435)- D -g5(5, 1000)- E
///                   B -------g4(8, 1435)----------- D
/// ```
const TRACKS: &str = r#"
@prefix ex: <http://example.com/> .
ex:g1 a ex:Track ; ex:from ex:A ; ex:to ex:B ; ex:len 3 ; ex:gauge 1520 .
ex:g2 a ex:Track ; ex:from ex:B ; ex:to ex:C ; ex:len 2 ; ex:gauge 1520 ; ex:maxLoad 20 .
ex:g3 a ex:Track ; ex:from ex:C ; ex:to ex:D ; ex:len 4 ; ex:gauge 1435 .
ex:g4 a ex:Track ; ex:from ex:B ; ex:to ex:D ; ex:len 8 ; ex:gauge 1435 .
ex:g5 a ex:Track ; ex:from ex:D ; ex:to ex:E ; ex:len 5 ; ex:gauge 1000 .

ex:stored ex:axles 1435 .
"#;

const RULES: &str = r#"
@prefix ex: <http://example.com/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix compat: <http://w3id.org/tripletrail/compat#> .
ex:gaugeRule a compat:Rule ; compat:vehiclePath ex:axles ; compat:edgePath ex:gauge ;
    compat:constraint sh:in .
ex:loadRule a compat:Rule ; compat:vehiclePath ex:load ; compat:edgePath ex:maxLoad ;
    compat:constraint sh:minInclusive .
"#;

const EDGES: &str = "{ SELECT ?id ?source ?target ?cost ?reverse_cost WHERE {
    ?id a ex:Track ; ex:from ?source ; ex:to ?target ; ex:len ?cost .
    BIND(?cost AS ?reverse_cost) } }";

const VEHICLES: &str = "VALUES (?vehicle ?v_property ?v_value) {
    (ex:broad ex:axles 1520) (ex:standard ex:axles 1435) }";

/// Transhipment at B and C, dearer at C, from broad to standard gauge.
const TERMINALS: &str = "VALUES (?h_node ?h_from ?h_to ?h_cost) {
    (ex:B ex:broad ex:standard 1) (ex:C ex:broad ex:standard 2) }";

const A_TO_D: &str = "pgr:start_vid ex:A ; pgr:end_vid ex:D ;";

fn engine() -> Engine {
    let e = Engine::new().unwrap();
    e.load(RdfFormat::Turtle, TRACKS.as_bytes()).unwrap();
    e.load_into(
        NamedNode::new_unchecked("http://example.com/rules"),
        RdfFormat::Turtle,
        RULES.as_bytes(),
    )
    .unwrap();
    e
}

/// The rows of `q`, their cells joined by spaces: local names, plain numbers, `-` for unbound.
fn rows(e: &Engine, q: &str) -> Result<Vec<String>, String> {
    let QueryResults::Solutions(found) = e
        .query(&format!("{PREFIXES}{q}"))
        .map_err(|err| err.to_string())?
    else {
        panic!()
    };
    let variables = found.variables().to_vec();
    let cell = |t: Option<&Term>| match t {
        Some(Term::NamedNode(n)) => n.as_str().replace("http://example.com/", ""),
        Some(Term::Literal(l)) => {
            let text = l.value();
            text.parse::<f64>().map_or_else(
                |_| text.replace("http://example.com/", ""),
                |n| n.to_string(),
            )
        }
        Some(other) => other.to_string(),
        None => "-".to_owned(),
    };
    found
        .map(|row| {
            let row = row.map_err(|err| err.to_string())?;
            let cells: Vec<String> = variables.iter().map(|v| cell(row.get(v))).collect();
            Ok(cells.join(" "))
        })
        .collect()
}

/// The call with `inside` (its ends, vehicles, places and other parameters).
fn staged(outputs: &str, inside: &str) -> String {
    format!(
        "SELECT {outputs} WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
         [] tt:function tt:routeStaged ; tt:rules ex:rules ; {inside} {EDGES} }} }}"
    )
}

/// `seq node edge cost agg_cost leg vehicle` of the route.
fn steps(e: &Engine, inside: &str) -> Result<Vec<String>, String> {
    let outputs = "?seq ?node ?edge ?cost ?agg ?leg ?v";
    let inside = format!(
        "pgr:seq ?seq ; pgr:node ?node ; pgr:edge ?edge ; pgr:cost ?cost ; pgr:agg_cost ?agg ;
         tt:leg ?leg ; tt:vehicle ?v ; {inside}"
    );
    rows(e, &format!("{} ORDER BY ?seq", staged(outputs, &inside)))
}

#[test]
fn one_route_with_the_places_to_change() {
    let e = engine();
    // 5 on broad gauge, 2 at C, 4 on standard gauge.
    let by_c = [
        "1 A g1 3 0 1 broad",
        "2 B g2 2 3 1 broad",
        "3 C - 2 5 1 broad",
        "4 C g3 4 7 2 standard",
        "5 D - 0 11 2 standard",
    ];
    let both = format!("{A_TO_D} pgr:directed true . {VEHICLES} {TERMINALS}");
    assert_eq!(steps(&e, &both).unwrap(), by_c);
    // Only at B: 3, 1 and 8.
    let at_b = both.replace("(ex:C ex:broad ex:standard 2)", "");
    assert_eq!(
        steps(&e, &at_b).unwrap(),
        [
            "1 A g1 3 0 1 broad",
            "2 B - 1 3 1 broad",
            "3 B g4 8 4 2 standard",
            "4 D - 0 12 2 standard",
        ]
    );
    // The change is one way, and no train goes all the way.
    let back = both
        .replace("start_vid", "x")
        .replace("end_vid", "start_vid")
        .replace("pgr:x", "pgr:end_vid");
    assert!(steps(&e, &back).unwrap().is_empty());
    let direct = format!("tt:max_handovers 0 ; {both}");
    assert!(steps(&e, &direct).unwrap().is_empty());
    // One train that goes all the way does not change.
    let short = both.replace("ex:D", "ex:C");
    assert_eq!(
        steps(&e, &short).unwrap(),
        [
            "1 A g1 3 0 1 broad",
            "2 B g2 2 3 1 broad",
            "3 C - 0 5 1 broad"
        ]
    );
}

/// An unbound `?h_from` or `?h_to` is any vehicle; places and vehicles that are not of this
/// call are left out; both tables may be sub-selects.
#[test]
fn places_for_any_vehicle() {
    let e = engine();
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ ex:C ex:terminal 2 . ex:D ex:terminal 1 . ex:Moon ex:terminal 0 .
         ex:narrow ex:axles 1000 . ex:broad ex:axles 1520 }}"
    ))
    .unwrap();
    // The vehicles are stored: a row without a value names one and gives it nothing more.
    let tables = "{ SELECT ?vehicle ?v_property ?v_value WHERE {
            VALUES ?vehicle { ex:broad ex:stored ex:narrow } OPTIONAL { ?vehicle ex:none ?v_value }
        } }
        { SELECT ?h_node ?h_cost WHERE { ?h_node ex:terminal ?h_cost } }";
    let all = |max: &str| {
        let ends = "pgr:start_vid ex:E ; pgr:end_vid ex:A";
        steps(&e, &format!("{max} {ends} . {tables}")).unwrap()
    };
    assert_eq!(
        all(""),
        [
            "1 E g5 5 0 1 narrow",
            "2 D - 1 5 1 narrow",
            "3 D g3 4 6 2 stored",
            "4 C - 2 10 2 stored",
            "5 C g2 2 12 3 broad",
            "6 B g1 3 14 3 broad",
            "7 A - 0 17 3 broad",
        ]
    );
    assert!(all("tt:max_handovers 1 ;").is_empty());
    let unknown = format!(
        "{A_TO_D} pgr:directed true . {VEHICLES}
         VALUES (?h_node ?h_from ?h_to ?h_cost) {{
             (ex:B ex:truck UNDEF 0) (ex:B UNDEF ex:truck 0) (ex:Moon UNDEF UNDEF 0) }}"
    );
    assert!(steps(&e, &unknown).unwrap().is_empty());
}

/// Starts and ends as variables, results of whole routes, and points on edges.
#[test]
fn several_ends_whole_routes_and_points() {
    let e = engine();
    let any = "VALUES (?h_node ?h_cost) { (ex:C 2) (ex:B 1) (ex:p 0.5) }";
    let q = staged(
        "?s ?t ?cost ?edges",
        &format!(
            "pgr:start_vid ?s ; pgr:end_vid ?t ; pgr:agg_cost ?cost ; pgr:route_list ?edges .
             VALUES ?s {{ ex:A ex:D ex:Moon }} VALUES ?t {{ ex:D ex:A ex:E }} {VEHICLES} {any}"
        ),
    );
    assert_eq!(
        rows(&e, &format!("{q} ORDER BY ?s")).unwrap(),
        ["A D 11 g1 g2 g3", "D A 11 g3 g2 g1"]
    );
    // tt:vehicle under the name of the table's column, and a value bound outside.
    let q = staged(
        "?edge ?vehicle",
        &format!("{A_TO_D} pgr:edge ?edge ; tt:vehicle ?vehicle . {VEHICLES} {any}"),
    );
    assert_eq!(
        rows(&e, &format!("{q} ORDER BY ?edge ?vehicle")).unwrap(),
        [
            "- broad",
            "- standard",
            "g1 broad",
            "g2 broad",
            "g3 standard"
        ]
    );
    let only = q.replace("SERVICE", "VALUES ?vehicle { ex:standard } SERVICE");
    assert_eq!(
        rows(&e, &format!("{only} ORDER BY ?edge")).unwrap(),
        ["- standard", "g3 standard"]
    );
    // From the middle of g1 to the middle of g4.
    let points = "{ SELECT ?pid ?edge ?fraction WHERE {
        VALUES (?pid ?edge ?fraction) { (ex:p ex:g1 0.5) (ex:q ex:g4 0.25) } } }";
    let inside = format!("pgr:start_vid ex:p ; pgr:end_vid ex:q . {VEHICLES} {any} {points}");
    assert_eq!(
        steps(&e, &inside).unwrap(),
        [
            "1 p g1 1.5 0 1 broad",
            "2 B - 1 1.5 1 broad",
            "3 B g4 2 2.5 2 standard",
            "4 q - 0 4.5 2 standard",
        ]
    );
}

/// Penalties (#944) steer the route, and stay out of its costs; `tt:result` is what the rules
/// say to the vehicle of the step.
#[test]
fn penalties_by_vehicle() {
    let e = engine();
    let route = |fail: &str| {
        let q = staged(
            "?seq ?node ?edge ?agg ?penalty ?result ?v",
            &format!(
                "{A_TO_D} pgr:seq ?seq ; pgr:node ?node ; pgr:edge ?edge ; pgr:agg_cost ?agg ;
                   tt:penalty ?penalty ; tt:result ?result ; tt:vehicle ?v .
                 VALUES (?vehicle ?v_property ?v_value) {{ (ex:broad ex:axles 1520)
                     (ex:broad ex:load 22) (ex:standard ex:axles 1435) (ex:standard ex:load 9) }}
                 VALUES (?rule ?fail) {{ (ex:gaugeRule UNDEF) (ex:loadRule {fail}) }}
                 {TERMINALS}"
            ),
        );
        rows(&e, &format!("{q} ORDER BY ?seq")).unwrap()
    };
    // g2 is too weak for the load: 2.5 instead of 2, still better than by B.
    assert_eq!(
        route("0.25"),
        [
            "1 A g1 0 0 pass broad",
            "2 B g2 3 0.5 fail broad",
            "3 C - 5 0 - broad",
            "4 C g3 7 0 pass standard",
            "5 D - 11 0 - standard",
        ]
    );
    // 4 instead of 2: by B.
    let by_b = [
        "1 A g1 0 0 pass broad",
        "2 B - 3 0 - broad",
        "3 B g4 4 0 pass standard",
        "4 D - 12 0 - standard",
    ];
    assert_eq!(route("1"), by_b);
    assert_eq!(route("UNDEF"), by_b);
}

/// Each vehicle's network is the one that tt:route keeps for it.
#[test]
fn shares_the_filtered_networks_with_plain_routes() {
    let e = engine();
    let built = || e.last_routing_stats().constraint > Duration::ZERO;
    for axles in [1520, 1435] {
        rows(
            &e,
            &format!(
                "SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
                 [] tt:function tt:route ; tt:rules ex:rules ; {A_TO_D} pgr:edge ?edge .
                 VALUES (?v_property ?v_value) {{ (ex:axles {axles}) }} {EDGES} }} }}"
            ),
        )
        .unwrap();
        assert!(built());
    }
    let both = format!("{A_TO_D} pgr:directed true . {VEHICLES} {TERMINALS}");
    assert_eq!(steps(&e, &both).unwrap().len(), 5);
    assert!(!built());
    let stats = e.last_routing_stats();
    assert!(stats.cache_hit);
    assert_eq!((stats.result_rows, stats.rules_checked), (5, 0));
    // As many as a call takes, which is more than the network keeps.
    let many = |n: usize| {
        let rows: Vec<String> = (0..n)
            .map(|i| format!("(ex:v{i} ex:axles 1520) (ex:v{i} ex:load {i})"))
            .collect();
        let vehicles = VEHICLES.replace('}', &format!("{} }}", rows.join(" ")));
        steps(&e, &both.replace(VEHICLES, &vehicles))
    };
    assert_eq!(many(14).unwrap().len(), 5);
    let error = many(15).unwrap_err();
    assert!(error.contains("at most 16 vehicles, not 17"), "{error}");
}

#[test]
fn errors() {
    let e = engine();
    let both = format!("{A_TO_D} pgr:directed true . {VEHICLES} {TERMINALS}");
    let refused = |inside: &str, why: &str| {
        let error = steps(&e, inside).unwrap_err();
        assert!(error.contains(why), "{error}");
    };
    refused(&both.replace(VEHICLES, ""), "tt:routeStaged takes tt:rules");
    refused(
        &both.replace(TERMINALS, ""),
        "?h_node ?h_from ?h_to ?h_cost",
    );
    refused(&format!("tt:max_handovers -1 ; {both}"), "at least 0");
    refused(&format!("tt:max_handovers 1.5 ; {both}"), "whole number");
    refused(
        &format!("pgr:max_handovers 1 ; {both}"),
        "did you mean tt:max_handovers",
    );
    refused(
        &format!("tt:engine \"ch\" ; {both}"),
        "contraction hierarchy",
    );
    refused(
        &both.replace(" 2) }", " -2) }"),
        "?h_cost is a number of at least 0",
    );
    refused(&both.replace(" 2) }", " UNDEF) }"), "not unbound");
    refused(
        &both.replace(TERMINALS, "VALUES ?h_node { ex:B }"),
        "projects ?h_node ?h_cost",
    );
    // A vehicle that no rule asks anything of could go everywhere unchecked.
    refused(
        &both.replace("ex:axles 1435", "ex:colour 3"),
        "nothing would be checked",
    );
    let route = |extra: &str| {
        let q = staged("?edge", &format!("{A_TO_D} {extra} pgr:edge ?edge ."));
        let q = q.replace("tt:rules ex:rules ;", "");
        rows(&e, &q.replace("tt:routeStaged", "tt:route")).unwrap_err()
    };
    for (extra, why) in [
        ("tt:max_handovers 1 ;", "only for tt:routeStaged"),
        (
            "tt:leg ?leg ;",
            "tt:leg is a result column of tt:routeStaged only",
        ),
        ("tt:vehicle ?v ;", "elsewhere it takes a vehicle"),
    ] {
        let error = route(extra);
        assert!(error.contains(why), "{error}");
    }
    let q = staged("?edge", &both).replace("tt:routeStaged", "pgr:routeStaged");
    let error = rows(&e, &q).unwrap_err();
    assert!(error.contains("did you mean tt:routeStaged?"), "{error}");
}

/// The search holds a table of the network for each vehicle, which counts against the query's
/// memory: past the limit the query fails, and does not answer without a route.
#[test]
fn the_search_counts_against_the_query_memory() {
    const TRACKS: usize = 20_000;
    let mut ttl = String::from("@prefix ex: <http://example.com/> .\n");
    for i in 0..TRACKS {
        writeln!(
            ttl,
            "ex:t{i} a ex:Track ; ex:from ex:n{i} ; ex:to ex:n{} ; ex:len 1 ; ex:gauge 1435 .",
            i + 1
        )
        .unwrap();
    }
    let e = engine();
    e.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let vehicles: String = (0..16)
        .map(|v| format!("(ex:train{v} ex:axles 1435) "))
        .collect();
    let call = format!(
        "pgr:start_vid ex:n0 ; pgr:end_vid ex:n{TRACKS} .
         VALUES (?vehicle ?v_property ?v_value) {{ {vehicles} }}
         VALUES (?h_node ?h_cost) {{ (ex:n5 1) (ex:n50 1) }}"
    );
    let error = steps(&e.with_query_memory(4 << 20), &call).unwrap_err();
    assert!(error.contains("more memory than its limit"), "{error}");
    let route = steps(&e.with_query_memory(256 << 20), &call).unwrap();
    assert_eq!(route.len(), TRACKS + 1);
}
