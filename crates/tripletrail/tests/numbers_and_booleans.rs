//! Integers beyond 64 bits (#2072), and the boolean value of tagged strings, `NaN` and
//! `SUBSTR` with numbers that are not whole (#2074), as Jena computes them.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
const DATA: &str = r#"
@prefix : <http://e/> . @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
:a :n 5 ; :label "x"@en .
:b :n "18446744073709551615"^^xsd:unsignedLong ; :label ""@en .
:c :n 123456789012345678901234567890 ; :label "x" .
:d :n 123456789012345678901234567891 ; :label "" .
:e :n -99999999999999999999 .
:f :n 1.5 .
:g :n 1e25 .
:i :n "18446744073709551616"^^xsd:unsignedLong .
"#;

/// Both stores: Oxigraph's keeps numbers and gives boolean values in its own way.
fn engines(turtle: &str) -> [Engine; 2] {
    let engines = [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()];
    for e in &engines {
        e.load(RdfFormat::Turtle, turtle.as_bytes()).unwrap();
    }
    engines
}

fn rows(e: &Engine, query: &str) -> Vec<String> {
    let query = format!("PREFIX : <http://e/> PREFIX xsd: <{XSD}> {query}");
    let QueryResults::Solutions(s) = e.query(&query).unwrap() else {
        panic!("not a SELECT")
    };
    let vars = s.variables().to_vec();
    s.map(|row| {
        let row = row.unwrap();
        let cell = |v| {
            row.get(v).map_or("-".to_owned(), |t| {
                t.to_string().replace(XSD, "").replace("http://e/", ":")
            })
        };
        vars.iter().map(cell).collect::<Vec<_>>().join(" ")
    })
    .collect()
}

fn one(expression: &str) -> String {
    let query = format!("SELECT ({expression} AS ?v) {{}}");
    let [a, b] = engines("").map(|e| rows(&e, &query).remove(0));
    assert_eq!(a, b, "{expression}");
    a
}

/// The names of the resources a pattern after `?s :n ?n` keeps.
fn kept(e: &Engine, rest: &str) -> String {
    rows(e, &format!("SELECT ?s {{ ?s :n ?n {rest} }} ORDER BY ?s"))
        .join("")
        .replace(['<', '>', ':'], "")
}

#[test]
fn integers_beyond_64_bits_are_numbers() {
    for e in engines(DATA) {
        assert_eq!(kept(&e, "FILTER(isNumeric(?n))"), "abcdefg");
        assert_eq!(kept(&e, "FILTER(?n > 5)"), "bcdg");
        assert_eq!(kept(&e, "FILTER(?n < 0)"), "e");
        assert_eq!(kept(&e, "FILTER(?n >= 18446744073709551615)"), "bcdg");
        assert_eq!(kept(&e, "FILTER(?n = 18446744073709551615.0)"), "b");
        assert_eq!(kept(&e, "FILTER(?n > 123456789012345678901234567890)"), "d");
        assert_eq!(kept(&e, "FILTER(?n)"), "abcdefg");
        assert_eq!(
            kept(
                &e,
                "FILTER(isNumeric(?n)) BIND(?n + 1 AS ?m) FILTER(?m > ?n)"
            ),
            // A double of that size does not change by 1.
            "abcdef"
        );
        assert_eq!(
            rows(
                &e,
                "SELECT ?s { ?s :n ?n FILTER(isNumeric(?n)) } ORDER BY ?n"
            )
            .join(" "),
            "<:e> <:f> <:a> <:b> <:g> <:c> <:d>"
        );
        assert_eq!(
            rows(
                &e,
                "SELECT (SUM(?n) AS ?t) (MAX(?n) AS ?m) (AVG(?n) = 9223372036854775810 AS ?a) \
             { VALUES ?s { :a :b } ?s :n ?n }"
            ),
            [
                "\"18446744073709551620\"^^<integer> \"18446744073709551615\"^^<unsignedLong> \
          \"true\"^^<boolean>"
            ]
        );
        // The same value written in two ways joins as one.
        assert_eq!(
            kept(&e, "BIND(18446744073709551614 + 1 AS ?m) FILTER(?n = ?m)"),
            "b"
        );
    }
}

#[test]
fn arithmetic_goes_on_beyond_64_bits() {
    for (expression, value) in [
        (
            r#""18446744073709551615"^^xsd:unsignedLong + 1"#,
            r#""18446744073709551616"^^<integer>"#,
        ),
        (
            "9223372036854775807 + 1",
            r#""9223372036854775808"^^<integer>"#,
        ),
        // Back in 64 bits, the integer is the same term as any other.
        (
            "sameTerm(9223372036854775808 - 1, 9223372036854775807)",
            r#""true"^^<boolean>"#,
        ),
        (
            "-(-9223372036854775807 - 1)",
            r#""9223372036854775808"^^<integer>"#,
        ),
        (
            "ABS(-9223372036854775809)",
            r#""9223372036854775809"^^<integer>"#,
        ),
        (
            "4294967296 * 4294967296 * 4294967296",
            r#""79228162514264337593543950336"^^<integer>"#,
        ),
        (
            "18446744073709551616 / 2 = 9223372036854775808",
            r#""true"^^<boolean>"#,
        ),
        (
            "xsd:integer(\"18446744073709551616\")",
            r#""18446744073709551616"^^<integer>"#,
        ),
        ("xsd:integer(1e20)", r#""100000000000000000000"^^<integer>"#),
        ("DATATYPE(18446744073709551616)", "<integer>"),
        (
            "18446744073709551616 = 18446744073709551616.5",
            r#""false"^^<boolean>"#,
        ),
        ("18446744073709551616 = \"a\"", r#""false"^^<boolean>"#),
        // Up to 128 bits; a larger one is still a number.
        ("170141183460469231731687303715884105727 + 1", "-"),
        (
            "isNumeric(999999999999999999999999999999999999999999)",
            r#""true"^^<boolean>"#,
        ),
        (
            r#"isNumeric("-1"^^xsd:unsignedLong)"#,
            r#""false"^^<boolean>"#,
        ),
        (
            r#"isNumeric("-99999999999999999999"^^xsd:positiveInteger)"#,
            r#""false"^^<boolean>"#,
        ),
    ] {
        assert_eq!(one(expression), value, "{expression}");
    }
}

#[test]
fn nan_compares_as_false() {
    for op in ["<", ">", "<=", ">=", "="] {
        for other in [
            "1",
            "1.5",
            "1e0",
            "18446744073709551616",
            r#""NaN"^^xsd:double"#,
        ] {
            for kind in ["double", "float"] {
                let e = format!(r#""NaN"^^xsd:{kind} {op} {other}"#);
                assert_eq!(one(&e), r#""false"^^<boolean>"#, "{e}");
            }
        }
    }
    assert_eq!(one(r#""NaN"^^xsd:double != 1"#), r#""true"^^<boolean>"#);
    assert_eq!(one(r#""NaN"^^xsd:double < "a""#), "-");
    let data = r#"@prefix : <http://e/> . @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
        :a :n "NaN"^^xsd:double . :b :n "NaN"^^xsd:float . :c :n 0.5 . :d :n 2e0 ."#;
    for e in engines(data) {
        assert_eq!(kept(&e, "FILTER(?n < 1)"), "c");
        assert_eq!(kept(&e, "FILTER(!(?n < 1))"), "abd");
    }
}

#[test]
fn a_tagged_string_is_true_when_it_is_not_empty() {
    for e in engines(DATA) {
        let labels = |f: &str| rows(&e, &format!("SELECT ?s {{ ?s :label ?l {f} }} ORDER BY ?s"));
        assert_eq!(labels("FILTER(?l)"), ["<:a>", "<:c>"]);
        assert_eq!(labels("FILTER(!?l)"), ["<:b>", "<:d>"]);
        assert_eq!(labels("FILTER(IF(?l, false, true))"), ["<:b>", "<:d>"]);
        assert_eq!(labels("FILTER(UCASE(?l))"), ["<:a>", "<:c>"]);
        assert_eq!(
            labels("BIND(STRLANG(STR(?l), \"nl\") AS ?m) FILTER(?m)"),
            ["<:a>", "<:c>"]
        );
    }
    assert_eq!(one(r#"IF("x"@en, 1, 2)"#), r#""1"^^<integer>"#);
    assert_eq!(one(r#"IF(""@en, 1, 2)"#), r#""2"^^<integer>"#);
    assert_eq!(one(r#"IF("x"@en--ltr, 1, 2)"#), r#""1"^^<integer>"#);
}

#[test]
fn substr_rounds_its_numbers() {
    assert_eq!(one(r#"SUBSTR("hello", 1.5, 2.6)"#), r#""ell""#);
    assert_eq!(one(r#"SUBSTR("hello"@en, 2e0)"#), r#""ello"@en"#);
    assert_eq!(one(r#"SUBSTR("hello", 0, 2.4)"#), r#""h""#);
    assert_eq!(one(r#"SUBSTR("hello", "2")"#), "-");
}
