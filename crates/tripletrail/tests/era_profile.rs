//! The ERA micro-topology profile respects switch navigability.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::{NamedNode, Term};
use tripletrail::oxigraph::sparql::QueryResults;

const PROFILE: &str = include_str!("../../../profiles/era-micro.rq");
const REVERSING: &str = include_str!("../../../profiles/era-micro-reversing.rq");
const STATIONS: &str = include_str!("../../../profiles/era-micro-stations.rq");

/// A switch at the end of trunk T with legs A and B (both attached at their origin).
/// T-A and T-B are navigable, A-B is not.
const DATA: &str = r#"
@prefix era: <http://data.europa.eu/949/> .
@prefix nav: <http://data.europa.eu/949/concepts/navigabilities/> .
@prefix ex: <http://example.com/> .
ex:T a era:LinearElement ; era:lengthOfNetLinearElement 100 .
ex:A a era:LinearElement ; era:lengthOfNetLinearElement 50 .
ex:B a era:LinearElement ; era:lengthOfNetLinearElement 70 .
ex:r1 a era:NetRelation ; era:elementA ex:T ; era:elementB ex:A ;
  era:isOnOriginOfElementA false ; era:isOnOriginOfElementB true ; era:navigability nav:Both .
ex:r2 a era:NetRelation ; era:elementA ex:T ; era:elementB ex:B ;
  era:isOnOriginOfElementA false ; era:isOnOriginOfElementB true ; era:navigability nav:Both .
ex:r3 a era:NetRelation ; era:elementA ex:A ; era:elementB ex:B ;
  era:isOnOriginOfElementA true ; era:isOnOriginOfElementB true ; era:navigability nav:None .
"#;

fn cost_with(profile: &str, e: &Engine, from: &str, to: &str) -> Option<f64> {
    // Strip the profile's PREFIX lines into the outer query and nest its SELECT.
    let (prefixes, select): (Vec<&str>, Vec<&str>) = profile
        .lines()
        .filter(|l| !l.starts_with('#'))
        .partition(|l| l.starts_with("PREFIX"));
    let q = format!(
        r#"{}
PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?agg WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
  [] tt:function pgr:pgr_dijkstraCost ; pgr:start_vid "http://example.com/{from}" ;
     pgr:end_vid "http://example.com/{to}" ; pgr:agg_cost ?agg .
  {{ {} }}
}} }}"#,
        prefixes.join("\n"),
        select.join("\n")
    );
    let QueryResults::Solutions(mut s) = e.query(&q).unwrap() else {
        panic!()
    };
    s.next().map(|r| match r.unwrap().get("agg") {
        Some(Term::Literal(l)) => l.value().parse().unwrap(),
        other => panic!("{other:?}"),
    })
}

#[test]
fn switch_legs_are_not_connected() {
    let e = Engine::new().unwrap();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    // The stations profile too: nothing says that these elements are in a station.
    for profile in [PROFILE, STATIONS] {
        let cost = |from, to| cost_with(profile, &e, from, to);
        // Trunk onto either leg.
        assert_eq!(cost("T#fwd", "A#fwd"), Some(50.0));
        assert_eq!(cost("T#fwd", "B#fwd"), Some(70.0));
        // From a leg back onto the trunk.
        assert_eq!(cost("A#bwd", "T#bwd"), Some(100.0));
        // Never from one leg to the other, in either direction.
        assert_eq!(cost("A#bwd", "B#fwd"), None);
        assert_eq!(cost("B#bwd", "A#fwd"), None);
        // And no reversal on the trunk.
        assert_eq!(cost("T#fwd", "T#bwd"), None);
    }
}

/// The switch of `DATA`, with tracks that name its elements: `track` is what names the trunk,
/// and leg A is a line.
fn switch_with(track: &str) -> Engine {
    let e = Engine::new().unwrap();
    let ttl = format!(
        "{DATA}
        ex:point a era:OperationalPoint . ex:line a era:SectionOfLine .
        ex:lineTrack a era:RunningTrack ; era:isPartOf ex:line ;
          era:netReference [ era:hasSequence ( ex:A ) ] .
        {track}"
    );
    e.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    e
}

#[test]
fn stations_profile_reverses_inside_an_operational_point() {
    // The trunk is the second element of a running track, or on a siding that the point names.
    for track in [
        "ex:t a era:RunningTrack ; era:isPartOf ex:point ;
           era:netReference [ era:hasSequence ( ex:other ex:T ) ] .",
        "ex:point era:hasPart ex:t . ex:t a era:Siding ;
           era:netReference [ era:hasSequence ( ex:T ) ] .",
    ] {
        let e = switch_with(track);
        let cost = |from, to| cost_with(STATIONS, &e, from, to);
        // Leg A back onto the trunk (100), reverse through it (100 + 1000), out onto leg B (70).
        assert_eq!(cost("A#bwd", "B#fwd"), Some(1270.0));
        // Not on leg A, which is on the line, nor on leg B, which no track names: a train on
        // either goes on, and finds no way back.
        assert_eq!(cost("A#fwd", "A#bwd"), None);
        assert_eq!(cost("B#fwd", "B#bwd"), None);
        // The cost changes in one place.
        let cheaper = STATIONS.replace("VALUES ?reversal { 1000 }", "VALUES ?reversal { 200 }");
        assert_eq!(cost_with(&cheaper, &e, "A#bwd", "B#fwd"), Some(470.0));
    }
}

#[test]
fn stations_profile_never_reverses_on_the_line() {
    let of = |track, part| {
        format!(
            "ex:{track} a era:RunningTrack ; era:isPartOf ex:{part} ;
               era:netReference [ era:hasSequence ( ex:T ) ] ."
        )
    };
    let line = of("t", "line");
    // On the line, or over the boundary of the operational point.
    for track in [line.clone(), of("s", "point") + &line] {
        let e = switch_with(&track);
        assert_eq!(cost_with(STATIONS, &e, "A#bwd", "T#bwd"), Some(100.0));
        assert_eq!(cost_with(STATIONS, &e, "A#bwd", "B#fwd"), None);
        assert_eq!(cost_with(REVERSING, &e, "A#bwd", "B#fwd"), Some(1270.0));
    }
}

#[test]
fn reversing_profile_changes_legs_through_a_reversal() {
    let e = Engine::new().unwrap();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let cost = |from, to| cost_with(REVERSING, &e, from, to);
    // Unchanged where no reversal is needed.
    assert_eq!(cost("T#fwd", "A#fwd"), Some(50.0));
    // Leg A back onto the trunk (100), reverse through it (100 + 1000), out onto leg B (70).
    assert_eq!(cost("A#bwd", "B#fwd"), Some(1270.0));
    // Or reverse on A itself (50 + 1000).
    assert_eq!(cost("A#fwd", "A#bwd"), Some(1050.0));
}

const SOL: &str = include_str!("../../../profiles/era-sol.rq");
const TRACKS: &str = include_str!("../../../profiles/era-sol-tracks.rq");

/// A line P - Q - R - S: two tracks from P to Q (the first slow and of a small gauge), one from
/// Q to R, and no published track from R to S. The links between sections and tracks are
/// published from the section, from the track, and both ways. A detour P - S has a track that
/// two sections share (P - X and X - S), without a speed.
const LINE: &str = r#"
@prefix era: <http://data.europa.eu/949/> .
@prefix ex: <http://example.com/> .
ex:PQ a era:SectionOfLine ; era:opStart ex:P ; era:opEnd ex:Q ; era:lengthOfSectionOfLine 10.0 ;
  era:inCountry ex:Country ; era:infrastructureManager ex:Manager ; era:hasPart ex:PQ1 , ex:PQ2 , ex:switch .
ex:PQ1 a era:RunningTrack ; era:isPartOf ex:PQ ; era:maximumPermittedSpeed 40 ; ex:gauge 1000 .
ex:PQ2 a era:RunningTrack ; era:isPartOf ex:PQ ; era:maximumPermittedSpeed 160 ; ex:gauge 1435 .
ex:switch a era:Switch .
ex:QR a era:SectionOfLine ; era:opStart ex:Q ; era:opEnd ex:R ; era:lengthOfSectionOfLine 5.0 .
ex:QR1 a era:RunningTrack ; era:isPartOf ex:QR ; era:maximumPermittedSpeed 0 ; ex:gauge 1435 .
ex:RS a era:SectionOfLine ; era:opStart ex:R ; era:opEnd ex:S ; era:lengthOfSectionOfLine 2.0 .
ex:PX a era:SectionOfLine ; era:opStart ex:P ; era:opEnd ex:X ; era:lengthOfSectionOfLine 30.0 ;
  era:hasPart ex:shared .
ex:XS a era:SectionOfLine ; era:opStart ex:X ; era:opEnd ex:S ; era:lengthOfSectionOfLine 30.0 ;
  era:hasPart ex:shared .
ex:shared a era:RunningTrack .
"#;

/// The gauge rule and a train of 1435 mm, for `tt:vehicle`.
const GAUGE: &str = r#"
@prefix ex: <http://example.com/> .
@prefix compat: <http://w3id.org/tripletrail/compat#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
ex:train a ex:Train ; ex:gauge 1435 .
ex:gaugeRule a compat:Rule ; compat:vehiclePath ex:gauge ; compat:edgePath ex:gauge ;
  compat:constraint sh:hasValue .
"#;

fn line() -> Engine {
    let e = Engine::new().unwrap();
    e.load(RdfFormat::Turtle, LINE.as_bytes()).unwrap();
    e
}

/// The rows of `SELECT columns` over a routing call with `profile` as its edges, with IRIs
/// without `http://example.com/`.
fn rows(e: &Engine, profile: &str, columns: &str, call: &str) -> Vec<String> {
    let (prefixes, select): (Vec<&str>, Vec<&str>) = profile
        .lines()
        .filter(|l| !l.starts_with('#'))
        .partition(|l| l.starts_with("PREFIX"));
    let q = format!(
        "{}\nPREFIX pgr: <http://w3id.org/tripletrail/pgr#>\n\
         PREFIX tt: <http://w3id.org/tripletrail/fn#>\nPREFIX ex: <http://example.com/>\n\
         SELECT {columns} WHERE {{ SERVICE <http://w3id.org/tripletrail/pgr> {{ {call}\n{{ {} }} }} }}",
        prefixes.join("\n"),
        select.join("\n")
    );
    let QueryResults::Solutions(s) = e.query(&q).unwrap() else {
        panic!()
    };
    s.map(|r| {
        let r = r.unwrap();
        let values: Vec<_> = columns
            .split(' ')
            .map(|c| match r.get(&c[1..]) {
                Some(Term::NamedNode(n)) => n.as_str().replace("http://example.com/", ""),
                Some(Term::Literal(l)) => l.value().replace("http://example.com/", ""),
                _ => "-".to_owned(),
            })
            .collect();
        values.join(" ")
    })
    .collect()
}

const P_TO_S: &str = "[] tt:function tt:route ; pgr:start_vid ex:P ; pgr:end_vid ex:S ; \
                      pgr:edge ?edge ; pgr:agg_cost ?agg ";

#[test]
fn every_running_track_is_an_edge() {
    let e = line();
    let QueryResults::Solutions(s) = e.query(TRACKS).unwrap() else {
        panic!()
    };
    let mut edges: Vec<String> = s
        .map(|r| {
            let r = r.unwrap();
            [
                "id",
                "c_track",
                "c_section",
                "c_country",
                "c_manager",
                "c_speed",
            ]
            .map(|c| match r.get(c) {
                Some(Term::NamedNode(n)) => n.as_str().replace("http://example.com/", ""),
                Some(Term::Literal(l)) => l.value().replace("http://example.com/", ""),
                _ => "-".to_owned(),
            })
            .join(" ")
        })
        .collect();
    edges.sort();
    assert_eq!(
        edges,
        [
            "PQ PQ1 PQ1 PQ Country Manager 40",
            "PQ PQ2 PQ2 PQ Country Manager 160",
            "PX shared shared PX - - -",
            "QR QR1 QR1 QR - - 0",
            "RS  - RS - - -",
            "XS shared shared XS - - -",
        ]
    );
}

#[test]
fn a_section_without_tracks_still_connects() {
    let e = line();
    let route = |profile| rows(&e, profile, "?edge ?agg", &format!("{P_TO_S}."));
    assert_eq!(route(SOL), ["PQ 0", "QR 10000", "RS 15000", "- 17000"]);
    let tracks = route(TRACKS);
    assert!(tracks[0].starts_with("PQ"), "{tracks:?}");
    assert_eq!(tracks[1..], ["QR QR1 10000", "RS  15000", "- 17000"]);
}

#[test]
fn a_route_names_the_cheaper_track() {
    let e = line();
    // The running time, as the profile's header describes it.
    let time = "BIND(?km * 3600 / IF(COALESCE(?c_speed, 0) > 0, ?c_speed, 50) AS ?cost)";
    assert!(TRACKS.contains(time));
    let faster = TRACKS.replace("BIND(?km * 1000 AS ?cost)", time);
    let route = rows(&e, &faster, "?edge ?agg", &format!("{P_TO_S}."));
    // 10 km at 160 km/h, then 5 km and 2 km at 50 km/h (a speed of 0 and none).
    assert_eq!(route, ["PQ PQ2 0", "QR QR1 225", "RS  585", "- 729"]);
}

#[test]
fn a_filter_refuses_one_track_and_takes_the_other() {
    let e = line();
    for (refused, taken) in [("PQ1", "PQ PQ2"), ("PQ2", "PQ PQ1")] {
        let call = format!(
            "{P_TO_S}; tt:constraint \"!BOUND(?c_track) || ?c_track != \
             <http://example.com/{refused}>\" ."
        );
        assert_eq!(
            rows(&e, TRACKS, "?edge", &call),
            [taken, "QR QR1", "RS ", "-"]
        );
    }
}

#[test]
fn a_rule_judges_the_track_of_the_edge() {
    let e = line();
    e.load(RdfFormat::Turtle, GAUGE.as_bytes()).unwrap();
    let rules = NamedNode::new_unchecked("http://example.com/rules");
    e.load_into(rules, RdfFormat::Turtle, GAUGE.as_bytes())
        .unwrap();
    let call =
        format!("{P_TO_S}; tt:vehicle ex:train ; tt:rules ex:rules ; tt:focus \"c_track\" .");
    // The metre gauge track is out; the section without a track passes.
    assert_eq!(
        rows(&e, TRACKS, "?edge", &call),
        ["PQ PQ2", "QR QR1", "RS ", "-"]
    );
}

#[test]
fn a_track_that_two_sections_share_is_an_edge_of_each() {
    let e = line();
    let call = "[] tt:function pgr:pgr_KSP ; pgr:start_vid ex:P ; pgr:end_vid ex:S ; pgr:k 5 ; \
                pgr:path_id ?path ; pgr:node ?node ; pgr:edge ?edge ; pgr:agg_cost ?agg .";
    let mut paths = rows(&e, TRACKS, "?path ?node ?edge ?agg", call);
    // Two paths over the line, one per track, and the detour over both sections of its track.
    assert_eq!(paths.len(), 4 + 4 + 3, "{paths:?}");
    assert_eq!(
        paths.split_off(8),
        ["3 P PX shared 0", "3 X XS shared 30000", "3 S - 60000"]
    );
}

#[test]
fn refusing_one_section_keeps_the_others_of_the_same_track() {
    let e = line();
    let call = "[] tt:function tt:route ; pgr:start_vid ex:X ; pgr:end_vid ex:P ; pgr:edge ?edge ; \
                tt:constraint \"?c_section != <http://example.com/PX>\" .";
    // Without X - P: over the other section of its track, and back along the line.
    assert_eq!(rows(&e, TRACKS, "?edge", call)[0], "XS shared");
}

const HYBRID: &str = include_str!("../../../profiles/era-hybrid.rq");

/// Two networks that meet at a border point both publish. One has a micro topology: a track in
/// station P, the line, and the border point X1, whose own reference says where it is. The other
/// has a section from its border point X2 to Q, with two tracks.
const BORDER: &str = r#"
@prefix era: <http://data.europa.eu/949/> .
@prefix nav: <http://data.europa.eu/949/concepts/navigabilities/> .
@prefix ex: <http://example.com/> .
ex:E1 a era:LinearElement ; era:lengthOfNetLinearElement 50 .
ex:E2 a era:LinearElement ; era:lengthOfNetLinearElement 100 .
ex:E3 a era:LinearElement ; era:lengthOfNetLinearElement 10 .
ex:r1 a era:NetRelation ; era:elementA ex:E1 ; era:elementB ex:E2 ;
  era:isOnOriginOfElementA false ; era:isOnOriginOfElementB true ; era:navigability nav:Both .
ex:r2 a era:NetRelation ; era:elementA ex:E2 ; era:elementB ex:E3 ;
  era:isOnOriginOfElementA false ; era:isOnOriginOfElementB true ; era:navigability nav:Both .
ex:P a era:OperationalPoint ; era:uopid "A1" ; era:hasPart ex:P1 .
ex:P1 a era:RunningTrack ; era:netReference [ era:hasSequence ( ex:E1 ) ] .
ex:X1 a era:OperationalPoint ; era:uopid "EU1" ;
  era:netReference [ era:hasTopoCoordinate [ era:onLinearElement ex:E3 ] ] .
ex:PX a era:SectionOfLine ; era:opStart ex:P ; era:opEnd ex:X1 ; era:lengthOfSectionOfLine 0.11 ;
  era:hasPart ex:PX1 .
ex:PX1 a era:RunningTrack ; era:maximumPermittedSpeed 90 ; era:inCountry ex:A ;
  era:netReference [ era:hasSequence ( ex:E2 ) ] .
ex:X2 a era:OperationalPoint ; era:uopid "EU1" .
ex:Q a era:OperationalPoint ; era:uopid "B1" .
ex:XQ a era:SectionOfLine ; era:opStart ex:X2 ; era:opEnd ex:Q ; era:lengthOfSectionOfLine 5.0 ;
  era:inCountry ex:B ; era:hasPart ex:XQ1 , ex:XQ2 .
ex:XQ1 a era:RunningTrack ; era:maximumPermittedSpeed 40 .
ex:XQ2 a era:RunningTrack ; era:maximumPermittedSpeed 160 .
"#;

fn border(more: &str) -> Engine {
    let e = Engine::new().unwrap();
    e.load(RdfFormat::Turtle, format!("{BORDER}\n{more}").as_bytes())
        .unwrap();
    e
}

const P_TO_Q: &str = r#"[] tt:function tt:route ; pgr:start_vid "http://example.com/P#in" ;
    pgr:end_vid "http://example.com/Q#out" ; pgr:edge ?edge ; pgr:agg_cost ?agg "#;

#[test]
fn hybrid_joins_a_micro_topology_and_sections_at_the_border() {
    let e = border("");
    // The faster track, by the running time that the profile's header describes.
    let time = "BIND(?metres * 3.6 / IF(COALESCE(?c_trackType = era:Siding, false), 40,\n         \
                IF(COALESCE(?c_speed, 0) > 0, ?c_speed, 80)) AS ?cost)";
    let header: String = HYBRID
        .lines()
        .map(|l| l.trim_start_matches('#').trim())
        .collect();
    let one_line: String = time.lines().map(str::trim).collect();
    assert!(header.contains(&one_line));
    let faster = HYBRID.replace("BIND(?metres AS ?cost)", time);
    // Every step names its level, and the link between the two networks is one of its own.
    assert_eq!(
        rows(&e, &faster, "?edge", &format!("{P_TO_Q}.")),
        [
            "point in P E1#fwd",
            "element ab r1",
            "element ab r2",
            "point out X1 E3#fwd",
            "link out X1 X2",
            "section ab XQ XQ2",
            "point through Q",
            "-",
        ]
    );
    let cost = |from, to| cost_with(HYBRID, &e, from, to);
    assert_eq!(cost("P#in", "Q#out"), Some(5110.0));
    assert_eq!(cost("Q#in", "P#out"), Some(5150.0));
}

#[test]
fn hybrid_tells_inferred_links_from_published_topology() {
    let e = border("");
    let call = format!("{P_TO_Q}; tt:constraint \"?c_level != 'link'\" .");
    assert!(rows(&e, HYBRID, "?edge", &call).is_empty());
}

#[test]
fn hybrid_leaves_a_section_to_its_micro_topology() {
    let e = border("");
    let call = "[] tt:function pgr:pgr_drivingDistance ; pgr:start_vid \"http://example.com/P#in\" ; \
                pgr:distance 100000 ; pgr:edge ?edge .";
    let edges = rows(&e, HYBRID, "?edge", call);
    assert!(edges.iter().any(|r| r.starts_with("element ab r1")));
    assert!(!edges.iter().any(|r| r.contains("PX")), "{edges:?}");
}

#[test]
fn hybrid_does_not_turn_a_train_for_free_at_the_border() {
    let e = border("");
    // On to the border point (10), a turn there (1000), then the line the other way (100).
    assert_eq!(cost_with(HYBRID, &e, "E2#fwd", "E2#bwd"), Some(1110.0));
    // Station P is where it reverses: onto E1 (50), and through it again (50 + 1000).
    assert_eq!(cost_with(HYBRID, &e, "E2#bwd", "E2#fwd"), Some(1200.0));
}

#[test]
fn hybrid_joins_two_micro_topologies_at_the_cost_of_a_reversal() {
    let e = border(
        r#"ex:F1 a era:LinearElement ; era:lengthOfNetLinearElement 20 .
        ex:F2 a era:LinearElement ; era:lengthOfNetLinearElement 30 .
        ex:r3 a era:NetRelation ; era:elementA ex:F1 ; era:elementB ex:F2 ;
          era:isOnOriginOfElementA false ; era:isOnOriginOfElementB true ; era:navigability nav:Both .
        ex:X3 a era:OperationalPoint ; era:uopid "EU1" ;
          era:netReference [ era:hasTopoCoordinate [ era:onLinearElement ex:F1 ] ] .
        ex:R a era:OperationalPoint ; era:uopid "C1" ; era:hasPart ex:R1 .
        ex:R1 a era:Siding ; era:netReference [ era:hasSequence ( ex:F2 ) ] ."#,
    );
    // E2 (100) and E3 (10), the link (1000), then onto F1 and to F2 (30).
    assert_eq!(cost_with(HYBRID, &e, "P#in", "R#out"), Some(1140.0));
}
