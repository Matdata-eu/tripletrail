//! RDF bodies that nest deep, or that take far more memory or time to read than their size says:
//! refused with a message, within the limits of the request, and the server goes on.

use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail_server::{Options, Server};

fn serve() -> String {
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("ds".to_owned(), Engine::new_tripletrail())],
        Options {
            threads: 4,
            ..Options::default()
        },
    )
    .unwrap();
    tripletrail::set_query_memory(200 << 20);
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// Sends `body`; the status and the text of the answer.
fn send(method: &str, url: &str, media: &str, body: &str) -> (u16, String) {
    match ureq::request(method, url)
        .set("Content-Type", media)
        .send_string(body)
    {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap()),
        Err(e) => panic!("{method} {url}: no answer: {e}"),
    }
}

/// The most memory this process has had, in MiB.
#[cfg(target_os = "linux")]
fn peak() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM")).unwrap();
    line.split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<usize>()
        .unwrap()
        / 1024
}
#[cfg(not(target_os = "linux"))]
fn peak() -> usize {
    0
}

/// How much higher the peak is than `before`. The kernel's figure may go down by a page or two.
fn more_than(before: usize) -> usize {
    peak().saturating_sub(before)
}

fn nested(open: &str, middle: &str, close: &str, levels: usize) -> String {
    format!("{}{middle}{}", open.repeat(levels), close.repeat(levels))
}

const RDF_XML: &str = "application/rdf+xml";
const JSON_LD: &str = "application/ld+json";

fn rdf_xml(levels: usize) -> String {
    let nodes = nested("<e:A><e:p>", "", "</e:p></e:A>", levels);
    format!(
        "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" \
         xmlns:e=\"http://e/\">{nodes}</rdf:RDF>"
    )
}

/// One test, as they all look at the memory of this process.
#[test]
fn bodies_that_nest_deep_or_grow_are_refused() {
    let base = serve();
    let places = [
        ("POST", format!("{base}/ds/shacl")),
        ("POST", format!("{base}/ds/data?default")),
        ("PUT", format!("{base}/ds/data?graph=urn:g")),
        (
            "POST",
            format!("{base}/rdf4j-server/repositories/ds/statements"),
        ),
    ];

    // Ordinary nesting is read.
    for (method, url) in &places {
        let body = nested("{\"urn:p\":", "1", "}", 60);
        let (code, text) = send(method, url, JSON_LD, &body);
        assert!(code < 300, "{url}: {code} {text}");
        let (code, text) = send(method, url, RDF_XML, &rdf_xml(200));
        assert!(code < 300, "{url}: {code} {text}");
    }

    let before = peak();
    let started = Instant::now();
    for (method, url) in &places {
        for (media, body, says) in [
            (JSON_LD, nested("{\"urn:p\":", "1", "}", 60_000), "128"),
            (JSON_LD, nested("[", "1", "]", 60_000), "128"),
            (
                JSON_LD,
                nested("{\"@context\":{},\"urn:p\":", "1", "}", 60_000),
                "128",
            ),
            (RDF_XML, rdf_xml(30_000), "1024"),
        ] {
            let (code, text) = send(method, url, media, &body);
            assert_eq!(code, 400, "{url}: {text}");
            assert!(text.contains(says), "{url}: {text}");
        }
    }
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(more_than(before) < 100, "{} MiB more", more_than(before));

    // A long list at the deepest level allowed is not kept once for each level.
    let list = format!("[{}1]", "1,".repeat(100_000));
    let body = nested("{\"urn:p\":", &list, "}", 120);
    let before = peak();
    let (code, text) = send("POST", &places[1].1, JSON_LD, &body);
    assert!(code < 300, "{text}");
    assert!(more_than(before) < 200, "{} MiB more", more_than(before));

    // The shapes graph of a request counts against the query memory.
    let before = peak();
    let body = (0..400_000).fold(String::new(), |body, n| {
        body + &format!("<urn:s> <urn:p> {n} .\n")
    });
    let (code, text) = send("POST", &places[0].1, "text/turtle", &body);
    assert_eq!(code, 503, "{text}");
    assert!(text.contains("memory"), "{text}");
    assert!(more_than(before) < 400, "{} MiB more", more_than(before));
    for (method, url) in &places {
        for value in [
            nested("(", "1", ")", 400_000),
            nested("[<urn:p> ", "1", "]", 400_000),
        ] {
            let body = format!("<urn:s> <urn:p> {value} .");
            let before = peak();
            let (code, text) = send(method, url, "text/turtle", &body);
            assert!(more_than(before) < 300, "{} MiB more", more_than(before));
            // The one for shapes may run into the query memory first.
            assert!(matches!(code, 400 | 503), "{url}: {code} {text}");
            assert!(text.contains("65536") || text.contains("memory"), "{text}");
        }
        for value in [
            nested("(", "1", ")", 400_000),
            nested("[<urn:p> ", "1", "]", 400_000),
            nested("{<urn:s> <urn:p> ", "1", "}", 400_000),
        ] {
            let body = format!("<urn:s> <urn:p> {value} .");
            let before = peak();
            let (code, text) = send(method, url, "text/n3", &body);
            assert!(more_than(before) < 300, "{} MiB more", more_than(before));
            assert!(
                code == 400 && text.contains("65536"),
                "{url}: {code} {text}"
            );
        }
    }

    // Each node copies the context: the timeout ends it, though the document is one step.
    let terms: Vec<_> = (0..5_000)
        .map(|n| format!("\"t{n}\":\"urn:t{n}\""))
        .collect();
    let nodes: Vec<_> = (0..20_000)
        .map(|n| format!("{{\"@context\":{{\"u\":\"urn:u\"}},\"u\":{n}}}"))
        .collect();
    let body = format!(
        "{{\"@context\":{{{}}},\"@graph\":[{}]}}",
        terms.join(","),
        nodes.join(",")
    );
    let started = Instant::now();
    let url = format!("{base}/ds/shacl?timeout=1");
    let (code, text) = send("POST", &url, JSON_LD, &body);
    assert_eq!(code, 503, "{text}");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );

    let (code, _) = send(
        "POST",
        &format!("{base}/ds/query"),
        "application/sparql-query",
        "ASK {}",
    );
    assert_eq!(code, 200);
}
