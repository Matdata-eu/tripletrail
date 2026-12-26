//! TripleTrail's own functions, parameters and result columns are written `tt:` (#1934). The
//! names they had before (`rail:` functions, `pgr:` parameters and columns) keep the same
//! answers: every one of them is called here in each spelling, and with the spellings mixed.

use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::NamedNode;
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::pgr::{OWN_FUNCTIONS, OWN_NAMES};
use tripletrail::{Engine, extension_functions};

const PREFIXES: &str = r#"
PREFIX ex: <http://example.com/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX sh: <http://www.w3.org/ns/shacl#>
PREFIX compat: <http://w3id.org/tripletrail/compat#>
PREFIX st: <http://w3id.org/tripletrail/st#>
PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX rail: <http://w3id.org/tripletrail/rail#>
"#;

/// Tracks a-b-c-d (1 each) and a-d (10), a coarse and a fine level, and a vehicle that is too
/// heavy for t2.
const DATA: &str = r#"
ex:t1 a ex:Track ; ex:from ex:a ; ex:to ex:b ; ex:len 1 ; ex:maxWeight 40 ;
  ex:wkt "LINESTRING(0 0, 1 0)"^^geo:wktLiteral .
ex:t2 a ex:Track ; ex:from ex:b ; ex:to ex:c ; ex:len 1 ; ex:maxWeight 10 ;
  ex:wkt "LINESTRING(1 0, 2 0)"^^geo:wktLiteral .
ex:t3 a ex:Track ; ex:from ex:c ; ex:to ex:d ; ex:len 1 ; ex:maxWeight 40 ;
  ex:wkt "LINESTRING(2 0, 3 0)"^^geo:wktLiteral .
ex:t4 a ex:Track ; ex:from ex:a ; ex:to ex:d ; ex:len 10 ; ex:maxWeight 40 ;
  ex:wkt "LINESTRING(0 0, 1 1, 3 0)"^^geo:wktLiteral .
ex:k1 a ex:Section ; ex:from ex:A ; ex:to ex:B ; ex:len 1 .
ex:f1 a ex:Micro ; ex:from ex:a1 ; ex:to ex:b1 ; ex:len 1 ; ex:partOf ex:k1 .
ex:truck ex:weight 30 .
ex:net a tt:Network ; tt:edgeQuery """PREFIX ex: <http://example.com/>
  SELECT ?id ?source ?target ?cost ?c_len WHERE {
    ?id a ex:Track ; ex:from ?source ; ex:to ?target ; ex:len ?cost . BIND(?cost AS ?c_len) }""" .
GRAPH ex:rules { ex:weightRule a compat:Rule ; compat:vehiclePath ex:weight ;
  compat:edgePath ex:maxWeight ; compat:constraint sh:minInclusive . }
GRAPH ex:shapes { ex:Strong a sh:NodeShape ; sh:targetClass ex:Track ;
  sh:property [ sh:path ex:maxWeight ; sh:minInclusive 20 ] .
  ex:Marks a sh:NodeShape ; sh:targetClass ex:Track ;
  sh:rule [ a sh:TripleRule ; sh:subject sh:this ; sh:predicate ex:seen ; sh:object true ] . }
"#;

const TRACKS: &str = "{ SELECT ?id ?source ?target ?cost ?geom ?c_len ?c_edge WHERE {
    ?id a ex:Track ; ex:from ?source ; ex:to ?target ; ex:len ?cost ; ex:wkt ?geom .
    BIND(?cost AS ?c_len) BIND(?id AS ?c_edge) } }";
const GEOMETRIES: &str = "{ SELECT ?id ?geom WHERE { ?id a ex:Track ; ex:wkt ?geom } }";
const SECTIONS: &str = "{ SELECT ?id ?source ?target ?cost WHERE {
    ?id a ex:Section ; ex:from ?source ; ex:to ?target ; ex:len ?cost } }";
const FINE: &str = "{ SELECT ?fine_id ?fine_source ?fine_target ?fine_cost WHERE {
    ?fine_id a ex:Micro ; ex:from ?fine_source ; ex:to ?fine_target ; ex:len ?fine_cost } }";
const MICRO: &str = "{ SELECT ?id ?source ?target ?cost WHERE {
    ?id a ex:Micro ; ex:from ?source ; ex:to ?target ; ex:len ?cost } }";
const MAPPING: &str =
    "{ SELECT ?coarse_edge ?fine_edge WHERE { ?fine_edge ex:partOf ?coarse_edge } }";
const COARSE: &str = "{ SELECT ?coarse_edge WHERE { ?coarse_edge a ex:Section } }";
const PENALTIES: &str =
    "{ SELECT ?rule ?fail WHERE { VALUES (?rule ?fail) { (ex:weightRule 2) } } }";

/// The parameters of a call, its result columns and its sub-selects.
type Call = (&'static str, &'static str, Vec<&'static str>);

/// Calls that together use every name of ours, written as the documentation writes them.
fn calls() -> Vec<Call> {
    vec![
        (
            r#"tt:function tt:route ; pgr:start_vid ex:a ; pgr:end_vid ex:d ;
               tt:constraint "?c_len < 5" ; tt:engine "ch" ;"#,
            "pgr:seq ?s ; pgr:edge ?edge ; pgr:agg_cost ?agg ; tt:route_geom ?g1 ;
             tt:routeGeometry ?g2 ; tt:route_geometry ?g3 ; tt:route_list ?l1 ;
             tt:routeAsList ?l2 ; tt:route_as_list ?l3",
            vec![TRACKS],
        ),
        (
            r#"tt:function tt:route ; pgr:start_vid ex:a ; pgr:end_vid ex:d ;
               tt:shapes ex:shapes ; tt:shape ex:Strong ; tt:focus "c_edge" ;"#,
            "pgr:seq ?s ; pgr:edge ?edge",
            vec![TRACKS],
        ),
        (
            "tt:function tt:route ; pgr:start_vid ex:a ; pgr:end_vid ex:d ; tt:network ex:net ;
             tt:vehicle ex:truck ; tt:rules ex:rules ;",
            "pgr:seq ?s ; pgr:edge ?edge",
            vec![],
        ),
        (
            "tt:function tt:reachable ; pgr:start_vid ex:a ; pgr:distance 2 ;",
            "pgr:seq ?s ; pgr:node ?node ; pgr:agg_cost ?agg",
            vec![TRACKS],
        ),
        (
            "tt:function tt:isochrone ; pgr:start_vid ex:a ; pgr:distance 2 ; tt:concavity 3 ;",
            "pgr:geom ?g",
            vec![TRACKS],
        ),
        (
            "tt:function tt:routeAt ; pgr:start_vid ex:a ; pgr:end_vid ex:d ; tt:departure 5 ;
             tt:wait false ;",
            "pgr:seq ?s ; pgr:edge ?edge ; tt:time ?t",
            vec![TRACKS],
        ),
        (
            "tt:function tt:routeHierarchical ; pgr:start_vid ex:A ; pgr:end_vid ex:B ;
             tt:fine_start_vid ex:a1 ; tt:fine_end_vid ex:b1 ;",
            "pgr:seq ?s ; pgr:edge ?edge ; tt:coarse_edge ?c ; tt:corridor ?in",
            vec![SECTIONS, FINE, MAPPING],
        ),
        (
            "tt:function tt:routeHierarchical ; pgr:start_vid ex:A ; pgr:end_vid ex:B ;
             tt:fine_start_vid ex:a1 ; tt:fine_end_vid ex:b1 ; tt:fine_network ex:fine ;",
            "pgr:seq ?s ; pgr:edge ?edge",
            vec![SECTIONS, MAPPING],
        ),
        (
            "tt:function tt:refine ; pgr:start_vid ex:a1 ; pgr:end_vid ex:b1 ;",
            "pgr:seq ?s ; pgr:edge ?edge",
            vec![MICRO, COARSE, MAPPING],
        ),
        (
            r#"tt:function tt:paretoRoutes ; pgr:start_vid ex:a ; pgr:end_vid ex:d ;
               tt:criteria "c_len" ; tt:max_paths 3 ;"#,
            "pgr:seq ?s ; pgr:edge ?edge ; tt:c_len ?l ; tt:agg_c_len ?al ; tt:total_c_len ?tl ;
             tt:total_cost ?t",
            vec![TRACKS],
        ),
        (
            r#"tt:function tt:paretoRoutes ; pgr:start_vid ex:a ; pgr:end_vid ex:d ;
               tt:criterion "cost" ; tt:criterion "c_len" ;"#,
            "pgr:path_id ?p ; tt:route_list ?l",
            vec![TRACKS],
        ),
        (
            "tt:function tt:networkInfo ; tt:network ex:net ;",
            "tt:network ?n ; tt:vertices ?v ; tt:edges ?e ; tt:rows ?r ; tt:arcs ?a ;
             tt:has_cost ?hc ; tt:columns ?c ; tt:hierarchy ?h ; tt:filters ?f ;
             tt:customized ?cu ; tt:edge_query_time ?qt ; tt:build_time ?bt ;
             tt:hierarchy_time ?ht ; tt:customize_time ?ct ; tt:cached ?ca ; tt:persisted ?pe",
            vec![],
        ),
        (
            "tt:function tt:compatibilityReport ; tt:vehicle ex:truck ; tt:rules ex:rules ;
             tt:data_graph ex:vehicles ;",
            "pgr:edge ?edge ; tt:conforms ?ok",
            vec![TRACKS],
        ),
        (
            "tt:function tt:compatibilityReport ; tt:vehicle ex:truck ; tt:rules ex:rules ;
             tt:unknown \"fail\" ;",
            "pgr:edge ?edge ; tt:focus_node ?f ; tt:rule ?r ; tt:path ?p ; tt:value ?v ;
             tt:vehicle_value ?vv ; tt:message ?m ; tt:result ?res ; tt:conforms ?ok",
            vec![TRACKS],
        ),
        (
            "tt:function tt:route ; pgr:start_vid ex:a ; pgr:end_vid ex:d ;
             tt:vehicle ex:truck ; tt:rules ex:rules ;",
            "pgr:edge ?edge ; tt:penalty ?p ; tt:result ?res",
            vec![TRACKS, PENALTIES],
        ),
        (
            "tt:function tt:compatibilityShapes ; tt:vehicle ex:truck ; tt:rules ex:rules ;
             tt:shape ex:made ;",
            "tt:predicate ?p",
            vec![],
        ),
        (
            "tt:function tt:shaclRules ; tt:shapes ex:shapes ;",
            "tt:subject ?s ; tt:predicate ?p ; tt:object ?o",
            vec![],
        ),
        (
            "tt:function tt:buildTopology ;",
            "pgr:id ?id ; pgr:source ?s ; pgr:target ?t ; tt:x1 ?x1 ; tt:y1 ?y1 ; tt:x2 ?x2 ;
             tt:y2 ?y2",
            vec![GEOMETRIES],
        ),
        (
            "tt:function tt:checkTopology ;",
            "tt:problem ?p ; pgr:node ?n ; tt:value ?v",
            vec![SECTIONS],
        ),
        (
            "tt:function pgr:analyzeGraph ;",
            "tt:edges ?e ; tt:vertices ?v ; tt:dead_ends ?d ; tt:isolated ?i ;
             tt:self_loops ?l ; tt:components ?c ; tt:gaps ?g ; tt:intersections ?x ;
             tt:ring_geometries ?r",
            vec![GEOMETRIES],
        ),
        (
            "tt:function pgr:pgr_connectedComponents ;",
            "pgr:component ?c ; tt:size ?s ; tt:component_size ?cs",
            vec![TRACKS],
        ),
    ]
}

/// `call` with each name of ours written as `spelling` says: given its local name and how many
/// came before it, the prefix. Names of pgRouting's keep `pgr:`.
fn respell(call: &str, spelling: impl Fn(&str, usize) -> &'static str) -> String {
    let mut parts = call.split("tt:");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for (i, part) in parts.enumerate() {
        let end = part
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(part.len());
        out += spelling(&part[..end], i);
        out += part;
    }
    out
}

/// How the names were written before #1934: functions in `rail:`, all else in `pgr:`.
fn before(name: &str) -> &'static str {
    if OWN_FUNCTIONS.contains(&name) {
        "rail:"
    } else {
        "pgr:"
    }
}

fn engine() -> Engine {
    let e = Engine::new().unwrap();
    let data = format!("{PREFIXES}{DATA}");
    e.load(RdfFormat::TriG, data.as_bytes()).unwrap();
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ GRAPH ex:vehicles {{ ex:truck ex:weight 20 . ex:t2 ex:maxWeight 10 }}
           ex:fine a tt:Network ; tt:edgeQuery \"\"\"PREFIX ex: <http://example.com/> {} \"\"\" }}",
        &MICRO[2..MICRO.len() - 2]
    ))
    .unwrap();
    e
}

/// The answers, one text per row, sorted.
fn answers(e: &Engine, query: &str) -> Vec<String> {
    let QueryResults::Solutions(rows) = e
        .query(&format!("{PREFIXES}{query}"))
        .unwrap_or_else(|err| panic!("{err}\n{query}"))
    else {
        panic!("not a SELECT")
    };
    let mut rows: Vec<String> = rows
        .map(|r| {
            let r = r.unwrap_or_else(|err| panic!("{err}\n{query}"));
            r.iter().map(|(v, t)| format!("{v}={t} ")).collect()
        })
        .collect();
    rows.sort();
    rows
}

#[test]
fn every_moved_name_answers_as_before() {
    let e = engine();
    let mut used = String::new();
    for (parameters, columns, inputs) in calls() {
        let query = |call: &str| {
            format!(
                "SELECT * WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{ [] {call} . {} }} }}",
                inputs.join("\n")
            )
        };
        let call = format!("{parameters} {columns}");
        used += &call;
        // The first run builds what networkInfo reports as cached.
        answers(&e, &query(&call));
        let new = answers(&e, &query(&call));
        assert!(!new.is_empty(), "{call}");
        for (spelling, old) in [
            ("before", respell(&call, |n, _| before(n))),
            ("all rail:", respell(&call, |_, _| "rail:")),
            (
                "mixed",
                respell(&call, |n, i| if i % 2 == 0 { before(n) } else { "tt:" }),
            ),
            ("all tt:", call.replace("pgr:", "tt:")),
        ] {
            assert_eq!(answers(&e, &query(&old)), new, "{spelling}: {old}");
        }
    }
    for name in OWN_FUNCTIONS.iter().chain(OWN_NAMES) {
        assert!(
            used.contains(&format!("tt:{name} ")),
            "tt:{name} is in no call"
        );
    }
}

#[test]
fn a_network_stored_before_keeps_its_query() {
    let e = engine();
    e.update(&format!(
        "{PREFIXES} DELETE {{ ?n tt:edgeQuery ?q }} INSERT {{ ?n pgr:edgeQuery ?q }}
         WHERE {{ ?n tt:edgeQuery ?q }}"
    ))
    .unwrap();
    let route = "SELECT ?edge WHERE { SERVICE <http://w3id.org/tripletrail/pgr> {
        [] tt:function tt:route ; tt:network ex:net ; pgr:start_vid ex:a ; pgr:end_vid ex:d ;
           pgr:edge ?edge } }";
    assert_eq!(answers(&e, route).len(), 4);
    // Its cached graph is built again when the old property changes.
    e.update(&format!(
        "{PREFIXES} DELETE {{ ?n pgr:edgeQuery ?q }}
         INSERT {{ ?n pgr:edgeQuery ?long }}
         WHERE {{ ?n pgr:edgeQuery ?q FILTER(?n = ex:net)
                  BIND(REPLACE(?q, \"ex:len \\\\?cost\", \"ex:len ?cost FILTER(?cost > 5)\") AS ?long) }}"
    ))
    .unwrap();
    assert_eq!(answers(&e, route).len(), 2);
}

/// Vertices and vehicles bound before the SERVICE (#785, #952) are taken in each namespace.
#[test]
fn bound_parameters_are_taken_in_each_namespace() {
    let e = engine();
    let query = |vertex: &str, vehicle: &str| {
        format!(
            "SELECT * WHERE {{ VALUES (?from ?v) {{ (ex:a ex:truck) }}
             SERVICE <http://w3id.org/tripletrail/pgr> {{
               [] tt:function tt:route ; {vertex}:start_vid ?from ; pgr:end_vid ex:d ;
                  {vehicle}:vehicle ?v ; tt:rules ex:rules ; pgr:edge ?edge . {TRACKS} }} }}"
        )
    };
    let new = answers(&e, &query("pgr", "tt"));
    assert_eq!(new.len(), 2, "{new:?}");
    for (vertex, vehicle) in [("pgr", "pgr"), ("tt", "tt"), ("rail", "rail")] {
        assert_eq!(answers(&e, &query(vertex, vehicle)), new);
    }
}

#[test]
fn line_functions_answer_under_both_names() {
    let e = engine();
    let line = "\"LINESTRING(0 0, 100 0)\"^^geo:wktLiteral";
    let km = "\"0:10 1:11\"";
    let functions = [
        ("locate", format!("({line}, 0.5)")),
        (
            "intrinsicAt",
            format!("({line}, \"POINT(50 0)\"^^geo:wktLiteral)"),
        ),
        ("kmAt", format!("({line}, 0.5, {km})")),
        ("intrinsicAtKm", format!("({line}, 10.5, {km})")),
        ("geomBetweenKm", format!("({line}, 10.2, 10.5, {km})")),
        ("offsetGeom", format!("({line}, 0.2, 0.5, 2)")),
    ];
    let value = |call: String| {
        let rows = answers(&e, &format!("SELECT ({call} AS ?v) WHERE {{}}"));
        assert!(rows[0].starts_with("?v="), "{call}: {rows:?}");
        rows
    };
    for (name, arguments) in &functions {
        assert_eq!(
            value(format!("tt:{name}{arguments}")),
            value(format!("rail:{name}{arguments}"))
        );
    }
    let points = "(\"MULTIPOINT((0 0),(1 0),(1 1),(0 1))\"^^geo:wktLiteral, 10)";
    assert_eq!(
        value(format!("pgr:alphaShape{points}")),
        value(format!("rail:alphaShape{points}"))
    );
    let conflate = |name: &str| {
        answers(
            &e,
            &format!(
                "SELECT * WHERE {{ SERVICE <http://w3id.org/tripletrail/st> {{
                   [] st:function {name} ; st:tolerance 10 ; st:source ?s ; st:target ?t .
                   {GEOMETRIES} {GEOMETRIES} }} }}"
            ),
        )
    };
    assert!(!conflate("tt:conflate").is_empty());
    assert_eq!(conflate("tt:conflate"), conflate("rail:conflate"));
    // The list of functions names both.
    let listed = extension_functions();
    for (name, _) in &functions {
        for ns in ["fn", "rail"] {
            let iri = format!("http://w3id.org/tripletrail/{ns}#{name}");
            assert!(
                listed.contains(&NamedNode::new_unchecked(iri)),
                "{ns} {name}"
            );
        }
    }
}
