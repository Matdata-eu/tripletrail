//! JSON-LD that names a remote context is refused with a message that names the context and
//! the way out (#1768): over HTTP and from the command line. Nothing is fetched or written.

use std::process::Command;
use tripletrail::Engine;
use tripletrail_server::{Options, Server};

const REMOTE: &str =
    r#"{"@context": "https://context.invalid/c", "@id": "urn:x", "name": "remote context"}"#;
const INLINE: &str = r#"{"@context": {"name": "urn:name"}, "@id": "urn:x", "name": "inline"}"#;

fn clear(message: &str) {
    for part in [
        "https://context.invalid/c",
        "TripleTrail does not fetch remote JSON-LD contexts",
        "Put the context in the file, or convert the file to Turtle or N-Triples first",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
}

#[test]
fn an_upload_names_the_remote_context_and_the_way_out() {
    let engine = Engine::new_tripletrail();
    let server = Server::bind(
        "127.0.0.1:0",
        [("ds".to_string(), engine)],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let root = format!("http://{}", server.address());
    let base = format!("{root}/ds");
    server.spawn();
    // Past the size that is loaded in one transaction, too.
    let large = format!(
        r#"{{"@context": "https://context.invalid/c", "@id": "urn:x", "name": "{}"}}"#,
        "n".repeat(20 << 20)
    );
    let send = |url: &str, body: &str| {
        ureq::post(url)
            .set("Content-Type", "application/ld+json")
            .send_string(body)
            .map_err(Box::new)
    };
    // The Graph Store Protocol (a graph, the dataset) and RDF4J's statements.
    for url in [
        format!("{base}/data?graph=urn:g"),
        format!("{base}/data"),
        format!("{root}/repositories/ds/statements"),
    ] {
        for body in [REMOTE, &large] {
            match send(&url, body).map_err(|e| *e) {
                Err(ureq::Error::Status(400, r)) => clear(&r.into_string().unwrap()),
                other => panic!("{url}: {other:?}"),
            }
        }
    }
    let count = || {
        ureq::get(&format!("{base}/data?default"))
            .set("Accept", "application/n-triples")
            .call()
            .unwrap()
            .into_string()
            .unwrap()
    };
    assert_eq!(count(), "");
    // A context in the document is read.
    send(&format!("{base}/data?default"), INLINE).unwrap();
    assert_eq!(count(), "<urn:x> <urn:name> \"inline\" .\n");
}

#[test]
fn the_command_line_names_the_remote_context_and_the_way_out() {
    let dir = tripletrail_testdir::tempdir("json-ld-context");
    std::fs::write(dir.path().join("remote.jsonld"), REMOTE).unwrap();
    for args in [
        &["convert", "remote.jsonld", "--to", "ttl"][..],
        &["load", "--location", "db", "remote.jsonld"],
        &[
            "query",
            "--store",
            "oxigraph",
            "--data",
            "remote.jsonld",
            "--query",
            "ASK {}",
        ],
        &["query", "--data", "remote.jsonld", "--query", "ASK {}"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("remote.jsonld: "), "{stderr}");
        clear(&stderr);
    }
}
