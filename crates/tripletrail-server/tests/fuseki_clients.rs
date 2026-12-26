//! What clients and scripts written for Fuseki send without knowing it is another server: the
//! dataset's own address for everything (#2087), result formats by Fuseki's names (#2078), files
//! with a byte order mark (#2079) and a refresh that drops a graph first (#2076).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const DATA: &str = r#"<urn:a> <urn:p> 1 . <urn:b> <urn:p> "two" .
<urn:g> { <urn:a> <urn:q> 3 }"#;

fn start(options: Options) -> String {
    let mut server_options = options;
    server_options.threads = 4;
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::TriG, DATA.as_bytes()).unwrap();
    let server = Server::bind("127.0.0.1:0", [("r".to_owned(), engine)], server_options).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// Status, content type and body.
fn answer(r: Result<ureq::Response, ureq::Error>) -> (u16, String, Vec<u8>) {
    let r = match r {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let (status, media) = (r.status(), r.content_type().to_owned());
    let mut body = Vec::new();
    std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
    (status, media, body)
}

fn send(method: &str, url: &str, media: &str, body: &[u8]) -> (u16, String, Vec<u8>) {
    answer(
        ureq::request(method, url)
            .set("Content-Type", media)
            .send_bytes(body),
    )
}

fn get(url: &str, accept: &str) -> (u16, String, Vec<u8>) {
    answer(ureq::get(url).set("Accept", accept).call())
}

fn query(base: &str, query: &str, name: &str, value: &str) -> (u16, String, String) {
    let r = ureq::get(&format!("{base}/r/sparql")).query("query", query);
    let (status, media, body) = answer(if name == "Accept" {
        r.set(name, value).call()
    } else {
        r.query(name, value).call()
    });
    (status, media, String::from_utf8(body).unwrap())
}

fn count(base: &str) -> usize {
    get(&format!("{base}/r/data"), "application/n-quads")
        .2
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .count()
}

/// The dataset and a graph are read, added to, replaced and deleted at the dataset's address.
#[test]
fn the_dataset_address_serves_the_graph_store() {
    let base = start(Options::default());
    let ds = format!("{base}/r");
    let thrift = "application/rdf+thrift";

    // Fetch: Thrift, as Jena asks, and the other formats of quads.
    let (status, media, dataset) = get(&ds, thrift);
    assert_eq!((status, media.as_str()), (200, thrift));
    let (status, media, graph) = get(&format!("{ds}?default"), thrift);
    assert_eq!((status, media.as_str()), (200, thrift));
    assert!(graph.len() < dataset.len());
    let (status, media, _) = get(
        &ds,
        "application/trig,application/n-quads;q=0.9,application/ld+json;q=0.8,*/*;q=0.5",
    );
    assert_eq!((status, media.as_str()), (200, "application/trig"));
    let (_, _, named) = get(&format!("{ds}?graph=urn:g"), "application/n-triples");
    assert_eq!(
        named,
        b"<urn:a> <urn:q> \"3\"^^<http://www.w3.org/2001/XMLSchema#integer> .\n"
    );

    // The service description stays, in the formats of one graph and for `*/*`.
    for accept in ["text/turtle", "*/*", "application/ld+json"] {
        let (status, _, body) = get(&ds, accept);
        assert_eq!(status, 200);
        let body = String::from_utf8(body).unwrap();
        assert!(
            body.contains("sparql-service-description"),
            "{accept}: {body}"
        );
    }

    // Load: what was fetched adds nothing; TriG and Turtle add.
    assert!(send("POST", &ds, thrift, &dataset).0 < 300);
    assert_eq!(count(&base), 3);
    assert!(
        send(
            "POST",
            &ds,
            "application/trig",
            b"<urn:h> { <urn:s> <urn:p> 3 }"
        )
        .0 < 300
    );
    assert!(
        send(
            "POST",
            &format!("{ds}?graph=urn:g"),
            "text/turtle",
            b"<urn:s> <urn:p> 4 ."
        )
        .0 < 300
    );
    assert_eq!(count(&base), 5);
    // Put: a graph, then the dataset.
    assert!(
        send(
            "PUT",
            &format!("{ds}?default"),
            "text/turtle",
            b"<urn:s> <urn:p> 5 ."
        )
        .0 < 300
    );
    assert_eq!(count(&base), 4);
    assert!(send("PUT", &ds, thrift, &dataset).0 < 300);
    assert_eq!(count(&base), 3);
    // Delete a graph; never the whole dataset.
    assert_eq!(
        answer(ureq::delete(&format!("{ds}?graph=urn:g")).call()).0,
        204
    );
    assert_eq!(count(&base), 2);
    assert_eq!(answer(ureq::delete(&ds).call()).0, 405);
    assert_eq!(count(&base), 2);

    // Queries and updates are what they were.
    let r = send(
        "POST",
        &ds,
        "application/sparql-query",
        b"ASK { <urn:a> ?p ?o }",
    );
    assert!(String::from_utf8(r.2).unwrap().contains("true"));
    let r = send("POST", &ds, "application/sparql-update", b"CLEAR ALL");
    assert_eq!((r.0, count(&base)), (200, 0));
    let (status, _, _) = send("POST", &ds, "application/x-unknown", b"x");
    assert_eq!(status, 415);
}

/// The address asks for the same tokens as `/{ds}/data`.
#[test]
fn the_dataset_address_checks_who_writes() {
    let base = start(Options {
        update_token: Some("secret".to_owned()),
        ..Options::default()
    });
    for path in ["/r/data", "/r"] {
        let url = format!("{base}{path}?default");
        for method in ["POST", "PUT", "DELETE"] {
            let (status, _, _) = send(method, &url, "text/turtle", b"<urn:s> <urn:p> 4 .");
            assert_eq!(status, 401, "{method} {path}");
        }
        assert_eq!(get(&url, "text/turtle").0, 200);
        assert_eq!(count(&base), 3);
    }
    let r = ureq::post(&format!("{base}/r?default"))
        .set("Content-Type", "text/turtle")
        .set("Authorization", "Bearer secret")
        .send_string("<urn:s> <urn:p> 4 .");
    assert!(answer(r).0 < 300);
    assert_eq!(count(&base), 4);
}

#[test]
fn formats_a_fuseki_client_asks_for() {
    let base = start(Options::default());
    let select = "SELECT ?s ?o { ?s <urn:p> ?o } ORDER BY ?s";
    let table = "\
-------------------
| s       | o     |
===================
| <urn:a> | 1     |
| <urn:b> | \"two\" |
-------------------
";
    for (name, value) in [
        ("output", "text"),
        ("format", "text"),
        ("Accept", "text/plain"),
        (
            "Accept",
            "application/x-unknown, text/plain, application/json",
        ),
    ] {
        let (status, media, body) = query(&base, select, name, value);
        assert_eq!((status, media.as_str()), (200, "text/plain"), "{value}");
        assert_eq!(body, table, "{value}");
    }
    // No rows, an unbound value, and more rows than are measured.
    let (_, _, body) = query(&base, "SELECT ?x { FILTER(false) }", "output", "text");
    assert_eq!(body, "-----\n| x |\n=====\n-----\n");
    let many = "SELECT ?a ?u { VALUES ?x { 0 1 2 3 4 5 6 7 8 9 } VALUES ?y { 0 1 2 3 4 5 6 7 8 9 }
        VALUES ?z { 0 1 2 3 4 5 6 7 8 9 } VALUES ?w { 1 2 } BIND(?x + ?y + ?z + ?w AS ?a) }";
    let (_, _, body) = query(&base, many, "output", "text");
    assert_eq!(body.lines().count(), 2004);
    assert!(body.lines().all(|l| l.len() == 10), "{}", &body[..200]);

    // A type the server does not write: the default one, unless every other is refused.
    let graph = "CONSTRUCT WHERE { ?s ?p ?o }";
    for (q, media) in [
        (select, "application/sparql-results+json"),
        (graph, "text/turtle"),
    ] {
        let (status, got, _) = query(&base, q, "Accept", "application/x-unknown");
        assert_eq!((status, got.as_str()), (200, media));
        let (status, _, _) = query(&base, q, "Accept", "application/x-unknown, */*;q=0");
        assert_eq!(status, 406);
        assert_eq!(query(&base, q, "format", "unknown").0, 406);
    }
    // One graph in a format of quads.
    for (name, value) in [("Accept", "application/n-quads"), ("format", "nq")] {
        let (status, media, body) = query(&base, graph, name, value);
        assert_eq!((status, media.as_str()), (200, "application/n-quads"));
        assert_eq!(body.lines().count(), 2, "{body}");
    }
    // ASK.
    let (_, _, body) = query(&base, "ASK {}", "Accept", "text/csv");
    assert_eq!(body, "_askResult\r\ntrue\r\n");
    let (_, _, body) = query(&base, "ASK { FILTER(false) }", "output", "text");
    assert_eq!(body, "false\n");
}

/// On both stores, the usual refresh of a source works on its first run.
#[test]
fn a_graph_is_dropped_before_it_exists() {
    for engine in [Engine::new_tripletrail(), Engine::new().unwrap()] {
        let count = |q: &str| match engine.query(q).unwrap() {
            tripletrail::oxigraph::sparql::QueryResults::Solutions(s) => s.count(),
            _ => panic!("not a SELECT"),
        };
        let refresh = "DROP GRAPH <urn:g> ; INSERT DATA { GRAPH <urn:g> { <urn:s> <urn:p> 1 } }";
        for _ in 0..2 {
            engine.update(refresh).unwrap();
            assert_eq!(count("SELECT * { GRAPH <urn:g> { ?s ?p ?o } }"), 1);
        }
        // CREATE of a graph with data does nothing, CLEAR of a missing one stays an error.
        engine.update("CREATE GRAPH <urn:g>").unwrap();
        assert_eq!(count("SELECT * { GRAPH <urn:g> { ?s ?p ?o } }"), 1);
        engine.update("CLEAR GRAPH <urn:none>").unwrap_err();
    }
}

/// Separate updates joined into one request declare their prefixes again (#2175).
#[test]
fn a_joined_update_declares_its_prefixes_again() {
    let base = start(Options::default());
    let before = count(&base);
    let one = |n| format!("PREFIX ex: <http://joined/> INSERT DATA {{ ex:a ex:b {n} }}");
    let joined = format!("{} ;\n{} ;\n", one(1), one(2));
    let (status, _, body) = send(
        "POST",
        &format!("{base}/r/update"),
        "application/sparql-update",
        joined.as_bytes(),
    );
    assert!(status < 300, "{status}: {}", String::from_utf8_lossy(&body));
    assert_eq!(count(&base), before + 2);
}

#[test]
fn files_with_a_byte_order_mark_are_read() {
    let base = start(Options::default());
    let dir = tripletrail_testdir::tempdir("byte-order-mark");
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .env_remove("TRIPLETRAIL_STORE")
            .current_dir(&*dir)
            .args(args)
            .output()
            .unwrap()
    };
    for (extension, media) in [
        ("ttl", "text/turtle"),
        ("nt", "application/n-triples"),
        ("nq", "application/n-quads"),
        ("trig", "application/trig"),
    ] {
        let text = format!("\u{feff}<urn:bom:{extension}> <urn:p> \"bom\" .\n");
        let file = format!("bom.{extension}");
        std::fs::write(dir.join(&file), &text).unwrap();
        let url = format!("{base}/r/data?graph=urn:bom");
        assert!(send("PUT", &url, media, text.as_bytes()).0 < 300, "{media}");
        for args in [
            vec!["convert", &file, "--to", "ntriples"],
            vec!["load", "--location", "db", "--dataset", "kg", &file],
        ] {
            let out = run(&args);
            assert!(out.status.success(), "{args:?} {out:?}");
        }
        // Not anywhere else.
        let twice = format!("\u{feff}{text}");
        assert_eq!(send("PUT", &url, media, twice.as_bytes()).0, 400, "{media}");
        let later = format!("<urn:s> <urn:p> 1 .\n{text}");
        assert_eq!(send("PUT", &url, media, later.as_bytes()).0, 400, "{media}");
    }
    let out = run(&["dump", "--location", "db", "--dataset", "kg"]);
    let dump = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        dump.lines().filter(|l| l.contains("\"bom\"")).count(),
        4,
        "{dump}"
    );
}
