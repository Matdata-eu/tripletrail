//! Spatial joins after other joins (#1478): a chain of relations (`?a`–`?b`–`?c`) and a cycle
//! (the triangle `?a`–`?b`–`?c`–`?a`), in the FILTER form and in the property form. Each join
//! after the first probes the index with the geometries an earlier block binds, and the
//! relation closing a cycle is a block too; the answers stay those without the rewrite.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = "PREFIX ex: <http://example.com/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
";

/// `n` squares of side 2 at pseudo-random places in a 30 x 30 box (the same every run), and
/// one feature with two geometries and no default one, whose relations may each hold on
/// another of its geometries.
fn squares(n: usize) -> String {
    let mut seed: u64 = 1478;
    let mut next = || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as f64 / (1u64 << 31) as f64 * 28.0
    };
    let square = |x: f64, y: f64| {
        format!(
            "\"POLYGON(({x} {y}, {x2} {y}, {x2} {y2}, {x} {y2}, {x} {y}))\"^^geo:wktLiteral",
            x2 = x + 2.0,
            y2 = y + 2.0
        )
    };
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..n {
        let (x, y) = (next(), next());
        ttl.push_str(&format!(
            "ex:f{i} a ex:Square ; geo:hasGeometry ex:g{i} . ex:g{i} geo:asWKT {} .\n",
            square(x, y)
        ));
    }
    ttl.push_str(&format!(
        "ex:two a ex:Square ; geo:hasGeometry ex:two1, ex:two2 .\n\
         ex:two1 geo:asWKT {} . ex:two2 geo:asWKT {} .\n",
        square(3.0, 3.0),
        square(20.0, 20.0)
    ));
    ttl
}

fn sorted(e: &Engine, q: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = e.query(&format!("{PREFIXES}{q}")).unwrap() else {
        panic!("not a SELECT: {q}")
    };
    let mut out: Vec<String> = s
        .map(|r| {
            r.unwrap()
                .iter()
                .map(|(_, t)| t.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    out.sort();
    out
}

/// The rows of `q` with the rewrite, checked against those without it, and how many spatial
/// joins the rewrite made blocks of.
fn check(e: &Engine, q: &str) -> (usize, usize) {
    e.set_spatial_rewrite(false);
    let scan = sorted(e, q);
    e.set_spatial_rewrite(true);
    let rewritten = sorted(e, q);
    let joins = e.last_spatial_stats().joins;
    assert!(
        scan == rewritten,
        "the rewrite changed the result of {q}: {} rows without it, {} with it",
        scan.len(),
        rewritten.len()
    );
    (rewritten.len(), joins)
}

const GEOMETRY: &str = "geo:hasGeometry/geo:asWKT";

/// The rows `?a ?b ?c` of a chain (`cycle`: and a triangle) of `geo:sfIntersects` triples,
/// made from the pairs of the single relation, which one join answers.
fn composed(e: &Engine, seeds: Option<&[&str]>, cycle: bool) -> Vec<String> {
    let pairs = sorted(e, "SELECT ?a ?b WHERE { ?a geo:sfIntersects ?b }");
    let pairs: Vec<(&str, &str)> = pairs
        .iter()
        .map(|p| p.split_once(' ').expect("two terms"))
        .collect();
    let related: std::collections::HashSet<(&str, &str)> = pairs.iter().copied().collect();
    let mut out = Vec::new();
    for &(a, b) in &pairs {
        if seeds.is_some_and(|s| !s.contains(&a)) {
            continue;
        }
        for &(b2, c) in &pairs {
            if b2 == b && (!cycle || related.contains(&(c, a))) {
                out.push(format!("{a} {b} {c}"));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn chains_and_cycles_of_relations_are_joined_block_by_block() {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, squares(120).as_bytes()).unwrap();
    let seeds = [
        "<http://example.com/f1>",
        "<http://example.com/f2>",
        "<http://example.com/two>",
    ];
    let values = format!("VALUES ?a {{ {} }}", seeds.join(" "));
    let chain = format!(
        "?a {GEOMETRY} ?wa . ?b {GEOMETRY} ?wb . ?c {GEOMETRY} ?wc .
         FILTER(geof:sfIntersects(?wa, ?wb)) FILTER(geof:sfIntersects(?wb, ?wc))"
    );
    let triangle = format!(
        "?a {GEOMETRY} ?wa . ?b {GEOMETRY} ?wb . ?c {GEOMETRY} ?wc .
         FILTER(geof:sfIntersects(?wa, ?wb) && geof:sfIntersects(?wb, ?wc)
             && geof:sfIntersects(?wc, ?wa))"
    );
    // The FILTER form: against the answers without the rewrite.
    for (name, body) in [("chain", &chain), ("triangle", &triangle)] {
        for seeded in [false, true] {
            let body = if seeded {
                format!("{values} {body}")
            } else {
                body.clone()
            };
            let (rows, joins) = check(&e, &format!("SELECT ?a ?b ?c WHERE {{ {body} }}"));
            assert!(rows > 0, "{name} (seeded: {seeded}): no rows");
            // Every relation is a block: none is left to the FILTER, row by row.
            let relations = if name == "chain" { 2 } else { 3 };
            assert_eq!(joins, relations, "{name} (seeded: {seeded}): {joins} joins");
        }
    }
    // The property form, which also relates geometries and reads each of a feature's
    // geometries for each relation (`ex:two`): against the single relation's pairs.
    let chain = "?a geo:sfIntersects ?b . ?b geo:sfIntersects ?c .";
    let triangle = "?a geo:sfIntersects ?b . ?b geo:sfIntersects ?c . ?c geo:sfIntersects ?a .";
    for (name, body, cycle) in [("chain", chain, false), ("triangle", triangle, true)] {
        for seeded in [false, true] {
            let query = if seeded {
                format!("SELECT ?a ?b ?c WHERE {{ {values} {body} }}")
            } else {
                format!("SELECT ?a ?b ?c WHERE {{ {body} }}")
            };
            let got = sorted(&e, &query);
            let joins = e.last_spatial_stats().joins;
            let want = composed(&e, seeded.then_some(&seeds[..]), cycle);
            assert!(!want.is_empty(), "{name} (seeded: {seeded}): no rows");
            assert!(
                got == want,
                "{name} property form (seeded: {seeded}): {} rows, {} composed",
                got.len(),
                want.len()
            );
            let relations = if cycle { 3 } else { 2 };
            assert_eq!(
                joins, relations,
                "{name} property form (seeded: {seeded}): {joins} joins"
            );
        }
    }
}

/// A relation triple narrowed outside its BGP (#1518): a `VALUES` of the group, or another
/// BGP of it, seeds the relation's join as it seeds the FILTER form, so only the seeds' pairs
/// are found. A `VALUES` with a repeated row, or a sibling with a blank node, keeps its rows.
#[test]
fn relation_triples_are_seeded_by_their_group() {
    let e = Engine::new_tripletrail();
    e.load(
        RdfFormat::Turtle,
        format!(
            "{}\nex:f1 a ex:Marked, ex:Twice . ex:f2 a ex:Marked .\n",
            squares(120)
        )
        .as_bytes(),
    )
    .unwrap();
    let seeds = [
        "<http://example.com/f1>",
        "<http://example.com/f2>",
        "<http://example.com/two>",
    ];
    let values = format!("VALUES ?a {{ {} }}", seeds.join(" "));
    let single = "?a geo:sfIntersects ?b .";
    let chain = "?a geo:sfIntersects ?b . ?b geo:sfIntersects ?c .";
    let pairs = |seeds: &[&str]| -> Vec<String> {
        let mut out: Vec<String> = sorted(&e, "SELECT ?a ?b WHERE { ?a geo:sfIntersects ?b }")
            .into_iter()
            .filter(|p| seeds.iter().any(|s| p.split(' ').next() == Some(s)))
            .collect();
        out.sort();
        out
    };
    let all = sorted(&e, &format!("SELECT ?a ?b WHERE {{ {single} }}"));
    let everything = e.last_spatial_stats().candidates;
    // The seeds before the triples, after them, and as a separate BGP of the group.
    for query in [
        format!("SELECT ?a ?b WHERE {{ {values} {single} }}"),
        format!("SELECT ?a ?b WHERE {{ {single} {values} }}"),
    ] {
        let want = pairs(&seeds);
        let got = sorted(&e, &query);
        let candidates = e.last_spatial_stats().candidates;
        assert_eq!(got, want, "{query}");
        assert!(
            candidates * 10 < everything,
            "{query}: {candidates} candidates, {everything} unseeded"
        );
    }
    let marked = [seeds[0], seeds[1]];
    let query = format!("SELECT ?a ?b WHERE {{ ?a a ex:Marked . VALUES ?z {{ 1 }} {single} }}");
    let want = pairs(&marked);
    let got = sorted(&e, &query);
    let candidates = e.last_spatial_stats().candidates;
    assert_eq!(got, want, "{query}");
    assert!(
        candidates * 10 < everything,
        "{query}: {candidates} candidates"
    );
    // The chain in property form, seeded: against the single relation's pairs.
    let query = format!("SELECT ?a ?b ?c WHERE {{ {values} {chain} }}");
    assert_eq!(sorted(&e, &query), composed(&e, Some(&seeds), false));
    // A repeated row gives its rows twice, as without the rewrite.
    let twice = format!("VALUES ?a {{ {0} {0} {1} }}", seeds[0], seeds[1]);
    let mut want = pairs(&[seeds[0]]);
    want.extend(pairs(&[seeds[0]]));
    want.extend(pairs(&[seeds[1]]));
    want.sort();
    let query = format!("SELECT ?a ?b WHERE {{ {twice} {single} }}");
    assert_eq!(sorted(&e, &query), want, "{query}");
    // A blank node in a sibling BGP: ex:f1 has two types, so two rows per pair.
    let query = format!("SELECT ?a ?b WHERE {{ ?a a [] . {values} {single} }}");
    // ex:f1 is a Square, Marked and Twice; ex:f2 Square and Marked; ex:two a Square.
    let mut want: Vec<String> = Vec::new();
    for (seed, types) in [(seeds[0], 3), (seeds[1], 2), (seeds[2], 1)] {
        for _ in 0..types {
            want.extend(pairs(&[seed]));
        }
    }
    want.sort();
    assert_eq!(sorted(&e, &query), want, "{query}");
    assert!(!all.is_empty());
    // An asserted relation triple counts, seeded too.
    e.load(
        RdfFormat::Turtle,
        "@prefix ex: <http://example.com/> .
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .
         ex:f1 geo:sfIntersects ex:nowhere ."
            .as_bytes(),
    )
    .unwrap();
    let want = pairs(&seeds);
    assert!(want.contains(&"<http://example.com/f1> <http://example.com/nowhere>".to_owned()));
    let query = format!("SELECT ?a ?b WHERE {{ {values} {single} }}");
    assert_eq!(sorted(&e, &query), want, "{query}");
}

/// A blank node in a relation triple's own BGP (#1542) is a variable of the pattern that the
/// query does not return: rows that differ in it alone are rows of their own, as without the
/// relation's rewrite (here: the relation in a sub-select, which the rewrite plans alone).
#[test]
fn a_blank_node_beside_a_relation_triple_keeps_its_rows() {
    let e = Engine::new_tripletrail();
    e.load(
        RdfFormat::Turtle,
        format!(
            "{}\nex:f1 a ex:Marked, ex:Twice . ex:f2 a ex:Marked .\n",
            squares(120)
        )
        .as_bytes(),
    )
    .unwrap();
    for (inline, apart) in [
        (
            "SELECT * WHERE { ?a a ex:Marked ; a [] . ?a geo:sfIntersects ?b }",
            "SELECT * WHERE { ?a a ex:Marked ; a [] . { SELECT * WHERE { ?a geo:sfIntersects ?b } } }",
        ),
        (
            "SELECT ?a WHERE { ?a a _:t . ?a geo:sfIntersects ?b }",
            "SELECT ?a WHERE { ?a a _:t . { SELECT * WHERE { ?a geo:sfIntersects ?b } } }",
        ),
        (
            "SELECT (COUNT(*) AS ?n) WHERE { ?a a [] . ?a geo:sfIntersects [] }",
            "SELECT (COUNT(*) AS ?n) WHERE { ?a a [] . { SELECT ?a WHERE { ?a geo:sfIntersects ?b } } }",
        ),
    ] {
        let want = sorted(&e, apart);
        assert!(
            !want.is_empty() && want[0] != "\"0\"^^<http://www.w3.org/2001/XMLSchema#integer>",
            "{apart}"
        );
        assert_eq!(sorted(&e, inline), want, "{inline}");
    }
}
