//! The vocabularies' own classes in the data (#1499): SHACL shapes and an OWL ontology loaded
//! beside the records. SHACL's classes get no generated shape; OWL's and RDFS's are read by
//! Search and the describe pages only, so they are no map layer, OGC collection, REST or
//! GraphQL type, Records form or AI class. The triples themselves stay data: SPARQL and the
//! describe pages answer for them as before.

use serde_json::Value;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Stations with a place, the ontology that declares them, and shapes for them, all in the
/// data. A station is typed `owl:NamedIndividual` too, which adds no class of records.
const DATA: &str = r#"@prefix ex: <http://example.com/> .
    @prefix owl: <http://www.w3.org/2002/07/owl#> .
    @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
    @prefix sh: <http://www.w3.org/ns/shacl#> .
    @prefix geo: <http://www.opengis.net/ont/geosparql#> .
    ex:onto a owl:Ontology ; rdfs:label "Rail" .
    ex:Station a owl:Class ; rdfs:label "Station" .
    ex:name a owl:DatatypeProperty ; rdfs:domain ex:Station .
    ex:Thing a rdfs:Class .
    ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ;
        sh:property ex:NameShape .
    ex:NameShape a sh:PropertyShape ; sh:path ex:name ; sh:minCount 1 .
    ex:s1 a ex:Station , owl:NamedIndividual ; ex:name "One" ;
        geo:hasGeometry [ geo:asWKT "POINT(4.35 50.85)"^^geo:wktLiteral ] .
    ex:s2 a ex:Station ; ex:name "Two" ;
        geo:hasGeometry [ geo:asWKT "POINT(4.40 50.80)"^^geo:wktLiteral ] ."#;

const OWL_CLASS: &str = "http://www.w3.org/2002/07/owl#Class";
const NODE_SHAPE: &str = "http://www.w3.org/ns/shacl#NodeShape";

fn start(data: &[&str]) -> String {
    let engine = Engine::new_tripletrail();
    for data in data {
        engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    }
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn get(url: &str) -> (u16, String) {
    match ureq::get(url).set("Accept", "application/json").call() {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

fn json(url: &str) -> Value {
    let (code, body) = get(url);
    assert_eq!(code, 200, "{url}: {body}");
    serde_json::from_str(&body).unwrap()
}

fn enc(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// The classes a reader's shapes target (`sh:targetClass`), from `/$/datasets/kg/shapes`.
fn targets(base: &str, reader: &str) -> Vec<String> {
    let nt = ureq::get(&format!("{base}/$/datasets/kg/shapes?reader={reader}"))
        .set("Accept", "application/n-triples")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    let target = " <http://www.w3.org/ns/shacl#targetClass> <";
    let mut out: Vec<String> = nt
        .lines()
        .filter_map(|l| l.split_once(target))
        .map(|(_, o)| o.trim_end_matches(" .").trim_end_matches('>').to_owned())
        .collect();
    out.sort();
    out.dedup();
    out
}

#[test]
fn the_vocabularies_classes_are_not_records() {
    let base = start(&[DATA]);

    // No reader has a shape for SHACL's classes; only Search, Describe and Validation have
    // OWL's and RDFS's.
    for reader in [
        "map",
        "ogc-features",
        "rest-api",
        "graphql",
        "ai",
        "forms",
        "search",
        "describe",
        "validation",
    ] {
        let classes = targets(&base, reader);
        assert!(
            classes.contains(&"http://example.com/Station".to_owned()),
            "{reader}: {classes:?}"
        );
        assert!(
            !classes
                .iter()
                .any(|c| c.starts_with("http://www.w3.org/ns/shacl#")),
            "{reader}: {classes:?}"
        );
        let shown = ["search", "describe", "validation"].contains(&reader);
        assert_eq!(
            classes.contains(&OWL_CLASS.to_owned()),
            shown,
            "{reader}: {classes:?}"
        );
    }

    // The APIs list the records' classes only.
    let collections = json(&format!("{base}/kg/ogc/collections"));
    let ids: Vec<&str> = collections["collections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["Station"], "{collections}");
    let index = json(&format!("{base}/kg/api/v1"));
    let ids: Vec<&str> = index["datasets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["Station"], "{index}");
    let schema = json(&format!(
        "{base}/kg/graphql?query={}",
        enc("{ __schema { queryType { fields { name } } } }")
    ));
    let roots: Vec<&str> = schema["data"]["__schema"]["queryType"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(roots.contains(&"stations"), "{roots:?}");
    for gone in ["classes", "nodeShapes", "propertyShapes", "ontologies"] {
        assert!(!roots.contains(&gone), "{gone}: {roots:?}");
    }

    // Search still finds the ontology's classes, after the records; never the shapes.
    let listed = json(&format!("{base}/kg/search/classes"));
    let classes: Vec<&str> = listed["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["class"].as_str().unwrap())
        .collect();
    assert!(classes.contains(&OWL_CLASS), "{classes:?}");
    assert!(!classes.contains(&NODE_SHAPE), "{classes:?}");

    // The describe page of a class of the ontology, and of a shape, answer as before.
    for iri in [
        "http://example.com/Station",
        "http://example.com/StationShape",
    ] {
        let (code, body) = get(&format!("{base}/kg/describe?iri={}&format=view", enc(iri)));
        assert_eq!(code, 200, "{iri}: {body}");
        assert!(body.contains(iri), "{iri}: {body}");
    }
}

/// Two versions of a query as MatGUI saves them from the Query page, in a folder.
const SAVED: &str = r#"@prefix yasgui: <https://matdata.eu/ns/yasgui#> .
    @prefix dcterms: <http://purl.org/dc/terms/> .
    @prefix prov: <http://www.w3.org/ns/prov#> .
    @prefix sd: <http://www.w3.org/ns/sparql-service-description#> .
    @prefix skos: <http://www.w3.org/2004/02/skos/core#> .
    @prefix spin: <http://spinrdf.org/spin#> .
    @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
    <http://example.com/ws> a yasgui:Workspace .
    <http://example.com/ws/folder/a> a yasgui:WorkspaceFolder ;
        skos:prefLabel "a" ; skos:inScheme <http://example.com/ws> .
    <http://example.com/ws_mq_1> a yasgui:ManagedQuery ; rdfs:label "All stations" ;
        dcterms:isPartOf <http://example.com/ws/folder/a> .
    <http://example.com/ws_mq_v_1> a yasgui:ManagedQueryVersion ;
        dcterms:isVersionOf <http://example.com/ws_mq_1> ; spin:text "SELECT * { ?s ?p ?o }" ;
        prov:used [ a sd:Service ; sd:endpoint <http://example.com/sparql> ] .
    <http://example.com/ws_mq_v_2> a yasgui:ManagedQueryVersion ;
        dcterms:isVersionOf <http://example.com/ws_mq_1> ; spin:text "SELECT ?s { ?s ?p ?o }" ;
        prov:used [ a sd:Service ; sd:endpoint <http://example.com/sparql> ] ."#;

/// A service of the data itself, described with more than its endpoint.
const SERVICE: &str = r#"@prefix sd: <http://www.w3.org/ns/sparql-service-description#> .
    @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
    <http://example.com/catalogue> a sd:Service ; rdfs:label "Catalogue" ;
        sd:endpoint <http://example.com/catalogue/sparql> ."#;

/// Queries saved in a dataset add no class to any reader, nor to the APIs' lists (#2295).
#[test]
fn saved_queries_are_not_records() {
    let (without, with) = (start(&[DATA]), start(&[DATA, SAVED]));
    for reader in [
        "map",
        "ogc-features",
        "rest-api",
        "graphql",
        "ai",
        "forms",
        "search",
        "describe",
        "validation",
    ] {
        assert_eq!(
            targets(&with, reader),
            targets(&without, reader),
            "{reader}"
        );
    }
    let schema = enc("{ __schema { types { name } } }");
    for path in [
        "ogc/collections".to_owned(),
        "api/v1".to_owned(),
        "search/classes".to_owned(),
        format!("graphql?query={schema}"),
    ] {
        let names = |base: &str| {
            let mut found = Vec::new();
            names(&json(&format!("{base}/kg/{path}")), &mut found);
            found
        };
        assert_eq!(names(&with), names(&without), "{path}");
    }

    // A service that the data describes stays a record.
    let class = "http://www.w3.org/ns/sparql-service-description#Service".to_owned();
    let both = start(&[DATA, SAVED, SERVICE]);
    assert!(targets(&both, "search").contains(&class));
    let alone = start(&[DATA, SERVICE]);
    assert!(targets(&alone, "search").contains(&class));
}

/// The ids, classes and names in an answer, in its order.
fn names(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Array(all) => all.iter().for_each(|v| names(v, found)),
        Value::Object(all) => {
            for (key, v) in all {
                match v.as_str() {
                    Some(v) if ["id", "class", "name"].contains(&key.as_str()) => {
                        found.push(v.to_owned());
                    }
                    _ => names(v, found),
                }
            }
        }
        _ => {}
    }
}
