//! The Import page's endpoints (#20): a file kept in memory, its Facade-X tree, a drafted
//! CONSTRUCT, its preview, and running it into a named graph; writers only.

use serde_json::Value;
use std::cell::RefCell;
use std::sync::{Mutex, MutexGuard, PoisonError};
use tripletrail::Engine;
use tripletrail_server::{Options, Server};

/// The server keeps the 16 uploads used last, in one list for the process. Tests side by side
/// would push each other's out (#2341), so one runs at a time, until its thread ends.
fn take_turns() {
    static TURN: Mutex<()> = Mutex::new(());
    thread_local! {
        static MINE: RefCell<Option<MutexGuard<'static, ()>>> = const { RefCell::new(None) };
    }
    MINE.with_borrow_mut(|mine| {
        mine.get_or_insert_with(|| TURN.lock().unwrap_or_else(PoisonError::into_inner));
    });
}

fn start() -> String {
    start_with(Options::default())
}

fn start_with(options: Options) -> String {
    take_turns();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), Engine::new_tripletrail())],
        Options {
            update_token: Some("w".to_owned()),
            ..options
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn status(r: Result<ureq::Response, ureq::Error>) -> (u16, String) {
    match r {
        Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

fn post(base: &str, path: &str, body: &[u8]) -> (u16, String) {
    status(
        ureq::post(&format!("{base}{path}"))
            .set("Authorization", "Bearer w")
            .send_bytes(body),
    )
}

fn ask(base: &str, query: &str) -> String {
    ureq::get(&format!("{base}/kg/query"))
        .query("query", query)
        .set("Accept", "text/csv")
        .call()
        .unwrap()
        .into_string()
        .unwrap()
}

const CSV: &[u8] = b"id,name,speed (km/h)\nS01,Gent - Brugge,160\nS02,Brugge - Oostende,120\n";

#[test]
fn a_file_is_read_mapped_and_added_to_a_graph() {
    let base = start();
    let (code, body) = post(&base, "/kg/import?name=sections.csv", CSV);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    let id = upload["id"].as_str().unwrap();
    assert_eq!(upload["options"], "csv.headers=true");
    assert_eq!(upload["bytes"], CSV.len());
    let tree = upload["tree"].as_str().unwrap();
    assert!(
        tree.contains("<http://sparql.xyz/facade-x/data/name> \"Gent - Brugge\""),
        "{tree}"
    );
    // The drafted query lifts the file in its own vocabulary: a class for its rows, a
    // property per column (the odd one percent-encoded), IRIs from the id column.
    assert_eq!(
        upload["namespace"],
        "https://data.example.org/src/sections/"
    );
    assert_eq!(
        upload["kinds"][0]["class"],
        "https://data.example.org/src/sections/Sections"
    );
    assert_eq!(upload["kinds"][0]["key"], "id");
    let query = upload["query"].as_str().unwrap();
    assert!(
        query.contains("SERVICE <x-sparql-anything:location=upload:sections.csv,csv.headers=true>"),
        "{query}"
    );
    for key in [
        "?sections a src:Sections",
        "src:id ?sections_id",
        "src:name ?sections_name",
        "<https://data.example.org/src/sections/speed%20%28km%2Fh%29> ?sections_speed__km_h_",
        "prov:wasDerivedFrom <https://data.example.org/src/sections/sections.csv>",
    ] {
        assert!(query.contains(key), "{key} in {query}");
    }

    // Its preview: the triples it makes, nothing written.
    let preview = status(
        ureq::post(&format!("{base}/kg/import/{id}/preview"))
            .set("Authorization", "Bearer w")
            .set("Accept", "application/n-triples")
            .send_string(query),
    );
    assert_eq!(preview.0, 200, "{}\n{query}", preview.1);
    assert!(
        preview.1.contains(
            "<https://data.example.org/src/sections/sections/S02> <https://data.example.org/src/sections/name> \"Brugge - Oostende\""
        ),
        "{}",
        preview.1
    );
    assert_eq!(
        ask(&base, "SELECT (COUNT(*) AS ?n) { GRAPH ?g { ?s ?p ?o } }"),
        "n\r\n0\r\n"
    );

    // Run into a named graph: the graph's size before and after.
    let (code, body) = post(
        &base,
        &format!("/kg/import/{id}/run?graph=urn:x:sections"),
        query.as_bytes(),
    );
    assert_eq!(code, 200, "{body}");
    let ran: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        (ran["before"].as_u64(), ran["after"].as_u64()),
        (Some(0), Some(10))
    );
    assert_eq!(
        ask(
            &base,
            "SELECT ?s (DATATYPE(?v) AS ?t) ?v { GRAPH <urn:x:sections> { ?s <https://data.example.org/src/sections/speed%20%28km%2Fh%29> ?v } } ORDER BY ?s"
        ),
        "s,t,v\r\nhttps://data.example.org/src/sections/sections/S01,http://www.w3.org/2001/XMLSchema#integer,160\r\nhttps://data.example.org/src/sections/sections/S02,http://www.w3.org/2001/XMLSchema#integer,120\r\n"
    );

    // Not a CONSTRUCT, or one with FROM: refused. Forgotten: gone.
    let (code, _) = post(
        &base,
        &format!("/kg/import/{id}/run?graph=urn:x:g"),
        b"SELECT * { ?s ?p ?o }",
    );
    assert_eq!(code, 400);
    let deleted = status(
        ureq::delete(&format!("{base}/kg/import/{id}"))
            .set("Authorization", "Bearer w")
            .call(),
    );
    assert_eq!(deleted.0, 204);
    let (code, _) = post(&base, &format!("/kg/import/{id}/preview"), query.as_bytes());
    assert_eq!(code, 404);
}

#[test]
fn only_writers_import_and_an_upload_reads_nothing_else() {
    let base = start();
    // Without the update token: refused, on every step.
    let anonymous = status(ureq::post(&format!("{base}/kg/import?name=a.csv")).send_bytes(CSV));
    assert_eq!(anonymous.0, 401, "{}", anonymous.1);
    let (code, body) = post(&base, "/kg/import?name=a.json", br#"[{"k": 1}, {"k": 2}]"#);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    let id = upload["id"].as_str().unwrap();
    let anonymous = status(
        ureq::post(&format!("{base}/kg/import/{id}/preview")).send_string("CONSTRUCT {} {}"),
    );
    assert_eq!(anonymous.0, 401);
    // A mapping may name only its upload: no files, no other uploads.
    for location in ["location=/etc/hostname", "location=upload:b.csv"] {
        let q = format!(
            "CONSTRUCT {{ ?s ?p ?o }} WHERE {{ SERVICE <x-sparql-anything:{location}> {{ ?s ?p ?o }} }}"
        );
        let (code, body) = post(&base, &format!("/kg/import/{id}/preview"), q.as_bytes());
        assert_ne!(code, 200, "{location}: {body}");
    }
    // The upload is not readable from the dataset's own queries.
    let q = "SELECT * WHERE { SERVICE <x-sparql-anything:location=upload:a.json> { ?s ?p ?o } }";
    let r = status(
        ureq::get(&format!("{base}/kg/query"))
            .query("query", q)
            .call(),
    );
    assert_ne!(r.0, 200, "{}", r.1);
    // A name with a path in it, and a file that is no CSV: refused.
    let (code, _) = post(&base, "/kg/import?name=../x.csv", CSV);
    assert_eq!(code, 400);
    let (code, body) = post(&base, "/kg/import?name=broken.json", b"{ not json");
    assert_eq!(code, 422, "{body}");
}

/// Callers whose policies give them only some graphs: none of them may import, so a preview's
/// free WHERE cannot read past their grants, nor a run's counts tell a graph's size.
#[test]
fn callers_limited_to_some_graphs_cannot_import() {
    use tripletrail::oxigraph::io::RdfFormat;
    let dir = tripletrail_testdir::tempdir("import-grants");
    let sg = "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .\n@prefix ex: <http://example.org/> .\n";
    std::fs::write(
        dir.join("kg.ttl"),
        format!(
            "{sg} ex:Team a sg:Policy ; sg:group \"team\" ; sg:readAllGraphs true ; sg:writeAllGraphs true .
             ex:Editors a sg:Policy ; sg:group \"editors\" ; sg:readAllGraphs true ; sg:writeGraph <urn:wip> .
             ex:Contractors a sg:Policy ; sg:group \"contractors\" ; sg:readGraph <urn:release> ; sg:writeGraph <urn:wip> ."
        ),
    )
    .unwrap();
    let key = |k: &str, group: &str| {
        let hash =
            tripletrail_server::auth::to_hex(&tripletrail_server::auth::sha256(k.as_bytes()));
        format!(
            r#"{{"sha256": "{hash}", "agent": "https://example.org/people/{k}", "groups": ["{group}"]}}"#
        )
    };
    std::fs::write(
        dir.join("guard.json"),
        format!(
            r#"{{"auth": {{"apiKeys": [{}, {}, {}]}}, "datasets": {{"kg": {{"policies": ["kg.ttl"]}}}}}}"#,
            key("team", "team"),
            key("editor", "editors"),
            key("contractor", "contractors"),
        ),
    )
    .unwrap();
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::TriG,
            &b"<urn:secret> { <urn:a> <urn:p> \"secret\" }\n<urn:release> { <urn:a> <urn:p> \"release\" }"[..],
        )
        .unwrap();
    take_turns();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            auth_config: Some(dir.join("guard.json")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let send = |path: &str, key: &str, body: &str| {
        status(
            ureq::post(&format!("{base}{path}"))
                .set("X-API-Key", key)
                .set("Accept", "application/n-triples")
                .send_string(body),
        )
    };
    // The team may import: the whole dataset is theirs.
    let (code, body) = send("/kg/import?name=a.csv", "team", "x\n1\n");
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    let id = upload["id"].as_str().unwrap();
    let steal = "CONSTRUCT { ?s ?p ?o } WHERE { GRAPH ?g { ?s ?p ?o } }";
    let (code, body) = send(&format!("/kg/import/{id}/preview"), "team", steal);
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("secret"), "{body}");
    // Writers of some graphs, reading all or some: refused on every step, the upload too.
    for who in ["editor", "contractor"] {
        let (code, body) = send("/kg/import?name=b.csv", who, "x\n1\n");
        assert_eq!(code, 403, "{who}: {body}");
        let (code, body) = send(&format!("/kg/import/{id}/preview"), who, steal);
        assert_eq!(code, 403, "{who}: {body}");
        assert!(!body.contains("secret"), "{who}: {body}");
        let (code, body) = send(&format!("/kg/import/{id}/run?graph=urn:wip"), who, steal);
        assert_eq!(code, 403, "{who}: {body}");
        assert!(!body.contains("\"before\""), "{who}: {body}");
    }
}

/// Under the server's locked-down Facade-X (no files, no URLs), an upload's options and a
/// preview's query read the upload and nothing else.
#[test]
fn options_and_queries_read_only_the_upload() {
    let base = start();
    let secret = format!("{base}/$/ui/icon.svg");
    let hostname = std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|h| h.trim().to_owned())
        .filter(|h| h.len() > 3);
    for options in [
        format!("location={secret}"),
        "from-archive=/etc/hostname".to_owned(),
        "csv.headers=true,location=/etc/hostname".to_owned(),
        "content=injected".to_owned(),
    ] {
        let path = format!(
            "/kg/import?name=a.csv&options={}",
            form_urlencoded::byte_serialize(options.as_bytes()).collect::<String>()
        );
        let (code, body) = post(&base, &path, CSV);
        assert_eq!(code, 400, "{options}: {body}");
    }
    let (code, body) = post(&base, "/kg/import?name=a.csv", CSV);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    let id = upload["id"].as_str().unwrap();
    for location in [
        format!("location=upload:a.csv,location={secret}"),
        "location=upload:a.csv,location=/etc/hostname".to_owned(),
        format!("location={secret}"),
        "from-archive=/etc/hostname,location=x".to_owned(),
        "location=upload:a.csv,from-archive=/etc/hostname".to_owned(),
    ] {
        let q = format!(
            "CONSTRUCT {{ ?s ?p ?o }} WHERE {{ SERVICE <x-sparql-anything:{location}> {{ ?s ?p ?o }} }}"
        );
        let (code, body) = post(&base, &format!("/kg/import/{id}/preview"), q.as_bytes());
        // The caller's query at fault: 400, never a server error.
        assert!(code < 500, "{location}: {code} {body}");
        // Refused, or the upload's own rows; never the page's icon or the host's name.
        assert!(!body.contains("<svg"), "{location}: {body}");
        if let Some(host) = hostname.as_deref() {
            assert!(code != 200 || !body.contains(host), "{location}: {body}");
        }
        assert!(
            code != 200 || body.contains("Gent"),
            "{location}: {code} {body}"
        );
    }
}

/// Runs `query` on the upload `id` into `graph` and answers the graph's triples, sorted, as
/// N-Triples lines.
fn lifted(base: &str, id: &str, query: &str, graph: &str) -> Vec<String> {
    let (code, body) = post(
        base,
        &format!("/kg/import/{id}/run?graph={graph}"),
        query.as_bytes(),
    );
    assert_eq!(code, 200, "{body}\n{query}");
    let nt = ureq::get(&format!("{base}/kg/data"))
        .query("graph", graph)
        .set("Accept", "application/n-triples")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    let mut lines: Vec<String> = nt.lines().map(str::to_owned).collect();
    lines.sort();
    lines
}

#[test]
fn nested_json_and_xml_get_a_class_per_kind_of_record_and_links_between_them() {
    let base = start();
    let json = br#"{"network": "rail", "stations": [
        {"id": "BE1", "name": "Brussels", "tracks": [{"no": 1, "length": 420.5}, {"no": 2}]},
        {"id": "BE2", "name": "Leuven", "open": true, "tracks": []}]}"#;
    let (code, body) = post(
        &base,
        "/kg/import?name=network.json&namespace=https://data.example.org/rail/",
        json,
    );
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    let kinds: Vec<(&str, &str, Option<&str>)> = upload["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| {
            (
                k["name"].as_str().unwrap(),
                k["records"].as_str().unwrap(),
                k["key"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("network", "document", None),
            ("stations", "objects", Some("id")),
            ("tracks", "objects", None),
        ]
    );
    let id = upload["id"].as_str().unwrap();
    let triples = lifted(&base, id, upload["query"].as_str().unwrap(), "urn:x:json");
    let r = "https://data.example.org/rail/";
    for t in [
        format!("<{r}network> <{r}network> \"rail\" ."),
        format!("<{r}network> <{r}stations> <{r}stations/BE1> ."),
        format!(
            "<{r}stations/BE1> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <{r}Stations> ."
        ),
        format!("<{r}stations/BE1> <http://www.w3.org/ns/prov#wasDerivedFrom> <{r}network.json> ."),
        format!(
            "<{r}stations/BE2> <{r}open> \"true\"^^<http://www.w3.org/2001/XMLSchema#boolean> ."
        ),
    ] {
        assert!(triples.contains(&t), "{t} in {triples:#?}");
    }
    // Tracks have no id: blank nodes, linked from their station, typed as the file types them.
    let tracks: Vec<&String> = triples
        .iter()
        .filter(|t| t.starts_with(&format!("<{r}stations/BE1> <{r}tracks> _:")))
        .collect();
    assert_eq!(tracks.len(), 2, "{triples:#?}");
    assert!(
        triples.iter().any(|t| t.ends_with(&format!(
            "<{r}length> \"420.5\"^^<http://www.w3.org/2001/XMLSchema#decimal> ."
        ))),
        "{triples:#?}"
    );

    // Drafted again without the key column: the stations are blank nodes too.
    let (code, body) = post(
        &base,
        &format!("/kg/import/{id}/draft"),
        br#"{"namespace": "https://data.example.org/rail/", "keys": {"stations": null}}"#,
    );
    assert_eq!(code, 200, "{body}");
    let again: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(again["kinds"][1]["key"], Value::Null);
    assert!(
        !again["query"].as_str().unwrap().contains("\"stations/\""),
        "{}",
        again["query"]
    );

    // XML: a class per element name, the document's root element at the namespace's
    // document IRI, text as rdf:value, attributes typed from what they look like.
    let xml = br#"<?xml version="1.0"?>
<lines xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="lines.xsd">
  <line id="L36" opened="1866-10-01"><station code="BE1">Brussels</station><station code="BE2">Leuven</station></line>
  <line id="L50" opened="1856-06-01"><station code="BE3">Aalst</station></line>
</lines>"#;
    let (code, body) = post(
        &base,
        "/kg/import?name=lines.xml&namespace=https://data.example.org/rail",
        xml,
    );
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(upload["schema"]["kind"], "xsd");
    assert_eq!(upload["schema"]["location"], "lines.xsd");
    assert_eq!(upload["namespace"], "https://data.example.org/rail/");
    let id = upload["id"].as_str().unwrap();
    let triples = lifted(&base, id, upload["query"].as_str().unwrap(), "urn:x:xml");
    for t in [
        format!("<{r}lines> <{r}line> <{r}line/L36> ."),
        format!("<{r}line/L36> <{r}station> <{r}station/BE2> ."),
        format!(
            "<{r}line/L36> <{r}opened> \"1866-10-01\"^^<http://www.w3.org/2001/XMLSchema#date> ."
        ),
        format!("<{r}station/BE3> <http://www.w3.org/1999/02/22-rdf-syntax-ns#value> \"Aalst\" ."),
        format!(
            "<{r}station/BE3> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <{r}Station> ."
        ),
    ] {
        assert!(triples.contains(&t), "{t} in {triples:#?}");
    }

    // The largest file taken, for the page to say so before it sends one.
    let limits: Value = serde_json::from_str(
        &ureq::get(&format!("{base}/kg/import"))
            .set("Authorization", "Bearer w")
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(limits["maxBytes"], 16 << 20);

    // A namespace that is not an IRI is refused.
    let (code, _) = post(&base, "/kg/import?name=a.csv&namespace=not%20an%20iri", CSV);
    assert_eq!(code, 400);
}

/// #1758: a long file is drafted from its first records, whole, so it gets the columns and
/// the key that those records give on their own.
#[test]
fn a_long_file_gets_the_draft_of_its_first_records() {
    let base = start();
    let csv = |n: usize| {
        let rows: String = (1..=n)
            .map(|i| format!("V{i},Valve {i},{}\n", i % 5 + 1))
            .collect();
        format!("id,name,depth\n{rows}")
    };
    let array = |n: usize| {
        let items: Vec<String> = (1..=n)
            .map(|i| format!(r#"{{"id":"V{i}","at":{{"x":{i},"y":2}},"tags":["a","b"]}}"#))
            .collect();
        format!("[{}]", items.join(","))
    };
    let under_a_key = |n: usize| format!(r#"{{"valves":{},"owner":"city"}}"#, array(n));
    let xml = |n: usize| {
        let valves: String = (1..=n).map(|i| format!(r#"<valve id="V{i}"/>"#)).collect();
        let pipes: String = (1..=n)
            .map(|i| format!(r#"<pipe id="P{i}"><from>V{i}</from></pipe>"#))
            .collect();
        format!("<net>{valves}{pipes}</net>")
    };
    let draft = |file: &str, text: String| -> (Value, String) {
        let (code, body) = post(&base, &format!("/kg/import?name={file}"), text.as_bytes());
        assert_eq!(code, 201, "{body}");
        let mut upload: Value = serde_json::from_str(&body).unwrap();
        let query = upload["query"]
            .as_str()
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        // Whole records in what is shown too.
        assert!(upload["tree"].as_str().unwrap().contains("data/id>"));
        for kind in upload["kinds"].as_array_mut().unwrap() {
            kind.as_object_mut().unwrap().remove("sampled");
        }
        (upload, query)
    };
    for (file, few, many, columns) in [
        ("rows.csv", csv(1000), csv(100_000), 3),
        ("list.json", array(1000), array(100_000), 1),
        ("keyed.json", under_a_key(1000), under_a_key(100_000), 1),
        ("net.xml", xml(1000), xml(20_000), 1),
    ] {
        let (short, query) = draft(file, few);
        let (long, long_query) = draft(file, many);
        assert_eq!(short["whole"], true, "{file}");
        assert_eq!(long["whole"], false, "{file}");
        assert_eq!(short["kinds"], long["kinds"], "{file}");
        assert_eq!(query, long_query, "{file}");
        let kinds = long["kinds"].as_array().unwrap();
        assert!(
            kinds
                .iter()
                .any(|k| k["key"] == "id" && k["columns"].as_array().unwrap().len() == columns),
            "{file}: {kinds:?}"
        );
    }
}

/// #1759: every cell that is not empty gives a value. The type comes from the whole file when
/// one fits, and what does not fit the type keeps its text, and is counted.
#[test]
fn values_that_do_not_fit_their_columns_type_keep_their_text() {
    let base = start();
    let csv: String = (1..=2500)
        .map(|i| {
            let depth = match i {
                1400 => "unknown".to_owned(),
                1450 => String::new(),
                _ => (i % 5 + 1).to_string(),
            };
            let length = if i == 1400 {
                "2.5".to_owned()
            } else {
                i.to_string()
            };
            let laid = if i == 3 { "2024-02-30" } else { "2024-02-03" };
            let code = if i > 1000 {
                format!("K{i}")
            } else {
                i.to_string()
            };
            format!("V{i},{depth},{length},{laid},{code}\n")
        })
        .collect();
    let csv = format!("id,depth,length,laid,code\n{csv}");
    let (code, body) = post(&base, "/kg/import?name=mix.csv", csv.as_bytes());
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        upload["kinds"][0]["kept"],
        serde_json::json!([
            {"column": "depth", "datatype": "xsd:integer", "values": 1},
            {"column": "laid", "datatype": "xsd:date", "values": 1},
        ])
    );
    let query = upload["query"].as_str().unwrap();
    assert!(
        query.contains("# depth: 1 value is no xsd:integer and stays text"),
        "{query}"
    );
    lifted(&base, upload["id"].as_str().unwrap(), query, "urn:x:mix");
    let types = |column: &str| {
        ask(
            &base,
            &format!(
                "SELECT ?t (COUNT(*) AS ?n) {{ GRAPH <urn:x:mix> {{ ?s <https://data.example.org/src/mix/{column}> ?v BIND(STRAFTER(STR(DATATYPE(?v)), '#') AS ?t) }} }} GROUP BY ?t ORDER BY ?t"
            ),
        )
        .replace("\r\n", " ")
    };
    // The empty cell gives none.
    assert_eq!(types("depth"), "t,n integer,2498 string,1 ");
    // One type for the whole column, though the first thousand look like integers.
    assert_eq!(types("length"), "t,n decimal,2500 ");
    assert_eq!(types("laid"), "t,n date,2499 string,1 ");
    // Numbers in the first thousand, but mostly text in the file.
    assert_eq!(types("code"), "t,n string,2500 ");

    // In a list, and under the same key in two kinds of record.
    let json = r#"{"a":[{"v":["1","2"]},{"v":["3","x"]},{"v":["4"]}],"b":[{"v":"1"},{"v":"2"}]}"#;
    let (code, body) = post(&base, "/kg/import?name=two.json", json.as_bytes());
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    let query = upload["query"].as_str().unwrap();
    let triples = lifted(&base, upload["id"].as_str().unwrap(), query, "urn:x:two");
    let v: Vec<&String> = triples.iter().filter(|t| t.contains("two/v>")).collect();
    assert_eq!(v.len(), 7, "{v:?}");
    // The `x` among them stays text (#2049).
    let integers = v.iter().filter(|t| t.contains("#integer>")).count();
    assert_eq!(integers, 6, "{v:?}");
}

/// Ordinary text does not break the draft (review of #293): a character across a byte the
/// draft looks at, a key that holds a newline and the end of a comment, a name that would
/// leave the query's IRIs.
#[test]
fn accents_newlines_and_odd_names_do_not_break_the_draft() {
    let base = start();
    // "é" over bytes 9 and 10: no date-time, and no panic.
    let (code, body) = post(
        &base,
        "/kg/import?name=names.csv",
        "id,name\n1,123456789é123456789\n2,Liège-Guillemins\n".as_bytes(),
    );
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    let triples = lifted(
        &base,
        upload["id"].as_str().unwrap(),
        upload["query"].as_str().unwrap(),
        "urn:x:names",
    );
    assert!(
        triples
            .iter()
            .any(|t| t.contains("\"123456789é123456789\"")),
        "{triples:?}"
    );

    // A JSON file with a character across byte 200, where the OpenAPI check cuts.
    let json = format!("{{\"a\":\"{}éééé\",\"openapi\":1}}", "x".repeat(193));
    let (code, body) = post(&base, "/kg/import?name=wide.json", json.as_bytes());
    assert_eq!(code, 201, "{body}");

    // A key with a newline stays in its comment: the draft parses and lifts both records.
    let json = br#"{"id":"r","it\n} } } # x":[{"id":1,"v":"a"},{"id":2,"v":"b"}]}"#;
    let (code, body) = post(&base, "/kg/import?name=odd.json", json);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    let query = upload["query"].as_str().unwrap();
    assert!(!query.contains("} } } # x\n"), "{query}");
    let triples = lifted(&base, upload["id"].as_str().unwrap(), query, "urn:x:odd");
    assert!(
        triples.iter().any(|t| t.ends_with(" \"b\" .")),
        "{triples:?}"
    );

    // Names that would leave the SERVICE IRI or its options are refused.
    for name in [
        "a%20b.csv",
        "a>b.csv",
        "a,b.csv",
        "a=b.csv",
        "Li%C3%A8ge.csv",
    ] {
        let (code, body) = post(&base, &format!("/kg/import?name={name}"), b"id\n1\n");
        assert_eq!(code, 400, "{name}: {body}");
    }
}

/// DR 0020: with the routes' own checks switched off (tests only), a write past the caller's
/// graph grants is still refused by the store at commit, on a route that does not check
/// graph by graph: the import's run.
#[test]
fn the_store_refuses_an_import_past_the_grants_at_commit() {
    use tripletrail::oxigraph::io::RdfFormat;
    let dir = tripletrail_testdir::tempdir("import-commit-grants");
    let sg = "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .\n@prefix ex: <http://example.org/> .\n";
    std::fs::write(
        dir.join("kg.ttl"),
        format!(
            "{sg} ex:Editors a sg:Policy ; sg:group \"editors\" ; sg:readAllGraphs true ; sg:writeGraph <urn:wip> ."
        ),
    )
    .unwrap();
    let hash = tripletrail_server::auth::to_hex(&tripletrail_server::auth::sha256(b"editor"));
    std::fs::write(
        dir.join("guard.json"),
        format!(
            r#"{{"auth": {{"apiKeys": [{{"sha256": "{hash}", "agent": "https://example.org/people/editor", "groups": ["editors"]}}]}}, "datasets": {{"kg": {{"policies": ["kg.ttl"]}}}}}}"#
        ),
    )
    .unwrap();
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::TriG,
            &b"<urn:release> { <urn:a> <urn:p> \"release\" }"[..],
        )
        .unwrap();
    take_turns();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            auth_config: Some(dir.join("guard.json")),
            unchecked_route_writes: true,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let send = |path: &str, body: &str| {
        status(
            ureq::post(&format!("{base}{path}"))
                .set("X-API-Key", "editor")
                .send_string(body),
        )
    };
    let (code, body) = send("/kg/import?name=a.csv", "x\n1\n");
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    let id = upload["id"].as_str().unwrap();
    let make = "CONSTRUCT { <urn:made> <urn:p> 1 } WHERE {}";
    let (code, body) = send(&format!("/kg/import/{id}/run?graph=urn:release"), make);
    assert_eq!(code, 403, "{body}");
    assert!(body.contains("urn:release"), "{body}");
    let ask = |q: &str| {
        ureq::get(&format!("{base}/kg/query"))
            .set("X-API-Key", "editor")
            .set("Accept", "application/sparql-results+json")
            .query("query", q)
            .call()
            .unwrap()
            .into_string()
            .unwrap()
            .contains("true")
    };
    assert!(ask(
        "ASK { GRAPH <urn:release> { <urn:a> <urn:p> \"release\" } }"
    ));
    assert!(!ask("ASK { GRAPH ?g { <urn:made> ?p ?o } }"));
    // Into its own graph, the same run commits.
    let (code, body) = send(&format!("/kg/import/{id}/run?graph=urn:wip"), make);
    assert_eq!(code, 200, "{body}");
}

/// #1733: a CSV file separated by semicolons gets a property per column, and the query it
/// drafts reads it so; the separator can be given.
#[test]
fn a_semicolon_file_has_its_columns() {
    let base = start();
    let csv = "Code;Naam;Km\nS1;Ulberg;1,5\nS2;Lunby;2,25\n";
    let (code, body) = post(&base, "/kg/import?name=semi.csv", csv.as_bytes());
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(upload["options"], "csv.headers=true,csv.delimiter=;");
    assert_eq!(
        upload["kinds"][0]["columns"],
        serde_json::json!(["Code", "Naam", "Km"]),
        "{body}"
    );
    let query = upload["query"].as_str().unwrap();
    assert!(query.contains("csv.delimiter=;"), "{query}");
    let lines = lifted(&base, upload["id"].as_str().unwrap(), query, "urn:g");
    let of = |end: &str| lines.iter().filter(|l| l.contains(end)).count();
    assert_eq!(
        (of("/Code>"), of("/Naam>"), of("/Km>")),
        (2, 2, 2),
        "{lines:?}"
    );
    // Said to be of tabs, or of commas: read so.
    for (options, text, columns) in [
        (
            "csv.headers=true,csv.delimiter=%2509",
            "a\tb;c;d\n1\t2\n",
            2,
        ),
        ("csv.headers=true,csv.delimiter=%252C", "a,b;c;d\n1,2\n", 2),
    ] {
        let path = format!("/kg/import?name=other.csv&options={options}");
        let (code, body) = post(&base, &path, text.as_bytes());
        assert_eq!(code, 201, "{body}");
        let upload: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            upload["kinds"][0]["columns"].as_array().unwrap().len(),
            columns,
            "{body}"
        );
    }
}

/// #2051: a CSV file that is not in UTF-8 is read as Windows-1252, which holds Latin-1, and the
/// query it drafts says so.
#[test]
fn a_csv_file_in_windows_1252() {
    let base = start();
    let csv = b"id;name;l\xe4nge\n1;Li\xe8ge;1,5\n2;K\xf6ln \x80;2,5\n";
    let (code, body) = post(&base, "/kg/import?name=win.csv", csv);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        upload["options"],
        "csv.headers=true,csv.delimiter=;,charset=windows-1252"
    );
    assert!(
        upload["warnings"][0]
            .as_str()
            .unwrap()
            .contains("l\u{e4}nge"),
        "{body}"
    );
    let query = upload["query"].as_str().unwrap();
    let lines = lifted(&base, upload["id"].as_str().unwrap(), query, "urn:g").join("\n");
    assert!(lines.contains("\"Li\u{e8}ge\""), "{lines}");
    assert!(lines.contains("\"K\u{f6}ln \u{20ac}\""), "{lines}");

    // Named by hand: another name of it, UTF-8, and one that is not read.
    let read = |charset: &str| {
        let options = format!("csv.headers=true,csv.delimiter=%253B,charset={charset}");
        post(
            &base,
            &format!("/kg/import?name=win.csv&options={options}"),
            csv,
        )
    };
    let (code, body) = read("ISO-8859-1");
    assert!(code == 201 && body.contains("Li\u{e8}ge"), "{body}");
    let (code, body) = read("utf-8");
    assert_eq!(code, 422, "{body}");
    assert!(
        body.contains("CSV line 1: the file is not in UTF-8"),
        "{body}"
    );
    let (code, body) = read("utf-16");
    assert_eq!(code, 422, "{body}");
    assert!(body.contains("UTF-8, windows-1252 or ISO-8859-1"), "{body}");
    // A file in UTF-8 has no such option.
    let (_, body) = post(
        &base,
        "/kg/import?name=a.csv",
        "name\nLi\u{e8}ge\n".as_bytes(),
    );
    assert!(!body.contains("charset="), "{body}");
}

/// A zip of the Shapefiles `tracks` and `platforms`.
const SHAPEFILES: &[u8] = include_bytes!("../../../docs/guide/data/tracks.zip");

#[test]
fn a_zipped_shapefile_is_drafted_with_its_geometry() {
    let base = start();
    let (code, body) = post(&base, "/kg/import?name=gis.zip", SHAPEFILES);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(upload["file"], "tracks.shp");
    assert_eq!(
        upload["shapefiles"],
        serde_json::json!(["tracks.shp", "platforms.shp"])
    );
    assert_eq!(upload["namespace"], "https://data.example.org/src/tracks/");
    assert_eq!(upload["kinds"][0]["sampled"], 2);
    assert_eq!(upload["kinds"][0]["key"], "code");
    let query = upload["query"].as_str().unwrap();
    assert!(
        query.contains("<x-sparql-anything:from-archive=upload:gis.zip,location=tracks.shp>"),
        "{query}"
    );
    let id = upload["id"].as_str().unwrap();
    let run = format!("/kg/import/{id}/run?graph=urn:tracks");
    let (code, body) = post(&base, &run, query.as_bytes());
    assert_eq!(code, 200, "{body}");
    let rows = ask(
        &base,
        "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
         PREFIX src: <https://data.example.org/src/tracks/>
         SELECT ?t ?name ?length ?g ?wkt { GRAPH <urn:tracks> {
           ?t a src:Tracks ; src:name ?name ; src:length_m ?length ; geo:hasGeometry ?g .
           ?g geo:asWKT ?wkt } } ORDER BY ?t",
    );
    let track = "https://data.example.org/src/tracks/tracks/T125";
    assert_eq!(rows.lines().count(), 3, "{rows}");
    assert!(
        rows.contains(&format!(
            "{track},Liège – Namur,60000,{track}/geometry,\"LINESTRING(5.5667 50.6244, 4.8622 50.4689)\""
        )),
        "{rows}"
    );

    // The other Shapefile, by its name, and drafted again.
    let path = "/kg/import?name=gis.zip&file=platforms.shp";
    let (code, body) = post(&base, path, SHAPEFILES);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(upload["file"], "platforms.shp");
    let id = upload["id"].as_str().unwrap();
    let (code, body) = post(&base, &format!("/kg/import/{id}/draft"), b"{}");
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("src:Platforms"), "{body}");
    assert!(body.contains("geo:asWKT ?platforms_wkt"), "{body}");

    // The names in the zip, when the options ask for them.
    let path = "/kg/import?name=gis.zip&options=archive.matches%3D.*prj";
    let (code, body) = post(&base, path, SHAPEFILES);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    assert!(upload["file"].is_null(), "{body}");
    assert!(
        upload["tree"].as_str().unwrap().contains("\"tracks.prj\""),
        "{body}"
    );
}

#[test]
fn a_part_of_a_shapefile_says_what_to_upload() {
    let base = start();
    for name in ["pipe.shp", "PIPE.SHP", "pipe.dbf", "pipe.shx"] {
        let (code, body) = post(&base, &format!("/kg/import?name={name}"), b"x");
        assert_eq!(code, 422, "{body}");
        assert!(body.contains(".shp, .shx and .dbf"), "{body}");
        assert!(body.contains("in one zip"), "{body}");
    }
}

#[test]
fn a_file_without_a_known_coordinate_system_gives_a_warning() {
    let base = start();
    let file = br#"{"type":"Feature","geometry":{"type":"Point","coordinates":[150000,170000]}}"#;
    let ask = |options: &str| {
        let path = format!("/kg/import?name=p.geojson&options={options}");
        let (code, body) = post(&base, &path, file);
        assert_eq!(code, 201, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()["warnings"].clone()
    };
    let warnings = ask("geo%3Dtrue");
    assert_eq!(warnings.as_array().unwrap().len(), 1, "{warnings}");
    let text = warnings[0].as_str().unwrap();
    assert!(
        text.starts_with("p.geojson: ") && text.contains("geo.crs=EPSG:"),
        "{text}"
    );
    assert_eq!(
        ask("geo%3Dtrue,geo.crs%3DEPSG:31370"),
        serde_json::json!([])
    );
}

/// Uploads a file, runs its draft unchanged into `<urn:g>`, and gives the upload's answer.
fn imported(base: &str, path: &str, file: &[u8]) -> Value {
    let (code, body) = post(base, path, file);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    let id = upload["id"].as_str().unwrap();
    let query = upload["query"].as_str().unwrap();
    let run = format!("/kg/import/{id}/run?graph=urn:g");
    let (code, body) = post(base, &run, query.as_bytes());
    assert_eq!(code, 200, "{body}\n{query}");
    upload
}

/// The triples of `<urn:g>` about IRIs, a line each, sorted, without prefixes.
fn triples(base: &str) -> Vec<String> {
    let rows = ask(
        base,
        "SELECT ?s ?p ?o { GRAPH <urn:g> { ?s ?p ?o FILTER(!STRENDS(STR(?p), 'wasDerivedFrom')) } }",
    );
    let mut rows: Vec<String> = rows
        .lines()
        .skip(1)
        .map(|l| {
            l.trim()
                .replace("https://data.example.org/src/", "")
                .replace("http://www.opengis.net/ont/geosparql#", "geo:")
                .replace("http://www.w3.org/1999/02/22-rdf-syntax-ns#", "rdf:")
        })
        .collect();
    rows.sort();
    rows
}

/// #1761: a GeoJSON file, imported as it is drafted, has its features with their properties and
/// geometry, and nothing of the shape of GeoJSON.
#[test]
fn a_geojson_file_is_drafted_as_its_features() {
    let base = start();
    let file = br#"{"type":"FeatureCollection","name":"valves","features":[
        {"type":"Feature","properties":{"valve_id":"V1","open":true,"tags":["a","b"],
          "made":{"year":1990}},"geometry":{"type":"Point","coordinates":[4.69,50.88]}},
        {"type":"Feature","properties":{"valve_id":"V2","open":false},
          "geometry":{"type":"LineString","coordinates":[[4.70,50.88],[4.71,50.88]]}},
        {"type":"Feature","properties":{"valve_id":"V3"},"geometry":null}]}"#;
    let upload = imported(&base, "/kg/import?name=v.geojson", file);
    assert_eq!(upload["options"], "geo=true");
    assert_eq!(upload["warnings"], serde_json::json!([]));
    let kinds: Vec<&Value> = upload["kinds"].as_array().unwrap().iter().collect();
    assert_eq!(kinds.len(), 2, "{upload}");
    assert_eq!(kinds[0]["class"], "https://data.example.org/src/v/V");
    assert_eq!(kinds[0]["records"], "features");
    assert_eq!(kinds[0]["key"], "valve_id");
    assert_eq!(kinds[0]["geometry"], true);
    assert_eq!(kinds[1]["name"], "made");
    assert_eq!(kinds[1]["geometry"], false);
    let all = triples(&base);
    let with = |start: &str| -> Vec<&str> {
        let about = all.iter().filter(|t| t.starts_with(start));
        about.map(|t| &t[start.len()..]).collect()
    };
    let mut first = with("v/v/V1,");
    first.retain(|t| !t.starts_with("v/made,"));
    assert_eq!(
        first,
        [
            "geo:hasGeometry,v/v/V1/geometry",
            "rdf:type,v/V",
            "v/open,true",
            "v/tags,a",
            "v/tags,b",
            "v/valve_id,V1"
        ],
        "{all:#?}"
    );
    assert!(all.iter().any(|t| t.ends_with(",v/year,1990")), "{all:#?}");
    assert_eq!(
        with("v/v/V1/geometry,"),
        ["geo:asWKT,POINT(4.69 50.88)"],
        "{all:#?}"
    );
    assert_eq!(
        with("v/v/V2/geometry,"),
        ["geo:asWKT,\"LINESTRING(4.70 50.88, 4.71 50.88)\""]
    );
    assert_eq!(with("v/v/V3,"), ["rdf:type,v/V", "v/valve_id,V3"]);
    assert!(!all.iter().any(|t| t.contains("Feature")), "{all:#?}");
    // They are in the OGC API, which is what the map and a GIS read.
    let (code, body) = status(ureq::get(&format!("{base}/kg/ogc/collections")).call());
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("\"id\":\"V\""), "{body}");
}

#[test]
fn geojson_features_are_named_by_their_id_or_place() {
    let base = start();
    let feature = |more: &str, x: u32| {
        format!(
            r#"{{"type":"Feature",{more}"geometry":{{"type":"Point","coordinates":[{x},50]}}}}"#
        )
    };
    // Numbers, as GDAL writes them, and a property of the same name.
    let two = [
        feature(r#""id":7,"properties":{"id":"a","kind":1},"#, 4),
        feature(r#""id":8,"properties":{"id":"a","kind":1},"#, 5),
    ]
    .join(",");
    // A .json file that is GeoJSON, with a coordinate system and members of its own.
    let file = format!(
        r#"{{"type":"FeatureCollection","source":"survey",
            "crs":{{"type":"name","properties":{{"name":"urn:ogc:def:crs:EPSG::31370"}}}},"features":[{two}]}}"#
    );
    let upload = imported(&base, "/kg/import?name=pipes.json", file.as_bytes());
    assert_eq!(upload["options"], "geo=true");
    let all = triples(&base);
    assert!(
        all.contains(&"pipes/pipes/8,pipes/id,a".to_owned()),
        "{all:#?}"
    );
    assert!(
        all.contains(&"pipes/collection,rdf:type,pipes/Collection".to_owned()),
        "{all:#?}"
    );
    assert!(
        all.iter().any(|t| t.ends_with(",pipes/feature_id,8")),
        "{all:#?}"
    );
    assert!(
        all.iter().any(|t| t.ends_with(",pipes/source,survey")),
        "{all:#?}"
    );
    assert!(
        all.iter()
            .any(|t| t
                .ends_with("geo:asWKT,<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(5 50)")),
        "{all:#?}"
    );

    // No id: by their place. A lone feature is the document.
    let base = start();
    let file = format!(
        r#"{{"type":"FeatureCollection","features":[{},{}]}}"#,
        feature(r#""properties":null,"#, 4),
        feature(r#""properties":{},"#, 5)
    );
    imported(&base, "/kg/import?name=p.geojson", file.as_bytes());
    let all = triples(&base);
    assert!(
        all.contains(&"p/p/2,geo:hasGeometry,p/p/2/geometry".to_owned()),
        "{all:#?}"
    );
    let base = start();
    let file = feature(r#""properties":{"n":"x"},"#, 4);
    imported(&base, "/kg/import?name=one.geojson", file.as_bytes());
    assert_eq!(
        triples(&base),
        [
            "one/one,geo:hasGeometry,one/one/geometry",
            "one/one,one/n,x",
            "one/one,rdf:type,one/One",
            "one/one/geometry,geo:asWKT,POINT(4 50)"
        ]
    );
}

/// #2100: numbers with a decimal comma are read as numbers, and the answer names their columns;
/// they stay text when the request says that the point is the decimal sign (#2014).
#[test]
fn a_csv_file_with_decimal_commas() {
    let file = b"code;road;km;max_height;max_ton\nB1;N201;23,689;4,0;45\nB2;N202;7;;40\n";
    for (sign, said, value) in [
        ("", "they are read as numbers, 23,689 as 23.689", "23.689"),
        ("&decimal=point", "they stay text", "23,689"),
    ] {
        let base = start();
        let upload = imported(&base, &format!("/kg/import?name=b.csv{sign}"), file);
        assert_eq!(
            upload["decimal"],
            if sign.is_empty() { "comma" } else { "point" }
        );
        let warnings = upload["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{upload}");
        let warning = warnings[0].as_str().unwrap();
        assert!(
            warning.starts_with("Numbers with a decimal comma in km and max_height: ")
                && warning.contains(said),
            "{warning}"
        );
        let all = triples(&base);
        assert!(
            all.iter()
                .any(|t| t.starts_with("b/b/B1,b/km,") && t.contains(value)),
            "{all:#?}"
        );
    }
    // Chosen by hand, also between commas; a column with points too stays text.
    let base = start();
    let file = b"id,n,m\nA,\"1,234\",\"2,5\"\nB,7,1.234\n";
    let upload = imported(&base, "/kg/import?name=d.csv&decimal=comma", file);
    let query = upload["query"].as_str().unwrap();
    assert_eq!(query.matches("REPLACE(").count(), 1, "{query}");
    assert!(
        triples(&base)
            .iter()
            .any(|t| t.starts_with("d/d/A,d/m,") && t.contains("2,5")),
    );
    let (code, body) = post(&base, "/kg/import?name=d.csv&decimal=x", file);
    assert_eq!(code, 400, "{body}");
    // Points between thousands are left out (#2279).
    let base = start();
    let file = b"id;name;len\nA1;x;1,5\nA2;z;2.000\nA3;y;1.234,56\n";
    let upload = imported(&base, "/kg/import?name=t.csv", file);
    assert_eq!(
        upload["warnings"],
        serde_json::json!([
            "Numbers with a decimal comma in len: they are read as numbers, 1.234,56 as 1234.56."
        ])
    );
    let all = triples(&base);
    for value in ["A1,t/len,1.5", "A2,t/len,2000", "A3,t/len,1234.56"] {
        assert!(all.contains(&format!("t/t/{value}")), "{value}: {all:#?}");
    }
    // Between commas, a number that is no thousand gives the note, and the text stays.
    let base = start();
    let file = b"id,name,len\nA1,x,\"1,5\"\nA2,z,\"2,25\"\n";
    let upload = imported(&base, "/kg/import?name=q.csv", file);
    assert_eq!(upload["decimal"], "point");
    assert_eq!(
        upload["warnings"],
        serde_json::json!([
            "Numbers with a decimal comma in len: they stay text, so they cannot be compared or \
             added up. Choose the comma as the decimal sign to read 1,5 as 1.5."
        ])
    );
    // Between commas it may be a thousand; other text is no number.
    for file in [
        "id,n\nA,\"1,234\"\n",
        "id;n\nA;1,5\nB;n/a\n",
        "id,n\nA,\"x, y\"\nB,\"1,5\"\n",
    ] {
        let base = start();
        let upload = imported(&base, "/kg/import?name=c.csv", file.as_bytes());
        assert_eq!(upload["warnings"], serde_json::json!([]), "{file}");
    }
}

/// #1761: the coordinates of a CSV file become geometries.
#[test]
fn a_csv_file_with_coordinates_is_drafted_with_geometries() {
    let base = start();
    let file = b"id,name,lat,lon\nS1,Gent,51.03,3.71\nS2,Brugge,51.19,3.21\nS3,Nowhere,,\n";
    let upload = imported(&base, "/kg/import?name=stops.csv", file);
    assert_eq!(upload["options"], "csv.headers=true,geo.x=lon,geo.y=lat");
    assert_eq!(
        upload["coordinates"],
        serde_json::json!({"options": "geo.x=lon,geo.y=lat", "columns": ["lon", "lat"], "needsCrs": false})
    );
    let all = triples(&base);
    assert!(
        all.contains(&"stops/stops/S1/geometry,geo:asWKT,POINT(3.71 51.03)".to_owned()),
        "{all:#?}"
    );
    assert!(
        all.contains(&"stops/stops/S1,stops/lat,51.03".to_owned()),
        "{all:#?}"
    );
    assert!(
        !all.iter()
            .any(|t| t.starts_with("stops/stops/S3/") || t.starts_with("stops/stops/S3,geo:")),
        "{all:#?}"
    );

    // WKT is not kept twice.
    let base = start();
    let file = b"code;geom\nA;POINT(3.71 51.03)\nB;POINT(3.21 51.19)\n";
    let upload = imported(&base, "/kg/import?name=w.csv", file);
    assert_eq!(
        upload["options"],
        "csv.headers=true,csv.delimiter=;,geo.wkt=geom"
    );
    assert_eq!(upload["kinds"][0]["columns"], serde_json::json!(["code"]));
    assert_eq!(
        triples(&base),
        [
            "w/w/A,geo:hasGeometry,w/w/A/geometry",
            "w/w/A,rdf:type,w/W",
            "w/w/A,w/code,A",
            "w/w/A/geometry,geo:asWKT,POINT(3.71 51.03)",
            "w/w/B,geo:hasGeometry,w/w/B/geometry",
            "w/w/B,rdf:type,w/W",
            "w/w/B,w/code,B",
            "w/w/B/geometry,geo:asWKT,POINT(3.21 51.19)"
        ]
    );

    // Metres: nothing is guessed, and the answer says what the coordinates need.
    let base = start();
    let file = b"id,x,y\nP1,150000,170000\nP2,150100,170100\n";
    let (code, body) = post(&base, "/kg/import?name=m.csv", file);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(upload["options"], "csv.headers=true");
    assert_eq!(upload["coordinates"]["needsCrs"], true);
    assert_eq!(upload["kinds"][0]["geometry"], false);
    let path =
        "/kg/import?name=m.csv&options=csv.headers%3Dtrue,geo.x%3Dx,geo.y%3Dy,geo.crs%3DEPSG:31370";
    let upload = imported(&base, path, file);
    assert_eq!(upload["warnings"], serde_json::json!([]));
    let all = triples(&base);
    assert!(
        all.contains(
            &"m/m/P1/geometry,geo:asWKT,<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)"
                .to_owned()
        ),
        "{all:#?}"
    );
    let (code, body) = post(&base, &path.replace("31370", "99999"), file);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    let warning = upload["warnings"][0].as_str().unwrap();
    assert!(
        warning.starts_with("EPSG:99999 is no coordinate system"),
        "{warning}"
    );

    // Options as they are given, unless the caller asks for the guess.
    let path = "/kg/import?name=s.csv&options=csv.headers%3Dtrue";
    for (more, options) in [
        ("", "csv.headers=true"),
        ("&geometry=guess", "csv.headers=true,geo.x=x,geo.y=y"),
    ] {
        let (code, body) = post(&base, &format!("{path}{more}"), b"x,y\n4,50\n");
        assert_eq!(code, 201, "{body}");
        let upload: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(upload["options"], options);
    }
}

/// #2046: a key that repeats, or is empty, after the first thousand rows is no key.
#[test]
fn rows_that_share_a_key_do_not_become_one_record() {
    let base = start();
    let csv: String = (0..1500)
        .map(|i| match i {
            1200 => format!("s7,Site {i}\n"),
            1300 | 1301 => format!(",Site {i}\n"),
            _ => format!("s{i},Site {i}\n"),
        })
        .collect();
    let csv = format!("id,name\n{csv}");
    let upload = imported(&base, "/kg/import?name=sites.csv", csv.as_bytes());
    assert_eq!(upload["kinds"][0]["key"], Value::Null);
    assert_eq!(upload["warnings"], serde_json::json!([]));
    let count = |graph: &str| {
        ask(
            &base,
            &format!(
                "SELECT (COUNT(DISTINCT ?s) AS ?records) (COUNT(?n) AS ?names) {{ GRAPH <{graph}> {{ ?s <https://data.example.org/src/sites/name> ?n }} }}"
            ),
        )
    };
    assert_eq!(count("urn:g"), "records,names\r\n1500,1500\r\n");

    // Chosen all the same: the answer says what happens, and a row without a key stays apart.
    let id = upload["id"].as_str().unwrap();
    let (code, body) = post(
        &base,
        &format!("/kg/import/{id}/draft"),
        br#"{"keys": {"sites": "id"}}"#,
    );
    assert_eq!(code, 200, "{body}");
    let drafted: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        drafted["warnings"],
        serde_json::json!([
            "sites: id is no key: 2 rows have a value that another has too, and those with the same value become one record",
            "sites: id is no key: 2 rows have no value for it, and the IRI comes from the row number",
        ])
    );
    lifted(&base, id, drafted["query"].as_str().unwrap(), "urn:keyed");
    assert_eq!(count("urn:keyed"), "records,names\r\n1499,1500\r\n");
    let without = ask(
        &base,
        "SELECT ?s { GRAPH <urn:keyed> { ?s <https://data.example.org/src/sites/name> 'Site 1300' } }",
    );
    assert_eq!(
        without,
        "s\r\nhttps://data.example.org/src/sites/sites/row/1301\r\n"
    );
}

/// #2049 and #2050: a column has the type of most of its values, also when one of the first does
/// not fit; and numbers may be written as `1.5e-04`.
#[test]
fn a_missing_value_among_the_first_leaves_the_others_their_type() {
    let base = start();
    let csv = "id,pm25,day,conc,code\n\
        a,NA,2026-03-01,1.5e-04,007\n\
        b,0.5,unknown,2.0e-04,12\n\
        c,1,2026-03-03,3.25e+01,13\n";
    let upload = imported(&base, "/kg/import?name=na.csv", csv.as_bytes());
    assert_eq!(
        upload["kinds"][0]["kept"],
        serde_json::json!([
            {"column": "pm25", "datatype": "xsd:decimal", "values": 1},
            {"column": "day", "datatype": "xsd:date", "values": 1},
        ])
    );
    let types = ask(
        &base,
        "SELECT ?c ?t (COUNT(*) AS ?n) { GRAPH <urn:g> { ?s ?p ?v FILTER(isLiteral(?v)) \
         BIND(STRAFTER(STR(?p), 'src/na/') AS ?c) BIND(STRAFTER(STR(DATATYPE(?v)), '#') AS ?t) } } \
         GROUP BY ?c ?t ORDER BY ?c ?t",
    );
    assert_eq!(
        types.lines().skip(1).collect::<Vec<_>>(),
        [
            "code,string,3",
            "conc,double,3",
            "day,date,2",
            "day,string,1",
            "id,string,3",
            "pm25,decimal,2",
            "pm25,string,1",
        ]
    );
}

/// #2048: an array in an array is left out, and one with a repeated value loses the repeat: the
/// answer says so.
#[test]
fn arrays_the_draft_does_not_keep_are_named() {
    let base = start();
    let json = r#"[
        {"id": "st1", "hourly": [4.0, 4.0, 5.5], "bbox": [[4.0, 50.6], [4.1, 50.7]], "tags": ["a", "b"]},
        {"id": "st2", "hourly": [1.0, 2.0], "bbox": [[3.0, 50.0], [3.1, 50.1]], "tags": []}]"#;
    let upload = imported(&base, "/kg/import?name=obs.json", json.as_bytes());
    assert_eq!(
        upload["warnings"],
        serde_json::json!([
            "obs: bbox has arrays inside arrays, which the draft leaves out",
            "obs: hourly has a value more than once in 1 record: each value is lifted once, and the order is not kept",
        ])
    );
    // The coordinates of GeoJSON are in its geometries.
    let geojson = r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
        "geometry": {"type": "LineString", "coordinates": [[4, 50], [4, 51]]},
        "properties": {"name": "x", "grid": [[1, 2], [3, 4]]}}]}"#;
    let upload = imported(&base, "/kg/import?name=l.geojson", geojson.as_bytes());
    assert_eq!(
        upload["warnings"],
        serde_json::json!(["l: grid has arrays inside arrays, which the draft leaves out"])
    );
}

/// #2047: the elements and attributes of an XML file are drafted whatever their namespace.
#[test]
fn xml_names_in_namespaces_are_drafted() {
    let base = start();
    let xml = r#"<m:monuments xmlns:m="https://example.org/monuments#" xmlns:dc="http://purl.org/dc/elements/1.1/">
        <m:monument m:id="b" status="listed"><dc:title xml:lang="nl">Belfort</dc:title><dc:title xml:lang="en">Belfry</dc:title><m:built>1240</m:built></m:monument>
        <m:monument m:id="g" status="listed"><dc:title xml:lang="nl">Gravensteen</dc:title><m:built>1180</m:built></m:monument>
    </m:monuments>"#;
    let upload = imported(&base, "/kg/import?name=monuments.xml", xml.as_bytes());
    assert_eq!(upload["warnings"], serde_json::json!([]));
    let kinds = upload["kinds"].as_array().unwrap();
    let names: Vec<&str> = kinds.iter().filter_map(|k| k["name"].as_str()).collect();
    assert_eq!(names, ["monuments", "monument", "title", "built"]);
    assert_eq!(kinds[1]["columns"], serde_json::json!(["id", "status"]));
    let rows = ask(
        &base,
        "PREFIX s: <https://data.example.org/src/monuments/> \
         PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> \
         SELECT ?m ?status ?title (LANG(?title) AS ?l) ?built { GRAPH <urn:g> { \
           ?m a s:Monument ; s:status ?status ; s:title/rdf:value ?title ; s:built/rdf:value ?built } } \
         ORDER BY ?m ?title",
    );
    assert_eq!(
        rows.replace("https://data.example.org/src/monuments/", ""),
        "m,status,title,l,built\r\n\
         monument/b,listed,Belfort,nl,1240\r\n\
         monument/b,listed,Belfry,en,1240\r\n\
         monument/g,listed,Gravensteen,nl,1180\r\n"
    );

    // Two names that differ only in their namespace are two properties.
    let xml = r#"<r xmlns:a="https://a/" xmlns:b="https://b/"><i a:n="1" b:n="2"/><i a:n="3" b:n="4"/></r>"#;
    let upload = imported(&base, "/kg/import?name=two.xml", xml.as_bytes());
    assert_eq!(
        upload["kinds"][1]["columns"],
        serde_json::json!(["n", "n_"])
    );
}

/// #2209: a file goes into the default graph, where the pages and the search read it; the classes of
/// one in a graph of its own say where their records are.
#[test]
fn a_file_goes_into_the_default_graph_or_one_of_its_own() {
    let classes = |base: &str| -> Value {
        let answer = ureq::get(&format!("{base}/kg/search/classes"))
            .call()
            .unwrap()
            .into_string()
            .unwrap();
        let answer: Value = serde_json::from_str(&answer).unwrap();
        let class = &answer["classes"][0];
        serde_json::json!([class["title"], class["count"], class["graphs"]])
    };
    let file = b"id,name\nA,one\nB,two\n";
    for (target, graph, named, found) in [
        (
            "graph=default",
            "default",
            false,
            serde_json::json!(["Things", 2, null]),
        ),
        (
            "default",
            "default",
            false,
            serde_json::json!(["Things", 2, null]),
        ),
        (
            "graph=urn:import:things",
            "urn:import:things",
            true,
            serde_json::json!(["Things", 0, ["urn:import:things"]]),
        ),
    ] {
        let base = start();
        let mut before = 0;
        for round in 0..2 {
            let (code, body) = post(&base, "/kg/import?name=things.csv", file);
            assert_eq!(code, 201, "{body}");
            let upload: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(upload["namedGraphs"], named && round == 1, "{target}");
            assert_eq!(upload["unionDefaultGraph"], false);
            let id = upload["id"].as_str().unwrap();
            let query = upload["query"].as_str().unwrap();
            let run = format!("/kg/import/{id}/run");
            let (code, body) = post(&base, &format!("{run}?{target}"), query.as_bytes());
            assert_eq!(code, 200, "{body}");
            let ran: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(ran["graph"], graph, "{ran}");
            assert_eq!(ran["before"], before, "{ran}");
            // The same file again adds only what says when it was read.
            before = ran["after"].as_u64().unwrap();
            assert!(before >= 6, "{ran}");
            let (code, body) = post(&base, &run, query.as_bytes());
            assert_eq!(code, 400, "{body}");
        }
        assert_eq!(classes(&base), found, "{target}");
    }
}

/// #2216: the draft of a sheet has its dates and times as they are in it, without a time zone.
#[test]
fn a_workbook_keeps_its_dates_and_times() {
    let base = start();
    let xlsx = include_bytes!("../../tripletrail-fx/tests/spreadsheet-dates/tides.xlsx");
    let upload = imported(&base, "/kg/import?name=tides.xlsx", xlsx);
    assert_eq!(upload["warnings"], serde_json::json!([]), "{upload}");
    let rows = ask(
        &base,
        "SELECT (STRAFTER(STR(?p), 'tides/') AS ?k) ?o (STRAFTER(STR(DATATYPE(?o)), '#') AS ?t) \
         { GRAPH <urn:g> { ?s ?p ?o FILTER(isLiteral(?o)) } } ORDER BY ?k ?o",
    );
    let rows: Vec<_> = rows.lines().skip(1).map(str::trim).collect();
    assert_eq!(
        rows,
        [
            "Date,2026-12-26,date",
            "Date,2026-12-27,date",
            "Depth,4.5,decimal",
            "Depth,5,decimal",
            "ETA,2026-12-26T13:15:00,dateTime",
            "ETA,2026-12-27T00:00:00,dateTime",
            "High%20water,00:00:00,time",
            "High%20water,07:30:00,time",
            "High%20water,20:05:30,time",
        ]
    );
}

/// #2413, #2415: a workbook with formulas and whole numbers gives the records that the same table as
/// a CSV file gives, and says when the file does not hold the formulas' values.
#[test]
fn a_workbook_gives_what_a_csv_file_does() {
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tripletrail-fx/tests/spreadsheet-formulas/"
    );
    let import = |name: &str, bytes: &[u8]| {
        let base = start();
        let upload = imported(&base, &format!("/kg/import?name={name}"), bytes);
        let rows = ask(
            &base,
            "SELECT (STRAFTER(STR(?s), 'src/') AS ?r) (STRAFTER(STR(?p), 'culverts/') AS ?k) \
             (STR(?o) AS ?v) (STRAFTER(STR(DATATYPE(?o)), '#') AS ?t) \
             { GRAPH <urn:g> { ?s ?p ?o FILTER(isLiteral(?o)) } } ORDER BY ?r ?k",
        );
        (upload, rows.replace('\r', ""))
    };
    let csv = "id,length,width,price,deck_area,next_inspection,status,note,2026\n\
               10000001,10,5,1.25,50,2022-05-01,small,,1\n\
               10000002,20,4.5,2,90,2022-06-01,large,,2\n\
               123456789012,3,2,0.1,6,2022-07-01,small,,3\n";
    let (_, expected) = import("culverts.csv", csv.as_bytes());
    assert!(
        expected.contains("culverts/culverts/10000001,deck_area,50,integer"),
        "{expected}"
    );
    for name in ["culverts.xlsx", "culverts.ods", "culverts.xls"] {
        let bytes = std::fs::read(format!("{folder}{name}")).unwrap();
        let (upload, rows) = import(name, &bytes);
        assert_eq!(rows, expected, "{name}");
        assert_eq!(upload["warnings"], serde_json::json!([]), "{name}");
    }
    let bytes = std::fs::read(format!("{folder}unsaved.xlsx")).unwrap();
    let (upload, _) = import("culverts.xlsx", &bytes);
    let warning = upload["warnings"][0].as_str().unwrap();
    assert!(
        warning.contains("formulas without their values in deck_area"),
        "{warning}"
    );
}

/// #2028: a workbook's sheets are drafted with the names in their first row.
#[test]
fn a_workbook_is_drafted_sheet_by_sheet() {
    let base = start();
    let xlsx = include_bytes!("../../../docs/guide/data/network.xlsx");
    let upload = imported(&base, "/kg/import?name=network.xlsx", xlsx);
    let kinds: Vec<_> = upload["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| (k["name"].clone(), k["columns"].clone(), k["key"].clone()))
        .collect();
    assert_eq!(
        serde_json::json!(kinds),
        serde_json::json!([
            ["Stations", ["Code", "Name", "Km"], "Code"],
            ["Track sections", ["Name", "Length", "From"], null],
        ])
    );
    // The third row has no name, and the second is blank.
    let values: Vec<String> = triples(&base)
        .into_iter()
        .filter(|l| l.starts_with("network/track-sections/"))
        .map(|l| l.replace("network/", ""))
        .collect();
    assert_eq!(
        values,
        [
            "track-sections/1,From,FBMZ",
            "track-sections/1,Length,51.3",
            "track-sections/1,Name,L50A",
            "track-sections/1,rdf:type,TrackSections",
            "track-sections/3,From,FGSP",
            "track-sections/3,Length,14",
            "track-sections/3,rdf:type,TrackSections",
            "track-sections/4,From,FGSP",
            "track-sections/4,Name,L59",
            "track-sections/4,rdf:type,TrackSections",
        ]
    );
}

/// Enterprise #289: a header of very many columns is read in time, and one that names many
/// alike is refused with the reason.
#[test]
fn a_file_of_very_many_columns() {
    let base = start();
    let row = |cell: &dyn Fn(usize) -> String| (0..100_000).map(cell).collect::<Vec<_>>().join(",");
    let started = std::time::Instant::now();
    let ones = row(&|_| "1".to_owned());
    let file = format!("{}\n{ones}\n", row(&|i| format!("c{i}")));
    let (code, body) = post(&base, "/kg/import?name=wide.csv", file.as_bytes());
    assert_eq!(code, 201, "{body}");
    assert!(body.contains("leaves out 99940 more"), "{body}");
    let file = format!("{}\n{ones}\n", row(&|_| "same".to_owned()));
    let (code, body) = post(&base, "/kg/import?name=wide.csv", file.as_bytes());
    assert_eq!(code, 422, "{body}");
    assert!(body.contains("too many columns"), "{body}");
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

/// A file without records says so, rather than drafting a query that adds nothing in silence.
#[test]
fn a_file_without_records_says_so() {
    let base = start();
    let (code, body) = post(&base, "/kg/import?name=list.json", b"[[1, 2], [3, 4]]");
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(upload["kinds"], serde_json::json!([]));
    let warning = upload["warnings"][0].as_str().unwrap();
    assert!(
        warning.starts_with("No records were found in list.json"),
        "{warning}"
    );
}

/// `rows` rows of `id,x`, the numbers from 0, with `last` as the row after them.
fn numbered(rows: usize, last: &str) -> Vec<u8> {
    let rows: String = (0..rows).map(|i| format!("{i},{i}\n")).collect();
    format!("id,x\n{rows}{last}\n").into_bytes()
}

/// A long CSV file is read some rows at a time. What only its last row says counts too.
#[test]
fn the_last_row_of_a_long_file_counts() {
    let base = start();
    let draft = |last: &str| {
        let (code, body) = post(&base, "/kg/import?name=long.csv", &numbered(70_000, last));
        assert_eq!(code, 201, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let text = |v: &Value| v.to_string();

    let good = draft("70000,70000");
    assert_eq!(good["whole"], false);
    assert_eq!(good["kinds"][0]["key"], "id");
    assert!(!text(&good["warnings"]).contains("long"), "{good}");
    let query = good["query"].as_str().unwrap();
    assert!(query.contains("xsd:integer(STR(?__long_x))"), "{query}");

    // An identifier that comes twice is no key, and a decimal makes the column one of decimals.
    let shared = draft("5,2.5");
    assert!(shared["kinds"][0]["key"].is_null(), "{shared}");
    let query = shared["query"].as_str().unwrap();
    assert!(query.contains("xsd:decimal(STR(?__long_x))"), "{query}");

    // So is one that a row leaves out.
    let left_out = draft(",7");
    assert!(left_out["kinds"][0]["key"].is_null(), "{left_out}");

    // The key that the caller chooses stays, with a warning about the rows that share a value.
    let id = shared["id"].as_str().unwrap();
    let (code, body) = post(
        &base,
        &format!("/kg/import/{id}/draft"),
        br#"{"keys": {"long": "id"}}"#,
    );
    assert_eq!(code, 200, "{body}");
    let chosen: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(chosen["kinds"][0]["key"], "id");
    assert!(
        text(&chosen["warnings"]).contains("become one record"),
        "{chosen}"
    );
}

/// The reading of a file ends at the timeout, and keeps to the memory of a query.
#[test]
fn reading_a_file_keeps_to_the_limits() {
    let csv = numbered(400_000, "1,1");
    let base = start_with(Options {
        timeout: Some(std::time::Duration::from_millis(500)),
        ..Options::default()
    });
    let (code, body) = post(&base, "/kg/import?name=long.csv", &csv);
    assert_eq!(code, 503, "{body}");
    // A small file is read as before.
    assert_eq!(post(&base, "/kg/import?name=sections.csv", CSV).0, 201);

    let dir = tripletrail_testdir::tempdir("import-memory");
    let limits = dir.join("limits.json");
    std::fs::write(&limits, r#"{"default": {"queryMemory": "20MiB"}}"#).unwrap();
    let base = start_with(Options {
        limits: Some(limits),
        ..Options::default()
    });
    let items: Vec<String> = (0..100_000).map(|i| format!("{{\"a\":{i}}}")).collect();
    let json = format!("[{}]", items.join(","));
    let (code, body) = post(&base, "/kg/import?name=long.json", json.as_bytes());
    assert_eq!(code, 503, "{body}");
    assert!(body.contains("memory"), "{body}");
    assert_eq!(post(&base, "/kg/import?name=sections.csv", CSV).0, 201);
}

/// Two files are read at once. The others are told to come back.
#[test]
fn a_few_files_are_read_at_once() {
    let base = start();
    let csv = numbered(150_000, "1,1");
    let answers: Vec<(u16, Option<String>)> = std::thread::scope(|scope| {
        let send = || {
            let answer = ureq::post(&format!("{base}/kg/import?name=long.csv"))
                .set("Authorization", "Bearer w")
                .send_bytes(&csv);
            match answer {
                Ok(r) | Err(ureq::Error::Status(_, r)) => {
                    (r.status(), r.header("Retry-After").map(str::to_owned))
                }
                Err(e) => panic!("{e}"),
            }
        };
        let all: Vec<_> = (0..6).map(|_| scope.spawn(send)).collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let count = |status| answers.iter().filter(|a| a.0 == status).count();
    assert!(count(201) >= 2 && count(503) >= 1, "{answers:?}");
    assert_eq!(count(201) + count(503), 6, "{answers:?}");
    let told = |a: &&(u16, Option<String>)| a.0 == 503 && a.1.is_none();
    assert!(!answers.iter().any(|a| told(&a)), "{answers:?}");
    // Their turns are given back.
    assert_eq!(post(&base, "/kg/import?name=sections.csv", CSV).0, 201);
}

/// Sends `file` as `name` and answers its id and drafted query.
fn sent(base: &str, name: &str, file: &[u8]) -> (String, String) {
    let (code, body) = post(base, &format!("/kg/import?name={name}"), file);
    assert_eq!(code, 201, "{body}");
    let upload: Value = serde_json::from_str(&body).unwrap();
    (
        upload["id"].as_str().unwrap().to_owned(),
        upload["query"].as_str().unwrap().to_owned(),
    )
}

/// What `step` (`compare` or `run`) answers for the drafted query of the file.
fn step(base: &str, (id, query): &(String, String), step: &str) -> Value {
    let (code, body) = post(base, &format!("/kg/import/{id}/{step}"), query.as_bytes());
    assert_eq!(code, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

/// `[existing, differing, unnamed]` of a comparison of the whole file.
fn compared(base: &str, file: &(String, String), graph: &str) -> [u64; 3] {
    let found = step(base, file, &format!("compare?graph={graph}"));
    assert_eq!(found["complete"], true, "{found}");
    ["existing", "differing", "unnamed"].map(|k| found[k].as_u64().unwrap())
}

#[test]
fn a_new_version_of_a_file_is_compared_and_can_replace_the_values() {
    let base = start();
    let values = |key: &str| {
        ask(
            &base,
            &format!(
                "SELECT ?v {{ ?s ?p ?v FILTER(STRENDS(STR(?p), \"/{key}\")) }} ORDER BY STR(?v)"
            ),
        )
        .lines()
        .skip(1)
        .collect::<Vec<_>>()
        .join(",")
    };
    let first = sent(&base, "s.csv", b"id,speed,road\nS1,160,N8\nS2,120,N9\n");
    assert_eq!(compared(&base, &first, "default"), [0, 0, 0]);
    step(&base, &first, "run?graph=default");
    assert_eq!(compared(&base, &first, "default"), [2, 0, 0]);
    // Another graph has none of it.
    assert_eq!(compared(&base, &first, "urn:g"), [0, 0, 0]);

    let second = sent(
        &base,
        "s.csv",
        b"id,speed,road\nS1,120,N8\nS2,120,\nS3,90,N8\n",
    );
    assert_eq!(compared(&base, &second, "default"), [2, 1, 0]);
    // The comparison writes nothing.
    assert_eq!(values("speed"), "120,160");

    // Something else said of the record stays, as does what the new file leaves empty.
    ureq::post(&format!("{base}/kg/update"))
        .set("Authorization", "Bearer w")
        .set("Content-Type", "application/sparql-update")
        .send_string("INSERT { ?s <urn:note> \"kept\" } WHERE { ?s a ?t }")
        .unwrap();
    step(&base, &second, "run?graph=default&replace=true");
    assert_eq!(values("speed"), "120,120,90");
    assert_eq!(values("road"), "N8,N8,N9");
    assert_eq!(
        ask(&base, "SELECT (COUNT(*) AS ?n) { ?s <urn:note> ?o }").trim(),
        "n\r\n2"
    );
    assert_eq!(compared(&base, &second, "default"), [3, 0, 0]);

    // Added, the default: both values.
    step(&base, &first, "run?graph=default");
    assert_eq!(values("speed"), "120,120,160,90");
}

#[test]
fn replacing_keeps_lists_and_other_languages_and_leaves_no_nested_record_behind() {
    let base = start();
    let old = br#"{"stops":[{"id":"A","tags":["p","q"],"at":{"street":"S"}},{"id":"B"}]}"#;
    let new = br#"{"stops":[{"id":"A","tags":["q","r"],"at":{"street":"T"}},{"id":"B"}]}"#;
    let first = sent(&base, "n.json", old);
    step(&base, &first, "run?graph=default");
    let second = sent(&base, "n.json", new);
    // `r` is new beside `p` and `q`; the nested record has no id to compare it by.
    let [_, differing, unnamed] = compared(&base, &second, "default");
    assert_eq!((differing, unnamed), (1, 1));
    let run = step(&base, &second, "run?graph=default&replace=true");
    assert_eq!(run["before"], run["after"], "{run}");
    let all = ask(
        &base,
        "SELECT ?v { ?s ?p ?v FILTER(isLiteral(?v)) } ORDER BY ?v",
    );
    assert_eq!(all.replace("\r\n", " ").trim(), "v A B T q r");

    // By language: a new Dutch name replaces the Dutch one only.
    let named = |names: &str| {
        format!(
            "CONSTRUCT {{ <urn:x> <urn:name> ?n }} WHERE {{ VALUES ?n {{ {names} }} \
             SERVICE <x-sparql-anything:location=n.json> {{ ?r a <http://sparql.xyz/facade-x/ns/Root> }} }}"
        )
    };
    let id = second.0;
    step(
        &base,
        &(id.clone(), named(r#""Gent"@nl "Gand"@fr"#)),
        "run?graph=default",
    );
    let dutch = (id, named(r#""Gent-Stad"@nl"#));
    assert_eq!(compared(&base, &dutch, "default"), [1, 1, 0]);
    step(&base, &dutch, "run?graph=default&replace=true");
    let names = ask(
        &base,
        "SELECT ?n { <urn:x> <urn:name> ?n } ORDER BY STR(?n)",
    );
    assert_eq!(names.replace("\r\n", " ").trim(), "n Gand Gent-Stad");
}

#[test]
fn of_a_long_file_the_first_rows_are_compared() {
    let base = start();
    let first = sent(&base, "s.csv", b"id,speed\nS1,160\nS2,1\n");
    let mut long = String::from("id,speed,note\nS1,120,\"a\nb\"\n");
    for i in 0..90 {
        long.push_str(&format!("L{i},120,\"{}\n\"\n", "x".repeat(100_000)));
    }
    let long = sent(&base, "s.csv", long.as_bytes());
    // Into a graph without triples there is nothing to look for.
    assert_eq!(compared(&base, &long, "default"), [0, 0, 0]);
    step(&base, &first, "run?graph=default");
    let found = step(&base, &long, "compare?graph=default");
    assert_eq!(found["complete"], false, "{found}");
    assert_eq!(
        (&found["existing"], &found["differing"]),
        (&1.into(), &1.into())
    );
}
