//! `SERVICE <https://…>` to remote SPARQL endpoints (#192), with a second server as the remote.

#![cfg(feature = "remote-service")]

#[path = "support/ports.rs"]
mod ports;

use ports::free_port;
use std::time::Duration;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::remote::RemoteConfig;
use tripletrail_server::{Options, Server};

fn engine(nt: &str) -> Engine {
    let e = Engine::new().unwrap();
    e.load(RdfFormat::NTriples, nt.as_bytes()).unwrap();
    e
}

fn serve(nt: &str, remote: RemoteConfig) -> String {
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine(nt))],
        Options {
            threads: 4,
            remote_services: remote,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// Status and body of a query, the body as TSV.
fn query(base: &str, q: &str) -> (u16, String) {
    let r = ureq::get(&format!("{base}/kg/query"))
        .query("query", q)
        .set("Accept", "text/tab-separated-values")
        .call();
    let r = match r {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    (r.status(), r.into_string().unwrap())
}

/// The queries the remote has answered, once the count holds still: a server counts a query
/// after its answer has gone out, so the last one may not be counted yet when the caller
/// already has its answer.
fn remote_queries(base: &str) -> u64 {
    let mut count = counted_queries(base);
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let now = counted_queries(base);
        if now == count {
            return count;
        }
        count = now;
    }
}

fn counted_queries(base: &str) -> u64 {
    let stats: serde_json::Value = serde_json::from_str(
        &ureq::get(&format!("{base}/$/stats/kg"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    stats["datasets"]["/kg"]["queries"].as_u64().unwrap()
}

#[test]
fn service_to_a_remote_endpoint() {
    let remote = serve(
        "<http://ex/a> <http://ex/label> \"A\" .\n\
         <http://ex/b> <http://ex/label> \"B\" .\n\
         <http://ex/z> <http://ex/label> \"Z\" .\n",
        RemoteConfig::default(),
    );
    let endpoint = format!("{remote}/kg/sparql");
    let local_data = "<http://ex/a> <http://ex/type> <http://ex/T> .\n\
                      <http://ex/b> <http://ex/type> <http://ex/T> .\n";
    let local = serve(
        local_data,
        RemoteConfig {
            allow: vec![format!("{remote}/kg/")],
            cache_ttl: Duration::from_secs(60),
            max_bytes: 4096,
            ..RemoteConfig::default()
        },
    );

    // A join with the remote labels.
    let (code, body) = query(
        &local,
        &format!(
            "SELECT ?s ?l {{ ?s <http://ex/type> <http://ex/T> . \
             SERVICE <{endpoint}> {{ ?s <http://ex/label> ?l }} }} ORDER BY ?s"
        ),
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(
        body, "?s\t?l\n<http://ex/a>\t\"A\"\n<http://ex/b>\t\"B\"\n",
        "{body}"
    );

    // The same SERVICE call again comes from the cache.
    let before = remote_queries(&remote);
    let (code, _) = query(
        &local,
        &format!(
            "SELECT ?s ?l {{ ?s <http://ex/type> <http://ex/T> . \
             SERVICE <{endpoint}> {{ ?s <http://ex/label> ?l }} }}"
        ),
    );
    assert_eq!(code, 200);
    assert_eq!(remote_queries(&remote), before);

    // The endpoint can come from a variable, bound before the SERVICE in a LATERAL.
    let (code, body) = query(
        &local,
        &format!(
            "SELECT ?l {{ VALUES ?ep {{ <{endpoint}> }} \
             LATERAL {{ SERVICE ?ep {{ <http://ex/z> <http://ex/label> ?l }} }} }}"
        ),
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(body, "?l\n\"Z\"\n");

    // Or from the patterns before it, as on Fuseki: each endpoint they bind is called; under
    // OPTIONAL, a row whose endpoint has no answer stays.
    let (code, body) = query(
        &local,
        &format!(
            "SELECT ?ep ?l {{ VALUES ?ep {{ <{endpoint}> }} \
             SERVICE ?ep {{ <http://ex/z> <http://ex/label> ?l }} }}"
        ),
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(body, format!("?ep\t?l\n<{endpoint}>\t\"Z\"\n"));
    let (code, body) = query(
        &local,
        &format!(
            "SELECT ?s ?l {{ VALUES (?s ?ep) {{ (<http://ex/a> <{endpoint}>) (<http://ex/q> <{endpoint}>) }} \
             OPTIONAL {{ SERVICE ?ep {{ ?s <http://ex/label> ?l }} }} }} ORDER BY ?s"
        ),
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(body, "?s\t?l\n<http://ex/a>\t\"A\"\n<http://ex/q>\t\n");

    // Also with more patterns in the OPTIONAL group than the SERVICE.
    let (code, body) = query(
        &local,
        &format!(
            "SELECT ?s ?l ?t {{ VALUES (?s ?ep) {{ (<http://ex/a> <{endpoint}>) (<http://ex/z> <{endpoint}>) }} \
             OPTIONAL {{ SERVICE ?ep {{ ?s <http://ex/label> ?l }} ?s <http://ex/type> ?t }} }} ORDER BY ?s"
        ),
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(
        body,
        "?s\t?l\t?t\n<http://ex/a>\t\"A\"\t<http://ex/T>\n<http://ex/z>\t\t\n"
    );

    // Endpoints off the allowlist are refused; SILENT turns that into no rows from it.
    let other = "http://127.0.0.1:9/sparql";
    let (code, body) = query(
        &local,
        &format!("SELECT * {{ SERVICE <{other}> {{ ?s ?p ?o }} }}"),
    );
    assert_eq!(code, 403);
    assert!(body.contains(&not_listed(other)), "{body}");
    assert!(!body.contains(&remote), "the list is not shown: {body}");
    let (code, body) = query(
        &local,
        &format!(
            "SELECT ?s {{ ?s <http://ex/type> <http://ex/T> . \
             OPTIONAL {{ SERVICE SILENT <{other}> {{ ?s ?p ?o }} }} }} ORDER BY ?s"
        ),
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(body, "?s\n<http://ex/a>\n<http://ex/b>\n");

    // A remote error is reported with the endpoint's status and message.
    let (code, body) = query(
        &local,
        &format!("SELECT * {{ SERVICE <{remote}/kg/nothing-here> {{ ?s ?p ?o }} }}"),
    );
    assert_eq!(code, 502);
    assert!(body.contains("HTTP 404"), "{body}");

    // An answer over the size limit is an error, not a truncated result.
    let big = (0..200)
        .map(|i| format!("<http://ex/n{i}> <http://ex/label> \"a fairly long label {i}\" .\n"))
        .collect::<String>();
    let big_remote = serve(&big, RemoteConfig::default());
    let local = serve(
        local_data,
        RemoteConfig {
            allow: vec![big_remote.clone()],
            max_bytes: 4096,
            ..RemoteConfig::default()
        },
    );
    let (code, body) = query(
        &local,
        &format!("SELECT * {{ SERVICE <{big_remote}/kg/sparql> {{ ?s ?p ?o }} }}"),
    );
    assert_eq!(code, 502);
    assert!(body.contains("larger than 4096 bytes"), "{body}");
}

#[test]
fn remote_services_are_off_by_default() {
    let local = serve(
        "<http://ex/a> <http://ex/type> <http://ex/T> .\n",
        RemoteConfig::default(),
    );
    let (code, body) = query(
        &local,
        "SELECT * { SERVICE <https://query.wikidata.org/sparql> { ?s ?p ?o } }",
    );
    assert_eq!(code, 403);
    let blocked = not_listed("https://query.wikidata.org/sparql");
    assert!(body.contains(&blocked), "{body}");
}

/// What a caller is told of an endpoint that is not on the list.
fn not_listed(endpoint: &str) -> String {
    format!(
        "SERVICE <{endpoint}> was blocked: this endpoint is not on the server's list of allowed \
         endpoints (rule: not listed). An administrator can add it with --service-allow."
    )
}

/// A blocked call is a 403 that names the endpoint and the rule, in an update and for an endpoint
/// from the data too. With `SILENT` it stays an empty solution, and a header says it (#2656).
#[test]
fn a_blocked_call_says_so() {
    let other = "http://127.0.0.1:9/sparql";
    let allowed = RemoteConfig {
        allow: vec!["https://example.org/listed".to_owned()],
        ..RemoteConfig::default()
    };
    for config in [RemoteConfig::default(), allowed] {
        let base = serve("<http://ex/a> <http://ex/type> <http://ex/T> .\n", config);
        let send = |path: &str, kind: &str, text: &str| {
            let sent = ureq::post(&format!("{base}/kg/{path}")).send_form(&[(kind, text)]);
            let answer = match sent {
                Ok(r) | Err(ureq::Error::Status(_, r)) => r,
                Err(e) => panic!("{e}"),
            };
            let warning = answer.header("TripleTrail-Warning").map(str::to_owned);
            (answer.status(), warning, answer.into_string().unwrap())
        };
        let variable = format!("VALUES ?ep {{ <{other}> }} SERVICE ?ep {{ ?s ?p ?o }}");
        let fixed = format!("SERVICE <{other}> {{ ?s ?p ?o }}");
        for pattern in [&fixed, &variable] {
            for (path, kind, text) in [
                ("sparql", "query", format!("SELECT * {{ {pattern} }}")),
                ("sparql", "query", format!("ASK {{ {pattern} }}")),
                (
                    "update",
                    "update",
                    format!("INSERT {{ ?s ?p ?o }} WHERE {{ {pattern} }}"),
                ),
            ] {
                let (code, _, body) = send(path, kind, &text);
                assert_eq!(code, 403, "{text}: {body}");
                assert!(body.contains(&not_listed(other)), "{text}: {body}");
                assert!(!body.contains("example.org"), "{body}");
            }
            let silent = pattern.replace("SERVICE", "SERVICE SILENT");
            let text = format!("SELECT ?a {{ ?a <http://ex/type> ?t {silent} }}");
            let (code, warning, body) = send("sparql", "query", &text);
            assert_eq!(code, 200, "{body}");
            assert!(body.contains("http://ex/a"), "{body}");
            assert_eq!(warning.as_deref(), Some(&*not_listed(other)));
            let text = format!("INSERT {{ <urn:s> <urn:p> 1 }} WHERE {{ {silent} }}");
            let (code, warning, body) = send("update", "update", &text);
            assert_eq!(code, 200, "{body}");
            assert_eq!(warning.as_deref(), Some(&*not_listed(other)));
        }
        let (code, warning, _) = send("sparql", "query", "SELECT * { ?s ?p ?o }");
        assert_eq!((code, warning), (200, None));
    }
}

/// What a remote endpoint refuses is its own failure, also when it says it as this server does.
#[test]
fn a_call_that_the_endpoint_blocks_is_a_bad_gateway() {
    let data = "<http://ex/a> <http://ex/type> <http://ex/T> .\n";
    let remote = serve(data, RemoteConfig::default());
    let local = serve(
        data,
        RemoteConfig {
            allow: vec![remote.clone()],
            ..RemoteConfig::default()
        },
    );
    let (code, body) = query(
        &local,
        &format!(
            "SELECT * {{ SERVICE <{remote}/kg/sparql> {{ SERVICE <http://127.0.0.1:9/> {{ ?s ?p ?o }} }} }}"
        ),
    );
    assert_eq!(code, 502, "{body}");
    assert!(body.contains("HTTP 403"), "{body}");
}

#[test]
fn bind_join_sends_the_joining_values() {
    let labels = (0..300)
        .map(|i| format!("<http://ex/n{i}> <http://ex/label> \"L{i}\" .\n"))
        .collect::<String>();
    let remote = serve(&labels, RemoteConfig::default());
    let endpoint = format!("{remote}/kg/sparql");
    // 250 local things with a remote label, 50 without one.
    let local_data = (0..250)
        .map(|i| format!("<http://ex/n{i}> <http://ex/type> <http://ex/T> .\n"))
        .chain((0..50).map(|i| format!("<http://ex/m{i}> <http://ex/type> <http://ex/T> .\n")))
        .collect::<String>();
    let local = serve(
        &local_data,
        RemoteConfig {
            allow: vec![remote.clone()],
            ..RemoteConfig::default()
        },
    );
    let lines = |body: &str| body.lines().count() - 1;

    // 300 values to join on, so three calls of 100; only the 250 labels that join come back.
    let before = remote_queries(&remote);
    let (code, body) = query(
        &local,
        &format!(
            "SELECT ?s ?l {{ ?s <http://ex/type> <http://ex/T> . \
             SERVICE <{endpoint}> {{ ?s <http://ex/label> ?l }} }}"
        ),
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(lines(&body), 250);
    assert!(body.contains("<http://ex/n249>\t\"L249\""), "{body}");
    assert!(!body.contains("L250"), "{body}");
    assert_eq!(remote_queries(&remote) - before, 3);

    // The same for an OPTIONAL SERVICE: every local thing, with a label where there is one.
    let (code, body) = query(
        &local,
        &format!(
            "SELECT ?s ?l {{ ?s <http://ex/type> <http://ex/T> . \
             OPTIONAL {{ SERVICE <{endpoint}> {{ ?s <http://ex/label> ?l }} }} }}"
        ),
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(lines(&body), 300);
    assert_eq!(body.matches("\"L").count(), 250);

    // A SILENT service that fails stays one empty solution: each local row comes back once,
    // also with more values than one batch holds.
    let (code, body) = query(
        &serve(
            &local_data,
            RemoteConfig {
                allow: vec!["http://127.0.0.1:9/".to_owned()],
                ..RemoteConfig::default()
            },
        ),
        "SELECT ?s ?l { ?s <http://ex/type> <http://ex/T> . \
         SERVICE SILENT <http://127.0.0.1:9/sparql> { ?s <http://ex/label> ?l } }",
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(lines(&body), 300, "{body}");

    // Nothing to join with: no call at all.
    let before = remote_queries(&remote);
    let (code, body) = query(
        &local,
        &format!(
            "SELECT ?s ?l {{ ?s <http://ex/type> <http://ex/Nothing> . \
             SERVICE <{endpoint}> {{ ?s <http://ex/label> ?l }} }}"
        ),
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(lines(&body), 0);
    assert_eq!(remote_queries(&remote), before);
}

/// A SPARQL endpoint that answers every query with `results`, a JSON results document.
fn canned_endpoint(results: &'static str) -> String {
    canned_endpoint_as("application/sparql-results+json", results)
}

/// A SPARQL endpoint that answers every query with `results`, of the media type `kind`.
fn canned_endpoint_as(kind: &'static str, results: &'static str) -> String {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            let mut stream = stream;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{results}",
                results.len()
            );
        }
    });
    base
}

/// `FILTER(BOUND(?l))` after a SERVICE keeps the rows where the service bound `?l`, and
/// `FILTER(!BOUND(?l))` those where it did not (#1061): the answers come from the service, so
/// a variable of its pattern may be unbound in them, whatever the pattern says.
#[test]
fn bound_after_a_service_reads_its_answers() {
    let remote = canned_endpoint(
        r#"{"head":{"vars":["s","l"]},"results":{"bindings":[
        {"s":{"type":"uri","value":"http://ex/a"},"l":{"type":"literal","value":"A"}},
        {"s":{"type":"uri","value":"http://ex/b"}}]}}"#,
    );
    let local = serve(
        "",
        RemoteConfig {
            allow: vec![format!("{remote}/")],
            ..RemoteConfig::default()
        },
    );
    let select = |filter: &str| {
        let (code, body) = query(
            &local,
            &format!(
                "SELECT ?s {{ SERVICE <{remote}/sparql> {{ ?s <http://ex/label> ?l }} {filter} }} \
                 ORDER BY ?s"
            ),
        );
        assert_eq!(code, 200, "{body}");
        body
    };
    assert_eq!(select(""), "?s\n<http://ex/a>\n<http://ex/b>\n");
    assert_eq!(select("FILTER(BOUND(?l))"), "?s\n<http://ex/a>\n");
    assert_eq!(select("FILTER(!BOUND(?l))"), "?s\n<http://ex/b>\n");
}

/// A literal with whitespace at its ends in a service's XML answer keeps it (#1455): an
/// endpoint may write `<literal> a </literal>` with plain spaces, and the value is " a ", not
/// "a", so a FILTER on it and its length see the whole of it.
#[test]
fn a_service_xml_answer_keeps_the_spaces_of_a_literal() {
    let remote = canned_endpoint_as(
        "application/sparql-results+xml",
        "<?xml version=\"1.0\"?>\n<sparql xmlns=\"http://www.w3.org/2005/sparql-results#\">\n\
         <head><variable name=\"s\"/><variable name=\"l\"/></head>\n<results>\n\
         <result>\n  <binding name=\"s\">\n    <uri>http://ex/a</uri>\n  </binding>\n\
         <binding name=\"l\">\n    <literal> a </literal>\n  </binding>\n</result>\n\
         <result><binding name=\"s\"><uri>http://ex/b</uri></binding>\
         <binding name=\"l\"><literal xml:lang=\"en\">b\t</literal></binding></result>\n\
         </results>\n</sparql>\n",
    );
    let local = serve(
        "",
        RemoteConfig {
            allow: vec![format!("{remote}/")],
            ..RemoteConfig::default()
        },
    );
    let select = |filter: &str| {
        let (code, body) = query(
            &local,
            &format!(
                "SELECT ?s (STRLEN(?l) AS ?n) {{ SERVICE <{remote}/sparql> {{ ?s <http://ex/label> ?l }} \
                 {filter} }} ORDER BY ?s"
            ),
        );
        assert_eq!(code, 200, "{body}");
        body
    };
    assert_eq!(select(""), "?s\t?n\n<http://ex/a>\t3\n<http://ex/b>\t2\n");
    assert_eq!(select("FILTER(?l = \" a \")"), "?s\t?n\n<http://ex/a>\t3\n");
    assert_eq!(select("FILTER(?l = \"a\")"), "?s\t?n\n");
}

/// An endpoint that takes requests and never answers one whole: `drip` is sent again and again.
fn endless_endpoint(start: &'static str, drip: &'static str) -> String {
    use std::io::Write;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let _ = stream.write_all(start.as_bytes());
                while stream.write_all(drip.as_bytes()).is_ok() {
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
        }
    });
    base
}

fn serve_with_timeout(allow: Vec<String>, timeout: Option<Duration>) -> String {
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), Engine::new_tripletrail())],
        Options {
            threads: 4,
            timeout,
            remote_services: RemoteConfig {
                allow,
                ..RemoteConfig::default()
            },
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// A query's own timeout ends its calls, however far they are, and with `SILENT` too.
#[test]
fn a_call_ends_at_the_timeout_of_its_query() {
    let head = "HTTP/1.1 200 OK\r\nContent-Type: application/sparql-results+json\r\n";
    let endpoints = [
        endless_endpoint("", ""),
        endless_endpoint(head, "X: y\r\n"),
        endless_endpoint(
            "HTTP/1.1 200 OK\r\nContent-Type: application/sparql-results+json\r\n\
             Content-Length: 100000\r\n\r\n",
            " ",
        ),
    ];
    let base = serve_with_timeout(endpoints.to_vec(), Some(Duration::from_secs(1)));
    let ends = |what: &str, send: &dyn Fn() -> (u16, String)| {
        let started = std::time::Instant::now();
        let (code, body) = send();
        assert_eq!(code, 503, "{what}: {body}");
        assert!(started.elapsed() < Duration::from_secs(3), "{what}");
    };
    for e in &endpoints {
        for q in [
            format!("SELECT * {{ SERVICE <{e}> {{ ?s ?p ?o }} }}"),
            format!("SELECT * {{ SERVICE SILENT <{e}> {{ ?s ?p ?o }} }}"),
            format!(
                "SELECT * {{ {{ SERVICE <{e}> {{ ?s ?p ?o }} }} UNION \
                 {{ SERVICE SILENT <{e}> {{ ?s ?p ?o }} }} }}"
            ),
        ] {
            ends(&q, &|| query(&base, &q));
        }
    }
    let update = format!(
        "INSERT {{ ?s ?p ?o }} WHERE {{ SERVICE <{}> {{ ?s ?p ?o }} }}",
        endpoints[0]
    );
    ends(&update, &|| match ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(&update)
    {
        Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    });
    // A call that fails by itself is still one empty solution with SILENT.
    let (code, body) = query(
        &base,
        "SELECT ?s { SERVICE SILENT <http://127.0.0.1:1/> { ?s ?p ?o } }",
    );
    assert_eq!((code, body.as_str()), (200, "?s\n\n"));
}

/// Queries whose clients left don't hold the server's workers while an endpoint hangs.
#[test]
#[cfg(target_os = "linux")]
fn a_call_ends_when_its_client_leaves() {
    use std::io::Write;
    let endpoint = endless_endpoint("", "");
    let base = serve_with_timeout(vec![endpoint.clone()], None);
    let q = format!("SELECT * {{ SERVICE <{endpoint}> {{ ?s ?p ?o }} }}");
    let clients: Vec<_> = (0..20)
        .map(|_| {
            let mut c = std::net::TcpStream::connect(base.trim_start_matches("http://")).unwrap();
            write!(
                c,
                "POST /kg/query HTTP/1.1\r\nHost: localhost\r\n\
                 Content-Type: application/sparql-query\r\nContent-Length: {}\r\n\r\n{q}",
                q.len()
            )
            .unwrap();
            c
        })
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    drop(clients);
    let started = std::time::Instant::now();
    let (code, body) = query(&base, "SELECT (1 AS ?one) {}");
    assert_eq!(code, 200, "{body}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

/// A server on `port` whose list holds its own address, with a dataset `kg` and one `other`.
fn serve_own(port: u16) -> String {
    let server = Server::bind(
        &format!("127.0.0.1:{port}"),
        ["kg", "other"].map(|name| {
            let data = format!("<http://ex/{name}> <http://ex/in> \"{name}\" .\n");
            (name.to_owned(), engine(&data))
        }),
        Options {
            threads: 4,
            remote_services: RemoteConfig {
                allow: vec![
                    format!("http://localhost:{port}/"),
                    format!("http://127.0.0.1:{port}"),
                ],
                ..RemoteConfig::default()
            },
            ..Options::default()
        },
    )
    .unwrap();
    server.spawn();
    format!("http://127.0.0.1:{port}")
}

/// A server on its own list gets calls at the query endpoints of its datasets only.
#[test]
fn of_itself_a_server_calls_query_endpoints_only() {
    let port = free_port();
    let base = serve_own(port);
    for host in ["localhost", "127.0.0.1"] {
        let own = format!("http://{host}:{port}");
        for path in ["/other/sparql", "/other/query"] {
            let q = format!("SELECT ?n {{ SERVICE <{own}{path}> {{ ?s <http://ex/in> ?n }} }}");
            assert_eq!(query(&base, &q), (200, "?n\n\"other\"\n".to_owned()));
        }
        for path in [
            "/$/ping",
            "/%24/ping",
            "/other",
            "/other/update",
            "/other/data",
        ] {
            let (code, body) = query(
                &base,
                &format!("SELECT * {{ SERVICE <{own}{path}> {{ ?s ?p ?o }} }}"),
            );
            assert_eq!(code, 403, "{path}: {body}");
            assert!(body.contains("only the query endpoint"), "{body}");
            assert!(body.contains("(rule: own address)"), "{body}");
        }
    }
}

/// Calls of a server to itself never hold all its workers.
#[test]
fn calls_to_itself_leave_workers_for_others() {
    let port = free_port();
    let base = serve_own(port);
    let own = format!("http://localhost:{port}/other/sparql");
    // One after the other, in one query, each has its place.
    let q = format!(
        "SELECT (COUNT(*) AS ?n) {{ {{ SERVICE <{own}> {{ ?s ?p ?o }} }} UNION \
         {{ SERVICE <{own}> {{ ?s ?p ?o }} }} SERVICE <{own}> {{ ?a ?b ?c }} }}"
    );
    assert_eq!(query(&base, &q), (200, "?n\n2\n".to_owned()));

    let q = format!("SELECT * {{ SERVICE <{own}> {{ ?s ?p ?o }} }}");
    let barrier = std::sync::Barrier::new(41);
    let (codes, slowest) = std::thread::scope(|s| {
        let calls: Vec<_> = (0..40)
            .map(|_| {
                s.spawn(|| {
                    barrier.wait();
                    (0..5).map(|_| query(&base, &q)).collect::<Vec<_>>()
                })
            })
            .collect();
        barrier.wait();
        let slowest = (0..20)
            .map(|_| {
                let asked = std::time::Instant::now();
                assert_eq!(query(&base, "ASK { ?s ?p ?o }").0, 200);
                asked.elapsed()
            })
            .max()
            .unwrap();
        let answers: Vec<_> = calls.into_iter().flat_map(|c| c.join().unwrap()).collect();
        (answers, slowest)
    });
    assert!(slowest < Duration::from_secs(5), "{slowest:?}");
    assert!(codes.iter().any(|(code, _)| *code == 200));
    for (code, body) in codes.iter().filter(|(code, _)| *code != 200) {
        assert_eq!(*code, 503, "{body}");
        assert!(body.contains("at most 1 at once"), "{body}");
    }

    // A call that calls the server again finds no place, and ends at once.
    let q = format!("SELECT * {{ SERVICE <{own}> {{ SERVICE <{own}> {{ ?s ?p ?o }} }} }}");
    let (code, body) = query(&base, &q);
    assert_eq!(code, 503, "{body}");
    assert!(body.contains("at most 1 at once"), "{body}");
}

/// An endpoint that never answers, and says when a call arrives.
fn hanging_endpoint() -> (String, std::sync::mpsc::Receiver<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (arrives, arrived) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut open = Vec::new();
        for stream in listener.incoming().flatten() {
            open.push(stream);
            let _ = arrives.send(());
        }
    });
    (base, arrived)
}

/// A server with the datasets `kg` and `other`, and its calls to `endpoint` of up to `timeout`.
fn serve_two(endpoint: &str, threads: usize, most: Option<usize>, timeout: Duration) -> String {
    let server = Server::bind(
        "127.0.0.1:0",
        ["kg", "other"].map(|name| {
            (
                name.to_owned(),
                engine("<http://ex/a> <http://ex/p> \"1\" .\n"),
            )
        }),
        Options {
            threads,
            service_max_calls: most,
            remote_services: RemoteConfig {
                allow: vec![endpoint.to_owned()],
                timeout,
                ..RemoteConfig::default()
            },
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// Sends a query or an update: the status, `Retry-After` and the body.
fn send(base: &str, dataset: &str, kind: &str, text: &str) -> (u16, Option<String>, String) {
    let sent = ureq::post(&format!("{base}/{dataset}/{kind}")).send_form(&[(kind, text)]);
    let answer = match sent {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let after = answer.header("Retry-After").map(str::to_owned);
    (answer.status(), after, answer.into_string().unwrap())
}

/// A call past the limit ends its query with a 503 that says so, however the call is written, and
/// the limit is one for all datasets.
#[test]
fn a_call_past_the_limit_is_refused() {
    let (endpoint, arrived) = hanging_endpoint();
    let base = serve_two(&endpoint, 4, Some(1), Duration::from_secs(60));
    let call = format!("SERVICE <{endpoint}> {{ ?s ?p ?o }}");
    let holds = format!("SELECT * {{ {call} }}");
    let silent = call.replace("SERVICE", "SERVICE SILENT");
    let forms = [
        ("query", format!("SELECT * {{ {call} }}")),
        ("query", format!("SELECT * {{ {silent} }}")),
        (
            "query",
            format!("SELECT * {{ ?s ?p ?o OPTIONAL {{ {silent} }} }}"),
        ),
        (
            "query",
            format!("ASK {{ ?s ?p ?o FILTER EXISTS {{ {silent} }} }}"),
        ),
        (
            "query",
            format!("SELECT (COUNT(*) AS ?n) {{ {{ {silent} }} UNION {{ {call} }} }}"),
        ),
        (
            "query",
            format!("SELECT * {{ VALUES ?ep {{ <{endpoint}> }} SERVICE ?ep {{ ?s ?p ?o }} }}"),
        ),
        ("update", format!("INSERT {{ ?s ?p 2 }} WHERE {{ {call} }}")),
        (
            "update",
            format!("INSERT {{ <urn:s> <urn:p> 2 }} WHERE {{ {silent} }}"),
        ),
    ];
    let base = &base;
    // It holds the one turn for longer than the others wait.
    std::thread::spawn({
        let (base, holds) = (base.clone(), holds);
        move || query(&base, &holds)
    });
    arrived.recv().unwrap();
    std::thread::scope(|scope| {
        for (i, (kind, text)) in forms.iter().enumerate() {
            let dataset = ["kg", "other"][i % 2];
            scope.spawn(move || {
                let (code, after, body) = send(base, dataset, kind, text);
                assert_eq!(code, 503, "{text}: {body}");
                assert_eq!(after.as_deref(), Some("1"), "{text}");
                assert!(
                    body.contains("as many calls to other endpoints"),
                    "{text}: {body}"
                );
            });
        }
    });
    assert!(
        arrived.try_recv().is_err(),
        "a call was made past the limit"
    );
    for dataset in ["kg", "other"] {
        let all = "SELECT (COUNT(*) AS ?n) { ?s ?p ?o }";
        let (code, _, body) = send(base, dataset, "query", all);
        assert_eq!(code, 200);
        assert!(body.contains("\"1\""), "{body}");
    }
}

/// Without an option, a slow endpoint leaves workers for the queries that call none.
#[test]
fn slow_calls_leave_workers_for_others() {
    let (endpoint, arrived) = hanging_endpoint();
    let timeout = Duration::from_secs(8);
    let base = &serve_two(&endpoint, 8, None, timeout);
    let slow = &format!("SELECT * {{ SERVICE <{endpoint}> {{ ?s ?p ?o }} }}");
    std::thread::scope(|scope| {
        let calls: Vec<_> = (0..64)
            .map(|i| scope.spawn(move || send(base, ["kg", "other"][i % 2], "query", slow).0))
            .collect();
        arrived.recv().unwrap();
        arrived.recv().unwrap();
        let slowest = (0..10)
            .flat_map(|_| ["kg", "other"])
            .map(|dataset| {
                std::thread::sleep(Duration::from_millis(50));
                let asked = std::time::Instant::now();
                assert_eq!(send(base, dataset, "query", "ASK { ?s ?p ?o }").0, 200);
                asked.elapsed()
            })
            .max()
            .unwrap();
        // Well before the calls end, also on a slow machine.
        assert!(slowest < Duration::from_secs(4), "{slowest:?}");
        let codes: Vec<u16> = calls.into_iter().map(|c| c.join().unwrap()).collect();
        // Those that ran failed at their own timeout.
        assert_eq!(codes.iter().filter(|c| **c == 502).count(), 2, "{codes:?}");
        assert!(codes.iter().all(|c| matches!(c, 502 | 503)), "{codes:?}");
    });
}
