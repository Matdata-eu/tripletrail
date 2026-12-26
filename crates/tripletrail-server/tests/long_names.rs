//! Names that a prefix, a base address or a context makes long are written out for each term:
//! a text in which they take too much is refused with a message that says so, before they do.

use std::fmt::Write as _;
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

/// `n` items made of their number.
fn many(n: usize, item: impl Fn(usize) -> String) -> String {
    (0..n).fold(String::new(), |mut all, i| {
        write!(all, "{}", item(i)).unwrap();
        all
    })
}

const SPARQL: &str = "application/sparql-query";
const UPDATE: &str = "application/sparql-update";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// Texts with `n` names each, made long by an address of `long` characters.
fn queries(long: usize, n: usize) -> Vec<String> {
    let long = format!("http://e/{}/", "a".repeat(long));
    let names = many(n, |i| format!(" p:n{i}"));
    vec![
        format!("PREFIX p: <{long}> ASK {{ VALUES ?x {{{names} }} }}"),
        format!(
            "PREFIX p: <{long}> ASK {{ ?s ?p ?x FILTER(?x IN (p:a{})) }}",
            many(n, |i| format!(",p:n{i}"))
        ),
        format!(
            "BASE <{long}> ASK {{ VALUES ?x {{{}}} }}",
            many(n, |i| format!("<n{i}>"))
        ),
        format!(
            "PREFIX p: <{long}> ASK {{ VALUES ?x {{{}}} }}",
            many(n, |_| "'1'^^p:t ".to_owned())
        ),
        format!(
            "ASK {{ <{long}> <{long}> 0{} }}",
            many(n, |i| format!(",{i}"))
        ),
        format!(
            "ASK {{ ?s (<{long}>|<urn:b>)* 0{} }}",
            many(n, |i| format!(",{i}"))
        ),
        format!(
            "BASE <{long}> {} ASK {{}}",
            many(n, |i| format!("PREFIX p{i}: <n{i}> "))
        ),
    ]
}

fn updates(long: usize, n: usize) -> Vec<String> {
    let long = format!("http://e/{}/", "a".repeat(long));
    let names = many(n, |i| format!("p:n{i} <urn:p> 1 . "));
    let short = many(n, |i| format!("<urn:n{i}> <urn:p> 1 . "));
    vec![
        format!("PREFIX p: <{long}> INSERT DATA {{ {names} }}"),
        format!(
            "BASE <{long}> INSERT DATA {{ {} }}",
            many(n, |i| format!("<n{i}> <urn:p> 1 . "))
        ),
        format!(
            "PREFIX p: <{long}> INSERT DATA {{ {} }}",
            many(n, |i| format!("<urn:n{i}> <urn:p> '1'^^p:t . "))
        ),
        format!("INSERT DATA {{ GRAPH <{long}> {{ {short} }} }}"),
        format!("WITH <{long}> DELETE {{ {short} }} WHERE {{}}"),
        format!("WITH <{long}> INSERT {{ {short} }} WHERE {{}}"),
        // Another base address than the first one goes into each call.
        format!(
            "BASE <http://e/> CLEAR DEFAULT ; BASE <{long}> INSERT {{ ?s <urn:p> 1 }} WHERE {{ {} }}",
            many(n, |i| format!("BIND(IRI('n{i}') AS ?s{i}) "))
        ),
    ]
}

/// Places of the test that read a format: all, those that read quads, and the Graph Store only.
const ALL: &[usize] = &[0, 1, 2, 3];
const QUADS: &[usize] = &[2, 3];
const STORE: &[usize] = &[2];

/// The media type, the places that read it, and the document.
fn documents(long: usize, n: usize) -> Vec<(&'static str, &'static [usize], String)> {
    let long = format!("http://e/{}/", "a".repeat(long));
    let xml = |attributes: &str, inside: String| {
        format!(
            "<rdf:RDF xmlns:rdf=\"{RDF}\" xmlns:e=\"http://e/\" {attributes}>{inside}</rdf:RDF>"
        )
    };
    let ttl = "text/turtle";
    let trig = "application/trig";
    let rdf_xml = "application/rdf+xml";
    let json = "application/ld+json";
    let node = "<rdf:Description rdf:about=\"urn:a\">";
    vec![
        (
            ttl,
            ALL,
            format!(
                "@prefix p: <{long}> . {}",
                many(n, |i| format!("p:n{i} <urn:p> 1 . "))
            ),
        ),
        (
            ttl,
            ALL,
            format!(
                "@base <{long}> . {}",
                many(n, |i| format!("<n{i}> <urn:p> 1 . "))
            ),
        ),
        (
            ttl,
            ALL,
            format!(
                "@prefix p: <{long}> . {}",
                many(n, |i| format!("<urn:n{i}> <urn:p> '1'^^p:t . "))
            ),
        ),
        (
            ttl,
            ALL,
            format!("<{long}> <{long}> 0{} .", many(n, |i| format!(",{i}"))),
        ),
        (
            ttl,
            ALL,
            format!(
                "@prefix p: <{long}> . [] {} p:p 1 {}.",
                many(n, |_| "p:p [".to_owned()),
                "]".repeat(n)
            ),
        ),
        (
            ttl,
            ALL,
            format!(
                "@base <{long}> . {}",
                many(n, |i| format!("@prefix p{i}: <n{i}> . "))
            ),
        ),
        (
            trig,
            QUADS,
            format!(
                "<{long}> {{ {} }}",
                many(n, |i| format!("<urn:n{i}> <urn:p> 1 . "))
            ),
        ),
        (
            rdf_xml,
            ALL,
            xml(
                &format!("xmlns:p=\"{long}\""),
                format!(
                    "{node}{}</rdf:Description>",
                    many(n, |i| format!("<p:n{i}/>"))
                ),
            ),
        ),
        (
            rdf_xml,
            ALL,
            xml(
                &format!("xmlns:p=\"{long}\""),
                format!(
                    "<rdf:Description rdf:about=\"urn:a\" {}/>",
                    many(n.min(2_000), |i| format!(" p:n{i}=\"\""))
                ),
            ),
        ),
        (
            rdf_xml,
            ALL,
            xml(
                &format!("xml:base=\"{long}\""),
                many(n, |i| format!("<e:C rdf:about=\"n{i}\"/>")),
            ),
        ),
        (
            rdf_xml,
            ALL,
            format!(
                "<!DOCTYPE rdf:RDF [<!ENTITY l \"{long}\">]>{}",
                xml(
                    "",
                    format!("{node}<e:p>{}</e:p></rdf:Description>", "&l;".repeat(n))
                )
            ),
        ),
        (
            rdf_xml,
            ALL,
            format!(
                "<!DOCTYPE rdf:RDF [<!ENTITY l \"{long}\">]>{}",
                xml(
                    "",
                    format!("<rdf:Description e:p=\"{}\"/>", "&l;".repeat(n))
                )
            ),
        ),
        (
            rdf_xml,
            ALL,
            xml(
                &format!("xmlns:p=\"{long}\""),
                format!(
                    "{node}<e:p rdf:parseType=\"Literal\">{}</e:p></rdf:Description>",
                    "<p:a/>".repeat(n)
                ),
            ),
        ),
        (
            json,
            ALL,
            format!(
                "{{\"@context\":{{\"@vocab\":\"{long}\"}},\"@id\":\"urn:a\"{}}}",
                many(n, |i| format!(",\"n{i}\":1"))
            ),
        ),
        (
            json,
            ALL,
            format!(
                "{{\"@context\":{{\"@base\":\"{long}\"}},\"urn:p\":[1{}]}}",
                many(n, |i| format!(",{{\"@id\":\"n{i}\"}}"))
            ),
        ),
        (
            json,
            ALL,
            format!(
                "{{\"@context\":{{\"t\":{{\"@id\":\"{long}\"}}}},\"@id\":\"urn:a\",\"t\":[1{}]}}",
                many(n, |i| format!(",{i}"))
            ),
        ),
        (
            json,
            ALL,
            format!(
                "{{\"@context\":{{\"t\":{{\"@id\":\"urn:p\",\"@type\":\"{long}\"}}}},\"@id\":\"urn:a\",\"t\":[1{}]}}",
                many(n, |i| format!(",{i}"))
            ),
        ),
        (
            json,
            ALL,
            format!(
                "{{\"@context\":[{{\"p\":\"{long}\"}},{{\"q\":\"urn:q\"{}}}]}}",
                many(n, |i| format!(",\"t{i}\":\"p:n{i}\""))
            ),
        ),
        (
            "application/rdf+json",
            STORE,
            format!(
                "{{\"{long}\":{{\"urn:p\":[{{\"type\":\"literal\",\"value\":\"0\"}}{}]}}}}",
                many(n, |i| format!(
                    ",{{\"type\":\"literal\",\"value\":\"{i}\"}}"
                ))
            ),
        ),
        (
            "application/trix+xml",
            STORE,
            format!(
                "<TriX><graph><uri>{long}</uri>{}</graph></TriX>",
                many(n, |i| format!(
                    "<triple><uri>urn:{i}</uri><uri>urn:p</uri><id>b</id></triple>"
                ))
            ),
        ),
    ]
}

/// One test, as they all look at the memory of this process.
#[test]
fn texts_with_names_that_grow_too_much_are_refused() {
    let base = serve();
    let query = format!("{base}/ds/query");
    let update = format!("{base}/ds/update");
    let places = [
        ("POST", format!("{base}/ds/shacl")),
        ("POST", format!("{base}/ds/data?default")),
        ("PUT", format!("{base}/ds/data")),
        (
            "POST",
            format!("{base}/rdf4j-server/repositories/ds/statements"),
        ),
    ];

    // Long names that are used less, and short ones that are used often, are read.
    for (long, n) in [(100_000, 20), (60, 1_000)] {
        for body in queries(long, n) {
            let (code, text) = send("POST", &query, SPARQL, &body);
            assert_eq!(code, 200, "{}: {text:.300}", &body[..60]);
        }
        for body in updates(long, n) {
            let (code, text) = send("POST", &update, UPDATE, &body);
            assert!(code < 300, "{}: {text:.300}", &body[..60]);
        }
        for (media, _, body) in documents(long, n) {
            let (code, text) = send("PUT", &places[2].1, media, &body);
            assert!(code < 300, "{media} {}: {text:.300}", &body[..60]);
        }
    }

    let before = peak();
    let refused = |method: &str, url: &str, media: &str, body: &str| {
        let started = Instant::now();
        let (code, text) = send(method, url, media, body);
        let what = format!("{url} {media} {}", &body[..60]);
        assert_eq!(code, 400, "{what}: {text:.300}");
        assert!(text.contains("more than the limit"), "{what}: {text:.300}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{what}: {:?}",
            started.elapsed()
        );
        let more = more_than(before);
        assert!(more < 500, "{what}: {more} MiB more");
    };
    for body in queries(200_000, 15_000) {
        refused("POST", &query, SPARQL, &body);
    }
    for body in updates(200_000, 15_000) {
        refused("POST", &update, UPDATE, &body);
    }
    for (media, read_by, body) in documents(200_000, 15_000) {
        for (method, url) in read_by.iter().map(|&i| &places[i]) {
            refused(method, url, media, &body);
        }
    }
    let (code, text) = send("POST", &query, SPARQL, "ASK {}");
    assert_eq!(code, 200, "{text}");
}

/// A file is parsed as it is read, and its terms are not held: the operator's own have no limit.
#[test]
fn files_have_no_limit_unless_someone_else_gave_them() {
    let dir = std::env::temp_dir().join(format!("tripletrail-long-names-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let n = 70_000;
    let long = format!("http://e/{}/", "a".repeat(1_000));
    let files = [
        (
            "a.ttl",
            format!(
                "@prefix p: <{long}> . {}",
                many(n, |i| format!("p:s <urn:p> {i} ; p:p {i} .\n"))
            ),
        ),
        (
            "b.trig",
            format!(
                "@base <{long}> . {}",
                many(n, |i| format!("<g> {{ <s> <p> {i} }}\n"))
            ),
        ),
        (
            "c.rdf",
            format!(
                "<rdf:RDF xmlns:rdf=\"{RDF}\" xmlns:e=\"{long}\">{}</rdf:RDF>",
                many(n, |i| format!(
                    "<rdf:Description rdf:about=\"urn:a\"><e:p>{i}</e:p></rdf:Description>"
                ))
            ),
        ),
        (
            "d.jsonld",
            format!(
                "{{\"@context\":{{\"@vocab\":\"{long}\"}},\"@id\":\"urn:a\",\"p\":[0{}]}}",
                many(n, |i| format!(",{i}"))
            ),
        ),
    ];
    let run = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .args(args)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {error:.500}");
        String::from_utf8(out.stdout).unwrap()
    };
    for (name, text) in &files {
        let file = dir.join(name);
        std::fs::write(&file, text).unwrap();
        let file = file.to_str().unwrap();
        let store = dir.join(format!("{name}.store"));
        run(&["load", "--location", store.to_str().unwrap(), file]);
        let ask = "ASK { { ?s ?p ?o } UNION { GRAPH ?g { ?s ?p ?o } } FILTER(STR(?o) = '5') }";
        let answer = run(&["query", "--data", file, "--query", ask]);
        assert!(
            answer.contains("yes") || answer.contains("true"),
            "{answer}"
        );

        let format =
            tripletrail::oxigraph::io::RdfFormat::from_extension(name.split_once('.').unwrap().1)
                .unwrap();
        let load = || Engine::new_tripletrail().load(format, text.as_bytes());
        let refused = oxttl::written::limited(load).unwrap_err().to_string();
        assert!(
            refused.contains("more than the limit"),
            "{name}: {refused:.300}"
        );
        load().unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
