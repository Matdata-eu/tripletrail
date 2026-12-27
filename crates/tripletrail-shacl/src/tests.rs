//! One test per constraint component (and the targets and paths), on small graphs.

use crate::{Shapes, Validator, compat};
use oxigraph::io::{RdfFormat, RdfParser};
use oxigraph::model::{Graph, NamedNode, Term};

const PREFIXES: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <http://example.com/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix compat: <http://w3id.org/tripletrail/compat#> .
";

pub(crate) fn graph(ttl: &str) -> Graph {
    let mut g = Graph::new();
    for q in
        RdfParser::from_format(RdfFormat::Turtle).for_slice(format!("{PREFIXES}{ttl}").as_bytes())
    {
        g.insert(&q.unwrap().into());
    }
    g
}

pub(crate) fn ex(local: &str) -> Term {
    NamedNode::new_unchecked(format!("http://example.com/{local}")).into()
}

/// Whether each of `focus` conforms to `ex:S` (ignoring targets), with `shape` the body of
/// `ex:S` and `data` the data graph.
fn conforms(shape: &str, data: &str, focus: &[&str]) -> Vec<bool> {
    let shapes_graph = graph(&format!("ex:S {shape} ."));
    let data = graph(data);
    let shapes = Shapes::compile_with(&shapes_graph, &[ex("S")]).unwrap();
    let id = shapes.shape(&ex("S")).unwrap();
    let v = Validator::new(&shapes, &data);
    let by_terms: Vec<bool> = focus.iter().map(|f| v.conforms_to(&ex(f), id)).collect();
    // The same on the tripletrail store, read by ids (#711).
    let (_store, stored) = crate::tests_ids::stored(&data);
    let v = Validator::new(&shapes, &stored);
    let by_ids: Vec<bool> = focus.iter().map(|f| v.conforms_to(&ex(f), id)).collect();
    assert_eq!(by_ids, by_terms, "{shape}");
    by_terms
}

const DATA: &str = r#"
ex:a ex:p 1, 2 ; ex:q 2 ; ex:name "alpha"@en ; ex:code "AB-12" ; a ex:Car ; ex:next ex:b .
ex:b ex:p 5 ; ex:q 5 ; ex:name "beta"@en, "bêta"@fr ; ex:code "x" ; a ex:Truck ; ex:next ex:c .
ex:c ex:p "five" ; ex:q 1 ; ex:name "gamma"@en, "gamma2"@en ; ex:link _:x ; ex:next ex:a .
ex:Truck rdfs:subClassOf ex:Vehicle . ex:Car rdfs:subClassOf ex:Vehicle .
ex:d ex:when "2024-01-01T10:00:00Z"^^xsd:dateTime ; ex:until "2024-01-02T10:00:00Z"^^xsd:dateTime .
"#;

#[test]
fn counts() {
    let s = "sh:path ex:p ; sh:minCount 2";
    assert_eq!(conforms(s, DATA, &["a", "b", "z"]), [true, false, false]);
    let s = "sh:path ex:p ; sh:maxCount 1";
    assert_eq!(conforms(s, DATA, &["a", "b", "z"]), [false, true, true]);
}

#[test]
fn value_type() {
    let s = "sh:path ex:next ; sh:class ex:Vehicle";
    // a -> b (Truck), b -> c (no type), c -> a (Car).
    assert_eq!(conforms(s, DATA, &["a", "b", "c"]), [true, false, true]);
    let s = "sh:path ex:p ; sh:datatype xsd:integer";
    assert_eq!(conforms(s, DATA, &["a", "c"]), [true, false]);
    let s = "sh:path ex:link ; sh:nodeKind sh:BlankNode";
    assert_eq!(conforms(s, DATA, &["c"]), [true]);
    let s = "sh:path ex:next ; sh:nodeKind sh:Literal";
    assert_eq!(conforms(s, DATA, &["a", "z"]), [false, true]);
    let s = "sh:nodeKind sh:IRI";
    assert_eq!(conforms(s, DATA, &["a"]), [true]);
}

/// The years and the other parts of a date, which SPARQL 1.1 gives no order (#1765).
#[test]
fn ranges_of_years() {
    let data = r#"
ex:a ex:year "1650"^^xsd:gYear ; ex:month "1650-03"^^xsd:gYearMonth ; ex:end "1700"^^xsd:gYear .
ex:b ex:year "0999"^^xsd:gYear ; ex:month "0999-12"^^xsd:gYearMonth ; ex:end "0998"^^xsd:gYear .
ex:c ex:year "2027"^^xsd:gYear ; ex:month "2026-01"^^xsd:gYearMonth ; ex:end "2027"^^xsd:gYear .
ex:d ex:year 1650 ; ex:month "1650"^^xsd:gYear ; ex:end 1700 .
"#;
    let all = ["a", "b", "c", "d"];
    let s = "sh:path ex:year ; sh:minInclusive \"1000\"^^xsd:gYear ; sh:maxInclusive \"2026\"^^xsd:gYear";
    assert_eq!(conforms(s, data, &all), [true, false, false, false]);
    let s = "sh:path ex:month ; sh:minInclusive \"1000-01\"^^xsd:gYearMonth ; \
             sh:maxExclusive \"2026-01\"^^xsd:gYearMonth";
    assert_eq!(conforms(s, data, &all), [true, false, false, false]);
    let s = "sh:path ex:year ; sh:lessThan ex:end";
    assert_eq!(conforms(s, data, &all), [true, false, false, true]);
}

#[test]
fn ranges() {
    let s = "sh:path ex:p ; sh:minInclusive 2";
    assert_eq!(conforms(s, DATA, &["a", "b", "c"]), [false, true, false]);
    let s = "sh:path ex:p ; sh:minExclusive 1";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [false, true]);
    let s = "sh:path ex:p ; sh:maxInclusive 2.0";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [true, false]);
    let s = "sh:path ex:p ; sh:maxExclusive 2";
    assert_eq!(conforms(s, DATA, &["a"]), [false]);
    let s = r#"sh:path ex:when ; sh:maxExclusive "2024-01-01T12:00:00Z"^^xsd:dateTime"#;
    assert_eq!(conforms(s, DATA, &["d"]), [true]);
}

#[test]
fn strings() {
    let s = "sh:path ex:code ; sh:minLength 2";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [true, false]);
    let s = "sh:path ex:code ; sh:maxLength 3";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [false, true]);
    let s = r#"sh:path ex:code ; sh:pattern "^[a-z]{2}-\\d+$" ; sh:flags "i""#;
    assert_eq!(conforms(s, DATA, &["a", "b"]), [true, false]);
    let s = r#"sh:path ex:name ; sh:languageIn ( "en" )"#;
    assert_eq!(conforms(s, DATA, &["a", "b"]), [true, false]);
    let s = "sh:path ex:name ; sh:uniqueLang true";
    assert_eq!(conforms(s, DATA, &["b", "c"]), [true, false]);
    // A blank node has no string.
    let s = "sh:path ex:link ; sh:minLength 0";
    assert_eq!(conforms(s, DATA, &["c"]), [false]);
}

const LISTS: &str = r#"
ex:a ex:l ( 1 2 ) .
ex:b ex:l rdf:nil .
ex:c ex:l ( 1 2 1 ) .
ex:d ex:l ( ex:x "y" ) .
ex:e ex:l ex:half .
ex:half rdf:first 1 .
ex:f ex:l ex:loop .
ex:loop rdf:first 1 ; rdf:rest ex:loop .
ex:g ex:l ex:two .
ex:two rdf:first 1, 2 ; rdf:rest rdf:nil .
ex:h ex:l ex:extra .
ex:extra rdf:first 1 ; rdf:rest rdf:nil ; ex:note "allowed" .
ex:i ex:l "not a list" .
"#;

#[test]
fn lists() {
    // SHACL 1.2 list constraints: only well-formed lists pass, whatever the bound.
    let all = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "z"];
    let s = "sh:path ex:l ; sh:minListLength 0";
    assert_eq!(
        conforms(s, LISTS, &all),
        [
            true, true, true, true, false, false, false, true, false, true
        ]
    );
    let s = "sh:path ex:l ; sh:minListLength 2";
    assert_eq!(
        conforms(s, LISTS, &["a", "b", "c", "h"]),
        [true, false, true, false]
    );
    let s = "sh:path ex:l ; sh:maxListLength 2";
    assert_eq!(
        conforms(s, LISTS, &["a", "b", "c", "e"]),
        [true, true, false, false]
    );
    let s = "sh:path ex:l ; sh:uniqueMembers true";
    assert_eq!(
        conforms(s, LISTS, &["a", "b", "c", "f"]),
        [true, true, false, false]
    );
    let s = "sh:path ex:l ; sh:memberShape [ sh:nodeKind sh:IRI ]";
    assert_eq!(
        conforms(s, LISTS, &["a", "b", "d", "g"]),
        [false, true, false, false]
    );
    let s = "sh:path ex:l ; sh:memberShape [ sh:datatype xsd:integer ]";
    assert_eq!(
        conforms(s, LISTS, &["a", "c", "d", "h"]),
        [true, true, false, true]
    );
    // On a node shape, the focus node is the list.
    let s = "sh:maxListLength 0";
    assert_eq!(conforms(s, LISTS, &["half", "z"]), [false, false]);
}

#[test]
fn property_pairs() {
    let s = "sh:path ex:p ; sh:equals ex:q";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [false, true]);
    let s = "sh:path ex:p ; sh:disjoint ex:q";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [false, false]);
    let s = "sh:path ex:q ; sh:disjoint ex:code";
    assert_eq!(conforms(s, DATA, &["a"]), [true]);
    let s = "sh:path ex:p ; sh:lessThan ex:q";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [false, false]);
    let s = "sh:path ex:p ; sh:lessThanOrEquals ex:q";
    assert_eq!(conforms(s, DATA, &["a", "b", "c"]), [true, true, false]);
    let s = "sh:path ex:when ; sh:lessThan ex:until";
    assert_eq!(conforms(s, DATA, &["d"]), [true]);
}

#[test]
fn property_pairs_with_a_path_and_subset_of() {
    // SHACL 1.2 (#853): the other side is any path. a -> b -> c -> a by ex:next.
    let s = "sh:path ex:q ; sh:equals ( ex:next ex:next ex:next ex:q )";
    assert_eq!(conforms(s, DATA, &["a", "b", "c"]), [true, true, true]);
    let s = "sh:path ex:q ; sh:equals ( ex:next ex:q )";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [false, false]);
    let s = "sh:path ex:q ; sh:disjoint ( ex:next ex:p )";
    // a: q 2, b's p 5; b: q 5, c's p "five"; c: q 1, a's p 1, 2.
    assert_eq!(conforms(s, DATA, &["a", "b", "c"]), [true, true, false]);
    let s = "sh:path ex:q ; sh:lessThan ( [ sh:inversePath ex:next ] ex:q )";
    // The q of the node before: a 2 < c's 1, b 5 < a's 2, c 1 < b's 5.
    assert_eq!(conforms(s, DATA, &["a", "b", "c"]), [false, false, true]);
    let s = "sh:path ex:q ; sh:lessThanOrEquals ( ex:next ex:q )";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [true, false]);
    // sh:subsetOf: each value is a value of the other path too.
    let s = "sh:path ex:q ; sh:subsetOf ex:p";
    assert_eq!(conforms(s, DATA, &["a", "b", "c"]), [true, true, false]);
    let s = "sh:path ex:p ; sh:subsetOf ex:q";
    assert_eq!(conforms(s, DATA, &["a", "b", "z"]), [false, true, true]);
    // On a node shape, the focus node is the value.
    let s = "sh:subsetOf [ sh:oneOrMorePath ex:next ]";
    assert_eq!(conforms(s, DATA, &["a", "d"]), [true, false]);
}

#[test]
fn shacl_1_2_core_constraints() {
    // #854. sh:rootClass: the class itself or a SHACL subclass, and an IRI.
    let s = "sh:rootClass ex:Vehicle";
    assert_eq!(
        conforms(s, DATA, &["Vehicle", "Truck", "Car", "a"]),
        [true, true, true, false]
    );
    let s = "sh:path ex:next ; sh:rootClass ( ex:Truck ex:Car )";
    assert_eq!(conforms(s, DATA, &["a"]), [false]);
    // sh:singleLine: literals without a line break; other values pass.
    let lines = r#"ex:a ex:label "one line", ex:b . ex:b ex:label "two\nlines" .
        ex:c ex:label "tab\tis fine" . ex:d ex:label "form\ffeed" ."#;
    let s = "sh:path ex:label ; sh:singleLine true";
    assert_eq!(
        conforms(s, lines, &["a", "b", "c", "d"]),
        [true, false, true, false]
    );
    let s = "sh:path ex:label ; sh:singleLine false";
    assert_eq!(conforms(s, lines, &["b"]), [true]);
    // sh:someValue: at least one value conforms, so none when there is no value.
    let s = "sh:path ex:next ; sh:someValue [ sh:class ex:Car ]";
    assert_eq!(conforms(s, DATA, &["a", "c", "d"]), [false, true, false]);
    // sh:uniqueValuesFor: compared among the shape's own targets, whatever the focus node.
    let ids = r#"ex:r1 a ex:Record ; ex:id "1" . ex:r2 a ex:Record ; ex:id "2" ; ex:v 1 .
        ex:r3 a ex:Record ; ex:id "2" ; ex:v 2 . ex:r4 a ex:Record . ex:r5 a ex:Record .
        ex:other ex:id "1" ."#;
    let s = "sh:targetClass ex:Record ; sh:uniqueValuesFor ex:id";
    assert_eq!(
        conforms(s, ids, &["r1", "r2", "r3", "r4", "other"]),
        [true, false, false, true, false]
    );
    let s = "sh:targetClass ex:Record ; sh:uniqueValuesFor ( ex:id ex:v )";
    assert_eq!(
        conforms(s, ids, &["r2", "r3", "r4", "r5"]),
        [true, true, true, true]
    );
}

#[test]
fn constant_values_and_default_value() {
    // #858. sh:values adds its constants to the value nodes, also ones not in the data.
    let s = "sh:path ex:next ; sh:values ex:Zed ; sh:minCount 2";
    assert_eq!(conforms(s, DATA, &["a", "z"]), [true, false]);
    let s = "sh:path ex:next ; sh:values ex:Zed ; sh:class ex:Vehicle";
    assert_eq!(conforms(s, DATA, &["a", "z"]), [false, false]);
    let s = "sh:path ex:next ; sh:values ex:b ; sh:maxCount 1";
    assert_eq!(conforms(s, DATA, &["a", "c"]), [true, false]);
    // sh:defaultValue is the value node only when there is no other.
    let s = "sh:path ex:p ; sh:defaultValue 0 ; sh:minInclusive 1";
    assert_eq!(conforms(s, DATA, &["a", "z"]), [true, false]);
    let s = "sh:path ex:p ; sh:defaultValue 3 ; sh:minCount 1 ; sh:minInclusive 1";
    assert_eq!(conforms(s, DATA, &["z"]), [true]);
}

#[test]
fn rdf_1_2_terms() {
    // #855. sh:reifierShape: each reifier of the triple to a value conforms; with
    // sh:reificationRequired, a value needs one. An inverse path reifies the triple the
    // other way round.
    let data = r#"ex:a ex:age 23 {| ex:source ex:Doc |} .
        ex:b ex:age 30 ~ ex:r1 {| ex:note "no source" |} .
        ex:c ex:age 40 .
        ex:d ex:age 50 {| ex:source ex:Doc |} ~ ex:r2 .
        ex:r2 ex:source ex:Other ."#;
    let s =
        "sh:path ex:age ; sh:reifierShape [ sh:property [ sh:path ex:source ; sh:minCount 1 ] ]";
    assert_eq!(
        conforms(s, data, &["a", "b", "c", "d"]),
        [true, false, true, true]
    );
    let required = format!("{s} ; sh:reificationRequired true");
    assert_eq!(
        conforms(&required, data, &["a", "b", "c", "d"]),
        [true, false, false, true]
    );
    let s = "sh:path [ sh:inversePath ex:age ] ; sh:reificationRequired true ; \
        sh:reifierShape [ sh:property [ sh:path ex:source ; sh:minCount 1 ] ]";
    assert_eq!(
        conforms(s, "ex:x ex:age ex:y {| ex:source ex:Doc |} .", &["y"]),
        [true]
    );
    assert_eq!(conforms(s, "ex:x ex:age ex:y .", &["y"]), [false]);
    // sh:nodeKind sh:TripleTerm.
    let terms = "ex:r1 rdf:reifies <<( ex:a ex:age 23 )>> . ex:r2 rdf:reifies ex:NotATriple .";
    let s = "sh:path rdf:reifies ; sh:nodeKind sh:TripleTerm";
    assert_eq!(conforms(s, terms, &["r1", "r2"]), [true, false]);
    // sh:uniqueLang: the base direction is part of what must be unique.
    let langs = r#"ex:a ex:label "A"@ar, "A"@ar--ltr, "A"@ar--rtl .
        ex:b ex:label "A"@ar--ltr, "B"@AR--ltr ."#;
    let s = "sh:path ex:label ; sh:uniqueLang true";
    assert_eq!(conforms(s, langs, &["a", "b"]), [true, false]);
}

#[test]
fn logic() {
    let s = "sh:not [ sh:path ex:p ; sh:minCount 2 ]";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [false, true]);
    let s = "sh:and ( [ sh:path ex:p ; sh:minCount 1 ] [ sh:path ex:q ; sh:hasValue 5 ] )";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [false, true]);
    let s = "sh:or ( [ sh:path ex:q ; sh:hasValue 1 ] [ sh:path ex:q ; sh:hasValue 5 ] )";
    assert_eq!(conforms(s, DATA, &["a", "b", "c"]), [false, true, true]);
    let s = "sh:xone ( [ sh:class ex:Vehicle ] [ sh:path ex:q ; sh:hasValue 5 ] )";
    // a: Vehicle only; b: both; c: neither.
    assert_eq!(conforms(s, DATA, &["a", "b", "c"]), [true, false, false]);
}

#[test]
fn shape_based() {
    let shapes = "
        ex:Small sh:path ex:p ; sh:maxInclusive 2 .
        ex:S2 sh:property [ sh:path ex:next ; sh:node ex:HasQ5 ] .
        ex:HasQ5 sh:property [ sh:path ex:q ; sh:hasValue 5 ] .";
    let g = graph(shapes);
    let data = graph(DATA);
    let s = Shapes::compile_with(&g, &[ex("S2"), ex("Small")]).unwrap();
    let v = Validator::new(&s, &data);
    let s2 = s.shape(&ex("S2")).unwrap();
    // a -> b (q 5), b -> c (q 1).
    assert!(v.conforms_to(&ex("a"), s2));
    assert!(!v.conforms_to(&ex("b"), s2));
    let small = s.shape(&ex("Small")).unwrap();
    assert!(v.conforms_to(&ex("a"), small));
    assert!(!v.conforms_to(&ex("b"), small));

    // Qualified: at least one value is >= 2, at most one.
    let s = "sh:path ex:p ; sh:qualifiedValueShape [ sh:minInclusive 2 ] ; sh:qualifiedMinCount 1 ; sh:qualifiedMaxCount 1";
    assert_eq!(conforms(s, DATA, &["a", "b", "c"]), [true, true, false]);
    // Disjoint siblings: a value matching both qualified shapes counts for neither.
    let s = "
        sh:property [ sh:path ex:p ; sh:qualifiedValueShape [ sh:minInclusive 1 ] ;
                      sh:qualifiedMinCount 2 ; sh:qualifiedValueShapesDisjoint true ] ;
        sh:property [ sh:path ex:p ; sh:qualifiedValueShape [ sh:minInclusive 2 ] ;
                      sh:qualifiedMinCount 0 ; sh:qualifiedValueShapesDisjoint true ]";
    assert_eq!(conforms(s, DATA, &["a"]), [false]);
}

#[test]
fn closed() {
    let s = "sh:closed true ; sh:ignoredProperties ( rdf:type ex:name ex:code ex:next ) ;
             sh:property [ sh:path ex:p ] , [ sh:path ex:q ]";
    assert_eq!(conforms(s, DATA, &["a", "c"]), [true, false]);
}

#[test]
fn values() {
    let s = "sh:path ex:q ; sh:hasValue 2";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [true, false]);
    let s = "sh:path ex:p ; sh:in ( 1 2 3 )";
    assert_eq!(conforms(s, DATA, &["a", "b", "z"]), [true, false, true]);
}

#[test]
fn paths() {
    // a -next-> b -next-> c -next-> a.
    let s = "sh:path ( ex:next ex:next ) ; sh:hasValue ex:c";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [true, false]);
    let s = "sh:path [ sh:inversePath ex:next ] ; sh:hasValue ex:c";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [true, false]);
    let s = "sh:path [ sh:alternativePath ( ex:p ex:q ) ] ; sh:minCount 3";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [false, false]);
    let s = "sh:path [ sh:alternativePath ( ex:p ex:q ex:code ) ] ; sh:minCount 3";
    assert_eq!(conforms(s, DATA, &["a"]), [true]);
    let s = "sh:path [ sh:zeroOrMorePath ex:next ] ; sh:minCount 3 ; sh:maxCount 3";
    assert_eq!(conforms(s, DATA, &["a"]), [true]);
    let s = "sh:path [ sh:oneOrMorePath ex:next ] ; sh:hasValue ex:a";
    assert_eq!(conforms(s, DATA, &["a"]), [true]);
    let s = "sh:path [ sh:zeroOrOnePath ex:next ] ; sh:in ( ex:a ex:b )";
    assert_eq!(conforms(s, DATA, &["a", "b"]), [true, false]);
    let s = "sh:path ( [ sh:inversePath ex:next ] [ sh:inversePath ex:next ] ) ; sh:hasValue ex:b";
    assert_eq!(conforms(s, DATA, &["a"]), [true]);
}

#[test]
fn targets_and_full_validation() {
    let shapes = graph(
        "ex:V a sh:NodeShape ; sh:targetClass ex:Vehicle ; sh:property [ sh:path ex:q ; sh:minInclusive 2 ] .
         ex:N a sh:NodeShape ; sh:targetNode ex:c ; sh:property [ sh:path ex:q ; sh:minInclusive 2 ] .
         ex:Off a sh:NodeShape ; sh:targetSubjectsOf ex:p ; sh:deactivated true ; sh:property [ sh:path ex:q ; sh:maxCount 0 ] .
         ex:Obj a sh:NodeShape ; sh:targetObjectsOf ex:next ; sh:nodeKind sh:IRI .
         ex:Car a rdfs:Class, sh:NodeShape ; sh:property [ sh:path ex:q ; sh:hasValue 1 ] .",
    );
    let data = graph(DATA);
    let s = Shapes::compile(&shapes).unwrap();
    let v = Validator::new(&s, &data);
    // a is a Car (and a Vehicle) with q 2: the implicit class target ex:Car fails it.
    assert!(!v.conforms(&ex("a")));
    assert!(v.conforms(&ex("b")));
    assert!(!v.conforms(&ex("c")));
    assert!(v.conforms(&ex("z")));
    let mut bad: Vec<String> = v
        .validate()
        .into_iter()
        .map(|(f, id)| format!("{f} {}", s.get(id).node))
        .collect();
    bad.sort();
    assert_eq!(
        bad,
        [
            "<http://example.com/a> <http://example.com/Car>",
            "<http://example.com/c> <http://example.com/N>"
        ]
    );
    assert!(
        s.reads()
            .unwrap()
            .contains("http://www.w3.org/1999/02/22-rdf-syntax-ns#type")
    );
}

#[test]
fn shacl_1_2_targets_and_closed_by_types() {
    // #856: sh:targetWhere, sh:shape in the data, sh:ShapeClass and sh:closed sh:ByTypes.
    let shapes = graph(
        "ex:Adult a sh:NodeShape ;
           sh:targetWhere [ sh:class ex:Person ; sh:property [ sh:path ex:age ; sh:minInclusive 18 ; sh:minCount 1 ] ] ;
           sh:property [ sh:path ex:votedFor ; sh:minCount 1 ] .
         ex:Named a sh:NodeShape ; sh:property [ sh:path ex:name ; sh:minCount 1 ] .
         ex:Person a sh:ShapeClass ; sh:property [ sh:path ex:age ] ; sh:property [ sh:path ex:name ] ;
           sh:closed sh:ByTypes .
         ex:Voter a rdfs:Class ; rdfs:subClassOf ex:Person ; sh:property [ sh:path ex:votedFor ] .
         ex:VoterExtra a sh:NodeShape ; sh:targetClass ex:Voter ; sh:node [ a sh:NodeShape ; sh:property [ sh:path ex:ward ] ] .",
    );
    let data = graph(
        "ex:Voter rdfs:subClassOf ex:Person .
         ex:kid a ex:Person ; ex:age 12 ; ex:name \"Kid\" .
         ex:adult a ex:Person ; ex:age 30 ; ex:name \"Adult\" .
         ex:voter a ex:Voter ; ex:age 40 ; ex:name \"Voter\" ; ex:votedFor ex:x ; ex:ward 3 .
         ex:stray a ex:Person ; ex:age 50 ; ex:name \"Stray\" ; ex:votedFor ex:x ; ex:ward 4 .
         ex:thing ex:label \"named\" ; sh:shape ex:Named .",
    );
    let s = Shapes::compile(&shapes).unwrap();
    let expected = [
        // An adult without a vote.
        "<http://example.com/adult> <http://example.com/Adult>",
        // Not a voter, so neither ex:votedFor nor ex:ward is one of its types' properties.
        "<http://example.com/stray> <http://example.com/Person>",
        // Names ex:Named in the data, and has no ex:name.
        "<http://example.com/thing> <http://example.com/Named>",
    ];
    let (_store, stored) = crate::tests_ids::stored(&data);
    for v in [Validator::new(&s, &data), Validator::new(&s, &stored)] {
        let mut bad: Vec<String> = v
            .validate()
            .into_iter()
            .map(|(f, id)| format!("{f} {}", s.get(id).node))
            .collect();
        bad.sort();
        assert_eq!(bad, expected);
        assert!(!v.conforms(&ex("thing")));
        assert!(v.conforms(&ex("kid")));
        assert!(v.conforms(&ex("voter")));
        assert!(v.is_target(&ex("adult"), s.shape(&ex("Adult")).unwrap()));
        assert!(!v.is_target(&ex("kid"), s.shape(&ex("Adult")).unwrap()));
    }
    // A sh:targetWhere may target any node, so validation may read any predicate.
    assert!(s.reads().is_none());
    // Nodes that name a shape with sh:shape are focus nodes, so it is always read.
    let named = Shapes::compile(&graph(
        "ex:Named a sh:NodeShape ; sh:property [ sh:path ex:name ; sh:minCount 1 ] .",
    ))
    .unwrap();
    assert!(
        named
            .reads()
            .unwrap()
            .contains("http://www.w3.org/ns/shacl#shape")
    );
}

#[test]
fn target_where_candidates() {
    // #856: a property condition bounds the nodes a sh:targetWhere tries; with none, every
    // subject and object is tried once.
    let shapes = graph(
        "ex:P a sh:NodeShape ; sh:targetWhere [ sh:property [ sh:path ex:age ; sh:minCount 1 ] ] .
         ex:I a sh:NodeShape ; sh:targetWhere [ sh:property [ sh:path [ sh:inversePath ex:knows ] ; sh:hasValue ex:a ] ] .
         ex:A a sh:NodeShape ; sh:targetWhere [ sh:and ( [ sh:nodeKind sh:IRI ] [ sh:node [ sh:property [ sh:path ex:name ; sh:minCount 2 ] ] ] ) ] .
         ex:O a sh:NodeShape ; sh:targetWhere [ sh:property [ sh:path ex:age ; sh:maxCount 1 ] ] .",
    );
    let data = graph(
        "ex:a ex:age 1 ; ex:knows ex:b .
         ex:b ex:name \"B\" ; ex:knows ex:c .",
    );
    let s = Shapes::compile(&shapes).unwrap();
    let v = Validator::new(&s, &data);
    let candidates = |shape: &str| {
        let where_shape = s
            .get(s.shape(&ex(shape)).unwrap())
            .targets
            .iter()
            .find_map(|t| match t {
                crate::shapes::Target::Where(w) => Some(*w),
                _ => None,
            })
            .unwrap();
        let mut out = Vec::new();
        v.where_candidates(where_shape, &data, &mut out);
        let mut out: Vec<String> = out.iter().map(|t| t.to_string()).collect();
        out.sort();
        out
    };
    assert_eq!(candidates("P"), ["<http://example.com/a>"]);
    assert_eq!(
        candidates("I"),
        ["<http://example.com/b>", "<http://example.com/c>"]
    );
    assert_eq!(candidates("A"), ["<http://example.com/b>"]);
    // sh:maxCount alone bounds nothing: every subject and object, each once.
    assert_eq!(
        candidates("O"),
        [
            "\"1\"^^<http://www.w3.org/2001/XMLSchema#integer>",
            "\"B\"",
            "<http://example.com/a>",
            "<http://example.com/b>",
            "<http://example.com/c>"
        ]
    );
}

#[test]
fn errors() {
    let g = graph("ex:S sh:path ex:p ; sh:pattern \"(\" .");
    assert!(Shapes::compile_with(&g, &[ex("S")]).is_err());
    let g = graph("ex:S sh:sparql [ ] ; sh:targetNode ex:a .");
    assert!(Shapes::compile(&g).is_err());
    let g = graph("ex:T sh:targetNode ex:a .");
    assert!(Shapes::compile_with(&g, &[ex("Missing")]).is_err());
}

const RULES: &str = r#"
ex:weight a compat:Rule ; compat:vehiclePath ex:weight ; compat:edgePath ex:maxWeight ;
    compat:constraint sh:minInclusive ; rdfs:label "Gewicht"@nl, "Weight"@en .
ex:height a compat:Rule ; compat:vehiclePath ex:height ;
    compat:edgePath ( ex:crosses ex:clearance ) ; compat:constraint sh:minExclusive .
ex:fuel a compat:Rule ; compat:vehiclePath ex:fuel ; compat:edgePath ex:fuelAllowed ;
    compat:constraint sh:hasValue ; compat:whenMissing compat:Fail ; compat:noneValue ex:Any .
ex:zones a compat:Rule ; compat:vehiclePath ex:zone ; compat:edgePath ex:zone ;
    compat:constraint sh:in ; rdfs:label "Zones" ; sh:message "Not in the vehicle's zones" .
ex:kg a compat:Rule ; compat:vehiclePath ex:axleT ; compat:edgePath ex:maxAxleKg ;
    compat:constraint sh:minInclusive ; compat:factor 1000 .
"#;

const VEHICLES: &str = r#"
ex:truck ex:weight 30 ; ex:height 4.2 ; ex:fuel ex:Diesel ; ex:zone ex:Z1, ex:Z2 ; ex:axleT 10 .
ex:van ex:weight 3.5 ; ex:fuel ex:Diesel, ex:Any .
ex:bus ex:fuel ex:Electric, ex:Hydrogen .
"#;

const ROADS: &str = r#"
ex:r1 ex:maxWeight 40 ; ex:fuelAllowed ex:Diesel ; ex:zone ex:Z1 ; ex:maxAxleKg 11500 .
ex:r2 ex:maxWeight 7.5 ; ex:crosses ex:bridge ; ex:fuelAllowed ex:Diesel .
ex:r3 ex:crosses ex:low ; ex:zone ex:Z3 .
ex:r4 ex:fuelAllowed ex:Hydrogen ; ex:maxAxleKg 9000 .
ex:bridge ex:clearance 5.0 . ex:low ex:clearance 4.2 .
"#;

fn compat_conforms(vehicle: &str, roads: &[&str]) -> Vec<bool> {
    let rules = graph(RULES);
    let vehicles = graph(VEHICLES);
    let data = graph(ROADS);
    let c = compat::compile(&rules, &vehicles, &ex(vehicle), None).unwrap();
    let s = Shapes::compile_with(&c.graph, std::slice::from_ref(&c.shape)).unwrap();
    let id = s.shape(&c.shape).unwrap();
    let v = Validator::new(&s, &data);
    roads.iter().map(|r| v.conforms_to(&ex(r), id)).collect()
}

#[test]
fn compatibility_rules() {
    // Truck: 30 t (r2 7.5 fails), 4.2 m (r3's 4.2 m bridge is not above it), diesel and no
    // missing fuel (r3 fails), zones Z1 Z2 (r3 is Z3), axle 10 t = 10000 kg (r4 9000 fails).
    assert_eq!(
        compat_conforms("truck", &["r1", "r2", "r3", "r4"]),
        [true, false, false, false]
    );
    // Van: 3.5 t, no height or zone (not checked), diesel or anything where no fuel is given.
    assert_eq!(
        compat_conforms("van", &["r1", "r2", "r3", "r4"]),
        [true, true, true, false]
    );
    // Bus: only fuel, either of two (r4); a road without fuel fails.
    assert_eq!(
        compat_conforms("bus", &["r1", "r3", "r4"]),
        [false, false, true]
    );
    let rules = graph(RULES);
    let c = compat::compile(
        &rules,
        &graph(VEHICLES),
        &ex("bus"),
        Some(NamedNode::new_unchecked("http://example.com/BusShape")),
    )
    .unwrap();
    assert_eq!((c.checked, c.skipped), (1, 4));
    assert_eq!(c.shape, ex("BusShape"));
    assert!(c.reads.contains("http://example.com/clearance"));
}

/// What the one rule of `rules` says of each of `edges`, for `ex:v` in `vehicle` (#941).
fn three_states(rules: &str, vehicle: &str, data: &str, edges: &[&str]) -> Vec<&'static str> {
    let (rules, vehicles, data) = (graph(rules), graph(vehicle), graph(data));
    let conforms = |unknown| {
        let c = compat::compile_with(&rules, &vehicles, &ex("v"), None, unknown, None).unwrap();
        assert!(c.open);
        let s = Shapes::compile_with(&c.graph, std::slice::from_ref(&c.shape)).unwrap();
        let id = s.shape(&c.shape).unwrap();
        let v = Validator::new(&s, &data);
        let of = |e: &&str| v.conforms_to(&ex(e), id);
        edges.iter().map(of).collect::<Vec<_>>()
    };
    let lenient = conforms(compat::Unknown::Pass);
    let strict = conforms(compat::Unknown::Fail);
    let state = |(l, s)| match (l, s) {
        (true, true) => "pass",
        (true, false) => "unknown",
        (false, false) => "fail",
        (false, true) => panic!("passes only where unknown fails"),
    };
    lenient.into_iter().zip(strict).map(state).collect()
}

#[test]
fn a_rule_can_leave_a_missing_value_unknown() {
    let rule = |more: &str| {
        format!(
            "ex:r a compat:Rule ; compat:vehiclePath ex:need ; compat:edgePath ex:has ;
                compat:whenMissing compat:Unknown ; {more} ."
        )
    };
    let edges = "ex:good ex:has 5 . ex:bad ex:has 3 . ex:mixed ex:has 3, 5 .";
    let at = ["good", "bad", "mixed", "none"];
    let is = |constraint: &str| {
        let rule = rule(&format!("compat:constraint {constraint}"));
        three_states(&rule, "ex:v ex:need 5 .", edges, &at)
    };
    assert_eq!(is("sh:minInclusive"), ["pass", "fail", "fail", "unknown"]);
    assert_eq!(is("sh:hasValue"), ["pass", "fail", "pass", "unknown"]);
    assert_eq!(is("sh:in"), ["pass", "fail", "fail", "unknown"]);

    // Ranked: a category without a rank tells as little as none.
    let ranked = format!(
        "{} ex:low ex:t 3 . ex:high ex:t 5 .",
        rule("compat:constraint sh:minInclusive ; compat:rank ex:t")
    );
    let data = "ex:good ex:has ex:high . ex:bad ex:has ex:low . ex:odd ex:has ex:other .
                ex:both ex:has ex:low, ex:other .";
    assert_eq!(
        three_states(
            &ranked,
            "ex:v ex:need 5 .",
            data,
            &["good", "bad", "odd", "both", "none"]
        ),
        ["pass", "fail", "unknown", "fail", "unknown"]
    );
}

/// What a vehicle's value stands for (#980): a road that wants a permit for a trailer.
#[test]
fn options_of_a_vehicle() {
    let rule = |constraint: &str, more: &str| {
        format!(
            "ex:r a compat:Rule ; compat:vehiclePath ex:trailer ; compat:edgePath ex:trailers ;
                compat:constraint {constraint} {more} ;
                compat:option [ compat:choice ex:None ; compat:anyEdge true ] ,
                    [ compat:choice ex:Light ; compat:accepts ex:Yes ; compat:maybe ex:Permit ] ,
                    [ compat:choice ex:Heavy, ex:Wide ; compat:maybe ex:Permit ] ."
        )
    };
    let edges = "ex:yes ex:trailers ex:Yes . ex:permit ex:trailers ex:Permit .
        ex:no ex:trailers ex:No . ex:both ex:trailers ex:Yes, ex:Permit .
        ex:mixed ex:trailers ex:Yes, ex:No .";
    let at = ["yes", "permit", "no", "both", "mixed", "unsaid"];
    let is = |rules: &str, trailer: &str| {
        let vehicle = format!("ex:v ex:trailer {trailer} .");
        three_states(rules, &vehicle, edges, &at)
    };
    let every = rule("sh:in", "");
    assert_eq!(
        is(&every, "ex:Light"),
        ["pass", "unknown", "fail", "unknown", "fail", "pass"]
    );
    // Nothing is accepted for certain.
    assert_eq!(
        is(&every, "ex:Wide"),
        ["fail", "unknown", "fail", "fail", "fail", "pass"]
    );
    let one = rule("sh:hasValue", "; compat:whenMissing compat:Fail");
    assert_eq!(
        is(&one, "ex:Light"),
        ["pass", "unknown", "fail", "pass", "pass", "fail"]
    );
    assert_eq!(
        is(&one, "ex:Wide"),
        ["fail", "unknown", "fail", "unknown", "fail", "fail"]
    );
    // Several values are alternatives, and one that is no choice stands for itself.
    assert_eq!(
        is(&every, "ex:Wide, ex:Light, ex:No"),
        ["pass", "unknown", "pass", "unknown", "pass", "pass"]
    );
    // Any edge, also one without a value where that fails; the rule counts as checked.
    let strict = graph(&rule("sh:in", "; compat:whenMissing compat:Fail"));
    for trailer in ["ex:None", "ex:None, ex:Wide"] {
        let vehicle = graph(&format!("ex:v ex:trailer {trailer} ."));
        let c = compat::compile(&strict, &vehicle, &ex("v"), None).unwrap();
        assert_eq!((c.checked, c.skipped, c.open), (1, 0, false));
        let s = Shapes::compile_with(&c.graph, std::slice::from_ref(&c.shape)).unwrap();
        let id = s.shape(&c.shape).unwrap();
        let data = graph(edges);
        let v = Validator::new(&s, &data);
        assert!(at.iter().all(|e| v.conforms_to(&ex(e), id)));
    }
}

#[test]
fn bad_options() {
    let vehicle = graph("ex:v ex:need 5 .");
    for (constraint, option, says) in [
        (
            "sh:minInclusive",
            "compat:choice 5 ; compat:accepts 6",
            "goes with",
        ),
        ("sh:in", "compat:accepts 6", "compat:choice"),
        ("sh:in", "compat:choice 5", "compat:accepts"),
        (
            "sh:in",
            "compat:choice 5 ; compat:anyEdge false",
            "compat:accepts",
        ),
        (
            "sh:in",
            "compat:choice 5 ; compat:anyEdge ex:yes",
            "true or false",
        ),
    ] {
        let rules = graph(&format!(
            "ex:r compat:vehiclePath ex:need ; compat:edgePath ex:has ;
                compat:constraint {constraint} ; compat:option [ {option} ] ."
        ));
        let error = compat::compile(&rules, &vehicle, &ex("v"), None)
            .expect_err(option)
            .to_string();
        assert!(error.contains(says), "{option}: {error}");
    }
}

/// Whether `edges` pass `rules` for `ex:v`, with what is unknown passing and failing.
fn both_ways(rules: &str, vehicle: &str, data: &str, edges: &[&str]) -> [Vec<bool>; 2] {
    let (rules, vehicles, data) = (graph(rules), graph(vehicle), graph(data));
    [compat::Unknown::Pass, compat::Unknown::Fail].map(|unknown| {
        let c = compat::compile_with(&rules, &vehicles, &ex("v"), None, unknown, None).unwrap();
        let s = Shapes::compile_with(&c.graph, std::slice::from_ref(&c.shape)).unwrap();
        let id = s.shape(&c.shape).unwrap();
        let v = Validator::new(&s, &data);
        edges.iter().map(|e| v.conforms_to(&ex(e), id)).collect()
    })
}

/// An edge without a value that `compat:implied` applies to is as one with the implied values
/// (#979), and one that `compat:fallbackPath` finds a value for as one with that value (#943),
/// whatever the rule: compared with edges that have them.
#[test]
fn a_fallback_or_implied_value_counts_as_the_edges_own() {
    let ranks = "ex:low ex:t 3 . ex:high ex:t 5 .";
    let options = "compat:option [ compat:choice 5 ; compat:accepts 4 ; compat:maybe 3 ]";
    let values = [
        "3", "5", "3, 5", "4", "ex:low", "ex:high", "ex:other", "ex:None",
    ];
    let mut data = String::new();
    for (i, v) in values.iter().enumerate() {
        let next = (i + 1) % values.len();
        data += &format!(
            "ex:has{i} ex:has {v} . ex:says{i} ex:says ex:No{i} . ex:up{i} ex:in ex:has{i} .
             ex:own{i} ex:has {v} ; ex:in ex:has{next} ; ex:says ex:No{next} .
             ex:upSays{i} ex:in ex:has{i} ; ex:says ex:No{next} . "
        );
    }
    data += "ex:silent ex:other 1 .";
    let edges = |of: &str| {
        (0..values.len())
            .map(|i| format!("{of}{i}"))
            .collect::<Vec<_>>()
    };
    let mut seen = std::collections::HashSet::new();
    for constraint in [
        "sh:minInclusive",
        "sh:minExclusive",
        "sh:maxInclusive",
        "sh:hasValue",
        "sh:in",
        "sh:minInclusive ; compat:rank ex:t",
        "sh:minInclusive ; compat:factor 0.8",
        &format!("sh:in ; {options}"),
        &format!("sh:hasValue ; {options}"),
        "sh:hasValue ; compat:noneValue ex:None",
        "sh:in ; compat:noneValue ex:None",
    ] {
        for vehicle in ["5", "3, 5", "5, ex:None", "ex:None"] {
            if vehicle.contains("None") && !constraint.contains("None") {
                continue;
            }
            for missing in ["Pass", "Fail", "Unknown"] {
                let rule = format!(
                    "{ranks} ex:r a compat:Rule ; compat:vehiclePath ex:need ;
                        compat:edgePath ex:has ; compat:whenMissing compat:{missing} ;
                        compat:constraint {constraint} ."
                );
                let mut implied = rule.clone();
                for (i, v) in values.iter().enumerate() {
                    implied += &format!(
                        " ex:r compat:implied [ compat:value {v} ;
                            compat:when [ sh:path ex:says ; sh:hasValue ex:No{i} ] ] ."
                    );
                }
                let up = " ex:r compat:fallbackPath ( ex:in ex:has ) .";
                let both = format!("{implied} {up}");
                let up = format!("{rule} {up}");
                let vehicle = format!("ex:v ex:need {vehicle} .");
                let ask = |rules: &str, edges: &[String]| {
                    let edges: Vec<&str> = edges.iter().map(String::as_str).collect();
                    both_ways(rules, &vehicle, &data, &edges)
                };
                let at = format!("{constraint}, {missing}: {vehicle}");
                let own = ask(&rule, &edges("has"));
                assert_eq!(own, ask(&implied, &edges("says")), "{at}");
                assert_eq!(own, ask(&up, &edges("up")), "{at}");
                // The edge's own value first, then the fallback, then what is implied.
                let of = ["has", "own", "up", "upSays", "says"];
                let all: Vec<String> = of.iter().flat_map(|of| edges(of)).collect();
                let expected = own.clone().map(|own| own.repeat(of.len()));
                assert_eq!(expected, ask(&both, &all), "{at}");
                // An edge with a value, and one that says nothing, are as without it.
                assert_eq!(own, ask(&implied, &edges("has")), "{at}");
                let silent = ["silent".to_owned()];
                for rules in [&implied, &up, &both] {
                    assert_eq!(ask(&rule, &silent), ask(rules, &silent), "{at}");
                }
                seen.extend(own.into_iter().flatten());
            }
        }
    }
    assert_eq!(seen.len(), 2);
}

/// What applies together, and shapes other than a value (#979).
#[test]
fn what_a_missing_value_implies() {
    let rule = |constraint: &str, missing: &str| {
        format!(
            "ex:r a compat:Rule ; compat:vehiclePath ex:need ; compat:edgePath ex:has ;
                compat:constraint {constraint} ; compat:whenMissing compat:{missing} ;
                compat:implied [ compat:when [ sh:path ex:notApplicable ; sh:hasValue ex:has ] ] ,
                    [ compat:when ex:NoWire ; compat:value 9 ] ,
                    [ compat:when [ sh:property [ sh:path ex:kind ; sh:in ( ex:Old ) ;
                        sh:minCount 1 ] ] ; compat:value 1 ] .
             ex:NoWire sh:targetClass ex:Edge ; sh:and ( ex:Wireless ) .
             ex:Wireless sh:path ex:wire ; sh:maxCount 0 ."
        )
    };
    let data = "ex:na ex:notApplicable ex:has ; ex:wire 1 . ex:naOld ex:kind ex:Old ; ex:wire 1 ;
            ex:notApplicable ex:has .
        ex:naOther ex:notApplicable ex:length ; ex:wire 1 . ex:wireless ex:kind ex:New .
        ex:old ex:kind ex:Old ; ex:wire 1 . ex:oldWireless ex:kind ex:Old .
        ex:own ex:has 1 ; ex:notApplicable ex:has .";
    let at = [
        "na",
        "naOld",
        "naOther",
        "wireless",
        "old",
        "oldWireless",
        "own",
    ];
    let is = |constraint: &str, missing: &str| {
        both_ways(&rule(constraint, missing), "ex:v ex:need 9 .", data, &at)
    };
    let (y, n) = (true, false);
    // Every value has to pass, so 9 and 1 together do not; an edge's own value goes first.
    let every = |other| vec![y, y, other, y, n, n, n];
    assert_eq!(is("sh:minInclusive", "Fail"), [every(n), every(n)]);
    assert_eq!(is("sh:minInclusive", "Pass"), [every(y), every(y)]);
    assert_eq!(is("sh:minInclusive", "Unknown"), [every(y), every(n)]);
    // One value is enough.
    let one = |other| vec![y, y, other, y, n, y, n];
    assert_eq!(is("sh:hasValue", "Fail"), [one(n), one(n)]);
    assert_eq!(is("sh:hasValue", "Pass"), [one(y), one(y)]);

    // The compiled shapes hold the whole shape, without its target.
    let c = compat::compile(
        &graph(&rule("sh:in", "Fail")),
        &graph("ex:v ex:need 9 ."),
        &ex("v"),
        None,
    )
    .unwrap();
    let has = |s: &str, p| {
        c.graph
            .iter()
            .any(|t| t.subject.to_string() == ex(s).to_string() && t.predicate == p)
    };
    assert!(has("NoWire", crate::vocab::sh::AND) && has("Wireless", crate::vocab::sh::MAX_COUNT));
    assert!(!has("NoWire", crate::vocab::sh::TARGET_CLASS));
}

/// Records, and their fields, on an edge or a record that says a value does not apply (#979),
/// and those of the fallback path (#943).
#[test]
fn fallback_and_implied_in_records() {
    let rules = |constraint: &str| {
        format!(
            "ex:r a compat:Rule ; compat:edgePath ex:record ; compat:constraint {constraint} ;
                compat:whenMissing compat:Fail ;
                compat:implied [ compat:when [ sh:path ex:na ; sh:hasValue ex:record ] ] ;
                compat:fallbackPath ( ex:in ex:record ) ;
                compat:field [ compat:vehiclePath ex:load ; compat:edgePath ex:max ;
                    compat:constraint sh:minInclusive ; compat:whenMissing compat:Fail ;
                    compat:implied [ compat:when [ sh:path ex:kind ; sh:hasValue ex:Strong ] ;
                        compat:value 30 ] , [ compat:when [ sh:path ex:kind ; sh:hasValue ex:Weak ] ;
                        compat:value 10 ] ] ."
        )
    };
    let data = "ex:good ex:record [ ex:max 22 ] . ex:bad ex:record [ ex:max 18 ] .
        ex:strong ex:record [ ex:kind ex:Strong ] . ex:weak ex:record [ ex:kind ex:Weak ] .
        ex:open ex:record [ ex:kind ex:Other ] . ex:exempt ex:na ex:record .
        ex:inGood ex:in ex:good . ex:inWeak ex:in ex:weak ; ex:na ex:record .
        ex:own ex:record [ ex:max 22 ] ; ex:in ex:bad .";
    let at = [
        "good", "bad", "strong", "weak", "open", "exempt", "none", "inGood", "inWeak", "own",
    ];
    for constraint in ["sh:in", "sh:hasValue"] {
        let says = vec![
            true, false, true, false, false, true, false, true, false, true,
        ];
        assert_eq!(
            both_ways(&rules(constraint), "ex:v ex:load 20 .", data, &at),
            [says.clone(), says],
            "{constraint}"
        );
    }
}

#[test]
fn bad_implied() {
    let vehicle = graph("ex:v ex:need 5 .");
    for (more, implied, says) in [
        (
            "compat:fallbackPath ex:a, ex:b ;",
            "compat:when [ sh:nodeKind sh:IRI ]",
            "one compat:fallbackPath",
        ),
        ("", "compat:value 5", "one compat:when"),
        ("", "compat:when ex:A, ex:B", "one compat:when"),
        ("", "compat:when ex:Nothing", "not a shape"),
        ("", "compat:when 5", "not a shape"),
        (
            "",
            "compat:when [ sh:sparql [ sh:select \"\" ] ]",
            "SHACL Core",
        ),
        (
            "compat:field [ compat:vehiclePath ex:need ; compat:edgePath ex:max ;
                compat:constraint sh:in ] ;",
            "compat:when [ sh:nodeKind sh:IRI ] ; compat:value 5",
            "compat:field",
        ),
    ] {
        let rules = graph(&format!(
            "ex:r compat:vehiclePath ex:need ; compat:edgePath ex:has ; {more}
                compat:constraint sh:in ; compat:implied [ {implied} ] ."
        ));
        let error = compat::compile(&rules, &vehicle, &ex("v"), None)
            .expect_err(implied)
            .to_string();
        assert!(error.contains(says), "{implied}: {error}");
    }
}

/// Records (#941): a missing field or a missing selection leaves the edge unknown, unless
/// another record settles it.
#[test]
fn unknown_values_in_records() {
    let rules = |constraint: &str| {
        format!(
            "ex:r a compat:Rule ; compat:edgePath ex:record ; compat:constraint {constraint} ;
                compat:field [ compat:vehiclePath ex:load ; compat:edgePath ex:max ;
                    compat:constraint sh:minInclusive ; compat:whenMissing compat:Unknown ] ;
                compat:selectBy [ compat:vehiclePath ex:speed ; compat:edgePath ex:at ;
                    compat:constraint sh:minInclusive ; compat:whenMissing compat:Unknown ] ."
        )
    };
    let vehicle = "ex:v ex:load 20 ; ex:speed 100 .";
    let data = "ex:good ex:record [ ex:max 22 ; ex:at 120 ] .
        ex:bad ex:record [ ex:max 18 ; ex:at 120 ] .
        ex:slow ex:record [ ex:max 18 ; ex:at 80 ] .
        ex:noMax ex:record [ ex:at 120 ] .
        ex:noSpeed ex:record [ ex:max 18 ] .
        ex:fine ex:record [ ex:max 22 ] .";
    let at = ["good", "bad", "slow", "noMax", "noSpeed", "fine"];
    // Every record that applies passes. A record too weak whose speed is not known may apply;
    // one strong enough passes whether it applies or not.
    assert_eq!(
        three_states(&rules("sh:in"), vehicle, data, &at),
        ["pass", "fail", "pass", "unknown", "unknown", "pass"]
    );
    // One record passes and applies.
    assert_eq!(
        three_states(&rules("sh:hasValue"), vehicle, data, &at),
        ["pass", "fail", "fail", "unknown", "fail", "unknown"]
    );
}

/// The report on `roads` for `vehicle`: per failing result, the focus, the rule, the path,
/// the edge's value, the vehicle's values and the message with the edge's first value, as
/// `tt:compatibilityReport` gives it (#951, #1055).
fn compat_report(vehicle: &str, roads: &[&str]) -> Vec<String> {
    let rules = graph(RULES);
    let vehicles = graph(VEHICLES);
    let data = graph(ROADS);
    let c = compat::compile(&rules, &vehicles, &ex(vehicle), None).unwrap();
    let s = Shapes::compile_with(&c.graph, std::slice::from_ref(&c.shape)).unwrap();
    let id = s.shape(&c.shape).unwrap();
    let v = Validator::new(&s, &data);
    let foci: Vec<Term> = roads.iter().map(|r| ex(r)).collect();
    let short = |t: &Term| match t {
        Term::Literal(l) => l.value().to_owned(),
        t => t
            .to_string()
            .replace("http://example.com/", "")
            .replace(['<', '>'], ""),
    };
    let mut rows = Vec::new();
    v.report_foci(&foci, id, &mut |r| {
        let source = c.source_of(&r).expect("every result names its rule");
        fn with_path<'r, 'a>(
            r: &'r crate::ValidationResult<'a>,
        ) -> Option<&'r crate::ValidationResult<'a>> {
            if r.result_path.is_some() {
                return Some(r);
            }
            r.details.iter().find_map(with_path)
        }
        let at = with_path(&r).unwrap();
        let edge = match (&at.value, at.result_path.as_deref()) {
            (Some(v), _) => Some(v.clone()),
            (None, Some(p)) => p.values(&data, &r.focus_node).into_iter().next(),
            (None, None) => None,
        };
        let values: Vec<String> = source.vehicle_values.iter().map(short).collect();
        rows.push(format!(
            "{} {} {} {} [{}] {}",
            short(&r.focus_node),
            short(&source.rule),
            r.result_path
                .as_ref()
                .map_or("-".into(), |p| p.to_sparql())
                .replace("http://example.com/", "")
                .replace(['<', '>'], ""),
            r.value.as_ref().map_or("-".into(), short),
            values.join(" "),
            c.message(&r, edge.as_ref()).unwrap(),
        ));
    });
    rows.sort();
    rows
}

#[test]
fn compatibility_report() {
    // Each failure names its rule, the edge's value (none for sh:hasValue, SHACL reports
    // the focus' failure) and the vehicle's values, with a message from the rule.
    assert_eq!(
        compat_report("truck", &["r1", "r2", "r3", "r4"]),
        [
            "r2 weight maxWeight 7.5 [30] Weight: the vehicle needs at least 30, the edge has 7.5",
            "r3 fuel fuelAllowed - [Diesel] fuel / fuelAllowed: the vehicle needs Diesel, the edge has none",
            "r3 height (crosses/clearance) 4.2 [4.2] height / crosses/clearance: the vehicle needs more than 4.2, the edge has 4.2",
            "r3 zones zone Z3 [Z1 Z2] Not in the vehicle's zones",
            "r4 fuel fuelAllowed - [Diesel] fuel / fuelAllowed: the vehicle needs Diesel, the edge has Hydrogen",
            "r4 kg maxAxleKg 9000 [10] axleT / maxAxleKg: the vehicle needs at least 10 × 1000, the edge has 9000",
        ]
    );
    // A rule whose missing value passes is an sh:or of the node shape: its result is the
    // focus', and the rule and message come from its details.
    assert_eq!(
        compat_report("van", &["r1", "r2", "r3", "r4"]),
        [
            "r4 fuel - r4 [Any Diesel] fuel / fuelAllowed: the vehicle needs Diesel, the edge has Hydrogen"
        ]
    );
    // The shapes' own sh:message reads without the edge's value.
    let c = compat::compile(&graph(RULES), &graph(VEHICLES), &ex("truck"), None).unwrap();
    let mut messages: Vec<String> = c
        .graph
        .triples_for_predicate(oxigraph::model::NamedNodeRef::new_unchecked(
            "http://www.w3.org/ns/shacl#message",
        ))
        .map(|t| match t.object {
            oxigraph::model::TermRef::Literal(l) => l.value().to_owned(),
            o => o.to_string(),
        })
        .collect();
    messages.sort();
    messages.dedup();
    assert_eq!(
        messages,
        [
            "Not in the vehicle's zones",
            "Weight: the vehicle needs at least 30",
            "axleT / maxAxleKg: the vehicle needs at least 10 × 1000",
            "fuel / fuelAllowed: the vehicle needs Diesel; an edge without a value fails",
            "height / crosses/clearance: the vehicle needs more than 4.2",
        ]
    );
    // The report agrees with the conform-only check.
    for vehicle in ["truck", "van", "bus"] {
        let roads = ["r1", "r2", "r3", "r4"];
        let failing: std::collections::BTreeSet<String> = compat_report(vehicle, &roads)
            .iter()
            .map(|r| r.split(' ').next().unwrap().to_owned())
            .collect();
        let conforms = compat_conforms(vehicle, &roads);
        for (road, ok) in roads.iter().zip(conforms) {
            assert_eq!(!ok, failing.contains(*road), "{vehicle} on {road}");
        }
    }
}

#[test]
fn bad_rules() {
    let rules = graph(
        "ex:r compat:vehiclePath ex:a ; compat:edgePath ex:b ; compat:constraint sh:pattern .",
    );
    assert!(compat::compile(&rules, &graph(""), &ex("v"), None).is_err());
    let rules = graph("ex:r a compat:Rule ; compat:edgePath ex:b ; compat:constraint sh:in .");
    assert!(compat::compile(&rules, &graph(""), &ex("v"), None).is_err());
    let rules = graph(
        "ex:r compat:vehiclePath ex:a ; compat:edgePath ex:b ; compat:constraint sh:minInclusive .",
    );
    assert!(compat::compile(&rules, &graph("ex:v ex:a ex:notANumber ."), &ex("v"), None).is_err());
}

#[test]
fn validation_report() {
    use crate::ReportWriter;
    let shapes_graph = graph(
        r#"
        ex:Car a sh:NodeShape ; sh:targetClass ex:Car ;
            sh:property ex:Speed , ex:Name ;
            sh:sparql [ sh:select "SELECT $this WHERE { $this <http://example.com/broken> true }" ;
                        sh:message "broken"@en ] .
        ex:Speed sh:path ex:speed ; sh:maxInclusive 200 ; sh:minCount 1 ;
            sh:message "too fast"@en , "te snel"@nl .
        ex:Name sh:path ex:name ; sh:datatype xsd:string ; sh:severity sh:Warning .
        "#,
    );
    let data = graph(
        r#"
        ex:ok a ex:Car ; ex:speed 100 ; ex:name "ok" .
        ex:fast a ex:Car ; ex:speed 250, 300, 120 ; ex:name 7 .
        ex:none a ex:Car ; ex:broken true .
        "#,
    );
    let shapes = Shapes::compile(&shapes_graph).unwrap();
    let v = Validator::new(&shapes, &data);
    let mut results = Vec::new();
    v.report(&mut |r| {
        results.push((
            r.focus_node.to_string(),
            r.value.as_ref().map(Term::to_string),
            r.source_shape.to_string(),
            r.source_constraint_component.to_string(),
            r.severity.to_string(),
            r.messages.len(),
            r.result_path.as_ref().map(|p| p.to_sparql()),
        ))
    });
    results.sort();
    let sh = |l: &str| format!("<http://www.w3.org/ns/shacl#{l}>");
    let int = |i: i32| format!("\"{i}\"^^<http://www.w3.org/2001/XMLSchema#integer>");
    let ex = |l: &str| format!("<http://example.com/{l}>");
    let speed = Some("<http://example.com/speed>".to_owned());
    let name = Some("<http://example.com/name>".to_owned());
    assert_eq!(
        results,
        [
            (
                ex("fast"),
                Some(int(250)),
                ex("Speed"),
                sh("MaxInclusiveConstraintComponent"),
                sh("Violation"),
                2,
                speed.clone()
            ),
            (
                ex("fast"),
                Some(int(300)),
                ex("Speed"),
                sh("MaxInclusiveConstraintComponent"),
                sh("Violation"),
                2,
                speed.clone()
            ),
            (
                ex("fast"),
                Some(int(7)),
                ex("Name"),
                sh("DatatypeConstraintComponent"),
                sh("Warning"),
                0,
                name
            ),
            (
                ex("none"),
                None,
                ex("Speed"),
                sh("MinCountConstraintComponent"),
                sh("Violation"),
                2,
                speed
            ),
            (
                ex("none"),
                Some(ex("none")),
                ex("Car"),
                sh("SPARQLConstraintComponent"),
                sh("Violation"),
                1,
                None
            ),
        ]
    );
    // The report as triples: 5 results, sh:conforms false.
    let mut report = Graph::new();
    let mut writer = ReportWriter::new();
    let mut sink = |t: oxigraph::model::Triple| {
        report.insert(&t);
    };
    v.report(&mut |r| writer.result(&r, &mut sink));
    assert!(!writer.finish(&mut sink));
    let count = |p: &str| {
        report
            .triples_for_predicate(
                NamedNode::new_unchecked(format!("http://www.w3.org/ns/shacl#{p}")).as_ref(),
            )
            .count()
    };
    assert_eq!(count("result"), 5);
    assert_eq!(count("resultMessage"), 7);
    assert_eq!(count("conforms"), 1);
}

/// A flat summary of a result and its details, nested by indent: component, focus node,
/// value, source shape.
pub(crate) fn outline(r: &crate::ValidationResult<'_>, indent: usize, out: &mut Vec<String>) {
    let short = |t: &Term| {
        t.to_string()
            .replace(['<', '>'], "")
            .replace("http://www.w3.org/ns/shacl#", "sh:")
            .replace("http://example.com/", "ex:")
            .replace("ConstraintComponent", "")
    };
    out.push(format!(
        "{}{} {} {} {}",
        " ".repeat(indent),
        short(&r.source_constraint_component),
        short(&r.focus_node),
        r.value.as_ref().map(short).unwrap_or_default(),
        short(r.source_shape),
    ));
    // Details in a fixed order: the order of a shape's blank node property shapes is not.
    let mut details: Vec<Vec<String>> = r
        .details
        .iter()
        .map(|d| {
            let mut lines = Vec::new();
            outline(d, indent + 2, &mut lines);
            lines
        })
        .collect();
    details.sort();
    out.extend(details.into_iter().flatten());
}

#[test]
fn nested_shapes_give_details() {
    let shapes_graph = graph(
        r#"
        ex:Person a sh:NodeShape ; sh:targetClass ex:Person ;
            sh:property [ sh:path ex:address ; sh:node ex:Address ] ;
            sh:property [ sh:path ex:id ; sh:or ( ex:Iri ex:Number ) ] ;
            sh:property [ sh:path ex:friend ; sh:not ex:Address ] ;
            sh:property [ sh:path ex:phone ;
                          sh:qualifiedValueShape ex:Number ; sh:qualifiedMinCount 1 ] .
        ex:Address a sh:NodeShape ;
            sh:property [ sh:path ex:city ; sh:minCount 1 ] ;
            sh:property [ sh:path ex:geo ; sh:node ex:Point ] .
        ex:Point a sh:NodeShape ; sh:property [ sh:path ex:x ; sh:datatype xsd:double ] .
        ex:Iri a sh:NodeShape ; sh:nodeKind sh:IRI .
        ex:Number a sh:NodeShape ; sh:datatype xsd:integer .
        "#,
    );
    let data = graph(
        r#"
        ex:p a ex:Person ; ex:address ex:a ; ex:id "x" ; ex:friend ex:f ; ex:phone "1" .
        ex:a ex:geo ex:g .
        ex:g ex:x "east" .
        ex:f ex:city "Gent" .
        "#,
    );
    let shapes = Shapes::compile(&shapes_graph).unwrap();
    let v = Validator::new(&shapes, &data);
    let mut lines = Vec::new();
    v.report(&mut |r| {
        let mut out = Vec::new();
        outline(&r, 0, &mut out);
        // Blank node property shapes have generated labels.
        let blank = unlabel(&out.join("\n"));
        lines.push(blank);
    });
    lines.sort();
    assert_eq!(
        lines,
        [
            // sh:node: the address has no city, and its point fails in turn.
            "sh:Node ex:p ex:a _\n  sh:MinCount ex:a  _\n  sh:Node ex:a ex:g _\n    sh:Datatype ex:g \"east\" _",
            // sh:not: no details, the nested shape conforms.
            "sh:Not ex:p ex:f _",
            // sh:or: why "x" fails each member (details sorted by the outline).
            "sh:Or ex:p \"x\" _\n  sh:Datatype \"x\" \"x\" ex:Number\n  sh:NodeKind \"x\" \"x\" ex:Iri",
            // sh:qualifiedMinCount: why the value does not qualify.
            "sh:QualifiedMinCount ex:p  _\n  sh:Datatype \"1\" \"1\" ex:Number",
        ]
    );
}

/// `s` with every blank node label replaced by `_`.
fn unlabel(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("_:") {
        out.push_str(&rest[..i]);
        out.push('_');
        let end = rest[i + 2..]
            .find(|c: char| !c.is_ascii_alphanumeric())
            .map_or(rest.len(), |e| i + 2 + e);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

#[test]
fn details_are_bounded() {
    // A chain of sh:or with two failing members per level would give 2^depth details.
    let mut shapes = String::from("ex:S0 a sh:NodeShape ; sh:targetNode ex:n .\n");
    for i in 0..12 {
        shapes.push_str(&format!(
            "ex:S{i} sh:or ( ex:S{j} [ sh:property [ sh:path ex:p ; sh:node ex:S{j} ] ] ) .\n",
            j = i + 1
        ));
    }
    shapes.push_str("ex:S12 sh:hasValue ex:never .\n");
    let shapes_graph = graph(&shapes);
    let data = graph("ex:n ex:p ex:n .");
    let shapes = Shapes::compile(&shapes_graph).unwrap();
    let v = Validator::new(&shapes, &data);
    fn total(r: &crate::ValidationResult<'_>) -> usize {
        r.details.len() + r.details.iter().map(total).sum::<usize>()
    }
    let mut details = 0;
    let mut results = 0;
    v.report(&mut |r| {
        results += 1;
        details += total(&r);
        // Every level down to the first leaf says what failed.
        let mut first = &r;
        let mut depth = 0;
        while let Some(d) = first.details.first() {
            first = d;
            depth += 1;
        }
        assert!(depth >= 12, "{depth}");
    });
    assert_eq!(results, 1);
    let max = crate::validate::MAX_DETAILS;
    assert!((max..max + 50).contains(&details), "{details}");
}

/// The IRIs of the compiled shapes, sorted.
fn shape_iris(ttl: &str) -> Vec<String> {
    let shapes = Shapes::compile(&graph(ttl)).unwrap();
    let mut out: Vec<String> = (0..shapes.len())
        .map(|i| {
            shapes
                .get(crate::ShapeId(i as u32))
                .iri()
                .as_str()
                .to_owned()
        })
        .collect();
    out.sort();
    out
}

#[test]
fn blank_shapes_get_stable_iris() {
    let ttl = "ex:S a sh:NodeShape ; sh:targetClass ex:Car ;
        sh:property [ sh:path ex:p ; sh:minCount 1 ] ;
        sh:property [ sh:path ex:q ; sh:or ( [ sh:datatype xsd:integer ] [ sh:in ( 1 2 ) ] ) ] .";
    let iris = shape_iris(ttl);
    // ex:S, its two property shapes and the two shapes of the sh:or list.
    assert_eq!(iris.len(), 5);
    assert!(iris.contains(&"http://example.com/S".to_owned()));
    let named: Vec<&String> = iris
        .iter()
        .filter(|i| i.starts_with("http://example.com/S#"))
        .collect();
    assert_eq!(named.len(), 4, "{iris:?}");
    assert!(
        named
            .iter()
            .all(|i| i.len() == "http://example.com/S#".len() + 16)
    );
    // A new read (new blank node labels), with the triples and shapes in another order.
    let reordered = "ex:S sh:property [ sh:or ( [ sh:datatype xsd:integer ] [ sh:in ( 1 2 ) ] ) ;
            sh:path ex:q ] ;
        sh:property [ sh:minCount 1 ; sh:path ex:p ] ; sh:targetClass ex:Car ; a sh:NodeShape .";
    assert_eq!(shape_iris(reordered), iris);
    // A changed property shape gets a new IRI; the other keeps its own.
    let changed = ttl.replace("sh:minCount 1", "sh:minCount 2");
    let after = shape_iris(&changed);
    assert_eq!(after.iter().filter(|i| iris.contains(i)).count(), 4);
    // An IRI with a `#` gets `-`; a blank shape no IRI refers to gets a URN.
    let hashed = shape_iris(
        "<http://example.com/shapes#S> sh:targetNode ex:a ; sh:property [ sh:path ex:p ; sh:minCount 1 ] .",
    );
    assert!(
        hashed[1].starts_with("http://example.com/shapes#S-"),
        "{hashed:?}"
    );
    let anonymous = shape_iris("[] sh:targetNode ex:a ; sh:class ex:Car .");
    assert!(anonymous[0].starts_with("urn:x-tripletrail-shacl:shape:"));
}

/// The finding keys of validating `data` with `shapes`, sorted.
fn finding_keys(shapes: &str, data: &str) -> Vec<u128> {
    let shapes = Shapes::compile(&graph(shapes)).unwrap();
    let data = graph(data);
    let mut keys = Vec::new();
    Validator::new(&shapes, &data).report(&mut |r| keys.push(r.key()));
    keys.sort_unstable();
    keys
}

#[test]
fn finding_keys_are_stable() {
    let shapes = "ex:S sh:targetClass ex:Car ;
        sh:property [ sh:path ex:p ; sh:maxInclusive 1 ] ;
        sh:property [ sh:path ex:q ; sh:minCount 1 ] .";
    let data = "ex:a a ex:Car ; ex:p 2, 3 . ex:b a ex:Car ; ex:p 1 ; ex:q 1 .";
    let keys = finding_keys(shapes, data);
    // ex:a: two values over 1 and no ex:q; each result has its own key.
    assert_eq!(keys.len(), 3);
    assert!(keys.windows(2).all(|w| w[0] != w[1]));
    // A new read of the shapes (new blank node labels) gives the same keys.
    assert_eq!(finding_keys(shapes, data), keys);
    // Keys are stored to compare with later runs: they must not change between builds.
    // This one is 128-bit FNV-1a of `<http://example.com/a>`, ``, `<http://example.com/a>`,
    // `<http://example.com/S>`, `<…shacl#ClassConstraintComponent>` and `<…shacl#Violation>`,
    // each followed by the byte 0xff.
    assert_eq!(
        finding_keys("ex:S sh:targetNode ex:a ; sh:class ex:Car .", ""),
        [0x07793a455b8420e67a437da11447b4a7]
    );
    let with_message = shapes.replace("sh:minCount 1", "sh:minCount 1 ; sh:message \"no q\"");
    let changed = finding_keys(&with_message, data);
    // The message changes the ex:q shape's IRI (its triples changed), so only its key moves.
    assert_eq!(changed.iter().filter(|k| keys.contains(k)).count(), 2);
    // A severity is part of the key.
    let warning = shapes.replace(
        "sh:maxInclusive 1",
        "sh:maxInclusive 1 ; sh:severity sh:Warning",
    );
    assert_eq!(
        finding_keys(&warning, data)
            .iter()
            .filter(|k| keys.contains(k))
            .count(),
        1
    );
}

#[test]
fn cells_group_results_by_rule_severity_and_component() {
    let shapes = Shapes::compile(&graph(
        "ex:S sh:targetClass ex:Car ;
            sh:property [ sh:path ex:p ; sh:maxInclusive 1 ; sh:datatype xsd:integer ] ;
            sh:property [ sh:path ex:q ; sh:minCount 1 ; sh:severity sh:Warning ] .",
    ))
    .unwrap();
    let data = graph(
        "ex:a a ex:Car ; ex:p 2, 3, 4, 5 . ex:b a ex:Car ; ex:p 9 ; ex:q 1 . ex:c a ex:Car ; ex:p \"x\" .",
    );
    let mut cells = crate::Cells::default();
    Validator::new(&shapes, &data).report(&mut |r| cells.add(&r));
    let s = cells.finish();
    // ex:p over 1 (or not a number): a (4 values), b and c; not an integer: c; no ex:q: a, c.
    assert_eq!((s.results, s.failing_focus_nodes), (9, 3));
    let rows: Vec<(String, u64, usize, usize)> = s
        .cells
        .iter()
        .map(|c| {
            let component = c.component.to_string();
            let local = component
                .rsplit('#')
                .next()
                .unwrap()
                .trim_end_matches('>')
                .to_owned();
            (local, c.results, c.focus_nodes, c.samples.len())
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("MaxInclusiveConstraintComponent".to_owned(), 6, 3, 3),
            ("MinCountConstraintComponent".to_owned(), 2, 2, 2),
            ("DatatypeConstraintComponent".to_owned(), 1, 1, 1),
        ]
    );
    assert_eq!(
        s.by_severity()
            .iter()
            .map(|(t, n)| (t.to_string(), *n))
            .collect::<Vec<_>>(),
        [
            ("<http://www.w3.org/ns/shacl#Violation>".to_owned(), 7),
            ("<http://www.w3.org/ns/shacl#Warning>".to_owned(), 2),
        ]
    );
    // Samples are the first results found, with their finding keys.
    assert!(
        s.cells[0]
            .samples
            .iter()
            .all(|x| x.key != 0 && x.node.is_none())
    );
}

#[test]
fn constraint_annotations_and_conformance() {
    // #857: a severity or deactivation on one constraint's triple; sh:Debug and sh:Trace
    // results leave the data conforming unless sh:conformanceDisallows says otherwise.
    use crate::ReportWriter;
    let shapes_graph = graph(
        r#"
        ex:S a sh:NodeShape ; sh:targetNode ex:a ; sh:severity sh:Info ;
            sh:property ex:P1 {| sh:severity sh:Debug |} , ex:P2 , ex:P3 {| sh:deactivated true |} .
        ex:P1 sh:path ex:p ; sh:minCount 5 .
        ex:P2 sh:path ex:p ; sh:maxCount 1 ; sh:datatype xsd:string {| sh:severity sh:Trace |} .
        ex:P3 sh:path ex:p ; sh:maxCount 0 .
        "#,
    );
    let data = graph("ex:a ex:p 1, 2 .");
    let shapes = Shapes::compile(&shapes_graph).unwrap();
    let v = Validator::new(&shapes, &data);
    let run = |writer: ReportWriter| {
        let mut writer = writer;
        let mut severities = Vec::new();
        v.report(&mut |r| {
            severities.push(r.severity.to_string());
            writer.result(&r, &mut |_| {});
        });
        severities.sort();
        (severities, writer.finish(&mut |_| {}))
    };
    let sh = |l: &str| format!("<http://www.w3.org/ns/shacl#{l}>");
    // P1's minCount and P2's maxCount are Violations: a property shape's results carry its
    // own severity, so the Debug on `sh:property ex:P1` changes nothing. Each value fails
    // P2's datatype as Trace, and P3, deactivated on its triple, gives nothing.
    let (severities, conforms) = run(ReportWriter::new());
    assert_eq!(
        severities,
        [sh("Trace"), sh("Trace"), sh("Violation"), sh("Violation")]
    );
    assert!(!conforms);
    // Only Debug disallowed: the Violations and Traces are allowed.
    let only: Vec<Term> = vec![NamedNode::new_unchecked("http://www.w3.org/ns/shacl#Debug").into()];
    assert!(run(ReportWriter::new().with_conformance_disallows(only)).1);
}

/// `levels` node shapes, each of which refers twice to the next through `link` (with `%` for
/// the next shape), and the last one with `last`.
fn doubling(levels: usize, link: &str, last: &str) -> String {
    let mut out = format!("{PREFIXES} ex:S0 sh:targetNode ex:a .\n");
    for i in 0..levels {
        out += &format!(
            "ex:S{i} a sh:NodeShape ; {} .\n",
            link.replace('%', &format!("ex:S{}", i + 1))
        );
    }
    out + &format!("ex:S{levels} a sh:NodeShape ; {last} .")
}

const LOOP: &str = "@prefix ex: <http://example.com/> . ex:a ex:p ex:a ; ex:q 1 .";

#[test]
fn shapes_that_share_nested_shapes_take_no_exponential_time() {
    let data = graph(LOOP);
    let fails = "sh:property [ sh:path ex:none ; sh:minCount 1 ]";
    for link in [
        "sh:and ( % % )",
        "sh:or ( % % )",
        "sh:xone ( % % )",
        "sh:not % ; sh:node [ sh:not % ]",
        "sh:node [ sh:node % ] , [ sh:node % ]",
        "sh:property [ sh:path ex:p ; sh:node % ] , [ sh:path ex:p ; sh:node % ]",
        "sh:property [ sh:path ex:p ; sh:qualifiedValueShape % ; sh:qualifiedMinCount 1 ] , \
         [ sh:path ex:p ; sh:qualifiedValueShape % ; sh:qualifiedMinCount 1 ]",
    ] {
        for last in ["sh:nodeKind sh:IRI", fails] {
            let shapes = graph(&doubling(25, link, last));
            let compiled = Shapes::compile(&shapes).unwrap();
            let v = Validator::new(&compiled, &data);
            v.report(&mut |_| {});
            assert!(!v.shape_counts().is_empty());
            assert!(v.take_error().is_none());
        }
    }
}

#[test]
fn nested_property_shapes_do_not_repeat_their_results_without_end() {
    // Property shapes under property shapes: every result is one of the last's.
    let mut shapes = format!("{PREFIXES} ex:S a sh:NodeShape ; sh:targetNode ex:a ;\n");
    shapes += "sh:property ex:A0 , ex:B0 .\n";
    for i in 0..40 {
        for n in ["A", "B"] {
            shapes += &format!(
                "ex:{n}{i} sh:path ex:p ; sh:property ex:A{0} , ex:B{0} .\n",
                i + 1
            );
        }
    }
    shapes += "ex:A40 sh:path ex:q ; sh:minCount 2 . ex:B40 sh:path ex:q ; sh:minCount 3 .";
    let (shapes, data) = (graph(&shapes), graph(LOOP));
    let compiled = Shapes::compile(&shapes).unwrap();
    let mut results = 0;
    Validator::new(&compiled, &data).report(&mut |_| results += 1);
    assert!((2..100_000).contains(&results), "{results}");
}

#[test]
fn counts_of_shared_shapes_are_of_every_path_to_them() {
    let shapes = graph(&doubling(12, "sh:and ( % % )", "sh:nodeKind sh:IRI"));
    let (compiled, data) = (Shapes::compile(&shapes).unwrap(), graph(LOOP));
    let counts = Validator::new(&compiled, &data).shape_counts();
    let last = counts.iter().find(|c| c.iri.as_str().ends_with("S12"));
    let last = last.unwrap();
    assert_eq!((last.focus_nodes, last.value_nodes), (4096, 4096));
    assert_eq!(last.distinct_focus_nodes, 1);
}

/// Kept answers change none: on random shapes that share nested ones, by terms and by ids, and
/// on recursive ones.
#[test]
fn kept_answers_are_those_of_a_check() {
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % n
    };
    let mut failed = 0;
    for case in 0..150 {
        let mut data = String::new();
        for _ in 0..12 {
            data += &format!("ex:n{} ex:p{} ex:n{} .\n", random(5), random(2), random(5));
        }
        let mut shapes = String::from("ex:R sh:targetNode ex:n0 .\n");
        if case % 3 == 0 {
            // Recursive, with one way on so that it ends without kept answers too.
            shapes += "ex:R a sh:NodeShape ; sh:not [ sh:property [ sh:path [ sh:inversePath ex:p0 ] ; \
                       sh:qualifiedValueShape ex:R ; sh:qualifiedMinCount 1 ] ] .\n";
            data = "ex:n1 ex:p0 ex:n0 . ex:n2 ex:p0 ex:n1 . ex:n0 ex:p0 ex:n2 .".to_owned();
            data += &format!("ex:n{} ex:p1 ex:n0 .", random(3));
        } else {
            shapes += "ex:R sh:and ( ex:S0 ex:S1 ) .\n";
        }
        for i in 0..6 {
            shapes += &format!("ex:S{i} a sh:NodeShape .\n");
            for _ in 0..2 {
                let (a, b) = (i + 1 + random(2), i + 1 + random(2));
                shapes += &match random(6) {
                    0 => format!("ex:S{i} sh:and ( ex:S{a} ex:S{b} ) .\n"),
                    1 => format!("ex:S{i} sh:or ( ex:S{a} ex:S{b} ) .\n"),
                    2 => format!("ex:S{i} sh:xone ( ex:S{a} ex:S{b} ) .\n"),
                    3 => format!("ex:S{i} sh:not ex:S{a} .\n"),
                    4 => format!(
                        "ex:S{i} sh:property [ sh:path ex:p{} ; sh:node ex:S{a} ] .\n",
                        random(2)
                    ),
                    _ => format!(
                        "ex:S{i} sh:property [ sh:path ex:p{} ; sh:qualifiedValueShape ex:S{a} ; \
                         sh:qualifiedMinCount 1 ] .\n",
                        random(2)
                    ),
                };
            }
        }
        shapes += "ex:S6 sh:property [ sh:path ex:p0 ; sh:minCount 1 ] .
                   ex:S7 sh:property [ sh:path ex:p1 ; sh:maxCount 1 ] .";
        let (shapes, data) = (graph(&shapes), graph(&data));
        let compiled = Shapes::compile(&shapes).unwrap();
        let (_store, stored) = crate::tests_ids::stored(&data);
        let found = |data: &dyn crate::DataGraph, from: usize| {
            let mut v = Validator::new(&compiled, data);
            v.remember_from = from;
            let mut keys = Vec::new();
            v.report(&mut |r| keys.push(r.key()));
            keys.sort_unstable();
            keys
        };
        let plain = found(&data, usize::MAX);
        failed += usize::from(!plain.is_empty());
        // Results repeated through shared shapes are left out sooner.
        let once = |mut keys: Vec<u128>| {
            keys.dedup();
            keys
        };
        let plain = once(plain);
        assert_eq!(once(found(&data, 0)), plain, "case {case}");
        assert_eq!(once(found(&stored, 0)), plain, "case {case}, by ids");
    }
    assert!((20..150).contains(&failed), "{failed}");
}

#[test]
fn a_path_that_shares_its_parts_is_refused_when_too_long() {
    let mut shapes =
        format!("{PREFIXES} ex:S a sh:PropertyShape ; sh:targetNode ex:a ; sh:path _:p0 .\n");
    for i in 0..30 {
        shapes += &format!("_:p{i} sh:alternativePath ( _:p{0} _:p{0} ) .\n", i + 1);
    }
    shapes += "_:p30 sh:inversePath ex:p .";
    let e = Shapes::compile(&graph(&shapes)).err().unwrap().to_string();
    assert!(e.contains("more than 10000 steps"), "{e}");
    // Shapes written out for their IRIs.
    let mut shapes =
        format!("{PREFIXES} ex:S a sh:NodeShape ; sh:targetNode ex:a ; sh:node _:s0 .\n");
    for i in 0..30 {
        shapes += &format!("_:s{i} sh:and ( _:s{0} _:s{0} ) .\n", i + 1);
    }
    shapes += "_:s30 sh:nodeKind sh:IRI .";
    let e = Shapes::compile(&graph(&shapes)).err().unwrap().to_string();
    assert!(e.contains("parts"), "{e}");
}

/// Says to stop from the `after`th question on.
struct Stops {
    after: usize,
    asked: std::sync::atomic::AtomicUsize,
}

impl crate::Evaluator for Stops {
    fn evaluator(&self) -> oxigraph::sparql::SparqlEvaluator {
        oxigraph::sparql::SparqlEvaluator::new()
    }

    fn is_cancelled(&self) -> bool {
        self.asked
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            >= self.after
    }
}

#[test]
fn a_cancelled_run_stops_and_says_so() {
    let mut data = String::from("@prefix ex: <http://example.com/> .");
    for i in 0..2000 {
        data += &format!(" ex:n{i} a ex:C ; ex:p ex:n{} .", i + 1);
    }
    let data = graph(&data);
    let shapes = graph(&format!(
        "{PREFIXES} ex:S a sh:NodeShape ; sh:targetClass ex:C ;
         sh:property [ sh:path [ sh:oneOrMorePath ex:p ] ; sh:maxCount 1 ] ;
         sh:rule [ a sh:TripleRule ; sh:subject sh:this ; sh:predicate ex:far ;
           sh:object [ sh:path [ sh:oneOrMorePath ex:p ] ] ] ."
    ));
    let compiled = Shapes::compile(&shapes).unwrap();
    let stops = Stops {
        after: 3,
        asked: Default::default(),
    };
    let v = Validator::new(&compiled, &data).with_evaluator(&stops);
    let mut results = 0;
    v.report(&mut |_| results += 1);
    // No result of a check that was cut short.
    assert!(results <= 1, "{results}");
    assert!(matches!(v.take_error(), Some(crate::ShaclError::Cancelled)));
    v.shape_counts();
    assert!(matches!(v.take_error(), Some(crate::ShaclError::Cancelled)));
    let stops = Stops {
        after: 3,
        asked: Default::default(),
    };
    let ran = crate::Inference::new(&compiled, &data)
        .with_evaluator(&stops)
        .run();
    assert!(matches!(ran, Err(crate::ShaclError::Cancelled)));

    // Also while it follows a shape that refers to itself: nothing is known then.
    let shapes = graph(
        "ex:S a sh:NodeShape ; sh:targetClass ex:C ; sh:property [ sh:path ex:p ; sh:node ex:S ] .",
    );
    let compiled = Shapes::compile(&shapes).unwrap();
    let stops = Stops {
        after: 3,
        asked: Default::default(),
    };
    let v = Validator::new(&compiled, &data).with_evaluator(&stops);
    v.report(&mut |r| panic!("{:?}", r.focus_node));
    assert!(matches!(v.take_error(), Some(crate::ShaclError::Cancelled)));
}

/// Each of the two counts has a result of its own (#2561).
#[test]
fn both_qualified_counts_can_fail() {
    let shapes = graph(
        "ex:S a sh:NodeShape ; sh:targetNode ex:a ; sh:property [ sh:path ex:p ;
            sh:qualifiedValueShape [ sh:nodeKind sh:IRI ] ;
            sh:qualifiedMinCount 2 ; sh:qualifiedMaxCount 0 ] .",
    );
    let shapes = Shapes::compile(&shapes).unwrap();
    for (data, expected) in [
        ("ex:a ex:p 1 .", vec!["QualifiedMinCount"]),
        (
            "ex:a ex:p ex:b .",
            vec!["QualifiedMinCount", "QualifiedMaxCount"],
        ),
        ("ex:a ex:p ex:b , ex:c .", vec!["QualifiedMaxCount"]),
    ] {
        let data = graph(data);
        let mut found = Vec::new();
        Validator::new(&shapes, &data).report(&mut |r| {
            let component = r.source_constraint_component.to_string();
            let name = component.rsplit('#').next().unwrap_or_default();
            found.push(name.trim_end_matches("ConstraintComponent>").to_owned());
        });
        assert_eq!(found, expected, "{data}");
    }
}

#[test]
fn doubles_are_written_as_xsd_writes_them() {
    for (value, valid) in [
        ("INF", true),
        ("-INF", true),
        ("NaN", true),
        ("1", true),
        (".5e-3", true),
        ("1.E+3", true),
        ("Infinity", false),
        ("-inf", false),
        ("nan", false),
        ("1e", false),
        ("", false),
    ] {
        for datatype in ["xsd:double", "xsd:float"] {
            let data = format!("ex:a ex:p \"{value}\"^^{datatype} .");
            let s = format!("sh:path ex:p ; sh:datatype {datatype}");
            assert_eq!(conforms(&s, &data, &["a"]), [valid], "{value} {datatype}");
        }
    }
}

/// What XPath's regular expressions write otherwise than Rust's (#2562).
#[test]
fn patterns_of_xpath() {
    for (pattern, matches, fails) in [
        (r"^\\i\\c*$", "a:b-1.é", "1a"),
        (r"^[\\i-[:]][\\c-[:]]*$", "ab-1", "a:b"),
        (r"^\\I\\C$", "1 ", "a "),
        (r"^[a-z-[aeiou]]+$", "xyz", "xaz"),
        (r"^[^a-z-[x]]$", "A", "b"),
        (r"^[a&&b]$", "&", "c"),
        (r"^[\\]\\[a]+$", "[a]", "b"),
        (r"^\\\\i$", r"\\i", "a"),
        (r"^a-[b]$", "a-b", "a"),
    ] {
        let data = format!("ex:a ex:p \"{matches}\" . ex:b ex:p \"{fails}\" .");
        let s = format!("sh:path ex:p ; sh:pattern \"{pattern}\"");
        assert_eq!(conforms(&s, &data, &["a", "b"]), [true, false], "{pattern}");
    }
    let refused = graph("ex:S a sh:NodeShape ; sh:pattern \"(a)\\\\1\" .");
    assert!(Shapes::compile(&refused).is_err());
}

/// Integers and decimals have any number of digits (#2560).
#[test]
fn numbers_of_many_digits_are_compared_exactly() {
    let n = "123456789012345678901234567890123456789012345678";
    let data = format!(
        "ex:a ex:p {n}8 ; ex:q {n}9 . ex:b ex:p {n}8.0 ; ex:q {n}8 . ex:c ex:p -{n}8 ; ex:q -{n}9 ."
    );
    let nodes = &["a", "b", "c"];
    for (s, expected) in [
        (
            "sh:path ex:p ; sh:lessThan ex:q".to_owned(),
            [true, false, false],
        ),
        (
            "sh:path ex:p ; sh:lessThanOrEquals ex:q".to_owned(),
            [true, true, false],
        ),
        (
            format!("sh:path ex:q ; sh:maxInclusive {n}8"),
            [false, true, true],
        ),
        (
            format!("sh:path ex:p ; sh:minExclusive {n}7.9999"),
            [true, true, false],
        ),
        (
            "sh:path ex:q ; sh:datatype xsd:integer".to_owned(),
            [true, true, true],
        ),
    ] {
        assert_eq!(conforms(&s, &data, nodes), expected, "{s}");
    }
}
