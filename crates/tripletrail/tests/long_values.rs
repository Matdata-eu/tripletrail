//! What a query computes stays within its memory limit: one value has a longest length, asked
//! before a function makes it, and long texts count against `--query-memory`. A test file of
//! its own: no test here sets a limit for the process.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

const PREFIXES: &str = "PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX fn: <http://www.w3.org/2005/xpath-functions#>
PREFIX afn: <http://jena.apache.org/ARQ/function#>
PREFIX fx: <http://sparql.xyz/facade-x/ns/>
PREFIX st: <http://w3id.org/tripletrail/st#>
";

const TOO_LONG: &str = "longer than the limit of";
const TOO_MUCH: &str = "more memory than its limit";

/// The first row's `?r`, `None` when it is unbound, or the query's error.
fn value(engine: &Engine, query: &str) -> Result<Option<String>, String> {
    let results = engine
        .query(&format!("{PREFIXES}{query}"))
        .map_err(|e| e.to_string())?;
    let QueryResults::Solutions(rows) = results else {
        panic!("{query}")
    };
    let rows = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows.first().and_then(|row| Some(row.get("r")?.to_string())))
}

fn stores() -> [Engine; 2] {
    [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()].map(|engine| {
        engine
            .load(
                RdfFormat::Turtle,
                "<urn:a> <urn:p> \"aaaaaaaaaaaaaaaa\" . <urn:b> <urn:p> \"bbbbbbbbbbbbbbbb\" ."
                    .as_bytes(),
            )
            .unwrap();
        engine
    })
}

/// `STRLEN` of a text doubled `times` times from the 16 characters of `start`.
fn doubled(start: &str, times: usize) -> String {
    let steps: String = (0..times)
        .map(|i| format!("BIND(CONCAT(?x{i}, ?x{i}) AS ?x{}) ", i + 1))
        .collect();
    format!("SELECT (STRLEN(?x{times}) AS ?r) {{ {start} {steps} }}")
}

#[test]
fn a_function_is_refused_a_value_past_the_limit_before_it_makes_it() {
    let long = "tt:leftPad('a', 500000, 'b')";
    for engine in stores() {
        let engine = engine.with_query_memory(64 << 20);
        for call in [
            // Widths, and the template that repeats its argument.
            "tt:leftPad('a', 9223372036854775807)".to_owned(),
            "tt:rightPad('a', 9223372036854775807)".to_owned(),
            "tt:rightPad('a', 3000000000, 'é')".to_owned(),
            "afn:sprintf('%9000000000d', 1)".to_owned(),
            "afn:sprintf('%-9000000000s', 'a')".to_owned(),
            format!("tt:format('{}', {long})", "{0}".repeat(40)),
            // Every match, or every gap, takes a long text.
            format!("REPLACE('{}', 'a', {long})", "a".repeat(40)),
            format!("REPLACE({long}, '^(.*)$', '{}', 's')", "$1".repeat(40)),
            format!("fx:String.replace('{}', 'a', {long})", "a".repeat(40)),
            format!("fn:string-join({}{long})", "'', ".repeat(40)),
            format!("afn:strjoin({long}{})", ", ''".repeat(40)),
            format!("CONCAT({long}{})", format!(", {long}").repeat(40)),
            // Points along a line.
            "st:ST_Segmentize('LINESTRING(0 0, 3000000 0)'^^<http://www.opengis.net/ont/geosparql#wktLiteral>, 1)".to_owned(),
        ] {
            let short: String = call.chars().take(60).collect();
            for query in [
                format!("SELECT (STRLEN(STR({call})) AS ?r) {{}}"),
                // Nothing around the call hides that it had no value.
                format!("SELECT (COALESCE({call}, 'none') AS ?r) {{}}"),
                format!("SELECT ('x' AS ?r) {{ ?s ?p ?o FILTER(!BOUND(?none) || {call} = 'x') FILTER(COALESCE(STRLEN(STR({call})), 1) > 0) }}"),
            ] {
                let error = value(&engine, &query).expect_err(&short);
                assert!(error.contains(TOO_LONG), "{short}: {error}");
            }
        }
        // The engine goes on, and a value that fits is made.
        let r = value(&engine, &format!("SELECT (STRLEN({long}) AS ?r) {{}}")).unwrap();
        assert!(r.unwrap().contains("\"500000\""));
        let r = value(&engine, "SELECT (tt:leftPad('7', 3, '0') AS ?r) {}").unwrap();
        assert_eq!(r.as_deref(), Some("\"007\""));
        let r = value(&engine, "SELECT (tt:rightPad('é', 4, 'ab') AS ?r) {}").unwrap();
        assert_eq!(r.as_deref(), Some("\"éaba\""));
    }
}

/// Pictures and precisions of more digits than a number is written with have no value, and
/// end neither the query nor the process.
#[test]
fn pictures_and_precisions_have_a_limit() {
    let zeros = "0".repeat(70_000);
    for engine in stores() {
        for call in [
            "afn:sprintf('%.70000f', 1.5e0)".to_owned(),
            "afn:sprintf('%.70000e', 1.5e0)".to_owned(),
            format!("fn:format-number(1.5e0, '0.{zeros}')"),
            format!("fn:format-integer(1, '{zeros}')"),
        ] {
            let r = value(&engine, &format!("SELECT ({call} AS ?r) {{}}")).unwrap();
            assert_eq!(r, None, "{}", &call[..30]);
        }
        let date = "'2026-12-26'^^<http://www.w3.org/2001/XMLSchema#date>";
        let r = value(
            &engine,
            &format!("SELECT (fn:format-date({date}, '[D,4000000000]') AS ?r) {{}}"),
        );
        assert_eq!(r.unwrap().unwrap().len(), 1024 + 2);
        let r = value(
            &engine,
            &format!("SELECT (tt:formatDate({date}, 'yyyyyy-MM-dd') AS ?r) {{}}"),
        );
        assert_eq!(r.unwrap().as_deref(), Some("\"002026-12-26\""));
    }
}

#[test]
fn a_text_that_doubles_ends_at_the_limit() {
    for engine in stores() {
        let engine = engine.with_query_memory(32 << 20);
        for start in [
            "BIND('aaaaaaaaaaaaaaaa' AS ?x0)",
            // From stored values, where the joins on term ids compute the texts.
            "?s <urn:p> ?x0",
        ] {
            let r = value(&engine, &doubled(start, 18)).unwrap();
            assert!(r.unwrap().contains(&format!("\"{}\"", 16 << 18)));
            for times in [22, 32] {
                let error = value(&engine, &doubled(start, times)).unwrap_err();
                assert!(
                    error.contains(TOO_MUCH) || error.contains(TOO_LONG),
                    "{error}"
                );
            }
        }
    }
}

/// Each row's text fits, all of them together do not: they are held until the query ends.
#[test]
fn long_texts_count_together() {
    for engine in stores() {
        let engine = engine.with_query_memory(4 << 20);
        let rows: String = (0..60).map(|i| format!("{i} ")).collect();
        let each = |text: &str| {
            format!("SELECT (COUNT(?t) AS ?r) {{ VALUES ?i {{ {rows} }} BIND({text} AS ?t) }}")
        };
        // The same text in every row is held once.
        let r = value(&engine, &each("tt:leftPad('a', 100000, 'b')")).unwrap();
        assert!(r.unwrap().contains("\"60\""));
        for text in [
            "tt:leftPad(STR(?i), 100000, 'b')",
            "CONCAT(STR(?i), tt:leftPad('a', 100000, 'b'))",
            "COALESCE(REPLACE(tt:leftPad(STR(?i), 100000, 'b'), 'x', 'y'), 'z')",
        ] {
            let error = value(&engine, &each(text)).expect_err(text);
            assert!(error.contains(TOO_MUCH), "{text}: {error}");
        }
    }
}

/// Texts computed on term ids for many rows, all short of the longest one a kernel makes.
#[test]
fn long_texts_of_id_joins_count_together() {
    let long = "x".repeat(100_000);
    let data: String = (0..400)
        .map(|i| format!("<urn:s{i}> <urn:p> \"{i}\" .\n"))
        .collect();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let query = format!(
        "SELECT (COUNT(DISTINCT ?t) AS ?r) {{ ?s <urn:p> ?v BIND(CONCAT(?v, \"{long}\") AS ?t) }}"
    );
    let r = value(&engine, &query).unwrap();
    assert!(r.unwrap().contains("\"400\""));
    let error = value(&engine.with_query_memory(16 << 20), &query).unwrap_err();
    assert!(error.contains(TOO_MUCH), "{error}");
}

#[test]
fn an_update_ends_with_the_error_too() {
    for engine in stores() {
        let before = value(&engine, "SELECT (COUNT(*) AS ?r) { ?s ?p ?o }").unwrap();
        let error = engine
            .update(&format!(
                "{PREFIXES} INSERT {{ ?s <urn:q> ?t }} WHERE {{ ?s <urn:p> ?v BIND(COALESCE(tt:leftPad(?v, 9000000000), 'none') AS ?t) }}"
            ))
            .unwrap_err()
            .to_string();
        assert!(error.contains(TOO_LONG), "{error}");
        let after = value(&engine, "SELECT (COUNT(*) AS ?r) { ?s ?p ?o }").unwrap();
        assert_eq!(before, after);
    }
}
