//! What a query keeps besides its own rows counts against the query memory: the values of an
//! aggregate, the rows of a file that is written whole, and the results of SHACL-SPARQL
//! constraints.

use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::{GraphNameRef, NamedNode};
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::{Engine, InferOptions};

const MEMORY: &str = "more memory than its limit";
const THINGS: usize = 20_000;

/// Things with a number, a text and a line of their own each.
fn engine() -> Engine {
    let data: String = (0..THINGS)
        .map(|i| {
            format!(
                "<urn:s{i}> a <urn:Thing> ; <urn:number> {i} ; <urn:text> \"the text of thing {i}\" ; \
                 <urn:line> \"LINESTRING({i} 0, {i} 1, {i}.5 2)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .\n"
            )
        })
        .collect();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    engine
}

/// The error of `query`, if it has one.
fn error(engine: &Engine, query: &str) -> Option<String> {
    match engine.query(query) {
        Err(e) => Some(e.to_string()),
        Ok(QueryResults::Solutions(rows)) => rows
            .into_iter()
            .find_map(|row| row.err().map(|e| e.to_string())),
        Ok(_) => panic!("no solutions"),
    }
}

/// The aggregates that keep no more than a value or a box, however many values they get.
const KEEPS_ONE: [&str; 6] = [
    "http://w3id.org/tripletrail/fn#first",
    "http://w3id.org/tripletrail/fn#last",
    "http://w3id.org/tripletrail/st#ST_3DExtent",
    "http://w3id.org/tripletrail/st#ST_EstimatedExtent",
    "http://w3id.org/tripletrail/st#ST_Extent",
    "http://www.opengis.net/def/function/geosparql/aggBoundingBox",
];

/// Every aggregate of the engine, so that a new one is weighed here too: it either counts what
/// it keeps, or is one of [`KEEPS_ONE`].
#[test]
fn every_aggregate_counts_what_it_keeps() {
    let engine = engine();
    let small = engine.with_query_memory(100_000);
    let mut keep_one = Vec::new();
    for name in tripletrail::extension_aggregates() {
        let argument = match name.as_str().rsplit(['#', '/']).next().unwrap() {
            "percentile" => ", 0.5",
            "topK" => ", 20000",
            _ => "",
        };
        let stopped = ["number", "text", "line"].iter().any(|p| {
            let query = format!(
                "SELECT (<{0}>(?v{argument}) AS ?x) {{ ?s <urn:{p}> ?v }}",
                name.as_str()
            );
            error(&small, &query).is_some_and(|e| {
                assert!(e.contains(MEMORY), "{query}: {e}");
                true
            })
        });
        if !stopped {
            keep_one.push(name.into_string());
        }
    }
    keep_one.sort_unstable();
    assert_eq!(keep_one, KEEPS_ONE);
}

#[test]
fn a_mode_of_few_values_needs_little() {
    let small = engine().with_query_memory(100_000);
    let query = "SELECT (<http://w3id.org/tripletrail/fn#mode>(?t) AS ?x) { ?s a ?t }";
    assert_eq!(error(&small, query), None);
}

#[cfg(feature = "geoparquet")]
#[test]
fn the_rows_of_a_geoparquet_file_count() {
    use tripletrail::geoparquet::ExportOptions;
    let engine = engine();
    let query = "SELECT ?s ?t ?line { ?s <urn:text> ?t ; <urn:line> ?line }";
    let mut file = Vec::new();
    let error = engine
        .with_query_memory(1 << 20)
        .export_geoparquet(query, &mut file, &ExportOptions::default())
        .unwrap_err()
        .to_string();
    assert!(error.contains(MEMORY), "{error}");
    engine
        .export_geoparquet(query, &mut file, &ExportOptions::default())
        .unwrap();
}

const SHAPES: &str = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> .
<urn:Shape> a sh:NodeShape ; sh:targetNode <urn:Thing> ;
    sh:sparql [ sh:select "SELECT $this ?value { ?s a $this ; <urn:text> ?value }" ] .
"#;

#[test]
fn the_results_of_a_sparql_constraint_count() {
    let engine = engine();
    let shapes = NamedNode::new_unchecked("urn:shapes");
    engine
        .load_into(shapes.clone(), RdfFormat::Turtle, SHAPES.as_bytes())
        .unwrap();
    let validate = |engine: &Engine| {
        let mut results = 0;
        engine
            .validate_results(&shapes, GraphNameRef::DefaultGraph, &mut |_| results += 1)
            .map(|_| results)
    };
    let error = validate(&engine.with_query_memory(1 << 20)).unwrap_err();
    assert!(error.to_string().contains(MEMORY), "{error}");
    assert_eq!(validate(&engine).unwrap(), THINGS);
}

const RULE: &str = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> .
<urn:Shape> a sh:NodeShape ; sh:targetNode <urn:Thing> ;
    sh:rule [ a sh:SPARQLRule ;
        sh:construct "CONSTRUCT { ?s <urn:copy> ?value } { ?s a $this ; <urn:text> ?value }" ] .
"#;

/// The triples of rules count wherever they run, once each: a rule that makes the same
/// triples again in a later pass needs no more.
#[test]
fn the_triples_of_rules_count() {
    let engine = engine();
    let shapes = NamedNode::new_unchecked("urn:shapes");
    engine
        .load_into(shapes.clone(), RdfFormat::Turtle, RULE.as_bytes())
        .unwrap();
    let small = engine.with_query_memory(1 << 20);
    let error = small
        .validate_results(&shapes, GraphNameRef::DefaultGraph, &mut |_| {})
        .map(drop)
        .unwrap_err();
    assert!(error.to_string().contains(MEMORY), "{error}");
    for in_store in [false, true] {
        for semi_naive in [false, true] {
            let options = InferOptions {
                in_store,
                semi_naive,
                scratch: in_store,
                ..InferOptions::default()
            };
            let infer = |engine: &Engine| {
                engine
                    .infer_with(&shapes, GraphNameRef::DefaultGraph, None, &options, &|_| {})
                    .map(|triples| triples.len())
            };
            let traced = |engine: &Engine| {
                engine
                    .infer_traced(&shapes, GraphNameRef::DefaultGraph, &options, &|_| {})
                    .map(|(triples, _)| triples.len())
            };
            for error in [infer(&small).unwrap_err(), traced(&small).unwrap_err()] {
                assert!(error.to_string().contains(MEMORY), "{error}");
            }
            let enough = engine.with_query_memory(32 << 20);
            assert_eq!(infer(&enough).unwrap(), THINGS);
            assert_eq!(traced(&enough).unwrap(), THINGS);
        }
    }
}

/// A chain of 60 passes that each make the earlier triples again.
#[test]
fn triples_made_again_count_once() {
    let engine = Engine::new_tripletrail();
    let data: String = (0..60)
        .map(|i| format!("<urn:n{i}> a <urn:Node> ; <urn:next> <urn:n{}> .\n", i + 1))
        .collect();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let rule = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> .
<urn:Shape> a sh:NodeShape ; sh:targetClass <urn:Node> ;
    sh:rule [ a sh:SPARQLRule ; sh:construct """CONSTRUCT { $this <urn:reaches> ?c } {
        { $this <urn:next> ?c } UNION { $this <urn:next> ?b . ?b <urn:reaches> ?c } }""" ] .
"#;
    let shapes = NamedNode::new_unchecked("urn:shapes");
    engine
        .load_into(shapes.clone(), RdfFormat::Turtle, rule.as_bytes())
        .unwrap();
    let options = InferOptions {
        semi_naive: false,
        ..InferOptions::default()
    };
    // 1,830 triples, made about 37,000 times in all.
    let engine = engine.with_query_memory(3 << 20);
    let triples = engine
        .infer_with(&shapes, GraphNameRef::DefaultGraph, None, &options, &|_| {})
        .unwrap();
    assert_eq!(triples.len(), 1830);
    let (triples, _) = engine
        .infer_traced(&shapes, GraphNameRef::DefaultGraph, &options, &|_| {})
        .unwrap();
    assert_eq!(triples.len(), 1830);
}
