//! The Model Context Protocol endpoint (#153): JSON-RPC over HTTP, read-only tools, under
//! the same access rules and limits as queries.

#[path = "support/listening.rs"]
mod listening;

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::auth::{sha256, to_hex};
use tripletrail_server::{Options, Server};

const DATA: &str = "@prefix ex: <http://example.com/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:bxc a ex:Station ; rdfs:label \"Brussels-Central\" ; ex:tracks 6 .
ex:bxn a ex:Station ; rdfs:label \"Brussels-North\" ; ex:tracks 12 .
ex:ant a ex:Station ; rdfs:label \"Antwerp-Central\" ; ex:tracks 14 .
";

fn serve(engines: Vec<(String, Engine)>, options: Options) -> String {
    let server = Server::bind("127.0.0.1:0", engines, options).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn start(mcp: bool) -> String {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let other = Engine::new_tripletrail();
    serve(
        vec![("kg".to_owned(), engine), ("other".to_owned(), other)],
        Options {
            threads: 2,
            mcp,
            ..Options::default()
        },
    )
}

/// Posts a JSON-RPC message; the status and the answer (`Null` when there is none).
fn post(url: &str, key: Option<&str>, message: &Value) -> (u16, Value) {
    let mut request = ureq::post(url).set("Content-Type", "application/json");
    if let Some(key) = key {
        request = request.set("X-API-Key", key);
    }
    match request.send_string(&message.to_string()) {
        Ok(r) => {
            let status = r.status();
            let text = r.into_string().unwrap();
            let value = if text.is_empty() {
                Value::Null
            } else {
                serde_json::from_str(&text).unwrap()
            };
            (status, value)
        }
        Err(ureq::Error::Status(code, _)) => (code, Value::Null),
        Err(e) => panic!("{e}"),
    }
}

/// Calls a tool; its text, and whether it is an error.
fn tool(url: &str, key: Option<&str>, name: &str, arguments: Value) -> (String, bool) {
    let (status, answer) = post(
        url,
        key,
        &json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                 "params": { "name": name, "arguments": arguments } }),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["id"], 7);
    let result = &answer["result"];
    (
        result["content"][0]["text"].as_str().unwrap().to_owned(),
        result["isError"].as_bool().unwrap(),
    )
}

/// The `value`s of `variable` in SPARQL JSON results, sorted.
fn values(results: &str, variable: &str) -> Vec<String> {
    let json: Value = serde_json::from_str(results).unwrap();
    let mut out: Vec<String> = json["results"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b[variable]["value"].as_str().unwrap().to_owned())
        .collect();
    out.sort();
    out
}

#[test]
fn agents_query_describe_and_search_a_dataset() {
    let base = start(true);
    let url = format!("{base}/kg/mcp");

    let (status, answer) = post(
        &url,
        None,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" } } }),
    );
    assert_eq!(status, 200);
    assert_eq!(answer["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(answer["result"]["serverInfo"]["name"], "TripleTrail");
    assert!(answer["result"]["capabilities"]["tools"].is_object());
    // The instructions give the order to find one's way in the dataset (#495).
    let instructions = answer["result"]["instructions"].as_str().unwrap();
    assert!(
        instructions.find("dataset_summary") < instructions.find("example_queries")
            && instructions.find("example_queries") < instructions.find("4. sparql_query"),
        "{instructions}"
    );
    // A notification is accepted without an answer.
    let (status, answer) = post(
        &url,
        None,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    );
    assert_eq!((status, answer), (202, Value::Null));

    let (_, answer) = post(
        &url,
        None,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    );
    let mut names: Vec<&str> = answer["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "dataset_summary",
            "describe",
            "example_queries",
            "list_datasets",
            "list_shapes",
            "result_rows",
            "search",
            "shape",
            "sparql_query"
        ]
    );

    let (text, error) = tool(
        &url,
        None,
        "sparql_query",
        json!({ "query": "PREFIX ex: <http://example.com/> SELECT ?s WHERE { ?s ex:tracks ?t FILTER(?t > 10) }" }),
    );
    assert!(!error);
    assert_eq!(
        values(&text, "s"),
        ["http://example.com/ant", "http://example.com/bxn"]
    );
    // At most max_rows rows, saying so: a SELECT's next rows by result_rows (#495), a
    // graph's by a narrower query.
    let (text, _) = tool(
        &url,
        None,
        "sparql_query",
        json!({ "query": "SELECT ?s WHERE { ?s a ?c }", "max_rows": 2 }),
    );
    assert!(
        text.contains("(The first 2 rows of 3: call result_rows with handle"),
        "{text}"
    );
    let (text, _) = tool(
        &url,
        None,
        "sparql_query",
        json!({ "query": "CONSTRUCT WHERE { ?s a ?c }", "max_rows": 2 }),
    );
    assert!(
        text.ends_with("(Only the first 2 rows: add a LIMIT, or narrow the query.)"),
        "{text}"
    );
    // Updates are refused.
    let (text, error) = tool(
        &url,
        None,
        "sparql_query",
        json!({ "query": "INSERT DATA { <urn:a> <urn:b> <urn:c> }" }),
    );
    assert!(error, "{text}");
    assert!(text.starts_with("Not a SPARQL query"), "{text}");

    let (text, error) = tool(
        &url,
        None,
        "describe",
        json!({ "iri": "http://example.com/bxn" }),
    );
    assert!(!error);
    assert!(text.contains("Brussels-North"), "{text}");

    let (text, error) = tool(
        &url,
        None,
        "search",
        json!({ "text": "brussels", "limit": 5 }),
    );
    assert!(!error, "{text}");
    assert_eq!(
        values(&text, "resource"),
        ["http://example.com/bxc", "http://example.com/bxn"]
    );

    // Without a shape set, the shapes profiled from the data.
    let (text, error) = tool(&url, None, "list_shapes", json!({}));
    assert!(!error, "{text}");
    let shapes: Value = serde_json::from_str(&text).unwrap();
    let station = &shapes[0];
    assert_eq!(
        station["targetClass"],
        json!(["http://example.com/Station"]),
        "{shapes}"
    );
    assert_eq!(
        station["paths"],
        json!([
            "http://example.com/tracks",
            "http://www.w3.org/2000/01/rdf-schema#label"
        ])
    );
    let (text, error) = tool(&url, None, "shape", json!({ "iri": station["iri"] }));
    assert!(!error, "{text}");
    assert!(text.contains("sh:path"), "{text}");

    let (text, _) = tool(&url, None, "list_datasets", json!({}));
    let datasets: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(datasets[0]["name"], "kg");
    assert_eq!(datasets[0]["mcp"], format!("{base}/kg/mcp"));
    assert_eq!(datasets[1]["name"], "other");

    // Protocol errors.
    let (_, answer) = post(
        &url,
        None,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/list" }),
    );
    assert_eq!(answer["error"]["code"], -32601);
    let (_, answer) = post(
        &url,
        None,
        &json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "drop" } }),
    );
    assert_eq!(answer["error"]["code"], -32602);
    // A browser page from another origin is refused (DNS rebinding).
    match ureq::post(&url)
        .set("Origin", "http://evil.example")
        .send_string(r#"{"jsonrpc":"2.0","id":5,"method":"tools/list"}"#)
    {
        Err(ureq::Error::Status(403, _)) => {}
        other => panic!("{other:?}"),
    }
    // Nothing to GET.
    match ureq::get(&url).call() {
        Err(ureq::Error::Status(405, _)) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_endpoint_is_off_unless_asked_for() {
    let base = start(false);
    let (status, _) = post(
        &format!("{base}/kg/mcp"),
        None,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    );
    assert_eq!(status, 404);
}

/// A caller granted one named graph (#201) reads only that graph through every tool.
#[test]
fn tools_keep_to_the_callers_graphs() {
    let dir = tripletrail_testdir::tempdir("mcp-graph-grants");
    std::fs::write(
        dir.join("assets.ttl"),
        "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .\n@prefix ex: <http://example.org/> .\n\
         ex:Contractors a sg:Policy ; sg:group \"contractor-x\" ; sg:readGraph <urn:release> .",
    )
    .unwrap();
    std::fs::write(
        dir.join("guard.json"),
        format!(
            r#"{{"auth": {{"apiKeys": [{{"sha256": "{}", "agent": "https://example.org/people/c", "groups": ["contractor-x"]}}]}},
                "datasets": {{"assets": {{"policies": ["assets.ttl"]}}}}}}"#,
            to_hex(&sha256(b"contractor"))
        ),
    )
    .unwrap();
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::TriG,
            &b"<urn:release> { <urn:a> <http://www.w3.org/2000/01/rdf-schema#label> \"released bridge\" }
               <urn:wip> { <urn:w> <http://www.w3.org/2000/01/rdf-schema#label> \"secret bridge\" }"[..],
        )
        .unwrap();
    let base = serve(
        vec![("assets".to_owned(), engine)],
        Options {
            threads: 2,
            mcp: true,
            auth_config: Some(dir.join("guard.json")),
            ..Options::default()
        },
    );
    let url = format!("{base}/assets/mcp");
    // Without a key: refused as a query would be.
    let (status, _) = post(
        &url,
        None,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    );
    assert_eq!(status, 401);
    let key = Some("contractor");
    let (text, _) = tool(
        &url,
        key,
        "sparql_query",
        json!({ "query": "SELECT ?l WHERE { GRAPH ?g { ?s ?p ?l } }" }),
    );
    assert_eq!(values(&text, "l"), ["released bridge"]);
    let (text, _) = tool(&url, key, "describe", json!({ "iri": "urn:w" }));
    assert!(!text.contains("secret"), "{text}");
    let (text, error) = tool(&url, key, "search", json!({ "text": "bridge" }));
    assert!(!error, "{text}");
    assert_eq!(values(&text, "resource"), ["urn:a"]);
    // The summary counts what the caller reads: not the other graph's.
    let (text, error) = tool(&url, key, "dataset_summary", json!({}));
    assert!(!error, "{text}");
    let summary: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        summary["properties"],
        json!([{ "iri": "http://www.w3.org/2000/01/rdf-schema#label", "subjects": 1 }])
    );
    assert!(summary.get("triples").is_none(), "{summary}");
}

/// An agent on an unknown dataset learns what it holds and how to query it (#495): the
/// summary with the catalog's title and licence, and the operator's example queries.
#[test]
fn agents_find_their_way_in_a_dataset() {
    let dir = tripletrail_testdir::tempdir("mcp-discovery");
    std::fs::write(
        dir.join("catalog.ttl"),
        "@prefix dct: <http://purl.org/dc/terms/> .\n\
         <kg/void#dataset> dct:title \"Stations\" ; dct:description \"Belgian stations\" .\n\
         <kg/void#dump> dct:license <http://creativecommons.org/publicdomain/zero/1.0/> .\n",
    )
    .unwrap();
    let examples = dir.join("examples");
    std::fs::create_dir(&examples).unwrap();
    std::fs::write(
        examples.join("busy.rq"),
        "# Stations with more than 10 tracks\nPREFIX ex: <http://example.com/>\n\
         SELECT ?s WHERE { ?s ex:tracks ?t FILTER(?t > 10) }\n",
    )
    .unwrap();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let base = serve(
        vec![
            ("kg".to_owned(), engine),
            ("other".to_owned(), Engine::new_tripletrail()),
        ],
        Options {
            threads: 2,
            mcp: true,
            catalog: Some(std::fs::read_to_string(dir.join("catalog.ttl")).unwrap()),
            examples: tripletrail_server::examples::Examples::read(
                &[format!("kg={}", examples.display())],
                &[],
            )
            .unwrap(),
            ..Options::default()
        },
    );
    let url = format!("{base}/kg/mcp");
    let (text, error) = tool(&url, None, "dataset_summary", json!({}));
    assert!(!error, "{text}");
    let summary: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(summary["title"], "Stations");
    assert_eq!(summary["description"], "Belgian stations");
    assert_eq!(
        summary["license"],
        "http://creativecommons.org/publicdomain/zero/1.0/"
    );
    assert_eq!(summary["triples"], 9);
    assert_eq!(
        summary["classes"],
        json!([{ "iri": "http://example.com/Station", "instances": 3 }])
    );
    assert_eq!(summary["propertyCount"], 3);
    assert_eq!(
        summary["vocabularies"],
        json!([
            "http://example.com/",
            "http://www.w3.org/1999/02/22-rdf-syntax-ns#",
            "http://www.w3.org/2000/01/rdf-schema#"
        ])
    );

    let (text, error) = tool(&url, None, "example_queries", json!({}));
    assert!(!error, "{text}");
    let examples: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(examples[0]["title"], "Stations with more than 10 tracks");
    // The example runs as it is.
    let (text, error) = tool(
        &url,
        None,
        "sparql_query",
        json!({ "query": examples[0]["query"] }),
    );
    assert!(!error, "{text}");
    assert_eq!(
        values(&text, "s"),
        ["http://example.com/ant", "http://example.com/bxn"]
    );
    // A dataset without examples says where else to look.
    let (text, error) = tool(
        &format!("{base}/other/mcp"),
        None,
        "example_queries",
        json!({}),
    );
    assert!(!error && text.contains("dataset_summary"), "{text}");
}

/// A query a tool runs is recorded as a query to `/{ds}/sparql` is: in the slow-query log
/// with its text and hash, and the request log with its hash.
#[test]
fn tool_queries_land_in_the_slow_query_log() {
    use std::io::Read;
    let dir = tripletrail_testdir::tempdir("mcp-slow-query");
    std::fs::write(dir.join("kg.ttl"), DATA).unwrap();
    let started = listening::spawn(
        std::process::Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .args(["serve", "--bind", "127.0.0.1:0"])
            .args([
                "--dataset",
                "kg",
                "--mcp",
                "--slow-query-ms",
                "0",
                "--log-requests",
            ])
            .arg("--load")
            .arg(dir.join("kg.ttl"))
            .stdout(std::process::Stdio::piped()),
    );
    let base = started.base();
    let mut child = started.child;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while ureq::get(&format!("{base}/$/ready")).call().is_err() {
        assert!(std::time::Instant::now() < deadline, "not ready");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // Both logs are written once the answer is sent: read them as they come.
    let lines = |pipe: Box<dyn Read + Send>| {
        let (send, receive) = std::sync::mpsc::channel::<Value>();
        std::thread::spawn(move || {
            for line in std::io::BufRead::lines(std::io::BufReader::new(pipe)).map_while(Result::ok)
            {
                if let Ok(v) = serde_json::from_str::<Value>(&line)
                    && send.send(v).is_err()
                {
                    break;
                }
            }
        });
        receive
    };
    let errors = {
        let (send, receive) = std::sync::mpsc::channel::<Value>();
        let from = started.lines;
        std::thread::spawn(move || {
            for line in from {
                if let Ok(v) = serde_json::from_str::<Value>(&line)
                    && send.send(v).is_err()
                {
                    break;
                }
            }
        });
        receive
    };
    let requests = lines(Box::new(child.stdout.take().unwrap()));
    let find = |from: &std::sync::mpsc::Receiver<Value>, what: &dyn Fn(&Value) -> bool| {
        loop {
            match from.recv_timeout(std::time::Duration::from_secs(30)) {
                Ok(v) if what(&v) => return Some(v),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    };
    let query = "SELECT ?s WHERE { ?s a <http://example.com/Station> }";
    let (text, error) = tool(
        &format!("{base}/kg/mcp"),
        None,
        "sparql_query",
        json!({ "query": query }),
    );
    assert!(!error, "{text}");
    let slow = find(&errors, &|l| l["event"] == "slow_query");
    let logged = find(&requests, &|l| l["path"] == "/kg/mcp");
    let _ = child.kill();
    let _ = child.wait();
    let (slow, logged) = (
        slow.expect("a slow_query line"),
        logged.expect("a request line"),
    );
    assert_eq!(slow["text"], query);
    assert_eq!(slow["operation"], "query");
    assert_eq!(slow["dataset"], "kg");
    let hash = slow["query_hash"].as_str().unwrap();
    assert_eq!(logged["query_hash"], hash);
}

/// A large SELECT answer is read in full a page at a time (#495): its first page ends with a
/// handle, and `result_rows` reads on from there, in the same bindings as a query's.
#[test]
fn a_large_answer_is_read_a_page_at_a_time() {
    let mut data = String::from("@prefix ex: <http://example.com/> .\n");
    for i in 0..5000 {
        data.push_str(&format!("ex:s{i} ex:n {i} ; ex:label \"row {i}\"@en .\n"));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let base = serve(
        vec![
            ("big".to_owned(), engine),
            ("other".to_owned(), Engine::new_tripletrail()),
        ],
        Options {
            threads: 2,
            mcp: true,
            ..Options::default()
        },
    );
    let url = format!("{base}/big/mcp");
    let query = "PREFIX ex: <http://example.com/> SELECT ?s ?n ?label { ?s ex:n ?n ; ex:label ?label } ORDER BY ?n";
    let (text, error) = tool(&url, None, "sparql_query", json!({ "query": query }));
    assert!(!error, "{text}");
    let (results, note) = text.split_once("\n(").unwrap();
    let handle = note
        .split('"')
        .nth(1)
        .unwrap_or_else(|| panic!("{note}"))
        .to_owned();
    assert!(note.starts_with("The first 1000 rows of 5000:"), "{note}");
    let mut numbers = values(results, "n");
    let mut offset = 1000;
    loop {
        let (text, error) = tool(
            &url,
            None,
            "result_rows",
            json!({ "handle": handle, "offset": offset, "limit": 1000 }),
        );
        assert!(!error, "{text}");
        let (page, more) = text.split_once("\n(").unwrap_or((&text, ""));
        let rows = values(page, "n");
        if offset == 1000 {
            // The same bindings as the query's own rows there.
            let (expected, _) = tool(
                &url,
                None,
                "sparql_query",
                json!({ "query": format!("{query} OFFSET 1000 LIMIT 1000") }),
            );
            let bindings = |t: &str| serde_json::from_str::<Value>(t).unwrap()["results"].clone();
            assert_eq!(bindings(page), bindings(&expected));
        }
        offset += rows.len();
        numbers.extend(rows);
        if more.is_empty() {
            break;
        }
        assert!(more.contains(&format!("offset {offset}")), "{more}");
    }
    let mut expected: Vec<String> = (0..5000).map(|i| i.to_string()).collect();
    expected.sort();
    numbers.sort();
    assert_eq!(numbers, expected);
    // Only its caller on its dataset reads an answer, and only past its first page.
    let (text, error) = tool(
        &format!("{base}/other/mcp"),
        None,
        "result_rows",
        json!({ "handle": handle, "offset": 1000 }),
    );
    assert!(error && text.contains("Run the query again"), "{text}");
    let (text, error) = tool(
        &url,
        None,
        "result_rows",
        json!({ "handle": handle, "offset": 10 }),
    );
    assert!(error, "{text}");
    // An answer of max_rows rows or fewer has no handle.
    let (text, _) = tool(
        &url,
        None,
        "sparql_query",
        json!({ "query": format!("{query} LIMIT 1000") }),
    );
    assert!(!text.contains("result_rows"), "{text}");
}

/// #1481: a dataset that shows only the classes with shapes lists no generated shape, says so
/// in its summary, and list_shapes still answers JSON.
#[test]
fn the_summary_says_when_only_classes_with_shapes_are_shown() {
    let dir = tripletrail_testdir::tempdir("mcp-generated-shapes");
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let base = serve(
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            mcp: true,
            location: Some(dir.join("data")),
            ..Options::default()
        },
    );
    let url = format!("{base}/kg/mcp");
    let summary = |url: &str| -> Value {
        let (text, error) = tool(url, None, "dataset_summary", json!({}));
        assert!(!error, "{text}");
        serde_json::from_str(&text).unwrap()
    };
    assert!(summary(&url).get("generatedShapes").is_none());
    ureq::post(&format!("{base}/$/datasets/kg/generated-shapes"))
        .query("generatedShapes", "false")
        .call()
        .unwrap();
    let (text, error) = tool(&url, None, "list_shapes", json!({}));
    assert!(!error, "{text}");
    let shapes: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(shapes, json!([]), "{shapes}");
    let now = summary(&url);
    assert_eq!(now["generatedShapes"], false, "{now}");
    assert!(now["note"].as_str().unwrap().contains("SPARQL"), "{now}");
}
