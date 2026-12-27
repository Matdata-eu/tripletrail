//! `GROUP_CONCAT` gives a simple literal, also when every value has the same language tag
//! (W3C agg-groupconcat-04 and 06; Jena does the same), and joins the text of any value (#1794),
//! as Jena 5.6.0 and 6.4.0 answered for the same groups, on term ids and in the evaluator.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

fn concat(e: &Engine, values: &str) -> String {
    let q = format!(
        "SELECT (GROUP_CONCAT(?o; SEPARATOR=\",\") AS ?g) WHERE {{ VALUES ?o {{ {values} }} }}"
    );
    let QueryResults::Solutions(mut s) = e.query(&q).unwrap() else {
        panic!("not a SELECT")
    };
    s.next().unwrap().unwrap().get("g").unwrap().to_string()
}

#[test]
fn group_concat_gives_a_simple_literal() {
    let e = Engine::new_tripletrail();
    assert_eq!(concat(&e, r#""1"@en"#), r#""1""#);
    assert_eq!(concat(&e, r#""1"@en "2"@en"#), r#""1,2""#);
    assert_eq!(concat(&e, r#""1"@en "2"@fr"#), r#""1,2""#);
    assert_eq!(concat(&e, r#""1" "2"@en"#), r#""1,2""#);
    assert_eq!(concat(&e, r#""1" "2""#), r#""1,2""#);
}

const DATA: &str = r#"
@prefix ex: <http://example.org/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:integers ex:v 1, 2 .
ex:mixed ex:v 1, 2.5, "abc" .
ex:written ex:v 01, 1, 1.0, 1e0 .
ex:kinds ex:v "2024-01-01"^^xsd:date, true, ex:a .
ex:tagged ex:v "a"@en, "b", "c"^^ex:dt, "x"^^xsd:integer .
ex:strings ex:v "", "p" .
"#;

/// The answer's parts, sorted: SPARQL leaves their order open.
fn parts(e: &Engine, executor: &str, group: &str, aggregate: &str) -> Option<Vec<String>> {
    let q = format!(
        "#pragma tt.executor {executor}\nPREFIX ex: <http://example.org/> \
         SELECT ({aggregate} AS ?g) WHERE {{ {group} }}"
    );
    let QueryResults::Solutions(mut s) = e.query(&q).unwrap() else {
        panic!("not a SELECT")
    };
    let row = s.next().unwrap().unwrap();
    let term = row.get("g")?;
    let tripletrail::oxigraph::model::Term::Literal(l) = term else {
        panic!("{term}")
    };
    assert_eq!(
        l.datatype(),
        tripletrail::oxigraph::model::vocab::xsd::STRING,
        "{q}: {l}"
    );
    let mut parts: Vec<_> = l.value().split('|').map(str::to_owned).collect();
    parts.sort();
    Some(parts)
}

#[test]
fn any_value_gives_its_text() {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    for (subject, expected) in [
        ("integers", &["1", "2"][..]),
        ("mixed", &["1", "2.5", "abc"]),
        ("written", &["01", "1", "1.0", "1e0"]),
        ("kinds", &["2024-01-01", "http://example.org/a", "true"]),
        ("tagged", &["a", "b", "c", "x"]),
        ("strings", &["", "p"]),
    ] {
        for executor in ["ids", "spareval"] {
            for aggregate in [
                "GROUP_CONCAT(?v; SEPARATOR=\"|\")",
                "GROUP_CONCAT(DISTINCT ?v; SEPARATOR=\"|\")",
            ] {
                assert_eq!(
                    parts(&e, executor, &format!("ex:{subject} ex:v ?v"), aggregate).as_deref(),
                    Some(&expected.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>()[..]),
                    "{subject} {executor} {aggregate}"
                );
            }
        }
    }
}

#[test]
fn an_unbound_value_or_an_error_still_gives_none() {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    for executor in ["ids", "spareval"] {
        for group in [
            "VALUES ?v { 1 UNDEF 2 }",
            "VALUES ?y { 1 0 2 } BIND(1/?y AS ?v)",
            "ex:mixed ex:v ?x OPTIONAL { ?x ex:none ?v }",
        ] {
            assert_eq!(
                parts(&e, executor, group, "GROUP_CONCAT(?v; SEPARATOR=\"|\")"),
                None,
                "{group} {executor}"
            );
        }
        // Computed values join too, and an empty group gives the empty string.
        assert_eq!(
            parts(
                &e,
                executor,
                "ex:integers ex:v ?v",
                "GROUP_CONCAT(?v * 2; SEPARATOR=\"|\")"
            ),
            Some(vec!["2".into(), "4".into()])
        );
        assert_eq!(
            parts(
                &e,
                executor,
                "ex:none ex:v ?v",
                "GROUP_CONCAT(?v; SEPARATOR=\"|\")"
            ),
            Some(vec![String::new()])
        );
        let blank = parts(&e, executor, "BIND(BNODE() AS ?v)", "GROUP_CONCAT(?v)").unwrap();
        assert!(blank[0].starts_with("_:"), "{blank:?}");
    }
}

/// Over a sub-select with `ORDER BY`, the texts come in the order of its rows, as in Fuseki
/// (#2575): SPARQL leaves it open, and queries count on it.
#[test]
fn group_concat_keeps_the_order_of_a_sub_select() {
    let trailing = "?s ex:p ?x ; ex:n ?n";
    for engine in [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()] {
        engine
            .load(
                RdfFormat::Turtle,
                r#"@prefix ex: <http://example.org/> .
                ex:a ex:p "c" ; ex:n 1 . ex:b ex:p "a" ; ex:n 2 .
                ex:c ex:p "b" ; ex:n 3 . ex:d ex:p "a" ; ex:n 4 ."#
                    .as_bytes(),
            )
            .unwrap();
        for (query, expected) in [
            (
                format!("(GROUP_CONCAT(?x) AS ?g) {{ SELECT ?x {{ {trailing} }} ORDER BY ?n }}"),
                "c a b a",
            ),
            (
                format!(
                    "(GROUP_CONCAT(?x) AS ?g) {{ SELECT ?x ?n {{ {trailing} }} ORDER BY DESC(?n) }}"
                ),
                "a b a c",
            ),
            (
                format!(
                    "(GROUP_CONCAT(DISTINCT ?x) AS ?g) {{ SELECT ?x ?n {{ {trailing} }} ORDER BY ?n }}"
                ),
                "c a b",
            ),
            (
                format!(
                    "(GROUP_CONCAT(?x) AS ?g) {{ SELECT ?x {{ {trailing} }} ORDER BY ?n LIMIT 3 }}"
                ),
                "c a b",
            ),
            // Something is done with the rows after they are sorted.
            (
                format!(
                    "(GROUP_CONCAT(?x) AS ?g) {{ {{ SELECT ?x {{ {trailing} }} ORDER BY ?n }} \
                     FILTER(?x != \"b\") }}"
                ),
                "c a a",
            ),
            (
                format!(
                    "(GROUP_CONCAT(UCASE(?x)) AS ?g) {{ {{ SELECT ?x {{ {trailing} }} ORDER BY ?n }} }}"
                ),
                "C A B A",
            ),
            (
                "(GROUP_CONCAT(?x) AS ?g) { { SELECT ?s { ?s ex:n ?n } ORDER BY DESC(?n) } \
                     ?s ex:p ?x }"
                    .to_owned(),
                "a b a c",
            ),
            // Two groups.
            (
                format!(
                    "?k (GROUP_CONCAT(?x) AS ?g) {{ SELECT ?k ?x {{ {trailing} BIND(?n > 2 AS ?k) }} \
                     ORDER BY DESC(?n) }} GROUP BY ?k HAVING(?k)"
                ),
                "a b",
            ),
        ] {
            let query = format!("PREFIX ex: <http://example.org/> SELECT {query}");
            for pragma in ["", "#pragma tt.executor spareval\n"] {
                let QueryResults::Solutions(mut s) =
                    engine.query(&format!("{pragma}{query}")).unwrap()
                else {
                    panic!("not a SELECT")
                };
                let row = s.next().unwrap().unwrap();
                assert_eq!(
                    row.get("g").unwrap().to_string(),
                    format!("\"{expected}\""),
                    "{pragma}{query}"
                );
            }
        }
    }
}
