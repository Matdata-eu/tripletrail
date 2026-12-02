//! `REPLACE`'s replacement string is read as Jena and Fuseki read it (#726): XPath `fn:replace`
//! syntax as Java's `Matcher.appendReplacement` implements it, on every evaluation path (the id
//! executor, the evaluator with a constant and with a computed pattern, and updates).

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

/// (text, pattern, replacement as written in the query, the answer; `None`: an error, unbound).
const CASES: &[(&str, &str, &str, Option<&str>)] = &[
    ("abc", "(b)", "$1x", Some("abxc")),
    ("abc", "b", r"\\$", Some("a$c")),
    ("abc", "b", r"\\\\", Some(r"a\c")),
    ("abc", "(b)", r"\\\\$1", Some(r"a\bc")),
    ("abc", "b", "$", None),
    ("abc", "b", r"x\\", None),
    ("abc", "b", "$x", None),
    ("abc", "(b)", "$2", None),
    ("abc", "(b)", "${n}", None),
    // Any other escaped character is itself, as in Java.
    ("abc", "b", r"\\a", Some("aac")),
    ("abc", "(b)", "$1", Some("abc")),
    ("abc", "(b)", "$0$0", Some("abbc")),
    ("abc", "(b)", "[$1]", Some("a[b]c")),
    ("abc", "(b)", "$12", Some("ab2c")),
    ("abc", "(?<n>b)", "${n}", Some("abc")),
    ("abc", "(b)|(z)", "[$2]", Some("a[]c")),
    (
        "abcdefghijkl",
        "(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)",
        "$11",
        Some("kl"),
    ),
    (
        "abcdefghij",
        "(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)",
        "$11",
        Some("a1"),
    ),
    // Without a match the replacement is not read: no error.
    ("abc", "z", "$", Some("abc")),
];

const PREFIX: &str = "PREFIX ex: <http://example.org/>";

fn engine() -> Engine {
    let engine = Engine::new_tripletrail();
    let mut data = String::new();
    for (i, (text, pattern, _, _)) in CASES.iter().enumerate() {
        data.push_str(&format!(
            "<http://example.org/c{i}> <http://example.org/v> {text:?} ; <http://example.org/pat> {pattern:?} .\n"
        ));
    }
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    engine
}

fn answer(engine: &Engine, query: &str) -> Option<String> {
    let QueryResults::Solutions(mut solutions) = engine.query(query).unwrap() else {
        panic!("not a SELECT")
    };
    let solution = solutions.next().expect("one solution").unwrap();
    assert!(solutions.next().is_none());
    solution.get("y").map(|t| match t {
        oxigraph::model::Term::Literal(l) => l.value().to_owned(),
        t => panic!("not a literal: {t}"),
    })
}

#[test]
fn replacement_strings_are_read_as_jena_reads_them() {
    let engine = engine();
    for (i, (text, pattern, replacement, want)) in CASES.iter().enumerate() {
        let want = want.map(str::to_owned);
        let queries = [
            // A constant pattern over a stored value: the id executor, and the evaluator.
            format!(
                "#pragma tt.executor ids\n{PREFIX} SELECT ?y WHERE {{ ex:c{i} ex:v ?x BIND(REPLACE(?x, {pattern:?}, \"{replacement}\") AS ?y) }}"
            ),
            format!(
                "#pragma tt.executor spareval\n{PREFIX} SELECT ?y WHERE {{ ex:c{i} ex:v ?x BIND(REPLACE(?x, {pattern:?}, \"{replacement}\") AS ?y) }}"
            ),
            // A pattern read from the data: compiled per row.
            format!(
                "#pragma tt.executor spareval\n{PREFIX} SELECT ?y WHERE {{ ex:c{i} ex:v ?x ; ex:pat ?p BIND(REPLACE(?x, ?p, \"{replacement}\") AS ?y) }}"
            ),
            // All constants.
            format!(
                "SELECT ?y WHERE {{ BIND(REPLACE({text:?}, {pattern:?}, \"{replacement}\") AS ?y) }}"
            ),
        ];
        for q in &queries {
            assert_eq!(answer(&engine, q), want, "{q}");
        }
        // In an update.
        engine
            .update(&format!(
                "{PREFIX} INSERT {{ ex:c{i} ex:out ?y }} WHERE {{ ex:c{i} ex:v ?x BIND(REPLACE(?x, {pattern:?}, \"{replacement}\") AS ?y) }}"
            ))
            .unwrap();
        let written = answer(
            &engine,
            &format!("{PREFIX} SELECT ?y WHERE {{ OPTIONAL {{ ex:c{i} ex:out ?y }} }}"),
        );
        assert_eq!(written, want, "update with {replacement}");
    }
}

#[test]
fn a_constant_pattern_runs_on_ids() {
    let engine = engine();
    let plan = engine
        .explain(&format!(
            "#pragma tt.executor ids\n{PREFIX} SELECT ?y WHERE {{ ex:c0 ex:v ?x BIND(REPLACE(?x, \"(b)\", \"$1x\") AS ?y) }}"
        ))
        .unwrap();
    assert!(plan.contains(r#""executor":"ids""#), "{plan}");
}
