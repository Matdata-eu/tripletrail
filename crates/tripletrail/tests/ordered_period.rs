//! `tts:orderedPeriod true` (#313): the temporal entities a property shape's path leads to
//! begin before they end, and the writings of each of their instants agree.

use oxigraph::io::RdfFormat;
use oxigraph::model::{GraphNameRef, NamedNode, Term};
use tripletrail::Engine;

const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix time: <http://www.w3.org/2006/time#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix dcat: <http://www.w3.org/ns/dcat#> .
@prefix schema: <https://schema.org/> .

# A one-day interval: "until 2020-01-01" includes that day.
ex:oneDay ex:validity [ time:hasBeginning [ time:inXSDDate "2020-01-01"^^xsd:date ] ;
    time:hasEnd [ time:inXSDDate "2020-01-01"^^xsd:date ] ] .
# Open on one side.
ex:open ex:validity [ time:hasBeginning [ time:inXSDDate "2020-01-01"^^xsd:date ] ] .
ex:reversed ex:validity [ time:hasBeginning [ time:inXSDDate "2021-01-01"^^xsd:date ] ;
    time:hasEnd [ time:inXSDDate "2020-01-01"^^xsd:date ] ] .
# An end that is a date-time is the end itself: this interval holds no instant.
ex:empty ex:validity [ time:hasBeginning [ time:inXSDDateTimeStamp "2021-01-01T00:00:00Z"^^xsd:dateTimeStamp ] ;
    time:hasEnd [ time:inXSDDateTimeStamp "2021-01-01T00:00:00Z"^^xsd:dateTimeStamp ] ] .
ex:dcat ex:validity [ dcat:startDate "2021-01-01"^^xsd:date ; dcat:endDate "2020-12-31"^^xsd:date ] .
ex:schema ex:validity [ schema:startDate "2021-01-01"^^xsd:date ; schema:endDate "2021-06-30"^^xsd:date ] .
# Through time:hasTime.
ex:viaTime ex:validity [ time:hasTime [ time:hasBeginning [ time:inXSDgYear "2022"^^xsd:gYear ] ;
    time:hasEnd [ time:inXSDgYear "2021"^^xsd:gYear ] ] ] .
# Several beginnings: the earliest counts, as for tt:hasPeriod.
ex:earliest ex:validity [
    time:hasBeginning [ time:inXSDDate "2019-01-01"^^xsd:date ] , [ time:inXSDDate "2025-01-01"^^xsd:date ] ;
    time:hasEnd [ time:inXSDDate "2020-01-01"^^xsd:date ] ] .

# Writings of one instant.
ex:agree ex:validity [ time:hasBeginning [ time:inXSDDate "2021-01-01"^^xsd:date ;
    time:inXSDDateTimeStamp "2021-01-01T10:00:00Z"^^xsd:dateTimeStamp ] ] .
ex:disagree ex:validity [ time:hasBeginning [ time:inXSDDate "2021-01-02"^^xsd:date ;
    time:inXSDDateTimeStamp "2021-01-01T00:00:00Z"^^xsd:dateTimeStamp ] ] .
ex:instant ex:validity [ time:inXSDgYear "2020"^^xsd:gYear ; time:inXSDgYearMonth "2021-05"^^xsd:gYearMonth ] .
"#;

const SHAPES: &str = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://example.com/> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:S a sh:NodeShape ; sh:targetSubjectsOf ex:validity ;
  sh:property [ sh:path ex:validity ; tts:orderedPeriod true ] .
"#;

const COMPONENT: &str = "http://w3id.org/tripletrail/shapes#OrderedPeriodConstraintComponent";

fn results(shapes: &str) -> Vec<(String, String, String)> {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    results_on(&e, shapes, GraphNameRef::DefaultGraph)
}

fn results_on(e: &Engine, shapes: &str, data: GraphNameRef<'_>) -> Vec<(String, String, String)> {
    let name = NamedNode::new("http://example.com/shapes").unwrap();
    e.load_into(name.clone(), RdfFormat::Turtle, shapes.as_bytes())
        .unwrap();
    let mut out = Vec::new();
    e.validate_results(&name, data, &mut |r| {
        assert_eq!(
            r.source_constraint_component,
            Term::from(NamedNode::new(COMPONENT).unwrap())
        );
        let Term::NamedNode(focus) = r.focus_node else {
            panic!("{:?}", r.focus_node)
        };
        let value = match r.value {
            Some(Term::Literal(l)) => l.value().to_owned(),
            Some(_) => "node".to_owned(),
            None => String::new(),
        };
        let message = match r.messages.first() {
            Some(Term::Literal(l)) => l.value().to_owned(),
            _ => String::new(),
        };
        out.push((
            focus
                .as_str()
                .trim_start_matches("http://example.com/")
                .to_owned(),
            value,
            message,
        ));
    })
    .unwrap();
    out.sort();
    out
}

#[test]
fn a_beginning_not_before_the_end_is_a_result() {
    let found = results(SHAPES);
    let order: Vec<_> = found
        .iter()
        .filter(|(_, _, m)| m.starts_with("The period begins"))
        .map(|(f, v, m)| (f.as_str(), v.as_str(), m.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            (
                "dcat",
                "node",
                "The period begins at 2021-01-01T00:00:00Z, not before its end, which runs until 2021-01-01T00:00:00Z"
            ),
            (
                "empty",
                "node",
                "The period begins at 2021-01-01T00:00:00Z, not before its end, which runs until 2021-01-01T00:00:00Z"
            ),
            (
                "reversed",
                "node",
                "The period begins at 2021-01-01T00:00:00Z, not before its end, which runs until 2020-01-02T00:00:00Z"
            ),
            (
                "viaTime",
                "node",
                "The period begins at 2022-01-01T00:00:00Z, not before its end, which runs until 2022-01-01T00:00:00Z"
            ),
        ]
    );
}

#[test]
fn writings_of_one_instant_that_disagree_are_a_result() {
    let found = results(SHAPES);
    let writings: Vec<_> = found
        .iter()
        .filter(|(_, _, m)| m.starts_with("The writings"))
        .map(|(f, v, m)| (f.as_str(), v.as_str(), m.as_str()))
        .collect();
    assert_eq!(
        writings,
        [
            (
                "disagree",
                "2021-01-02",
                "The writings 2021-01-02 and 2021-01-01T00:00:00Z of one instant have no instant in common"
            ),
            (
                "instant",
                "2020",
                "The writings 2020 and 2021-05 of one instant have no instant in common"
            ),
        ]
    );
    assert_eq!(found.len(), 6, "{found:#?}");
}

#[test]
fn a_shape_message_replaces_the_default_and_false_turns_it_off() {
    let own = SHAPES.replace(
        "tts:orderedPeriod true",
        "tts:orderedPeriod true ; sh:message \"Unreadable validity\"",
    );
    let found = results(&own);
    assert_eq!(found.len(), 6);
    assert!(found.iter().all(|(_, _, m)| m == "Unreadable validity"));
    let off = SHAPES.replace("tts:orderedPeriod true", "tts:orderedPeriod false");
    assert!(results(&off).is_empty());
}

#[test]
fn a_node_shape_ignores_the_parameter() {
    let node = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://example.com/> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:S a sh:NodeShape ; sh:targetObjectsOf ex:validity ; tts:orderedPeriod true .
"#;
    assert!(results(node).is_empty());
}

/// With more focus nodes than one batch, the check runs once over the whole data graph and
/// keeps the results of the focus nodes: the same results as batch by batch.
#[test]
fn many_focus_nodes_give_the_same_results() {
    let mut data = String::from(
        "@prefix ex: <http://example.com/> . @prefix time: <http://www.w3.org/2006/time#> .\n\
         @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n",
    );
    for i in 0..5000 {
        let end = if i % 1000 == 7 { 2019 } else { 2030 };
        data.push_str(&format!(
            "ex:e{i} ex:validity [ time:hasBeginning [ time:inXSDgYear \"2020\"^^xsd:gYear ] ; \
             time:hasEnd [ time:inXSDgYear \"{end}\"^^xsd:gYear ] ] .\n"
        ));
    }
    // Subjects of the path that no shape targets are left out.
    data.push_str(
        "ex:other ex:validity [ time:hasBeginning [ time:inXSDgYear \"2020\"^^xsd:gYear ] ; \
         time:hasEnd [ time:inXSDgYear \"2019\"^^xsd:gYear ] ] .\n",
    );
    let shapes = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://example.com/> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:S a sh:NodeShape ; sh:targetNode ex:x ;
  sh:property [ sh:path ex:validity ; tts:orderedPeriod true ] .
"#;
    let targets: String = (0..5000).map(|i| format!(" , ex:e{i}")).collect();
    let shapes = shapes.replace(
        "sh:targetNode ex:x",
        &format!("sh:targetNode ex:x{targets}"),
    );
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let name = NamedNode::new("http://example.com/shapes").unwrap();
    e.load_into(name.clone(), RdfFormat::Turtle, shapes.as_bytes())
        .unwrap();
    let mut foci = Vec::new();
    e.validate_results(&name, GraphNameRef::DefaultGraph, &mut |r| {
        foci.push(r.focus_node.to_string());
    })
    .unwrap();
    foci.sort();
    assert_eq!(
        foci,
        [
            "<http://example.com/e1007>",
            "<http://example.com/e2007>",
            "<http://example.com/e3007>",
            "<http://example.com/e4007>",
            "<http://example.com/e7>",
        ]
    );
}

/// An annotation of the `tts:orderedPeriod` triple gives its results their own severity,
/// as for the built-in parameters (#857).
#[test]
fn an_annotation_gives_the_check_its_own_severity() {
    let shapes = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://example.com/> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:S a sh:NodeShape ; sh:targetSubjectsOf ex:validity ;
  sh:property [ sh:path ex:validity ; tts:orderedPeriod true {| sh:severity sh:Warning |} ] .
"#;
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let name = NamedNode::new("http://example.com/shapes").unwrap();
    e.load_into(name.clone(), RdfFormat::Turtle, shapes.as_bytes())
        .unwrap();
    let mut severities = Vec::new();
    e.validate_results(&name, GraphNameRef::DefaultGraph, &mut |r| {
        severities.push(r.severity.to_string());
    })
    .unwrap();
    assert_eq!(severities.len(), 6);
    assert!(
        severities
            .iter()
            .all(|s| s == "<http://www.w3.org/ns/shacl#Warning>"),
        "{severities:?}"
    );
}

#[test]
fn the_store_and_the_validator_agree() {
    // On the store's default graph the interval check reads the periods through the query
    // engine (#1032); on a named graph through the validator's own evaluator. Same results,
    // with dates in time zones and at another dataset offset too.
    let more = r#"
@prefix ex: <http://example.com/> .
@prefix time: <http://www.w3.org/2006/time#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:zoned ex:validity [ time:hasBeginning [ time:inXSDDate "2020-01-02-12:00"^^xsd:date ] ;
    time:hasEnd [ time:inXSDDate "2020-01-02+12:00"^^xsd:date ] ] .
ex:atOffset ex:validity [ time:hasBeginning [ time:inXSDDateTime "2020-01-01T23:30:00"^^xsd:dateTime ] ;
    time:hasEnd [ time:inXSDDate "2020-01-01"^^xsd:date ] ] .
"#;
    let named = NamedNode::new("http://example.com/data").unwrap();
    for offset in [0, 60] {
        let store = Engine::new_tripletrail();
        let validator = Engine::new_tripletrail();
        for text in [DATA, more] {
            store.load(RdfFormat::Turtle, text.as_bytes()).unwrap();
            validator
                .load_into(named.clone(), RdfFormat::Turtle, text.as_bytes())
                .unwrap();
        }
        store.set_time_offset(offset);
        validator.set_time_offset(offset);
        let on_store = results_on(&store, SHAPES, GraphNameRef::DefaultGraph);
        let in_validator = results_on(&validator, SHAPES, named.as_ref().into());
        assert_eq!(on_store, in_validator, "offset {offset}");
        assert!(
            on_store.iter().any(|(f, _, _)| f == "zoned"),
            "{on_store:?}"
        );
    }
}

#[test]
fn a_union_default_graph_is_validated_whole() {
    // With the union of the graphs as the default graph, the default graph validated is that
    // union (a copy of it), as before #1032: the interval in another graph is a result too,
    // and the same one the validator's own evaluator gives.
    let other = r#"
@prefix ex: <http://example.com/> .
@prefix time: <http://www.w3.org/2006/time#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:oneDay ex:validity [ time:hasBeginning [ time:inXSDDate "2030-01-01"^^xsd:date ] ;
    time:hasEnd [ time:inXSDDate "2029-01-01"^^xsd:date ] ] .
"#;
    let other_graph = NamedNode::new("http://example.com/other").unwrap();
    let found = |union: bool| {
        let e = Engine::new_tripletrail();
        e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
        e.load_into(other_graph.clone(), RdfFormat::Turtle, other.as_bytes())
            .unwrap();
        e.set_union_default_graph(union);
        results_on(&e, SHAPES, GraphNameRef::DefaultGraph)
    };
    let plain = found(false);
    assert!(!plain.iter().any(|(f, _, _)| f == "oneDay"), "{plain:?}");
    // Both graphs as one named graph: the validator's own evaluator.
    let merged = Engine::new_tripletrail();
    let data = NamedNode::new("http://example.com/data").unwrap();
    for text in [DATA, other] {
        merged
            .load_into(data.clone(), RdfFormat::Turtle, text.as_bytes())
            .unwrap();
    }
    let in_validator = results_on(&merged, SHAPES, data.as_ref().into());
    assert!(in_validator.iter().any(|(f, _, _)| f == "oneDay"));
    assert_eq!(found(true), in_validator);
}
