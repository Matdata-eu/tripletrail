//! REGEX and REPLACE read their patterns as XPath does, on both stores, with a pattern of the
//! query and with one of each row (#2567).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

fn answer(engine: &Engine, expression: &str, rest: &str) -> String {
    let text = format!("SELECT ({expression} AS ?x) WHERE {{ {rest} }}");
    let QueryResults::Solutions(mut rows) = engine.query(&text).unwrap() else {
        panic!("not a SELECT")
    };
    let row = rows.next().expect(&text).unwrap();
    let value = row.get("x").map(ToString::to_string);
    value.map_or("no value".to_owned(), |v| {
        v.split("^^").next().unwrap_or_default().to_owned()
    })
}

#[test]
fn patterns_are_xpaths_in_every_way_to_run_them() {
    let engines = [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()];
    for (text, pattern, flags, matches, replaced) in [
        ("b", "^[a-z-[b]]$", "", "false", "b"),
        ("xay", "[a-z-[a]]", "", "true", "-a-"),
        ("ab", r"^\\i\\c*$", "", "true", "-"),
        ("&", "[a&&b]", "", "true", "-"),
        ("a#b", "a # b", "x", "true", "-"),
        ("a b", "a b", "qx", "true", "-"),
        ("abc", "^A", "i", "true", "-bc"),
    ] {
        for engine in &engines {
            let data = format!("<urn:s> <urn:p> \"{text}\" ; <urn:q> \"{pattern}\" .");
            engine.update("CLEAR ALL").unwrap();
            engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
            for p in [format!("\"{pattern}\""), "?q".to_owned()] {
                let found = answer(
                    engine,
                    &format!("REGEX(?v, {p}, \"{flags}\")"),
                    "?s <urn:p> ?v ; <urn:q> ?q",
                );
                assert_eq!(found, format!("\"{matches}\""), "{text} {pattern} {p}");
                let found = answer(
                    engine,
                    &format!("REPLACE(?v, {p}, \"-\", \"{flags}\")"),
                    "?s <urn:p> ?v ; <urn:q> ?q",
                );
                assert_eq!(found, format!("\"{replaced}\""), "{text} {pattern} {p}");
                let count = answer(
                    engine,
                    "COUNT(*)",
                    &format!("?s <urn:p> ?v ; <urn:q> ?q FILTER REGEX(?v, {p}, \"{flags}\")"),
                );
                let expected = i32::from(matches == "true");
                assert_eq!(count, format!("\"{expected}\""), "{text} {pattern} {p}");
            }
        }
    }
}
