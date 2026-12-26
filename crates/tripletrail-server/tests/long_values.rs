//! A query that asks for a very long value gets an answer, and the server goes on.

use tripletrail::Engine;
use tripletrail_server::{Options, Server};

fn query(base: &str, query: &str, memory: &str) -> (u16, String) {
    let sent = ureq::post(&format!("{base}/ds/query"))
        .set("Accept", "text/csv")
        .send_form(&[("query", query), ("query-memory", memory)]);
    match sent {
        Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
        Err(e) => panic!("no answer: {e}"),
    }
}

#[test]
fn a_very_long_value_is_refused_and_the_server_goes_on() {
    let server = Server::bind(
        "127.0.0.1:0",
        [("ds".to_owned(), Engine::new().unwrap())],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();

    for pad in ["leftPad", "rightPad"] {
        let (status, message) = query(
            &base,
            &format!(
                "SELECT (STRLEN(<http://w3id.org/tripletrail/fn#{pad}>('a', {})) AS ?r) {{}}",
                i64::MAX
            ),
            "64MB",
        );
        assert_eq!(status, 400, "{message}");
        assert!(message.contains("longer than the limit of"), "{message}");
    }
    let steps: String = (0..32)
        .map(|i| format!("BIND(CONCAT(?x{i}, ?x{i}) AS ?x{}) ", i + 1))
        .collect();
    let (status, message) = query(
        &base,
        &format!("SELECT (STRLEN(?x32) AS ?r) {{ BIND('aaaaaaaaaaaaaaaa' AS ?x0) {steps} }}"),
        "32MB",
    );
    assert!(matches!(status, 400 | 503), "{status} {message}");
    assert!(message.contains("limit of"), "{message}");

    let (status, answer) = query(&base, "SELECT (1 + 1 AS ?r) {}", "32MB");
    assert_eq!((status, answer.trim_end()), (200, "r\r\n2"));
}
