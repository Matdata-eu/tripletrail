//! Validation by term ids (#711) against validation by terms: the same answers and the same
//! report, on shapes and data written the way the RINF shapes and data are (classes with
//! subclasses from a vocabulary, code lists as `sh:in` and `sh:class`, datatypes of every
//! kind of literal, paths, counts, `sh:node`, qualified shapes and closed shapes).

use crate::graph::{DataGraph, StoreGraph, Union};
use crate::tests::{graph, outline};
use crate::{Shapes, Validator};
use oxigraph::model::{Graph, GraphNameRef, NamedNode};
use tripletrail_store::{Dataset, Store};

/// `g` in the default graph of a new tripletrail store, read by ids.
pub(crate) fn stored(g: &Graph) -> (Dataset, StoreGraph) {
    let store = Store::new();
    store
        .extend(
            g.iter()
                .map(|t| t.into_owned().in_graph(GraphNameRef::DefaultGraph)),
        )
        .unwrap();
    let ds = Dataset::TripleTrail(store);
    let graph = StoreGraph::new(&ds, GraphNameRef::DefaultGraph);
    assert!(
        graph.ids().is_some(),
        "a graph of the tripletrail store is read by ids"
    );
    (ds, graph)
}

/// The report's results, one line each (with their details indented), sorted.
fn report(shapes: &Shapes, data: &dyn DataGraph, focus: Option<&dyn DataGraph>) -> Vec<String> {
    let v = Validator::new(shapes, data);
    let v = match focus {
        Some(g) => v.with_focus_graph(g),
        None => v,
    };
    let mut results: Vec<Vec<String>> = Vec::new();
    v.report(&mut |r| {
        let mut lines = Vec::new();
        outline(&r, 0, &mut lines);
        results.push(lines);
    });
    results.sort();
    let mut failing: Vec<String> = v
        .validate()
        .into_iter()
        .map(|(f, s)| format!("fails {f} {}", shapes.get(s).node))
        .collect();
    failing.sort();
    results.into_iter().flatten().chain(failing).collect()
}

const VOCABULARY: &str = r#"
ex:Track rdfs:subClassOf ex:Element . ex:MainTrack rdfs:subClassOf ex:Track .
ex:SidingTrack rdfs:subClassOf ex:Track . ex:Platform rdfs:subClassOf ex:Element .
ex:gauges a skos:ConceptScheme . ex:kinds a skos:ConceptScheme .
ex:g1435 a skos:Concept, ex:Gauge ; skos:inScheme ex:gauges .
ex:g1668 a skos:Concept, ex:Gauge ; skos:inScheme ex:gauges .
ex:electric a skos:Concept ; skos:inScheme ex:kinds .
"#;

const DATA: &str = r#"
ex:t1 a ex:MainTrack ; ex:id "T1" ; ex:gauge ex:g1435 ; ex:length 1200 ; ex:speed 160.0 ;
    ex:gradient 1.5E0 ; ex:electrified true ; ex:opened "2001-05-01"^^xsd:date ;
    ex:validFrom "2020-01-01T00:00:00Z"^^xsd:dateTime ; ex:validTo "2030-01-01T00:00:00Z"^^xsd:dateTime ;
    ex:name "Main 1"@en, "Hoofd 1"@nl ; ex:inLine ex:l1 ; ex:next ex:t2 ;
    ex:geometry "POINT(4.35 50.85)"^^geo:wktLiteral ; ex:same ex:a, ex:b ; ex:mirror ex:a, ex:b .
ex:t2 a ex:SidingTrack ; ex:id "T-2" ; ex:gauge ex:g1668, ex:electric ; ex:length "007"^^xsd:integer ;
    ex:speed "fast" ; ex:gradient "abc"^^xsd:double ; ex:electrified "yes" ;
    ex:opened "2001-13-01"^^xsd:date ; ex:validFrom "2030-01-01T00:00:00Z"^^xsd:dateTime ;
    ex:validTo "2020-01-01T00:00:00Z"^^xsd:dateTime ; ex:name "Siding"@en, "Spoor"@en ;
    ex:inLine ex:l1, ex:l2 ; ex:next ex:t3 ; ex:same ex:a ; ex:mirror ex:a, ex:c ; ex:extra 1 .
ex:t3 a ex:Track ; ex:id 3 ; ex:gauge "1435" ; ex:length 123456789012345678901234567890 ;
    ex:speed 80 ; ex:gradient 0.0 ; ex:inLine _:b ; ex:next ex:t1 ; ex:mirror ex:t3 .
ex:p1 a ex:Platform ; ex:id "P1" ; ex:length -5 ; ex:height 0.55 ; ex:inLine ex:l2 ;
    ex:part [ a ex:Edge ; ex:height 0.76 ] , [ a ex:Edge ; ex:height 0.30 ] , [ a ex:Other ] .
ex:l1 a ex:Line ; ex:code "L1" . ex:l2 a ex:Line ; ex:code "L2" ; ex:code "L2b" .
_:b ex:code "anonymous" .
"#;

const SHAPES: &str = r#"
ex:ElementShape a sh:NodeShape ; sh:targetClass ex:Element ;
    sh:property [ sh:path ex:id ; sh:minCount 1 ; sh:maxCount 1 ; sh:datatype xsd:string ;
                  sh:pattern "^[A-Z][0-9]+$" ; sh:maxLength 3 ] ;
    sh:property [ sh:path ex:inLine ; sh:nodeKind sh:IRI ; sh:class ex:Line ] ;
    sh:property [ sh:path ex:length ; sh:datatype xsd:integer ; sh:minInclusive 0 ] .
ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ;
    sh:property [ sh:path ex:gauge ; sh:minCount 1 ; sh:class ex:Gauge ;
                  sh:node [ sh:property [ sh:path skos:inScheme ; sh:hasValue ex:gauges ] ] ] ;
    sh:property [ sh:path ex:gauge ; sh:in ( ex:g1435 ex:g1668 ) ] ;
    sh:property [ sh:path ex:speed ; sh:or ( [ sh:datatype xsd:decimal ] [ sh:datatype xsd:integer ] ) ] ;
    sh:property [ sh:path ex:gradient ; sh:datatype xsd:double ] ;
    sh:property [ sh:path ex:electrified ; sh:datatype xsd:boolean ; sh:in ( true ) ] ;
    sh:property [ sh:path ex:opened ; sh:datatype xsd:date ] ;
    sh:property [ sh:path ex:validFrom ; sh:datatype xsd:dateTime ; sh:lessThan ex:validTo ] ;
    sh:property [ sh:path ex:name ; sh:uniqueLang true ; sh:languageIn ( "en" "nl" ) ;
                  sh:datatype rdf:langString ] ;
    sh:property [ sh:path ex:geometry ; sh:datatype geo:wktLiteral ; sh:maxCount 1 ] ;
    sh:property [ sh:path ex:same ; sh:equals ex:mirror ] ;
    sh:property [ sh:path ex:same ; sh:disjoint ex:inLine ] ;
    sh:property [ sh:path ex:same ; sh:subsetOf [ sh:alternativePath ( ex:mirror ex:inLine ) ] ] ;
    sh:property [ sh:path ex:inLine ; sh:disjoint ( ex:next ex:inLine ) ;
                  sh:equals [ sh:alternativePath ( ex:inLine ex:same ) ] ] ;
    sh:property [ sh:path ( ex:inLine ex:code ) ; sh:minCount 1 ; sh:nodeKind sh:Literal ] ;
    sh:property [ sh:path [ sh:oneOrMorePath ex:next ] ; sh:minCount 3 ; sh:hasValue ex:t1 ] ;
    sh:property [ sh:path [ sh:inversePath ex:next ] ; sh:maxCount 1 ; sh:class ex:Track ] ;
    sh:property [ sh:path [ sh:alternativePath ( ex:speed ex:length ) ] ; sh:minCount 2 ] ;
    sh:not [ sh:property [ sh:path ex:gauge ; sh:hasValue ex:electric ] ] .
ex:MainShape a sh:NodeShape ; sh:targetClass ex:MainTrack ; sh:closed true ;
    sh:ignoredProperties ( rdf:type ) ; sh:property [ sh:path ex:id ] , [ sh:path ex:gauge ] ,
    [ sh:path ex:length ] , [ sh:path ex:speed ] , [ sh:path ex:gradient ] , [ sh:path ex:electrified ] ,
    [ sh:path ex:opened ] , [ sh:path ex:validFrom ] , [ sh:path ex:validTo ] , [ sh:path ex:name ] ,
    [ sh:path ex:inLine ] , [ sh:path ex:next ] , [ sh:path ex:geometry ] , [ sh:path ex:same ] ,
    [ sh:path ex:mirror ] .
ex:SidingShape a sh:NodeShape ; sh:targetClass ex:SidingTrack ; sh:closed true ;
    sh:ignoredProperties ( rdf:type ex:id ex:gauge ex:length ex:speed ex:gradient ex:electrified
        ex:opened ex:validFrom ex:validTo ex:name ex:inLine ex:next ex:same ex:mirror ) .
ex:PlatformShape a sh:NodeShape ; sh:targetSubjectsOf ex:height ;
    sh:property [ sh:path ex:height ; sh:datatype xsd:decimal ; sh:maxInclusive 1 ] ;
    sh:property ex:Edges, ex:Others .
ex:Edges sh:path ex:part ; sh:qualifiedValueShape [ sh:class ex:Edge ] ; sh:qualifiedMinCount 2 ;
    sh:qualifiedMaxCount 2 ; sh:qualifiedValueShapesDisjoint true .
ex:Others sh:path ex:part ; sh:qualifiedValueShape [ sh:xone ( [ sh:class ex:Other ]
    [ sh:property [ sh:path ex:height ; sh:minExclusive 0.5 ] ] ) ] ; sh:qualifiedMinCount 1 .
ex:LineShape a sh:NodeShape ; sh:targetObjectsOf ex:inLine ;
    sh:property [ sh:path ex:code ; sh:maxCount 1 ; sh:minLength 2 ] ;
    sh:property [ sh:path [ sh:zeroOrMorePath [ sh:inversePath ex:inLine ] ] ; sh:minCount 2 ] .
ex:Nodes a sh:NodeShape ; sh:targetNode ex:t1, ex:missing, "not a node" ;
    sh:nodeKind sh:BlankNodeOrIRI ; sh:xone ( [ sh:class ex:Track ] [ sh:class ex:Platform ] ) .
"#;

fn ttl(s: &str) -> Graph {
    graph(&format!(
        "@prefix skos: <http://www.w3.org/2004/02/skos/core#> .
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .
         {s}"
    ))
}

#[test]
fn ids_and_terms_give_the_same_report() {
    let shapes = Shapes::compile(&ttl(SHAPES)).unwrap();
    let data = ttl(&format!("{VOCABULARY}{DATA}"));
    let by_terms = report(&shapes, &data, None);
    assert!(by_terms.len() > 30, "{by_terms:#?}");
    let (_ds, stored) = stored(&data);
    assert_eq!(report(&shapes, &stored, None), by_terms);
}

#[test]
fn ids_and_terms_give_the_same_report_with_a_vocabulary_apart() {
    let shapes = Shapes::compile(&ttl(SHAPES)).unwrap();
    let (vocabulary, data) = (ttl(VOCABULARY), ttl(DATA));
    let both = Union(vec![&data, &vocabulary]);
    let by_terms = report(&shapes, &both, Some(&data));

    // The data in the default graph, the vocabulary in a named graph of the same store.
    let store = Store::new();
    let lookup = NamedNode::new_unchecked("http://example.com/lookup");
    let quads = data
        .iter()
        .map(|t| t.into_owned().in_graph(GraphNameRef::DefaultGraph))
        .chain(
            vocabulary
                .iter()
                .map(|t| t.into_owned().in_graph(lookup.as_ref())),
        );
    store.extend(quads).unwrap();
    let ds = Dataset::TripleTrail(store);
    let data_graph = StoreGraph::new(&ds, GraphNameRef::DefaultGraph);
    let vocabulary_graph = StoreGraph::new(&ds, lookup.as_ref().into());
    let both = Union(vec![&data_graph, &vocabulary_graph]);
    assert!(
        both.ids().is_some(),
        "graphs of one store are read by ids together"
    );
    assert_eq!(report(&shapes, &both, Some(&data_graph)), by_terms);

    // A union with a graph that has no ids is read by terms, with the same answers.
    let mixed = Union(vec![&data_graph, &vocabulary]);
    assert!(mixed.ids().is_none());
    assert_eq!(report(&shapes, &mixed, Some(&data_graph)), by_terms);
}

#[test]
fn graphs_of_two_stores_are_not_read_by_ids_together() {
    let (_a, a) = stored(&ttl(DATA));
    let (_b, b) = stored(&ttl(VOCABULARY));
    assert!(Union(vec![&a, &b]).ids().is_none());
    assert!(Union(vec![&a]).ids().is_some());
}

#[test]
fn lists_of_datatypes_kinds_and_classes_are_any_of() {
    // SHACL 1.2 (#852): a list for sh:datatype, sh:nodeKind or sh:class; ex:Missing is a
    // class the data never names, and xsd:date is a datatype not held in the id alone.
    let shapes = Shapes::compile(&ttl(r#"
        ex:S a sh:NodeShape ; sh:targetClass ex:Thing ;
            sh:property [ sh:path ex:value ; sh:datatype ( xsd:integer xsd:date rdf:langString ) ] ;
            sh:property [ sh:path ex:link ; sh:nodeKind ( sh:BlankNode sh:IRI ) ] ;
            sh:property [ sh:path ex:kind ; sh:class ( ex:Missing ex:A ex:B ) ] ;
            sh:property [ sh:path ex:none ; sh:class () ] .
        "#))
    .unwrap();
    let data = ttl(r#"
        ex:C rdfs:subClassOf ex:B .
        ex:a1 a ex:A . ex:c1 a ex:C . ex:d1 a ex:D .
        ex:ok a ex:Thing ; ex:value 1, "2020-01-01"^^xsd:date, "x"@en ;
            ex:link ex:a1, [] ; ex:kind ex:a1, ex:c1 .
        ex:bad1 a ex:Thing ; ex:value "x" . ex:bad2 a ex:Thing ; ex:value 1.5 .
        ex:bad3 a ex:Thing ; ex:link "x" . ex:bad4 a ex:Thing ; ex:kind ex:d1, "x" .
        ex:bad5 a ex:Thing ; ex:none ex:a1 .
        "#);
    let by_terms = report(&shapes, &data, None);
    let failing: Vec<&String> = by_terms.iter().filter(|l| l.starts_with("fails")).collect();
    assert_eq!(failing.len(), 5, "{by_terms:#?}");
    assert!(failing.iter().all(|l| l.contains("bad")), "{by_terms:#?}");
    let (_ds, stored) = stored(&data);
    assert_eq!(report(&shapes, &stored, None), by_terms);
}
