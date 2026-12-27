//! Reasoning on request keeps to the query memory (enterprise #314). In a test program of its
//! own, as the limit is the whole process's.

use serde_json::{Value, json};
use std::fmt::Write as _;
use tripletrail_server::{Options, Server, WorkspaceOptions};

/// Classes, each a sub class of the next: half the square of their number is inferred.
fn chain(classes: usize) -> String {
    (0..classes).fold(String::new(), |mut out, i| {
        writeln!(
            out,
            "<http://e/C{i}> <http://www.w3.org/2000/01/rdf-schema#subClassOf> <http://e/C{}> .",
            i + 1
        )
        .unwrap();
        out
    })
}

fn answer(r: Result<ureq::Response, ureq::Error>) -> (u16, String) {
    match r {
        Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn reasoning_on_a_workspace_keeps_to_the_query_memory() {
    tripletrail::set_query_memory(20_000_000);
    let dir = tripletrail_testdir::tempdir("reasoning-memory");
    let server = Server::bind(
        "127.0.0.1:0",
        Vec::new(),
        Options {
            threads: 2,
            workspaces: WorkspaceOptions {
                dir: Some(dir.to_path_buf()),
                ..WorkspaceOptions::default()
            },
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let workspace = |files: Value| -> String {
        let r = ureq::post(&format!("{base}/$/workspaces"))
            .set("Content-Type", "application/json")
            .send_string(&json!({ "files": files }).to_string());
        let v: Value = serde_json::from_str(&answer(r).1).unwrap();
        format!("{base}/$/workspaces/{}", v["id"].as_str().unwrap())
    };

    // 180,000 triples: more than the memory is for.
    let long = workspace(json!({
        "data/d.nt": chain(600),
        "pipeline.yaml": "steps:\n  - load: data/d.nt\n  - reason: rdfs\n",
    }));
    for regime in ["rdfs", "owl-rl"] {
        let (status, body) = answer(ureq::post(&format!("{long}/reason?regime={regime}")).call());
        assert_eq!(status, 503, "{regime}: {body}");
        assert!(body.contains("more memory than its limit"), "{body}");
    }
    let (status, body) = answer(ureq::post(&format!("{long}/pipeline")).call());
    assert_eq!(status, 200, "{body}");
    assert!(
        body.contains("would infer more than 66666 triples"),
        "{body}"
    );

    // 45,000 triples: within it. As JSON, as many are listed as there is memory for.
    let short = workspace(json!({ "data/d.nt": chain(300) }));
    let (status, body) = answer(ureq::post(&format!("{short}/reason?limit=1000000")).call());
    assert_eq!(status, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["count"], 44_850);
    assert_eq!(v["triples"].as_array().unwrap().len(), 5_000);
    assert_eq!(v["truncated"], true);
    let (status, body) = answer(
        ureq::post(&format!("{short}/reason"))
            .set("Accept", "application/n-triples")
            .call(),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body.lines().count(), 44_850);
}
