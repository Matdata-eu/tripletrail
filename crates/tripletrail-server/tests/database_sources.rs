//! Facade-X database sources on a server (#216): the administrator's connections and shared
//! tables, read live by queries.

#![cfg(feature = "postgres")]

#[path = "support/listening.rs"]
mod listening;

use std::time::Duration;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::NamedNode;
use tripletrail_server::database_sources::{DatabaseSource, DatabaseSources};
use tripletrail_server::{Options, Server, WorkspaceOptions};

fn serve(sources: DatabaseSources) -> String {
    let engine = Engine::new().unwrap();
    engine
        .load(
            RdfFormat::NTriples,
            "<http://ex/s1> <http://ex/code> \"OSL\" .\n".as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 4,
            database_sources: sources,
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
    let q = format!("PREFIX xyz: <http://sparql.xyz/facade-x/data/>\n{q}");
    let r = ureq::get(&format!("{base}/kg/query"))
        .query("query", &q)
        .set("Accept", "text/tab-separated-values")
        .call();
    let r = match r {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    (r.status(), r.into_string().unwrap())
}

#[test]
fn a_server_without_database_sources_reads_none() {
    let base = serve(DatabaseSources::default());
    let (status, body) = query(
        &base,
        "SELECT ?c WHERE { SERVICE <x-sparql-anything:table=station,database=rail> { ?r xyz:code ?c } }",
    );
    assert_ne!(status, 200, "{body}");
}

#[test]
#[ignore = "needs TRIPLETRAIL_TEST_POSTGRES, a PostgreSQL database it may write a table to"]
fn queries_read_the_shared_tables() {
    let url = std::env::var("TRIPLETRAIL_TEST_POSTGRES").expect("set TRIPLETRAIL_TEST_POSTGRES");
    let mut client = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    client
        .batch_execute(
            "DROP TABLE IF EXISTS fx_srv_station; \
             CREATE TABLE fx_srv_station (code text, km numeric); \
             INSERT INTO fx_srv_station VALUES ('OSL', 0), ('LLS', 21.5); \
",
        )
        .unwrap();
    let mut connections = std::collections::HashMap::new();
    connections.insert("rail".to_owned(), DatabaseSource { url: url.clone() });
    let base = serve(DatabaseSources {
        connections,
        timeout: Duration::from_secs(1),
        max_rows: 1,
        max_bytes: 10_000,
        sessions: 3,
        graphs: vec![(
            NamedNode::new("http://ex/stations").unwrap(),
            NamedNode::new("x-sparql-anything:table=fx_srv_station,database=rail").unwrap(),
        )],
        ..DatabaseSources::default()
    });
    let service = |options: &str, pattern: &str| {
        format!("SELECT ?c WHERE {{ SERVICE <x-sparql-anything:{options}> {{ {pattern} }} }}")
    };
    let sql = |sql: &str| {
        format!(
            "SELECT ?c WHERE {{ SERVICE <x-sparql-anything:database=rail> {{ \
             <http://sparql.xyz/facade-x/engine/properties> \
             <http://sparql.xyz/facade-x/engine/sql> \"{sql}\" . ?r xyz:code ?c }} }}"
        )
    };

    // A shared table, joined to local data (a bind join: one row read, within the cap).
    let (status, body) = query(
        &base,
        "SELECT ?c WHERE { ?s <http://ex/code> ?c \
         SERVICE <x-sparql-anything:table=fx_srv_station,database=rail> { ?r xyz:code ?c } }",
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body.lines().nth(1), Some("\"OSL\""), "{body}");
    // The whole table is two rows: over the server's cap.
    let (status, body) = query(
        &base,
        &service("table=fx_srv_station,database=rail", "?r xyz:code ?c"),
    );
    assert_ne!(status, 200);
    assert!(body.contains("more than 1 rows"), "{body}");

    // A named virtual graph reads its SERVICE; another graph name reads the store.
    let (status, body) = query(
        &base,
        "SELECT ?c WHERE { GRAPH <http://ex/stations> { ?r xyz:code ?c FILTER(?c = \"LLS\") } }",
    );
    assert_eq!(body.lines().nth(1), Some("\"LLS\""), "{status} {body}");
    let (status, body) = query(
        &base,
        "SELECT ?c WHERE { GRAPH <http://ex/other> { ?r xyz:code ?c } }",
    );
    assert_eq!((status, body.lines().count()), (200, 1), "{body}");

    // With a LIMIT, only that many rows are read: within the cap.
    let (status, body) = query(
        &base,
        &format!(
            "{} LIMIT 1",
            service("table=fx_srv_station,database=rail", "?r xyz:code ?c")
        ),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body.lines().count(), 2, "{body}");
    // So does a LIMIT inside the SERVICE.
    let (status, body) = query(
        &base,
        &service(
            "table=fx_srv_station,database=rail",
            "SELECT ?c WHERE { ?r xyz:code ?c } LIMIT 1",
        ),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body.lines().count(), 2, "{body}");

    // A connection must be named and be the server's; files are not read.
    for (options, error) in [
        ("table=fx_srv_station", "database=<name>"),
        (
            "table=fx_srv_station,database=nope",
            "not one of the server's",
        ),
        ("location=/etc/hostname", "outside"),
    ] {
        let (status, body) = query(&base, &service(options, "?r ?p ?c"));
        assert_ne!(status, 200, "{options}");
        assert!(body.contains(error), "{options}: {body}");
    }
    // sql= queries, read-only and within the timeout.
    let (status, body) = query(
        &base,
        "SELECT ?c WHERE { SERVICE <x-sparql-anything:database=rail> { \
         <http://sparql.xyz/facade-x/engine/properties> <http://sparql.xyz/facade-x/engine/sql> \
         \"SELECT code FROM fx_srv_station WHERE km > 1\" . ?r xyz:code ?c } }",
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body.lines().nth(1), Some("\"LLS\""), "{body}");
    let (status, body) = query(
        &base,
        "SELECT ?c WHERE { SERVICE <x-sparql-anything:database=rail> { \
         <http://sparql.xyz/facade-x/engine/properties> <http://sparql.xyz/facade-x/engine/sql> \
         \"SELECT 'x' AS code FROM pg_sleep(3)\" . ?r xyz:code ?c } }",
    );
    assert_ne!(status, 200);
    assert!(body.contains("statement timeout"), "{body}");
    let (status, body) = query(
        &base,
        "SELECT ?c WHERE { SERVICE <x-sparql-anything:database=rail> { \
         <http://sparql.xyz/facade-x/engine/properties> <http://sparql.xyz/facade-x/engine/sql> \
         \"WITH w AS (INSERT INTO fx_srv_station VALUES ('BAD', 1) RETURNING code) SELECT code FROM w\" . ?r xyz:code ?c } }",
    );
    assert_ne!(status, 200, "{body}");
    // SQL that switches the timeout off is still cancelled at it.
    let started = std::time::Instant::now();
    let (status, body) = query(
        &base,
        "SELECT ?c WHERE { SERVICE <x-sparql-anything:database=rail> { \
         <http://sparql.xyz/facade-x/engine/properties> <http://sparql.xyz/facade-x/engine/sql> \
         \"SELECT set_config('statement_timeout', '0', true) || pg_sleep(4)::text AS code\" . \
         ?r xyz:code ?c } }",
    );
    assert_ne!(status, 200, "{body}");
    assert!(body.contains("statement timeout"), "{body}");
    assert!(started.elapsed() < Duration::from_secs(3), "{body}");
    // The cancel does not reach the calls after it: the next one, and one that waited
    // behind it for the session, both run.
    let (status, body) = query(&base, &sql("SELECT pg_sleep(0.5)::text || 'OSL' AS code"));
    assert_eq!(body.lines().nth(1), Some("\"OSL\""), "{status} {body}");
    let slow = {
        let (base, q) = (base.clone(), sql("SELECT pg_sleep(3)::text AS code"));
        std::thread::spawn(move || query(&base, &q))
    };
    std::thread::sleep(Duration::from_millis(300));
    let (status, body) = query(&base, &sql("SELECT pg_sleep(0.5)::text || 'LLS' AS code"));
    assert_eq!(body.lines().nth(1), Some("\"LLS\""), "{status} {body}");
    assert!(slow.join().unwrap().1.contains("statement timeout"));
    // Calls at once run on sessions of their own, up to the server's limit.
    let started = std::time::Instant::now();
    let calls: Vec<_> = (0..3)
        .map(|_| {
            let (base, q) = (
                base.clone(),
                sql("SELECT pg_sleep(0.6)::text || 'OSL' AS code"),
            );
            std::thread::spawn(move || query(&base, &q))
        })
        .collect();
    for call in calls {
        let (status, body) = call.join().unwrap();
        assert_eq!(body.lines().nth(1), Some("\"OSL\""), "{status} {body}");
    }
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
    // Bytes are capped as they arrive.
    let (status, body) = query(&base, &sql("SELECT repeat('x', 20000) AS code"));
    assert_ne!(status, 200, "{body}");
    assert!(body.contains("more than 10000 bytes"), "{body}");
    // The session is reset after a call: a session advisory lock does not outlive it.
    let (status, body) = query(
        &base,
        &sql("SELECT pg_try_advisory_lock(681)::text AS code"),
    );
    assert_eq!(body.lines().nth(1), Some("\"true\""), "{status} {body}");
    let free: bool = client
        .query_one("SELECT pg_try_advisory_lock(681)", &[])
        .unwrap()
        .get(0);
    assert!(free, "the server's session still holds the lock");
    // A connection the database closed (here: its backend terminated) is opened again, and
    // the call retried.
    client
        .batch_execute(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
             WHERE datname = current_database() AND pid <> pg_backend_pid() \
             AND backend_type = 'client backend'",
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let (status, body) = query(&base, &sql("SELECT 'OSL' AS code"));
    assert_eq!(body.lines().nth(1), Some("\"OSL\""), "{status} {body}");
    // With a cache, the same statement gives the rows read then, until the TTL is up.
    let mut cached = DatabaseSources {
        cache_ttl: Duration::from_secs(3600),
        ..DatabaseSources::default()
    };
    cached
        .connections
        .insert("rail".to_owned(), DatabaseSource { url: url.clone() });
    let cached = serve(cached);
    let far = sql("SELECT code FROM fx_srv_station WHERE km > 1");
    assert_eq!(query(&cached, &far).1.lines().count(), 2);
    client
        .batch_execute("INSERT INTO fx_srv_station VALUES ('NEW', 9)")
        .unwrap();
    assert_eq!(query(&cached, &far).1.lines().count(), 2);
    let new = sql("SELECT code FROM fx_srv_station WHERE code = 'NEW'");
    assert_eq!(query(&base, &new).1.lines().nth(1), Some("\"NEW\""));
    client
        .batch_execute("DELETE FROM fx_srv_station WHERE code = 'NEW'")
        .unwrap();
    let count: i64 = client
        .query_one("SELECT count(*) FROM fx_srv_station", &[])
        .unwrap()
        .get(0);
    assert_eq!(count, 2);
}

const MAPPING: &str = r#"@prefix rr: <http://www.w3.org/ns/r2rml#> .
@prefix rml: <http://semweb.mmlab.be/ns/rml#> .
@prefix d2rq: <http://www.wiwiss.fu-berlin.de/suhl/bizer/D2RQ/0.1#> .
<#DB> a d2rq:Database ; d2rq:jdbcDSN "@AT@" MORE .
<#Station> rml:logicalSource [ rml:source <#DB> ; rr:sqlVersion rr:SQL2008 ; SOURCE ] ;
  rr:subjectMap [ rr:template "http://ex/station/{code}" ; rr:class <http://ex/Station> ] .
"#;

const YARRRML: &str = "sources:
  db: {access: '@AT@', type: postgresql, query: SELECT code FROM fx_lift_station}
mappings:
  station: {sources: db, s: 'http://ex/station/$(code)', po: [[a, 'http://ex/Station']]}
";

fn rml(dsn: &str, more: &str) -> (&'static str, String) {
    let text = MAPPING
        .replace("@AT@", dsn)
        .replace("MORE", more)
        .replace("SOURCE", "rml:query \"SELECT code FROM fx_lift_station\"");
    ("m.rml.ttl", text)
}

/// A server with access control and the connection `rail`: `admin`, `reader` (reads `kg`),
/// `partial` (one graph of it) and `none` are the keys.
fn serve_with_keys(dir: &std::path::Path, rail: &str) -> String {
    let engine = Engine::new_tripletrail();
    std::fs::write(
        dir.join("policy.ttl"),
        r#"@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
<urn:all> a sg:Policy ; sg:agent <urn:agent:reader> ; sg:readAllGraphs true .
<urn:some> a sg:Policy ; sg:agent <urn:agent:partial> ; sg:readGraph <urn:g> ."#,
    )
    .unwrap();
    let key = |id: &str, groups: &str| {
        let hash =
            tripletrail_server::auth::to_hex(&tripletrail_server::auth::sha256(id.as_bytes()));
        format!(
            r#"{{"id": "{id}", "sha256": "{hash}", "agent": "urn:agent:{id}", "groups": [{groups}]}}"#
        )
    };
    std::fs::write(
        dir.join("guard.json"),
        format!(
            r#"{{"auth": {{"apiKeys": [{}, {}, {}, {}]}}, "policies": ["policy.ttl"]}}"#,
            key("admin", r#""tripletrail:admin""#),
            key("reader", ""),
            key("partial", ""),
            key("none", "")
        ),
    )
    .unwrap();
    let mut sources = DatabaseSources::default();
    let url = rail.to_owned();
    sources
        .connections
        .insert("rail".to_owned(), DatabaseSource { url });
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 4,
            database_sources: sources,
            auth_config: Some(dir.join("guard.json")),
            // Without one, the first workspace makes a folder in the temporary one, which stays.
            workspaces: WorkspaceOptions {
                dir: Some(dir.join("workspaces")),
                ..Default::default()
            },
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// The outcome of a workspace's pipeline that lifts `file`: the step as JSON.
fn lift(base: &str, key: &str, file: &(&str, String)) -> serde_json::Value {
    lift_with(base, key, file, "")["steps"][0]["report"].clone()
}

/// The report of a pipeline with one step that lifts `file`, with `more` in the step.
fn lift_with(
    base: &str,
    key: &str,
    (name, text): &(&str, String),
    more: &str,
) -> serde_json::Value {
    let send = |method: &str, path: &str, body: &str| -> serde_json::Value {
        let answer = ureq::request(method, &format!("{base}/$/workspaces{path}"))
            .set("Authorization", &format!("Bearer {key}"))
            .set("Content-Type", "application/json")
            .send_string(body)
            .unwrap_or_else(|e| {
                panic!(
                    "{key} {path}: {}",
                    match e {
                        ureq::Error::Status(_, r) => r.into_string().unwrap(),
                        e => e.to_string(),
                    }
                )
            })
            .into_string()
            .unwrap();
        serde_json::from_str(&answer).unwrap_or_default()
    };
    let id = send("POST", "", "{}")["id"].as_str().unwrap().to_owned();
    send("PUT", &format!("/{id}/files/lift/{name}"), text);
    let pipeline = format!("steps:\n  - lift: lift/{name}\n{more}");
    send("PUT", &format!("/{id}/files/pipeline.yaml"), &pipeline);
    let report = send("POST", &format!("/{id}/pipeline"), "{}");
    send("DELETE", &format!("/{id}"), "");
    report
}

/// A mapping on a server reads the connections that the administrator named, for callers who may
/// query a dataset, and no other address.
#[test]
fn lifts_on_a_server_use_named_connections_only() {
    let dir = tripletrail_testdir::tempdir("fx-lift-named");
    // Nothing may connect to this one.
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    other.set_nonblocking(true).unwrap();
    let port = other.local_addr().unwrap().port();
    // The administrator's: hangs up on whoever connects.
    let named = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let rail = format!("postgresql://reader@{}/x", named.local_addr().unwrap());
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = calls.clone();
    std::thread::spawn(move || {
        for _ in named.incoming() {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });
    let calls = || calls.load(std::sync::atomic::Ordering::SeqCst);
    let base = serve_with_keys(&dir, &rail);
    let addresses = [
        format!("jdbc:postgresql://127.0.0.1:{port}/x"),
        format!("postgresql://me:hidden@127.0.0.1:{port}/x"),
        format!("http://127.0.0.1:{port}/x"),
        format!("host=127.0.0.1 port={port} user=me"),
        "postgresql:///x?host=/tmp".to_owned(),
        // The address of a named connection is no name either.
        rail.clone(),
    ];
    for key in ["admin", "reader", "none"] {
        let mut errors = std::collections::BTreeSet::new();
        for dsn in &addresses {
            let table = MAPPING
                .replace("@AT@", dsn)
                .replace("MORE", "")
                .replace("SOURCE", "rr:tableName \"station\"");
            for file in [
                rml(dsn, ""),
                ("t.rml.ttl", table),
                ("m.yarrrml", YARRRML.replace("@AT@", dsn)),
            ] {
                let step = lift(&base, key, &file);
                assert_eq!(step["status"], "failed", "{key} {dsn} {step}");
                let error = step["files"][0]["error"].as_str().unwrap().to_owned();
                assert!(
                    !error.contains("hidden") && !error.contains("127.0.0.1"),
                    "{error}"
                );
                errors.insert(error);
            }
        }
        // The same words for all, whatever is at the address.
        assert_eq!(errors.len(), 1, "{errors:?}");
        let error = errors.pop_first().unwrap();
        assert_eq!(error.contains("--fx-connection"), key != "none", "{error}");
    }
    let refused = other.accept().map(|_| ()).unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(calls(), 0);

    let query = "CONSTRUCT { ?r a <http://ex/Station> } WHERE { \
                 SERVICE <x-sparql-anything:table=station,database=rail> { ?r ?p ?c } }";
    let files = [
        rml("rail", ""),
        ("m.yarrrml", YARRRML.replace("@AT@", "rail")),
        ("q.rq", query.to_owned()),
    ];
    // As for a SERVICE in a query, the connections are for who reads a dataset without limits.
    for key in ["none", "partial"] {
        for file in &files {
            let step = lift(&base, key, file);
            assert!(step.to_string().contains("without limits"), "{key} {step}");
        }
    }
    let own_user = rml("rail", "; d2rq:username \"me\"");
    let step = lift(&base, "reader", &own_user);
    assert!(step.to_string().contains("no user name"), "{step}");
    assert_eq!(calls(), 0);
    for (i, file) in files.iter().enumerate() {
        lift(&base, "reader", file);
        assert!(calls() > i, "{}", file.0);
    }
}

#[test]
#[ignore = "needs TRIPLETRAIL_TEST_POSTGRES, a PostgreSQL database it may write a table to"]
fn lifts_read_named_connections() {
    let url = std::env::var("TRIPLETRAIL_TEST_POSTGRES").expect("set TRIPLETRAIL_TEST_POSTGRES");
    let mut client = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    client
        .batch_execute(
            "DROP TABLE IF EXISTS fx_lift_station; \
             CREATE TABLE fx_lift_station (code text, km numeric); \
             INSERT INTO fx_lift_station VALUES ('OSL', 0), ('LLS', 21.5), (NULL, 1);",
        )
        .unwrap();
    let dir = tripletrail_testdir::tempdir("fx-lift-read");
    let base = serve_with_keys(&dir, &url);
    let table = MAPPING
        .replace("@AT@", "rail")
        .replace("MORE", "")
        .replace("SOURCE", "rr:tableName \"fx_lift_station\"");
    for file in [
        rml("rail", ""),
        ("t.rml.ttl", table),
        ("m.yarrrml", YARRRML.replace("@AT@", "rail")),
    ] {
        for key in ["admin", "reader"] {
            let step = lift(&base, key, &file);
            assert_eq!(step["status"], "ok", "{} {step}", file.0);
            assert_eq!(step["quadsAfter"], 2, "{} {step}", file.0);
        }
    }
    // Read-only, as a SERVICE is.
    let write = MAPPING.replace("@AT@", "rail").replace("MORE", "").replace(
        "SOURCE",
        "rml:query \"DELETE FROM fx_lift_station RETURNING code\"",
    );
    let step = lift(&base, "admin", &("w.rml.ttl", write));
    assert_eq!(step["status"], "failed", "{step}");
    let count: i64 = client
        .query_one("SELECT count(*) FROM fx_lift_station", &[])
        .unwrap()
        .get(0);
    assert_eq!(count, 3);
}

/// An R2RML mapping names no database: it reads the one of `TRIPLETRAIL_DATABASE`, within the limits
/// of the named connections and with their words.
#[test]
#[ignore = "needs TRIPLETRAIL_TEST_POSTGRES, a PostgreSQL database"]
fn lifts_read_the_default_database_within_the_same_limits() {
    let url = std::env::var("TRIPLETRAIL_TEST_POSTGRES").expect("set TRIPLETRAIL_TEST_POSTGRES");
    let dir = tripletrail_testdir::tempdir("fx-lift-default");
    let mut running = listening::spawn(
        std::process::Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .args(["serve", "--bind", "127.0.0.1:0", "--location"])
            .arg(dir.join("data"))
            .args(["--fx-connection", &format!("rail={url}")])
            .args(["--fx-timeout", "2", "--fx-max-rows", "1000"])
            .args(["--fx-max-bytes", "20000"])
            .env("TRIPLETRAIL_DATABASE", &url),
    );
    let mapping = |named: bool, sql: &str| {
        let text = MAPPING
            .replace("MORE", "")
            .replace("SOURCE", &format!("rml:query \"{sql}\""));
        if named {
            return ("m.rml.ttl", text.replace("@AT@", "rail"));
        }
        let text = format!(
            "@prefix rr: <http://www.w3.org/ns/r2rml#> .\n\
             <#Station> rr:logicalTable [ rr:sqlQuery \"{sql}\" ] ;\n  \
             rr:subjectMap [ rr:template \"http://ex/station/{{code}}\" ; \
             rr:class <http://ex/Station> ] ."
        );
        ("m.r2rml.ttl", text)
    };
    let rows = |n: usize, width: usize| {
        format!("SELECT lpad(g::text, {width}, '0') AS code FROM generate_series(1, {n}) g")
    };
    let slow = "SELECT 'marker_368' AS code, pg_sleep(20)";
    for (sql, expected) in [
        (
            slow.to_owned(),
            "canceled at the statement timeout (2000 ms)",
        ),
        (rows(1001, 4), "gives more than 1000 rows"),
        (rows(900, 40), "gives more than 20000 bytes"),
    ] {
        let errors = [true, false].map(|named| {
            let step = lift(&running.base(), "", &mapping(named, &sql));
            assert_eq!(step["status"], "failed", "{named} {step}");
            step["files"][0]["error"].as_str().unwrap().to_owned()
        });
        assert!(errors[0].contains(expected), "{errors:?}");
        assert_eq!(errors[0].replace("database rail", "database"), errors[1]);
    }
    let step = lift(&running.base(), "", &mapping(false, &rows(1000, 4)));
    assert_eq!(step["quadsAfter"], 1000, "{step}");

    // The step's own timeout, when it is the shorter one, ends the statement as well.
    let file = mapping(false, slow);
    let report = lift_with(&running.base(), "", &file, "    timeout: 0.5\n");
    assert!(report.to_string().contains("timeout of 0.5 s"), "{report}");
    let mut client = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    let left: i64 = client
        .query_one(
            "SELECT count(*) FROM pg_stat_activity WHERE state = 'active' \
             AND query LIKE '%marker_368%' AND pid <> pg_backend_pid()",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(left, 0);
    running.child.kill().unwrap();
    running.child.wait().unwrap();
}
