//! Row filters (#202), checked differentially: random datasets, hidden resources and
//! predicates, and queries; a query on the filtered view must answer as a store without the
//! hidden quads.

#[path = "support/grants.rs"]
#[allow(dead_code)]
mod grants;

/// A fixed number of inputs from a seeded generator, so a failure reproduces;
/// `GRANTS_INPUTS` sets how many (400 by default).
#[test]
fn a_filtered_view_answers_as_a_store_without_the_hidden_quads() {
    let mut state: u64 = 0x5851_f42d_4c95_7f2d;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let inputs: usize = std::env::var("GRANTS_INPUTS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(400);
    for _ in 0..inputs {
        let data: Vec<u8> = (0..160).map(|_| next() as u8).collect();
        grants::check_rows(&data);
    }
}

/// The counts of each predicate and of each value of one, through a filter (#889): the
/// store's less the hidden quads, or the quads read and tested.
#[test]
fn counts_by_predicate_and_value_leave_the_hidden_quads_out() {
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let inputs: usize = std::env::var("GRANTS_INPUTS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(400);
    for _ in 0..inputs {
        let data: Vec<u8> = (0..160).map(|_| next() as u8).collect();
        grants::check_row_counts(&data);
    }
}

/// The counts of each class and predicate a filter keeps (#889) are of one version of the
/// data: after a write they are counted again.
#[test]
fn counts_through_a_filter_follow_writes() {
    use std::sync::Arc;
    use tripletrail::oxigraph::model::NamedNode;
    use tripletrail::oxigraph::sparql::QueryResults;
    use tripletrail::{Engine, QueryOptions};
    let engine = Engine::new_tripletrail();
    engine
        .update(
            "INSERT DATA { <urn:a> a <urn:C> ; <urn:p> 1 . <urn:b> a <urn:C> ; <urn:p> 2 . \
             <urn:h> a <urn:C> ; <urn:p> 3 }",
        )
        .unwrap();
    let hidden = NamedNode::new_unchecked("urn:h");
    let rows = Arc::new(engine.row_filter(&[hidden.into()], true, &[], &[]).unwrap());
    let counts = |query: &str| -> Vec<String> {
        let options = QueryOptions {
            rows: Some(Arc::clone(&rows)),
            ..QueryOptions::default()
        };
        let Ok(QueryResults::Solutions(solutions)) = engine.query_with_options(query, options)
        else {
            panic!("solutions")
        };
        let mut out: Vec<String> = solutions
            .map(|s| {
                let s = s.unwrap();
                s.iter()
                    .map(|(_, t)| t.to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        out.sort();
        out
    };
    let classes = "SELECT ?c (COUNT(?s) AS ?n) { ?s a ?c } GROUP BY ?c";
    let predicates = "SELECT ?p (COUNT(*) AS ?n) { ?s ?p ?o } GROUP BY ?p";
    let n = |n: u32| format!("\"{n}\"^^<http://www.w3.org/2001/XMLSchema#integer>");
    let rdf_type = "<http://www.w3.org/1999/02/22-rdf-syntax-ns#type>";
    for _ in 0..2 {
        assert_eq!(counts(classes), [format!("<urn:C> {}", n(2))]);
        assert_eq!(
            counts(predicates),
            [format!("{rdf_type} {}", n(2)), format!("<urn:p> {}", n(2))]
        );
    }
    engine
        .update("INSERT DATA { <urn:c> a <urn:C> ; <urn:p> 4 }")
        .unwrap();
    assert_eq!(counts(classes), [format!("<urn:C> {}", n(3))]);
    assert_eq!(
        counts(predicates),
        [format!("{rdf_type} {}", n(3)), format!("<urn:p> {}", n(3))]
    );
}

/// The instances of each class through a filter, counted on ids (#889, the profile of a
/// caller under row rules): those of the hidden resources left out, and none when a named
/// graph has quads, where a subject typed twice would count twice.
#[test]
fn class_counts_through_a_filter() {
    use std::sync::Arc;
    use tripletrail::Engine;
    use tripletrail::oxigraph::model::vocab::rdf;
    use tripletrail::oxigraph::model::{GraphName, NamedNode, Quad, Term};
    use tripletrail_store::{Dataset, RowFilter};
    let iri = |s: &str| NamedNode::new_unchecked(format!("urn:{s}"));
    let typed = |s: &str, c: &str, g: GraphName| Quad::new(iri(s), rdf::TYPE, iri(c), g);
    let engine = Engine::new_tripletrail();
    engine
        .load_quads([
            typed("a", "C", GraphName::DefaultGraph),
            typed("b", "C", GraphName::DefaultGraph),
            typed("b", "D", GraphName::DefaultGraph),
            typed("h", "C", GraphName::DefaultGraph),
        ])
        .unwrap();
    let Dataset::TripleTrail(store) = engine.store() else {
        unreachable!()
    };
    let classes = |view: tripletrail_store::Snapshot| -> Option<Vec<(Term, u64)>> {
        let counts = view.class_counts(100, &|| false)?;
        Some(
            counts
                .into_iter()
                .map(|(c, n)| (view.term(c).unwrap(), n))
                .collect(),
        )
    };
    let snapshot = store.snapshot();
    let mut filter = RowFilter::new();
    filter.hide_resource(snapshot.term_id(iri("h").as_ref().into()).unwrap(), true);
    let mut seen = classes(snapshot.clone().with_rows(Some(Arc::new(filter)))).unwrap();
    seen.sort_by_key(|(c, _)| c.to_string());
    assert_eq!(seen, [(iri("C").into(), 2), (iri("D").into(), 1)]);
    engine
        .load_quads([typed("a", "C", GraphName::NamedNode(iri("g")))])
        .unwrap();
    assert_eq!(classes(store.snapshot()), None);
}

/// A top-k through a filter (#924) reads the predicate's value column, which holds the hidden
/// subjects' values too: the rows it gives are the first visible ones, also when the best
/// values are all hidden, on the default graph and on the union of all graphs.
#[test]
fn top_values_through_a_filter_leave_the_hidden_out() {
    use std::sync::Arc;
    use tripletrail::oxigraph::model::{GraphName, Literal, NamedNode, Quad};
    use tripletrail::oxigraph::sparql::QueryResults;
    use tripletrail::{Engine, QueryOptions};
    let iri = |i: usize| NamedNode::new_unchecked(format!("urn:s{i}"));
    let len = NamedNode::new_unchecked("urn:len");
    let quads: Vec<Quad> = (0..2_000)
        .map(|i| {
            Quad::new(
                iri(i),
                len.clone(),
                Literal::from((i % 997) as i64),
                GraphName::DefaultGraph,
            )
        })
        .collect();
    // The subjects of the 60 best values, and every third one besides.
    let hidden = |i: usize| i % 997 >= 937 || i.is_multiple_of(3);
    for union in [false, true] {
        let filtered = Engine::new_tripletrail();
        filtered.load_quads(quads.clone()).unwrap();
        filtered.set_union_default_graph(union);
        let visible = Engine::new_tripletrail();
        visible
            .load_quads(
                quads
                    .iter()
                    .filter(|q| {
                        let s = q.subject.to_string();
                        !hidden(s[6..s.len() - 1].parse().unwrap())
                    })
                    .cloned(),
            )
            .unwrap();
        let resources: Vec<_> = (0..2_000)
            .filter(|&i| hidden(i))
            .map(|i| iri(i).into())
            .collect();
        let rows = Arc::new(filtered.row_filter(&resources, true, &[], &[]).unwrap());
        let answer = |engine: &Engine, options: QueryOptions, query: &str| -> Vec<String> {
            let Ok(QueryResults::Solutions(solutions)) = engine.query_with_options(query, options)
            else {
                panic!("solutions")
            };
            solutions
                .map(|s| {
                    let s = s.unwrap();
                    s.iter()
                        .map(|(_, t)| t.to_string())
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect()
        };
        for query in [
            "SELECT ?len WHERE { ?s <urn:len> ?len } ORDER BY DESC(?len) LIMIT 10",
            "SELECT ?s ?len WHERE { ?s <urn:len> ?len } ORDER BY ?len ?s LIMIT 10",
        ] {
            let options = QueryOptions {
                rows: Some(Arc::clone(&rows)),
                ..QueryOptions::default()
            };
            let seen = answer(&filtered, options, query);
            assert_eq!(
                seen,
                answer(&visible, QueryOptions::default(), query),
                "{query}, union {union}"
            );
            assert_eq!(seen.len(), 10);
        }
    }
}

/// The spatial index a filtered view reads (#925) leaves out only the geometries of quads
/// the filter hides that no shown quad has: a geometry of a hidden subject alone is not found,
/// one a shown subject has too is, and so are those held through a geometry node.
#[test]
fn spatial_reads_through_a_filter_answer_as_without_the_hidden_quads() {
    use std::sync::Arc;
    use tripletrail::oxigraph::model::{NamedNode, Quad};
    use tripletrail::oxigraph::sparql::QueryResults;
    use tripletrail::{Engine, QueryOptions};
    let data = r#"
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        <urn:hidden> geo:asWKT "POINT(1 1)"^^geo:wktLiteral ;
            geo:hasGeometry <urn:g1> .
        <urn:shown> geo:asWKT "POINT(2 2)"^^geo:wktLiteral .
        <urn:both> geo:asWKT "POINT(3 3)"^^geo:wktLiteral .
        <urn:hidden2> geo:asWKT "POINT(3 3)"^^geo:wktLiteral .
        <urn:g1> geo:asWKT "POINT(4 4)"^^geo:wktLiteral .
        <urn:far> geo:asWKT "POINT(50 50)"^^geo:wktLiteral .
    "#;
    let hidden = ["urn:hidden", "urn:hidden2"];
    let filtered = Engine::new_tripletrail();
    filtered
        .load(
            tripletrail::oxigraph::io::RdfFormat::Turtle,
            data.as_bytes(),
        )
        .unwrap();
    let quads: Vec<Quad> = filtered
        .store()
        .quads_for_pattern(None, None, None, None)
        .map(|q| q.unwrap())
        .collect();
    let visible = Engine::new_tripletrail();
    visible
        .load_quads(
            quads
                .iter()
                .filter(|q| {
                    !hidden
                        .iter()
                        .any(|h| q.subject.to_string() == format!("<{h}>"))
                })
                .cloned(),
        )
        .unwrap();
    let resources: Vec<_> = hidden
        .iter()
        .map(|h| NamedNode::new_unchecked(*h).into())
        .collect();
    let rows = Arc::new(filtered.row_filter(&resources, true, &[], &[]).unwrap());
    let answer = |engine: &Engine, options: QueryOptions, query: &str| -> Vec<String> {
        let Ok(QueryResults::Solutions(solutions)) = engine.query_with_options(query, options)
        else {
            panic!("solutions")
        };
        let mut out: Vec<String> = solutions
            .map(|s| {
                let s = s.unwrap();
                s.iter()
                    .map(|(_, t)| t.to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        out.sort();
        out
    };
    for query in [
        "PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
         PREFIX geof: <http://www.opengis.net/def/function/geosparql/> \
         SELECT ?s WHERE { ?s geo:asWKT ?g \
           FILTER(geof:sfIntersects(?g, \"POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))\"^^geo:wktLiteral)) }",
        "PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
         PREFIX geof: <http://www.opengis.net/def/function/geosparql/> \
         SELECT (COUNT(*) AS ?n) WHERE { ?s geo:asWKT ?g \
           FILTER(geof:sfWithin(?g, \"POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))\"^^geo:wktLiteral)) }",
    ] {
        let options = QueryOptions {
            rows: Some(Arc::clone(&rows)),
            ..QueryOptions::default()
        };
        assert_eq!(
            answer(&filtered, options, query),
            answer(&visible, QueryOptions::default(), query),
            "{query}"
        );
    }
}

/// Row rules are an enterprise feature (#818): without its compiler, a query under row rules
/// is refused, never answered unfiltered, and the shapes of row rules are refused too.
#[test]
fn row_rules_without_the_enterprise_compiler_are_refused() {
    use std::sync::Arc;
    use tripletrail::oxigraph::model::{Graph, NamedNode};
    use tripletrail::{Engine, QueryOptions, RowRule, RowRules, RowShapes};
    assert!(!tripletrail::row_policies_available());
    let engine = Engine::new_tripletrail();
    engine.update("INSERT DATA { <urn:a> <urn:p> 1 }").unwrap();
    let rule = RowRule::VisibleIf {
        shape: NamedNode::new_unchecked("urn:Shape").into(),
        references: true,
    };
    let options = QueryOptions {
        row_rules: Some(RowRules {
            shapes: Arc::new(RowShapes::new(Graph::new())),
            rules: vec![rule.clone()],
            agent: None,
            graphs: None,
        }),
        ..QueryOptions::default()
    };
    let error = engine
        .query_with_options("SELECT * { ?s ?p ?o }", options)
        .err()
        .expect("refused");
    assert!(
        error.to_string().contains("TripleTrail Enterprise"),
        "{error}"
    );
    assert_eq!(
        tripletrail::check_row_shapes(&Graph::new(), &[rule]),
        Err(tripletrail::NEEDS_ENTERPRISE.to_owned())
    );
    assert_eq!(tripletrail::check_row_shapes(&Graph::new(), &[]), Ok(()));
}
