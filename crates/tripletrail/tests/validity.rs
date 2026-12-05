//! `tt:validity`, `tt:validAt` and `tt:validDuring` (#302): an entity's validity where the
//! shapes declare it (`tts:validity`, or the map's `tts:time`), and where it is by default.

use oxigraph::io::{RdfFormat, RdfParser};
use oxigraph::model::Graph;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;
use tripletrail::validity::declarations;

const PREFIXES: &str = "PREFIX ex: <http://example.com/>
PREFIX era: <http://data.europa.eu/949/>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
";

/// RINF-shaped data: sections of line with an OWL-Time validity, operational points with a
/// start and end date, tracks with stamps; open ends and two validities on one entity.
const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix era: <http://data.europa.eu/949/> .
@prefix time: <http://www.w3.org/2006/time#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix dcat: <http://www.w3.org/ns/dcat#> .
@prefix schema: <http://schema.org/> .

ex:sol1 a era:SectionOfLine ; era:validity [ a time:Interval ;
    time:hasBeginning [ time:inXSDDate "2020-01-01"^^xsd:date ] ;
    time:hasEnd [ time:inXSDDate "2026-11-25"^^xsd:date ] ] .
ex:sol2 a era:SectionOfLine ; era:validity [ a time:Interval ;
    time:hasBeginning [ time:inXSDDateTimeStamp "2026-11-26T00:00:00Z"^^xsd:dateTimeStamp ] ] .
# Two versions published as one resource: valid when either is.
ex:sol3 a era:SectionOfLine ;
    era:validity [ time:hasBeginning [ time:inXSDDate "2019-01-01"^^xsd:date ] ;
                   time:hasEnd [ time:inXSDDate "2019-12-31"^^xsd:date ] ] ,
                 [ time:hasBeginning [ time:inXSDDate "2026-06-01"^^xsd:date ] ;
                   time:hasEnd [ time:inXSDDate "2026-12-31"^^xsd:date ] ] .
# No validity: never matches.
ex:sol4 a era:SectionOfLine .

ex:op1 a era:OperationalPoint ; ex:from "2026-11-26"^^xsd:date ; ex:to "2026-11-26"^^xsd:date .
ex:op2 a era:OperationalPoint ; ex:from "2027-01-01"^^xsd:date .
ex:op3 a era:OperationalPoint ; ex:to "2026-11-26T10:00:00Z"^^xsd:dateTimeStamp .

# A subclass of a declared class.
ex:Siding rdfs:subClassOf era:Track .
ex:t1 a ex:Siding ; ex:since "2026-11-26T12:00:00Z"^^xsd:dateTime .

# No declared class: the entity's own dates.
ex:d1 dcat:startDate "2026-01-01"^^xsd:date ; dcat:endDate "2026-12-31"^^xsd:date .
ex:d2 schema:validFrom "2027-01-01"^^xsd:date .
ex:e1 time:hasTime [ time:hasBeginning [ time:inXSDDate "2026-11-01"^^xsd:date ] ] .
# A declared class wins over the entity's own dates.
ex:op4 a era:OperationalPoint ; dcat:startDate "2026-01-01"^^xsd:date .
"#;

const SHAPES: &str = r#"
@prefix ex: <http://example.com/> .
@prefix era: <http://data.europa.eu/949/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .

ex:SectionOfLineShape a sh:NodeShape ; sh:targetClass era:SectionOfLine ;
    tts:validity [ sh:path era:validity ] .
ex:OperationalPointShape a sh:NodeShape ; sh:targetClass era:OperationalPoint ;
    tts:validity [ tts:start ex:from ; tts:end ex:to ] .
# The map's time marks declare it too.
ex:TrackShape a sh:NodeShape ; sh:targetClass era:Track ;
    sh:property [ sh:path ex:since ; tts:time tts:Time-Start ] .
"#;

fn engine() -> Engine {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            format!("@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n{DATA}").as_bytes(),
        )
        .unwrap();
    let shapes: Graph = RdfParser::from_format(RdfFormat::Turtle)
        .for_slice(SHAPES.as_bytes())
        .map(|t| t.unwrap().into())
        .collect::<Vec<oxigraph::model::Triple>>()
        .into_iter()
        .collect();
    engine.set_validity(declarations(&shapes));
    engine
}

fn column(engine: &Engine, query: &str) -> Vec<String> {
    let QueryResults::Solutions(solutions) = engine.query(&format!("{PREFIXES}{query}")).unwrap()
    else {
        panic!()
    };
    let mut out: Vec<String> = solutions
        .map(|s| {
            s.unwrap()
                .values()
                .iter()
                .flatten()
                .map(|t| t.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    out.sort();
    out
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter()
        .map(|n| format!("<http://example.com/{n}>"))
        .collect()
}

#[test]
fn declarations_are_read_from_the_shapes() {
    let shapes: Graph = RdfParser::from_format(RdfFormat::Turtle)
        .for_slice(SHAPES.as_bytes())
        .map(|t| t.unwrap().into())
        .collect::<Vec<oxigraph::model::Triple>>()
        .into_iter()
        .collect();
    let classes: Vec<String> = declarations(&shapes)
        .iter()
        .map(|d| d.class.as_str().to_owned())
        .collect();
    assert_eq!(
        classes,
        [
            "http://data.europa.eu/949/OperationalPoint",
            "http://data.europa.eu/949/SectionOfLine",
            "http://data.europa.eu/949/Track"
        ]
    );
}

#[test]
fn valid_at_a_day() {
    let e = engine();
    // A date is that whole day: sol1 ends on the 25th, sol2 starts on the 26th.
    assert_eq!(
        column(
            &e,
            r#"SELECT ?s WHERE { ?s a era:SectionOfLine ; tt:validAt "2026-11-26"^^xsd:date }"#
        ),
        names(&["sol2", "sol3"])
    );
    assert_eq!(
        column(
            &e,
            r#"SELECT ?s WHERE { ?s a era:OperationalPoint ; tt:validAt "2026-11-26"^^xsd:date }"#
        ),
        names(&["op1", "op3"])
    );
    // An instant: op3 ends at 10:00, so not at noon; t1 starts at noon.
    assert_eq!(
        column(
            &e,
            r#"SELECT ?s WHERE { ?s tt:validAt "2026-11-26T12:00:00Z"^^xsd:dateTime }"#
        ),
        names(&["d1", "e1", "op1", "sol2", "sol3", "t1"])
    );
}

#[test]
fn valid_during_a_period() {
    let e = engine();
    assert_eq!(
        column(
            &e,
            r#"SELECT ?s WHERE { ?s tt:validDuring "2027-01-01/2027-12-31"^^tt:period }"#
        ),
        names(&["d2", "e1", "op2", "sol2", "t1"])
    );
    assert_eq!(
        column(
            &e,
            r#"SELECT ?s WHERE { ?s tt:validDuring "../2019-06-30"^^tt:period }"#
        ),
        names(&["op3", "sol3"])
    );
}

#[test]
fn the_validity_itself() {
    let e = engine();
    assert_eq!(
        column(&e, "SELECT ?p WHERE { ex:sol3 tt:validity ?p }"),
        [
            "\"2019-01-01T00:00:00Z/2020-01-01T00:00:00Z\"^^<http://w3id.org/tripletrail/fn#period>",
            "\"2026-06-01T00:00:00Z/2027-01-01T00:00:00Z\"^^<http://w3id.org/tripletrail/fn#period>"
        ]
    );
    assert_eq!(
        column(&e, "SELECT ?p WHERE { ex:op2 tt:validity ?p }"),
        ["\"2027-01-01T00:00:00Z/..\"^^<http://w3id.org/tripletrail/fn#period>"]
    );
    // A declared class: not the entity's own dates.
    assert_eq!(
        column(&e, "SELECT ?p WHERE { ex:op4 tt:validity ?p }"),
        Vec::<String>::new()
    );
    assert!(column(&e, "SELECT ?p WHERE { ex:sol4 tt:validity ?p }").is_empty());
}

#[test]
fn without_declarations_the_defaults() {
    let e = Engine::new_tripletrail();
    e.load(
        RdfFormat::Turtle,
        format!("@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n{DATA}").as_bytes(),
    )
    .unwrap();
    assert_eq!(
        column(
            &e,
            r#"SELECT ?s WHERE { ?s tt:validAt "2026-11-26"^^xsd:date }"#
        ),
        names(&["d1", "e1", "op4"])
    );
    // Declarations set later apply to the next query, not a kept answer.
    let shapes: Graph = RdfParser::from_format(RdfFormat::Turtle)
        .for_slice(SHAPES.as_bytes())
        .map(|t| t.unwrap().into())
        .collect::<Vec<oxigraph::model::Triple>>()
        .into_iter()
        .collect();
    e.set_validity(declarations(&shapes));
    assert_eq!(
        column(
            &e,
            r#"SELECT ?s WHERE { ?s tt:validAt "2026-11-26"^^xsd:date }"#
        ),
        names(&["d1", "e1", "op1", "op3", "sol2", "sol3", "t1"])
    );
}
