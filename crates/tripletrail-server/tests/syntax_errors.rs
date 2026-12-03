//! A SPARQL syntax error names the mistake and its position, not the parser's character
//! classes (#465): over HTTP and from the command line.

use std::process::Command;
use std::time::Duration;
use tripletrail::Engine;
use tripletrail_server::{Options, Server};

fn start() -> String {
    let server = Server::bind(
        "127.0.0.1:0",
        [("ds".to_string(), Engine::new().unwrap())],
        Options {
            timeout: Some(Duration::from_secs(30)),
            threads: 2,
            cors: false,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// The status and body of a request that fails.
fn refused(r: Result<ureq::Response, ureq::Error>) -> (u16, String) {
    match r {
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap()),
        Ok(r) => panic!("answered {}", r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

fn readable(message: &str) {
    for internal in ["[_]", "['", "\\u{", "Prefix not found"] {
        assert!(!message.contains(internal), "{message}");
    }
}

#[test]
fn query_errors_say_what_is_wrong() {
    let base = start();
    let cases = [
        (
            "SELECT ?x WHERE { ?x foo:bar ?o }",
            "error at 1:22: unknown prefix foo: in foo:bar; declare it with PREFIX foo: <…>",
        ),
        (
            "SELECT ?x WHERE { ?x ?p }",
            "error at 1:25: the triple pattern ?x ?p needs an object after ?p",
        ),
        (
            "SELEC ?x WHERE { ?x ?p ?o }",
            "error at 1:1: unknown keyword SELEC; a query starts with SELECT, CONSTRUCT, ASK or \
             DESCRIBE",
        ),
        (
            "SELECT ?x WHERE { ?x ?p \"abc }",
            "error at 1:25: string not closed: add its closing \"",
        ),
        (
            "SELECT ?x WHERE { ?x <http://example.com/p ?o }",
            "error at 1:22: IRI not closed: add its closing >",
        ),
        (
            "SELECT ?x WHERE { ?x ?p ?o } LIMT 5",
            "error at 1:30: unknown keyword LIMT",
        ),
        (
            "SELECT ?x WHERE { ?x ?p ?o ",
            "error at 1:28: { at 1:17 is not closed: add }",
        ),
        (
            "SELECT (COUNT(?x) ?n) WHERE { ?x ?p ?o }",
            "error at 1:19: unexpected ?n; expected AS, IN, NOT or an operator",
        ),
        (
            "SELECT ?x WHERE { ?x ?p ?o } ORDER ?x",
            "error at 1:36: unexpected ?x; expected BY",
        ),
        (
            "SELECT ?x WHERE { ?x ?p ?o FILTER(?o > ) }",
            "error at 1:40: unexpected )",
        ),
        (
            "INSERT DATA { <http://example.com/a> <http://example.com/b> <http://example.com/c> }",
            "error at 1:1: INSERT starts an update, not a query; send it as an update",
        ),
    ];
    for (query, message) in cases {
        let (status, body) = refused(
            ureq::get(&format!("{base}/ds/query"))
                .query("query", query)
                .call(),
        );
        assert_eq!(status, 400, "{query}: {body}");
        assert!(body.contains(message), "{query}\n  {body}");
        readable(&body);
    }
}

#[test]
fn a_prefix_declared_in_the_query_is_not_unknown() {
    let base = start();
    let (_, body) = refused(
        ureq::get(&format!("{base}/ds/query"))
            .query(
                "query",
                "PREFIX ex: <http://example.com/>\nSELECT ?x WHERE {\n  ?x ex:p ex:o .\n  ?x ex:q \
                 }",
            )
            .call(),
    );
    assert!(
        body.contains("error at 4:11: the triple pattern ?x ex:q needs an object after ex:q"),
        "{body}"
    );
}

#[test]
fn update_errors_say_what_is_wrong() {
    let base = start();
    for (update, message) in [
        (
            "INSERT DATA { ex:a <http://example.com/b> <http://example.com/c> }",
            "error at 1:15: unknown prefix ex: in ex:a; declare it with PREFIX ex: <…>",
        ),
        (
            "INSRT DATA { <http://example.com/a> <http://example.com/b> <http://example.com/c> }",
            "error at 1:1: unknown keyword INSRT; an update starts with INSERT, DELETE",
        ),
        (
            "SELECT * WHERE { ?s ?p ?o }",
            "error at 1:1: SELECT starts a query, not an update; send it as a query",
        ),
    ] {
        let (status, body) = refused(
            ureq::post(&format!("{base}/ds/update"))
                .set("Content-Type", "application/sparql-update")
                .send_string(update),
        );
        assert_eq!(status, 400, "{update}: {body}");
        assert!(body.contains(message), "{update}\n  {body}");
        readable(&body);
    }
}

#[test]
fn the_command_line_says_what_is_wrong() {
    let dir = tripletrail_testdir::tempdir("syntax-errors-cli");
    std::fs::write(
        dir.join("a.ttl"),
        "<http://example.com/a> <http://example.com/b> 1 .\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .current_dir(&dir)
        .args([
            "query",
            "--data",
            "a.ttl",
            "--query",
            "SELECT ?x WHERE { ?x foo:bar ?o }",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(
            "error at 1:22: unknown prefix foo: in foo:bar; declare it with PREFIX foo: <…>"
        ),
        "{stderr}"
    );
    readable(&stderr);
}
