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
fn marks_on_generated_property_shapes_name_their_class() {
    // A set added to the generated shapes marks their property shapes by IRI only.
    let ttl = r#"@prefix tts: <http://w3id.org/tripletrail/shapes#> .
<urn:tripletrail:shape:http%3A%2F%2Fexample.com%2FWork:http%3A%2F%2Fexample.com%2Ffrom> tts:time tts:Time-Start .
<urn:tripletrail:shape:http%3A%2F%2Fexample.com%2FWork:http%3A%2F%2Fexample.com%2Fto> tts:time tts:Time-End .
"#;
    let shapes: Graph = RdfParser::from_format(RdfFormat::Turtle)
        .for_slice(ttl.as_bytes())
        .map(|t| t.unwrap().into())
        .collect::<Vec<oxigraph::model::Triple>>()
        .into_iter()
        .collect();
    let found = declarations(&shapes);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].class.as_str(), "http://example.com/Work");
    assert_eq!(
        found[0].how,
        tripletrail::validity::How::Sides {
            start: Some(spargebra::algebra::PropertyPathExpression::NamedNode(
                oxigraph::model::NamedNode::new_unchecked("http://example.com/from")
            )),
            end: Some(spargebra::algebra::PropertyPathExpression::NamedNode(
                oxigraph::model::NamedNode::new_unchecked("http://example.com/to")
            )),
        }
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

#[test]
fn a_prepared_query_follows_new_declarations() {
    let e = Engine::new_tripletrail();
    e.load(
        RdfFormat::Turtle,
        format!("@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n{DATA}").as_bytes(),
    )
    .unwrap();
    let prepared = e
        .prepare_query(
            &format!(
                r#"{PREFIXES}SELECT ?s WHERE {{ ?s a era:SectionOfLine ; tt:validAt "2026-11-26"^^xsd:date }}"#
            ),
            None,
        )
        .unwrap();
    let run = |e: &Engine| -> Vec<String> {
        let QueryResults::Solutions(s) = e
            .query_prepared(&prepared, tripletrail::QueryOptions::default())
            .unwrap()
        else {
            panic!()
        };
        let mut out: Vec<String> = s.map(|s| s.unwrap()[0].to_string()).collect();
        out.sort();
        out
    };
    assert!(run(&e).is_empty());
    let shapes: Graph = RdfParser::from_format(RdfFormat::Turtle)
        .for_slice(SHAPES.as_bytes())
        .map(|t| t.unwrap().into())
        .collect::<Vec<oxigraph::model::Triple>>()
        .into_iter()
        .collect();
    e.set_validity(declarations(&shapes));
    assert_eq!(run(&e), names(&["sol2", "sol3"]));
}

#[test]
fn a_class_in_the_group_is_not_looked_up_again() {
    let e = engine();
    // The group says the class: its declaration only, without rdf:type/rdfs:subClassOf* per
    // entity. Without one, each declaration checks its class.
    let restricted = e
        .explain(&format!(
            r#"{PREFIXES}SELECT ?s WHERE {{ ?s a era:SectionOfLine ; tt:validAt "2026-11-26"^^xsd:date }}"#
        ))
        .unwrap();
    assert!(!restricted.contains("subClassOf"), "{restricted}");
    let open = e
        .explain(&format!(
            r#"{PREFIXES}SELECT ?s WHERE {{ ?s tt:validAt "2026-11-26"^^xsd:date }}"#
        ))
        .unwrap();
    assert!(open.contains("subClassOf"), "{open}");
}

#[test]
fn sides_read_from_ids_agree_with_tt_period() {
    // Sides of every kind, read on ids (dates and date-times inline) or by the evaluator
    // (gYear, a dictionary literal), at an offset: the same as tt:period's reading.
    let data = r#"@prefix ex: <http://example.com/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:a a ex:W ; ex:from "2026-11-26"^^xsd:date ; ex:to "2026-11-26"^^xsd:date .
ex:b a ex:W ; ex:from "2026-11-26+05:00"^^xsd:date .
ex:c a ex:W ; ex:to "2026-11-25T23:30:00"^^xsd:dateTime .
ex:d a ex:W ; ex:from "2026-11-25T23:30:00Z"^^xsd:dateTime ; ex:to "2026-11-26T00:30:00-02:00"^^xsd:dateTime .
ex:e a ex:W ; ex:from "2026"^^xsd:gYear .
ex:f a ex:W ; ex:from "2026-11-27"^^xsd:date ; ex:to "2026-11-26"^^xsd:date .
ex:g a ex:W .
"#;
    let shapes = r#"@prefix ex: <http://example.com/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:WShape a sh:NodeShape ; sh:targetClass ex:W ; tts:validity [ tts:start ex:from ; tts:end ex:to ] .
"#;
    let shapes: Graph = RdfParser::from_format(RdfFormat::Turtle)
        .for_slice(shapes.as_bytes())
        .map(|t| t.unwrap().into())
        .collect::<Vec<oxigraph::model::Triple>>()
        .into_iter()
        .collect();
    for offset in [0, 60, -150] {
        let e = Engine::new_tripletrail();
        e.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
        e.set_validity(declarations(&shapes));
        e.set_time_offset(offset);
        for when in [
            r#""2026-11-26"^^xsd:date"#,
            r#""2026-11-25"^^xsd:date"#,
            r#""2026-11-26T00:10:00Z"^^xsd:dateTime"#,
            r#""2026-11-25T23:45:00"^^xsd:dateTime"#,
            r#""2027-03-01/.."^^tt:period"#,
        ] {
            let valid = column(
                &e,
                &format!("SELECT ?s WHERE {{ ?s a ex:W ; tt:validAt {when} }}"),
            );
            let by_period = column(
                &e,
                &format!(
                    "SELECT DISTINCT ?s WHERE {{ ?s a ex:W OPTIONAL {{ ?s ex:from ?a }} OPTIONAL {{ ?s ex:to ?b }} \
                     FILTER((BOUND(?a) || BOUND(?b)) && tt:periodIntersects(tt:period(?a, ?b), {when})) }}"
                ),
            );
            assert_eq!(valid, by_period, "offset {offset}, {when}");
        }
    }
}
