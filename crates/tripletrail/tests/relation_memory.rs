//! A relation triple (`?b geo:sfWithin ?zone`) with a large geometry holds it once, not once per
//! match: the answers are those of the FILTER form, in memory that does not grow with the
//! matches. A test file of its own: it measures the process.

use std::fmt::Write as _;

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

const PREFIXES: &str = "PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
     PREFIX geof: <http://www.opengis.net/def/function/geosparql/> ";
const MB: usize = 1 << 20;

fn engine() -> Engine {
    if std::env::var("TRIPLETRAIL_STORE").is_ok_and(|s| s == "oxigraph") {
        Engine::new_oxigraph().unwrap()
    } else {
        Engine::new_tripletrail()
    }
}

/// A zone of `vertices` around a circle, and `points` buildings on a grid around it. Each
/// building also names the zone's geometry as its area.
fn data(vertices: usize, points: usize) -> String {
    let mut out = String::from(
        "@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         <urn:zone> a <urn:Zone> ; geo:hasGeometry <urn:zone/g> .\n\
         <urn:zone/g> geo:asWKT \"POLYGON ((",
    );
    let at = |i: usize| {
        let angle = std::f64::consts::TAU * (i % vertices) as f64 / vertices as f64;
        (5.0 + 0.5 * angle.cos(), 52.0 + 0.3 * angle.sin())
    };
    for i in 0..=vertices {
        let (x, y) = at(i);
        let comma = if i == 0 { "" } else { ", " };
        write!(out, "{comma}{x:.7} {y:.7}").unwrap();
    }
    out.push_str("))\"^^geo:wktLiteral .\n");
    let side = points.isqrt();
    for i in 0..points {
        let (x, y) = (
            4.4 + 1.2 * (i % side) as f64 / side as f64,
            51.6 + 0.8 * (i / side) as f64 / side as f64,
        );
        writeln!(
            out,
            "<urn:b/{i}> a <urn:Building> ; geo:hasGeometry <urn:b/{i}/g> ; <urn:area> <urn:zone/g> .\n\
             <urn:b/{i}/g> geo:asWKT \"POINT ({x:.6} {y:.6})\"^^geo:wktLiteral ."
        )
        .unwrap();
    }
    out
}

fn rows(engine: &Engine, query: &str) -> Result<Vec<String>, String> {
    let QueryResults::Solutions(solutions) = engine
        .query(&format!("{PREFIXES}{query}"))
        .map_err(|e| e.to_string())?
    else {
        panic!("{query}")
    };
    let mut out = Vec::new();
    for s in solutions {
        let s = s.map_err(|e| e.to_string())?;
        out.push(
            s.iter()
                .map(|(v, t)| format!("{v}={t} "))
                .collect::<String>(),
        );
    }
    out.sort();
    Ok(out)
}

/// The memory the process holds now, and the most since [`reset_peak`], in bytes.
fn memory(field: &str) -> Option<usize> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with(field))?;
    let kb: usize = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

const FILTER: &str = "<urn:zone> geo:hasGeometry/geo:asWKT ?z . \
     ?b a <urn:Building> ; geo:hasGeometry/geo:asWKT ?w";

/// Each relation triple, and the FILTER form with the same answers.
fn queries() -> Vec<(String, String)> {
    let filter = |f: &str| format!("SELECT ?b {{ {FILTER} FILTER(geof:{f}) }}");
    let mut out: Vec<(String, String)> = [
        ("?b geo:sfWithin <urn:zone>", "sfWithin(?w, ?z)"),
        ("<urn:zone> geo:sfContains ?b", "sfWithin(?w, ?z)"),
        ("?b geo:sfIntersects <urn:zone>", "sfIntersects(?w, ?z)"),
        ("?b geo:sfDisjoint <urn:zone>", "sfDisjoint(?w, ?z)"),
        ("<urn:zone> geo:ehContains ?b", "ehContains(?z, ?w)"),
        ("?b geo:ehInside <urn:zone>", "ehInside(?w, ?z)"),
        ("?b geo:sfWithin ?q . ?q a <urn:Zone>", "sfWithin(?w, ?z)"),
        (
            "?b geo:hasGeometry ?g . ?g geo:sfWithin <urn:zone>",
            "sfWithin(?w, ?z)",
        ),
        (
            "?b geo:hasGeometry ?g . ?g geo:sfWithin ?q . ?b <urn:area> ?q",
            "sfWithin(?w, ?z)",
        ),
        (
            "FILTER EXISTS { ?b geo:sfWithin <urn:zone> }",
            "sfWithin(?w, ?z)",
        ),
        ("MINUS { ?b geo:sfWithin <urn:zone> }", "sfDisjoint(?w, ?z)"),
    ]
    .into_iter()
    .map(|(t, f)| {
        (
            format!("SELECT ?b {{ ?b a <urn:Building> . {t} }}"),
            filter(f),
        )
    })
    .collect();
    // The zone's geometry in every row of one side, which is asked for as well.
    out.push((
        "SELECT ?b { ?b a <urn:Building> ; geo:hasGeometry/geo:asWKT ?w ; <urn:area>/geo:asWKT ?z \
         FILTER(geof:sfWithin(?w, ?z)) }"
            .into(),
        filter("sfWithin(?w, ?z)"),
    ));
    out
}

#[test]
fn a_relation_triple_holds_a_large_geometry_once() {
    // The same answers as the FILTER form, with few and with many vertices.
    for vertices in [8, 2_000] {
        let engine = engine();
        engine
            .load(RdfFormat::Turtle, data(vertices, 900).as_bytes())
            .unwrap();
        for (triple, filter) in queries() {
            let expected = rows(&engine, &filter).unwrap();
            assert!(!expected.is_empty(), "{filter}");
            assert_eq!(rows(&engine, &triple).unwrap(), expected, "{triple}");
            // Past the query memory the rows come another way, or the query fails: never
            // another answer.
            for bytes in [16 << 10, 1 << 20, 64 << 20] {
                match rows(&engine.with_query_memory(bytes), &triple) {
                    Ok(found) => assert_eq!(found, expected, "{triple} in {bytes}"),
                    Err(e) => assert!(e.contains("more memory than its limit"), "{triple}: {e}"),
                }
            }
        }
    }

    // 440 kB of text and 20,000 points, half of them inside: a copy for each would take 4 GB.
    let engine = engine();
    engine
        .load(RdfFormat::Turtle, data(20_000, 20_000).as_bytes())
        .unwrap();
    let count = |e: &Engine, t: &str| {
        rows(
            e,
            &format!("SELECT (COUNT(*) AS ?n) {{ ?b a <urn:Building> . {t} }}"),
        )
        .unwrap()
    };
    let inside = rows(
        &engine,
        &format!("SELECT (COUNT(*) AS ?n) {{ {FILTER} FILTER(geof:sfWithin(?w, ?z)) }}"),
    )
    .unwrap();
    for engine in [&engine, &engine.with_query_memory(64 * MB)] {
        for triple in [
            "?b geo:sfWithin <urn:zone>",
            "<urn:zone> geo:sfContains ?b",
            "?b geo:sfWithin ?q . ?q a <urn:Zone>",
        ] {
            let _ = std::fs::write("/proc/self/clear_refs", "5");
            let before = memory("VmRSS:");
            assert_eq!(count(engine, triple), inside, "{triple}");
            if let (Some(before), Some(peak)) = (before, memory("VmHWM:")) {
                let held = peak.saturating_sub(before);
                assert!(held < 600 * MB, "{triple} held {} MB", held / MB);
                println!("{triple}: {} MB", held / MB);
            }
        }
    }
}
