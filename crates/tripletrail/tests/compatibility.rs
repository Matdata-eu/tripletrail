//! End-to-end tests of SHACL edge filters (`tt:shapes`) and vehicle compatibility rules
//! (`tt:vehicle`, `tt:rules`): trucks on roads with weight, height and length limits,
//! hand-written shapes on tracks, and the RINF profile on a tiny ERA-shaped network.

use std::time::Duration;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::{GraphName, Literal, NamedNode, Quad, Term};
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = r#"
PREFIX ex: <http://example.com/>
PREFIX osm: <https://wiki.openstreetmap.org/wiki/Key:>
PREFIX era: <http://data.europa.eu/949/>
PREFIX sh: <http://www.w3.org/ns/shacl#>
PREFIX compat: <http://w3id.org/tripletrail/compat#>
PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
"#;

fn rows(e: &Engine, q: &str) -> Result<Vec<Vec<Option<String>>>, String> {
    let QueryResults::Solutions(s) = e
        .query(&format!("{PREFIXES}{q}"))
        .map_err(|err| err.to_string())?
    else {
        panic!()
    };
    let vars = s.variables().to_vec();
    s.map(|r| {
        let r = r.map_err(|err| err.to_string())?;
        Ok(vars
            .iter()
            .map(|v| {
                r.get(v).map(|t| match t {
                    Term::NamedNode(n) => n
                        .as_str()
                        .trim_start_matches("http://example.com/")
                        .to_owned(),
                    Term::Literal(l) => l.value().to_owned(),
                    other => other.to_string(),
                })
            })
            .collect())
    })
    .collect()
}

fn graph_iri(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("http://example.com/{local}"))
}

// ---- trucks on roads ----

/// Roads, usable both ways:
///
/// ```text
///   A -s1(1)- B -s2(1)- C -s3(1)- D      s2 passes under a 3.8 m bridge
///             B -s4(2)- E -s5(2)- C      s4: 12 t limit; s5: 15 m limit
///   A -s6(4)- F -s7(4)- D                no limits
/// ```
const ROADS: &str = r#"
@prefix ex: <http://example.com/> .
@prefix osm: <https://wiki.openstreetmap.org/wiki/Key:> .
ex:s1 a ex:Road ; ex:from ex:A ; ex:to ex:B ; ex:len 1 .
ex:s2 a ex:Road ; ex:from ex:B ; ex:to ex:C ; ex:len 1 ; ex:passesUnder ex:lowBridge .
ex:s3 a ex:Road ; ex:from ex:C ; ex:to ex:D ; ex:len 1 ; osm:maxheight 4.5 .
ex:s4 a ex:Road ; ex:from ex:B ; ex:to ex:E ; ex:len 2 ; osm:maxweight 12 .
ex:s5 a ex:Road ; ex:from ex:E ; ex:to ex:C ; ex:len 2 ; osm:maxlength 15 .
ex:s6 a ex:Road ; ex:from ex:A ; ex:to ex:F ; ex:len 4 .
ex:s7 a ex:Road ; ex:from ex:F ; ex:to ex:D ; ex:len 4 .
ex:lowBridge a ex:Bridge ; osm:maxheight 3.8 .

# Vehicles: weight (t), height and length (m).
ex:car   ex:weight 1.5 ; ex:height 1.6 ; ex:length 4.5 .
ex:low   ex:weight 30 ; ex:height 3.5 ; ex:length 12 .
ex:tall  ex:weight 10 ; ex:height 4.0 ; ex:length 10 .
ex:heavy ex:weight 30 ; ex:height 4.0 ; ex:length 10 .
ex:long  ex:weight 10 ; ex:height 4.0 ; ex:length 18 .
"#;

/// The rules: limits on the road itself or, for the height, on a bridge it passes under.
const ROAD_RULES: &str = r#"
@prefix ex: <http://example.com/> .
@prefix osm: <https://wiki.openstreetmap.org/wiki/Key:> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix compat: <http://w3id.org/tripletrail/compat#> .
ex:weightRule a compat:Rule ; compat:vehiclePath ex:weight ; compat:edgePath osm:maxweight ;
    compat:constraint sh:minInclusive .
ex:heightRule a compat:Rule ; compat:vehiclePath ex:height ;
    compat:edgePath [ sh:alternativePath ( osm:maxheight ( ex:passesUnder osm:maxheight ) ) ] ;
    compat:constraint sh:minInclusive .
ex:lengthRule a compat:Rule ; compat:vehiclePath ex:length ; compat:edgePath osm:maxlength ;
    compat:constraint sh:minInclusive .
"#;

const ROAD_EDGES: &str = r#"
{ SELECT ?id ?source ?target ?cost ?reverse_cost WHERE {
    ?id a ex:Road ; ex:from ?source ; ex:to ?target ; ex:len ?cost .
    BIND(?cost AS ?reverse_cost) } }"#;

fn road_engine() -> Engine {
    let e = Engine::new().unwrap();
    e.load(RdfFormat::Turtle, ROADS.as_bytes()).unwrap();
    e.load_into(
        graph_iri("roadRules"),
        RdfFormat::Turtle,
        ROAD_RULES.as_bytes(),
    )
    .unwrap();
    e
}

/// The edges of the route from A to D, under `params`.
fn drive(e: &Engine, params: &str) -> Vec<String> {
    let q = format!(
        r#"SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:route ; pgr:start_vid ex:A ; pgr:end_vid ex:D ; {params}
           pgr:seq ?seq ; pgr:edge ?edge .
        {ROAD_EDGES} }} }} ORDER BY ?seq"#
    );
    rows(e, &q)
        .unwrap_or_else(|err| panic!("{err}\n{q}"))
        .into_iter()
        .filter_map(|r| r[0].clone())
        .collect()
}

fn vehicle(v: &str) -> String {
    format!("tt:vehicle ex:{v} ; tt:rules ex:roadRules ;")
}

/// `tt:compatibilityReport` rows under `params`, as `edge rule path value vehicle_value
/// message` (#952).
fn report(e: &Engine, params: &str, edges: &str) -> Result<Vec<String>, String> {
    let q = format!(
        r#"SELECT ?edge ?rule ?path ?value ?vv ?message WHERE {{
        SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:compatibilityReport ; {params}
           pgr:edge ?edge ; tt:rule ?rule ; tt:path ?path ; tt:value ?value ;
           tt:vehicle_value ?vv ; tt:message ?message .
        {edges} }} }}"#
    );
    // Numbers as the shortest decimal: a store may keep 4.0 as 4.
    let short = |s: &Option<String>| {
        s.as_deref().map_or("-".to_owned(), |s| {
            if let Ok(n) = s.parse::<f64>() {
                return n.to_string();
            }
            s.replace("https://wiki.openstreetmap.org/wiki/Key:", "")
                .replace("http://example.com/", "")
                .replace(['<', '>'], "")
        })
    };
    Ok(rows(e, &q)?
        .iter()
        .map(|r| {
            let mut fields: Vec<String> = r[..5].iter().map(short).collect();
            fields.push(r[5].clone().unwrap_or_default());
            fields.join(" ")
        })
        .collect())
}

#[test]
fn compatibility_report_lists_failing_edges() {
    let e = road_engine();
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    // A 30 t, 4.0 m truck: the 3.8 m bridge over s2 and the 12 t limit of s4.
    assert_eq!(
        sorted(report(&e, &vehicle("heavy"), ROAD_EDGES).unwrap()),
        [
            "s2 heightRule (maxheight|(passesUnder/maxheight)) 3.8 4 height / \
             (maxheight|(passesUnder/maxheight)): the vehicle needs at least 4, the edge has 3.8",
            "s4 weightRule maxweight 12 30 weight / maxweight: the vehicle needs at least 30, the \
             edge has 12",
        ]
    );
    // The query's LIMIT goes into the SERVICE: the report stops at the first row.
    let q = format!(
        r#"SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:compatibilityReport ; {} pgr:edge ?edge .
        {ROAD_EDGES} }} }} LIMIT 1"#,
        vehicle("heavy")
    );
    assert_eq!(rows(&e, &q).unwrap().len(), 1);
    assert_eq!(e.last_routing_stats().result_rows, 1);
    // tt:constraint too, and a car fails no rule.
    let edges = ROAD_EDGES.replace("BIND(?cost", "BIND(?cost AS ?c_len) BIND(?cost");
    let edges = edges.replace("?reverse_cost WHERE", "?reverse_cost ?c_len WHERE");
    assert_eq!(
        sorted(
            report(
                &e,
                &format!("{} tt:constraint \"?c_len < 4\" ;", vehicle("car")),
                &edges
            )
            .unwrap()
        ),
        [
            "s6 - - - - tt:constraint ?c_len < 4 is false",
            "s7 - - - - tt:constraint ?c_len < 4 is false"
        ]
    );
}

/// A vehicle given as a variable (#952): one report per vehicle, each row naming its own.
#[test]
fn compatibility_report_per_vehicle() {
    let e = road_engine();
    let q = |values_inside: bool| {
        let values = "VALUES ?v { ex:heavy ex:long ex:car }";
        let (before, inside) = if values_inside {
            ("", values)
        } else {
            (values, "")
        };
        format!(
            r#"SELECT ?v ?edge ?rule WHERE {{ {before}
            SERVICE <http://w3id.org/tripletrail/pgr> {{ {inside}
            [] tt:function tt:compatibilityReport ; tt:vehicle ?v ; tt:rules ex:roadRules ;
               pgr:edge ?edge ; tt:rule ?rule .
            {ROAD_EDGES} }} }} ORDER BY ?v ?edge"#
        )
    };
    for inside in [true, false] {
        let rows: Vec<String> = rows(&e, &q(inside))
            .unwrap()
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| c.clone().unwrap())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        assert_eq!(
            rows,
            [
                "heavy s2 heightRule",
                "heavy s4 weightRule",
                "long s2 heightRule",
                "long s5 lengthRule",
            ],
            "VALUES inside the SERVICE: {inside}"
        );
    }
    // The routing functions take it too: each vehicle its own route (the last row of each,
    // at the end vertex, has no edge).
    let q = format!(
        r#"SELECT ?v ?edge WHERE {{ VALUES ?v {{ ex:car ex:heavy }}
        SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:route ; pgr:start_vid ex:A ; pgr:end_vid ex:D ;
           tt:vehicle ?v ; tt:rules ex:roadRules ; pgr:seq ?seq ; pgr:edge ?edge .
        {ROAD_EDGES} }} }} ORDER BY ?v ?seq"#
    );
    let routes: Vec<String> = rows(&e, &q)
        .unwrap()
        .iter()
        .filter_map(|r| Some(format!("{} {}", r[0].as_ref()?, r[1].as_ref()?)))
        .collect();
    assert_eq!(
        routes,
        ["car s1", "car s2", "car s3", "heavy s6", "heavy s7"]
    );
}

/// Route mode (#953): with pgr:start_vid and pgr:end_vid, the report routes without the
/// rules and checks the route's edges step by step, while `tt:route` detours.
#[test]
fn compatibility_report_route_mode() {
    let e = road_engine();
    let report = |params: &str| -> Vec<String> {
        let q = format!(
            r#"SELECT ?seq ?edge ?agg ?conforms ?rule WHERE {{
            SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function tt:compatibilityReport ; {} {params}
               pgr:seq ?seq ; pgr:edge ?edge ; pgr:agg_cost ?agg ; tt:conforms ?conforms ;
               tt:rule ?rule .
            {ROAD_EDGES} }} }}"#,
            vehicle("heavy")
        );
        rows(&e, &q)
            .unwrap_or_else(|err| panic!("{err}\n{q}"))
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| {
                        c.as_deref().map_or("-".to_owned(), |s| {
                            s.parse::<f64>().map_or(s.to_owned(), |n| n.to_string())
                        })
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    };
    // The direct route A-B-C-D: s2 fails the height rule; agg_cost is the cost up to the edge.
    assert_eq!(
        report("pgr:start_vid ex:A ; pgr:end_vid ex:D ;"),
        [
            "1 s1 0 true -",
            "2 s2 1 false -",
            "2 s2 1 false heightRule",
            "3 s3 2 true -",
        ]
    );
    // tt:route with the same vehicle takes the long way round.
    assert_eq!(drive(&e, &vehicle("heavy")), ["s6", "s7"]);
    // Through via vertices: A, E, D (agg_cost is that of the whole route).
    assert_eq!(
        report("pgr:via ex:A ; pgr:via ex:E ; pgr:via ex:D ;"),
        [
            "1 s1 0 true -",
            "2 s4 1 false -",
            "2 s4 1 false weightRule",
            "3 s5 3 true -",
            "4 s3 5 true -",
        ]
    );
    // One end alone, or both ends with via vertices, is an error.
    let q = format!(
        r#"SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:compatibilityReport ; pgr:start_vid ex:A ; pgr:edge ?edge .
        {ROAD_EDGES} }} }}"#
    );
    let err = rows(&e, &q).unwrap_err();
    assert!(err.contains("pgr:start_vid and pgr:end_vid"), "{err}");
}

/// An edge with a row per track (#2022): the route's report checks every track, as `tt:route`
/// does, whatever the order of the rows.
#[test]
fn a_route_report_checks_every_track_of_an_edge() {
    const RULES: &str = r#"
        @prefix ex: <http://example.com/> .
        @prefix compat: <http://w3id.org/tripletrail/compat#> .
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        ex:axleRule a compat:Rule ; compat:vehiclePath ex:axle ; compat:edgePath ex:axle ;
          compat:constraint sh:minInclusive ."#;
    const EDGES: &str = "{ SELECT ?id ?source ?target ?cost ?c_track WHERE {
        ?id ex:from ?source ; ex:to ?target ; ex:km ?cost ; ex:track ?c_track } }";
    let ask = |e: &Engine, function: &str, ends: &str, unknown: &str, outputs: &str| {
        let q = format!(
            r#"SELECT ?e ?ok ?track ?v WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
               [] tt:function tt:{function} ; {ends} tt:vehicle ex:loco ; tt:rules ex:rules ;
                  tt:unknown "{unknown}" ; tt:focus "c_track" ; {outputs} . {EDGES} }} }}"#
        );
        rows(e, &q).unwrap_or_else(|err| panic!("{err}\n{q}"))
    };
    let text = |v: &Option<String>| v.clone().unwrap_or("-".to_owned());
    let engine = |data: &str| {
        let e = Engine::new().unwrap();
        let data = format!("@prefix ex: <http://example.com/> . ex:loco ex:axle 22 . {data}");
        e.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
        e.load_into(graph_iri("rules"), RdfFormat::Turtle, RULES.as_bytes())
            .unwrap();
        e
    };
    let ends = "pgr:start_vid ex:n0 ; pgr:end_vid ex:n1 ;";
    // The weak track first and last in the data, and by name.
    for axles in [[25, 18], [18, 25]] {
        let e = engine(&format!(
            "ex:s ex:from ex:n0 ; ex:to ex:n1 ; ex:km 5 ; ex:track ex:t1, ex:t2 .
             ex:t1 ex:axle {} . ex:t2 ex:axle {} .",
            axles[0], axles[1]
        ));
        let weak = if axles[0] == 18 { "t1" } else { "t2" };
        let outputs = "pgr:edge ?e ; tt:conforms ?ok ; tt:focus_node ?track ; tt:value ?v";
        let found: Vec<Vec<String>> = ask(&e, "compatibilityReport", ends, "pass", outputs)
            .iter()
            .map(|r| r.iter().map(text).collect())
            .collect();
        assert_eq!(
            found,
            [["s", "false", "-", "-"], ["s", "false", weak, "18"]],
            "{axles:?}"
        );
        assert!(ask(&e, "route", ends, "pass", "pgr:edge ?e").is_empty());
    }
    // One section at a time: the report has a failing step exactly when `tt:route` finds no way,
    // and without ends exactly the rows of that section say so. 0 is a track without a value.
    let options = [0, 18, 25];
    let mut lists: Vec<Vec<i32>> = vec![Vec::new()];
    for _ in 0..3 {
        let longer = lists.iter().flat_map(|l| {
            options.map(|o| {
                let mut l = l.clone();
                l.push(o);
                l
            })
        });
        lists = lists.iter().cloned().chain(longer).collect();
        lists.sort();
        lists.dedup();
    }
    for list in lists.iter().filter(|l| !l.is_empty()) {
        let mut data = String::new();
        for (i, axle) in list.iter().enumerate() {
            data += &format!(
                "ex:s ex:from ex:n0 ; ex:to ex:n1 ; ex:km 5 ; ex:track ex:t{i} . ex:t{i} a ex:Track . "
            );
            if *axle > 0 {
                data += &format!("ex:t{i} ex:axle {axle} . ");
            }
        }
        let e = engine(&data);
        for unknown in ["pass", "fail"] {
            let open = !ask(&e, "route", ends, unknown, "pgr:edge ?e").is_empty();
            for ends in [ends, ""] {
                let steps = ask(
                    &e,
                    "compatibilityReport",
                    ends,
                    unknown,
                    "pgr:edge ?e ; tt:conforms ?ok",
                );
                assert!(
                    steps.iter().all(|r| text(&r[1]) == open.to_string()),
                    "{list:?}, {unknown}, {ends}: {steps:?}, route {open}"
                );
                assert!(!steps.is_empty() || (ends.is_empty() && open), "{list:?}");
            }
        }
    }
}

/// Roads and vehicles in a named graph (#949): the filter, reading the default graph, would
/// find no vehicle values and route unfiltered; it fails instead, and works with
/// `tt:data_graph` or with the union of all graphs as the default graph.
#[test]
fn vehicles_in_named_graphs() {
    let e = Engine::new().unwrap();
    e.load_into(graph_iri("roads"), RdfFormat::Turtle, ROADS.as_bytes())
        .unwrap();
    e.load_into(
        graph_iri("roadRules"),
        RdfFormat::Turtle,
        ROAD_RULES.as_bytes(),
    )
    .unwrap();
    let in_graph = ROAD_EDGES
        .replace("WHERE {", "WHERE { GRAPH ex:roads {")
        .replace("} }", "} } }");
    let route = |e: &Engine, params: &str, edges: &str| {
        rows(
            e,
            &format!(
                r#"SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
                [] tt:function tt:route ; pgr:start_vid ex:A ; pgr:end_vid ex:D ; {params}
                   pgr:seq ?seq ; pgr:edge ?edge .
                {edges} }} }} ORDER BY ?seq"#
            ),
        )
        .map(|r| {
            r.into_iter()
                .filter_map(|r| r[0].clone())
                .collect::<Vec<_>>()
        })
    };
    let err = route(&e, &vehicle("heavy"), &in_graph).unwrap_err();
    assert!(
        err.contains("tt:vehicle") && err.contains("nothing would be checked"),
        "{err}"
    );
    let with_graph = format!("{} tt:data_graph ex:roads ;", vehicle("heavy"));
    assert_eq!(route(&e, &with_graph, &in_graph).unwrap(), ["s6", "s7"]);
    // The union of all graphs as the default graph: the filter reads every graph.
    e.set_union_default_graph(true);
    assert_eq!(
        route(&e, &vehicle("heavy"), ROAD_EDGES).unwrap(),
        ["s6", "s7"]
    );
    assert_eq!(
        route(&e, &vehicle("car"), ROAD_EDGES).unwrap(),
        ["s1", "s2", "s3"]
    );
}

/// Under the union of all graphs, a triple in two graphs counts once (#949): s1's weight
/// limit, in two graphs, is one value for `sh:maxCount 1`.
#[test]
fn union_reads_a_triple_in_two_graphs_once() {
    let e = Engine::new().unwrap();
    e.load_into(graph_iri("roads"), RdfFormat::Turtle, ROADS.as_bytes())
        .unwrap();
    let limit = b"<http://example.com/s1> <https://wiki.openstreetmap.org/wiki/Key:maxweight> 40 .";
    for g in ["roads", "copy"] {
        e.load_into(graph_iri(g), RdfFormat::Turtle, limit.as_slice())
            .unwrap();
    }
    e.load_into(
        graph_iri("oneWeight"),
        RdfFormat::Turtle,
        b"<http://example.com/One> <http://www.w3.org/ns/shacl#property> [
            <http://www.w3.org/ns/shacl#path> <https://wiki.openstreetmap.org/wiki/Key:maxweight> ;
            <http://www.w3.org/ns/shacl#maxCount> 1 ] ."
            .as_slice(),
    )
    .unwrap();
    e.set_union_default_graph(true);
    let q = format!(
        r#"SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:route ; pgr:start_vid ex:A ; pgr:end_vid ex:D ;
           tt:shapes ex:oneWeight ; tt:shape ex:One ; pgr:seq ?seq ; pgr:edge ?edge .
        {ROAD_EDGES} }} }} ORDER BY ?seq"#
    );
    let edges: Vec<String> = rows(&e, &q)
        .unwrap()
        .into_iter()
        .filter_map(|r| r[0].clone())
        .collect();
    assert_eq!(edges, ["s1", "s2", "s3"]);
    // As the validator reads it: one value.
    use tripletrail::shacl::{DataGraph, StoreGraph};
    let mut values = Vec::new();
    StoreGraph::all(e.store()).objects(
        &graph_iri("s1").into(),
        tripletrail::oxigraph::model::NamedNodeRef::new_unchecked(
            "https://wiki.openstreetmap.org/wiki/Key:maxweight",
        ),
        &mut values,
    );
    assert_eq!(values.len(), 1, "{values:?}");
}

#[test]
fn trucks_take_compatible_roads() {
    let e = road_engine();
    for engine in ["dijkstra", "ch"] {
        let route = |v: &str| drive(&e, &format!("{} tt:engine \"{engine}\" ;", vehicle(v)));
        // Fits everywhere: the short way.
        assert_eq!(route("car"), ["s1", "s2", "s3"], "{engine}");
        // 30 t but low: under the bridge, which has no weight limit.
        assert_eq!(route("low"), ["s1", "s2", "s3"], "{engine}");
        // 4 m is over the 3.8 m bridge: around it, through E.
        assert_eq!(route("tall"), ["s1", "s4", "s5", "s3"], "{engine}");
        // Tall and 30 t: s4's 12 t limit too, so the long way.
        assert_eq!(route("heavy"), ["s6", "s7"], "{engine}");
        // Tall and 18 m: s5's 15 m limit, so the long way.
        assert_eq!(route("long"), ["s6", "s7"], "{engine}");
    }
    // An unknown vehicle has no values: no rule would be checked, which is an error rather
    // than a route that ignores the rules (#949).
    let q = format!(
        r#"SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:route ; pgr:start_vid ex:A ; pgr:end_vid ex:D ; {}
           pgr:edge ?edge . {ROAD_EDGES} }} }}"#,
        vehicle("nobody")
    );
    assert!(
        rows(&e, &q)
            .unwrap_err()
            .contains("nothing would be checked")
    );
}

#[test]
fn compatibility_filters_are_cached_and_invalidated() {
    let e = road_engine();
    assert_eq!(drive(&e, &vehicle("tall")), ["s1", "s4", "s5", "s3"]);
    let first = e.last_routing_stats();
    assert!(first.constraint > Duration::ZERO);
    // Again: the filtered graph is cached with the network.
    assert_eq!(drive(&e, &vehicle("tall")), ["s1", "s4", "s5", "s3"]);
    let stats = e.last_routing_stats();
    assert!(stats.cache_hit);
    assert_eq!(stats.constraint, Duration::ZERO);

    // The vehicle changes: it is 3.6 m now and fits under the bridge.
    e.update(&format!(
        "{PREFIXES} DELETE DATA {{ ex:tall ex:height 4.0 }} ; INSERT DATA {{ ex:tall ex:height 3.6 }}"
    ))
    .unwrap();
    assert_eq!(drive(&e, &vehicle("tall")), ["s1", "s2", "s3"]);
    // The data changes: the bridge is lower.
    e.update(&format!(
        "{PREFIXES} DELETE DATA {{ ex:lowBridge osm:maxheight 3.8 }} ; INSERT DATA {{ ex:lowBridge osm:maxheight 3.5 }}"
    ))
    .unwrap();
    assert_eq!(drive(&e, &vehicle("tall")), ["s1", "s4", "s5", "s3"]);
    // The rules change: no height rule.
    e.update(&format!(
        "{PREFIXES} DELETE WHERE {{ GRAPH ex:roadRules {{ ex:heightRule ?p ?o }} }}"
    ))
    .unwrap();
    assert_eq!(drive(&e, &vehicle("tall")), ["s1", "s2", "s3"]);
}

/// A rule that says a road without a height limit is unknown (#941): the filter takes it as
/// asked, and the report tells it from a failure.
#[test]
fn a_missing_value_can_be_unknown() {
    let e = road_engine();
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ GRAPH ex:roadRules {{
            ex:heightRule compat:whenMissing compat:Unknown }} }}"
    ))
    .unwrap();
    // 4 m: s2's bridge is too low and s3's 4.5 m enough; the others say nothing of a height.
    let with = |unknown: &str| format!("{} {unknown}", vehicle("tall"));
    let strict = "tt:unknown \"fail\" ;";
    for engine in ["dijkstra", "ch"] {
        let drive =
            |unknown: &str| drive(&e, &with(&format!("tt:engine \"{engine}\" ; {unknown}")));
        // Either way in turn: each has a filter of its own.
        for _ in 0..2 {
            assert_eq!(drive(""), ["s1", "s4", "s5", "s3"]);
            assert_eq!(drive("tt:unknown \"pass\" ;"), ["s1", "s4", "s5", "s3"]);
            assert!(drive(strict).is_empty());
        }
    }
    let report = |unknown: &str, params: &str| {
        let q = format!(
            r#"SELECT ?edge ?rule ?result ?conforms ?message WHERE {{
            SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function tt:compatibilityReport ; {} {params} pgr:edge ?edge ; tt:rule ?rule ;
               tt:result ?result ; tt:conforms ?conforms ; tt:message ?message .
            {ROAD_EDGES} }} }}"#,
            with(unknown)
        );
        let mut rows: Vec<String> = rows(&e, &q)
            .unwrap_or_else(|err| panic!("{err}\n{q}"))
            .iter()
            .map(|r| {
                let of = |i: usize| r[i].as_deref().unwrap_or("-");
                let says = of(4).rsplit(", ").next().unwrap();
                format!("{} {} {} {} {says}", of(0), of(1), of(2), of(3))
            })
            .collect();
        rows.sort();
        rows
    };
    assert_eq!(
        report("", ""),
        [
            "s1 heightRule unknown true the edge has none",
            "s2 heightRule fail false the edge has 3.8",
            "s4 heightRule unknown true the edge has none",
            "s5 heightRule unknown true the edge has none",
            "s6 heightRule unknown true the edge has none",
            "s7 heightRule unknown true the edge has none",
        ]
    );
    // Under a filter that takes unknown as a failure, those edges do not conform either.
    assert!(
        report(strict, "")
            .iter()
            .all(|r| r.contains(" false ") && (r.starts_with("s2") || r.contains(" unknown ")))
    );
    // Step by step along a route.
    assert_eq!(
        report("", "pgr:start_vid ex:A ; pgr:end_vid ex:D ;"),
        [
            "s1 - unknown true -",
            "s1 heightRule unknown true the edge has none",
            "s2 - fail false -",
            "s2 heightRule fail false the edge has 3.8",
            "s3 - pass true -",
        ]
    );
    // An edge that fails one rule and is unknown to another: a row of each, and it fails.
    e.update(&format!(
        "{PREFIXES} DELETE DATA {{ ex:tall ex:length 10 }} ; INSERT DATA {{ ex:tall ex:length 18 }}"
    ))
    .unwrap();
    let rows = report("", "");
    let s5: Vec<_> = rows.iter().filter(|r| r.starts_with("s5")).collect();
    assert_eq!(
        s5,
        [
            "s5 heightRule unknown false the edge has none",
            "s5 lengthRule fail false the edge has 15",
        ]
    );
    // What the parameter takes.
    for (params, says) in [
        (with("tt:unknown \"maybe\" ;"), "\"pass\" or \"fail\""),
        (
            "tt:constraint \"1 = 1\" ; tt:unknown \"fail\" ;".to_owned(),
            "tt:rules",
        ),
    ] {
        let err = report_error(&e, &params);
        assert!(err.contains(says), "{err}");
    }
}

/// A road that says a height limit does not apply passes a rule that wants one, and one of a
/// class without signs counts as having the height of its class (#979).
#[test]
fn a_missing_value_can_be_implied() {
    let e = road_engine();
    let update = |u: &str| e.update(&format!("{PREFIXES} {u}")).unwrap();
    // 4 m: s2's bridge is too low, s3's 4.5 m enough. Of the others only s1 says nothing.
    update(
        "INSERT DATA {
            ex:s1 ex:notApplicable osm:maxheight .
            ex:s4 ex:notApplicable osm:maxheight .
            ex:s5 ex:class ex:Motorway . ex:s6 ex:class ex:Alley .
            GRAPH ex:roadRules { ex:heightRule compat:whenMissing compat:Fail ;
                compat:implied
                    [ compat:when [ sh:path ex:notApplicable ; sh:hasValue osm:maxheight ] ] ,
                    [ compat:when [ sh:path ex:class ; sh:hasValue ex:Motorway ] ;
                      compat:value 4.5 ] ,
                    [ compat:when [ sh:path ex:class ; sh:hasValue ex:Alley ] ;
                      compat:value 2.5 ] } }",
    );
    let engines = ["dijkstra", "ch"];
    for engine in engines {
        let params = format!("{} tt:engine \"{engine}\" ;", vehicle("tall"));
        assert_eq!(drive(&e, &params), ["s1", "s4", "s5", "s3"]);
    }
    let report = || {
        let q = format!(
            r#"SELECT ?edge ?path ?value ?message WHERE {{
            SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function tt:compatibilityReport ; {} pgr:edge ?edge ; tt:rule ?rule ;
               tt:path ?path ; tt:value ?value ; tt:message ?message .
            {ROAD_EDGES} }} FILTER(?rule = ex:heightRule) }} ORDER BY ?edge"#,
            vehicle("tall")
        );
        let rows = rows(&e, &q).unwrap_or_else(|err| panic!("{err}\n{q}"));
        let line = |r: &Vec<Option<String>>| {
            assert!(r[1].as_deref().unwrap().contains("maxheight"), "{r:?}");
            let of = |i: usize| r[i].as_deref().unwrap_or("-");
            let says = of(3).rsplit_once(": ").unwrap().1;
            format!("{} {} {says}", of(0), of(2))
        };
        rows.iter().map(line).collect::<Vec<_>>()
    };
    let needs = "the vehicle needs at least 4, the edge has";
    assert_eq!(
        report(),
        [
            format!("s2 3.8 {needs} 3.8"),
            format!("s6 - {needs} none, which counts as 2.5"),
            format!("s7 - {needs} none"),
        ]
    );
    // The data that implies a value is read by the filter: a change asks for another.
    update("DELETE DATA { ex:s4 ex:notApplicable osm:maxheight }");
    for engine in engines {
        let params = format!("{} tt:engine \"{engine}\" ;", vehicle("tall"));
        assert!(drive(&e, &params).is_empty());
    }
    assert_eq!(report()[1], format!("s4 - {needs} none"));
}

/// A road without a limit of its own has that of its district (#943), and one with a limit is
/// not compared with the district's.
#[test]
fn a_missing_value_can_come_from_a_fallback() {
    let e = road_engine();
    let update = |u: &str| e.update(&format!("{PREFIXES} {u}")).unwrap();
    // 4 m: s2's bridge is too low, s3's own 4.5 m enough, though its district's is not.
    update(
        "INSERT DATA {
            ex:s1 ex:district ex:Harbour . ex:s4 ex:district ex:Harbour .
            ex:s5 ex:district ex:Harbour . ex:s3 ex:district ex:Old . ex:s6 ex:district ex:Old .
            ex:Harbour osm:maxheight 4.2 . ex:Old osm:maxheight 2.5 , 3.5 , 5.0 .
            GRAPH ex:roadRules { ex:heightRule compat:whenMissing compat:Fail ;
                compat:fallbackPath ( ex:district osm:maxheight ) } }",
    );
    let engines = ["dijkstra", "ch"];
    for engine in engines {
        let params = format!("{} tt:engine \"{engine}\" ;", vehicle("tall"));
        assert_eq!(drive(&e, &params), ["s1", "s4", "s5", "s3"]);
    }
    let q = format!(
        r#"SELECT ?edge ?path ?value ?message WHERE {{
        SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:compatibilityReport ; {} pgr:edge ?edge ; tt:rule ?rule ;
           tt:path ?path ; tt:value ?value ; tt:message ?message .
        {ROAD_EDGES} }} FILTER(?rule = ex:heightRule) }} ORDER BY ?edge ?value"#,
        vehicle("tall")
    );
    let report: Vec<String> = rows(&e, &q)
        .unwrap_or_else(|err| panic!("{err}\n{q}"))
        .iter()
        .map(|r| {
            let of = |i: usize| r[i].as_deref().unwrap_or("-");
            let district = of(1).contains("district");
            let says = of(3).rsplit(", ").next().unwrap();
            format!("{} {district} {} {says}", of(0), of(2))
        })
        .collect();
    assert_eq!(
        report,
        [
            "s2 false 3.8 the edge has 3.8",
            "s6 true 2.5 the edge has 2.5",
            "s6 true 3.5 the edge has 3.5",
            "s7 false - the edge has none",
        ]
    );
    // A change of the district's limit changes the filter.
    update(
        "DELETE DATA { ex:Harbour osm:maxheight 4.2 } ;
         INSERT DATA { ex:Harbour osm:maxheight 3.9 }",
    );
    for engine in engines {
        let params = format!("{} tt:engine \"{engine}\" ;", vehicle("tall"));
        assert!(drive(&e, &params).is_empty());
    }
}

/// One rules graph at several strictness levels (#1951): a `?rule` sub-select on an annotation of
/// the caller's own chooses the rules, for a route and for the report.
#[test]
fn a_sub_select_chooses_the_rules() {
    let e = road_engine();
    // The truck fails on s2 (height) and s5 (length), and has a weight too for s4.
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ ex:big ex:weight 11 ; ex:height 4.0 ; ex:length 18 .
            GRAPH ex:roadRules {{ ex:heightRule ex:level 1 . ex:weightRule ex:level 2 .
                ex:lengthRule ex:level 3 .
                [] a compat:Rule ; ex:level 9 ; compat:vehiclePath ex:length ;
                    compat:edgePath ex:nothing ; compat:constraint sh:in ;
                    compat:whenMissing compat:Fail }} }}"
    ))
    .unwrap();
    let choose = |rules: &str| {
        format!(
            "{} pgr:directed true . {rules} [] pgr:directed true ;",
            vehicle("big")
        )
    };
    let level = |filter: &str| {
        choose(&format!(
            "{{ SELECT ?rule WHERE {{ GRAPH ex:roadRules {{
                ?rule a compat:Rule ; ex:level ?l FILTER({filter}) }} }} }}"
        ))
    };
    let all = ["s1", "s2", "s3"];
    for engine in ["dijkstra", "ch"] {
        let drive = |p: &str| drive(&e, &format!("{p} tt:engine \"{engine}\" ;"));
        // Each choice in turn, twice: none takes the cached filter of another.
        for _ in 0..2 {
            assert_eq!(drive(&level("?l = 1")), ["s1", "s4", "s5", "s3"]);
            assert_eq!(drive(&level("?l = 2")), all);
            assert_eq!(drive(&level("?l = 3")), all);
            assert_eq!(drive(&level("?l IN (1, 3)")), ["s6", "s7"]);
            assert_eq!(drive(&choose("VALUES ?rule { ex:weightRule }")), all);
            // A rule without a name, which no edge passes; and every rule, as without a choice.
            assert!(drive(&level("?l = 9")).is_empty());
            assert!(drive(&level("true")).is_empty());
            assert!(drive(&vehicle("big")).is_empty());
        }
    }
    let edges = |params: &str| {
        let rows = report(&e, params, ROAD_EDGES).unwrap();
        let mut rows: Vec<String> = rows
            .iter()
            .map(|r| r.split(' ').take(2).collect::<Vec<_>>().join(" "))
            .collect();
        rows.sort();
        rows
    };
    assert_eq!(edges(&level("?l = 1")), ["s2 heightRule"]);
    assert_eq!(
        edges(&level("?l IN (1, 3)")),
        ["s2 heightRule", "s5 lengthRule"]
    );
    // Along the best route without the rules.
    let route = |filter: &str| format!("{} pgr:start_vid ex:A ; pgr:end_vid ex:D ;", level(filter));
    assert_eq!(
        edges(&route("?l = 1"))
            .iter()
            .filter(|r| r.contains("Rule"))
            .count(),
        1
    );
    // What the choice cannot be.
    for (params, says) in [
        (level("?l = 5"), "gives no rule"),
        (
            choose("VALUES ?rule { ex:weightRule ex:nothing }"),
            "nothing>: not a rule",
        ),
        (
            "tt:constraint \"1 = 1\" . VALUES ?rule { ex:weightRule } [] pgr:directed true ;"
                .to_owned(),
            "tt:rules",
        ),
        (
            choose("VALUES ?rule { ex:weightRule } VALUES ?rule { ex:heightRule }"),
            "more than one rules",
        ),
    ] {
        let error = report_error(&e, &params);
        assert!(error.contains(says), "{error}");
    }
}

/// Penalties instead of leaving edges out (#944): the best route for every combination of `?fail`
/// and `?unknown`, against costs worked out by hand. From A to D there are three routes:
///
/// ```text
/// s1 s2 s3      1 + 1 + 1 = 3          s2 fails the height rule
/// s1 s4 s5 s3   1 + 2 + 2 + 1 = 6      s4 fails the weight rule, s5 the length rule
/// s6 s7         4 + 4 = 8
/// ```
///
/// Every road but s2 and s3 is unknown to the height rule.
#[test]
fn rules_can_add_to_the_cost() {
    let e = road_engine();
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ ex:big ex:weight 30 ; ex:height 4.0 ; ex:length 18 .
            GRAPH ex:roadRules {{ ex:heightRule compat:whenMissing compat:Unknown }} }}"
    ))
    .unwrap();
    let rules = |height: &str, weight: &str, length: &str| {
        format!(
            "{} pgr:directed true . VALUES (?rule ?fail ?unknown) {{ (ex:heightRule {height})
                (ex:weightRule {weight} UNDEF) (ex:lengthRule {length} UNDEF) }}
             [] pgr:directed true ;",
            vehicle("big")
        )
    };
    // The steps as `edge cost agg_cost penalty result`, of `function` with its start and end.
    let steps = |function: &str, params: &str| {
        let q = format!(
            r#"SELECT ?path ?edge ?cost ?agg ?penalty ?result WHERE {{
            SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function {function} ; {params}
               pgr:seq ?seq ; pgr:edge ?edge ; pgr:cost ?cost ; pgr:agg_cost ?agg ;
               tt:penalty ?penalty ; tt:result ?result .
            {ROAD_EDGES} }} }} ORDER BY ?seq"#
        );
        rows(&e, &q)
            .unwrap_or_else(|err| panic!("{err}\n{q}"))
            .iter()
            .filter(|r| r[1].is_some())
            .map(|r| {
                let number = |i: usize| r[i].as_ref().unwrap().parse::<f64>().unwrap();
                let penalty = (number(4) * 1e9).round() / 1e9;
                format!(
                    "{} {} {} {penalty} {}",
                    r[1].as_ref().unwrap(),
                    number(2),
                    number(3),
                    r[5].as_ref().unwrap()
                )
            })
            .collect::<Vec<_>>()
    };
    let around = &["s6 4 0 0 unknown", "s7 4 4 0 unknown"][..];
    let strict = "tt:unknown \"fail\" ;";
    let cases: [(&str, &str, &str, &str, &[&str]); 10] = [
        // 3 + 1, 6 + 2 + 2, 8.
        (
            "1 0",
            "1",
            "1",
            "",
            &["s1 1 0 0 unknown", "s2 1 1 1 fail", "s3 1 2 0 pass"],
        ),
        // 3 + 10, 6 + 2 * 0.5 + 2 * 0.4, 8.
        (
            "10 0",
            "0.5",
            "0.4",
            "",
            &[
                "s1 1 0 0 unknown",
                "s4 2 1 1 fail",
                "s5 2 3 0.8 fail",
                "s3 1 5 0 pass",
            ],
        ),
        // 3 + 10, 6 + 2 + 2, 8.
        ("10 0", "1", "1", "", around),
        // Without a number the road is left out: s2 and s5.
        ("UNDEF 0", "0.1", "UNDEF", "", around),
        ("UNDEF UNDEF", "UNDEF", "UNDEF", "", around),
        // 3 + 10 + 1, 6 + 1 + 0.8 + 5, 8 + 8: the penalties of s4 and s5 are of two rules.
        (
            "10 1",
            "0.5",
            "0.4",
            "",
            &[
                "s1 1 0 1 unknown",
                "s4 2 1 3 fail",
                "s5 2 3 2.8 fail",
                "s3 1 5 0 pass",
            ],
        ),
        // Only what is unknown has a price: 6 + 5, 8 + 8.
        (
            "UNDEF 1",
            "0",
            "0",
            "",
            &[
                "s1 1 0 1 unknown",
                "s4 2 1 2 fail",
                "s5 2 3 2 fail",
                "s3 1 5 0 pass",
            ],
        ),
        // Unknown taken as a failure, so with its penalty: 3 + 1 + 1, 6 + 5, 8 + 8.
        (
            "1 UNDEF",
            "0",
            "0",
            strict,
            &["s1 1 0 1 unknown", "s2 1 1 1 fail", "s3 1 2 0 pass"],
        ),
        // ... or left out as one.
        ("UNDEF UNDEF", "0", "0", strict, &[]),
        // A number for ?unknown goes before tt:unknown.
        (
            "UNDEF 0",
            "0",
            "0",
            strict,
            &[
                "s1 1 0 0 unknown",
                "s4 2 1 0 fail",
                "s5 2 3 0 fail",
                "s3 1 5 0 pass",
            ],
        ),
    ];
    let ends = "pgr:start_vid ex:A ; pgr:end_vid ex:D ;";
    for engine in ["dijkstra", "ch"] {
        for (height, weight, length, more, expected) in cases {
            let params = format!(
                "{ends} tt:engine \"{engine}\" ; {more} {}",
                rules(height, weight, length)
            );
            assert_eq!(
                steps("tt:route", &params),
                expected,
                "{engine}: {height}, {weight}, {length} {more}"
            );
        }
    }
    // Without penalties: what the rules say, and nothing added.
    assert_eq!(
        steps("tt:route", &format!("{ends} {}", vehicle("big"))),
        around
    );

    // Leg by leg, and several routes: in the order of their cost with penalties.
    let params = rules("1 0", "0.1", "0.1");
    assert_eq!(
        steps(
            "pgr:pgr_dijkstraVia",
            &format!("pgr:via ex:A , ex:C , ex:D ; {params}")
        ),
        ["s1 1 0 0 unknown", "s2 1 1 1 fail", "s3 1 0 0 pass"]
    );
    let expected = [
        // 3 + 1.
        "s1 1 0 0 unknown",
        "s2 1 1 1 fail",
        "s3 1 2 0 pass",
        // 6 + 0.4.
        "s1 1 0 0 unknown",
        "s4 2 1 0.2 fail",
        "s5 2 3 0.2 fail",
        "s3 1 5 0 pass",
        // 8.
        "s6 4 0 0 unknown",
        "s7 4 4 0 unknown",
    ];
    assert_eq!(
        steps("pgr:pgr_KSP", &format!("{ends} pgr:K 3 ; {params}")),
        expected
    );
    assert_eq!(
        steps(
            "tt:alternativeRoutes",
            &format!("{ends} pgr:K 3 ; tt:max_shared 0.9 ; tt:max_stretch 3 ; {params}")
        ),
        expected
    );
    // The first of them with a bridge that costs too much.
    assert_eq!(
        steps(
            "pgr:pgr_KSP",
            &format!("{ends} pgr:K 1 ; {}", rules("10 0", "0.1", "0.1"))
        ),
        expected[3..7]
    );

    // As a criterion: the shortest with the most to forgive, and so on.
    let pareto = format!(
        r#"SELECT ?list ?cost ?penalty WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:paretoRoutes ; {ends} tt:criteria "cost penalty" ; {params}
           tt:route_list ?list ; tt:total_cost ?cost ; tt:total_penalty ?penalty .
        {ROAD_EDGES} }} }} ORDER BY ?cost"#
    );
    let found: Vec<(f64, f64)> = rows(&e, &pareto)
        .unwrap_or_else(|err| panic!("{err}\n{pareto}"))
        .iter()
        .map(|r| {
            let number = |i: usize| r[i].as_ref().unwrap().parse::<f64>().unwrap();
            (number(1), (number(2) * 1e9).round() / 1e9)
        })
        .collect();
    assert_eq!(found, [(3.0, 1.0), (6.0, 0.4), (8.0, 0.0)]);

    // What does not go together.
    let error = |function: &str, params: &str, columns: &str| {
        let q = format!(
            r#"SELECT * WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function {function} ; {params} {columns} .
            {ROAD_EDGES} }} }}"#
        );
        rows(&e, &q).expect_err(&q)
    };
    let route = format!("{ends} {params}");
    for (function, params, columns, says) in [
        (
            "pgr:pgr_dijkstraCost",
            route.clone(),
            "pgr:agg_cost ?c",
            "?fail and ?unknown are penalties",
        ),
        (
            "tt:compatibilityReport",
            params.clone(),
            "pgr:edge ?edge",
            "?fail and ?unknown are penalties",
        ),
        (
            "tt:paretoRoutes",
            format!("tt:criteria \"cost\" ; {route}"),
            "tt:total_cost ?c",
            "add penalty to tt:criteria",
        ),
        (
            "tt:paretoRoutes",
            format!("{ends} tt:criteria \"cost penalty\" ; {}", vehicle("big")),
            "tt:total_cost ?c",
            "the criterion penalty needs",
        ),
        (
            "tt:route",
            format!("{ends} {}", rules("-1 0", "1", "1")),
            "pgr:edge ?edge",
            "?fail is a penalty",
        ),
        (
            "tt:route",
            format!("{ends} {}", rules("1 \"much\"", "1", "1")),
            "pgr:edge ?edge",
            "?unknown is a penalty",
        ),
        (
            "tt:route",
            format!("{ends} {}", rules("1 0) (ex:heightRule 2 0", "1", "1")),
            "pgr:edge ?edge",
            "two different penalties",
        ),
        (
            "tt:route",
            ends.to_owned(),
            "tt:result ?r",
            "tt:result is what",
        ),
        (
            "pgr:pgr_drivingDistance",
            format!("pgr:start_vid ex:A ; pgr:distance 3 ; {}", vehicle("big")),
            "tt:penalty ?p",
            "tt:penalty is a result column of tt:route",
        ),
    ] {
        let error = error(function, &params, columns);
        assert!(error.contains(says), "{error}");
    }
}

/// What each rule says is checked once per vehicle, whatever is asked of it (#944), and again
/// after a write that can change it.
#[test]
fn strictness_levels_share_one_check_of_the_rules() {
    let e = road_engine();
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ ex:big ex:weight 30 ; ex:height 4.0 ; ex:length 18 .
            ex:same ex:weight 30 ; ex:height 4.0 ; ex:length 10 }}"
    ))
    .unwrap();
    let ask = |v: &str, rules: &str| {
        let params = format!(
            "{} pgr:directed true . VALUES (?rule ?fail) {{ {rules} }} [] pgr:directed true ;",
            vehicle(v)
        );
        (drive(&e, &params), e.last_routing_stats().rules_checked)
    };
    let route = |edges: &[&str]| edges.iter().map(|&s| s.to_owned()).collect::<Vec<_>>();
    let (direct, detour, around) = (
        route(&["s1", "s2", "s3"]),
        route(&["s1", "s4", "s5", "s3"]),
        route(&["s6", "s7"]),
    );
    let all = "(ex:heightRule UNDEF) (ex:weightRule UNDEF) (ex:lengthRule UNDEF)";
    assert_eq!(ask("big", all), (around.clone(), 3));
    let two = "(ex:heightRule UNDEF) (ex:weightRule 0.1) (ex:lengthRule 0.1)";
    assert_eq!(ask("big", two), (detour.clone(), 0));
    assert_eq!(ask("big", "(ex:weightRule UNDEF)"), (direct.clone(), 0));
    // Another vehicle shares what it has in common: all but the length.
    assert_eq!(ask("same", all), (around.clone(), 1));
    assert_eq!(ask("same", two).1, 0);
    // The bridge is raised.
    e.update(&format!(
        "{PREFIXES} DELETE DATA {{ ex:lowBridge osm:maxheight 3.8 }} ;
         INSERT DATA {{ ex:lowBridge osm:maxheight 4.2 }}"
    ))
    .unwrap();
    assert_eq!(ask("big", all), (direct, 3));
}

/// Rules that no edge has a value for are a mistake in the query, nearly always a missing
/// `tt:focus`: the answer is what it was, and its user is told (#2029).
#[test]
fn rules_without_any_value_to_compare_are_told() {
    use tripletrail::geo::{MixedCrs, noting_mixed_crs};
    let e = Engine::new().unwrap();
    // The gauge is on the tracks, the width on the station of only one of the sections.
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{
            ex:p a ex:Section ; ex:from ex:A ; ex:to ex:B ; ex:len 1 .
            ex:q a ex:Section ; ex:from ex:B ; ex:to ex:C ; ex:len 1 .
            ex:p1 ex:trackOf ex:p ; ex:gauge 1000 . ex:q1 ex:trackOf ex:q ; ex:gauge 1435 .
            ex:q ex:station [ ex:width 3 ] .
            ex:tram ex:gauge 1000 ; ex:width 2.5 .
            GRAPH ex:gauges {{ ex:gaugeRule a compat:Rule ; compat:constraint sh:hasValue ;
                compat:vehiclePath ex:gauge ; compat:edgePath ex:gauge }}
            GRAPH ex:elsewhere {{ ex:fallbackRule a compat:Rule ; compat:constraint sh:minInclusive ;
                compat:vehiclePath ex:width ; compat:edgePath ex:width ;
                compat:fallbackPath ( ex:station ex:width ) }}
            GRAPH ex:strict {{ ex:strictRule a compat:Rule ; compat:constraint sh:hasValue ;
                compat:vehiclePath ex:gauge ; compat:edgePath ex:gauge ;
                compat:whenMissing compat:Fail }}
        }}"
    ))
    .unwrap();
    let ends = "pgr:start_vid ex:A ; pgr:end_vid ex:C ;";
    let ask_between = |ends: &str, function: &str, rules: &str, focus: &str| {
        let q = format!(
            r#"SELECT ?edge {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
                [] tt:function {function} ; {ends} tt:vehicle ex:tram ; tt:rules ex:{rules} ;
                   {focus} pgr:edge ?edge .
                {{ SELECT ?id ?source ?target ?cost ?c_track {{
                    ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:len ?cost .
                    ?c_track ex:trackOf ?id }} }} }} FILTER(BOUND(?edge)) }}"#
        );
        let notes = std::sync::Arc::new(MixedCrs::default());
        let found = noting_mixed_crs(Some(notes.clone()), || rows(&e, &q).unwrap());
        (found.len(), notes.warning())
    };
    let ask = |function: &str, rules: &str, focus: &str| ask_between(ends, function, rules, focus);
    let track = "tt:focus \"c_track\" ;";
    let route = "tt:route";
    // Without the focus, every section passes. A kept filter tells it again.
    for _ in 0..2 {
        let (edges, warning) = ask(route, "gauges", "");
        let warning = warning.expect("a warning");
        assert_eq!(edges, 2);
        for part in [
            "<http://example.com/gauges>",
            "<http://example.com/gauge> of ?id",
            "tt:focus",
        ] {
            assert!(warning.contains(part), "{warning}");
        }
    }
    assert_eq!(ask(route, "gauges", track), (0, None));
    // The report, with and without a route.
    for ends in ["", ends] {
        let report = |focus| ask_between(ends, "tt:compatibilityReport", "gauges", focus).1;
        assert!(report("").is_some());
        assert_eq!(report(track), None);
    }
    // Rules that refuse an edge without a value have compared nothing either.
    let (edges, warning) = ask(route, "strict", "");
    assert!(edges == 0 && warning.is_some());
    // One section has a value, at the fallback path: enough. The tracks have none.
    assert_eq!(ask(route, "elsewhere", ""), (2, None));
    let (edges, warning) = ask(route, "elsewhere", track);
    let warning = warning.expect("a warning");
    assert_eq!(edges, 2);
    assert!(warning.contains("?c_track (tt:focus)"), "{warning}");
    // A write that gives a section a gauge ends it.
    e.update(&format!("{PREFIXES} INSERT DATA {{ ex:p ex:gauge 1000 }}"))
        .unwrap();
    assert_eq!(ask(route, "gauges", ""), (2, None));
}

/// What a vehicle's value stands for (#980), on roads that want a toll transponder (#978) and
/// roads that take trailers, some only with a permit.
#[test]
fn options_say_what_a_vehicle_value_accepts() {
    let e = road_engine();
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{
            ex:s2 ex:requiresTransponder true ; ex:trailers ex:Yes .
            ex:s3 ex:requiresTransponder false ; ex:trailers ex:Yes .
            ex:s4 ex:trailers ex:WithPermit . ex:s6 ex:trailers ex:No .
            ex:with ex:hasTransponder true . ex:without ex:hasTransponder false .
            ex:solo ex:hasTransponder true ; ex:trailer ex:NoTrailer .
            ex:pulling ex:hasTransponder false ; ex:trailer ex:Trailer .
            GRAPH ex:tollRules {{
                ex:transponder a compat:Rule ; compat:constraint sh:in ;
                    compat:vehiclePath ex:hasTransponder ;
                    compat:edgePath ex:requiresTransponder ;
                    compat:option [ compat:choice true ; compat:anyEdge true ] ,
                                  [ compat:choice false ; compat:accepts false ] .
                ex:trailerRule a compat:Rule ; compat:constraint sh:in ;
                    compat:vehiclePath ex:trailer ; compat:edgePath ex:trailers ;
                    compat:option [ compat:choice ex:NoTrailer ; compat:anyEdge true ] ,
                                  [ compat:choice ex:Trailer ; compat:accepts ex:Yes ;
                                    compat:maybe ex:WithPermit ] }} }}"
    ))
    .unwrap();
    let with = |v: &str, more: &str| format!("tt:vehicle ex:{v} ; tt:rules ex:tollRules ; {more}");
    for engine in ["dijkstra", "ch"] {
        let drive =
            |v: &str, more: &str| drive(&e, &with(v, &format!("tt:engine \"{engine}\" ; {more}")));
        // With a transponder every road; without, not s2, which needs one.
        assert_eq!(drive("with", ""), ["s1", "s2", "s3"]);
        assert_eq!(drive("solo", "tt:unknown \"fail\" ;"), ["s1", "s2", "s3"]);
        assert_eq!(drive("without", ""), ["s1", "s4", "s5", "s3"]);
        // A trailer needs a permit on s4, and may not go on s6.
        assert_eq!(drive("pulling", ""), ["s1", "s4", "s5", "s3"]);
        assert!(drive("pulling", "tt:unknown \"fail\" ;").is_empty());
    }
    let report = |v: &str| {
        let q = format!(
            r#"SELECT ?edge ?result ?conforms ?vv ?message WHERE {{
            SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function tt:compatibilityReport ; {} pgr:edge ?edge ; tt:result ?result ;
               tt:conforms ?conforms ; tt:vehicle_value ?vv ; tt:message ?message .
            {ROAD_EDGES} }} }} ORDER BY ?edge ?result"#,
            with(v, "")
        );
        let rows = rows(&e, &q).unwrap_or_else(|err| panic!("{err}\n{q}"));
        let line = |r: Vec<Option<String>>| r.into_iter().flatten().collect::<Vec<_>>().join(" ");
        rows.into_iter().map(line).collect::<Vec<_>>()
    };
    assert!(report("with").is_empty() && report("solo").is_empty());
    let transponder = "s2 fail false false hasTransponder / requiresTransponder: \
        the vehicle needs only values among false, the edge has true";
    assert_eq!(report("without"), [transponder]);
    let trailer = "Trailer trailer / trailers: \
        the vehicle needs only values among Yes, WithPermit (maybe), the edge has";
    assert_eq!(
        report("pulling"),
        [
            transponder.to_owned(),
            format!("s4 unknown true {trailer} WithPermit"),
            format!("s6 fail false {trailer} No"),
        ]
    );
    // The vehicle's value may come from the query, and the rules may change.
    let given = "tt:rules ex:tollRules ; pgr:start_vid ex:A ; pgr:end_vid ex:D";
    let count = |value: &str| {
        let q = format!(
            r#"SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function tt:route ; {given} ; pgr:seq ?seq ; pgr:edge ?edge .
            VALUES (?v_property ?v_value) {{ (ex:hasTransponder {value}) }}
            {ROAD_EDGES} }} FILTER(BOUND(?edge)) }}"#
        );
        rows(&e, &q)
            .unwrap_or_else(|err| panic!("{err}\n{q}"))
            .len()
    };
    assert_eq!((count("true"), count("false")), (3, 4));
    e.update(&format!(
        "{PREFIXES} DELETE {{ GRAPH ex:tollRules {{ ?o compat:accepts false }} }}
         INSERT {{ GRAPH ex:tollRules {{ ?o compat:anyEdge true }} }}
         WHERE {{ GRAPH ex:tollRules {{ ?o compat:choice false }} }}"
    ))
    .unwrap();
    assert_eq!((count("true"), count("false")), (3, 3));
}

/// The error of a report under `params`.
fn report_error(e: &Engine, params: &str) -> String {
    report(e, params, ROAD_EDGES).unwrap_err()
}

/// The rows of a vehicle given in the query (#942).
fn given(rows: &str) -> String {
    format!(
        "tt:rules ex:roadRules . VALUES (?v_property ?v_value) {{ {rows} }} [] pgr:directed true ;"
    )
}

const HEAVY: &str = "(ex:weight 30) (ex:height 4.0) (ex:length 10)";

/// A vehicle that is only in the query (#942), as `VALUES` or a sub-select.
#[test]
fn a_vehicle_given_in_the_query() {
    let e = road_engine();
    for engine in ["dijkstra", "ch"] {
        let route = |rows: &str| drive(&e, &format!("{} tt:engine \"{engine}\" ;", given(rows)));
        assert_eq!(route(HEAVY), ["s6", "s7"], "{engine}");
        assert_eq!(
            route("(ex:weight 10) (ex:height 4.0)"),
            ["s1", "s4", "s5", "s3"],
            "{engine}"
        );
        assert_eq!(route("(ex:height 1.6)"), ["s1", "s2", "s3"], "{engine}");
    }
    // Calculated values: a train's weight is the sum of its parts.
    let select = "tt:rules ex:roadRules .
        { SELECT ?v_property (SUM(?w) AS ?v_value) WHERE {
            VALUES (?v_property ?part) { (ex:weight ex:car) (ex:weight ex:tall) }
            ?part ex:weight ?w } GROUP BY ?v_property } [] pgr:directed true ;";
    assert_eq!(drive(&e, select), ["s1", "s2", "s3"]);
    // The report names the values given.
    let mut failing: Vec<String> = report(&e, &given(HEAVY), ROAD_EDGES)
        .unwrap()
        .iter()
        .map(|r| r.split(' ').take(2).collect::<Vec<_>>().join(" "))
        .collect();
    failing.sort();
    assert_eq!(failing, ["s2 heightRule", "s4 weightRule"]);
}

/// For a vehicle that is stored too, a property given in the query replaces its stored values;
/// the others are read from the store (#942).
#[test]
fn a_given_value_replaces_the_stored_one() {
    let e = road_engine();
    let with = |v: &str, rows: &str| format!("tt:vehicle ex:{v} ; {}", given(rows));
    // Tall, and now light: over s4, still not under the bridge.
    assert_eq!(
        drive(&e, &with("heavy", "(ex:weight 10)")),
        ["s1", "s4", "s5", "s3"]
    );
    // Lowered too.
    assert_eq!(
        drive(&e, &with("heavy", "(ex:weight 10) (ex:height 3)")),
        ["s1", "s2", "s3"]
    );
    // The stored vehicle is as it was.
    assert_eq!(drive(&e, &vehicle("heavy")), ["s6", "s7"]);
}

/// Several vehicles in one query (#942): `?vehicle` says whose value a row is, and
/// `tt:vehicle` which of them to route: one, or one run for each. No row comes twice.
#[test]
fn several_vehicles_given_in_the_query() {
    let e = road_engine();
    let rows_of = |vehicle: &str, extra: &str| {
        let q = format!(
            r#"SELECT ?v ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{ {extra}
            [] tt:function tt:route ; pgr:start_vid ex:A ; pgr:end_vid ex:D ;
               tt:vehicle {vehicle} ; tt:rules ex:roadRules ; pgr:seq ?seq ; pgr:edge ?edge .
            VALUES (?vehicle ?v_property ?v_value) {{
                (ex:van ex:weight 3) (ex:van ex:height 2.5)
                (ex:crane ex:weight 48) (ex:crane ex:height 4.0) }}
            {ROAD_EDGES} }} }} ORDER BY ?v ?seq"#
        );
        rows(&e, &q).map(|r| {
            r.iter()
                .filter_map(|r| {
                    let v = r[0].clone().unwrap_or_default();
                    Some(format!("{v} {}", r[1].as_ref()?).trim().to_owned())
                })
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(rows_of("ex:crane", "").unwrap(), ["s6", "s7"]);
    assert_eq!(
        rows_of("?v", "").unwrap(),
        ["crane s6", "crane s7", "van s1", "van s2", "van s3"]
    );
    // Named by a VALUES block of its own: those, and a stored one among them.
    assert_eq!(
        rows_of("?v", "VALUES ?v { ex:van ex:heavy }").unwrap(),
        ["heavy s6", "heavy s7", "van s1", "van s2", "van s3"]
    );
    // The parameter's variable may be ?vehicle itself.
    let q = format!(
        r#"SELECT ?vehicle (COUNT(?edge) AS ?n) WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:route ; pgr:start_vid ex:A ; pgr:end_vid ex:D ;
           tt:vehicle ?vehicle ; tt:rules ex:roadRules ; pgr:edge ?edge .
        VALUES (?vehicle ?v_property ?v_value) {{
            (ex:van ex:weight 3) (ex:van ex:height 2.5) (ex:crane ex:weight 48) (ex:crane ex:height 4.0) }}
        {ROAD_EDGES} }} }} GROUP BY ?vehicle ORDER BY ?vehicle"#
    );
    let counts: Vec<_> = rows(&e, &q)
        .unwrap()
        .into_iter()
        .map(|r| r.into_iter().map(Option::unwrap).collect::<Vec<_>>())
        .collect();
    assert_eq!(counts, [["crane", "2"], ["van", "3"]]);
}

#[test]
fn errors_of_a_vehicle_given_in_the_query() {
    let e = road_engine();
    let fails = |params: &str, says: &str| {
        let err = report(&e, params, ROAD_EDGES).unwrap_err();
        assert!(err.contains(says), "{params}: {err}");
    };
    // Values no rule compares would route without a check.
    fails(&given("(ex:colour 3)"), "nothing would be checked");
    fails(&given(""), "nothing would be checked");
    fails(&given("(\"weight\" 3)"), "?v_property");
    fails(
        "tt:constraint \"1 = 1\" . VALUES (?v_property ?v_value) { (ex:weight 3) } [] pgr:directed true ;",
        "tt:rules",
    );
    // Rows of named vehicles, and none named.
    fails(
        "tt:rules ex:roadRules . VALUES (?vehicle ?v_property ?v_value) { (ex:van ex:weight 3) }
         [] pgr:directed true ;",
        "tt:vehicle",
    );
}

/// The filtered network is kept by the vehicle's values (#942), so vehicles with the same
/// values share it, and a write to another vehicle leaves it.
#[test]
fn filters_are_kept_by_the_vehicles_values() {
    let e = road_engine();
    let built = |params: &str| {
        drive(&e, params);
        e.last_routing_stats().constraint > Duration::ZERO
    };
    assert!(built(&given(HEAVY)));
    assert!(!built(&given(HEAVY)));
    // In another order, and under a name.
    assert!(!built(&given(
        "(ex:length 10) (ex:height 4.0) (ex:weight 30)"
    )));
    assert!(!built(&format!("tt:vehicle ex:mine ; {}", given(HEAVY))));
    // Next to shapes too.
    let shape = b"@prefix ex: <http://example.com/> . @prefix sh: <http://www.w3.org/ns/shacl#> .
        ex:HasStart a sh:NodeShape ; sh:property [ sh:path ex:from ; sh:minCount 1 ] .";
    e.load_into(graph_iri("starts"), RdfFormat::Turtle, shape.as_slice())
        .unwrap();
    let both = format!(
        "tt:shapes ex:starts ; tt:shape ex:HasStart ; {}",
        given(HEAVY)
    );
    assert!(built(&both));
    assert!(!built(&both));
    // A stored vehicle, and another with the same values.
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ ex:twin ex:weight 30 ; ex:height 4.0 ; ex:length 10 }}"
    ))
    .unwrap();
    built(&vehicle("heavy"));
    assert!(!built(&vehicle("twin")));
    // A write to another vehicle keeps it: no edge has an ex:weight.
    // (Loaded, as the Oxigraph store does not say what an update changed.)
    e.load_quads([Quad::new(
        graph_iri("twin"),
        graph_iri("weight"),
        Literal::from(40),
        GraphName::DefaultGraph,
    )])
    .unwrap();
    assert!(!built(&vehicle("heavy")));
    assert!(built(&vehicle("twin")));
    // What the rules read of the edges still drops it.
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ ex:s7 osm:maxheight 3 }}"
    ))
    .unwrap();
    assert!(built(&vehicle("heavy")));
}

/// The filters used last are kept, and their memory counts in the network cache's (#942).
#[test]
fn filters_in_use_are_kept_and_counted() {
    let e = road_engine();
    let built = |weight: usize| {
        drive(&e, &given(&format!("(ex:weight {weight})")));
        e.last_routing_stats().constraint > Duration::ZERO
    };
    assert!(built(1));
    let one = e.networks().bytes();
    for w in 2..20 {
        assert!(built(w));
        // Used again after each other one, so never the oldest.
        assert!(!built(1), "after {w}");
    }
    assert!(!built(19));
    assert!(e.networks().bytes() > one);
    // Over the budget, only the filter in use stays.
    e.networks().set_budget(1);
    built(30);
    assert!(!built(30));
    assert!(built(1));
    assert!(built(30));
}

#[test]
fn compiled_shapes_can_be_materialised() {
    let e = road_engine();
    let shapes = r#"SELECT ?s ?p ?o WHERE { SERVICE <http://w3id.org/tripletrail/pgr> {
        [] tt:function tt:compatibilityShapes ; tt:vehicle ex:heavy ; tt:rules ex:roadRules ;
           tt:shape ex:HeavyShape ; tt:subject ?s ; tt:predicate ?p ; tt:object ?o . } }"#;
    let triples = rows(&e, shapes).unwrap();
    let has = |p: &str, o: &str| {
        triples
            .iter()
            .any(|t| t[1].as_deref() == Some(p) && t[2].as_deref() == Some(o))
    };
    assert!(has("http://www.w3.org/ns/shacl#minInclusive", "30"));
    // (4.0 as written, or as Oxigraph's store writes the decimal)
    assert!(
        has("http://www.w3.org/ns/shacl#minInclusive", "4.0")
            || has("http://www.w3.org/ns/shacl#minInclusive", "4")
    );
    assert!(has(
        "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
        "http://www.w3.org/ns/shacl#NodeShape"
    ));
    // Into a named graph, then used as plain shapes: the same route.
    e.update(&format!(
        r#"{PREFIXES} INSERT {{ GRAPH ex:heavyShapes {{ ?s ?p ?o }} }} WHERE {{
        SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:compatibilityShapes ; tt:vehicle ex:heavy ; tt:rules ex:roadRules ;
           tt:shape ex:HeavyShape ; tt:subject ?s ; tt:predicate ?p ; tt:object ?o . }} }}"#
    ))
    .unwrap();
    assert_eq!(
        drive(&e, "tt:shapes ex:heavyShapes ; tt:shape ex:HeavyShape ;"),
        ["s6", "s7"]
    );
}

/// Weight classes, ordered by a rank (the tonnes each allows), named on the roads; a vehicle
/// gives its class, or its weight.
const CLASSES: &str = r#"
@prefix ex: <http://example.com/> .
ex:s2 ex:weightClass ex:W7_5 .
ex:s5 ex:weightClass ex:W12 .
ex:van ex:weightClass ex:W3_5 .
ex:lorry ex:weightClass ex:W12 .
"#;

const CLASS_RULES: &str = r#"
@prefix ex: <http://example.com/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix compat: <http://w3id.org/tripletrail/compat#> .
ex:W3_5 ex:tonnes 3.5 . ex:W7_5 ex:tonnes 7.5 . ex:W12 ex:tonnes 12 . ex:W40 ex:tonnes 40 .
ex:classRule a compat:Rule ; compat:vehiclePath ex:weightClass ; compat:edgePath ex:weightClass ;
    compat:constraint sh:minInclusive ; compat:rank ex:tonnes .
ex:weightClassRule a compat:Rule ; compat:vehiclePath ex:weight ; compat:edgePath ex:weightClass ;
    compat:constraint sh:minInclusive ; compat:rank ex:tonnes .
"#;

#[test]
fn weight_classes_are_ordered() {
    let e = road_engine();
    e.load(RdfFormat::Turtle, CLASSES.as_bytes()).unwrap();
    e.load_into(
        graph_iri("classRules"),
        RdfFormat::Turtle,
        CLASS_RULES.as_bytes(),
    )
    .unwrap();
    let route = |v: &str| drive(&e, &format!("tt:vehicle ex:{v} ; tt:rules ex:classRules ;"));
    // 3.5 t class: s2's 7.5 t class is above it.
    assert_eq!(route("van"), ["s1", "s2", "s3"]);
    // 12 t class: not on s2, s5's 12 t class is enough.
    assert_eq!(route("lorry"), ["s1", "s4", "s5", "s3"]);
    // 30 t by weight against the classes' tonnes: neither s2 nor s5.
    assert_eq!(route("heavy"), ["s6", "s7"]);
}

// ---- hand-written shapes ----

/// Tracks, usable both ways (as in the rail routing tests):
///
/// ```text
///   a -t1- b -t2- c -t3- d      (1 each; t3 not electrified)
///         b -t4- e -t5- d       (2 each)
///   a -t6- d                    (10, broad gauge)
/// ```
const TRACKS: &str = r#"
@prefix ex: <http://example.com/> .
ex:t1 a ex:Track ; ex:from ex:a ; ex:to ex:b ; ex:len 1 ; ex:gauge 1435 ; ex:electrified true .
ex:t2 a ex:Track ; ex:from ex:b ; ex:to ex:c ; ex:len 1 ; ex:gauge 1435 ; ex:electrified true .
ex:t3 a ex:Track ; ex:from ex:c ; ex:to ex:d ; ex:len 1 ; ex:gauge 1435 .
ex:t4 a ex:Track ; ex:from ex:b ; ex:to ex:e ; ex:len 2 ; ex:gauge 1435 ; ex:electrified true .
ex:t5 a ex:MainTrack ; ex:from ex:e ; ex:to ex:d ; ex:len 2 ; ex:gauge 1435 ; ex:electrified true .
ex:t6 a ex:Track ; ex:from ex:a ; ex:to ex:d ; ex:len 10 ; ex:gauge 1668 ; ex:electrified true .
ex:MainTrack <http://www.w3.org/2000/01/rdf-schema#subClassOf> ex:Track .
"#;

const SHAPES: &str = r#"
@prefix ex: <http://example.com/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
# Every track (t5 through its subclass): standard gauge, electrified.
ex:Electric a sh:NodeShape ; sh:targetClass ex:Track ;
    sh:property [ sh:path ex:gauge ; sh:hasValue 1435 ] ;
    sh:property [ sh:path ex:electrified ; sh:minCount 1 ; sh:in ( true ) ] .
# Without targets: only used when named with tt:shape.
ex:Broad a sh:NodeShape ; sh:property [ sh:path ex:gauge ; sh:minInclusive 1500 ] .
"#;

fn track_engine() -> Engine {
    let e = Engine::new().unwrap();
    e.load(RdfFormat::Turtle, TRACKS.as_bytes()).unwrap();
    e.load_into(graph_iri("shapes"), RdfFormat::Turtle, SHAPES.as_bytes())
        .unwrap();
    e
}

/// The edges of the route from a to d, under `params`; `edges` is the edge sub-select.
fn ride(e: &Engine, params: &str, edges: &str) -> Result<Vec<String>, String> {
    Ok(rows(
        e,
        &format!(
            r#"SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:route ; pgr:start_vid ex:a ; pgr:end_vid ex:d ; {params}
           pgr:seq ?seq ; pgr:edge ?edge .
        {edges} }} }} ORDER BY ?seq"#
        ),
    )?
    .into_iter()
    .filter_map(|r| r[0].clone())
    .collect())
}

const TRACK_EDGES: &str = r#"
{ SELECT ?id ?source ?target ?cost ?reverse_cost WHERE {
    ?id ex:from ?source ; ex:to ?target ; ex:len ?cost . BIND(?cost AS ?reverse_cost) } }"#;

/// Edges named apart from their tracks, with the track as a column.
const SEGMENT_EDGES: &str = r#"
{ SELECT ?id ?source ?target ?cost ?reverse_cost ?c_track WHERE {
    ?c_track ex:from ?source ; ex:to ?target ; ex:len ?cost . BIND(?cost AS ?reverse_cost)
    BIND(IRI(CONCAT(STR(?c_track), "-seg")) AS ?id) } }"#;

/// The report on hand-written shapes: the rule is the failing shape, here a property shape of
/// `ex:Electric` (a blank node); the focus node is the `tt:focus` column.
#[test]
fn compatibility_report_on_shapes() {
    let e = track_engine();
    let q = format!(
        r#"SELECT ?edge ?focus ?path ?value WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:compatibilityReport ; tt:shapes ex:shapes ; tt:focus "c_track" ;
           pgr:edge ?edge ; tt:focus_node ?focus ; tt:rule ?rule ; tt:path ?path ;
           tt:value ?value .
        {SEGMENT_EDGES} }} }} ORDER BY ?edge ?path"#
    );
    let got: Vec<String> = rows(&e, &q)
        .unwrap()
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| c.clone().unwrap_or("-".into()))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    assert_eq!(got, ["t3-seg t3 electrified -", "t6-seg t6 gauge 1668",]);
}

#[test]
fn shapes_filter_edges() {
    let e = track_engine();
    assert_eq!(ride(&e, "", TRACK_EDGES).unwrap(), ["t1", "t2", "t3"]);
    for engine in ["dijkstra", "ch"] {
        // By the shapes' targets: t3 is not electrified, t6 is broad gauge.
        let p = format!("tt:shapes ex:shapes ; tt:engine \"{engine}\" ;");
        assert_eq!(ride(&e, &p, TRACK_EDGES).unwrap(), ["t1", "t4", "t5"]);
        // A named shape, whatever its targets: only t6 is broad.
        let p = format!("tt:shapes ex:shapes ; tt:shape ex:Broad ; tt:engine \"{engine}\" ;");
        assert_eq!(ride(&e, &p, TRACK_EDGES).unwrap(), ["t6"]);
    }
    // The focus node is a column: the same filter on differently named edges.
    assert_eq!(
        ride(
            &e,
            r#"tt:shapes ex:shapes ; tt:focus "c_track" ;"#,
            SEGMENT_EDGES
        )
        .unwrap(),
        ["t1-seg", "t4-seg", "t5-seg"]
    );
    // With ?id as the focus, the segments are no shape's target: nothing is filtered.
    assert_eq!(
        ride(&e, "tt:shapes ex:shapes ;", SEGMENT_EDGES).unwrap(),
        ["t1-seg", "t2-seg", "t3-seg"]
    );
    // With a constraint as well, both apply.
    assert!(
        ride(
            &e,
            r#"tt:shapes ex:shapes ; tt:shape ex:Broad ; tt:constraint "false" ;"#,
            TRACK_EDGES
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn shapes_follow_the_shapes_graph() {
    let e = track_engine();
    let p = "tt:shapes ex:shapes ;";
    assert_eq!(ride(&e, p, TRACK_EDGES).unwrap(), ["t1", "t4", "t5"]);
    // A new constraint in the shapes graph: t4 is too long.
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ GRAPH ex:shapes {{ ex:Electric sh:property [ sh:path ex:len ; sh:maxInclusive 1 ] }} }}"
    ))
    .unwrap();
    assert!(ride(&e, p, TRACK_EDGES).unwrap().is_empty());
    // The data changes: t3 is electrified now.
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ ex:t3 ex:electrified true }}"
    ))
    .unwrap();
    assert_eq!(ride(&e, p, TRACK_EDGES).unwrap(), ["t1", "t2", "t3"]);
}

#[test]
fn shape_errors() {
    let e = track_engine();
    let fails = |params: &str, edges: &str| ride(&e, params, edges).is_err();
    assert!(fails(
        r#"tt:shapes ex:shapes ; tt:focus "c_nothing" ;"#,
        TRACK_EDGES
    ));
    assert!(fails("tt:shapes ex:noSuchGraph ;", TRACK_EDGES));
    assert!(fails(
        "tt:shapes ex:shapes ; tt:shape ex:NoSuchShape ;",
        TRACK_EDGES
    ));
    assert!(fails("tt:shape ex:Broad ;", TRACK_EDGES));
    assert!(fails("tt:vehicle ex:car ;", TRACK_EDGES));
    assert!(fails(
        "tt:vehicle ex:car ; tt:rules ex:noSuchGraph ;",
        TRACK_EDGES
    ));
}

// ---- RINF ----

/// Sections of line between operational points, each with one running track:
///
/// ```text
///   A -AB(10)- B -BC(10)- C -CD(5)- D      AB, BC: 1435 mm, 25 kV 50 Hz; CD: not electrified
///   A -AC(15)- C                           1435 mm, 3 kV DC
///   C -CE(5)- E                            1668 mm, 3 kV DC
/// ```
///
/// The gauge and energy supply concepts stand for those of the ERA vocabularies.
const RINF: &str = r#"
@prefix era: <http://data.europa.eu/949/> .
@prefix ex: <http://example.com/> .
@prefix gauge: <http://data.europa.eu/949/concepts/nominal-track-gauges/> .
@prefix ess: <http://data.europa.eu/949/concepts/energy-supply-systems/> .
@prefix cls: <http://data.europa.eu/949/concepts/contact-line-systems/> .
@prefix lclc: <http://data.europa.eu/949/concepts/load-capability-line-categories/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:AB a era:SectionOfLine ; era:opStart ex:A ; era:opEnd ex:B ; era:lengthOfSectionOfLine 10.0 .
ex:BC a era:SectionOfLine ; era:opStart ex:B ; era:opEnd ex:C ; era:lengthOfSectionOfLine 10.0 .
ex:CD a era:SectionOfLine ; era:opStart ex:C ; era:opEnd ex:D ; era:lengthOfSectionOfLine 5.0 .
ex:AC a era:SectionOfLine ; era:opStart ex:A ; era:opEnd ex:C ; era:lengthOfSectionOfLine 15.0 .
ex:CE a era:SectionOfLine ; era:opStart ex:C ; era:opEnd ex:E ; era:lengthOfSectionOfLine 5.0 .
ex:AB-1 a era:RunningTrack ; era:isPartOf ex:AB ; era:wheelSetGauge gauge:1435 ;
    era:contactLineSystem [ era:energySupplySystem ess:AC25kV50Hz ; era:maxTrainCurrent 500 ] .
ex:BC-1 a era:RunningTrack ; era:isPartOf ex:BC ; era:wheelSetGauge gauge:1435 ;
    era:contactLineSystem [ era:energySupplySystem ess:AC25kV50Hz ; era:maxTrainCurrent 500 ] .
ex:CD-1 a era:RunningTrack ; era:isPartOf ex:CD ; era:wheelSetGauge gauge:1435 ;
    era:contactLineSystem [ era:contactLineSystemType cls:40 ] .
ex:AC-1 a era:RunningTrack ; era:isPartOf ex:AC ; era:wheelSetGauge gauge:1435 ;
    era:contactLineSystem [ era:energySupplySystem ess:DC3kV ; era:maxTrainCurrent 300 ] .
ex:CE-1 a era:RunningTrack ; era:isPartOf ex:CE ; era:wheelSetGauge gauge:1668 ;
    era:contactLineSystem [ era:energySupplySystem ess:DC3kV ] .

# Load capabilities (EN 15528 line categories 40 = C2, 90 = D4): AC is C2; AB is D4 up to
# 100 km/h and C2 up to 120 km/h; BC is D4 at any speed; CD has none.
ex:AC-1 era:trackLoadCapability [ era:loadCapabilityLineCategory lclc:40 ; era:loadCapabilitySpeed 100 ] .
ex:AB-1 era:trackLoadCapability [ era:loadCapabilityLineCategory lclc:90 ; era:loadCapabilitySpeed 100 ] ,
    [ era:loadCapabilityLineCategory lclc:40 ; era:loadCapabilitySpeed 120 ] .
ex:BC-1 era:trackLoadCapability [ era:loadCapabilityLineCategory lclc:90 ] .

# Vehicle types.
ex:ac a era:VehicleType ; era:wheelSetGauge gauge:1435 ; era:energySupplySystem ess:AC25kV50Hz .
ex:dc a era:VehicleType ; era:wheelSetGauge gauge:1435 ; era:energySupplySystem ess:DC3kV .
ex:dcHungry a era:VehicleType ; era:wheelSetGauge gauge:1435 ; era:energySupplySystem ess:DC3kV ;
    era:configDependentParameter [ era:catenaryMaxRatedCurrent 400 ] .
ex:biMode a era:VehicleType ; era:wheelSetGauge gauge:1435 ;
    era:energySupplySystem ess:AC25kV50Hz, cls:40 .
ex:diesel a era:VehicleType ; era:wheelSetGauge gauge:1435 .
ex:iberian a era:VehicleType ; era:wheelSetGauge gauge:1668 ; era:energySupplySystem ess:DC3kV .
ex:dualGauge a era:VehicleType ; era:wheelSetGauge gauge:1435, gauge:1668 ;
    era:energySupplySystem ess:DC3kV .
# Diesel freight vehicle types by line category (20 = B1, 90 = D4), axle load (kg), speed.
ex:dieselB1 a era:VehicleType ; era:wheelSetGauge gauge:1435 ; era:compatibleWithLineCategory lclc:20 .
ex:dieselD4 a era:VehicleType ; era:wheelSetGauge gauge:1435 ; era:compatibleWithLineCategory lclc:90 .
ex:dieselD4at100 a era:VehicleType ; era:wheelSetGauge gauge:1435 ;
    era:compatibleWithLineCategory lclc:90 ;
    era:vehicleTypeMaximumSpeedAndCantDeficiency [ era:vehicleTypeMaximumSpeed 100 ] .
ex:dieselD4at120 a era:VehicleType ; era:wheelSetGauge gauge:1435 ;
    era:compatibleWithLineCategory lclc:90 ;
    era:vehicleTypeMaximumSpeedAndCantDeficiency [ era:vehicleTypeMaximumSpeed 120 ] .
ex:diesel22t a era:VehicleType ; era:wheelSetGauge gauge:1435 ; era:staticAxleLoadNormalPayload 22000.0 .
ex:diesel19t a era:VehicleType ; era:wheelSetGauge gauge:1435 ; era:staticAxleLoadNormalPayload 19000.0 .
"#;

const SECTIONS: &str = r#"
{ SELECT ?id ?source ?target ?cost ?reverse_cost ?c_track WHERE {
    ?id a era:SectionOfLine ; era:opStart ?source ; era:opEnd ?target ;
        era:lengthOfSectionOfLine ?km .
    ?c_track era:isPartOf ?id .
    BIND(?km * 1000 AS ?cost) BIND(?cost AS ?reverse_cost) } }"#;

fn rinf_route(e: &Engine, vehicle: &str, from: &str, to: &str) -> Vec<String> {
    let q = format!(
        r#"SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:route ; pgr:start_vid ex:{from} ; pgr:end_vid ex:{to} ;
           tt:vehicle ex:{vehicle} ; tt:rules ex:rinf ; tt:focus "c_track" ;
           pgr:seq ?seq ; pgr:edge ?edge .
        {SECTIONS} }} }} ORDER BY ?seq"#
    );
    rows(e, &q)
        .unwrap_or_else(|err| panic!("{err}\n{q}"))
        .into_iter()
        .filter_map(|r| r[0].clone())
        .collect()
}

#[test]
fn rinf_profile_blocks_incompatible_lines() {
    let e = Engine::new().unwrap();
    e.load(RdfFormat::Turtle, RINF.as_bytes()).unwrap();
    e.load_into(
        graph_iri("rinf"),
        RdfFormat::Turtle,
        include_str!("../../../profiles/rinf-compatibility.ttl").as_bytes(),
    )
    .unwrap();
    // 25 kV: not on the 3 kV direct line, so through B.
    assert_eq!(rinf_route(&e, "ac", "A", "C"), ["AB", "BC"]);
    // 3 kV: the direct line.
    assert_eq!(rinf_route(&e, "dc", "A", "C"), ["AC"]);
    // 3 kV drawing 400 A: the direct line allows 300 A, and the others are 25 kV.
    assert!(rinf_route(&e, "dcHungry", "A", "C").is_empty());
    // No electric vehicle reaches D (no contact line), but a bi-mode or a diesel does.
    assert!(rinf_route(&e, "ac", "A", "D").is_empty());
    assert_eq!(rinf_route(&e, "biMode", "A", "D"), ["AB", "BC", "CD"]);
    assert_eq!(rinf_route(&e, "diesel", "A", "D"), ["AC", "CD"]);
    // Gauge: standard gauge vehicles do not reach E, an Iberian one only runs there.
    assert!(rinf_route(&e, "dc", "A", "E").is_empty());
    assert!(rinf_route(&e, "iberian", "A", "E").is_empty());
    assert_eq!(rinf_route(&e, "iberian", "C", "E"), ["CE"]);
    assert_eq!(rinf_route(&e, "dualGauge", "A", "E"), ["AC", "CE"]);
    // Load capability: a D4 vehicle avoids the C2 line AC, a B1 one takes it.
    assert_eq!(rinf_route(&e, "dieselD4", "A", "D"), ["AB", "BC", "CD"]);
    assert_eq!(rinf_route(&e, "dieselB1", "A", "D"), ["AC", "CD"]);
    // At 100 km/h AB carries D4; at 120 km/h only C2, so no way to D.
    assert_eq!(
        rinf_route(&e, "dieselD4at100", "A", "D"),
        ["AB", "BC", "CD"]
    );
    assert!(rinf_route(&e, "dieselD4at120", "A", "D").is_empty());
    // By axle load: 22 t needs D2 or up (not C2's 20 t), 19 t fits C2.
    assert_eq!(rinf_route(&e, "diesel22t", "A", "D"), ["AB", "BC", "CD"]);
    assert_eq!(rinf_route(&e, "diesel19t", "A", "D"), ["AC", "CD"]);
}

/// The report validator on the RINF profile (#951): which track fails which rule, with the
/// vehicle's values and a message; the tracks it reports are those the filter leaves out.
#[test]
fn rinf_profile_reports_why() {
    use tripletrail::oxigraph::io::RdfParser;
    use tripletrail::oxigraph::model::{Graph, Triple};
    use tripletrail::shacl::{Shapes, Validator, compat};
    let parse = |ttl: &str| -> Graph {
        RdfParser::from_format(RdfFormat::Turtle)
            .for_slice(ttl.as_bytes())
            .map(|q| Triple::from(q.unwrap()))
            .collect()
    };
    let rules = parse(include_str!("../../../profiles/rinf-compatibility.ttl"));
    let data = parse(RINF);
    let tracks: Vec<Term> = ["AB-1", "BC-1", "CD-1", "AC-1", "CE-1"]
        .iter()
        .map(|t| graph_iri(t).into())
        .collect();
    let local = |t: &Term| match t {
        Term::NamedNode(n) => n.as_str().rsplit(['/', '#']).next().unwrap().to_owned(),
        Term::Literal(l) => l.value().to_owned(),
        t => t.to_string(),
    };
    let report = |vehicle: &str| -> Vec<String> {
        let c = compat::compile(&rules, &data, &graph_iri(vehicle).into(), None).unwrap();
        let s = Shapes::compile_with(&c.graph, std::slice::from_ref(&c.shape)).unwrap();
        let id = s.shape(&c.shape).unwrap();
        let v = Validator::new(&s, &data);
        let mut rows = Vec::new();
        v.report_foci(&tracks, id, &mut |r| {
            let source = c.source_of(&r).expect("every result names its rule");
            let values: Vec<String> = source.vehicle_values.iter().map(local).collect();
            rows.push(format!(
                "{} {} [{}] {}",
                local(&r.focus_node),
                local(&source.rule),
                values.join(" "),
                compat::Compiled::message_of(&r).unwrap()
            ));
        });
        // The report names exactly the tracks the conform-only check rejects.
        for t in &tracks {
            let named = rows
                .iter()
                .any(|r| r.starts_with(&format!("{} ", local(t))));
            assert_eq!(named, !v.conforms_to(t, id), "{vehicle} on {t}");
        }
        rows.sort();
        rows
    };
    let energy = |track: &str, value: &str| {
        format!(
            "{track} energySupplySystem [{value}] Energy supply system: the vehicle needs \
             {value}; an edge without a value fails"
        )
    };
    let gauge = |track: &str, value: &str| {
        format!("{track} wheelSetGauge [{value}] Nominal track gauge: the vehicle needs {value}")
    };
    // 3 kV drawing 400 A: no 3 kV on AB, BC and CD, 300 A on AC, standard gauge not on CE.
    assert_eq!(
        report("dcHungry"),
        [
            energy("AB-1", "DC3kV"),
            "AC-1 maxTrainCurrent [400] Maximum current drawn from the contact line: the vehicle \
             needs at least 400"
                .to_owned(),
            energy("BC-1", "DC3kV"),
            energy("CD-1", "DC3kV"),
            gauge("CE-1", "1435"),
        ]
    );
    // A D4 vehicle: the line category record of AC (C2) is too low.
    assert_eq!(
        report("dieselD4"),
        [
            "AC-1 loadCapability [90] Load capability: no trackLoadCapability record passes for \
             the vehicle's 90"
                .to_owned(),
            gauge("CE-1", "1435"),
        ]
    );
    // An Iberian vehicle fails gauge (and 3 kV) everywhere but CE.
    let iberian = report("iberian");
    assert_eq!(iberian.len(), 7, "{iberian:#?}");
    assert!(iberian.iter().all(|r| !r.starts_with("CE-1")));
    assert!(iberian.contains(&gauge("AC-1", "1668")));
}

// ---- performance ----

/// Validation time per edge and cached query time on a generated road grid, for the report
/// in the README. `cargo test --release -p tripletrail --test compatibility -- --ignored --nocapture`
#[test]
#[ignore]
fn compatibility_on_a_large_grid() {
    use std::fmt::Write;
    let n: usize = std::env::var("GRID")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(400);
    let e = Engine::new().unwrap();
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix osm: <https://wiki.openstreetmap.org/wiki/Key:> .\n",
    );
    let mut edges = 0;
    for y in 0..n {
        for x in 0..n {
            for (dx, dy, dir) in [(1, 0, "h"), (0, 1, "v")] {
                if x + dx >= n || y + dy >= n {
                    continue;
                }
                let id = format!("ex:r{x}_{y}{dir}");
                write!(
                    ttl,
                    "{id} ex:from ex:v{x}_{y} ; ex:to ex:v{}_{} ; ex:len {} ",
                    x + dx,
                    y + dy,
                    1 + (x * 7 + y * 13) % 5
                )
                .unwrap();
                match edges % 7 {
                    0 => write!(ttl, "; osm:maxweight {} ", 7 + edges % 40).unwrap(),
                    1 => write!(
                        ttl,
                        "; ex:passesUnder ex:b{edges} . ex:b{edges} osm:maxheight {}.{} ",
                        3 + edges % 2,
                        edges % 10
                    )
                    .unwrap(),
                    2 => write!(ttl, "; osm:maxlength {} ", 10 + edges % 15).unwrap(),
                    _ => {}
                }
                ttl.push_str(".\n");
                edges += 1;
            }
        }
    }
    ttl.push_str("ex:truck ex:weight 20 ; ex:height 3.6 ; ex:length 16 .\n");
    e.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    e.load_into(
        graph_iri("roadRules"),
        RdfFormat::Turtle,
        ROAD_RULES.as_bytes(),
    )
    .unwrap();
    let edge_set = r#"{ SELECT ?id ?source ?target ?cost WHERE {
        ?id ex:from ?source ; ex:to ?target ; ex:len ?cost } }"#;
    let q = |params: &str| {
        format!(
            r#"SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function tt:route ; pgr:start_vid ex:v0_0 ; pgr:end_vid ex:v{m}_{m} ; pgr:directed false ;
               {params} pgr:edge ?edge . {edge_set} }} }}"#,
            m = n - 1
        )
    };
    let time = |label: &str, params: &str| {
        let start = std::time::Instant::now();
        let r = rows(&e, &q(params)).unwrap();
        let total = start.elapsed();
        let s = e.last_routing_stats();
        println!(
            "{label}: {} rows, total {total:?}, build {:?}, filter {:?}, search {:?}",
            r.len(),
            s.build.edge_query + s.build.build,
            s.constraint,
            s.search
        );
        s
    };
    println!("{edges} edges, store {}", e.store().kind());
    time("unfiltered", "");
    time("unfiltered, cached", "");
    let s = time(
        "truck, first",
        "tt:vehicle ex:truck ; tt:rules ex:roadRules ;",
    );
    println!(
        "validation per edge: {:.2} µs",
        s.constraint.as_secs_f64() * 1e6 / edges as f64
    );
    time(
        "truck, cached",
        "tt:vehicle ex:truck ; tt:rules ex:roadRules ;",
    );
    // The same rules one by one, as a choice of rules and penalties need them (#944).
    let graded = |penalty: &str| {
        format!(
            "tt:vehicle ex:truck ; tt:rules ex:roadRules . VALUES (?rule ?fail) {{
                (ex:weightRule {penalty}) (ex:heightRule {penalty}) (ex:lengthRule {penalty}) }}
             [] pgr:directed false ;"
        )
    };
    time("truck, rule by rule, first", &graded("UNDEF"));
    time("truck, penalties, first", &graded("5"));
    time("truck, other penalties", &graded("7"));
    time(
        "truck, ch, first",
        "tt:vehicle ex:truck ; tt:rules ex:roadRules ; tt:engine \"ch\" ;",
    );
    time(
        "truck, ch, cached",
        "tt:vehicle ex:truck ; tt:rules ex:roadRules ; tt:engine \"ch\" ;",
    );
    // tt:routeBlockers (#945), where a route exists and where every edge is left out.
    let blockers = |params: &str| {
        format!(
            r#"SELECT ?edge WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function tt:routeBlockers ; pgr:start_vid ex:v0_0 ; pgr:end_vid ex:v{m}_{m} ;
               pgr:directed false ; {params} pgr:edge ?edge .
            {{ SELECT ?id ?source ?target ?cost ?c_len WHERE {{
                ?id ex:from ?source ; ex:to ?target ; ex:len ?cost . BIND(?cost AS ?c_len) }} }} }} }}"#,
            m = n - 1
        )
    };
    for (label, params) in [
        ("build", ""),
        ("a route", "tt:vehicle ex:truck ; tt:rules ex:roadRules ;"),
        ("no edge left, first", "tt:constraint \"?c_len < 1\" ;"),
        ("no edge left, cached", "tt:constraint \"?c_len < 1\" ;"),
    ] {
        let start = std::time::Instant::now();
        let found = rows(&e, &blockers(params)).unwrap().len();
        println!(
            "blockers, {label}: {found} rows, total {:?}",
            start.elapsed()
        );
    }
    // tt:compatibilityReport (#952), edge mode over the whole grid, and with a LIMIT.
    for limit in ["", "LIMIT 100"] {
        let q = format!(
            r#"SELECT ?edge ?rule ?value WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function tt:compatibilityReport ; pgr:directed false ;
               tt:vehicle ex:truck ; tt:rules ex:roadRules ;
               pgr:edge ?edge ; tt:rule ?rule ; tt:value ?value . {edge_set} }} }} {limit}"#
        );
        let start = std::time::Instant::now();
        let r = rows(&e, &q).unwrap();
        let total = start.elapsed();
        let s = e.last_routing_stats();
        println!(
            "report {limit:?}: {} rows, total {total:?}, report {:?}, per edge {:.2} µs",
            r.len(),
            s.search,
            s.search.as_secs_f64() * 1e6 / edges as f64
        );
    }
}

/// `FILTER(BOUND(?x))` after a pgr SERVICE keeps the rows where the SERVICE bound `?x`, and
/// `FILTER(!BOUND(?x))` those where it left it unbound (#1061): the step rows of a route-mode
/// report have no `tt:rule`.
#[test]
fn bound_after_a_pgr_service_reads_its_rows() {
    let e = road_engine();
    let seqs = |filter: &str| -> Vec<String> {
        let q = format!(
            r#"SELECT ?seq ?rule WHERE {{
            SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function tt:compatibilityReport ; {} pgr:start_vid ex:A ; pgr:end_vid ex:D ;
               pgr:seq ?seq ; pgr:edge ?edge ; tt:rule ?rule .
            {ROAD_EDGES} }}
            {filter} }} ORDER BY ?seq ?rule"#,
            vehicle("heavy")
        );
        rows(&e, &q)
            .unwrap_or_else(|err| panic!("{err}\n{q}"))
            .iter()
            .map(|r| {
                format!(
                    "{} {}",
                    r[0].as_deref().unwrap_or("-"),
                    r[1].as_deref().unwrap_or("-")
                )
            })
            .collect()
    };
    assert_eq!(seqs(""), ["1 -", "2 -", "2 heightRule", "3 -"]);
    assert_eq!(seqs("FILTER(BOUND(?rule))"), ["2 heightRule"]);
    assert_eq!(seqs("FILTER(!BOUND(?rule))"), ["1 -", "2 -", "3 -"]);
}

/// `tt:alternativeRoutes` (#946) takes only the roads the vehicle, or the shapes, allow.
#[test]
fn alternative_routes_for_a_vehicle_and_under_shapes() {
    let e = road_engine();
    e.load_into(
        graph_iri("strong"),
        RdfFormat::Turtle,
        r#"@prefix ex: <http://example.com/> .
        @prefix osm: <https://wiki.openstreetmap.org/wiki/Key:> .
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        ex:Strong a sh:NodeShape ; sh:targetClass ex:Road ;
            sh:property [ sh:path osm:maxweight ; sh:minInclusive 30 ] ."#
            .as_bytes(),
    )
    .unwrap();
    let find = |params: &str| -> Vec<String> {
        let q = format!(
            r#"SELECT ?edges WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] pgr:function tt:alternativeRoutes ; pgr:start_vid ex:A ; pgr:end_vid ex:D ;
               pgr:K 3 ; tt:max_stretch 3 ; {params}
               pgr:path_seq ?step ; pgr:path_id ?path ; pgr:route_list ?edges .
            {ROAD_EDGES} }} FILTER(?step = 1) }} ORDER BY ?path"#
        );
        rows(&e, &q)
            .unwrap_or_else(|err| panic!("{err}\n{q}"))
            .into_iter()
            .filter_map(|r| Some(r[0].as_ref()?.replace("http://example.com/", "")))
            .collect()
    };
    let (bridge, detour, long) = ("s1 s2 s3", "s1 s4 s5 s3", "s6 s7");
    assert_eq!(find(""), [bridge, detour, long]);
    assert_eq!(find(&vehicle("car")), [bridge, detour, long]);
    // Too high for the bridge; too heavy for s4 as well.
    assert_eq!(find(&vehicle("tall")), [detour, long]);
    assert_eq!(find(&vehicle("heavy")), [long]);
    assert_eq!(find("pgr:shapes ex:strong ;"), [bridge, long]);
}

/// `tt:routeBlockers` rows from `ends` under `params`, as `seq edge source target agg_cost
/// rule value vehicle_value result reason` (#945).
fn blockers(e: &Engine, ends: &str, params: &str) -> Result<Vec<String>, String> {
    let q = format!(
        r#"SELECT ?seq ?edge ?source ?target ?agg ?rule ?value ?vv ?result ?reason WHERE {{
        SERVICE <http://w3id.org/tripletrail/pgr> {{
        [] tt:function tt:routeBlockers ; {ends} {params}
           pgr:seq ?seq ; pgr:edge ?edge ; pgr:source ?source ; pgr:target ?target ;
           pgr:agg_cost ?agg ; tt:rule ?rule ; tt:value ?value ; tt:vehicle_value ?vv ;
           tt:result ?result ; tt:reason ?reason .
        {{ SELECT ?id ?source ?target ?cost ?reverse_cost ?c_len WHERE {{
            ?id a ex:Road ; ex:from ?source ; ex:to ?target ; ex:len ?cost .
            BIND(?cost AS ?reverse_cost) BIND(?cost AS ?c_len) }} }} }} }}
        ORDER BY ?seq ?rule"#
    );
    let found = rows(e, &q)?;
    Ok(found
        .iter()
        .map(|r| {
            let cells: Vec<String> = r
                .iter()
                .map(|c| {
                    let text = c.as_deref().unwrap_or("-");
                    text.parse::<f64>()
                        .map_or_else(|_| text.to_owned(), |n| n.to_string())
                })
                .collect();
            cells.join(" ")
        })
        .collect())
}

const A_TO_D: &str = "pgr:start_vid ex:A ; pgr:end_vid ex:D ;";

#[test]
fn route_blockers_name_the_fewest_edges_to_allow() {
    let e = road_engine();
    let blocked = |ends: &str, params: &str| blockers(&e, ends, params).unwrap();
    let heavy = vehicle("heavy");
    // The long way round is open.
    assert!(blocked(A_TO_D, &heavy).is_empty());
    // Without it, the bridge alone is enough: the other way has a weight limit and is longer.
    let no_detour = format!(r#"{heavy} tt:constraint "?c_len < 4" ;"#);
    let bridge = "2 s2 B C 1 heightRule 3.8 4 fail blocked";
    assert_eq!(blocked(A_TO_D, &no_detour), [bridge]);
    // The same in the other direction, and with a contraction hierarchy asked for.
    let back = "pgr:start_vid ex:D ; pgr:end_vid ex:A ;";
    assert_eq!(
        blocked(back, &format!(r#"{no_detour} tt:engine "ch" ;"#)),
        ["2 s2 C B 1 heightRule 3.8 4 fail blocked"]
    );
    // Two that follow each other, before three on the way that is shorter.
    let nothing = r#"tt:constraint "?c_len > 4" ;"#;
    assert_eq!(
        blocked(A_TO_D, nothing),
        [
            "1 s6 A F 0 - - - fail blocked",
            "2 s7 F D 4 - - - fail blocked"
        ]
    );
    // An edge that the constraint and two rules leave out has a row for each.
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ ex:s7 osm:maxheight 3 ; osm:maxweight 20 }}"
    ))
    .unwrap();
    let from_f = "pgr:start_vid ex:F ; pgr:end_vid ex:D ;";
    assert_eq!(
        blocked(from_f, &format!(r#"{heavy} tt:constraint "?c_len < 4" ;"#)),
        [
            "1 s7 F D 0 - - - fail blocked",
            "1 s7 F D 0 heightRule 3 4 fail blocked",
            "1 s7 F D 0 weightRule 20 30 fail blocked",
        ]
    );
}

#[test]
fn route_blockers_say_when_no_edge_is_to_blame() {
    let e = road_engine();
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ ex:s9 a ex:Road ; ex:from ex:X ; ex:to ex:Y ; ex:len 1 }}"
    ))
    .unwrap();
    let heavy = vehicle("heavy");
    let reason = |start: &str, end: &str, params: &str| {
        let ends = format!("pgr:start_vid ex:{start} ; pgr:end_vid ex:{end} ;");
        let found = blockers(&e, &ends, params).unwrap();
        let [row] = &found[..] else {
            panic!("{found:?}")
        };
        row.clone()
    };
    for params in ["", &heavy] {
        assert_eq!(reason("A", "X", params), "- - - - - - - - - disconnected");
        assert_eq!(
            reason("Nowhere", "D", params),
            "- - - - - - - - - start_not_in_network"
        );
        assert_eq!(
            reason("A", "Nowhere", params),
            "- - - - - - - - - end_not_in_network"
        );
    }
    // Neither rules nor a constraint, and a route: nothing to say.
    assert!(blockers(&e, A_TO_D, "").unwrap().is_empty());
}

#[test]
fn route_blockers_follow_penalties_and_unknowns() {
    let e = road_engine();
    let rules = |choice: &str| {
        format!(
            r#"{} tt:constraint "?c_len < 4" . VALUES (?rule ?fail ?unknown) {{ {choice} }} [] "#,
            vehicle("heavy")
        )
    };
    // The height only adds to the cost: a route exists.
    let soft = rules("(ex:heightRule 5 UNDEF) (ex:weightRule UNDEF UNDEF)");
    assert!(blockers(&e, A_TO_D, &soft).unwrap().is_empty());
    // Without the bridge's road, s4 is in the way, for its weight and not for a height that
    // only costs more.
    e.update(&format!(
        "{PREFIXES} DELETE DATA {{ ex:s2 a ex:Road }} ;
         INSERT DATA {{ ex:s4 osm:maxheight 3 }}"
    ))
    .unwrap();
    assert_eq!(
        blockers(&e, A_TO_D, &soft).unwrap(),
        ["2 s4 B E 1 weightRule 12 30 fail blocked"]
    );
    // What is not known blocks only when it fails, here beside the constraint.
    e.update(&format!(
        "{PREFIXES} DELETE DATA {{ ex:s4 osm:maxheight 3 ; osm:maxweight 12 }} ;
         INSERT DATA {{ GRAPH ex:roadRules {{
             ex:lengthRule compat:whenMissing compat:Unknown }} }}"
    ))
    .unwrap();
    let length = |unknown: &str| {
        format!(
            r#"{} tt:unknown "{unknown}" ; tt:constraint "?c_len < 4" . VALUES ?rule {{ ex:lengthRule }} [] "#,
            vehicle("heavy")
        )
    };
    assert!(blockers(&e, A_TO_D, &length("pass")).unwrap().is_empty());
    assert_eq!(
        blockers(&e, A_TO_D, &length("fail")).unwrap(),
        [
            "1 s6 A F 0 - - - fail blocked",
            "1 s6 A F 0 lengthRule - 10 unknown blocked",
            "2 s7 F D 4 - - - fail blocked",
            "2 s7 F D 4 lengthRule - 10 unknown blocked",
        ]
    );
}

#[test]
fn route_blockers_for_several_ends_vehicles_and_points() {
    let e = road_engine();
    let q = |inside: &str, outputs: &str| {
        format!(
            r#"SELECT {outputs} WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
            {inside} [] tt:function tt:routeBlockers ; tt:rules ex:roadRules ;
               tt:constraint "?c_len < 4" ; pgr:edge ?edge ; tt:reason ?reason ;
               tt:conforms ?conforms .
            {{ SELECT ?id ?source ?target ?cost ?reverse_cost ?c_len WHERE {{
                ?id a ex:Road ; ex:from ?source ; ex:to ?target ; ex:len ?cost .
                BIND(?cost AS ?reverse_cost) BIND(?cost AS ?c_len) }} }} }} }}
            ORDER BY {outputs}"#
        )
    };
    let found = |inside: &str, outputs: &str| -> Vec<String> {
        rows(&e, &q(inside, outputs))
            .unwrap()
            .into_iter()
            .map(|r| r.into_iter().map(|c| c.unwrap_or("-".into())))
            .map(|r| r.collect::<Vec<_>>().join(" "))
            .collect()
    };
    // Each vehicle, and each start with each end. The low one drives under the bridge.
    assert_eq!(
        found(
            "VALUES ?v { ex:low ex:tall ex:long } VALUES ?s { ex:A ex:F }
             [] tt:vehicle ?v ; pgr:start_vid ?s ; pgr:end_vid ex:D , ex:B ; pgr:end_vid ?t .",
            "?v ?s ?t ?edge ?reason ?conforms"
        ),
        [
            "long A D s2 blocked false",
            "long F B s6 blocked false",
            "long F D s7 blocked false",
            "low F B s6 blocked false",
            "low F D s7 blocked false",
            "tall F B s6 blocked false",
            "tall F D s7 blocked false",
        ]
    );
    // From a point on s2 to one on s7, in the middle of edges that are both left out.
    assert_eq!(
        found(
            "[] tt:vehicle ex:heavy ; pgr:start_vid ex:p ; pgr:end_vid ex:q ;
                pgr:source ?source ; pgr:target ?target ; pgr:agg_cost ?agg ; pgr:seq ?seq .
             { SELECT ?pid ?edge ?fraction WHERE {
                 VALUES (?pid ?edge ?fraction) { (ex:p ex:s2 0.5) (ex:q ex:s7 0.25) } } }",
            "?seq ?edge ?source ?target"
        ),
        ["1 s2 p C", "3 s7 D q"]
    );
}

#[test]
fn route_blockers_errors() {
    let e = road_engine();
    let q = |function: &str, ends: &str| {
        format!(
            r#"SELECT * WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
            [] tt:function {function} ; {ends} pgr:edge ?edge . {ROAD_EDGES} }} }}"#
        )
    };
    let refused = |function: &str, ends: &str, why: &str| {
        let error = rows(&e, &q(function, ends)).unwrap_err();
        assert!(error.contains(why), "{error}");
    };
    refused(
        "pgr:routeBlockers",
        A_TO_D,
        "did you mean tt:routeBlockers?",
    );
    refused("tt:routeBlockers", "pgr:start_vid ex:A ;", "pgr:end_vid");
    refused(
        "tt:routeBlockers",
        &format!("{A_TO_D} pgr:reason ?r ;"),
        "did you mean tt:reason?",
    );
    refused(
        "tt:routeBlockers",
        &format!("{A_TO_D} pgr:path_id ?p ;"),
        "tt:reason",
    );
}
