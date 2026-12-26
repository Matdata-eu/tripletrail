//! A date or time without a timezone has no order with one that has a timezone less than 14 hours
//! away, as in XSD and Jena: a FILTER leaves the row out. The query's notes say so (#2241), and
//! the ways that the documentation gives to keep every row work.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use std::sync::Arc;
use tripletrail::Engine;
use tripletrail::geo::{MixedCrs, noting_mixed_crs};

const NOW: &str = "\"2026-12-26T00:26:41Z\"^^xsd:dateTime";

fn engine() -> Engine {
    let mut ttl = String::from("@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n");
    for (i, t) in [
        "2026-12-25T04:26:41",
        "2026-12-25T21:26:41",
        "2026-12-26T01:26:41",
        "2026-12-26T03:26:41",
        "2026-12-26T20:26:41",
    ]
    .iter()
    .enumerate()
    {
        ttl.push_str(&format!("<urn:{i}> <urn:at> \"{t}\"^^xsd:dateTime .\n"));
    }
    let engine = Engine::new().unwrap();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    engine
}

/// The numbers of the rows that `filter` keeps, and whether the notes have a warning.
fn kept(engine: &Engine, filter: &str) -> (String, bool) {
    let query = format!(
        "PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
         PREFIX fn: <http://www.w3.org/2005/xpath-functions#>
         SELECT ?s {{ ?s <urn:at> ?t FILTER({filter}) }} ORDER BY ?s"
    );
    let notes = Arc::new(MixedCrs::default());
    let rows = noting_mixed_crs(Some(Arc::clone(&notes)), || {
        let QueryResults::Solutions(rows) = engine.query(&query).unwrap() else {
            panic!("not solutions")
        };
        rows.map(|r| {
            let s = r.unwrap().get("s").unwrap().to_string();
            s[5..s.len() - 1].to_owned()
        })
        .collect::<String>()
    });
    if let Some(warning) = notes.warning() {
        assert!(warning.contains("without a timezone"), "{warning}");
        assert!(warning.is_ascii() && !warning.contains('\n'));
    }
    (rows, notes.any())
}

#[test]
fn a_comparison_without_a_value_is_noted() {
    let e = engine();
    for (filter, rows, noted) in [
        // Rows 1, 2 and 3 are within 14 hours.
        (format!("?t > {NOW}"), "4", true),
        (format!("?t < {NOW}"), "0", true),
        (format!("?t = {NOW}"), "", true),
        (format!("?t != {NOW}"), "04", true),
        (format!("COALESCE(?t - {NOW}, 1) = 1"), "01234", true),
        // More than 14 hours from every row: decided.
        (
            "?t > \"2026-12-20T00:00:00Z\"^^xsd:dateTime".to_owned(),
            "01234",
            false,
        ),
        // Neither has a timezone.
        (
            "?t > \"2026-12-26T00:26:41\"^^xsd:dateTime".to_owned(),
            "234",
            false,
        ),
        // With a timezone given: UTC, and an hour east of it.
        (
            format!("ADJUST(?t, \"PT0S\"^^xsd:dayTimeDuration) > {NOW}"),
            "234",
            false,
        ),
        (
            format!("ADJUST(?t, \"PT1H\"^^xsd:dayTimeDuration) > {NOW}"),
            "34",
            false,
        ),
        // Not times at all.
        (format!("COALESCE(?t > 5, true) && ?t != {NOW}"), "04", true),
        ("COALESCE(?t > 5, true)".to_owned(), "01234", false),
    ] {
        assert_eq!(kept(&e, &filter), (rows.to_owned(), noted), "{filter}");
    }
    // Dates and times of day.
    for (a, b) in [
        ("\"2026-12-26\"^^xsd:date", "\"2026-12-26Z\"^^xsd:date"),
        ("\"05:00:00\"^^xsd:time", "\"06:30:00Z\"^^xsd:time"),
    ] {
        for op in ["<", "=", "-"] {
            let filter = format!("!BOUND(?t) || COALESCE(({a} {op} {b}) = 0, true)");
            assert_eq!(kept(&e, &filter), ("01234".to_owned(), true), "{filter}");
        }
    }
}
