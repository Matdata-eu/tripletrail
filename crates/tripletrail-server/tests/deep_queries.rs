//! Deeply nested or very long queries (#483): those within the limits of
//! `tripletrail::complexity` answer, on the server's query threads, where they used to abort the
//! whole process with a stack overflow; larger ones get a 400, and the server stays up.

use tripletrail::Engine;
use tripletrail_server::{Options, Server};

fn post(base: &str, path: &str, kind: &str, body: &str) -> (u16, String) {
    match ureq::post(&format!("{base}{path}"))
        .set("Content-Type", kind)
        .send_string(body)
    {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

/// Queries of each shape that used to overflow a 2 MB stack, `n` levels or parts long.
fn shapes(n: usize) -> Vec<(&'static str, String)> {
    let p = "PREFIX : <urn:> ";
    let list =
        |item: &dyn Fn(usize) -> String, sep: &str| (0..n).map(item).collect::<Vec<_>>().join(sep);
    vec![
        (
            "not",
            format!(
                "{p}SELECT * {{ ?s :x ?o FILTER({}true{}) }}",
                "!(".repeat(n),
                ")".repeat(n)
            ),
        ),
        (
            "groups",
            format!(
                "{p}SELECT * {{ {}?s :x ?o{} }}",
                "{ ".repeat(n),
                " }".repeat(n)
            ),
        ),
        (
            "subqueries",
            format!(
                "{p}SELECT * {{ {}?s :x ?o{} }}",
                // Two brackets a level.
                "{ SELECT * { ".repeat(n / 2),
                " } }".repeat(n / 2)
            ),
        ),
        (
            "triples",
            format!(
                "{p}SELECT * {{ {} }}",
                list(&|i| format!("?s :p{i} ?o{i} ."), " ")
            ),
        ),
        (
            // Each pattern shares a variable with the next: planned as a chain of lookups,
            // whose types were inferred again at every level (#509).
            "chain",
            format!(
                "{p}SELECT * {{ {} }}",
                list(&|i| format!("?x{i} :p ?x{} .", i + 1), " ")
            ),
        ),
        (
            "unions",
            format!(
                "{p}SELECT * {{ {} }}",
                list(&|i| format!("{{ ?s :x {i} }}"), " UNION ")
            ),
        ),
        (
            "exists",
            format!(
                "{p}SELECT * {{ ?s :x ?o {} }}",
                list(&|i| format!("FILTER EXISTS {{ ?s :y {i} }}"), " ")
            ),
        ),
        (
            "or",
            format!(
                "{p}SELECT * {{ ?s :x ?o FILTER({}) }}",
                list(&|i| format!("?o = {i}"), " || ")
            ),
        ),
        (
            "path",
            format!(
                "{p}SELECT * {{ ?s {} ?o }}",
                list(&|i| format!(":p{i}"), "/")
            ),
        ),
    ]
}

#[test]
fn deep_and_long_queries_answer_or_are_refused_without_a_crash() {
    let server = Server::bind(
        "127.0.0.1:0",
        [("ds".to_owned(), Engine::new().unwrap())],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    post(
        &base,
        "/ds/update",
        "application/sparql-update",
        "INSERT DATA { <urn:a> <urn:x> 1 }",
    );
    let query = "application/sparql-query";

    // Within the limits: each answers 200; on a 2 MB stack each aborted the process (900
    // levels deep, or 2,000 parts long).
    for (name, q) in shapes(900) {
        let (code, body) = post(&base, "/ds/query", query, &q);
        assert_eq!(code, 200, "{name}: {body}");
    }
    for (name, q) in shapes(2000).into_iter().skip(3) {
        let (code, body) = post(&base, "/ds/query", query, &q);
        assert_eq!(code, 200, "{name}: {body}");
        // It writes its queries out and reads them again, one for each part of the others.
        if name == "or" {
            let (code, body) = post(&base, "/ds/why-empty", query, &q);
            assert_eq!(code, 200, "{name} on why-empty: {body}");
        }
    }

    // Over the limits: a 400 that says why.
    for (name, q) in shapes(1500).into_iter().take(3) {
        let (code, body) = post(&base, "/ds/query", query, &q);
        assert_eq!(code, 400, "{name}: {body}");
        assert!(body.contains("levels deep"), "{name}: {body}");
    }
    for (name, q) in shapes(12_000).into_iter().skip(3) {
        let (code, body) = post(&base, "/ds/query", query, &q);
        assert_eq!(code, 400, "{name}: {body}");
        assert!(body.contains("too large"), "{name}: {body}");
    }
    let n = 1500;
    let update = format!(
        "DELETE {{ ?s <urn:x> ?o }} WHERE {{ ?s <urn:x> ?o FILTER({}true{}) }}",
        "(".repeat(n),
        ")".repeat(n)
    );
    let (code, body) = post(&base, "/ds/update", "application/sparql-update", &update);
    assert_eq!(code, 400, "{body}");

    // Long enough to time out, with the default settings (lookup joins on): the query ends
    // with the timeout, where planning and building the evaluator walked the whole chain
    // again at every step (#509: chains of 8,000 ran for minutes).
    for (name, pattern) in [("chain", "?x{i} :p ?x{j} ."), ("star", "?s :p ?x{i} .")] {
        let q = format!(
            "PREFIX : <urn:> ASK {{ {} }}",
            (0..8000)
                .map(|i| pattern
                    .replace("{i}", &i.to_string())
                    .replace("{j}", &(i + 1).to_string()))
                .collect::<Vec<_>>()
                .join(" ")
        );
        let start = std::time::Instant::now();
        let (code, body) = post(&base, "/ds/query?timeout=2", query, &q);
        let took = start.elapsed();
        assert!(code == 200 || code == 503, "{name}: {code} {body}");
        assert!(took.as_secs() < 10, "{name}: {took:?}");
    }

    // The server is still up and the data unchanged.
    let (code, body) = post(&base, "/ds/query", query, "ASK { <urn:a> <urn:x> 1 }");
    assert_eq!(code, 200);
    assert!(body.contains("true"), "{body}");
}

/// The limits hold wherever a query, or a part of one, is read from a request or from the data.
#[test]
fn every_path_that_reads_a_query_refuses_a_deep_or_long_one() {
    let server = Server::bind(
        "127.0.0.1:0",
        [("ds".to_owned(), Engine::new_tripletrail())],
        Options {
            threads: 2,
            mcp: true,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let query = "application/sparql-query";
    let data = "INSERT DATA { <urn:a> <urn:x> 1 }";
    post(&base, "/ds/update", "application/sparql-update", data);
    let (code, upload) = post(&base, "/ds/import?name=a.csv", "text/csv", "id,x\n1,2\n");
    assert_eq!(code, 201, "{upload}");
    let upload: serde_json::Value = serde_json::from_str(&upload).unwrap();
    let preview = format!("/ds/import/{}/preview", upload["id"].as_str().unwrap());
    let quoted = |text: &str| serde_json::Value::from(text).to_string();
    let route = |parameters: &str, edges: &str| {
        format!(
            "PREFIX pgr: <http://w3id.org/tripletrail/pgr#> \
             PREFIX tt: <http://w3id.org/tripletrail/fn#> \
             SELECT * {{ SERVICE <http://w3id.org/tripletrail/pgr> {{ [] tt:function pgr:pgr_dijkstra ; pgr:start_vid <urn:a> ; \
             pgr:end_vid <urn:a> ; {parameters} . {edges} }} }}"
        )
    };

    let n = 300_000;
    for (name, filter) in [
        ("nested", format!("{}1{}", "(".repeat(n), ")".repeat(n))),
        ("signs", format!("{}1", "!".repeat(n))),
        ("sum", format!("1{}", "+1".repeat(n))),
        ("or", format!("1{}", "||1".repeat(n))),
    ] {
        let pattern = format!("{{ ?s ?p ?o FILTER({filter}) }}");
        let select = format!("SELECT * {pattern}");
        let shapes = format!(
            "@prefix sh: <http://www.w3.org/ns/shacl#> . <urn:S> a sh:NodeShape ; \
             sh:targetSubjectsOf <urn:x> ; sh:sparql [ sh:select {} ] .",
            quoted(&select.replace("?s", "$this"))
        );
        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "sparql_query", "arguments": { "query": select } },
        });
        let network = format!(
            "INSERT DATA {{ <urn:{name}> <http://w3id.org/tripletrail/fn#edgeQuery> {} }}",
            quoted(&select)
        );
        let (code, body) = post(&base, "/ds/update", "application/sparql-update", &network);
        assert!(code < 300, "{name}: {code} {body}");
        let edges = "{ SELECT ?id ?source ?target ?cost { ?id <urn:x> ?cost \
                     BIND(?id AS ?source) BIND(?id AS ?target) } }";
        for (path, kind, body) in [
            ("/ds/query", query, select.clone()),
            ("/ds/explain", query, select.clone()),
            ("/ds/why-empty", query, select.clone()),
            ("/repositories/ds", query, select.clone()),
            (
                "/ds/update",
                "application/sparql-update",
                format!("DELETE {{ ?s ?p ?o }} WHERE {pattern}"),
            ),
            ("/ds/mcp", "application/json", call.to_string()),
            ("/ds/shacl", "text/turtle", shapes),
            (
                &preview,
                query,
                format!("CONSTRUCT {{ ?s ?p ?o }} {pattern}"),
            ),
            (
                "/ds/query",
                query,
                route(&format!("tt:network <urn:{name}>"), ""),
            ),
            (
                "/ds/query",
                query,
                route(&format!("tt:constraint {}", quoted(&filter)), edges),
            ),
        ] {
            let what = format!("{name} on {path}: {}", &body[..body.len().min(300)]);
            let (code, answer) = post(&base, path, kind, &body);
            assert!(
                code >= 400 || (path == "/ds/mcp" && code == 200),
                "{what}: {code} {answer}"
            );
            // Also for a query that is stored: the fault is in what was asked for.
            assert!(code < 500, "{what}: {code} {answer}");
            assert!(
                answer.contains("levels deep") || answer.contains("the query is too large"),
                "{what}: {code} {answer}"
            );
        }
    }

    // So is one that is no query at all, and the answer names the network.
    let broken = "INSERT DATA { <urn:broken> <http://w3id.org/tripletrail/fn#edgeQuery> \
                  \"SELECT * { ?s ?p }\" }";
    let (code, body) = post(&base, "/ds/update", "application/sparql-update", broken);
    assert!(code < 300, "{code} {body}");
    let (code, answer) = post(
        &base,
        "/ds/query",
        query,
        &route("tt:network <urn:broken>", ""),
    );
    assert_eq!(code, 400, "{answer}");
    assert!(
        answer.contains("tt:edgeQuery of <urn:broken> cannot be read"),
        "{answer}"
    );
}

/// One triple whose object is a triple term nested `depth` levels deep, in each RDF format
/// that has triple terms, with its media type.
fn nested_triple_terms(depth: usize) -> Vec<(&'static str, String)> {
    let term = format!(
        "{}<urn:o>{}",
        "<<( <urn:s> <urn:p> ".repeat(depth),
        " )>>".repeat(depth)
    );
    let xml = format!(
        r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:ex="urn:ex:" rdf:version="1.2"><rdf:Description rdf:about="urn:s">{}<ex:p rdf:resource="urn:o"/>{}</rdf:Description></rdf:RDF>"#,
        r#"<ex:p rdf:parseType="Triple"><rdf:Description rdf:about="urn:s">"#.repeat(depth),
        "</rdf:Description></ex:p>".repeat(depth)
    );
    vec![
        (
            "application/n-triples",
            format!("<urn:s> <urn:p> {term} .\n"),
        ),
        (
            "application/n-quads",
            format!("<urn:s> <urn:p> {term} <urn:g> .\n"),
        ),
        ("text/turtle", format!("<urn:s> <urn:p> {term} .\n")),
        (
            "application/trig",
            format!("<urn:g> {{ <urn:s> <urn:p> {term} }}\n"),
        ),
        ("application/rdf+xml", xml),
    ]
}

/// Uploads with triple terms nested deeper than 128 levels get a 400 (they used to overflow
/// the stack and abort the process); 128 levels still load.
#[test]
fn deeply_nested_triple_terms_in_uploads_are_refused_without_a_crash() {
    let server = Server::bind(
        "127.0.0.1:0",
        [("ds".to_owned(), Engine::new().unwrap())],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();

    for (kind, body) in nested_triple_terms(20_000) {
        let (code, answer) = post(&base, "/ds/data?graph=urn:deep", kind, &body);
        assert_eq!(code, 400, "{kind}: {answer}");
        assert!(answer.contains("nested triple terms"), "{kind}: {answer}");
    }
    for (kind, body) in nested_triple_terms(129) {
        let (code, answer) = post(&base, "/ds/data?graph=urn:deep", kind, &body);
        assert_eq!(code, 400, "{kind}: {answer}");
    }
    for (kind, body) in nested_triple_terms(128) {
        let (code, answer) = post(&base, "/ds/data?graph=urn:ok", kind, &body);
        assert!(
            code == 200 || code == 201 || code == 204,
            "{kind}: {code} {answer}"
        );
    }

    // The server is still up, and only the 128-level uploads were stored.
    let (code, body) = post(
        &base,
        "/ds/query",
        "application/sparql-query",
        "SELECT (COUNT(*) AS ?n) { GRAPH <urn:deep> { ?s ?p ?o } }",
    );
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("\"0\""), "{body}");
}
