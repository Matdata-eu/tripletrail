//! GraphDB's `ofn:` and `spif:` functions (#2293). The values are what GraphDB 10.8.5 answers to
//! the same calls, but for those in `other_than_graphdb`.

use tripletrail::Engine;
use tripletrail::oxigraph::model::Term;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = "PREFIX ex: <http://example.com/>
PREFIX ofn: <http://www.ontotext.com/sparql/functions/>
PREFIX spif: <http://spinrdf.org/spif#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>";

/// Each call with its value, and `-` for none. Numbers are compared as numbers.
fn check(calls: &[(&str, &str)]) {
    let e = Engine::new_tripletrail();
    for (call, expected) in calls {
        let q = format!("{PREFIXES} SELECT ?v {{ BIND({call} AS ?v) }}");
        let QueryResults::Solutions(mut s) = e.query(&q).unwrap() else {
            panic!()
        };
        let row = s.next().unwrap().unwrap();
        let value = match row.get("v") {
            None => "-",
            Some(Term::Literal(l)) => l.value(),
            Some(Term::NamedNode(n)) => n.as_str(),
            Some(t) => panic!("{call}: {t}"),
        };
        let same = match (value.parse::<f64>(), expected.parse::<f64>()) {
            (Ok(a), Ok(b)) => {
                a == b || (a.is_nan() && b.is_nan()) || (a - b).abs() <= 1e-15 * b.abs()
            }
            _ => value == *expected,
        };
        assert!(same, "{call} gives {value:?}, not {expected:?}");
    }
}

#[test]
fn numbers() {
    check(&[
        ("ofn:pow(2, 10)", "1024.0"),
        ("ofn:sqrt(16)", "4.0"),
        ("ofn:sqrt(-1)", "NaN"),
        ("ofn:sqrt(\"16\")", "-"),
        ("ofn:pi()", "3.141592653589793"),
        ("ofn:e()", "2.718281828459045"),
        ("ofn:cbrt(-2.5)", "-1.3572088082974532"),
        ("ofn:cosh(1)", "1.543080634815244"),
        ("ofn:expm1(3)", "19.085536923187668"),
        ("ofn:log1p(4)", "1.6094379124341003"),
        ("ofn:atan2(5.7, -2.2)", "1.9391452482038598"),
        ("ofn:copySign(2, -7.5)", "-2.0"),
        ("ofn:floorDiv(-5, 3)", "-2.0"),
        ("ofn:floorDiv(5.7, -2.2)", "-3.0"),
        ("ofn:floorDiv(-7, 7)", "-1.0"),
        ("ofn:floorDiv(5, 0)", "-"),
        ("ofn:floorDiv(1e300, 2)", "-"),
        ("ofn:floorMod(-5, 3)", "1.0"),
        ("ofn:floorMod(5, -2)", "-1.0"),
        ("ofn:floorMod(-7, -3)", "-1.0"),
        ("ofn:getExponent(1000.75)", "9.0"),
        ("ofn:getExponent(0)", "-1023.0"),
        ("ofn:hypot(1e300, 1e300)", "1.4142135623730952e300"),
        ("ofn:IEEEremainder(3, 4)", "-1.0"),
        ("ofn:IEEEremainder(6, 4)", "-2.0"),
        ("ofn:IEEEremainder(2, 4)", "2.0"),
        ("ofn:IEEEremainder(5.7, -2.2)", "-0.9000000000000004"),
        ("ofn:IEEEremainder(5, 0)", "NaN"),
        ("ofn:max(3, 5.5)", "5.5"),
        ("ofn:min(3, 5)", "3.0"),
        ("ofn:nextDown(2)", "1.9999999999999998"),
        ("ofn:rint(2.5)", "2.0"),
        ("ofn:rint(-0.6)", "-1.0"),
        ("ofn:scalb(3, -3)", "0.375"),
        ("ofn:scalb(9, 1100)", "INF"),
        ("ofn:signum(0)", "0.0"),
        ("ofn:signum(-5)", "-1.0"),
        ("ofn:toDegrees(1)", "57.29577951308232"),
        ("ofn:toRadians(1)", "0.017453292519943295"),
        ("ofn:ulp(1)", "2.220446049250313e-16"),
        ("ofn:ulp(1.7976931348623157e308)", "1.99584030953472e292"),
        ("spif:mod(-7, 3)", "-1"),
        ("spif:mod(7.5, 2)", "1.5"),
        ("spif:mod(7, 0)", "-"),
        (r##"spif:decimalFormat(1234.567, "#,##0.00")"##, "1,234.57"),
        (r#"spif:decimalFormat(1234.565, "0.00")"#, "1234.56"),
        (r##"spif:decimalFormat(0.5, "#.##")"##, "0.5"),
        (r##"spif:decimalFormat(0.256, "#%")"##, "26%"),
        (
            r##"spif:decimalFormat(-1234.5, "#,##0.0;(#,##0.0)")"##,
            "(1,234.5)",
        ),
    ]);
}

#[test]
fn durations_and_dates() {
    let long = r#""-P0Y0M25DT4H29M58.999S"^^xsd:dayTimeDuration"#;
    let from = r#""2019-03-24T22:12:29.183+02:00"^^xsd:dateTime"#;
    let to = r#""2019-04-19T02:42:28.182+02:00"^^xsd:dateTime"#;
    let mut calls = Vec::new();
    for (name, value) in [
        ("years", "0"),
        ("months", "0"),
        ("days", "25"),
        ("hours", "4"),
        ("minutes", "29"),
        ("seconds", "58"),
        ("millis", "999"),
    ] {
        calls.push((format!("ofn:{name}-from-duration({long})"), value));
    }
    for (of, start, value) in [
        ("Weeks", "weeks", "3"),
        ("Days", "days", "25"),
        ("Hours", "hours", "604"),
        ("Minutes", "minutes", "36269"),
        ("Seconds", "seconds", "2176198"),
        ("Millis", "millis", "2176198999"),
    ] {
        calls.push((format!("-ofn:as{of}({long})"), value));
        calls.push((format!("ofn:{start}Between({from}, {to})"), value));
        // Whichever is first.
        calls.push((format!("ofn:{start}Between({to}, {from})"), value));
    }
    for (call, value) in [
        (r#"ofn:hours-from-duration("PT36H"^^xsd:duration)"#, "36"),
        (
            r#"ofn:months-from-duration("P14M"^^xsd:yearMonthDuration)"#,
            "14",
        ),
        (r#"ofn:asDays("PT47H59M"^^xsd:dayTimeDuration)"#, "1"),
        (r#"ofn:asDays("P1D")"#, "-"),
        (
            r#"ofn:daysBetween("2019-03-24"^^xsd:date, "2019-04-19"^^xsd:date)"#,
            "26",
        ),
        (
            r#"ofn:daysBetween("2019-01-01T10:00:00Z"^^xsd:dateTime, "2019-01-02T09:00:00Z"^^xsd:dateTime)"#,
            "0",
        ),
        (
            r#"ofn:minutesBetween("10:00:00"^^xsd:time, "12:30:00"^^xsd:time)"#,
            "150",
        ),
        (
            r#"spif:timeMillis("2026-10-31T14:05:00.250+01:00"^^xsd:dateTime)"#,
            "1793451900250",
        ),
        (
            r#"spif:timeMillis("2026-10-31"^^xsd:date)"#,
            "1793404800000",
        ),
        ("spif:currentTimeMillis() > 1790000000000", "true"),
    ] {
        calls.push((call.to_owned(), value));
    }
    let calls: Vec<_> = calls.iter().map(|(c, v)| (c.as_str(), *v)).collect();
    check(&calls);
}

#[test]
fn texts_and_iris() {
    check(&[
        (r#"spif:indexOf("hello", "l")"#, "2"),
        (r#"spif:indexOf("hello", "z")"#, "-"),
        (r#"spif:indexOf("hello", "l", 3)"#, "3"),
        (r#"spif:indexOf(12345, 3)"#, "2"),
        (r#"spif:lastIndexOf("hello", "l")"#, "3"),
        (r#"spif:lastIndexOf("hello", "l", 2)"#, "2"),
        (r#"spif:lastIndexOf("hello", "l", 0)"#, "-"),
        (r#"spif:replaceAll("a.b.c", "\\.", "-")"#, "a-b-c"),
        (
            r#"spif:replaceAll("John Smith", "(\\w+) (\\w+)", "$2 $1")"#,
            "Smith John",
        ),
        (r#"spif:replaceAll(121, 1, 0)"#, "020"),
        (r#"spif:trim("  x ")"#, "x"),
        (r#"lang(spif:trim("  x "@en))"#, ""),
        (r#"spif:upperCase("x")"#, "X"),
        (r#"spif:upperCase("straße"@de)"#, "STRASSE"),
        (r#"spif:upperCase(ex:a)"#, "-"),
        (r#"spif:lowerCase("ÀB")"#, "àb"),
        (
            r#"spif:unCamelCase("helloWorldAgain")"#,
            "hello world again",
        ),
        (r#"spif:unCamelCase("parseXMLFile")"#, "parse xMLFile"),
        (r#"spif:unCamelCase("a_b-c d")"#, "a b-c d"),
        (
            r#"spif:encodeURL("a b/c?d=é&~*-._")"#,
            "a+b%2Fc%3Fd%3D%C3%A9%26%7E*-._",
        ),
        (r#"spif:decodeURL("a+b%2Fc%C3%A9")"#, "a b/cé"),
        (r#"spif:decodeURL("a%2")"#, "-"),
        (r#"spif:isValidURI("http://example.com/a b")"#, "true"),
        (r#"spif:isValidURI("a")"#, "false"),
        (r#"spif:isValidURI("1a:b")"#, "false"),
        (r#"spif:buildString("{?1}-{?2}", "a", 5)"#, "a-5"),
        (r#"spif:buildURI("<urn:{?1}/{?2}>", "a", 5)"#, "urn:a/5"),
        (r#"spif:cast("12", xsd:integer) + 1"#, "13"),
        (r#"spif:cast(12.5, xsd:integer)"#, "12"),
        (r#"spif:cast("x", xsd:integer)"#, "-"),
        (r#"datatype(spif:cast("1", ex:t))"#, "http://example.com/t"),
        ("strlen(spif:generateUUID())", "36"),
        ("spif:random() < 1", "true"),
    ]);
}

#[test]
fn other_than_graphdb() {
    check(&[
        // Characters, not UTF-16 units: GraphDB says 3.
        (r#"spif:indexOf("a😀b", "b")"#, "2"),
        (r#"SUBSTR("a😀b", spif:indexOf("a😀b", "b") + 1)"#, "b"),
        // As GraphDB's reference says; it gives GENT ZUID and its argument.
        (r#"spif:titleCase("gent zuid")"#, "Gent Zuid"),
        (
            r#"spif:lowerTitleCase("Gent sint pieters")"#,
            "gent Sint Pieters",
        ),
        // How many days a month has depends on the month: GraphDB counts from today.
        (r#"ofn:asDays("P1M"^^xsd:duration)"#, "-"),
        // Java's quoted text and exponents.
        (r#"spif:decimalFormat(5, "0 'm'")"#, "-"),
        (r#"spif:decimalFormat(12345, "0.0E0")"#, "-"),
    ]);
}
