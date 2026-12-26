//! A query written out is read back as the same query: `SERVICE` sends it to a remote endpoint
//! as text, and `why_empty` runs its probes as text.

use spargebra::SparqlParser;

#[track_caller]
fn reads_back(query: &str) {
    let read = SparqlParser::new().parse_query(query).unwrap();
    let text = read.to_string();
    let shown = &text[..text.len().min(500)];
    let again = SparqlParser::new()
        .parse_query(&text)
        .unwrap_or_else(|e| panic!("{shown}: {e}"));
    assert!(read == again, "{query:.500} was written as {shown}");
}

#[test]
fn arithmetic_keeps_its_brackets() {
    for e in [
        "(?a + ?b) * ?c",
        "?a + ?b * ?c",
        "?a - (?b - ?c)",
        "?a - ?b - ?c",
        "?a - ?b + ?c",
        "?a / (?b * ?c)",
        "?a / ?b * ?c",
        "-(?a + ?b)",
        "-?a + ?b",
        "-(-?a)",
        "+(-?a)",
        "!(!?a)",
        "!(?a + ?b)",
        "!(-?a)",
        "(?a + ?b) IN (?c - (?a - ?b), ?c)",
        "(?a || ?b) && (?c || ?a && ?b)",
        "?a || (?b || ?c)",
        "?a && (?b && ?c) || !(?a && ?b)",
        "(?a + 1 = ?b) && EXISTS { ?s ?p ?a FILTER((?a + 1) * 2 > ?b) }",
    ] {
        reads_back(&format!(
            "SELECT * {{ ?s <urn:a> ?a ; <urn:b> ?b ; <urn:c> ?c FILTER({e}) }}"
        ));
        reads_back(&format!(
            "SELECT * {{ ?s <urn:a> ?a ; <urn:b> ?b ; <urn:c> ?c BIND({e} AS ?x) }}"
        ));
    }
}

#[test]
fn unions_and_paths_keep_their_groups() {
    for p in [
        "{ ?s <urn:a> 1 } UNION { ?s <urn:a> 2 } UNION { ?s <urn:a> 3 }",
        "{ ?s <urn:a> 1 } UNION { { ?s <urn:a> 2 } UNION { ?s <urn:a> 3 } }",
        "?s (<urn:a>|<urn:b>|<urn:c>)/<urn:d>/<urn:e> ?o",
        "?s <urn:a>/(<urn:b>/<urn:c>*)*|(<urn:d>|^<urn:e>) ?o",
    ] {
        reads_back(&format!("SELECT * {{ {p} }}"));
    }
}

#[test]
fn long_chains_do_not_nest() {
    let chain =
        |item: &dyn Fn(usize) -> String, by: &str| (0..2000).map(item).collect::<Vec<_>>().join(by);
    for p in [
        format!(
            "?s ?p ?o FILTER({})",
            chain(&|i| format!("?o = {i}"), " || ")
        ),
        format!(
            "?s ?p ?o FILTER({})",
            chain(&|i| format!("?o > {i}"), " && ")
        ),
        format!(
            "?s ?p ?o FILTER({} > 0)",
            chain(&|_| "?o".to_owned(), " + ")
        ),
        format!(
            "?s ?p ?o FILTER({} > 0)",
            chain(&|_| "?o".to_owned(), " * ")
        ),
        chain(&|i| format!("{{ ?s ?p {i} }}"), " UNION "),
        format!("?s {} ?o", chain(&|i| format!("<urn:{i}>"), "/")),
        format!("?s {} ?o", chain(&|i| format!("<urn:{i}>"), "|")),
    ] {
        // The tree is as deep as the chain is long, and comparing it recurses.
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(move || reads_back(&format!("SELECT * {{ {p} }}")))
            .unwrap()
            .join()
            .unwrap();
    }
}
