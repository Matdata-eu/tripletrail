//! Language tags as they are given (#2073): `LANG()` and what is written have the case of RFC
//! 5646 (`en-GB`), as Jena does, whichever executor answers, and the data keeps one term for a
//! tag in any case.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

const EVALUATOR: &str = "#pragma tt.executor spareval\n#pragma tt.id-rewrites off\n";
const DATA: &str = r#"
@prefix ex: <http://example.org/> .
ex:a ex:label "colour"@en-GB , "colour"@en-gb , "color"@en-us , "kleur"@NL-be .
ex:b ex:label "taal"@nl , "x"@zh-hant-tw , "y"@de-ch-1996 , "plain" , "z"@en-ca-x-ca .
ex:c ex:label "rtl"@ar-eg--rtl .
"#;

fn engine() -> Engine {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    engine
}

/// The rows of a query, sorted, from both executors, which must agree.
fn rows(engine: &Engine, query: &str) -> Vec<String> {
    let run = |pragma: &str| {
        let query = format!("{pragma}PREFIX ex: <http://example.org/> {query}");
        let QueryResults::Solutions(solutions) = engine.query(&query).unwrap() else {
            panic!("not a SELECT: {query}");
        };
        let mut rows: Vec<String> = solutions
            .map(|s| {
                let s = s.unwrap();
                let values: Vec<String> = s
                    .values()
                    .iter()
                    .map(|v| match v {
                        Some(oxigraph::model::Term::Literal(l)) => l.value().to_owned(),
                        Some(t) => t.to_string(),
                        None => "-".to_owned(),
                    })
                    .collect();
                values.join(" ")
            })
            .collect();
        if !query.contains("ORDER BY") {
            rows.sort();
        }
        rows
    };
    let ids = run("");
    assert_eq!(ids, run(EVALUATOR), "{query}");
    ids
}

#[test]
fn lang_gives_the_form_of_rfc_5646() {
    let engine = engine();
    let tags = [
        "",
        "ar-EG",
        "de-CH-1996",
        "en-CA-x-ca",
        "en-GB",
        "en-US",
        "nl",
        "nl-BE",
        "zh-Hant-TW",
    ];
    for query in [
        "SELECT DISTINCT (LANG(?l) AS ?t) { ?s ex:label ?l }",
        "SELECT ?t { ?s ex:label ?l BIND(LANG(?l) AS ?t) }",
        "SELECT ?t { ?s ex:label ?l } GROUP BY (LANG(?l) AS ?t)",
        "SELECT ?t { ?s ex:label ?l BIND(LANG(?l) AS ?t) } ORDER BY ?t",
    ] {
        assert_eq!(rows(&engine, query), tags, "{query}");
    }
    assert_eq!(
        rows(
            &engine,
            "SELECT (CONCAT('@', LANG(?l)) AS ?t) { ex:a ex:label ?l }"
        ),
        ["@en-GB", "@en-US", "@nl-BE"]
    );
    // Of a constructed literal too.
    assert_eq!(
        rows(&engine, "SELECT (LANG(STRLANG('a', 'EN-gb')) AS ?t) {}"),
        ["en-GB"]
    );
}

#[test]
fn filters_compare_the_form_that_lang_gives() {
    let engine = engine();
    let labels = |filter: &str| {
        rows(
            &engine,
            &format!("SELECT ?l {{ ?s ex:label ?l FILTER({filter}) }}"),
        )
    };
    assert_eq!(labels("LANG(?l) = 'en-GB'"), ["colour"]);
    assert_eq!(labels("'en-GB' = LANG(?l)"), ["colour"]);
    assert_eq!(
        labels("LANG(?l) IN ('nl-BE', 'zh-Hant-TW', 'EN-US')"),
        ["kleur", "x"]
    );
    assert_eq!(labels("LANG(?l) = 'ar-EG'"), ["rtl"]);
    assert_eq!(labels("LANG(?l) = 'nl'"), ["taal"]);
    assert_eq!(labels("LANG(?l) = ''"), ["plain"]);
    // Another case is another text, as in Jena.
    assert!(labels("LANG(?l) = 'en-gb'").is_empty());
    assert!(labels("LANG(?l) = 'NL'").is_empty());
    assert_eq!(labels("LANG(?l) != 'en-gb'").len(), 9);
    // These never looked at the case.
    assert_eq!(labels("langMatches(LANG(?l), 'EN-gb')"), ["colour"]);
    assert_eq!(labels("?l = 'colour'@EN-GB"), ["colour"]);
}

/// The data has the tag in lower case, so the two spellings are one term.
#[test]
fn a_tag_in_any_case_is_one_term() {
    let engine = engine();
    assert_eq!(
        rows(&engine, "SELECT ?s { ?s ex:label 'colour'@eN-gB }"),
        ["<http://example.org/a>"]
    );
    engine
        .update("PREFIX ex: <http://example.org/> DELETE DATA { ex:a ex:label 'colour'@en-GB }")
        .unwrap();
    assert!(rows(&engine, "SELECT ?s { ?s ex:label 'colour'@en-gb }").is_empty());
}
