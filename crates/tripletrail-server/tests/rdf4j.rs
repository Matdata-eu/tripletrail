//! The RDF4J REST API (#223), as RDF4J's `HTTPRepository` and Workbench use it. The same
//! scenario was run against RDF4J 5.1.2's own Java client during development.

use serde_json::Value;
use tripletrail::Engine;
use tripletrail_server::{Options, Server};

const TOKEN: &str = "update-token";

fn start(location: Option<std::path::PathBuf>) -> String {
    let server = Server::bind(
        "127.0.0.1:0",
        Vec::new(),
        Options {
            threads: 2,
            update_token: Some(TOKEN.to_owned()),
            ..Options::default()
        },
    )
    .unwrap();
    // A dataset with a directory keeps its namespaces there.
    server
        .handle()
        .attach("kg", Engine::new_tripletrail(), location);
    let base = format!("http://{}/rdf4j-server", server.address());
    server.spawn();
    base
}

fn get(url: &str) -> String {
    ureq::get(url).call().unwrap().into_string().unwrap()
}

fn write(method: &str, url: &str) -> ureq::Request {
    ureq::request(method, url).set("Authorization", &format!("Bearer {TOKEN}"))
}

fn size(repo: &str, query: &str) -> u64 {
    get(&format!("{repo}/size{query}")).trim().parse().unwrap()
}

fn bindings(body: &str) -> Vec<Value> {
    let json: Value = serde_json::from_str(body).unwrap();
    json["results"]["bindings"].as_array().unwrap().clone()
}

/// A binary RDF (version 2) document with one statement per (s, p, o, context), `None` being
/// the null value.
fn binary_rdf(statements: &[[Option<&str>; 4]]) -> Vec<u8> {
    fn string(out: &mut Vec<u8>, s: &str) {
        assert!(s.len() < 128);
        out.push(s.len() as u8);
        out.extend_from_slice(s.as_bytes());
    }
    let mut d = b"BRDF\0\0\0\x02".to_vec();
    string(&mut d, "UTF-8");
    for statement in statements {
        d.push(1);
        for (i, value) in statement.iter().enumerate() {
            match value {
                None => d.push(0),
                Some(v) if i == 2 && !v.starts_with("urn:") && !v.starts_with("http") => {
                    d.push(3);
                    string(&mut d, v);
                }
                Some(v) => {
                    d.push(1);
                    string(&mut d, v);
                }
            }
        }
    }
    d.push(127);
    d
}

/// The client asks for binary RDF first (#2291), and TriX and RDF/JSON when it is told to.
#[test]
fn statements_come_and_go_in_every_format() {
    let repo = format!("{}/repositories/kg", start(None));
    let wire: &[u8] = include_bytes!("rdf4j-fixtures/version-1.brf");
    let send = |media: &str, body: &[u8], query: &str| {
        write("PUT", &format!("{repo}/statements{query}"))
            .set("Content-Type", media)
            .send_bytes(body)
            .map_err(Box::new)
    };
    send("application/x-binary-rdf", wire, "?preserveNodeId=true").unwrap();
    let read = |accept: &str, query: &str| {
        let answer = ureq::get(&format!("{repo}/statements{query}"))
            .set("Accept", accept)
            .call()?;
        let media = answer.header("Content-Type").unwrap().to_owned();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut answer.into_reader(), &mut bytes).unwrap();
        Ok::<_, Box<ureq::Error>>((media, bytes))
    };
    let lines = || {
        let (_, text) = read("application/n-quads", "").unwrap();
        let text = String::from_utf8(text).unwrap();
        let mut lines: Vec<_> = text.lines().map(str::to_owned).collect();
        lines.sort_unstable();
        lines
    };
    // A `PUT` gives the blank nodes new labels.
    let unlabelled = || {
        let hidden = |line: String| {
            let word = |w: &str| if w.starts_with("_:") { "_:" } else { w }.to_owned();
            line.split(' ').map(word).collect::<Vec<_>>().join(" ")
        };
        lines().into_iter().map(hidden).collect::<Vec<_>>()
    };
    let before = unlabelled();
    assert_eq!(before.len(), 6);
    for media in [
        "application/x-binary-rdf",
        "application/trix",
        "application/rdf+thrift",
    ] {
        // As RDF4J's client asks for the one it prefers.
        let accept = format!("application/n-triples;q=0.8, {media}, text/turtle;q=0.8");
        let (answered, bytes) = read(&accept, "").unwrap();
        assert_eq!(answered, media);
        send(media, &bytes, "?preserveNodeId=true").unwrap();
        assert_eq!(unlabelled(), before, "{media}");
        // One graph alone.
        let (_, one) = read(media, "?context=%3Curn%3Ag%3E").unwrap();
        assert!(one.len() < bytes.len(), "{media}");
    }
    // RDF/JSON has no graphs.
    let (media, json) = read("application/rdf+json", "?context=%3Curn%3Ag%3E").unwrap();
    assert_eq!(media, "application/rdf+json");
    send("application/rdf+json", &json, "?context=%3Curn%3Ag%3E").unwrap();
    assert_eq!(unlabelled(), before);

    let e = read("application/pdf, */*;q=0", "").unwrap_err();
    assert!(matches!(*e, ureq::Error::Status(406, _)), "{e}");
    let e = send("application/x-binary-rdf", &wire[..wire.len() - 1], "").unwrap_err();
    assert!(matches!(*e, ureq::Error::Status(400, _)), "{e}");
    assert_eq!(unlabelled(), before);
    // The blank nodes in a triple term are new ones too.
    send(
        "text/turtle",
        b"_:b <urn:says> <<( _:b <urn:p> _:b )>> .",
        "",
    )
    .unwrap();
    let now = lines();
    assert_eq!(now.len(), 1);
    assert!(!now[0].contains("_:b "), "{now:?}");
}

#[test]
fn statements_contexts_queries_and_namespaces() {
    let base = start(None);
    let protocol = get(&format!("{base}/protocol"));
    assert_eq!(protocol.trim(), "12");

    let repos = bindings(
        &ureq::get(&format!("{base}/repositories"))
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    );
    assert_eq!(repos.len(), 1);
    assert_eq!(repos[0]["id"]["value"], "kg");
    let repo = format!("{base}/repositories/kg");

    // Writes need the update token.
    let e = ureq::post(&format!("{repo}/statements"))
        .set("Content-Type", "text/turtle")
        .send_string("<urn:a> <urn:p> 1 .")
        .unwrap_err();
    assert!(matches!(e, ureq::Error::Status(401 | 403, _)), "{e}");

    write("POST", &format!("{repo}/statements"))
        .set("Content-Type", "text/turtle")
        .send_string("<urn:a> <urn:p> 1 . <urn:b> <urn:p> 2 .")
        .unwrap();
    write("POST", &format!("{repo}/statements?context=%3Curn%3Ag%3E"))
        .set("Content-Type", "application/n-triples")
        .send_string("<urn:c> <urn:p> \"three\" .\n")
        .unwrap();
    write("POST", &format!("{repo}/statements"))
        .set("Content-Type", "application/x-binary-rdf")
        .send_bytes(&binary_rdf(&[[
            Some("urn:d"),
            Some("urn:p"),
            Some("four"),
            Some("urn:h"),
        ]]))
        .unwrap();
    assert_eq!(size(&repo, ""), 4);
    assert_eq!(size(&repo, "?context=%3Curn%3Ag%3E"), 1);
    assert_eq!(size(&repo, "?context=null"), 2);

    let contexts = bindings(
        &ureq::get(&format!("{repo}/contexts"))
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    );
    let mut names: Vec<_> = contexts
        .iter()
        .map(|b| b["contextID"]["value"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["urn:g", "urn:h"]);

    // Queries, by GET and by form POST.
    let rows = bindings(
        &ureq::get(&format!(
            "{repo}?query=SELECT%20%3Fs%20WHERE%20%7B%20%3Fs%20%3Curn%3Ap%3E%201%20%7D"
        ))
        .set("Accept", "application/sparql-results+json")
        .call()
        .unwrap()
        .into_string()
        .unwrap(),
    );
    assert_eq!(rows[0]["s"]["value"], "urn:a");
    let ask = ureq::post(&repo)
        .set("Accept", "application/sparql-results+json")
        .send_form(&[("query", "ASK { GRAPH <urn:g> { ?s ?p ?o } }")])
        .unwrap()
        .into_string()
        .unwrap();
    assert!(ask.contains("true"), "{ask}");

    // Statements by pattern.
    let nt = ureq::get(&format!("{repo}/statements?subj=%3Curn%3Ac%3E"))
        .set("Accept", "application/n-quads")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert_eq!(nt.trim(), "<urn:c> <urn:p> \"three\" <urn:g> .");

    // SPARQL update through /statements, then removal by pattern.
    write("POST", &format!("{repo}/statements"))
        .send_form(&[("update", "INSERT DATA { <urn:e> <urn:p> 5 }")])
        .unwrap();
    assert_eq!(size(&repo, ""), 5);
    write(
        "DELETE",
        &format!("{repo}/statements?pred=%3Curn%3Ap%3E&context=null"),
    )
    .call()
    .unwrap();
    assert_eq!(size(&repo, ""), 2);

    // PUT replaces a context.
    write("PUT", &format!("{repo}/statements?context=%3Curn%3Ag%3E"))
        .set("Content-Type", "text/turtle")
        .send_string("<urn:x> <urn:p> 1 . <urn:y> <urn:p> 2 .")
        .unwrap();
    assert_eq!(size(&repo, "?context=%3Curn%3Ag%3E"), 2);
    assert_eq!(size(&repo, ""), 3);

    // Namespaces.
    write("PUT", &format!("{repo}/namespaces/ex"))
        .send_string("urn:ex:")
        .unwrap();
    assert_eq!(get(&format!("{repo}/namespaces/ex")), "urn:ex:");
    let prefixes = ureq::get(&format!("{repo}/namespaces"))
        .set("Accept", "application/sparql-results+json")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(
        prefixes.contains("\"ex\"") && prefixes.contains("\"rdf\""),
        "{prefixes}"
    );
    write("DELETE", &format!("{repo}/namespaces/ex"))
        .call()
        .unwrap();
    assert!(matches!(
        ureq::get(&format!("{repo}/namespaces/ex")).call(),
        Err(ureq::Error::Status(404, _))
    ));
}

#[test]
fn transactions_commit_and_roll_back() {
    let base = start(None);
    let repo = format!("{base}/repositories/kg");
    write("POST", &format!("{repo}/statements"))
        .set("Content-Type", "text/turtle")
        .send_string("<urn:a> <urn:p> 1 . <urn:a> <urn:q> 2 .")
        .unwrap();
    write("POST", &format!("{repo}/statements?context=%3Curn%3Ag%3E"))
        .set("Content-Type", "text/turtle")
        .send_string("<urn:a> <urn:p> 3 .")
        .unwrap();

    let begin = write("POST", &format!("{repo}/transactions"))
        .call()
        .unwrap();
    assert_eq!(begin.status(), 201);
    let txn = begin.header("Location").unwrap().to_owned();
    assert!(txn.starts_with(&format!("{repo}/transactions/")), "{txn}");

    write("PUT", &format!("{txn}?action=ADD"))
        .set("Content-Type", "text/turtle")
        .send_string("<urn:b> <urn:p> 4 .")
        .unwrap();
    // remove(urn:a, null, null, urn:g) as RDF4J's client sends it: a wildcard statement.
    write("PUT", &format!("{txn}?action=DELETE"))
        .set("Content-Type", "application/x-binary-rdf")
        .send_bytes(&binary_rdf(&[[
            Some("urn:a"),
            Some("http://www.openrdf.org/schema/sesame#wildcard"),
            Some("http://www.openrdf.org/schema/sesame#wildcard"),
            Some("urn:g"),
        ]]))
        .unwrap();
    // remove(null, urn:q, null, (Resource) null): only the default graph.
    write("PUT", &format!("{txn}?action=DELETE"))
        .set("Content-Type", "application/x-binary-rdf")
        .send_bytes(&binary_rdf(&[[
            Some("http://www.openrdf.org/schema/sesame#wildcard"),
            Some("urn:q"),
            Some("http://www.openrdf.org/schema/sesame#wildcard"),
            Some("http://rdf4j.org/schema/rdf4j#nil"),
        ]]))
        .unwrap();
    write("PUT", &format!("{txn}?action=UPDATE"))
        .send_form(&[("update", "INSERT DATA { <urn:c> <urn:p> 5 }")])
        .unwrap();
    // A query in the transaction, as the client sends it: an empty `query` in the URL.
    let ask = write("PUT", &format!("{txn}?action=QUERY&queryLn=SPARQL&query"))
        .set("Content-Type", "application/sparql-query; charset=utf-8")
        .set("Accept", "application/sparql-results+json")
        .send_string("ASK { <urn:a> <urn:p> 1 }")
        .unwrap()
        .into_string()
        .unwrap();
    assert!(ask.contains("true"), "{ask}");
    // Nothing shows before the commit.
    assert_eq!(size(&repo, ""), 3);
    write("PUT", &format!("{txn}?action=COMMIT"))
        .call()
        .unwrap();
    assert_eq!(size(&repo, ""), 3);
    assert_eq!(size(&repo, "?context=%3Curn%3Ag%3E"), 0);
    let rows = bindings(
        &ureq::post(&repo)
            .set("Accept", "application/sparql-results+json")
            .send_form(&[("query", "SELECT ?s WHERE { ?s ?p ?o } ORDER BY ?s")])
            .unwrap()
            .into_string()
            .unwrap(),
    );
    let subjects: Vec<_> = rows.iter().map(|r| r["s"]["value"].clone()).collect();
    assert_eq!(subjects, ["urn:a", "urn:b", "urn:c"]);
    // A committed transaction is gone.
    assert!(matches!(
        write("PUT", &format!("{txn}?action=COMMIT")).call(),
        Err(ureq::Error::Status(404, _))
    ));

    // Write rights are checked on every write, not only at begin.
    let txn = write("POST", &format!("{repo}/transactions"))
        .call()
        .unwrap()
        .header("Location")
        .unwrap()
        .to_owned();
    for (method, url) in [
        ("PUT", format!("{txn}?action=UPDATE&update=CLEAR%20ALL")),
        ("PUT", format!("{txn}?action=COMMIT")),
    ] {
        assert!(matches!(
            ureq::request(method, &url).call(),
            Err(ureq::Error::Status(401, _))
        ));
    }
    write("DELETE", &txn).call().unwrap();
    assert_eq!(size(&repo, ""), 3);

    // Rollback drops the changes.
    let txn = write("POST", &format!("{repo}/transactions"))
        .call()
        .unwrap()
        .header("Location")
        .unwrap()
        .to_owned();
    write("PUT", &format!("{txn}?action=ADD"))
        .set("Content-Type", "text/turtle")
        .send_string("<urn:never> <urn:p> 1 .")
        .unwrap();
    write("DELETE", &txn).call().unwrap();
    assert_eq!(size(&repo, ""), 3);
}

#[test]
fn namespaces_persist_with_a_location() {
    let dir = tripletrail_testdir::tempdir("rdf4j");
    let base = start(Some(dir.to_path_buf()));
    write("PUT", &format!("{base}/repositories/kg/namespaces/rinf"))
        .send_string("http://data.europa.eu/949/")
        .unwrap();
    let base = start(Some(dir.to_path_buf()));
    assert_eq!(
        get(&format!("{base}/repositories/kg/namespaces/rinf")),
        "http://data.europa.eu/949/"
    );
}

#[test]
fn queries_read_like_rdf4j() {
    let base = start(None);
    let repo = format!("{base}/repositories/kg");
    write("POST", &format!("{repo}/statements?context=%3Curn%3Ag%3E"))
        .set("Content-Type", "text/turtle")
        .send_string(
            "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
             <urn:a> rdfs:label \"a\" ; <urn:n> \"1\"^^<http://www.w3.org/2001/XMLSchema#int> .
             <urn:b> rdfs:label \"b\" .",
        )
        .unwrap();
    let select = |query: &str, extra: &[(&str, &str)]| -> Vec<Value> {
        let mut form = vec![("query", query)];
        form.extend_from_slice(extra);
        bindings(
            &ureq::post(&repo)
                // As RDF4J's client asks: CSV first, at the same weight as JSON.
                .set(
                    "Accept",
                    "text/csv;q=0.8, application/sparql-results+json;q=0.8, \
                     application/x-binary-rdf-results-table",
                )
                .send_form(&form)
                .unwrap()
                .into_string()
                .unwrap(),
        )
    };
    // The named graph is part of the default graph, rdfs: needs no declaration, and the
    // results keep their datatypes.
    let rows = select("SELECT ?n { ?s rdfs:label \"a\" ; <urn:n> ?n }", &[]);
    assert_eq!(
        rows[0]["n"]["datatype"],
        "http://www.w3.org/2001/XMLSchema#int"
    );
    // baseURI, and a binding of a variable the query does not select.
    let rows = select(
        "SELECT ?s { ?s rdfs:label ?l }",
        &[("baseURI", "urn:x"), ("$l", "\"b\"")],
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["s"]["value"], "urn:b");
    let rows = select("SELECT ?l { <b> rdfs:label ?l }", &[("baseURI", "urn:b")]);
    assert_eq!(
        rows[0]["l"]["value"], "b",
        "<b> resolves against baseURI urn:b"
    );
    // A dataset: only default graphs, so no named ones.
    let rows = select("SELECT ?s { ?s ?p ?o }", &[("default-graph-uri", "null")]);
    assert!(rows.is_empty());
    let rows = select(
        "SELECT ?g { GRAPH ?g { ?s ?p ?o } }",
        &[("default-graph-uri", "urn:g")],
    );
    assert!(rows.is_empty());
    // A query's own FROM is kept.
    let rows = select("SELECT ?s FROM <urn:none> { ?s ?p ?o }", &[]);
    assert!(rows.is_empty());

    // Errors name their RDF4J type, which the client maps to its exceptions.
    let error = |r: Result<ureq::Response, ureq::Error>| match r {
        Err(ureq::Error::Status(_, r)) => r.into_string().unwrap(),
        other => panic!("{other:?}"),
    };
    assert!(
        error(ureq::post(&repo).send_form(&[("query", "SELECT {")]))
            .starts_with("MALFORMED QUERY:")
    );
    assert!(
        error(
            write("POST", &format!("{repo}/statements"))
                .set("Content-Type", "text/turtle")
                .send_string("bad")
        )
        .starts_with("MALFORMED DATA:")
    );
    assert!(
        error(write("POST", &format!("{repo}/statements")).send_form(&[
            ("update", "DELETE WHERE { ?s ?p ?o }"),
            ("using-graph-uri", "urn:g")
        ]))
        .contains("not supported")
    );
}

/// The values a prepared update gives its variables (`$name=`, #2083) are bound, sent alone or
/// in a transaction: a `DELETE` with a bound subject removes that subject's triples only.
#[test]
#[allow(clippy::result_large_err)] // the test's closures return ureq's own error
fn an_update_s_bindings_are_bound() {
    let base = start(None);
    let repo = format!("{base}/repositories/kg");
    let statements = format!("{repo}/statements");
    let triples = || {
        let mut rows: Vec<String> = bindings(
            &ureq::post(&repo)
                .set("Accept", "application/sparql-results+json")
                .send_form(&[("query", "SELECT * { ?s ?p ?o }")])
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .iter()
        .map(|r| {
            ["s", "p", "o"]
                .map(|v| r[v]["value"].as_str().unwrap().to_owned())
                .join(" ")
        })
        .collect();
        rows.sort();
        rows
    };
    let update = |form: &[(&str, &str)]| write("POST", &statements).send_form(form);
    let refused = |answer: Result<ureq::Response, ureq::Error>| match answer {
        Err(ureq::Error::Status(400, r)) => r.into_string().unwrap(),
        other => panic!("{other:?}"),
    };
    update(&[(
        "update",
        "INSERT DATA { <urn:a> <urn:p> 1 . <urn:b> <urn:p> 2 . <urn:c> <urn:p> 3 }",
    )])
    .unwrap();
    // A value of a variable that the update does not have is ignored, as on RDF4J.
    let delete = "DELETE { ?s ?p ?o } WHERE { ?s ?p ?o }";
    let answer = update(&[("update", delete), ("$s", "<urn:a>"), ("$other", "1")]).unwrap();
    assert_eq!(answer.status(), 204);
    assert_eq!(triples(), ["urn:b urn:p 2", "urn:c urn:p 3"]);
    update(&[
        ("update", "INSERT { <urn:d> <urn:p> ?v } WHERE {}"),
        ("$v", "\"x\""),
    ])
    .unwrap();
    assert_eq!(
        triples(),
        ["urn:b urn:p 2", "urn:c urn:p 3", "urn:d urn:p x"]
    );
    // With the update as the body, its values are in the URL.
    write("POST", &statements)
        .query("$s", "<urn:d>")
        .set("Content-Type", "application/sparql-update")
        .send_string("DELETE WHERE { ?s ?p ?o }")
        .unwrap();
    assert_eq!(triples(), ["urn:b urn:p 2", "urn:c urn:p 3"]);
    // A value that cannot be bound refuses the update rather than run it unbound.
    for value in ["_:b", "nonsense"] {
        let error = refused(update(&[("update", delete), ("$s", value)]));
        assert!(error.starts_with("MALFORMED QUERY: "), "{error}");
    }
    assert_eq!(triples().len(), 2);

    // In a transaction, each update has values of its own for variables of the same name.
    let begin = || {
        write("POST", &format!("{repo}/transactions"))
            .call()
            .unwrap()
            .header("Location")
            .unwrap()
            .to_owned()
    };
    let commit = |transaction: &str| {
        write("PUT", &format!("{transaction}?action=COMMIT"))
            .call()
            .unwrap();
    };
    let transaction = begin();
    let step = |form: &[(&str, &str)]| {
        write("PUT", &format!("{transaction}?action=UPDATE")).send_form(form)
    };
    step(&[("update", delete), ("$s", "<urn:b>")]).unwrap();
    step(&[
        ("update", "INSERT { ?s <urn:q> ?v } WHERE {}"),
        ("$s", "<urn:e>"),
        ("$v", "5"),
    ])
    .unwrap();
    refused(step(&[("update", delete), ("$s", "_:b")]));
    assert_eq!(triples(), ["urn:b urn:p 2", "urn:c urn:p 3"]);
    commit(&transaction);
    assert_eq!(triples(), ["urn:c urn:p 3", "urn:e urn:q 5"]);
    // As RDF4J's client sends it: the update as the body, the values in the URL.
    let transaction = begin();
    write("PUT", &transaction)
        .query("action", "UPDATE")
        .query("$s", "<urn:c>")
        .set("Content-Type", "application/sparql-update")
        .send_string(delete)
        .unwrap();
    commit(&transaction);
    assert_eq!(triples(), ["urn:e urn:q 5"]);
}

/// The blank nodes in a triple term are those of the statements around it (#2520).
#[test]
fn a_triple_term_shares_the_blank_nodes_of_its_upload() {
    let repo = format!("{}/repositories/kg", start(None));
    for query in ["", "?preserveNodeId=true"] {
        for _ in 0..2 {
            write("POST", &format!("{repo}/statements{query}"))
                .set("Content-Type", "text/turtle")
                .send_string("_:b <urn:says> <<( _:b <urn:p> <<( <urn:a> <urn:p> _:b )>> )>> .")
                .unwrap();
        }
    }
    let text = get(&format!("{repo}/statements"));
    let mut labels: Vec<&str> = text
        .lines()
        .map(|line| {
            let label = line.split(' ').next().unwrap();
            assert_eq!(line.matches(label).count(), 3, "{line}");
            label
        })
        .collect();
    labels.sort_unstable();
    labels.dedup();
    // New ones each time, and the one that was to be kept.
    assert_eq!(labels.len(), 3, "{text}");
    assert!(labels.contains(&"_:b"), "{text}");
}

#[test]
fn compressed_uploads_and_fresh_blank_nodes() {
    use std::io::Write;
    let base = start(None);
    let repo = format!("{base}/repositories/kg");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(b"_:x <urn:p> \"1\" .\n").unwrap();
    let gz = gz.finish().unwrap();
    for _ in 0..2 {
        write("POST", &format!("{repo}/statements"))
            .set("Content-Type", "application/n-triples")
            .send_bytes(&gz)
            .unwrap();
    }
    // Each upload's _:x is a new blank node, as on RDF4J.
    let count = bindings(
        &ureq::post(&repo)
            .set("Accept", "application/sparql-results+json")
            .send_form(&[("query", "SELECT (COUNT(DISTINCT ?s) AS ?n) { ?s ?p ?o }")])
            .unwrap()
            .into_string()
            .unwrap(),
    );
    assert_eq!(count[0]["n"]["value"], "2");
}

/// Enterprise #289: without `--max-upload`, a small upload that unpacks to much is refused
/// before it fills the memory.
#[test]
fn a_small_upload_may_not_unpack_to_much() {
    use std::io::Write;
    let base = start(None);
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let lines = vec![b'\n'; 1 << 20];
    for _ in 0..257 {
        gz.write_all(&lines).unwrap();
    }
    let gz = gz.finish().unwrap();
    assert!(gz.len() < 2 << 20);
    // The same twice packed: what comes out of the first time packs no further.
    let mut twice = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    twice.write_all(&gz).unwrap();
    let twice = twice.finish().unwrap();
    for (body, encoding) in [(&gz, "identity"), (&gz, "gzip"), (&twice, "gzip")] {
        let r = write("POST", &format!("{base}/repositories/kg/statements"))
            .set("Content-Type", "text/turtle")
            .set("Content-Encoding", encoding)
            .send_bytes(body);
        let Err(ureq::Error::Status(code, r)) = r else {
            panic!("{encoding}: {r:?}");
        };
        let text = r.into_string().unwrap();
        assert_eq!(code, 413, "{text}");
        assert!(text.contains("268435456 bytes"), "{text}");
    }
}

/// A request sent with `Expect: 100-continue` and answered without its body being read (RDF4J's
/// client begins transactions so) must not spoil the next request on the connection.
#[test]
fn unread_expected_bodies_keep_the_connection_usable() {
    use std::io::{BufRead, BufReader, Read, Write};
    let base = start(None);
    let address = base
        .trim_start_matches("http://")
        .trim_end_matches("/rdf4j-server");
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let body = "isolation-level=http%3A%2F%2Fwww.openrdf.org%2Fschema%2Fsesame%23SNAPSHOT_READ";
    write!(
        stream,
        "POST /rdf4j-server/repositories/kg/transactions HTTP/1.1\r\nHost: localhost\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\
         Expect: 100-continue\r\n\r\n",
        body.len()
    )
    .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    // The server asks for the body (or answers); a client that got a final answer first
    // would not send it, so send it only after a 100.
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    if line.contains("100") {
        let mut blank = String::new();
        while blank != "\r\n" {
            blank.clear();
            reader.read_line(&mut blank).unwrap();
        }
        stream.write_all(body.as_bytes()).unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
    }
    // No token: refused, whatever was read.
    assert!(line.starts_with("HTTP/1.1 4"), "{line}");
    let mut length = 0;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        if header == "\r\n" {
            break;
        }
        if let Some(v) = header.to_ascii_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse().unwrap();
        }
    }
    let mut skip = vec![0; length];
    reader.read_exact(&mut skip).unwrap();
    write!(
        stream,
        "GET /rdf4j-server/protocol HTTP/1.1\r\nHost: localhost\r\n\r\n"
    )
    .unwrap();
    let mut status = String::new();
    reader.read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");
}

/// A `$name` value reaches every place that names the variable, a sub-select that does not
/// select it too, as on RDF4J and GraphDB (#2285).
#[test]
fn a_bound_value_reaches_sub_selects() {
    let base = start(None);
    let kg = format!("{base}/repositories/kg");
    let update = |url: &str, method: &str, text: &str, id: Option<&str>| {
        let mut request = write(method, url).set("Content-Type", "application/sparql-update");
        if let Some(id) = id {
            request = request.query("$id", id);
        }
        request.send_string(text).unwrap();
    };
    let statements = format!("{kg}/statements");
    update(
        &statements,
        "POST",
        "INSERT DATA { <urn:a> <urn:id> \"1\" . <urn:b> <urn:id> \"2\" . <urn:c> <urn:id> \"3\" }",
        None,
    );
    let begin = || {
        let begun = write("POST", &format!("{kg}/transactions")).call().unwrap();
        begun.header("Location").unwrap().to_owned()
    };
    let transaction = begin();
    for query in [
        "SELECT ?x { { SELECT ?x { ?x <urn:id> ?id } } }",
        "SELECT ?x { { SELECT ?x { ?x <urn:id> ?v FILTER(?v = ?id) } } }",
        "SELECT ?x { ?x <urn:id> ?id }",
        "SELECT ?x { ?x <urn:id> ?v { SELECT ?x { ?x <urn:id> ?id } LIMIT 5 } }",
    ] {
        let csv = |request: ureq::Request| {
            let request = request.set("Accept", "text/csv").query("$id", "\"1\"");
            request.query("query", query)
        };
        let alone = csv(ureq::get(&kg)).call().unwrap().into_string().unwrap();
        assert_eq!(alone, "x\r\nurn:a\r\n", "{query}");
        let within = csv(write("PUT", &format!("{transaction}?action=QUERY")))
            .set("Content-Type", "application/x-www-form-urlencoded")
            .send_string("")
            .unwrap();
        assert_eq!(within.into_string().unwrap(), alone, "{query}");
    }
    // Updates too, alone and in a transaction.
    let delete = "DELETE { ?x <urn:id> ?v } WHERE { ?x <urn:id> ?v \
                  { SELECT ?x { ?x <urn:id> ?w FILTER(?w = ?id) } } }";
    update(&statements, "POST", delete, Some("\"1\""));
    assert_eq!(size(&kg, ""), 2);
    update(
        &format!("{transaction}?action=UPDATE"),
        "PUT",
        delete,
        Some("\"2\""),
    );
    write("PUT", &format!("{transaction}?action=COMMIT"))
        .call()
        .unwrap();
    assert_eq!(size(&kg, ""), 1);
}

/// After a commit that fails, the client's rollback is answered as for any transaction (#2284).
#[test]
fn a_failed_commit_can_be_rolled_back() {
    let base = start(None);
    let kg = format!("{base}/repositories/kg");
    let code = |request: Result<ureq::Response, ureq::Error>| match request {
        Ok(r) => (r.status(), String::new()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    };
    let begun = write("POST", &format!("{kg}/transactions")).call().unwrap();
    let txn = begun.header("Location").unwrap().to_owned();
    let update = |text: &str| {
        code(
            write("PUT", &format!("{txn}?action=UPDATE"))
                .set("Content-Type", "application/sparql-update")
                .send_string(text),
        )
    };
    let act = |action: &str| code(write("PUT", &format!("{txn}?action={action}")).call());
    // What the commit would refuse for its text alone is refused at once.
    let (status, said) = update("LOAD <http://localhost:1/x>");
    assert!(
        status == 400 && said.contains("LOAD is not supported"),
        "{said}"
    );
    assert_eq!(update("INSERT DATA { <urn:x> <urn:p> 1 }").0, 200);
    // Only the data tells that there is no such graph.
    assert_eq!(update("COPY <urn:none> TO <urn:b>").0, 200);
    let (status, said) = act("COMMIT");
    assert!((400..500).contains(&status), "{status} {said}");
    assert_eq!(size(&kg, ""), 0);
    // Only a rollback is left, and it succeeds.
    let (status, said) = act("COMMIT");
    assert!(status == 409 && said.contains("roll it back"), "{said}");
    assert_eq!(update("INSERT DATA { <urn:x> <urn:p> 1 }").0, 409);
    assert_eq!(act("PING").0, 200);
    assert_eq!(code(write("DELETE", &txn).call()).0, 204);
    assert_eq!(code(write("DELETE", &txn).call()).0, 404);
    assert_eq!(size(&kg, ""), 0);
}

/// The Graph Store Protocol at RDF4J's addresses (#2286).
#[test]
fn graph_store_at_the_repository() {
    let base = start(None);
    let kg = format!("{base}/repositories/kg");
    let root = kg.replace("/rdf4j-server", "");
    let put = |method: &str, url: &str, body: &str| {
        write(method, url)
            .set("Content-Type", "text/turtle")
            .send_string(body)
            .unwrap()
            .status()
    };
    let read = |url: &str| match ureq::get(url).set("Accept", "application/n-triples").call() {
        Ok(r) => r.into_string().unwrap().lines().count(),
        Err(ureq::Error::Status(404, _)) => 0,
        Err(e) => panic!("{e}"),
    };
    let service = format!("{root}/rdf-graphs/service");
    let g1 = format!("{service}?graph=urn:g1");
    let default = format!("{service}?default");
    assert_eq!(put("PUT", &g1, "<urn:a> <urn:b> 1, 2 ."), 201);
    assert_eq!(put("PUT", &g1, "<urn:a> <urn:b> 1 ."), 204);
    assert_eq!(put("POST", &g1, "<urn:a> <urn:b> 3 ."), 204);
    assert_eq!(put("POST", &default, "<urn:d> <urn:b> 1 ."), 204);
    assert_eq!((read(&g1), read(&default)), (2, 1));
    assert_eq!(size(&kg, "?context=%3Curn:g1%3E"), 2);
    // Named by the address itself.
    let named = format!("{root}/rdf-graphs/lines");
    assert_eq!(put("PUT", &named, "<urn:l> <urn:b> 1 ."), 201);
    assert_eq!(read(&named), 1);
    let query = format!("SELECT ?s {{ GRAPH <{named}> {{ ?s ?p ?o }} }}");
    let found = ureq::get(&kg)
        .set("Accept", "text/csv")
        .query("query", &query)
        .call()
        .unwrap();
    assert_eq!(found.into_string().unwrap(), "s\r\nurn:l\r\n");
    for url in [&g1, &named, &default] {
        assert_eq!(write("DELETE", url).call().unwrap().status(), 204);
        assert_eq!(read(url), 0);
    }
    assert_eq!(size(&kg, ""), 0);
    // A graph must be named, and a write needs the token.
    for (request, status) in [
        (ureq::get(&service), 400),
        (write("DELETE", &service), 400),
        (ureq::delete(&g1), 401),
        (ureq::get(&g1), 404),
    ] {
        let Err(ureq::Error::Status(code, _)) = request.call() else {
            panic!("{status}")
        };
        assert_eq!(code, status);
    }
}

/// A dataset called `api` or `ogc` has the RDF4J API's plain errors (#2290).
#[test]
fn errors_are_plain_whatever_the_dataset_is_called() {
    let server = Server::bind("127.0.0.1:0", Vec::new(), Options::default()).unwrap();
    for name in ["api", "ogc", "kg"] {
        server
            .handle()
            .attach(name, Engine::new_tripletrail(), None);
    }
    let base = format!("http://{}", server.address());
    server.spawn();
    let refused = |request: Result<ureq::Response, ureq::Error>| {
        let Err(ureq::Error::Status(400, r)) = request else {
            panic!("not refused")
        };
        let media = r.content_type().to_owned();
        (media, r.into_string().unwrap())
    };
    let of = |repo: &str| {
        let upload = ureq::post(&format!("{base}/{repo}/statements"))
            .set("Content-Type", "text/turtle")
            .send_string("<urn:a> <urn:b> .");
        let query = ureq::get(&format!("{base}/{repo}")).query("query", "SELEC");
        (refused(upload), refused(query.call()))
    };
    let plain = of("repositories/kg");
    assert_eq!(plain.0.0, "text/plain");
    assert!(plain.0.1.starts_with("MALFORMED DATA"), "{plain:?}");
    for repo in [
        "repositories/api",
        "repositories/ogc",
        "rdf4j-server/repositories/ogc",
    ] {
        assert_eq!(of(repo), plain, "{repo}");
    }
    // The REST API's stay JSON.
    let Err(ureq::Error::Status(404, r)) = ureq::get(&format!("{base}/kg/api/v1/None")).call()
    else {
        panic!()
    };
    assert_eq!(r.content_type(), "application/problem+json");
}

/// `infer=false` leaves out the graph of a kept entailment (#1772), and GraphDB's names for
/// the asserted and the inferred statements work in `FROM`.
#[test]
fn infer_false_reads_the_asserted_statements_only() {
    let server = Server::bind(
        "127.0.0.1:0",
        Vec::new(),
        Options {
            threads: 2,
            update_token: Some(TOKEN.to_owned()),
            ..Options::default()
        },
    )
    .unwrap();
    let engine = Engine::new_tripletrail();
    engine
        .update(
            "PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> INSERT DATA {
               <urn:Painting> rdfs:subClassOf <urn:Object> .
               <urn:painter> rdfs:subPropertyOf <urn:creator> .
               <urn:p1> a <urn:Painting> .
               GRAPH <urn:g> { <urn:p1> <urn:painter> <urn:anna> } }",
        )
        .unwrap();
    let inferred =
        tripletrail::oxigraph::model::NamedNode::new_unchecked("urn:tripletrail:inferred");
    engine.set_rdfs_entailment(Some(inferred)).unwrap();
    server.handle().attach("kg", engine, None);
    // The same data without a kept entailment.
    let plain = Engine::new_tripletrail();
    plain
        .update("INSERT DATA { <urn:p1> a <urn:Painting> }")
        .unwrap();
    server.handle().attach("plain", plain, None);
    let base = format!("http://{}/repositories", server.address());
    server.spawn();

    let ask = |id: &str, query: &str, params: &[(&str, &str)]| -> String {
        let mut request = ureq::get(&format!("{base}/{id}"))
            .set("Accept", "text/csv")
            .query("query", query);
        for (k, v) in params {
            request = request.query(k, v);
        }
        let body = request.call().unwrap().into_string().unwrap();
        body.lines().skip(1).collect::<Vec<_>>().join(" ")
    };
    let no = [("infer", "false")];
    let count = "SELECT (COUNT(*) AS ?n) { <urn:p1> ?p ?o }";
    // p1 is a Painting and has a painter; inferred: it is an Object and has a creator.
    assert_eq!(ask("kg", count, &[]), "4");
    assert_eq!(ask("kg", count, &[("infer", "true")]), "4");
    assert_eq!(ask("kg", count, &no), "2");
    assert_eq!(ask("plain", count, &no), "1");

    // The nearest class and the children of a class (#2292), whatever is read.
    for params in [&[][..], &no] {
        let class = "SELECT ?t { <urn:p1> sesame:directType ?t }";
        assert_eq!(ask("kg", class, params), "urn:Painting");
        let children = "SELECT ?c { ?c sesame:directSubClassOf <urn:Object> }";
        assert_eq!(ask("kg", children, params), "urn:Painting");
    }

    // The named graphs too, whether the query names them or not.
    let graphs = "SELECT DISTINCT ?g { GRAPH ?g { <urn:p1> ?p ?o } } ORDER BY ?g";
    assert_eq!(ask("kg", graphs, &[]), "urn:g urn:tripletrail:inferred");
    assert_eq!(ask("kg", graphs, &no), "urn:g");
    let from =
        "SELECT (COUNT(*) AS ?n) FROM <urn:g> FROM <urn:tripletrail:inferred> { <urn:p1> ?p ?o }";
    assert_eq!(ask("kg", from, &[]), "3");
    assert_eq!(ask("kg", from, &no), "1");
    assert_eq!(
        ask(
            "kg",
            count,
            &[
                ("infer", "false"),
                ("default-graph-uri", "urn:tripletrail:inferred")
            ]
        ),
        "0"
    );

    // GraphDB's names, in full or with a prefix, and as a parameter.
    let of = |graph: &str| {
        format!(
            "PREFIX onto: <http://www.ontotext.com/> \
             SELECT (COUNT(*) AS ?n) FROM {graph} {{ <urn:p1> ?p ?o }}"
        )
    };
    assert_eq!(ask("kg", &of("onto:explicit"), &[]), "2");
    assert_eq!(ask("kg", &of("onto:implicit"), &[]), "2");
    assert_eq!(ask("kg", &of("onto:implicit"), &no), "0");
    assert_eq!(
        ask("kg", &of("<http://www.ontotext.com/explicit>"), &[]),
        "2"
    );
    assert_eq!(ask("kg", &of("onto:explicit FROM onto:implicit"), &[]), "4");
    assert_eq!(ask("plain", &of("onto:explicit"), &[]), "1");
    assert_eq!(ask("plain", &of("onto:implicit"), &[]), "0");
    let explicit = [("default-graph-uri", "http://www.ontotext.com/explicit")];
    assert_eq!(ask("kg", count, &explicit), "2");
    // With another graph, the statements of that graph that came about so (#2289).
    assert_eq!(ask("kg", &of("onto:explicit FROM <urn:g>"), &[]), "1");
    assert_eq!(ask("kg", &of("<urn:g> FROM onto:explicit"), &no), "1");
    assert_eq!(ask("kg", &of("onto:implicit FROM <urn:g>"), &[]), "0");
    assert_eq!(
        ask(
            "kg",
            &of("onto:explicit FROM onto:implicit FROM <urn:g>"),
            &[]
        ),
        "1"
    );
    // RDF4J's names for the default graph alone.
    for nil in [
        "sesame:nil",
        "<http://www.openrdf.org/schema/sesame#nil>",
        "<http://rdf4j.org/schema/rdf4j#nil>",
    ] {
        assert_eq!(ask("kg", &of(nil), &[]), "1", "{nil}");
        assert_eq!(ask("kg", &of(&format!("{nil} FROM <urn:g>")), &[]), "2");
        assert_eq!(
            ask("kg", &of(&format!("{nil} FROM onto:explicit")), &no),
            "1"
        );
    }
    let nil = "http://www.openrdf.org/schema/sesame#nil";
    assert_eq!(ask("kg", count, &[("default-graph-uri", nil)]), "1");
    // GraphDB's other special graphs are refused by name.
    for (query, name) in [
        (of("onto:disable-sameAs"), "FROM onto:disable-sameAs"),
        (of("onto:count"), "FROM onto:count"),
        (of("NAMED onto:explicit"), "FROM NAMED onto:explicit"),
        (
            "SELECT * { { SELECT ?s { GRAPH <http://www.ontotext.com/explicit> { ?s ?p ?o } } } }"
                .to_owned(),
            "GRAPH onto:explicit",
        ),
    ] {
        let refused = ureq::get(&format!("{base}/kg"))
            .query("query", &query)
            .call();
        let Err(ureq::Error::Status(400, r)) = refused else {
            panic!("{query}")
        };
        let said = r.into_string().unwrap();
        assert!(
            said.starts_with("MALFORMED QUERY: ") && said.contains(name),
            "{said}"
        );
    }

    // The size is that of the asserted statements (#2263).
    let kg = format!("{base}/kg");
    assert_eq!(size(&kg, ""), 4);
    assert_eq!(size(&kg, "?infer=false"), 4);
    assert_eq!(size(&kg, "?context=null"), 3);
    assert_eq!(size(&kg, "?context=%3Curn:g%3E"), 1);
    assert_eq!(size(&kg, "?context=%3Curn:tripletrail:inferred%3E"), 2);
    assert_eq!(size(&format!("{base}/plain"), ""), 1);

    let lines = |query: &str| {
        ureq::get(&format!("{base}/kg/statements?subj=%3Curn:p1%3E{query}"))
            .set("Accept", "application/n-triples")
            .call()
            .unwrap()
            .into_string()
            .unwrap()
            .lines()
            .count()
    };
    assert_eq!(lines(""), 4);
    assert_eq!(lines("&infer=true"), 4);
    assert_eq!(lines("&infer=false"), 2);
    assert_eq!(
        lines("&infer=false&context=%3Curn:tripletrail:inferred%3E"),
        0
    );

    // In a transaction as well.
    let begun = write("POST", &format!("{base}/kg/transactions"))
        .call()
        .unwrap();
    let location = begun.header("Location").unwrap().to_owned();
    let n = write("PUT", &format!("{location}?action=QUERY&infer=false"))
        .set("Accept", "text/csv")
        .set("Content-Type", "application/sparql-query")
        .send_string(count)
        .unwrap()
        .into_string()
        .unwrap();
    assert_eq!(n.lines().nth(1), Some("2"));
}
