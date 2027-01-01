//! The JSON-LD REST API generated from the shapes (#143).

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::{JsonLdProfileSet, RdfFormat};
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail_server::{Options, Server};

fn start(engine: Engine) -> String {
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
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

fn get(url: &str) -> (u16, String, Value) {
    match ureq::get(url).call() {
        Ok(r) => {
            let kind = r.content_type().to_owned();
            (
                r.status(),
                kind,
                serde_json::from_str(&r.into_string().unwrap()).unwrap(),
            )
        }
        Err(ureq::Error::Status(code, r)) => {
            (code, String::new(), Value::String(r.into_string().unwrap()))
        }
        Err(e) => panic!("{e}"),
    }
}

const DATA: &str = "@prefix ex: <http://example.com/> .\n\
    @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
    @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
    @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
    ex:o1 a ex:Operator ; rdfs:label \"Infrabel\" .\n\
    ex:o2 a ex:Operator ; rdfs:label \"SNCF Réseau\" .\n\
    ex:o3 a ex:Operator ; rdfs:label \"A<B->C\" .\n\
    ex:o4 a ex:Operator ; rdfs:label \"=1+1\", \"-2.5\" .\n";

fn data() -> String {
    let mut ttl = DATA.to_owned();
    // A depot with more values of one key than a record gives.
    for i in 0..1500 {
        ttl.push_str(&format!("ex:d1 a ex:Depot ; ex:holds ex:w{i:04} .\n"));
    }
    for i in 0..12 {
        let (country, operator) = if i < 8 { ("BE", "o1") } else { ("FR", "o2") };
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; rdfs:label \"Station {i}\"@en, \"Gare {i}\"@fr ; \
             ex:country \"{country}\" ; ex:tracks {} ; ex:open {} ; ex:opened \"2001-01-0{}\"^^xsd:date ; \
             ex:hasOperator ex:{operator} ; ex:platform ex:p{i}a, ex:p{i}b ; \
             geo:hasGeometry [ geo:asWKT \"POINT({i} 50)\"^^geo:wktLiteral ] .\n\
             ex:p{i}a a ex:Platform . ex:p{i}b a ex:Platform .\n",
            i % 3 + 1,
            i % 2 == 0,
            i % 9 + 1,
        ));
    }
    ttl
}

#[test]
fn records_from_the_shapes() {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    let base = start(engine);
    let api = format!("{base}/kg/api");

    let (status, kind, index) = get(&format!("{api}/v1"));
    assert_eq!(status, 200);
    assert_eq!(kind, "application/json");
    let ids: Vec<&str> = index["datasets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["Depot", "Operator", "Platform", "Station"], "{index}");
    let station = &index["datasets"][3];
    assert_eq!(station["count"], 12);
    assert_eq!(station["href"], format!("{api}/v1/Station"));

    // A page of records, JSON-LD by default, with a next link.
    let (status, kind, page) = get(&format!("{api}/v1/Station?limit=5"));
    assert_eq!(status, 200, "{page}");
    assert_eq!(kind, "application/ld+json");
    let records = page["@graph"].as_array().unwrap();
    assert_eq!(records.len(), 5);
    let next = page["next"].as_str().unwrap();
    assert!(next.ends_with("/v1/Station?limit=5&offset=5"), "{next}");
    let (_, _, last) = get(&format!("{api}/v1/Station?limit=5&offset=10"));
    assert_eq!(last["@graph"].as_array().unwrap().len(), 2);
    assert!(last["next"].is_null());
    assert!(last["prev"].is_string());

    // One record: typed values, a list where many are allowed, a reference with its label,
    // a language map.
    let one = format!("{api}/v1/Station/{}", "http%3A%2F%2Fexample.com%2Fs1");
    let (status, _, record) = get(&one);
    assert_eq!(status, 200, "{record}");
    assert_eq!(record["id"], "http://example.com/s1");
    assert_eq!(record["type"], "http://example.com/Station");
    assert_eq!(record["tracks"], 2);
    assert_eq!(record["open"], false);
    assert_eq!(record["country"], "BE");
    assert_eq!(record["opened"], "2001-01-02");
    assert_eq!(
        record["label"],
        json!({ "en": "Station 1", "fr": "Gare 1" })
    );
    assert_eq!(
        record["hasOperator"],
        json!({ "id": "http://example.com/o1", "type": "http://example.com/Operator", "label": "Infrabel" })
    );
    assert_eq!(
        record["platform"],
        json!([
            { "id": "http://example.com/p1a", "type": "http://example.com/Platform" },
            { "id": "http://example.com/p1b", "type": "http://example.com/Platform" },
        ])
    );
    let context = &record["@context"];
    assert_eq!(context["tracks"]["@id"], "http://example.com/tracks");
    assert_eq!(
        context["opened"]["@type"],
        "http://www.w3.org/2001/XMLSchema#date"
    );
    assert_eq!(context["label"]["@container"], "@language");
    assert_eq!(context["hasOperator"]["@type"], "@id");

    // The record as JSON-LD gives the triples it came from (but the geometry's blank node,
    // and the references' labels, which aren't statements of the record).
    let back = Engine::new_tripletrail();
    back.load(
        RdfFormat::JsonLd {
            profile: JsonLdProfileSet::empty(),
        },
        record.to_string().as_bytes(),
    )
    .unwrap();
    let triples = |engine: &Engine| -> Vec<String> {
        let QueryResults::Solutions(rows) = engine
            .query(
                "SELECT ?p ?o WHERE { <http://example.com/s1> ?p ?o FILTER(!isBlank(?o)) } ORDER BY ?p ?o",
            )
            .unwrap()
        else {
            panic!()
        };
        rows.map(|r| {
            let r = r.unwrap();
            format!("{} {}", r.get("p").unwrap(), r.get("o").unwrap())
        })
        .collect()
    };
    let original = Engine::new_tripletrail();
    original.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    assert_eq!(triples(&back), triples(&original));
    let QueryResults::Boolean(labelled) = back.query("ASK { ?r ?p \"Infrabel\" }").unwrap() else {
        panic!()
    };
    assert!(!labelled);

    // Plain JSON: no context.
    let (_, kind, plain) = get(&format!("{one}?f=json"));
    assert_eq!(kind, "application/json");
    assert!(plain["@context"].is_null());
    assert_eq!(plain["tracks"], 2);

    // Filters: a key, the label's text, a box.
    let ids = |url: &str| -> Vec<String> {
        let (status, _, page) = get(url);
        assert_eq!(status, 200, "{page}");
        let mut ids: Vec<String> = page["@graph"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                r["id"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches("http://example.com/")
                    .to_owned()
            })
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(
        ids(&format!("{api}/v1/Station?country=FR")),
        ["s10", "s11", "s8", "s9"]
    );
    assert_eq!(
        ids(&format!("{api}/v1/Station?country=FR&tracks=3")),
        ["s11", "s8"]
    );
    assert_eq!(
        ids(&format!(
            "{api}/v1/Station?hasOperator=http://example.com/o2&open=true"
        )),
        ["s10", "s8"]
    );
    assert_eq!(ids(&format!("{api}/v1/Station?q=GARE%2011")), ["s11"]);
    // Regardless of accents, either way.
    assert_eq!(ids(&format!("{api}/v1/Station?q=g%C3%A2re%2011")), ["s11"]);
    assert_eq!(
        ids(&format!("{api}/v1/Station?bbox=2.5,49,4.5,51")),
        ["s3", "s4"]
    );

    // A key with more values than a record gives: the first 1,000, and how many there are.
    let (status, _, depot) = get(&format!("{api}/v1/Depot/http%3A%2F%2Fexample.com%2Fd1"));
    assert_eq!(status, 200);
    let held = depot["holds"].as_array().unwrap();
    assert_eq!(held.len(), 1000);
    assert_eq!(held[0], "http://example.com/w0000");
    assert_eq!(held[999], "http://example.com/w0999");
    assert_eq!(depot["truncated"], json!({ "holds": 1500 }));
    assert_eq!(
        get(&format!("{api}/v1/Depot")).2["@graph"][0]["truncated"]["holds"],
        1500
    );

    // GeoJSON and CSV.
    let (status, kind, geojson) = get(&format!("{api}/v1/Station?limit=2&f=geojson&country=BE"));
    assert_eq!(status, 200, "{geojson}");
    assert_eq!(kind, "application/geo+json");
    let feature = &geojson["features"][0];
    assert_eq!(feature["type"], "Feature");
    assert_eq!(feature["geometry"]["type"], "Point");
    assert_eq!(feature["properties"]["country"], "BE");
    assert!(feature["properties"]["id"].is_null());
    assert!(geojson["next"].as_str().unwrap().contains("offset=2"));
    let (_, _, one_feature) = get(&format!("{one}?f=geojson"));
    assert_eq!(one_feature["id"], "http://example.com/s1");
    assert_eq!(one_feature["geometry"]["coordinates"], json!([1, 50]));
    assert_eq!(get(&format!("{api}/v1/Operator?f=geojson")).0, 400);
    let response = ureq::get(&format!("{api}/v1/Station?limit=1&f=csv&country=BE"))
        .call()
        .unwrap();
    assert_eq!(response.content_type(), "text/csv");
    assert!(response.header("Link").unwrap().contains("rel=\"next\""));
    let text = response.into_string().unwrap();
    let mut lines = text.lines();
    let header = lines.next().unwrap();
    assert!(header.starts_with("id,type,"), "{header}");
    let row = lines.next().unwrap();
    let column = |name: &str| header.split(',').position(|c| c == name).unwrap();
    let cells: Vec<&str> = row.split(',').collect();
    assert_eq!(cells[column("country")], "BE", "{text}");
    assert_eq!(
        cells[column("hasOperator")],
        "http://example.com/o1",
        "{text}"
    );
    assert!(cells[column("platform")].contains(" | "), "{text}");

    // A cell that a spreadsheet would read as a formula is text.
    let text = ureq::get(&format!(
        "{api}/v1/Operator/http%3A%2F%2Fexample.com%2Fo4?f=csv"
    ))
    .call()
    .unwrap()
    .into_string()
    .unwrap();
    assert!(text.contains(",'-2.5 | =1+1"), "{text}");
    // Accept chooses the format when f doesn't.
    let by_accept = |accept: &str| {
        ureq::get(&format!("{api}/v1/Station?limit=1"))
            .set("Accept", accept)
            .call()
            .unwrap()
            .content_type()
            .to_owned()
    };
    assert_eq!(by_accept("application/geo+json"), "application/geo+json");
    assert_eq!(by_accept("text/csv, application/json;q=0.5"), "text/csv");
    assert_eq!(by_accept("application/json"), "application/json");
    assert_eq!(by_accept("text/html,*/*;q=0.8"), "application/ld+json");

    // The docs: the admin UI's API page (Swagger UI, #1489) and its files.
    let docs = index["docs"].as_str().unwrap();
    assert!(docs.ends_with("/$/ui/api/kg"), "{docs}");
    let html = ureq::get(docs).call().unwrap().into_string().unwrap();
    assert!(html.contains("id=\"page-api\""), "{html}");
    let module = ureq::get(&format!("{base}/$/ui/tools/api.js"))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(module.contains("SwaggerUIBundle"), "{module}");
    for file in [
        "swagger-ui/swagger-ui-bundle.js",
        "swagger-ui/swagger-ui.css",
        "swagger-ui/LICENSE",
    ] {
        let r = ureq::get(&format!("{base}/$/ui/vendor/{file}"))
            .call()
            .unwrap();
        assert_eq!(r.status(), 200, "{file}");
    }

    // Errors.
    let operators = get(&format!("{api}/v1/Operator?q=reseau&f=json")).2;
    assert_eq!(
        operators["records"][0]["id"], "http://example.com/o2",
        "{operators}"
    );
    let operators = get(&format!("{api}/v1/Operator?q=a%3Cb-%3Ec&f=json")).2;
    assert_eq!(
        operators["records"][0]["id"], "http://example.com/o3",
        "{operators}"
    );
    assert_eq!(get(&format!("{api}/v1/Nothing")).0, 404);
    // A box as four parameters reads as one with commas (#2003), and a part of one is none.
    let boxed = |query: &str| get(&format!("{api}/v1/Station?f=json&{query}"));
    let whole = boxed("bbox=-10,-10,60,60");
    assert_eq!(whole.0, 200);
    assert!(!whole.2["records"].as_array().unwrap().is_empty());
    let apart = boxed("bbox=-10&bbox=-10&bbox=60&bbox=60");
    assert_eq!(apart.2["records"], whole.2["records"]);
    assert_eq!(boxed("bbox=-10&bbox=-10").0, 400);
    assert_eq!(get(&format!("{api}/v1/Station?colour=red")).0, 400);
    assert_eq!(get(&format!("{api}/v1/Operator?bbox=0,0,1,1")).0, 400);
    assert_eq!(
        get(&format!("{api}/v1/Station/http%3A%2F%2Fexample.com%2Fo1")).0,
        404
    );
    assert_eq!(get(&format!("{api}/v1/Station?f=xml")).0, 406);

    // The OpenAPI definition.
    let (status, kind, openapi) = get(&format!("{api}/openapi.json"));
    assert_eq!(status, 200);
    assert!(
        kind.starts_with("application/vnd.oai.openapi+json"),
        "{kind}"
    );
    assert_eq!(openapi["openapi"], "3.1.0");
    let list = &openapi["paths"]["/v1/Station"]["get"];
    let names: Vec<&str> = list["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    for name in ["limit", "offset", "q", "bbox", "country", "hasOperator"] {
        assert!(names.contains(&name), "{name}: {names:?}");
    }
    // A box is one parameter with commas, not a parameter per number (#2003).
    let bbox = list["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "bbox")
        .unwrap();
    assert_eq!(
        (&bbox["style"], &bbox["explode"]),
        (&"form".into(), &false.into())
    );
    // The definition's parameters are those the endpoint takes, as its own 400 lists them
    // (#1305): q and timeout too.
    // An error comes back as its text.
    let refused: Value = serde_json::from_str(
        get(&format!("{api}/v1/Station?colour=red"))
            .2
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let detail = refused["detail"]
        .as_str()
        .unwrap_or_else(|| panic!("{refused}"));
    let takes: std::collections::BTreeSet<&str> = detail
        .split("this resource takes ")
        .nth(1)
        .unwrap_or_else(|| panic!("{detail}"))
        .split(", ")
        .collect();
    let defined_params: std::collections::BTreeSet<&str> = names.iter().copied().collect();
    assert_eq!(defined_params, takes);
    // Every format f names has its content type, and a format it does not name is 406.
    let content: Vec<&str> = list["responses"]["200"]["content"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for kind in [
        "application/ld+json",
        "application/json",
        "application/geo+json",
        "text/csv",
    ] {
        assert!(content.contains(&kind), "{kind}: {content:?}");
    }
    assert!(list["responses"]["406"].is_object(), "{list}");
    let one = &openapi["paths"]["/v1/Station/{id}"]["get"];
    assert!(one["responses"]["406"].is_object(), "{one}");
    assert!(
        one["responses"]["200"]["content"]["text/csv"].is_object(),
        "{one}"
    );
    // Without a geometry, no GeoJSON.
    let operators = &openapi["paths"]["/v1/Operator"]["get"];
    assert!(
        operators["responses"]["200"]["content"]["application/geo+json"].is_null(),
        "{operators}"
    );
    assert_eq!(
        operators["parameters"][0]["schema"]["enum"],
        serde_json::json!(["jsonld", "json", "csv"])
    );
    let schema = &openapi["components"]["schemas"]["Station"]["properties"];
    assert_eq!(schema["tracks"]["type"], "integer");
    assert_eq!(
        schema["hasOperator"]["$ref"],
        "#/components/schemas/Reference"
    );
    assert_eq!(schema["platform"]["type"], "array");
    assert!(openapi["paths"]["/v1/Station/{id}"]["get"].is_object());

    // What the Spectral OpenAPI rules ask: a contact, and every operation with a unique
    // operationId, a description and tags that are defined.
    assert!(openapi["info"]["contact"].is_object());
    let defined: Vec<&str> = openapi["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let mut ids = std::collections::HashSet::new();
    for (path, item) in openapi["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            let at = format!("{method} {path}");
            assert!(
                ids.insert(op["operationId"].as_str().unwrap().to_owned()),
                "{at}"
            );
            assert!(!op["description"].as_str().unwrap().is_empty(), "{at}");
            for tag in op["tags"].as_array().unwrap() {
                assert!(defined.contains(&tag.as_str().unwrap()), "{at}: {tag}");
            }
        }
    }

    // The same definition as YAML.
    let response = ureq::get(&format!("{api}/openapi.yaml")).call().unwrap();
    assert!(
        response
            .content_type()
            .starts_with("application/vnd.oai.openapi"),
        "{}",
        response.content_type()
    );
    let text = response.into_string().unwrap();
    let docs = yaml_rust2::YamlLoader::load_from_str(&text).unwrap();
    let yaml = &docs[0];
    assert_eq!(yaml["openapi"].as_str(), Some("3.1.0"), "{text}");
    let get = &yaml["paths"]["/v1/Station"]["get"];
    assert_eq!(
        get["parameters"].as_vec().unwrap().len(),
        list["parameters"].as_array().unwrap().len()
    );
    assert!(!get["responses"]["200"].is_badvalue(), "{text}");
    assert_eq!(
        yaml["components"]["schemas"]["Station"]["properties"]["tracks"]["type"].as_str(),
        Some("integer")
    );
}

const TOKEN: &str = "admin-secret";

/// Sends `body` (JSON) with `method`; the status and the answer as JSON (or text).
fn send(method: &str, url: &str, body: Option<&Value>) -> (u16, Value) {
    let request = ureq::request(method, url);
    let result = match body {
        Some(b) => request
            .set("Content-Type", "application/json")
            .send_string(&b.to_string()),
        None => request.call(),
    };
    let (code, r) = match result {
        Ok(r) => (r.status(), r),
        Err(ureq::Error::Status(code, r)) => (code, r),
        Err(e) => panic!("{e}"),
    };
    let text = r.into_string().unwrap();
    (
        code,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

/// A write: its status, its `TripleTrail-Violations` header, and its answer.
fn write(method: &str, url: &str, body: &Value) -> (u16, Option<String>, Value) {
    let result = ureq::request(method, url)
        .set("Content-Type", "application/json")
        .send_string(&body.to_string());
    let r = match result {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let code = r.status();
    let flagged = r.header("TripleTrail-Violations").map(str::to_owned);
    let text = r.into_string().unwrap();
    (
        code,
        flagged,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

/// The datatype that a written shape declares holds for the readers, whatever a value in the
/// data is, so that a wrong value can be corrected (#2243).
#[test]
fn a_declared_datatype_wins_over_wrong_values() {
    const SHAPES: [(&str, &str); 3] = [
        ("plain", "ex:Room"),
        ("of the superclass", "ex:Space"),
        ("with a key", "ex:Room ; tts:key \"Room\""),
    ];
    for (what, target) in SHAPES {
        let dir = tripletrail_testdir::tempdir("rest-declared-datatype");
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
                 ex:Room rdfs:subClassOf ex:Space .\n\
                 ex:R1 a ex:Room ; ex:area \"groot\" .\n\
                 ex:R2 a ex:Room ; ex:area \"klein\" .\n\
                 ex:R3 a ex:Room ; ex:area 20.5 .\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            Options {
                threads: 8,
                admin_token: Some(TOKEN.to_owned()),
                location: Some(dir.join("data")),
                ..Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        server.spawn();
        let shape = format!(
            "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix ex: <http://example.com/> .\n\
             @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             ex:S a sh:NodeShape ; sh:targetClass {target} ;\n\
               sh:property [ sh:path ex:area ; sh:datatype xsd:decimal ; sh:minInclusive 0 ] ."
        );
        let saved = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Room.ttl"))
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .send_string(&shape);
        assert!(saved.is_ok(), "{saved:?}");
        let area = || {
            let (_, _, classes) = get(&format!("{base}/kg/search/classes"));
            let class = classes["classes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["class"] == "http://example.com/Room" || c["id"] == "Room")
                .unwrap_or_else(|| panic!("{what}: {classes}"))
                .clone();
            let properties = class["properties"].as_array().unwrap().clone();
            let area = properties.into_iter().find(|p| p["key"] == "area");
            area.unwrap_or_else(|| panic!("{what}: {class}"))
        };
        let of = area();
        assert_eq!(of["kind"], "number", "{what}: {of}");
        assert_eq!(
            of["datatype"], "http://www.w3.org/2001/XMLSchema#decimal",
            "{what}: {of}"
        );
        let api = format!("{base}/kg/api/v1/Room");
        // The wrong value is shown as it is.
        let record = |r: &str| format!("{api}/http%3A%2F%2Fexample.com%2F{r}");
        let shown = get(&record("R1")).2["area"].clone();
        assert!(shown == "groot" || shown == json!(["groot"]), "{shown}");
        for (r, to) in [("R3", json!(12)), ("R1", json!(8)), ("R2", json!(9.5))] {
            let (status, flagged, made) = write("PATCH", &record(r), &json!({ "area": to }));
            assert_eq!((status, flagged), (200, None), "{what}: {made}");
        }
        let ask = ureq::get(&format!("{base}/kg/query"))
            .query(
                "query",
                "ASK { ?r <http://example.com/area> ?a \
                 FILTER(DATATYPE(?a) != <http://www.w3.org/2001/XMLSchema#decimal>) }",
            )
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap();
        let ask: Value = serde_json::from_str(&ask.into_string().unwrap()).unwrap();
        assert_eq!(ask["boolean"], false, "{what}");
    }
}

/// A written node shape that only says a word about its class leaves the class its own
/// properties, and none of the other classes under the same superclass (#2252).
#[test]
fn a_word_about_a_class_keeps_its_keys() {
    let single = "ex:f1 a ex:Feeder ; ex:name \"Feeder 1\" .\n\
                  ex:t1 a ex:Terminal ; ex:name \"Terminal 1\" ; ex:number 1 ; ex:feeder ex:f1 .\n";
    let both = "ex:f1 a ex:Feeder, ex:Named ; ex:name \"Feeder 1\" .\n\
                ex:t1 a ex:Terminal, ex:Named ; ex:name \"Terminal 1\" ; ex:number 1 ; ex:feeder ex:f1 .\n";
    let name = "sh:property [ sh:path ex:name ; sh:maxCount 1 ]";
    for data in [single, both] {
        let dir = tripletrail_testdir::tempdir("rest-word");
        let engine = Engine::new_tripletrail();
        let prefixes = "@prefix ex: <http://example.com/> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n";
        let ttl = format!(
            "{prefixes} ex:Feeder rdfs:subClassOf ex:Named . \
             ex:Terminal rdfs:subClassOf ex:Named .\n{data}"
        );
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            Options {
                threads: 8,
                admin_token: Some(TOKEN.to_owned()),
                location: Some(dir.join("data")),
                ..Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        server.spawn();
        let keys = || {
            let (_, _, record) = get(&format!(
                "{base}/kg/api/v1/Feeder/http%3A%2F%2Fexample.com%2Ff1"
            ));
            let (_, _, api) = get(&format!("{base}/kg/search/classes"));
            let class = api["classes"].as_array().unwrap().iter();
            let class = class.clone().find(|c| c["id"] == "Feeder").unwrap().clone();
            let keys = class["properties"].as_array().unwrap().iter();
            let keys: Vec<String> = keys
                .map(|p| p["key"].as_str().unwrap().to_owned())
                .collect();
            (keys, record["name"].clone())
        };
        let before = (vec!["name".to_owned()], json!("Feeder 1"));
        assert_eq!(keys(), before);
        for word in [
            "tts:labelPath ex:name",
            "tts:color \"#ff0000\"",
            "sh:name \"Feeder\"",
            "tts:labelPath ex:name ; sh:name \"Feeder\"",
            // One that lists its properties has those alone.
            &format!("tts:labelPath ex:name ; {name}"),
        ] {
            let shape =
                format!("{prefixes} ex:S a sh:NodeShape ; sh:targetClass ex:Feeder ; {word} .");
            ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Feeder.ttl"))
                .set("Authorization", &format!("Bearer {TOKEN}"))
                .send_string(&shape)
                .unwrap();
            assert_eq!(keys(), before, "{word} on {data}");
        }
    }
}

/// A server with admin access that keeps the RDFS entailment of `data`, with a union default
/// graph or without, and its directory, which must outlive it.
fn serve_entailed(name: &str, data: &str, union: bool) -> (tripletrail_testdir::TestDir, String) {
    let dir = tripletrail_testdir::tempdir(name);
    let engine = Engine::new_tripletrail();
    engine
        .set_rdfs_entailment(Some(
            tripletrail::oxigraph::model::NamedNode::new("urn:tripletrail:inferred").unwrap(),
        ))
        .unwrap();
    engine.set_union_default_graph(union);
    engine
        .load(
            tripletrail::oxigraph::io::RdfFormat::Turtle,
            data.as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 8,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    (dir, base)
}

/// #2253: a label path on the shape of a superclass names the records of its subclasses, in the
/// links of the REST API, the search and the map's search; one of the class itself goes first.
#[test]
fn a_superclass_says_how_records_are_named() {
    let (_dir, base) = serve_entailed(
        "rest-named",
        "@prefix ex: <http://example.org/grid#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:Feeder rdfs:subClassOf ex:Equipment . ex:Equipment rdfs:subClassOf ex:Named .\n\
         ex:Terminal rdfs:subClassOf ex:Named .\n\
         ex:f1 a ex:Feeder ; ex:name \"Feeder 1\" ; ex:code \"F-1\" ;\n\
           geo:hasGeometry [ geo:asWKT \"POINT(4 51)\"^^geo:wktLiteral ] .\n\
         ex:t1 a ex:Terminal ; ex:name \"Terminal 1\" ; ex:feeder ex:f1 .",
        true,
    );
    let put = |name: &str, shape: &str| {
        let prefixes = "@prefix ex: <http://example.org/grid#> .\n\
            @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
            @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n";
        ureq::put(&format!("{base}/$/datasets/kg/shapes/files/{name}.ttl"))
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .send_string(&format!("{prefixes}{shape}"))
            .unwrap();
    };
    let link = || {
        let (_, _, list) = get(&format!("{base}/kg/api/v1/Terminal"));
        list["@graph"][0]["feeder"]["label"].clone()
    };
    assert_eq!(link(), Value::Null);
    put(
        "own",
        "ex:NamedShape a sh:NodeShape ; sh:targetClass ex:Named ; tts:labelPath ex:name ;\n\
           sh:property [ sh:path ex:name ] .",
    );
    assert_eq!(link(), "Feeder 1");
    let (_, _, classes) = get(&format!("{base}/kg/search/classes"));
    for class in classes["classes"].as_array().unwrap() {
        assert_eq!(class["label"], "<http://example.org/grid#name>", "{class}");
    }
    for url in ["search/labels?q=feeder", "tiles/search?q=feeder"] {
        let (_, _, found) = get(&format!("{base}/kg/{url}"));
        assert_eq!(found["results"][0]["label"], "Feeder 1", "{url}: {found}");
    }
    let (_, named) = send(
        "POST",
        &format!("{base}/kg/graphql"),
        Some(&json!({ "query": "{ feeders(q: \"feeder\") { nodes { id } } }" })),
    );
    let id = "http://example.org/grid#f1";
    assert_eq!(named["data"]["feeders"]["nodes"][0]["id"], id, "{named}");
    // The nearer superclass goes first, and the class itself before both.
    put(
        "equipment",
        "ex:EquipmentShape a sh:NodeShape ; sh:targetClass ex:Equipment ; tts:labelPath ex:code .",
    );
    assert_eq!(link(), "F-1");
    put(
        "feeder",
        "ex:FeederShape a sh:NodeShape ; sh:targetClass ex:Feeder ; tts:labelPath ex:name .",
    );
    assert_eq!(link(), "Feeder 1");
}

/// #2265: a class whose instances are only inferred has no records without a union default
/// graph, and is not listed then; with a shape of its own it is.
#[test]
fn a_class_that_is_only_inferred_is_not_listed_empty() {
    let data = "@prefix ex: <http://example.org/> .\n\
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
        ex:Signal rdfs:subClassOf ex:Object .\n\
        ex:s1 a ex:Signal ; rdfs:label \"S1\" . ex:s2 a ex:Signal ; rdfs:label \"S2\" .";
    let listed = |base: &str| -> Vec<(String, u64)> {
        let (_, _, index) = get(&format!("{base}/kg/api/v1"));
        let (_, _, search) = get(&format!("{base}/kg/search/classes"));
        let of = |all: &Value| -> Vec<(String, u64)> {
            let mut all: Vec<_> = all
                .as_array()
                .unwrap()
                .iter()
                .map(|c| {
                    (
                        c["id"].as_str().unwrap().to_owned(),
                        c["count"].as_u64().unwrap(),
                    )
                })
                .collect();
            all.sort();
            all
        };
        let classes = of(&index["datasets"]);
        assert_eq!(classes, of(&search["classes"]));
        let (_, _, api) = get(index["openapi"].as_str().unwrap());
        let object = !api["components"]["schemas"]["Object"].is_null();
        assert_eq!(object, classes.iter().any(|(c, _)| c == "Object"), "{api}");
        classes
    };
    let one = |c: &str, n: u64| (c.to_owned(), n);
    let (_dir, base) = serve_entailed("rest-inferred", data, false);
    assert_eq!(listed(&base), [one("Signal", 2)]);
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/own.ttl"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .send_string(
            "<http://example.org/O> a <http://www.w3.org/ns/shacl#NodeShape> ;\n\
             <http://www.w3.org/ns/shacl#targetClass> <http://example.org/Object> ;\n\
             <http://w3id.org/tripletrail/shapes#color> \"#ff0000\" .",
        )
        .unwrap();
    assert_eq!(listed(&base), [one("Object", 0), one("Signal", 2)]);
    let (_union_dir, base) = serve_entailed("rest-inferred-union", data, true);
    assert_eq!(listed(&base), [one("Object", 2), one("Signal", 2)]);
}

/// #2222: a dataset without a class has a schema too, so that GraphQL clients can connect.
#[test]
fn graphql_answers_on_a_dataset_without_classes() {
    for data in ["", "<urn:a> <urn:p> <urn:b> ."] {
        let (_dir, base) = serve_entailed("rest-graphql-empty", data, false);
        for query in [
            "{ __typename }",
            "{ __schema { queryType { name } types { name } } }",
        ] {
            let (code, answer) = send(
                "POST",
                &format!("{base}/kg/graphql"),
                Some(&json!({ "query": query })),
            );
            assert_eq!(code, 200, "{answer}");
            assert!(answer["errors"].is_null(), "{answer}");
            assert!(!answer["data"].is_null(), "{answer}");
        }
        let insert = "INSERT DATA { <urn:x> a <urn:C> ; <urn:p> 1 }";
        ureq::post(&format!("{base}/kg/update"))
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .set("Content-Type", "application/sparql-update")
            .send_string(insert)
            .unwrap();
        let (_, answer) = send(
            "POST",
            &format!("{base}/kg/graphql"),
            Some(&json!({ "query": "{ c(id: \"urn:x\") { id } _empty }" })),
        );
        assert!(
            !answer["errors"].is_null(),
            "the placeholder is gone: {answer}"
        );
    }
}

/// A model as the Shapes page's Diagram saves it: a shape for each class with a name, and a
/// link by the node shape of its values (`sh:node`). The link is a reference to the records of
/// that shape's class (#2207), and a class keeps its shape's name once it has records (#2227).
#[test]
fn a_drawn_model_links_records_and_names_classes() {
    let dir = tripletrail_testdir::tempdir("rest-drawn");
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), Engine::new_tripletrail())],
        Options {
            threads: 8,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let ns = "https://hospital.example/def#";
    let of = |name: &str| format!("{ns}{name}");
    let edited = ureq::post(&format!("{base}/$/datasets/kg/shapes/edit"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .set("Content-Type", "application/json")
        .send_string(
            &json!({
            "shapes": [
                { "iri": of("BuildingShape"), "targetClass": of("Building"), "name": "Gebouw" },
                { "iri": of("RoomShape"), "targetClass": of("Room"), "name": "Kamer" },
            ],
            "properties": [
                { "shape": of("BuildingShape"), "path": of("naam"),
                  "datatype": "http://www.w3.org/2001/XMLSchema#string" },
                { "shape": of("RoomShape"), "path": of("building"), "node": of("BuildingShape") },
            ],
        })
            .to_string(),
        );
    assert!(edited.is_ok(), "{edited:?}");

    let classes = || {
        let (_, _, api) = get(&format!("{base}/kg/search/classes"));
        let all = api["classes"].as_array().unwrap().clone();
        let of = |id: &str| all.iter().find(|c| c["id"] == id).unwrap().clone();
        let (building, room) = (of("Building"), of("Room"));
        assert_eq!(building["title"], "Gebouw", "{building}");
        assert_eq!(room["title"], "Kamer", "{room}");
        let link = room["properties"].as_array().unwrap().iter();
        let link = link.clone().find(|p| p["key"] == "building").unwrap();
        assert_eq!(link["kind"], "reference", "{link}");
        assert_eq!(link["target"], "Building", "{link}");
    };
    classes();
    let records = |class: &str| format!("{base}/kg/api/v1/{class}");
    let building = "https://hospital.example/id/A";
    let made = json!({ "id": building, "naam": "Hoofdgebouw" });
    assert_eq!(send("POST", &records("Building"), Some(&made)).0, 201);
    classes();

    // Text that is no IRI is no link; an IRI is one.
    let room = |link: &str| json!({ "id": "https://hospital.example/id/A2", "building": link });
    let (code, refused) = send("POST", &records("Room"), Some(&room("hoofd")));
    assert_eq!(code, 422, "{refused}");
    assert!(refused.to_string().contains("hoofd"), "{refused}");
    let (code, saved) = send("POST", &records("Room"), Some(&room(building)));
    assert_eq!(code, 201, "{saved}");
    let (_, _, found) = get(&format!(
        "{base}/kg/sparql?query=ASK%7B%3Fr%20%3C{}%3E%20%3C{building}%3E%7D",
        of("building").replace('#', "%23")
    ));
    assert_eq!(found["boolean"], true, "{found}");
    classes();
    let (_, _, record) = get(&format!(
        "{}/https%3A%2F%2Fhospital.example%2Fid%2FA2",
        records("Room")
    ));
    assert_eq!(record["building"]["id"], building, "{record}");
}

#[test]
fn records_are_written_and_checked_against_the_shapes() {
    let dir = tripletrail_testdir::tempdir("rest-write");
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             ex:o1 a ex:Operator ; rdfs:label \"Infrabel\" .\n\
             ex:s1 a ex:Station ; rdfs:label \"Brussels\"@en ; ex:tracks 4 ; ex:country \"BE\" ; ex:hasOperator ex:o1 .\n"
                .as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 8,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let api = format!("{base}/kg/api/v1");
    let id = |iri: &str| iri.replace(':', "%3A").replace('/', "%2F");
    let ask = |query: &str| -> bool {
        let r = ureq::get(&format!("{base}/kg/query"))
            .query("query", query)
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap();
        let v: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        v["boolean"].as_bool().unwrap()
    };

    // With only the generated shapes, a write is not held to what the data has now.
    let (status, made) = send(
        "POST",
        &format!("{api}/Operator"),
        Some(&json!({ "id": "http://example.com/o2", "label": "SNCF Réseau" })),
    );
    assert_eq!(status, 201, "{made}");
    assert_eq!(made["label"], "SNCF Réseau");

    // The dataset's own shape of a station.
    let shape = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        @prefix ex: <http://example.com/> .\n\
        @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
        @prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .\n\
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
        ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:key \"Station\" ;\n\
          sh:property [ sh:path rdfs:label ; sh:datatype rdf:langString ; sh:minCount 1 ] ,\n\
            [ sh:path ex:tracks ; sh:datatype xsd:integer ; sh:maxCount 1 ; sh:minInclusive 1 ;\n\
              sh:message \"A station has at least one track\" ] ,\n\
            [ sh:path ex:country ; sh:in ( \"BE\" \"FR\" \"NL\" ) ; sh:maxCount 1 ] ,\n\
            [ sh:path ex:hasOperator ; sh:class ex:Operator ; sh:maxCount 1 ] .\n";
    let saved = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Station.ttl"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .send_string(shape);
    assert!(saved.is_ok(), "{saved:?}");
    // The Records form marks as required (`*`) the keys a write is held to: those of the own
    // shape's `sh:minCount`, not of the generated one (#576).
    let (_, _, classes) = get(&format!("{base}/kg/search/classes"));
    let required = |class: &str| -> Vec<String> {
        let c = classes["classes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == class)
            .unwrap_or_else(|| panic!("{class} in {classes}"));
        c["properties"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["required"] == true)
            .map(|p| p["key"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(required("Station"), ["label"]);
    assert!(required("Operator").is_empty());
    // A write that leaves such a key out breaks the shape: it is written all the same, and
    // flagged. A dry run lists the violations and writes nothing; the write counts them in
    // `TripleTrail-Violations`.
    let s1 = format!("{api}/Station/{}", id("http://example.com/s1"));
    let (status, flagged, dry) = write(
        "PATCH",
        &format!("{s1}?dry=true"),
        &json!({ "label": null }),
    );
    assert_eq!((status, flagged), (200, None), "{dry}");
    assert_eq!(dry["violations"][0]["key"], "label", "{dry}");
    assert_eq!(dry["violations"][0]["constraint"], "sh:minCount");
    assert!(ask("ASK { <http://example.com/s1> ?p \"Brussels\"@en }"));
    for (method, url, body) in [
        ("PATCH", s1.clone(), json!({ "label": null })),
        ("PUT", s1.clone(), json!({ "tracks": 4 })),
        (
            "POST",
            format!("{api}/Station"),
            json!({ "id": "http://example.com/s9", "tracks": 2 }),
        ),
    ] {
        let (status, flagged, written) = write(method, &url, &body);
        assert!(status == 200 || status == 201, "{method} {url}: {written}");
        assert_eq!(flagged.as_deref(), Some("1"), "{method} {url}: {written}");
        assert_eq!(
            written["tracks"],
            body.get("tracks").cloned().unwrap_or(json!(4))
        );
    }
    assert!(!ask("ASK { <http://example.com/s1> ?p \"Brussels\"@en }"));
    assert!(ask(
        "ASK { <http://example.com/s9> <http://example.com/tracks> 2 }"
    ));
    // A write that keeps to the shape is not flagged, and its dry run lists no violations.
    let back = json!({ "label": { "en": "Brussels" }, "tracks": 4, "country": "BE", "hasOperator": "http://example.com/o1" });
    let (status, _, dry) = write("PUT", &format!("{s1}?dry=true"), &back);
    assert_eq!((status, &dry["violations"]), (200, &json!([])), "{dry}");
    let (status, flagged, _) = write("PUT", &s1, &back);
    assert_eq!((status, flagged), (200, None));

    // A new record: 201, its URL, and the record as it reads back.
    let new = json!({
        "id": "http://example.com/s2",
        "label": { "en": "Ghent", "nl": "Gent" },
        "tracks": 12,
        "country": "BE",
        "hasOperator": { "id": "http://example.com/o1" },
    });
    let (status, made) = send("POST", &format!("{api}/Station"), Some(&new));
    assert_eq!(status, 201, "{made}");
    assert_eq!(made["tracks"], 12);
    assert_eq!(made["hasOperator"]["label"], "Infrabel");
    let one = format!("{api}/Station/{}", id("http://example.com/s2"));
    let (_, _, read) = get(&one);
    assert_eq!(read["label"], json!({ "en": "Ghent", "nl": "Gent" }));
    assert_eq!(send("POST", &format!("{api}/Station"), Some(&new)).0, 409);

    // What the shape says of a write, with the key and the constraint.
    let dry = |body: Value| -> Value {
        let (status, _, answer) = write("PATCH", &format!("{one}?dry=true"), &body);
        assert_eq!(status, 200, "{answer}");
        answer["violations"].clone()
    };
    let violations = dry(json!({ "tracks": 0 }));
    assert_eq!(violations[0]["key"], "tracks", "{violations}");
    assert_eq!(violations[0]["constraint"], "sh:minInclusive");
    assert_eq!(violations[0]["message"], "A station has at least one track");
    let violations = dry(json!({ "hasOperator": "http://example.com/s1", "country": "DE" }));
    let constraints: Vec<&str> = violations
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["constraint"].as_str().unwrap())
        .collect();
    assert_eq!(constraints.len(), 2, "{violations}");
    assert!(constraints.contains(&"sh:class") && constraints.contains(&"sh:in"));
    assert_eq!(
        dry(json!({ "label": null }))[0]["constraint"],
        "sh:minCount"
    );
    // Written all the same, and flagged.
    let (status, flagged, written) = write("PATCH", &one, &json!({ "tracks": 0 }));
    assert_eq!((status, flagged.as_deref()), (200, Some("1")), "{written}");
    assert_eq!(written["tracks"], 0);
    assert_eq!(write("PATCH", &one, &json!({ "tracks": 12 })).1, None);
    // What cannot be written at all is refused (422), and nothing is written: a value that is
    // not of its datatype, a key the dataset does not have.
    let (status, refused) = send("PATCH", &one, Some(&json!({ "tracks": "many" })));
    assert_eq!(status, 422);
    assert!(
        refused["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("not a valid"),
        "{refused}"
    );
    assert_eq!(send("PATCH", &one, Some(&json!({ "platforms": 3 }))).0, 422);
    assert!(ask(
        "ASK { <http://example.com/s2> <http://example.com/tracks> 12 }"
    ));

    // PATCH changes the keys it names; PUT replaces them all.
    let (status, changed) = send("PATCH", &one, Some(&json!({ "tracks": 13 })));
    assert_eq!(status, 200, "{changed}");
    assert_eq!(changed["tracks"], 13);
    assert_eq!(changed["country"], "BE");
    let (status, replaced) = send(
        "PUT",
        &one,
        Some(&json!({ "label": { "nl": "Gent-Sint-Pieters" }, "tracks": 12 })),
    );
    assert_eq!(status, 200, "{replaced}");
    assert!(replaced.get("country").is_none(), "{replaced}");
    assert!(!ask("ASK { <http://example.com/s2> ?p \"Ghent\"@en }"));
    // A record read, changed and written back stays as it was.
    let (_, _, before) = get(&format!("{one}?f=json"));
    let (status, after) = send("PUT", &one, Some(&before));
    assert_eq!(status, 200, "{after}");
    assert_eq!(after["label"], before["label"]);

    // If-Match: a write with the ETag of an older read is refused.
    let tag = ureq::get(&one)
        .call()
        .unwrap()
        .header("ETag")
        .unwrap()
        .to_owned();
    let patch = |tag: &str, tracks: u64| match ureq::request("PATCH", &one)
        .set("If-Match", tag)
        .send_string(&json!({ "tracks": tracks }).to_string())
    {
        Ok(r) => (r.status(), r.header("ETag").map(str::to_owned)),
        Err(ureq::Error::Status(code, r)) => (code, r.header("ETag").map(str::to_owned)),
        Err(e) => panic!("{e}"),
    };
    let (status, newer) = patch(&tag, 14);
    assert_eq!(status, 200);
    let newer = newer.unwrap();
    assert_ne!(newer, tag);
    assert_eq!(patch(&tag, 15).0, 412);
    assert_eq!(patch(&newer, 15).0, 200);
    assert_eq!(patch("*", 12).0, 200);
    // Plain JSON has a tag of its own, and a write takes either.
    let tags = |url: &str| {
        ureq::get(url)
            .call()
            .unwrap()
            .header("ETag")
            .unwrap()
            .to_owned()
    };
    let (linked, plain) = (tags(&one), tags(&format!("{one}?f=json")));
    assert_ne!(linked, plain);
    assert_eq!(patch(&plain, 13).0, 200);

    // Concurrent writes take turns: each is checked against the record as the one before
    // left it, so all pass and one value of a maxCount-1 key remains.
    let codes: Vec<u16> = std::thread::scope(|scope| {
        let writes: Vec<_> = (0..40)
            .map(|i| {
                let one = &one;
                scope.spawn(move || send("PATCH", one, Some(&json!({ "tracks": i + 1 }))).0)
            })
            .collect();
        writes.into_iter().map(|w| w.join().unwrap()).collect()
    });
    assert!(codes.iter().all(|&c| c == 200), "{codes:?}");
    let (_, _, raced) = get(&one);
    assert!(raced["tracks"].is_u64(), "{raced}");

    // DELETE takes the record's type and keys.
    assert_eq!(send("DELETE", &one, None).0, 204);
    assert_eq!(get(&one).0, 404);
    assert!(!ask("ASK { <http://example.com/s2> ?p ?o }"));
    assert_eq!(send("DELETE", &one, None).0, 404);
}

#[test]
fn records_in_named_graphs_are_written_where_they_are() {
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine
        .load(
            RdfFormat::TriG,
            "@prefix ex: <http://example.com/> .\n\
             ex:g1 { ex:s1 a ex:Station ; ex:tracks 4 ; ex:name \"A\" ; ex:address _:a . _:a a ex:Address ; ex:city \"Gent\" . }\n\
             ex:g2 { ex:s1 ex:name \"B\" . _:a ex:zip 9000 . }\n"
                .as_bytes(),
        )
        .unwrap();
    let base = start(engine);
    let api = format!("{base}/kg/api/v1");
    let one = format!("{api}/Station/http%3A%2F%2Fexample.com%2Fs1");
    let count = |query: &str| -> usize {
        let r = ureq::get(&format!("{base}/kg/query"))
            .query("query", query)
            .call()
            .unwrap();
        let v: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        v["results"]["bindings"].as_array().unwrap().len()
    };

    // A key's values go from every graph, the new ones to the graph of the type triple.
    let (status, changed) = send("PATCH", &one, Some(&json!({ "name": "C", "tracks": 5 })));
    assert_eq!(status, 200, "{changed}");
    assert_eq!(changed["name"], "C");
    let where_ = "SELECT ?g ?v WHERE { GRAPH ?g { <http://example.com/s1> ?p ?v } FILTER(?p != <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> && !isBlank(?v)) }";
    assert_eq!(count(where_), 2);

    // An embedded blank node's triples go from every graph with the blank node.
    let (status, changed) = send(
        "PATCH",
        &one,
        Some(&json!({ "address": { "city": "Aalst", "zip": 9000 } })),
    );
    assert_eq!(status, 200, "{changed}");
    assert_eq!(changed["address"]["zip"], 9000, "{changed}");
    assert_eq!(
        count("SELECT * WHERE { GRAPH ?g { ?a <http://example.com/zip> ?z } }"),
        1
    );
    assert_eq!(
        count(
            "SELECT * WHERE { GRAPH <http://example.com/g1> { <http://example.com/s1> <http://example.com/address> ?a . ?a <http://example.com/zip> 9000 ; <http://example.com/city> \"Aalst\" ; a <http://example.com/Address> } }"
        ),
        1
    );
    assert_eq!(
        count(
            "SELECT * WHERE { GRAPH <http://example.com/g1> { <http://example.com/s1> <http://example.com/name> \"C\" ; <http://example.com/tracks> 5 } }"
        ),
        1
    );

    // A new record goes to `graph`; PUT makes a record that is missing.
    let (status, _) = send(
        "POST",
        &format!("{api}/Station?graph=http://example.com/g3"),
        Some(&json!({ "id": "http://example.com/s2", "name": "D" })),
    );
    assert_eq!(status, 201);
    assert_eq!(
        count(
            "SELECT * WHERE { GRAPH <http://example.com/g3> { <http://example.com/s2> a <http://example.com/Station> ; <http://example.com/name> \"D\" } }"
        ),
        1
    );
    let (status, made) = send(
        "PUT",
        &format!("{api}/Station/http%3A%2F%2Fexample.com%2Fs3"),
        Some(&json!({ "name": "E" })),
    );
    assert_eq!(status, 201, "{made}");
    assert_eq!(made["id"], "http://example.com/s3");
    // Errors: a wrong id, a POST to a record, an unreadable body.
    assert_eq!(
        send(
            "PATCH",
            &one,
            Some(&json!({ "id": "http://example.com/x" }))
        )
        .0,
        422
    );
    assert_eq!(send("POST", &one, Some(&json!({}))).0, 405);
    assert_eq!(send("PATCH", &one, Some(&json!([1]))).0, 400);
}

/// The classes' descriptions are kept across writes that don't change them (#2245), and never
/// answer for one that does: after each write, the answers of a server that kept them are those
/// of one that has just started on the same data.
#[test]
fn a_write_after_a_write_sees_what_it_changed() {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    let base = start(engine);
    let api = format!("{base}/kg/api/v1");
    let id = |name: &str| format!("http%3A%2F%2Fexample.com%2F{name}");
    let station = |name: &str| format!("{api}/Station/{}", id(name));
    let as_new = |step: &str| {
        let dump = ureq::get(&format!("{base}/kg/data"))
            .set("Accept", "application/n-quads")
            .call()
            .unwrap()
            .into_string()
            .unwrap();
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::NQuads, dump.as_bytes()).unwrap();
        let other = start(engine);
        for path in [
            "Station?limit=100",
            "Operator",
            "Platform?limit=100",
            "Yard",
        ] {
            let kept = raw(&format!("{api}/{path}")).2.replace(&base, "");
            let made = raw(&format!("{other}/kg/api/v1/{path}"))
                .2
                .replace(&other, "");
            // Without the blank nodes' names, which a load gives anew.
            let plain = |text: &str| -> Value {
                let value: Value = serde_json::from_str(text).unwrap();
                fn strip(v: &mut Value) {
                    match v {
                        Value::Object(o) => {
                            o.retain(|_, v| !v.as_str().is_some_and(|s| s.starts_with("_:")));
                            o.values_mut().for_each(strip);
                        }
                        Value::Array(a) => a.iter_mut().for_each(strip),
                        _ => {}
                    }
                }
                let mut value = value;
                strip(&mut value);
                value
            };
            assert_eq!(plain(&kept), plain(&made), "{step}: {path}");
        }
    };
    let patch = |name: &str, body: Value| {
        let (status, _, answer) = write("PATCH", &station(name), &body);
        assert_eq!(status, 200, "{body}: {answer}");
        answer
    };
    // Values of the same kind.
    assert_eq!(patch("s1", json!({ "tracks": 7 }))["tracks"], 7);
    patch("s1", json!({ "tracks": 8, "country": "NL" }));
    as_new("values");
    // A first link to a class the key had none of, then one more value of it.
    let (status, answer) = send(
        "PUT",
        &format!("{api}/Operator/{}", id("o9")),
        Some(&json!({ "label": "New" })),
    );
    assert_eq!(status, 201, "{answer}");
    patch(
        "s1",
        json!({ "hasOperator": { "id": "http://example.com/o9" } }),
    );
    as_new("a new record and a link to it");
    // One value each of a key that had several.
    for i in 0..12 {
        let one = json!([{ "id": format!("http://example.com/p{i}a") }]);
        patch(&format!("s{i}"), json!({ "platform": one }));
    }
    as_new("one value each");
    // The last values of a key.
    for i in 0..12 {
        patch(&format!("s{i}"), json!({ "opened": null }));
    }
    as_new("no value left");
    // A new property that a SPARQL update adds is a key for the REST write after it, and a new
    // class has its records.
    let update = |text: &str| {
        let r = ureq::post(&format!("{base}/kg/update"))
            .set("Content-Type", "application/sparql-update")
            .send_string(text);
        assert_eq!(r.unwrap().status(), 200);
    };
    patch("s2", json!({ "tracks": 9 }));
    update(
        "PREFIX ex: <http://example.com/> INSERT DATA { \
         ex:s2 ex:depth 4 . ex:y1 a ex:Yard ; ex:size 3 }",
    );
    assert_eq!(patch("s3", json!({ "depth": 5 }))["depth"], 5);
    let (status, answer) = send(
        "PATCH",
        &format!("{api}/Yard/{}", id("y1")),
        Some(&json!({ "size": 4 })),
    );
    assert_eq!((status, &answer["size"]), (200, &json!(4)), "{answer}");
    as_new("a SPARQL update between");
    // The last record of a class: its dataset goes.
    let (status, _) = send("DELETE", &format!("{api}/Yard/{}", id("y1")), None);
    assert_eq!(status, 204);
    assert_eq!(get(&format!("{api}/Yard")).0, 404);
}

/// A write that only changes a value does not read the whole dataset again (#2245): with
/// many classes beside it, it takes about as long as with none.
#[test]
fn a_write_does_not_take_longer_with_more_classes() {
    let median = |classes: usize| {
        let mut ttl = data();
        for c in 0..classes {
            for r in 0..20 {
                ttl.push_str(&format!(
                    "ex:c{c}r{r} a ex:C{c} ; ex:k{c}a {r} ; ex:k{c}b \"v{r}\" .\n"
                ));
            }
        }
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let base = start(engine);
        let url = format!("{base}/kg/api/v1/Station/http%3A%2F%2Fexample.com%2Fs1");
        let mut times: Vec<_> = (0..41)
            .map(|i| {
                let started = std::time::Instant::now();
                let (status, _, answer) = write("PATCH", &url, &json!({ "tracks": 100 + i }));
                assert_eq!((status, &answer["tracks"]), (200, &json!(100 + i)));
                started.elapsed()
            })
            .collect();
        times.sort_unstable();
        times[times.len() / 2]
    };
    let (few, many) = (median(0), median(400));
    eprintln!("a PATCH: {few:?}, with 400 more classes {many:?}");
    assert!(
        many < few * 4 + std::time::Duration::from_millis(5),
        "{few:?}, {many:?}"
    );
}

#[test]
fn blank_nodes_are_embedded_objects() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
        ex:s1 a ex:Station ; ex:name \"One\" ;\n\
          ex:address [ a ex:Address ; ex:city \"Gent\" ; ex:zip 9000 ;\n\
            ex:region [ a ex:Region ; ex:title \"Vlaanderen\" ; ex:part [ a ex:Part ; ex:code \"x\" ] ] ] .\n\
        ex:s2 a ex:Station ; ex:name \"Two\" ;\n\
          ex:address [ a ex:Address ; ex:city \"Brugge\" ; ex:zip 8000 ;\n\
            ex:region [ a ex:Region ; ex:title \"Vlaanderen\" ; ex:part [ a ex:Part ; ex:code \"y\" ] ] ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let api = format!("{base}/kg/api");
    let (status, _, record) = get(&format!("{api}/v1/Station/http%3A%2F%2Fexample.com%2Fs1"));
    assert_eq!(status, 200, "{record}");
    assert_eq!(
        record["address"],
        json!({
            "type": "http://example.com/Address",
            "city": "Gent",
            "zip": 9000,
            "region": {
                "type": "http://example.com/Region",
                // Below the embedding depth, blank nodes are left out.
                "title": "Vlaanderen",
            },
        }),
        "{record}"
    );
    // As JSON-LD, the record gives the blank nodes' triples back.
    let back = Engine::new_tripletrail();
    back.load(
        RdfFormat::JsonLd {
            profile: JsonLdProfileSet::empty(),
        },
        record.to_string().as_bytes(),
    )
    .unwrap();
    let QueryResults::Boolean(found) = back
        .query(
            "PREFIX ex: <http://example.com/> ASK { ex:s1 ex:address ?a . ?a a ex:Address ; \
             ex:city \"Gent\" ; ex:zip 9000 ; ex:region ?r . ?r a ex:Region ; ex:title \"Vlaanderen\" \
             FILTER(isBlank(?a) && isBlank(?r)) }",
        )
        .unwrap()
    else {
        panic!()
    };
    assert!(found, "{record}");
    // In a list, each record has its own.
    let (status, _, page) = get(&format!("{api}/v1/Station?f=json"));
    assert_eq!(status, 200, "{page}");
    let cities: Vec<&str> = page["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["address"]["city"].as_str().unwrap())
        .collect();
    assert_eq!(cities, ["Gent", "Brugge"], "{page}");
    // CSV gives an embedded object as JSON.
    let text = ureq::get(&format!("{api}/v1/Station?f=csv"))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(text.contains("\"\"city\"\":\"\"Gent\"\""), "{text}");
    // The OpenAPI schema describes the object's keys.
    let (_, _, openapi) = get(&format!("{api}/openapi.json"));
    let object = |schema: &Value| -> Value {
        schema["oneOf"]
            .as_array()
            .and_then(|o| o.iter().find(|s| s["type"] == "object"))
            .unwrap_or(schema)
            .clone()
    };
    let address = object(&openapi["components"]["schemas"]["Station"]["properties"]["address"]);
    assert_eq!(address["properties"]["zip"]["type"], "integer", "{address}");
    let region = object(&address["properties"]["region"]);
    assert_eq!(region["properties"]["title"]["type"], "string", "{address}");
}

#[test]
fn embedded_objects_are_written_with_their_record() {
    let dir = tripletrail_testdir::tempdir("rest-embed");
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             ex:s1 a ex:Station ; ex:name \"One\" ; ex:contact ex:c1 ;\n\
               ex:address [ a ex:Address ; ex:city \"Gent\" ; ex:region [ a ex:Region ; ex:title \"Vlaanderen\" ] ] .\n\
             ex:s2 a ex:Station ; ex:name \"Two\" ;\n\
               ex:address [ a ex:Address ; ex:city \"Brugge\" ; ex:region [ a ex:Region ; ex:title \"Vlaanderen\" ] ] .\n\
             ex:c1 ex:phone \"+32 9 000\" .\n\
             ex:s3 a ex:Station ; ex:address _:shared .\n\
             ex:s4 a ex:Station ; ex:address _:shared .\n\
             ex:other ex:uses _:shared .\n\
             _:shared a ex:Address ; ex:city \"Leuven\" ; ex:region _:loop .\n\
             _:loop a ex:Region ; ex:title \"VB\" ; ex:part _:shared .\n\
             ex:s5 a ex:Station ; ex:address _:x .\n\
             _:x a ex:Address ; ex:city \"Mons\" ; ex:region _:y .\n\
             _:y a ex:Region ; ex:title \"Hainaut\" ; ex:part _:x .\n"
                .as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let api = format!("{base}/kg/api/v1");
    let one = format!("{api}/Station/http%3A%2F%2Fexample.com%2Fs1");
    let ask = |query: &str| -> bool {
        let r = ureq::get(&format!("{base}/kg/query"))
            .query(
                "query",
                &format!("PREFIX ex: <http://example.com/> ASK {{ {query} }}"),
            )
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap();
        let v: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        v["boolean"].as_bool().unwrap()
    };
    let count = || -> u64 {
        let r = ureq::get(&format!("{base}/kg/query"))
            .query("query", "SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }")
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap();
        let v: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        v["results"]["bindings"][0]["n"]["value"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    };

    // Own shapes: an address is a node shape with no target, a contact a resource that is
    // no dataset's record.
    let shape = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        @prefix ex: <http://example.com/> .\n\
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
        ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:key \"Station\" ;\n\
          sh:property [ sh:path ex:name ; sh:maxCount 1 ] ,\n\
            [ sh:path ex:address ; sh:class ex:Address ; sh:node ex:AddressShape ; sh:maxCount 1 ] ,\n\
            [ sh:path ex:contact ; sh:nodeKind sh:IRI ; sh:node ex:ContactShape ; sh:maxCount 1 ] .\n\
        ex:AddressShape a sh:NodeShape ;\n\
          sh:property [ sh:path ex:city ; sh:minCount 1 ; sh:maxCount 1 ; sh:message \"An address has a city\" ] ,\n\
            [ sh:path ex:region ; sh:node ex:RegionShape ; sh:maxCount 1 ] .\n\
        ex:RegionShape a sh:NodeShape ; sh:property [ sh:path ex:title ; sh:maxCount 1 ] .\n\
        ex:ContactShape a sh:NodeShape ; sh:property [ sh:path ex:phone ; sh:maxCount 1 ] .\n";
    let saved = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Station.ttl"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .send_string(shape);
    assert!(saved.is_ok(), "{saved:?}");

    let (status, record) = send("GET", &one, None);
    assert_eq!(status, 200, "{record}");
    assert_eq!(
        record["address"],
        json!({
            "type": "http://example.com/Address",
            "city": "Gent",
            "region": { "type": "http://example.com/Region", "title": "Vlaanderen" },
        }),
        "{record}"
    );
    assert_eq!(
        record["contact"],
        json!({ "id": "http://example.com/c1", "phone": "+32 9 000" }),
        "{record}"
    );

    // Reading a record and writing it back leaves the data as it was.
    let write = |method: &str, body: Value| -> (u16, Value) {
        let r = ureq::request(method, &one)
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .set("Content-Type", "application/json")
            .send_string(&body.to_string());
        let (code, r) = match r {
            Ok(r) => (r.status(), r),
            Err(ureq::Error::Status(code, r)) => (code, r),
            Err(e) => panic!("{e}"),
        };
        let text = r.into_string().unwrap();
        (
            code,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    };
    let before = count();
    let (status, written) = write("PUT", record.clone());
    assert_eq!(status, 200, "{written}");
    assert_eq!(count(), before);
    assert_eq!(written["address"], record["address"]);

    // A new address replaces the old one, with the blank nodes below it.
    let patch = |body: Value| write("PATCH", body);
    let (status, changed) = patch(json!({ "address": { "city": "Antwerpen" } }));
    assert_eq!(status, 200, "{changed}");
    assert_eq!(
        changed["address"],
        json!({ "type": "http://example.com/Address", "city": "Antwerpen" })
    );
    assert!(!ask("?a ex:city \"Gent\""));
    assert_eq!(count(), before - 3, "the old region went too");
    assert!(ask("ex:s2 ex:address/ex:region/ex:title \"Vlaanderen\""));

    // The embedded object is checked against its node shape (a dry run lists the violations).
    let checked = ureq::request("PATCH", &format!("{one}?dry=true"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .set("Content-Type", "application/json")
        .send_string(&json!({ "address": { "region": { "title": "Wallonie" } } }).to_string())
        .unwrap();
    let checked: Value = serde_json::from_str(&checked.into_string().unwrap()).unwrap();
    let violations = &checked["violations"];
    assert_eq!(violations[0]["key"], "address.city", "{checked}");
    assert_eq!(
        violations[0]["message"], "An address has a city",
        "{checked}"
    );
    let (status, refused) = patch(json!({ "address": { "town": "Gent" } }));
    assert_eq!(status, 422, "{refused}");
    assert!(ask("ex:s1 ex:address/ex:city \"Antwerpen\""));

    // An embedded object with an id is a link: only the link is written.
    let (status, changed) =
        patch(json!({ "contact": { "id": "http://example.com/c2", "phone": "0" } }));
    assert_eq!(status, 200, "{changed}");
    assert_eq!(changed["contact"], json!({ "id": "http://example.com/c2" }));
    assert!(!ask("?c ex:phone \"0\""));

    // A blank node that something else links to stays: only the record's link goes.
    let at = |s: &str| format!("{api}/Station/http%3A%2F%2Fexample.com%2F{s}");
    let send_to = |method: &str, url: &str, body: Value| -> (u16, Value) {
        let r = ureq::request(method, url)
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .set("Content-Type", "application/json")
            .send_string(&body.to_string());
        let (code, r) = match r {
            Ok(r) => (r.status(), r),
            Err(ureq::Error::Status(code, r)) => (code, r),
            Err(e) => panic!("{e}"),
        };
        let text = r.into_string().unwrap();
        (
            code,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    };
    let (status, changed) = send_to(
        "PATCH",
        &at("s3"),
        json!({ "address": { "city": "Brugge" } }),
    );
    assert_eq!(status, 200, "{changed}");
    assert_eq!(changed["address"]["city"], "Brugge", "{changed}");
    let (_, s4) = send("GET", &at("s4"), None);
    assert_eq!(s4["address"]["city"], "Leuven", "{s4}");
    assert_eq!(s4["address"]["region"]["title"], "VB", "{s4}");
    assert!(ask(
        "ex:other ex:uses ?a . ?a ex:city \"Leuven\" ; ex:region/ex:title \"VB\""
    ));
    // Once the last link goes, so does the blank node, with the one it is in a cycle with.
    let (status, _) = send_to("PATCH", &at("s4"), json!({ "address": null }));
    assert_eq!(status, 200);
    assert!(ask("?a ex:city \"Leuven\""), "ex:other still links to it");
    let before = count();
    let (status, changed) = send_to(
        "PATCH",
        &at("s5"),
        json!({ "address": { "city": "Namur" } }),
    );
    assert_eq!(status, 200, "{changed}");
    assert!(!ask("?a ex:city \"Mons\""));
    assert!(!ask("?r ex:title \"Hainaut\""));
    // Six triples went (address and region, with their types and the cycle), two came.
    assert_eq!(count(), before - 6 + 2);
    // What was written reads back the same, for every record.
    let (_, s5) = send("GET", &at("s5"), None);
    assert_eq!(
        s5["address"],
        json!({ "type": "http://example.com/Address", "city": "Namur" }),
        "{s5}"
    );
    let (_, s3) = send("GET", &at("s3"), None);
    assert_eq!(s3["address"]["city"], "Brugge", "{s3}");

    // Deleting the record takes its embedded blank nodes with it.
    let (status, _) = ureq::delete(&one)
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .call()
        .map(|r| (r.status(), ()))
        .unwrap();
    assert_eq!(status, 204);
    assert!(!ask("?a ex:city \"Antwerpen\""));
    assert!(ask("?a ex:city \"Brugge\""));
}

// Records phase 2 (#82): a write checked and not written (`dry=true`), new records' IRIs from
// `tts:iriTemplate` or `urn:uuid:`, and what the search classes say about writing.
#[test]
fn records_are_checked_dry_and_get_new_iris() {
    let dir = tripletrail_testdir::tempdir("rest-dry");
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             ex:o1 a ex:Operator ; rdfs:label \"Infrabel\" .\n\
             ex:s1 a ex:Station ; rdfs:label \"Brussels\" ; ex:code \"BXS\" ; ex:hasOperator ex:o1 .\n"
                .as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 8,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let api = format!("{base}/kg/api/v1");
    let shape = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        @prefix ex: <http://example.com/> .\n\
        @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
        ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:key \"Station\" ;\n\
          tts:iriTemplate \"http://example.com/station/{code}\" ;\n\
          sh:property [ sh:path rdfs:label ; sh:datatype xsd:string ; sh:minCount 1 ; sh:maxCount 1 ] ,\n\
            [ sh:path ex:code ; sh:datatype xsd:string ; sh:maxCount 1 ; sh:pattern \"^[A-Z]{2,4}$\" ] ,\n\
            [ sh:path ( ex:hasOperator rdfs:label ) ; tts:key \"operatorName\" ] ,\n\
            [ sh:path ex:hasOperator ; sh:class ex:Operator ; sh:maxCount 1 ] .\n";
    let saved = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Station.ttl"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .send_string(shape);
    assert!(saved.is_ok(), "{saved:?}");
    let count = |class: &str| -> usize {
        let r = ureq::get(&format!("{base}/kg/query"))
            .query(
                "query",
                &format!("SELECT * WHERE {{ ?s a <http://example.com/{class}> }}"),
            )
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap();
        let v: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        v["results"]["bindings"].as_array().unwrap().len()
    };

    // The search classes: where to write, and which keys may be written or are required.
    let (_, _, classes) = get(&format!("{base}/kg/search/classes"));
    let station = classes["classes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "Station")
        .unwrap();
    assert_eq!(station["writable"], true, "{station}");
    assert_eq!(station["rest"], "Station");
    assert_eq!(station["iriTemplate"], "http://example.com/station/{code}");
    let key = |k: &str| {
        station["properties"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["key"] == k)
            .unwrap_or_else(|| panic!("{k} in {station}"))
            .clone()
    };
    assert_eq!(key("label")["required"], true);
    assert_eq!(key("label")["writable"], true);
    assert_eq!(key("code")["required"], false);
    assert_eq!(key("operatorName")["writable"], false);

    // dry=true: checked, nothing written.
    let (status, answer) = send(
        "POST",
        &format!("{api}/Station?dry=true"),
        Some(&json!({ "label": "Mechelen", "code": "MEC" })),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["dry"], true);
    assert_eq!(answer["id"], "http://example.com/station/MEC");
    assert_eq!(answer["created"], true);
    assert_eq!(count("Station"), 1);
    let (status, answer) = send(
        "POST",
        &format!("{api}/Station?dry=true"),
        Some(&json!({ "label": "Mechelen", "code": "mechelen" })),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["violations"][0]["key"], "code", "{answer}");
    assert_eq!(answer["violations"][0]["constraint"], "sh:pattern");
    assert_eq!(count("Station"), 1);
    // The template needs its key.
    let (status, answer) = send(
        "POST",
        &format!("{api}/Station"),
        Some(&json!({ "label": "Mechelen" })),
    );
    assert_eq!(status, 422, "{answer}");
    // Written: the IRI from the template.
    let (status, made) = send(
        "POST",
        &format!("{api}/Station"),
        Some(&json!({ "label": "Mechelen", "code": "MEC" })),
    );
    assert_eq!(status, 201, "{made}");
    assert_eq!(made["id"], "http://example.com/station/MEC");
    // Without a template: urn:uuid:.
    let (status, made) = send(
        "POST",
        &format!("{api}/Operator"),
        Some(&json!({ "label": "SNCB" })),
    );
    assert_eq!(status, 201, "{made}");
    let id = made["id"].as_str().unwrap();
    assert!(
        id.starts_with("urn:uuid:") && id.len() == "urn:uuid:".len() + 36,
        "{id}"
    );
    assert_eq!(&id[23..24], "4", "a version 4 UUID: {id}");
    // A dry delete says how many links to the record would be left.
    let o1 = "http%3A%2F%2Fexample.com%2Fo1";
    let (status, answer) = send("DELETE", &format!("{api}/Operator/{o1}?dry=true"), None);
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["referencedBy"], 1);
    assert_eq!(count("Operator"), 2);
    let (status, _) = send(
        "PATCH",
        &format!("{api}/Operator/{o1}?dry=maybe"),
        Some(&json!({})),
    );
    assert_eq!(status, 400);
}

/// #658: a dataset's own plain SHACL constraint shape (no `tts:` annotation) of a class that
/// has a shape adds its checks to that class: no second class, its key required, and a write
/// that breaks it flagged.
#[test]
fn a_plain_constraint_shape_adds_to_its_class() {
    let dir = tripletrail_testdir::tempdir("rest-plain-shape");
    let engine = Engine::new_tripletrail();
    let mut ttl = "@prefix ex: <http://example.com/> .\n\
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n"
        .to_owned();
    for i in 0..12 {
        ttl.push_str(&format!(
            "ex:S{i} a ex:Section ; rdfs:label \"S{i}\" ; ex:electrified {} .\n",
            i % 2 == 0
        ));
    }
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 8,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    // The guide's chapter 6 shape, as plain SHACL.
    let shape = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        @prefix ex: <http://example.com/> .\n\
        @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
        ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ;\n\
          sh:property [ sh:path ex:electrified ; sh:datatype xsd:boolean ; sh:minCount 1 ] .\n";
    let saved = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/rules.ttl"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .send_string(shape);
    assert!(saved.is_ok(), "{saved:?}");

    // One class, `Section`, whose `electrified` is required.
    let (_, _, classes) = get(&format!("{base}/kg/search/classes"));
    let ids: Vec<&str> = classes["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["Section"], "{classes}");
    let required: Vec<&str> = classes["classes"][0]["properties"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["required"] == true)
        .map(|p| p["key"].as_str().unwrap())
        .collect();
    assert_eq!(required, ["electrified"], "{classes}");
    // The REST API and its OpenAPI.
    let api = format!("{base}/kg/api/v1");
    assert_eq!(get(&format!("{api}/section")).0, 404);
    let (_, _, openapi) = get(&format!("{base}/kg/api/openapi.json"));
    let paths: Vec<&String> = openapi["paths"].as_object().unwrap().keys().collect();
    assert!(
        paths.iter().all(|p| !p.starts_with("/v1/section")),
        "{paths:?}"
    );
    assert!(paths.iter().any(|p| *p == "/v1/Section"), "{paths:?}");

    // A dry run lists the violation; the write is written and flagged.
    let s10 = format!("{api}/Section/http%3A%2F%2Fexample.com%2FS10");
    let (status, flagged, dry) = write(
        "PATCH",
        &format!("{s10}?dry=true"),
        &json!({ "electrified": null }),
    );
    assert_eq!((status, flagged), (200, None), "{dry}");
    assert_eq!(dry["violations"][0]["key"], "electrified", "{dry}");
    assert_eq!(dry["violations"][0]["constraint"], "sh:minCount", "{dry}");
    let (status, flagged, written) = write("PATCH", &s10, &json!({ "electrified": null }));
    assert_eq!(status, 200, "{written}");
    assert_eq!(flagged.as_deref(), Some("1"), "{written}");
}

/// The values that a shape of someone's own lists (`sh:in`) are given to the forms, with
/// their names, and are the `enum` of the API definition; those the generated shapes found in
/// the data are not (#2019).
#[test]
fn the_values_a_shape_allows_are_listed() {
    let dir = tripletrail_testdir::tempdir("rest-allowed-values");
    let engine = Engine::new_tripletrail();
    let mut ttl = "@prefix ex: <http://example.com/> .\n\
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
        ex:Steel rdfs:label \"Steel\"@en, \"Acier\"@fr .\n"
        .to_owned();
    for i in 0..12 {
        ttl.push_str(&format!(
            "ex:S{i} a ex:Section ; rdfs:label \"S{i}\" ; ex:status \"{}\" ; ex:side \"{}\" ;\n\
               ex:speed {} ; ex:material ex:Steel ; ex:mode \"a\" .\n",
            ["open", "closed", "odd"][i % 3],
            ["left", "right"][i % 2],
            [80, 120][i % 2],
        ));
    }
    // A shape that comes with the data, in the default graph.
    ttl.push_str(
        "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         ex:ModeShape a sh:NodeShape ; sh:targetClass ex:Section ;\n\
           sh:property [ sh:path ex:mode ; sh:in ( \"a\" \"b\" ) ] .\n",
    );
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 8,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shape = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        @prefix ex: <http://example.com/> .\n\
        ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ;\n\
          sh:property [ sh:path ex:status ; sh:in ( \"open\" \"closed\" \"planned\" ) ] ,\n\
            [ sh:path ex:status ; sh:in ( \"planned\" \"closed\" ) ] ,\n\
            [ sh:path ex:speed ; sh:in ( 80 120 160 ) ] ,\n\
            [ sh:path ex:material ; sh:in ( ex:Steel ex:Wood ) ] .\n";
    let saved = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/rules.ttl"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .send_string(shape);
    assert!(saved.is_ok(), "{saved:?}");

    let listed = |lang: &str, key: &str| -> Value {
        let (_, _, all) = get(&format!("{base}/kg/search/classes?lang={lang}"));
        let class = all["classes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "Section")
            .unwrap_or_else(|| panic!("{all}"));
        class["properties"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["key"] == key)
            .unwrap_or_else(|| panic!("{key}: {class}"))["in"]
            .clone()
    };
    // Two lists of one property: what both have.
    assert_eq!(
        listed("en", "status"),
        json!([{ "value": "closed", "label": "closed" }, { "value": "planned", "label": "planned" }])
    );
    // Numbers stay numbers.
    assert_eq!(
        listed("en", "speed"),
        json!([{ "value": 80, "label": "80" }, { "value": 120, "label": "120" }, { "value": 160, "label": "160" }])
    );
    // Resources by their names in the reader's language, else the end of the IRI.
    assert_eq!(
        listed("fr", "material"),
        json!([
            { "value": "http://example.com/Steel", "label": "Acier" },
            { "value": "http://example.com/Wood", "label": "Wood" },
        ])
    );
    assert_eq!(listed("en", "material")[0]["label"], "Steel");
    assert_eq!(
        listed("en", "mode"),
        json!([{ "value": "a", "label": "a" }, { "value": "b", "label": "b" }])
    );
    // What the data happens to have is no rule.
    assert_eq!(listed("en", "side"), Value::Null);

    // The definition: every `enum` under a key of what a write takes.
    let (_, _, openapi) = get(&format!("{base}/kg/api/openapi.json"));
    let schemas = openapi["components"]["schemas"].as_object().unwrap();
    let input = schemas
        .iter()
        .find(|(name, _)| name.starts_with("Section") && name.contains("nput"))
        .unwrap_or_else(|| panic!("{:?}", schemas.keys().collect::<Vec<_>>()))
        .1;
    let of = |key: &str| input["properties"][key].to_string();
    assert!(
        of("status").contains(r#""enum":["closed","planned"]"#),
        "{input:#}"
    );
    assert!(of("speed").contains(r#""enum":[80,120,160]"#), "{input:#}");
    assert!(
        of("material").contains(r#""enum":["http://example.com/Steel","http://example.com/Wood"]"#),
        "{input:#}"
    );
    assert!(!of("side").contains("enum"), "{input:#}");

    // A value outside the list is written and flagged, as before.
    let (status, flagged, written) = write(
        "PATCH",
        &format!("{base}/kg/api/v1/Section/http%3A%2F%2Fexample.com%2FS1"),
        &json!({ "speed": 100 }),
    );
    assert_eq!((status, flagged.as_deref()), (200, Some("1")), "{written}");
}

/// Status, content type and body of a GET, whatever its status.
fn raw(url: &str) -> (u16, String, String) {
    match ureq::get(url).call() {
        Ok(r) | Err(ureq::Error::Status(_, r)) => (
            r.status(),
            r.content_type().to_owned(),
            r.into_string().unwrap(),
        ),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn errors_are_problem_details_and_every_status_is_documented() {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    let base = start(engine);
    let api = format!("{base}/kg/api");

    // A missing class, a missing record (its id decoded), a bad parameter (#659).
    for (url, status, detail) in [
        (format!("{api}/v1/Nope"), 404, "No class Nope"),
        (
            format!("{api}/v1/Station/https%3A%2F%2Fexample.org%2Frail%23NOPE"),
            404,
            "No record https://example.org/rail#NOPE in Station",
        ),
        (format!("{api}/v1/Station?colour=red"), 400, ""),
    ] {
        let (code, kind, body) = raw(&url);
        assert_eq!(code, status, "{url}: {body}");
        assert_eq!(kind, "application/problem+json", "{url}");
        let problem: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(problem["status"], status, "{body}");
        assert_eq!(problem["type"], "about:blank", "{body}");
        assert!(problem["title"].is_string(), "{body}");
        assert!(
            problem["detail"].as_str().unwrap().starts_with(detail),
            "{body}"
        );
    }

    // Each GET path, with a record of the class and with one that is not, answers only
    // statuses its definition lists.
    let openapi: Value = serde_json::from_str(&raw(&format!("{api}/openapi.json")).2).unwrap();
    let mut walked = 0;
    for (path, item) in openapi["paths"].as_object().unwrap() {
        let Some(responses) = item["get"]["responses"].as_object() else {
            continue;
        };
        for id in [
            "http%3A%2F%2Fexample.com%2Fs1",
            "http%3A%2F%2Fexample.com%2Fnope",
        ] {
            let url = format!("{api}{}", path.replace("{id}", id));
            let (status, _, body) = raw(&url);
            assert!(
                responses.contains_key(&status.to_string()),
                "GET {path} answers {status}, which it does not list: {body}"
            );
            walked += 1;
        }
    }
    assert!(walked > 4, "{walked}");
}

/// #2056: dates known to the year, the month or the day on one property are dates to every reader,
/// and a write stores the one that its text is, never a plain text.
#[test]
fn years_and_months_beside_dates_are_dates() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            r#"@prefix ex: <http://example.com/> . @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
            ex:a a ex:Site ; ex:built "1240"^^xsd:gYear .
            ex:b a ex:Site ; ex:built "1518-05"^^xsd:gYearMonth .
            ex:c a ex:Site ; ex:built "1905-08-12"^^xsd:date .
            ex:d a ex:Site ; ex:built "1180"^^xsd:gYear ."#
                .as_bytes(),
        )
        .unwrap();
    let base = start(engine);
    let encode = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();

    let (_, _, classes) = get(&format!("{base}/kg/search/classes"));
    let key = &classes["classes"][0]["properties"][0];
    assert_eq!(
        (&key["key"], &key["kind"]),
        (&json!("built"), &json!("date")),
        "{key}"
    );
    assert_eq!(key["datatypes"].as_array().unwrap().len(), 3, "{key}");
    let search = |op: &str, value: &str| {
        let model =
            json!({ "class": "Site", "where": [{ "key": "built", "op": op, "value": value }] });
        get(&format!(
            "{base}/kg/search/results?m={}",
            encode(&model.to_string())
        ))
    };
    for (op, value, n) in [
        ("after", "1500", 2),
        ("after", "1200-01-01", 3),
        ("before", "1518-05", 2),
        ("on", "1240", 1),
    ] {
        assert_eq!(search(op, value).2["count"], n, "{op} {value}");
    }
    let (code, _, refused) = search("gt", "1500");
    assert_eq!(code, 422, "{refused}");
    assert!(
        refused
            .to_string()
            .contains("use before, after, from, until or on"),
        "{refused}"
    );

    let a = format!("{base}/kg/api/v1/Site/http%3A%2F%2Fexample.com%2Fa");
    for (text, datatype) in [
        ("1250", "gYear"),
        ("1250-03", "gYearMonth"),
        ("1250-03-01", "date"),
        ("-0044", "gYear"),
    ] {
        let (code, _, body) = write("PATCH", &a, &json!({ "built": text }));
        assert_eq!(code, 200, "{body}");
        let q = "SELECT ?w (DATATYPE(?w) AS ?d) WHERE { <http://example.com/a> <http://example.com/built> ?w }";
        let (_, _, r) = get(&format!("{base}/kg/query?query={}", encode(q)));
        let row = &r["results"]["bindings"][0];
        assert_eq!(row["w"]["value"], text);
        assert_eq!(
            row["d"]["value"],
            format!("http://www.w3.org/2001/XMLSchema#{datatype}")
        );
    }
    let (code, _, body) = write("PATCH", &a, &json!({ "built": "about 1250" }));
    assert_eq!(code, 422, "{body}");
    assert!(
        body.to_string()
            .contains("about 1250 is not a year (2026), a month (2026-12) or a date (2026-12-24)"),
        "{body}"
    );
}

/// #1839: a property with dates and dates with a time holds dates to every reader, and a write
/// of it stores the one that its text is.
#[test]
fn dates_beside_dates_with_a_time_are_dates() {
    let engine = Engine::new_tripletrail();
    let mut taps = String::from(
        "@prefix ex: <http://example.com/> . @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .
         ex:t1 ex:seen \"2026-12-24\"^^xsd:date .
         ex:t2 ex:seen \"2026-12-24T08:00:00Z\"^^xsd:dateTime .
         ex:t3 ex:seen \"2026-12-25T08:00:00Z\"^^xsd:dateTime .
         ex:t4 ex:seen \"2025-01-02\"^^xsd:date .\n",
    );
    for i in 1..60 {
        taps.push_str(&format!(
            "ex:t{i} a ex:Tap ; geo:hasGeometry [ geo:asWKT \"POINT(4.{i:02} 50)\"^^geo:wktLiteral ] .\n"
        ));
        if i > 4 {
            taps.push_str(&format!(
                "ex:t{i} ex:seen \"2025-01-01T00:{i:02}:00Z\"^^xsd:dateTime .\n"
            ));
        }
    }
    engine.load(RdfFormat::Turtle, taps.as_bytes()).unwrap();
    let base = start(engine);
    let encode = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();

    let (_, _, api) = get(&format!("{base}/kg/api/openapi.json"));
    let seen = &api["components"]["schemas"]["Tap"]["properties"]["seen"];
    let seen = if seen["type"] == "array" {
        &seen["items"]
    } else {
        seen
    };
    assert_eq!(
        seen["anyOf"],
        json!([{ "format": "date" }, { "format": "date-time" }]),
        "{seen}"
    );
    let (_, _, classes) = get(&format!("{base}/kg/search/classes"));
    let key = classes["classes"][0]["properties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == "seen")
        .unwrap()
        .clone();
    assert_eq!(key["kind"], "date", "{key}");
    assert_eq!(key["datatypes"].as_array().unwrap().len(), 2, "{key}");

    // Both kinds are found, by Search and by the map's range, whose last day is a whole one.
    let model = json!({ "class": "Tap", "where": [{ "key": "seen", "op": "after", "value": "2026-12-01" }] });
    let (_, _, found) = get(&format!(
        "{base}/kg/search/results?m={}",
        encode(&model.to_string())
    ));
    assert_eq!(found["count"], 3, "{found}");
    for (range, n) in [
        ("seen.min=2026-12-24&seen.max=2026-12-24", 2),
        ("seen.min=2026-12-24", 3),
        ("seen.max=2026-12-24", 58),
        ("seen.min=2026-12-24T00:00:00Z", 2),
    ] {
        let (code, _, facets) = get(&format!("{base}/kg/tiles/facets/Tap?{range}"));
        assert_eq!(
            (code, &facets["features"]),
            (200, &json!(n)),
            "{range}: {facets}"
        );
        let seen = &facets["facets"][0];
        assert_eq!(seen["max"], "2026-12-25T08:00:00Z", "{facets}");
    }

    let stored = || {
        let q = "SELECT ?w (DATATYPE(?w) AS ?d) WHERE { <http://example.com/t1> <http://example.com/seen> ?w }";
        let (_, _, r) = get(&format!("{base}/kg/query?query={}", encode(q)));
        let row = &r["results"]["bindings"][0];
        (
            row["w"]["value"].as_str().unwrap().to_owned(),
            row["d"]["value"]
                .as_str()
                .unwrap()
                .rsplit('#')
                .next()
                .unwrap()
                .to_owned(),
        )
    };
    let t1 = format!("{base}/kg/api/v1/Tap/http%3A%2F%2Fexample.com%2Ft1");
    for (text, datatype) in [("2026-12-26T09:30:00Z", "dateTime"), ("2026-12-27", "date")] {
        let (code, _, body) = write("PATCH", &t1, &json!({ "seen": text }));
        assert_eq!(code, 200, "{body}");
        assert_eq!(stored(), (text.to_owned(), datatype.to_owned()));
    }
    let (code, _, body) = write("PATCH", &t1, &json!({ "seen": "last week" }));
    assert_eq!(code, 422, "{body}");
    assert!(
        body.to_string().contains("last week is not a date"),
        "{body}"
    );
    for (text, datatype) in [("2026-12-28T09:30:00Z", "dateTime"), ("2026-12-29", "date")] {
        let csv = format!("id,seen\nhttp://example.com/t1,{text}\n");
        let body = json!({ "dataset": "Tap", "csv": csv });
        let (code, _, body) = write("POST", &format!("{base}/kg/api/import"), &body);
        assert_eq!(code, 200, "{body}");
        assert_eq!(stored(), (text.to_owned(), datatype.to_owned()));
    }
}

/// The writes of one record list the parameters they take and the statuses they answer
/// (#1430): an unknown parameter's 400 names what the operation lists, and a dry run of each
/// write, of a record that is there and of one that is not, answers a status it lists.
#[test]
fn the_writes_list_their_parameters_and_every_status() {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, data().as_bytes()).unwrap();
    let base = start(engine);
    let api = format!("{base}/kg/api");
    let openapi: Value = serde_json::from_str(&raw(&format!("{api}/openapi.json")).2).unwrap();
    let record = json!({ "label": { "en": "Halle" }, "tracks": 2 });
    let mut walked = 0;
    for (path, item) in openapi["paths"].as_object().unwrap() {
        if !path.starts_with("/v1/") {
            continue;
        }
        for (method, op) in item.as_object().unwrap() {
            if method == "get" {
                continue;
            }
            let method = method.to_ascii_uppercase();
            let body = (method != "DELETE").then_some(&record);
            let responses = op["responses"].as_object().unwrap();
            let mut documented: Vec<&str> = op["parameters"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|p| p["in"] == "query")
                .map(|p| p["name"].as_str().unwrap())
                .collect();
            documented.sort_unstable();
            for id in [
                "http%3A%2F%2Fexample.com%2Fs1",
                "http%3A%2F%2Fexample.com%2Fnope",
            ] {
                let url = format!("{api}{}", path.replace("{id}", id));
                let (status, refused) = send(&method, &format!("{url}?colour=red"), body);
                assert_eq!(status, 400, "{method} {path}: {refused}");
                assert!(responses.contains_key("400"), "{method} {path}");
                let mut taken: Vec<&str> = refused["detail"]
                    .as_str()
                    .unwrap()
                    .split("takes ")
                    .nth(1)
                    .unwrap_or_else(|| panic!("{refused}"))
                    .trim()
                    .split(", ")
                    .collect();
                taken.sort_unstable();
                assert_eq!(taken, documented, "{method} {path}");
                let (status, answer) = send(&method, &format!("{url}?dry=true&timeout=30"), body);
                assert!(
                    responses.contains_key(&status.to_string()),
                    "{method} {path} ({id}) answers {status}, which it does not list: {answer}"
                );
                if status == 200 {
                    assert_eq!(answer["dry"], true, "{method} {path}: {answer}");
                }
                // A dry-run DELETE counts the links it leaves, as its schema says.
                if method == "DELETE" && status == 200 {
                    assert!(answer["referencedBy"].is_u64(), "{answer}");
                    assert_eq!(
                        responses["200"]["content"]["application/json"]["schema"]["properties"]["referencedBy"]
                            ["type"],
                        "integer"
                    );
                }
                walked += 1;
            }
        }
    }
    // POST on a class, PUT, PATCH and DELETE on a record, for every class.
    assert!(walked >= 8, "{walked}");
    let post = &openapi["paths"]["/v1/Station"]["post"]["responses"];
    for status in ["200", "400", "403"] {
        assert!(post[status].is_object(), "{status}: {post}");
    }
}

/// A page with more values than one answer holds is refused early (#884): after the values
/// of its first records, when the page would have many more at their rate, not after all of
/// them are counted; and a page that fits is answered.
#[test]
fn a_page_past_the_value_cap_is_refused_early() {
    let mut ttl = String::from("@prefix ex: <http://example.com/> .\n");
    // 10,000 things of 50 values each: 500,000 values, 2.5 times the cap.
    let values: Vec<String> = (0..50).map(|v| v.to_string()).collect();
    let values = values.join(" , ");
    for i in 0..10_000 {
        ttl.push_str(&format!("ex:t{i:05} a ex:Thing ; ex:v {values} .\n"));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let (status, _, body) = get(&format!("{base}/kg/api/v1/Thing?limit=10000"));
    assert_eq!(status, 413, "{body}");
    let text = body.to_string();
    assert!(
        text.contains("The first 100 of these 10000 records have 5000 values, about 500000"),
        "{text}"
    );
    // Two thirds of the 4,000 that fit at their rate.
    assert!(text.contains("limit=2666"), "{text}");
    // At the limit it suggests, the page is answered.
    let (status, _, body) = get(&format!("{base}/kg/api/v1/Thing?limit=2666"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["@graph"].as_array().unwrap().len(), 2666);
    // A page of 4,000 just fits (200,000 values), counted in full.
    let (status, _, body) = get(&format!("{base}/kg/api/v1/Thing?limit=4000"));
    assert_eq!(status, 200, "{body}");
    // 5,000 is under 1.5 times the cap at the first records' rate: counted until past it.
    let (status, _, body) = get(&format!("{base}/kg/api/v1/Thing?limit=5000"));
    assert_eq!(status, 413, "{body}");
    assert!(
        body.to_string()
            .contains("The first 4100 of these records have 205000 values"),
        "{body}"
    );
}

/// #1775: the label of a linked resource, and a row's own, are in the reader's language, on the
/// Search page, in its values and in the REST API; and a record's tag is good for a write by a
/// reader of another language.
#[test]
fn labels_are_in_the_readers_language() {
    let engine = Engine::new_tripletrail();
    let ttl = "@prefix ex: <http://example.org/> .
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
         @prefix skos: <http://www.w3.org/2004/02/skos/core#> .
         ex:canvas a skos:Concept ; skos:prefLabel \"Leinwand\"@de, \"canvas\"@en, \"doek\"@nl, \"toile\"@fr .
         ex:paper a skos:Concept ; skos:prefLabel \"Papier\"@de, \"paper\"@en, \"papier\"@nl .
         ex:vellum a skos:Concept ; skos:prefLabel \"Pergament\"@de .
         ex:p1 a ex:Painting ; rdfs:label \"Zonsondergang\"@nl, \"Abend\"@de, \"Sunset\"@en ; ex:material ex:canvas .
         ex:p2 a ex:Painting ; rdfs:label \"Avond\"@nl, \"Zebra\"@en ; ex:material ex:paper, ex:canvas .
         ex:p3 a ex:Painting ; rdfs:label \"Blatt\"@de ; ex:material ex:vellum .\n";
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 8,
            admin_token: Some(TOKEN.to_owned()),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let read = |path: &str, lang: &str| -> (Value, String) {
        let r = ureq::get(&format!("{base}/kg/{path}"))
            .set("Accept-Language", lang)
            .call()
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        let tag = r.header("ETag").unwrap_or_default().to_owned();
        (
            serde_json::from_str(&r.into_string().unwrap()).unwrap(),
            tag,
        )
    };
    let model = "m=%7B%22class%22%3A%22Painting%22%2C%22show%22%3A%5B%22material%22%5D%7D";
    // Rows in the order of the labels shown; each with its materials, in theirs.
    for (lang, rows, values) in [
        (
            "en-GB,nl;q=0.5",
            [
                ("Blatt", vec!["Pergament"]),
                ("Sunset", vec!["canvas"]),
                ("Zebra", vec!["canvas", "paper"]),
            ],
            ["canvas", "paper", "Pergament"],
        ),
        (
            "nl",
            [
                ("Avond", vec!["doek", "papier"]),
                ("Blatt", vec!["Pergament"]),
                ("Zonsondergang", vec!["doek"]),
            ],
            ["doek", "papier", "Pergament"],
        ),
        // Without one in French, English.
        (
            "fr",
            [
                ("Blatt", vec!["Pergament"]),
                ("Sunset", vec!["toile"]),
                ("Zebra", vec!["paper", "toile"]),
            ],
            ["toile", "paper", "Pergament"],
        ),
    ] {
        let (found, _) = read(&format!("search/results?{model}"), lang);
        let shown: Vec<(&str, Vec<&str>)> = found["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["label"].as_str().unwrap(),
                    r["values"]["material"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|m| m["label"].as_str().unwrap())
                        .collect(),
                )
            })
            .collect();
        assert_eq!(shown, rows, "{lang}: {found}");
        let (found, _) = read(&format!("search/values?{model}&key=material"), lang);
        let shown: Vec<&str> = found["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["label"].as_str().unwrap())
            .collect();
        assert_eq!(shown, values, "{lang}: {found}");
        let (record, _) = read("api/v1/Painting/http%3A%2F%2Fexample.org%2Fp1", lang);
        assert_eq!(
            record["material"][0]["label"], values[0],
            "{lang}: {record}"
        );
    }
    // `lang` over the header; a value found by a label of another language shows the reader's.
    let (found, _) = read(
        &format!("search/values?{model}&key=material&q=leinw&lang=nl"),
        "en",
    );
    assert_eq!(found["values"][0]["label"], "doek", "{found}");
    // GraphQL reads the same records.
    let (found, _) = read(
        "graphql?query=%7Bpainting(id%3A%22http%3A%2F%2Fexample.org%2Fp1%22)%7Bmaterial%7Blabel%7D%7D%7D",
        "nl",
    );
    assert!(found.to_string().contains("doek"), "{found}");

    // The tag a Dutch reader got, sent by a program without a language.
    let one = "api/v1/Painting/http%3A%2F%2Fexample.org%2Fp1";
    let (_, dutch) = read(one, "nl");
    let (_, french) = read(one, "fr");
    assert_ne!(dutch, french);
    let patch = |tag: &str| {
        ureq::request("PATCH", &format!("{base}/kg/{one}"))
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .set("Content-Type", "application/json")
            .set("If-Match", tag)
            .send_string("{\"material\": [\"http://example.org/paper\"]}")
            .map_or_else(
                |e| e.into_response().map_or(0, |r| r.status()),
                |r| r.status(),
            )
    };
    assert_eq!(patch(&dutch), 200);
    assert_eq!(patch(&french), 412, "the record changed");
}

/// A batch (#1152): many records written in one transaction, all or nothing, with an answer
/// per operation; on the tripletrail store and on Oxigraph (one SPARQL update).
#[test]
fn a_batch_writes_many_records_all_or_nothing() {
    for engine in [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()] {
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
                 ex:o1 a ex:Operator ; rdfs:label \"Infrabel\" .\n\
                 ex:o2 a ex:Operator ; rdfs:label \"SNCF\" .\n\
                 ex:s1 a ex:Station ; rdfs:label \"Brussels\" ; ex:tracks 4 ; ex:hasOperator ex:o1 .\n\
                 ex:s2 a ex:Station ; rdfs:label \"Gent\" ; ex:tracks 2 ; ex:hasOperator ex:o1 .\n"
                    .as_bytes(),
            )
            .unwrap();
        let base = start(engine);
        let batch = format!("{base}/kg/api/batch");
        let count = |query: &str| -> usize {
            let r = ureq::get(&format!("{base}/kg/query"))
                .query("query", query)
                .call()
                .unwrap();
            let v: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
            v["results"]["bindings"].as_array().unwrap().len()
        };
        let stations = "SELECT ?s WHERE { ?s a <http://example.com/Station> }";
        let (_, etag, _) = {
            let r = ureq::get(&format!(
                "{base}/kg/api/v1/Station/http%3A%2F%2Fexample.com%2Fs2"
            ))
            .call()
            .unwrap();
            (r.status(), r.header("ETag").unwrap().to_owned(), ())
        };

        // A mixed batch: a new record, a change, a replacement under If-Match, a delete.
        let (status, flagged, answer) = write(
            "POST",
            &batch,
            &json!({ "operations": [
                { "method": "POST", "dataset": "Station", "record": { "id": "http://example.com/s3", "label": "Liège", "tracks": 3 } },
                { "method": "PATCH", "dataset": "Station", "id": "http://example.com/s1", "record": { "tracks": 6 } },
                { "method": "PUT", "dataset": "Station", "id": "http://example.com/s2", "ifMatch": etag, "record": { "label": "Gent-Sint-Pieters", "hasOperator": "http://example.com/o2" } },
                { "method": "DELETE", "dataset": "Operator", "id": "http://example.com/o1" },
            ] }),
        );
        assert_eq!(status, 200, "{answer}");
        assert_eq!(flagged, None);
        assert_eq!(answer["written"], true);
        let results = answer["results"].as_array().unwrap();
        let statuses: Vec<u64> = results
            .iter()
            .map(|r| r["status"].as_u64().unwrap())
            .collect();
        assert_eq!(statuses, [201, 200, 200, 204], "{answer}");
        assert_eq!(results[0]["record"]["label"], "Liège");
        assert_eq!(results[1]["record"]["tracks"], 6);
        // A replacement drops the keys it leaves out.
        assert_eq!(results[2]["record"]["tracks"], Value::Null, "{answer}");
        assert!(results[2]["etag"].as_str().unwrap().starts_with('"'));
        assert_eq!(results[3]["id"], "http://example.com/o1");
        assert_eq!(count(stations), 3);
        assert_eq!(
            count("SELECT ?p WHERE { <http://example.com/o1> ?p ?o }"),
            0
        );

        // One operation that cannot be written: nothing is, the answer has its status, the
        // others 424.
        let (status, _, answer) = write(
            "POST",
            &batch,
            &json!({ "operations": [
                { "method": "POST", "dataset": "Station", "record": { "id": "http://example.com/s4", "label": "Namur" } },
                { "method": "DELETE", "dataset": "Station", "id": "http://example.com/s3" },
                { "method": "PATCH", "dataset": "Station", "id": "http://example.com/s1", "record": { "colour": "red" } },
                { "method": "PATCH", "dataset": "Station", "id": "http://example.com/nope", "record": { "tracks": 1 } },
            ] }),
        );
        assert_eq!(status, 422, "{answer}");
        assert_eq!(answer["written"], false);
        let results = answer["results"].as_array().unwrap();
        let statuses: Vec<u64> = results
            .iter()
            .map(|r| r["status"].as_u64().unwrap())
            .collect();
        assert_eq!(statuses, [424, 424, 422, 404], "{answer}");
        assert_eq!(results[2]["errors"][0]["key"], "colour", "{answer}");
        assert_eq!(count(stations), 3, "nothing written");
        assert_eq!(
            count("SELECT ?s WHERE { <http://example.com/s3> ?p ?o }"),
            3
        );

        // A stale If-Match, a record written twice, a bad operation.
        let (status, _, answer) = write(
            "POST",
            &batch,
            &json!({ "operations": [
                { "method": "DELETE", "dataset": "Station", "id": "http://example.com/s2", "ifMatch": etag },
                { "method": "PATCH", "dataset": "Station", "id": "http://example.com/s1", "record": { "tracks": 7 } },
                { "method": "DELETE", "dataset": "Station", "id": "http://example.com/s1" },
                { "method": "MOVE", "dataset": "Station" },
                { "method": "POST", "dataset": "Nope", "record": {} },
            ] }),
        );
        assert_eq!(status, 412, "{answer}");
        let statuses: Vec<u64> = answer["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["status"].as_u64().unwrap())
            .collect();
        assert_eq!(statuses, [412, 424, 409, 400, 404], "{answer}");
        assert!(
            answer["results"][2]["message"]
                .as_str()
                .unwrap()
                .contains("Operation 1"),
            "{answer}"
        );

        // A dry run checks and writes nothing.
        let (status, _, answer) = write(
            "POST",
            &format!("{batch}?dry=true"),
            &json!({ "operations": [
                { "method": "POST", "dataset": "Station", "record": { "label": "Mons" } },
                { "method": "DELETE", "dataset": "Station", "id": "http://example.com/s3" },
            ] }),
        );
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["dry"], true);
        assert_eq!(answer["results"][0]["status"], 201);
        assert_eq!(answer["results"][1]["referencedBy"], 0);
        assert_eq!(count(stations), 3);

        // The limit, an empty batch, a body that is not one, and GET.
        let many: Vec<Value> = (0..1001)
            .map(|_| json!({ "method": "DELETE", "dataset": "Station", "id": "http://example.com/s3" }))
            .collect();
        let (status, _, answer) = write("POST", &batch, &json!({ "operations": many }));
        assert_eq!(status, 413, "{answer}");
        assert_eq!(write("POST", &batch, &json!({ "operations": [] })).0, 400);
        assert_eq!(write("POST", &batch, &json!([1])).0, 400);
        assert_eq!(send("GET", &batch, None).0, 405);
    }
}

/// A batch's shape results are of the data as the whole batch leaves it (#1152): a record
/// that refers to one the same batch creates conforms, and one whose referent the same batch
/// deletes does not.
#[test]
fn a_batch_checks_its_records_against_the_data_it_leaves() {
    let dir = tripletrail_testdir::tempdir("rest-batch-shapes");
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             ex:st1 a ex:Station ; rdfs:label \"Brussels\" .\n\
             ex:sec1 a ex:Section ; rdfs:label \"S1\" ; ex:station ex:st1 .\n"
                .as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shape = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        @prefix ex: <http://example.com/> .\n\
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
        ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ; tts:key \"Section\" ;\n\
          sh:property [ sh:path rdfs:label ; sh:maxCount 1 ] ,\n\
            [ sh:path ex:station ; sh:class ex:Station ; sh:maxCount 1 ] .\n";
    let saved = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Section.ttl"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .send_string(shape);
    assert!(saved.is_ok(), "{saved:?}");
    let batch = format!("{base}/kg/api/batch");

    // Alone, a section at a station that is not there yet is flagged.
    let (status, _, answer) = write(
        "POST",
        &format!("{batch}?dry=true"),
        &json!({ "operations": [
            { "method": "POST", "dataset": "Section", "record": { "id": "http://example.com/sec2", "label": "S2", "station": "http://example.com/st2" } },
        ] }),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["results"][0]["violations"][0]["key"], "station",
        "{answer}"
    );

    // With the station in the same batch, before or after it, it conforms.
    for order in [[0, 1], [1, 0]] {
        let ops = [
            json!({ "method": "POST", "dataset": "Station", "record": { "id": "http://example.com/st2", "label": "Gent" } }),
            json!({ "method": "POST", "dataset": "Section", "record": { "id": "http://example.com/sec2", "label": "S2", "station": "http://example.com/st2" } }),
        ];
        let (status, _, answer) = write(
            "POST",
            &format!("{batch}?dry=true"),
            &json!({ "operations": [ops[order[0]], ops[order[1]]] }),
        );
        assert_eq!(status, 200, "{answer}");
        for r in answer["results"].as_array().unwrap() {
            assert_eq!(r["violations"], json!([]), "{answer}");
        }
    }
    let (status, flagged, answer) = write(
        "POST",
        &batch,
        &json!({ "operations": [
            { "method": "POST", "dataset": "Section", "record": { "id": "http://example.com/sec2", "label": "S2", "station": "http://example.com/st2" } },
            { "method": "POST", "dataset": "Station", "record": { "id": "http://example.com/st2", "label": "Gent" } },
        ] }),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(flagged, None, "{answer}");

    // A section whose station the same batch deletes is flagged.
    let (status, flagged, answer) = write(
        "POST",
        &batch,
        &json!({ "operations": [
            { "method": "DELETE", "dataset": "Station", "id": "http://example.com/st1" },
            { "method": "PATCH", "dataset": "Section", "id": "http://example.com/sec1", "record": { "label": "S1 bis" } },
        ] }),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["results"][0]["violations"], json!([]), "{answer}");
    assert_eq!(
        answer["results"][1]["violations"][0]["key"], "station",
        "{answer}"
    );
    assert_eq!(flagged.as_deref(), Some("1"), "{answer}");
}

/// A CSV import (#1155): columns mapped to keys (by name, or as asked), a dry run that says per
/// row what would be created, changed or rejected and writes nothing, then the rows written in
/// one transaction; a row that cannot be written leaves the others unwritten.
#[test]
fn a_csv_import_reports_a_dry_run_then_writes_all_rows() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             ex:s1 a ex:Station ; rdfs:label \"Brussels\" ; ex:tracks 4 .\n\
             ex:s2 a ex:Station ; rdfs:label \"Gent\" ; ex:tracks 2 .\n"
                .as_bytes(),
        )
        .unwrap();
    let base = start(engine);
    let import = format!("{base}/kg/api/import");
    let labels = || -> Vec<String> {
        let r = ureq::get(&format!("{base}/kg/query"))
            .query(
                "query",
                "SELECT ?l WHERE { ?s a <http://example.com/Station> ; <http://www.w3.org/2000/01/rdf-schema#label> ?l } ORDER BY ?l",
            )
            .call()
            .unwrap();
        let v: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        v["results"]["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["l"]["value"].as_str().unwrap().to_owned())
            .collect()
    };
    // `Label` and `ID` map by name, case aside; `Platforms` as asked; `Note` is left out.
    let csv = "ID,Label,Platforms,Note\n\
               http://example.com/s1,,6,more tracks\n\
               http://example.com/s3,Liège,3,new\n\
               ,Namur,2,new without id\n";
    let body = json!({ "dataset": "Station", "csv": csv, "columns": { "Platforms": "tracks" } });
    let (status, _, report) = write("POST", &format!("{import}?dry=true"), &body);
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["dry"], true);
    assert_eq!(report["written"], false);
    assert_eq!(
        (&report["created"], &report["updated"], &report["rejected"]),
        (&json!(2), &json!(1), &json!(0)),
        "{report}"
    );
    let actions: Vec<&str> = report["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["update", "create", "create"], "{report}");
    assert_eq!(report["rows"][0]["line"], 2);
    assert_eq!(
        report["columns"],
        json!([
            { "column": "ID", "key": "id" },
            { "column": "Label", "key": "label" },
            { "column": "Platforms", "key": "tracks" },
            { "column": "Note", "key": null },
        ])
    );
    // Nothing written by the dry run.
    assert_eq!(labels(), ["Brussels", "Gent"]);

    // Written: the empty label cell leaves Brussels's label as it was.
    let (status, _, report) = write("POST", &import, &body);
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["written"], true, "{report}");
    assert_eq!(labels(), ["Brussels", "Gent", "Liège", "Namur"]);
    let (_, _, s1) = get(&format!(
        "{base}/kg/api/v1/Station/http%3A%2F%2Fexample.com%2Fs1"
    ));
    assert_eq!(s1["tracks"], 6, "{s1}");

    // A row that cannot be written (a key the dataset does not have is fine to leave out,
    // but a value of two for one id is not): rejected with its reason, nothing written. The
    // report names each row's line in the file, past an empty line and a cell over two lines.
    let csv = "id,label\n\nhttp://example.com/s5,\"Leuven\nCentraal\"\nhttp://example.com/s5,Leuven again\nnot an iri,Mons\n";
    let body = json!({ "dataset": "Station", "csv": csv });
    let (status, _, report) = write("POST", &import, &body);
    assert_ne!(status, 200, "{report}");
    assert_eq!(report["written"], false, "{report}");
    assert_eq!(report["rejected"], 2, "{report}");
    assert_eq!(report["rows"][0]["action"], "create");
    assert_eq!(report["rows"][1]["action"], "reject");
    assert_eq!(report["rows"][1]["status"], 409);
    assert_eq!(report["rows"][2]["status"], 422, "{report}");
    let lines: Vec<&Value> = report["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["line"])
        .collect();
    assert_eq!(lines, [&json!(3), &json!(5), &json!(6)], "{report}");
    assert!(report["detail"].as_str().unwrap().contains("2 rows"));
    assert_eq!(labels(), ["Brussels", "Gent", "Liège", "Namur"]);

    // Mapping errors are the request's.
    for (body, part) in [
        (
            json!({ "dataset": "Station", "csv": "a\n1\n", "columns": { "a": "colour" } }),
            "colour (for the column a) is no key of Station",
        ),
        (
            json!({ "dataset": "Station", "csv": "a\n1\n", "columns": { "b": "label" } }),
            "no column of the CSV",
        ),
        (
            json!({ "dataset": "Station", "csv": "label,Label\n1,2\n" }),
            "Two columns map to label",
        ),
        (json!({ "dataset": "Station", "csv": "label\n" }), "no rows"),
        (
            json!({ "dataset": "Nope", "csv": "label\nx\n" }),
            "No class Nope",
        ),
    ] {
        let (status, _, answer) = write("POST", &import, &body);
        assert!(status == 400 || status == 404, "{status} {answer}");
        assert!(answer.to_string().contains(part), "{part}: {answer}");
    }
}

/// #1736, #1778: a plain shape in the data names the property of each class it targets, for
/// Search and the map and in the reader's language, and a setting changed on it on the Shapes
/// page goes to those classes too, without a class of its own beside them.
#[test]
fn a_plain_shape_of_several_classes_speaks_for_each() {
    let dir = tripletrail_testdir::tempdir("rest-several-targets");
    let engine = Engine::new_tripletrail();
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .
         @prefix sh: <http://www.w3.org/ns/shacl#> .
         ex:ObjectShape a sh:NodeShape ; sh:targetClass ex:Painting, ex:Letter ;
           sh:property [ sh:path ex:year ; sh:maxCount 1 ; sh:minCount 1 ;
             sh:name \"Year made\"@en, \"Jaar\"@nl ] .\n",
    );
    for i in 0..60 {
        let class = if i % 2 == 0 { "Painting" } else { "Letter" };
        ttl.push_str(&format!(
            "ex:o{i} a ex:{class} ; ex:year {} ; ex:weight {i} ;
               geo:hasGeometry [ geo:asWKT \"POINT(4.{i:02} 50)\"^^geo:wktLiteral ] .\n",
            1900 + i
        ));
    }
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 8,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();

    let classes = |lang: &str| -> Vec<(String, Value)> {
        let (_, _, all) = get(&format!("{base}/kg/search/classes?lang={lang}"));
        let mut out: Vec<(String, Value)> = all["classes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                let year = c["properties"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|p| p["key"] == "year")
                    .unwrap_or_else(|| panic!("{c}"));
                (c["id"].as_str().unwrap().to_owned(), year.clone())
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };
    let check = |step: &str| {
        for (lang, name) in [("en", "Year made"), ("nl-BE", "Jaar"), ("fr", "Year made")] {
            let found = classes(lang);
            let ids: Vec<&str> = found.iter().map(|(id, _)| id.as_str()).collect();
            assert_eq!(ids, ["Letter", "Painting"], "{step}");
            for (id, year) in &found {
                assert_eq!(year["title"], name, "{step} {lang} {id}: {year}");
                assert_eq!(year["kind"], "number", "{step} {id}: {year}");
                assert_eq!(year["required"], true, "{step} {id}: {year}");
            }
            for id in ["Letter", "Painting"] {
                let (_, _, facets) = get(&format!("{base}/kg/tiles/facets/{id}?lang={lang}"));
                let year = facets["facets"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|f| f["key"] == "year")
                    .unwrap_or_else(|| panic!("{facets}"));
                assert_eq!(year["title"], name, "{step} {lang} {id}: {year}");
            }
        }
    };
    check("before");

    let edit = |changes: Value| {
        let r = ureq::post(&format!("{base}/$/datasets/kg/shapes/edit"))
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .set("Content-Type", "application/json")
            .send_string(&json!({ "changes": changes, "profiles": [], "groups": [] }).to_string());
        assert!(r.is_ok(), "{r:?}");
    };
    let year = |setting: &str, value: Value| {
        json!({ "shape": "http://example.com/ObjectShape", "path": "http://example.com/year",
            "setting": setting, "value": value, "lang": null })
    };
    edit(json!([
        year("facet", json!("http://w3id.org/tripletrail/shapes#Facet-Range")),
        year("colorBy", json!(1)),
        { "shape": "http://example.com/ObjectShape", "path": null, "setting": "minZoom",
          "value": 9, "lang": null },
    ]));
    check("after");
    for id in ["Letter", "Painting"] {
        let (_, _, facets) = get(&format!("{base}/kg/tiles/facets/{id}"));
        let year = facets["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "year")
            .unwrap();
        assert_eq!(
            (&year["range"], &year["colorBy"]),
            (&json!(true), &json!(1)),
            "{facets}"
        );
    }
    // Its checks still hold for both.
    let (status, flagged, body) = write(
        "PATCH",
        &format!("{base}/kg/api/v1/Letter/http%3A%2F%2Fexample.com%2Fo1"),
        &json!({ "year": null }),
    );
    assert_eq!((status, flagged.as_deref()), (200, Some("1")), "{body}");
}

/// A CSV import's link columns matched by a key of the target's records (#1495): each value
/// looked up by that key; one that no record has, or more than one has, rejects its row, the
/// dry run says so too, and `/search/classes` names the keys a link can be matched by.
#[test]
fn a_csv_import_matches_links_by_a_key_of_their_records() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             ex:s1 a ex:Station ; rdfs:label \"Brussels-North\" ; ex:code \"BXN\" .\n\
             ex:s2 a ex:Station ; rdfs:label \"Mechelen\" ; ex:code \"MEC\" .\n\
             ex:s3 a ex:Station ; rdfs:label \"Mechelen\" ; ex:code \"MEX\" .\n\
             ex:t1 a ex:Section ; ex:line \"25\" ; ex:from ex:s1 ; ex:to ex:s2 ; ex:count 3 ;\n\
               ex:due \"2026-01-01\"^^<http://www.w3.org/2001/XMLSchema#date> .\n"
                .as_bytes(),
        )
        .unwrap();
    let base = start(engine);
    let import = format!("{base}/kg/api/import");
    let (_, _, classes) = get(&format!("{base}/kg/search/classes"));
    let section = classes["classes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "Section")
        .unwrap();
    let from = section["properties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == "from")
        .unwrap();
    assert_eq!(from["target"], "Station", "{from}");
    let by: Vec<&str> = from["match"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap())
        .collect();
    assert!(by.contains(&"code") && by.contains(&"label"), "{from}");

    // By code, and by IRI next to it.
    let csv = "line,From,To\n36,BXN,http://example.com/s2\n";
    let body = json!({ "dataset": "Section", "csv": csv,
        "columns": { "From": { "key": "from", "match": "code" }, "To": "to" } });
    let (status, _, report) = write("POST", &import, &body);
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["written"], true, "{report}");
    let id = report["rows"][0]["id"].as_str().unwrap().to_owned();
    let (_, _, made) = get(&format!(
        "{base}/kg/api/v1/Section/{}",
        id.replace(':', "%3A").replace('/', "%2F")
    ));
    assert_eq!(made["from"]["id"], "http://example.com/s1", "{made}");
    assert_eq!(made["to"]["id"], "http://example.com/s2", "{made}");

    // An unknown code and an ambiguous label reject their rows, the dry run as the write; the
    // good row is not written either, and says why.
    let csv = "line,From,To\n50,XYZ,Mechelen\n51,BXN,Brussels-North\n";
    let body = json!({ "dataset": "Section", "csv": csv, "columns": {
        "From": { "key": "from", "match": "code" }, "To": { "key": "to", "match": "label" } } });
    for dry in [true, false] {
        let url = if dry {
            format!("{import}?dry=true")
        } else {
            import.clone()
        };
        let (status, _, report) = write("POST", &url, &body);
        assert_eq!(status == 200, dry, "{status} {report}");
        assert_eq!(report["written"], false, "{report}");
        assert_eq!(report["rejected"], 1, "{report}");
        let errors = &report["rows"][0]["errors"];
        assert_eq!(errors[0]["message"], "no Station has code XYZ", "{report}");
        assert_eq!(errors[0]["key"], "from", "{report}");
        assert_eq!(
            errors[1]["message"], "2 records of Station have label Mechelen",
            "{report}"
        );
        assert_eq!(report["rows"][1]["action"], "create", "{report}");
        assert_eq!(
            report["rows"][1]["message"],
            "Not written: another row cannot be"
        );
    }
    let (_, _, all) = get(&format!("{base}/kg/api/v1/Section"));
    assert_eq!(all["@graph"].as_array().unwrap().len(), 2, "{all}");

    // The rejected row's other faults are told in the same answer (#2021), and nothing of the
    // link it lacks is told twice.
    let csv = "line,From,To,count,due\n52,XYZ,http://example.com/s2,x,tomorrow\n53,BXN,http://example.com/s2,x,2026-01-01\n54,BXN,http://example.com/s2,1,2026-01-01\n";
    let body = json!({ "dataset": "Section", "csv": csv, "columns": {
        "From": { "key": "from", "match": "code" }, "To": "to" } });
    let (_, _, report) = write("POST", &format!("{import}?dry=true"), &body);
    let keys = |row: usize| -> Vec<String> {
        let errors = report["rows"][row]["errors"].as_array();
        let mut keys: Vec<String> = errors
            .into_iter()
            .flatten()
            .map(|e| e["key"].as_str().unwrap_or("?").to_owned())
            .collect();
        keys.sort();
        keys
    };
    assert_eq!(keys(0), ["count", "due", "from"], "{report}");
    assert_eq!(keys(1), ["count"], "{report}");
    assert_eq!(report["rejected"], 2, "{report}");
    assert_eq!(report["rows"][2]["action"], "create", "{report}");

    // A match key that is not one, and a match on a key that is no link, are the request's.
    for (columns, part) in [
        (
            json!({ "From": { "key": "from", "match": "colour" } }),
            "cannot be matched by colour",
        ),
        (
            json!({ "line": { "key": "line", "match": "code" } }),
            "is no link to records",
        ),
    ] {
        let body = json!({ "dataset": "Section", "csv": "line,From\n1,BXN\n", "columns": columns });
        let (status, _, answer) = write("POST", &import, &body);
        assert_eq!(status, 400, "{answer}");
        assert!(answer.to_string().contains(part), "{part}: {answer}");
    }
}

/// #1496: a CSV's Lat/Lon, X/Y with an EPSG code, or WKT columns make the records' geometry,
/// written as the OGC API writes it (in the CRS the record keeps its geometry in).
#[test]
fn a_csv_import_makes_geometry_from_lat_lon_x_y_or_wkt() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             ex:s1 a ex:Station ; rdfs:label \"Brussels-North\" ; ex:code \"BXN\" ;\n\
               geo:hasGeometry [ geo:asWKT \"POINT(4.36 50.86)\"^^geo:wktLiteral ] .\n\
             ex:s2 a ex:Station ; rdfs:label \"Halle\" ; ex:code \"HAL\" ;\n\
               geo:hasGeometry [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(140000 160000)\"^^geo:wktLiteral ] .\n"
                .as_bytes(),
        )
        .unwrap();
    let base = start(engine.clone());
    let import = format!("{base}/kg/api/import");
    let wkt_of = |iri: &str| -> String {
        let QueryResults::Solutions(mut rows) = engine
            .query(&format!(
                "SELECT ?w WHERE {{ <{iri}> <http://www.opengis.net/ont/geosparql#hasGeometry>/<http://www.opengis.net/ont/geosparql#asWKT> ?w }}"
            ))
            .unwrap()
        else {
            panic!()
        };
        match rows.next().map(|r| r.unwrap().get("w").cloned()) {
            Some(Some(tripletrail::oxigraph::model::Term::Literal(l))) => l.value().to_owned(),
            other => format!("{other:?}"),
        }
    };

    // Lat and Lon, with a decimal comma in a `;` file: a new station, in WGS 84.
    let csv = "code;Lat;Lon\nGNT;51,0357;3,7106\n";
    let body = json!({ "dataset": "Station", "csv": csv,
        "geometry": { "lat": "Lat", "lon": "Lon" } });
    let (status, _, report) = write("POST", &format!("{import}?dry=true"), &body);
    assert_eq!(status, 200, "{report}");
    assert_eq!(
        report["rows"][0]["geometry"], "POINT(3.7106 51.0357)",
        "{report}"
    );
    assert_eq!(report["columns"][1]["key"], "geometry", "{report}");
    let (status, _, report) = write("POST", &import, &body);
    assert_eq!(status, 200, "{report}");
    let id = report["rows"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(wkt_of(&id), "POINT(3.7106 51.0357)");

    // X and Y in Belgian Lambert 72 change a station kept in Lambert 72: it stays in it, exactly.
    let csv = "id,X,Y\nhttp://example.com/s2,141000.5,161000.25\n";
    let body = json!({ "dataset": "Station", "csv": csv,
        "geometry": { "x": "X", "y": "Y", "crs": "EPSG:31370" } });
    let (status, _, report) = write("POST", &import, &body);
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["rows"][0]["action"], "update", "{report}");
    assert_eq!(
        wkt_of("http://example.com/s2"),
        "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(141000.5 161000.25)"
    );

    // The same again is no change (#2420), also in degrees; a metre further is.
    let degrees = {
        use tripletrail::geo::{Crs, geom_literal, parse_wkt_literal_uncached, transform_geom};
        use tripletrail::oxigraph::model::{Literal, NamedNode, Term};
        let wkt = NamedNode::new("http://www.opengis.net/ont/geosparql#wktLiteral").unwrap();
        let literal = Literal::new_typed_literal(wkt_of("http://example.com/s2"), wkt);
        let lambert = parse_wkt_literal_uncached(&literal.into()).unwrap();
        let there = geom_literal(&transform_geom(&lambert, &Crs::Crs84).unwrap());
        match there {
            Term::Literal(l) => l.value().to_owned(),
            other => panic!("{other}"),
        }
    };
    for (geometry, cell, same) in [
        (
            json!({ "wkt": "G", "crs": "EPSG:31370" }),
            "POINT(141000.5 161000.25)",
            true,
        ),
        (
            json!({ "wkt": "G", "crs": "EPSG:31370" }),
            "POINT(141001.5 161000.25)",
            false,
        ),
        (json!({ "wkt": "G" }), degrees.as_str(), true),
    ] {
        let body = json!({ "dataset": "Station", "geometry": geometry,
            "csv": format!("id,code,G\nhttp://example.com/s2,HAL,{cell}\n") });
        let (status, _, report) = write("POST", &format!("{import}?dry=true"), &body);
        assert_eq!(status, 200, "{report}");
        let row = &report["rows"][0];
        assert_eq!(row["before"], json!({}), "{report}");
        assert_eq!(row["kept"]["geometry"].is_string(), same, "{cell} {report}");
        assert_eq!(row["geometry"].is_string(), !same, "{cell} {report}");
    }

    // WKT in Lambert 72 changes a station kept in WGS 84: it is brought to WGS 84.
    let csv = "id,Geometry\nhttp://example.com/s1,POINT(149000 170000)\n";
    let body = json!({ "dataset": "Station", "csv": csv,
        "geometry": { "wkt": "Geometry", "crs": "EPSG:31370" } });
    let (status, _, report) = write("POST", &import, &body);
    assert_eq!(status, 200, "{report}");
    let w = wkt_of("http://example.com/s1");
    assert!(w.starts_with("POINT(4.3") && !w.starts_with('<'), "{w}");

    // EPSG:4326 in the mapping reads longitude first in both forms, as spreadsheets write it.
    for geometry in [
        json!({ "wkt": "Geometry", "crs": "EPSG:4326" }),
        json!({ "x": "X", "y": "Y", "crs": "EPSG:4326" }),
    ] {
        let csv = "code,Geometry,X,Y\nW84,POINT(4.35 50.85),4.35,50.85\n";
        let columns = if geometry.get("wkt").is_some() {
            json!({ "X": null, "Y": null })
        } else {
            json!({ "Geometry": null })
        };
        let body = json!({ "dataset": "Station", "csv": csv, "columns": columns,
            "geometry": geometry });
        let (status, _, report) = write("POST", &format!("{import}?dry=true"), &body);
        assert_eq!(status, 200, "{report}");
        assert_eq!(
            report["rows"][0]["geometry"], "POINT(4.35 50.85)",
            "{geometry} {report}"
        );
    }

    // An empty cell leaves the geometry; bad values reject their rows, and nothing is written.
    let csv = "id,label,Lat,Lon\n\
               http://example.com/s1,Brussels North,,\n\
               ,Nowhere,95,4\n\
               ,Somewhere,fifty,4\n";
    let body = json!({ "dataset": "Station", "csv": csv,
        "geometry": { "lat": "Lat", "lon": "Lon" } });
    let (status, _, report) = write("POST", &import, &body);
    assert_eq!(status, 422, "{report}");
    assert_eq!(report["written"], false, "{report}");
    assert_eq!(report["rows"][0]["status"], 424, "{report}");
    assert_eq!(
        report["rows"][1]["errors"][0]["message"], "Lat 95 is not between -90 and 90",
        "{report}"
    );
    assert_eq!(
        report["rows"][1]["errors"][0]["key"], "geometry",
        "{report}"
    );
    assert_eq!(
        report["rows"][2]["errors"][0]["message"], "Lat fifty is no number",
        "{report}"
    );
    assert!(wkt_of("http://example.com/s1").starts_with("POINT(4.3"));

    // A point outside the CRS's area, an unknown code, and a class without a geometry.
    let csv = "code,X,Y\nZZ1,4.35,50.85\n";
    let body = json!({ "dataset": "Station", "csv": csv,
        "geometry": { "x": "X", "y": "Y", "crs": "EPSG:31370" } });
    let (status, _, report) = write("POST", &format!("{import}?dry=true"), &body);
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["rejected"], 1, "{report}");
    let message = report["rows"][0]["errors"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("outside the area of EPSG:31370"),
        "{report}"
    );
    let body = json!({ "dataset": "Station", "csv": csv,
        "geometry": { "x": "X", "y": "Y", "crs": "EPSG:99999" } });
    let (status, _, report) = write("POST", &import, &body);
    assert_eq!(status, 400, "{report}");
    // A bad parameter is a 400 before any row is read.
    let csv = "code,Lat,Lon\nZZ2,95,4\n";
    let body = json!({ "dataset": "Station", "csv": csv,
        "geometry": { "lat": "Lat", "lon": "Lon" } });
    let (status, _, report) = write("POST", &format!("{import}?dry=maybe"), &body);
    assert_eq!(status, 400, "{report}");
}

/// #1656: a leader that becomes a follower refuses writes in its store before the server knows
/// that the dataset is read-only, so a write let in just before must fail at the commit, as a
/// SPARQL update does. One that landed there would be in this copy only.
#[test]
fn no_write_lands_on_a_store_that_refuses_its_own_writes() {
    use tripletrail::store::Dataset;
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             ex:s1 a ex:Station ; rdfs:label \"Brussels\" ; ex:tracks 4 ;\n\
               geo:hasGeometry [ geo:asWKT \"POINT(4.3 50.8)\"^^geo:wktLiteral ] .\n\
             ex:s2 a ex:Station ; rdfs:label \"Gent\" ; ex:tracks 2 ;\n\
               geo:hasGeometry [ geo:asWKT \"POINT(3.7 51.0)\"^^geo:wktLiteral ] .\n"
                .as_bytes(),
        )
        .unwrap();
    let Dataset::TripleTrail(store) = engine.store() else {
        panic!("not a TripleTrail store");
    };
    let store = store.clone();
    let base = start(engine);
    let s1 = "http%3A%2F%2Fexample.com%2Fs1";
    let s2 = "http%3A%2F%2Fexample.com%2Fs2";
    let record = format!("{base}/kg/api/v1/Station/{s1}");
    let items = format!("{base}/kg/ogc/collections/Station/items");
    let moved = json!({ "type": "Feature", "properties": {},
        "geometry": { "type": "Point", "coordinates": [4.4, 50.9] } });
    let new = |n: u32| json!({ "id": format!("http://example.com/n{n}"), "label": "New" });
    let writes: Vec<(&str, String, Option<Value>)> = vec![
        ("POST", format!("{base}/kg/api/v1/Station"), Some(new(1))),
        ("PATCH", record.clone(), Some(json!({ "tracks": 6 }))),
        ("DELETE", format!("{base}/kg/api/v1/Station/{s2}"), None),
        (
            "POST",
            format!("{base}/kg/api/batch"),
            Some(json!({ "operations": [
                { "method": "POST", "dataset": "Station", "record": new(2) },
                { "method": "PATCH", "dataset": "Station", "id": "http://example.com/s1",
                  "record": { "tracks": 7 } },
            ] })),
        ),
        ("POST", items.clone(), Some(moved.clone())),
        ("PATCH", format!("{items}/{s1}"), Some(moved)),
        ("DELETE", format!("{items}/{s2}"), None),
    ];
    let quads = || {
        let mut all: Vec<String> = store.iter().map(|q| q.to_string()).collect();
        all.sort();
        all
    };
    let before = quads();

    store.refuse_own_writes(true).unwrap();
    let update = ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string("INSERT DATA { <http://example.com/s1> <http://example.com/p> 1 }");
    let Err(ureq::Error::Status(as_update, _)) = update else {
        panic!("the update was not refused");
    };
    for (method, url, body) in &writes {
        let (status, answer) = send(method, url, body.as_ref());
        assert_eq!(status, as_update, "{method} {url}: {answer}");
        assert_eq!(quads(), before, "{method} {url}");
    }

    // The same writes land once the store takes writes again (each blank node is found).
    store.refuse_own_writes(false).unwrap();
    for (method, url, body) in &writes {
        let was = quads();
        let (status, answer) = send(method, url, body.as_ref());
        // The second delete finds its record gone.
        if *url == format!("{items}/{s2}") {
            assert_eq!(status, 404, "{answer}");
            continue;
        }
        assert!((200..300).contains(&status), "{method} {url}: {answer}");
        assert_ne!(quads(), was, "{method} {url}");
    }
}

/// #1774: a value that only the kept entailment gives is no value of the record's own: it can't
/// be changed through another key, and sent back as read it is not asserted.
#[test]
fn inferred_values_are_not_written() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            r#"@prefix ex: <http://example.org/> .
            @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
            @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
            ex:Painting rdfs:subClassOf ex:Object .
            ex:title rdfs:subPropertyOf rdfs:label .
            ex:painter rdfs:subPropertyOf ex:creator .
            ex:height rdfs:subPropertyOf ex:size .
            ex:anna a ex:Person ; rdfs:label "Anna" .
            ex:piet a ex:Person ; rdfs:label "Piet" .
            ex:p1 a ex:Painting ; ex:title "Sunset" ; ex:painter ex:anna ; ex:height "40.0"^^xsd:double .
            ex:p2 a ex:Painting ; ex:title "Sunrise" ; rdfs:label "Sunrise", "Dawn" ; ex:painter ex:anna .
            "#
            .as_bytes(),
        )
        .unwrap();
    engine
        .set_rdfs_entailment(Some(
            tripletrail::oxigraph::model::NamedNode::new("urn:tripletrail:inferred").unwrap(),
        ))
        .unwrap();
    engine.set_union_default_graph(true);
    let base = start(engine);
    let api = format!("{base}/kg/api/v1/Painting");
    let url = |id: &str| format!("{api}/http%3A%2F%2Fexample.org%2F{id}");
    let send = |method: &str, url: &str, body: &Value| -> (u16, Value) {
        let r = match ureq::request(method, url)
            .set("Content-Type", "application/json")
            .send_string(&body.to_string())
        {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("{e}"),
        };
        let code = r.status();
        let text = r.into_string().unwrap();
        (code, serde_json::from_str(&text).unwrap_or(Value::Null))
    };
    // The record's own triples: those outside the inferred graph.
    let own = |id: &str| -> Vec<String> {
        let text = ureq::get(&format!("{base}/kg/data"))
            .set("Accept", "application/n-quads")
            .call()
            .unwrap()
            .into_string()
            .unwrap();
        let mut lines: Vec<String> = text
            .lines()
            .filter(|l| l.starts_with(&format!("<http://example.org/{id}>")))
            .filter(|l| !l.contains("<urn:tripletrail:inferred>"))
            .map(str::to_owned)
            .collect();
        lines.sort();
        lines
    };
    let before = own("p1");
    let (_, _, read) = get(&url("p1"));
    assert_eq!(read["label"], json!(["Sunset"]), "{read}");

    // Changing or clearing an inferred value is refused, and says where it comes from.
    for body in [json!({"label": "Dusk"}), json!({"label": null})] {
        let (code, out) = send("PATCH", &url("p1"), &body);
        assert_eq!(code, 422, "{out}");
        let message = out["errors"][0]["message"].as_str().unwrap();
        assert!(
            message.contains("“Sunset”") && message.contains("change title"),
            "{message}"
        );
    }
    let (code, out) = send(
        "PATCH",
        &url("p1"),
        &json!({"creator": "http://example.org/piet"}),
    );
    assert_eq!(code, 422, "{out}");
    assert!(out.to_string().contains("change painter instead"), "{out}");
    // A dry run lists them.
    let (code, dry) = send("PATCH", &format!("{}?dry=true", url("p1")), &json!({}));
    assert_eq!(code, 200);
    assert_eq!(
        dry["inferred"]["label"],
        json!({"values": ["Sunset"], "from": ["title"], "only": true}),
        "{dry}"
    );

    // The record as it was read, sent back: nothing inferred is asserted.
    let mut same = read.clone();
    same.as_object_mut().unwrap().remove("@context");
    let (code, out) = send("PUT", &url("p1"), &same);
    assert_eq!(code, 200, "{out}");
    assert_eq!(own("p1"), before);
    // The title changes, and the inferred label with it.
    let (code, out) = send("PATCH", &url("p1"), &json!({"title": "Dusk"}));
    assert_eq!((code, &out["label"]), (200, &json!(["Dusk"])), "{out}");

    // A key with values of its own stays editable, also when one is inferred too.
    let (code, out) = send(
        "PATCH",
        &url("p2"),
        &json!({"label": ["Sunrise", "Morning"]}),
    );
    assert_eq!(code, 200, "{out}");
    let label = own("p2")
        .into_iter()
        .filter(|l| l.contains("rdf-schema#label"))
        .count();
    assert_eq!(label, 2, "{:?}", own("p2"));
}

/// The same without the inferred graph in the default graph (`--rdfs` alone): the record is read
/// without its inferred label, which a write must not double all the same.
#[test]
fn inferred_values_outside_the_default_graph_are_not_doubled() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            r#"@prefix ex: <http://example.org/> .
            @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
            ex:title rdfs:subPropertyOf rdfs:label .
            ex:p1 a ex:Painting ; ex:title "Sunset" .
            ex:p2 a ex:Painting ; ex:title "Dawn" ; rdfs:label "Morning" .
            "#
            .as_bytes(),
        )
        .unwrap();
    engine
        .set_rdfs_entailment(Some(
            tripletrail::oxigraph::model::NamedNode::new("urn:tripletrail:inferred").unwrap(),
        ))
        .unwrap();
    let base = start(engine);
    let patch = |id: &str, body: &Value| -> (u16, String) {
        let url = format!("{base}/kg/api/v1/Painting/http%3A%2F%2Fexample.org%2F{id}");
        match ureq::request("PATCH", &url).send_string(&body.to_string()) {
            Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };
    let (code, out) = patch("p1", &json!({"label": "Dusk"}));
    assert_eq!(code, 422, "{out}");
    assert!(out.contains("change title instead"), "{out}");
    let (code, out) = patch("p1", &json!({"title": "Dusk"}));
    assert_eq!(code, 200, "{out}");
    // A label of its own is what the record shows: it is edited as ever.
    let (code, out) = patch("p2", &json!({"label": "Evening"}));
    assert_eq!(code, 200, "{out}");
}

/// #1715: a property with whole numbers and decimals, as Turtle's `12` and `3.5` are, is a
/// number to every reader, and a write of it stores one.
#[test]
fn whole_numbers_beside_decimals_are_numbers() {
    let engine = Engine::new_tripletrail();
    let mut trucks = String::from(
        "@prefix ex: <http://example.com/> .\n\
         ex:t1 a ex:Truck ; ex:weightT 12 .\nex:t2 a ex:Truck ; ex:weightT 3.5 .\n",
    );
    for i in 3..60 {
        trucks.push_str(&format!("ex:t{i} a ex:Truck ; ex:weightT {} .\n", i + 20));
    }
    engine.load(RdfFormat::Turtle, trucks.as_bytes()).unwrap();
    let base = start(engine);

    // The shape says both datatypes, so the data conforms to it.
    let shapes = ureq::get(&format!("{base}/$/datasets/kg/shapes"))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(
        shapes.contains("sh:datatype ( xsd:integer xsd:decimal )"),
        "{shapes}"
    );
    let (_, _, api) = get(&format!("{base}/kg/api/openapi.json"));
    let types: Vec<&Value> = api["components"]["schemas"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(|s| s["properties"]["weightT"].get("type"))
        .collect();
    assert!(!types.is_empty() && types.iter().all(|t| *t == "number"));
    let (_, _, classes) = get(&format!("{base}/kg/search/classes"));
    let key = classes["classes"][0]["properties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == "weightT")
        .unwrap()
        .clone();
    assert_eq!(key["kind"], "number", "{key}");
    assert_eq!(key["datatype"], "http://www.w3.org/2001/XMLSchema#decimal");
    let model: String =
        form_urlencoded::byte_serialize(json!({ "class": "Truck" }).to_string().as_bytes())
            .collect();
    let (code, _, body) = get(&format!(
        "{base}/kg/search/values?m={model}&key=weightT&buckets=5"
    ));
    assert_eq!((code, &body["min"]), (200, &json!(3.5)), "{body}");
    let (_, body) = send(
        "POST",
        &format!("{base}/kg/graphql"),
        Some(&json!({ "query": "{ __type(name: \"Truck\") { fields { name type { name } } } }" })),
    );
    assert!(body.to_string().contains("\"Float\""), "{body}");

    // Text and numbers alike are stored as numbers: whole ones stay whole.
    let query = |filter: &str| {
        let q = format!(
            "SELECT ?w (DATATYPE(?w) AS ?d) WHERE {{ <http://example.com/t1> <http://example.com/weightT> ?w {filter} }}"
        );
        let (_, _, r) = get(&format!(
            "{base}/kg/query?query={}",
            form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>()
        ));
        r["results"]["bindings"][0].clone()
    };
    let t1 = format!("{base}/kg/api/v1/Truck/http%3A%2F%2Fexample.com%2Ft1");
    for (written, value, datatype) in [
        (json!("18"), "18", "integer"),
        (json!(17), "17", "integer"),
        (json!("16.5"), "16.5", "decimal"),
        (json!(15.25), "15.25", "decimal"),
    ] {
        let (code, _, body) = write("PATCH", &t1, &json!({ "weightT": written }));
        assert_eq!(code, 200, "{body}");
        let row = query("FILTER(?w < 20)");
        assert_eq!(row["w"]["value"], value);
        assert_eq!(
            row["d"]["value"],
            format!("http://www.w3.org/2001/XMLSchema#{datatype}")
        );
    }
    let (code, _, body) = write("PATCH", &t1, &json!({ "weightT": "heavy" }));
    assert_eq!(code, 422);
    assert!(
        body.to_string()
            .contains("heavy is not a valid http://www.w3.org/2001/XMLSchema#decimal"),
        "{body}"
    );
    assert_eq!(query("")["w"]["value"], "15.25");

    // A CSV import too.
    let body = json!({ "dataset": "Truck", "csv": "id,weightT\nhttp://example.com/t1,14\n" });
    let (code, _, body) = write("POST", &format!("{base}/kg/api/import"), &body);
    assert_eq!(code, 200, "{body}");
    let row = query("FILTER(?w < 20)");
    assert_eq!(row["w"]["value"], "14");
    assert_eq!(
        row["d"]["value"],
        "http://www.w3.org/2001/XMLSchema#integer"
    );
}

/// #1747: the records a CSV import adds are kept in the coordinate system of the class's other
/// geometries, and a row whose point that system cannot hold is named.
#[test]
fn a_csv_import_adds_geometry_in_the_coordinate_system_of_the_class() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             ex:s1 a ex:Station ; ex:code \"HAL\" ;\n\
               geo:hasGeometry [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(140000 160000)\"^^geo:wktLiteral ] .\n"
                .as_bytes(),
        )
        .unwrap();
    let base = start(engine.clone());
    let import = format!("{base}/kg/api/import");
    let stored = || -> usize {
        let QueryResults::Solutions(rows) = engine
            .query(
                "SELECT ?w WHERE { ?s <http://www.opengis.net/ont/geosparql#asWKT> ?w \
                 FILTER(STRSTARTS(STR(?w), \"<http://www.opengis.net/def/crs/EPSG/0/31370> \")) }",
            )
            .unwrap()
        else {
            panic!()
        };
        rows.count()
    };
    let body = |csv: &str| json!({ "dataset": "Station", "csv": csv, "geometry": { "lat": "Lat", "lon": "Lon" } });
    let (status, _, report) = write(
        "POST",
        &import,
        &body("code,Lat,Lon\nGNT,51.0357,3.7106\nPOL,-90,4.35\n"),
    );
    assert_eq!(status, 422, "{report}");
    assert_eq!(report["rows"][0]["status"], 424, "{report}");
    let row = &report["rows"][1];
    assert_eq!((&row["row"], &row["action"]), (&json!(2), &json!("reject")));
    let message = row["message"].as_str().unwrap();
    assert!(
        message.contains("EPSG:31370 (BD72 / Belgian Lambert 72)"),
        "{report}"
    );
    assert_eq!(stored(), 1);
    let (status, _, report) = write(
        "POST",
        &import,
        &body("code,Lat,Lon\nGNT,51.0357,3.7106\nBXN,50.86,4.36\n"),
    );
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["rows"][0]["geometry"], "POINT(3.7106 51.0357)");
    assert_eq!(stored(), 3);
}

// #1735, #1753, #1755: a plain SHACL shape on a property that the data has changes no key, a
// path gets a key that says something, and an inverse one shows its direction and links.
#[test]
fn a_plain_shape_changes_no_key() {
    let load = |more: &str| {
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                format!(
                    "@prefix ex: <http://example.com/> .
                     @prefix sh: <http://www.w3.org/ns/shacl#> .
                     ex:n1 a ex:Node ; ex:isOpen true ; ex:hasLock ex:l1 ; ex:from ex:n2 .
                     ex:n2 a ex:Node ; ex:isOpen false .
                     ex:l1 ex:code \"A\" . {more}"
                )
                .as_bytes(),
            )
            .unwrap();
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            Options::default(),
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        server.spawn();
        base
    };
    let node = |base: &str, n: &str| {
        get(&format!(
            "{base}/kg/api/v1/Node/http%3A%2F%2Fexample.com%2F{n}"
        ))
        .2
    };
    let before = node(&load(""), "n1");
    let base = load(
        "ex:NodeShape a sh:NodeShape ; sh:targetClass ex:Node ;
           sh:property [ sh:path ex:isOpen ; sh:name \"is open\" ; sh:minCount 1 ] ,
             [ sh:path ( ex:hasLock ex:code ) ; sh:name \"lock code\" ] ,
             [ sh:path [ sh:inversePath ex:from ] ; sh:minCount 1 ] .",
    );
    let after = node(&base, "n1");
    for (key, value) in before.as_object().unwrap() {
        if key != "@context" {
            assert_eq!(&after[key], value, "{key} in {after}");
        }
    }
    assert_eq!(after["isOpen"], true, "{after}");
    assert!(after.get("open").is_none(), "{after}");
    assert_eq!(after["lockCode"], json!(["A"]), "{after}");
    let n2 = node(&base, "n2");
    assert_eq!(n2["from_inverse"], json!(["http://example.com/n1"]), "{n2}");
    assert_eq!(
        n2["@context"]["from_inverse"]["@reverse"], "http://example.com/from",
        "{n2}"
    );

    let (_, _, classes) = get(&format!("{base}/kg/search/classes"));
    let property = |key: &str| {
        classes["classes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "Node")
            .unwrap()["properties"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["key"] == key)
            .unwrap_or_else(|| panic!("{key} in {classes}"))
            .clone()
    };
    assert_eq!(property("from_inverse")["title"], "← from");
    assert_eq!(property("from_inverse")["kind"], "iri");
    assert_eq!(property("isOpen")["required"], true);

    // The describe page too shows the direction.
    let (_, _, page) = get(&format!(
        "{base}/kg/describe?iri=http%3A%2F%2Fexample.com%2Fn2&format=view"
    ));
    assert!(page.to_string().contains("\"← from\""), "{page}");
}

/// #1815, #2065: the geometry nodes of features are no OGC collection, no class to search and no
/// class of the REST and GraphQL APIs; features that are themselves typed as a geometry are.
#[test]
fn geometry_nodes_are_no_class_of_their_own() {
    let lists = |ttl: &str| -> [Vec<String>; 5] {
        let engine = Engine::new_tripletrail();
        let ttl = format!(
            "@prefix ex: <http://example.org/> .
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .
             @prefix sf: <http://www.opengis.net/ont/sf#> .\n{ttl}"
        );
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            Options::default(),
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        server.spawn();
        let ids = |path: &str, list: &str| -> Vec<String> {
            let (_, _, body) = get(&format!("{base}/kg/{path}"));
            let mut ids: Vec<String> = body[list]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["id"].as_str().unwrap().to_owned())
                .collect();
            ids.sort();
            ids
        };
        // The classes among the paths of the OpenAPI definition, and among GraphQL's fields.
        let (_, _, openapi) = get(&format!("{base}/kg/api/openapi.json"));
        let paths = openapi["paths"].as_object().unwrap();
        let named = |names: Vec<String>| -> Vec<String> {
            let mut found: Vec<String> = ["Address", "Geometry"]
                .into_iter()
                .filter(|c| names.iter().any(|n| n.eq_ignore_ascii_case(c)))
                .map(str::to_owned)
                .collect();
            found.sort();
            found
        };
        let in_paths = paths
            .keys()
            .filter_map(|p| p.rsplit('/').next())
            .map(str::to_owned)
            .collect();
        let schema: Value = ureq::post(&format!("{base}/kg/graphql"))
            .set("Content-Type", "application/json")
            .send_string(r#"{"query":"{ __schema { queryType { fields { name } } } }"}"#)
            .unwrap()
            .into_string()
            .map(|t| serde_json::from_str(&t).unwrap())
            .unwrap();
        let in_schema = schema["data"]["__schema"]["queryType"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap().to_owned())
            .collect();
        [
            ids("ogc/collections", "collections"),
            ids("search/classes", "classes"),
            ids("api/v1", "datasets"),
            named(in_paths),
            named(in_schema),
        ]
    };
    let all = |class: &str| [(); 5].map(|()| vec![class.to_owned()]);
    let addresses = "ex:a1 a ex:Address ; geo:hasGeometry [ a geo:Geometry ; geo:asWKT \"POINT(4.40 50.80)\"^^geo:wktLiteral ] .
         ex:a2 a ex:Address ; geo:hasGeometry ex:g2 .
         ex:g2 a geo:Geometry ; geo:asWKT \"POINT(4.41 50.81)\"^^geo:wktLiteral .\n";
    assert_eq!(lists(addresses), all("Address"));
    assert_eq!(
        lists(
            "ex:p1 a geo:Geometry ; geo:asWKT \"POINT(4.40 50.80)\"^^geo:wktLiteral .
             ex:p2 a geo:Geometry ; geo:asWKT \"POINT(4.41 50.81)\"^^geo:wktLiteral .\n",
        ),
        all("Geometry")
    );
}

/// #2058: a label is in the first of the reader's languages that the resource has one in, by the
/// `q` of `Accept-Language`, on the Search page and in the REST API.
#[test]
fn labels_are_in_the_first_language_a_resource_has() {
    let engine = Engine::new_tripletrail();
    let ttl = "@prefix ex: <http://example.org/> .
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
         ex:m1 a ex:Material ; rdfs:label \"oak\"@en, \"chêne\"@fr .
         ex:m2 a ex:Material ; rdfs:label \"brick\"@en, \"baksteen\"@nl, \"brique\"@fr .
         ex:s1 a ex:Site ; rdfs:label \"x\" ; ex:material ex:m1, ex:m2 .\n";
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let read = |path: &str, lang: &str| -> Value {
        let r = ureq::get(&format!("{base}/kg/{path}"))
            .set("Accept-Language", lang)
            .call()
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        serde_json::from_str(&r.into_string().unwrap()).unwrap()
    };
    let model = "m=%7B%22class%22%3A%22Site%22%2C%22show%22%3A%5B%22material%22%5D%7D";
    let materials = "m=%7B%22class%22%3A%22Material%22%7D";
    for (lang, expected) in [
        ("nl", ["baksteen", "oak"]),
        ("nl, fr;q=0.8, en;q=0.5", ["baksteen", "chêne"]),
        ("nl-BE, nl;q=0.9, fr;q=0.8, en;q=0.7", ["baksteen", "chêne"]),
        ("fr;q=0.5, nl;q=0.9", ["baksteen", "chêne"]),
        ("de, fr;q=0.8", ["brique", "chêne"]),
        ("nl;q=0, *;q=0.1, fr-BE;q=0.2", ["brique", "chêne"]),
        ("\", 1); x", ["brick", "oak"]),
    ] {
        let labels = |list: &Value| -> Vec<String> {
            let mut labels: Vec<String> = list
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["label"].as_str().unwrap().to_owned())
                .collect();
            labels.sort();
            labels
        };
        let site = read("api/v1/Site/http%3A%2F%2Fexample.org%2Fs1", lang);
        assert_eq!(labels(&site["material"]), expected, "{lang}: {site}");
        let found = read(&format!("search/results?{model}"), lang);
        let shown = &found["rows"][0]["values"]["material"];
        assert_eq!(labels(shown), expected, "{lang}: {found}");
        // The rows' own labels, which the query picks.
        let found = read(&format!("search/results?{materials}"), lang);
        assert_eq!(labels(&found["rows"]), expected, "{lang}: {found}");
    }
}

/// #1916: a shape written for the readers that targets two classes is two classes in Search, the
/// REST API and on the map, each with its own records and properties: one that only puts them in
/// a profile refines the shape of each, and one that replaces them lists each.
#[test]
fn a_reader_shape_of_several_classes_lists_each() {
    for (kind, terms, names) in [
        (
            "profile",
            "tts:inProfile ex:Curators",
            ["Letter", "Painting"],
        ),
        (
            "refines",
            "tts:refines true ; tts:key \"object\" ; sh:name \"Object\" ; tts:minZoom 9",
            ["Letter", "Painting"],
        ),
        (
            "replaces",
            "tts:key \"object\" ; sh:name \"Object\" ; tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ]",
            ["Letter", "Painting"],
        ),
    ] {
        let engine = Engine::new_tripletrail();
        let mut ttl = format!(
            "@prefix ex: <http://example.com/> .
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .
             @prefix sh: <http://www.w3.org/ns/shacl#> .
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .
             ex:ObjectShape a sh:NodeShape ; sh:targetClass ex:Painting, ex:Letter ; {terms} ;
               sh:property [ sh:path ex:year ; sh:maxCount 1 ] .\n"
        );
        for i in 0..30 {
            let (class, own) = match i % 3 {
                0 => ("Letter", "pages"),
                _ => ("Painting", "width"),
            };
            ttl.push_str(&format!(
                "ex:o{i} a ex:{class} ; ex:year {} ; ex:{own} {i} ;
                   geo:hasGeometry [ geo:asWKT \"POINT(4.{i:02} 50)\"^^geo:wktLiteral ] .\n",
                1900 + i
            ));
        }
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            Options {
                threads: 8,
                ..Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        server.spawn();

        let (_, _, all) = get(&format!("{base}/kg/search/classes"));
        let mut found: Vec<(String, String, String, u64)> = all["classes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["id"].as_str().unwrap().to_owned(),
                    c["class"].as_str().unwrap().to_owned(),
                    c["title"].as_str().unwrap().to_owned(),
                    c["count"].as_u64().unwrap_or_default(),
                )
            })
            .collect();
        found.sort();
        let class = |local: &str| format!("http://example.com/{local}");
        assert_eq!(
            found
                .iter()
                .map(|(id, c, title, n)| (id.as_str(), c.clone(), title.as_str(), *n))
                .collect::<Vec<_>>(),
            [
                (names[0], class("Letter"), names[0], 10),
                (names[1], class("Painting"), names[1], 20)
            ],
            "{kind}: {all}"
        );
        for (name, n, own, other) in [
            (names[0], 10, "pages", "width"),
            (names[1], 20, "width", "pages"),
        ] {
            let (status, _, page) = get(&format!("{base}/kg/api/v1/{name}?limit=100"));
            assert_eq!(status, 200, "{kind}: {page}");
            let items = page["@graph"]
                .as_array()
                .unwrap_or_else(|| panic!("{page}"));
            assert_eq!(items.len(), n, "{kind} {name}: {page}");
            assert!(items[0]["year"].is_number(), "{kind} {name}: {page}");
            if kind != "replaces" {
                assert!(!items[0][own].is_null(), "{kind} {name}: {page}");
                assert!(items[0].get(other).is_none(), "{kind} {name}: {page}");
            }
        }
        let (_, _, map) = get(&format!("{base}/kg/ogc/collections"));
        let ids: Vec<&str> = map["collections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["Letter", "Painting"], "{kind}: {map}");
    }
}

/// Numbers with a decimal comma (#2014, #2100): read as numbers for a key of numbers, and the
/// answer names their columns; refused when the request says that the point is the decimal sign.
#[test]
fn a_csv_import_reads_decimal_commas() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             ex:r1 a ex:Bridge ; ex:km 1.5 ; ex:height 4.0, 4.5 ; ex:note \"a\" ; ex:code \"B1\" .\n"
                .as_bytes(),
        )
        .unwrap();
    let base = start(engine);
    let import = format!("{base}/kg/api/import?dry=true");
    let csv = "code;km;height;note\nB2;23,689;4,0|4,5;0,5\nB3;7;;1\n";
    let send = |url: &str, csv: &str, decimal: &str| {
        let mut body = json!({ "dataset": "Bridge", "csv": csv });
        if !decimal.is_empty() {
            body["decimal"] = decimal.into();
        }
        let (status, _, report) = write("POST", url, &body);
        (status, report)
    };
    let (status, report) = send(&import, csv, "");
    assert_eq!((status, &report["rejected"]), (200, &json!(0)), "{report}");
    assert_eq!(report["decimal"], "comma", "{report}");
    let read: Vec<_> = report["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.get("decimal").is_some())
        .collect();
    assert_eq!(read, [false, true, true, false], "{report}");
    assert_eq!(
        report["warnings"],
        json!([
            "Numbers with a decimal comma in km and height: they are read as numbers, 23,689 as \
             23.689.",
            "Numbers with a decimal comma in note: they stay text. Write them with a point in the \
             file (0.5 for 0,5)."
        ]),
        "{report}"
    );
    let (status, report) = send(&import, csv, "point");
    assert_eq!((status, &report["rejected"]), (422, &json!(1)), "{report}");
    assert!(
        report["warnings"][0]
            .as_str()
            .unwrap()
            .contains("in km: they are refused"),
        "{report}"
    );
    // Between commas only when asked; never in a column with points too.
    let commas = "code,km\nB4,\"1,234\"\n";
    assert_eq!(send(&import, commas, "").0, 422);
    assert_eq!(send(&import, commas, "comma").0, 200);
    assert_eq!(send(&import, "code;km\nB5;1,5\nB6;1.234\n", "comma").0, 422);
    assert_eq!(send(&import, commas, "dot").0, 400);
    // Points between thousands are left out (#2279), in each of a cell's values.
    let (status, report) = send(
        &import,
        "code;km;height\nB5;1.234,5;2,5|1.000,5\nB6;2.000;\n",
        "",
    );
    assert_eq!((status, &report["rejected"]), (200, &json!(0)), "{report}");
    assert_eq!(
        report["warnings"],
        json!([
            "Numbers with a decimal comma in km and height: they are read as numbers, 1.234,5 as 1234.5."
        ]),
        "{report}"
    );
    let (status, report) = send(&import.replace("?dry=true", ""), csv, "");
    assert_eq!(status, 200, "{report}");
    let csv = csv.replace(',', ".");
    let (_, _, report) = write("POST", &import, &json!({ "dataset": "Bridge", "csv": csv }));
    assert_eq!(
        (&report["rejected"], report.get("warnings")),
        (&json!(0), None)
    );
}

/// Whether `value` is as `schema` says, with the keywords that the definition uses. An object's
/// key that the schema doesn't list is an error, as a typed client has it.
fn fits(definition: &Value, schema: &Value, value: &Value) -> Result<(), String> {
    if let Some(r) = schema["$ref"].as_str() {
        let target = definition.pointer(r.strip_prefix('#').unwrap());
        return fits(definition, target.unwrap_or_else(|| panic!("{r}")), value);
    }
    for any in ["anyOf", "oneOf"] {
        if let Some(forms) = schema[any].as_array() {
            let tried: Vec<_> = forms.iter().map(|f| fits(definition, f, value)).collect();
            if tried.iter().all(Result::is_err) {
                return Err(format!("{value}: {tried:?}"));
            }
        }
    }
    let ok = match schema["type"].as_str() {
        Some("object") => value.is_object(),
        Some("array") => value.is_array(),
        Some("string") => value.is_string(),
        Some("integer") => value.is_i64(),
        Some("number") => value.is_number(),
        Some("boolean") => value.is_boolean(),
        Some("null") => value.is_null(),
        _ => true,
    };
    if !ok
        || schema["enum"]
            .as_array()
            .is_some_and(|e| !e.contains(value))
    {
        return Err(format!("{value} is not {schema}"));
    }
    for key in schema["required"].as_array().into_iter().flatten() {
        if value.get(key.as_str().unwrap()).is_none() {
            return Err(format!("{value} has no {key}"));
        }
    }
    if let (Some(map), "object") = (value.as_object(), schema["type"].as_str().unwrap_or("")) {
        for (key, v) in map {
            match (&schema["properties"][key], &schema["additionalProperties"]) {
                (Value::Null, Value::Bool(true)) => {}
                (Value::Null, more) if more.is_object() => fits(definition, more, v)?,
                (Value::Null, _) => return Err(format!("no key {key} in {schema}")),
                (known, _) => fits(definition, known, v)?,
            }
        }
    }
    if let (Some(items), true) = (value.as_array(), schema["items"].is_object()) {
        for item in items {
            fits(definition, &schema["items"], item)?;
        }
    }
    Ok(())
}

/// #2004: the bodies that the user guide sends are as the OpenAPI definition says.
#[test]
fn the_bodies_of_the_guide_are_as_the_definition_says() {
    let guide = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/guide/");
    let engine = Engine::new_tripletrail();
    let network = std::fs::read(format!("{guide}data/network.ttl")).unwrap();
    engine.load(RdfFormat::Turtle, &network[..]).unwrap();
    let definition = get(&format!("{}/kg/api/openapi.json", start(engine))).2;
    let text = std::fs::read_to_string(format!("{guide}10-maps-and-apis.md")).unwrap();
    let mut checked = 0;
    for command in text.split("curl ").skip(1) {
        let Some((url, body)) = command.split_once("-d '{") else {
            continue;
        };
        if url.contains("```") {
            continue;
        }
        let Some((path, at)) = ["/v1/Station", "/batch"].into_iter().find_map(|p| {
            url.contains(&format!("/ds/api{p}")).then(|| {
                let at = if url.contains("/Station/") {
                    "/{id}"
                } else {
                    ""
                };
                (p, at)
            })
        }) else {
            continue;
        };
        let body: Value =
            serde_json::from_str(&format!("{{{}", body.split('\'').next().unwrap())).unwrap();
        let method = if url.contains("PATCH") {
            "patch"
        } else {
            "post"
        };
        let operation = &definition["paths"][format!("{path}{at}")][method];
        let schema = &operation["requestBody"]["content"]["application/json"]["schema"];
        assert!(schema.is_object(), "{method} {path}{at}");
        let fit = fits(&definition, schema, &body);
        // The guide's example of a value that is refused.
        assert_eq!(fit.is_ok(), body["code"] != 5, "{body}: {fit:?}");
        for operation in body["operations"].as_array().into_iter().flatten() {
            if let Some(record) = operation.get("record") {
                let kind = if operation["method"] == "PATCH" {
                    "Patch"
                } else {
                    "Input"
                };
                let schema = &definition["components"]["schemas"]
                    [format!("{}{kind}", operation["dataset"].as_str().unwrap())];
                assert_eq!(fits(&definition, schema, record), Ok(()));
            }
        }
        checked += 1;
    }
    assert!(checked >= 6, "{checked}");
}

/// #2004: what a write takes and the definition says, for a dataset with a reference, language
/// text, an embedded object, a list and a class whose name is that of another's body.
#[test]
fn the_definition_has_schemas_of_what_a_write_takes() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            r#"@prefix ex: <http://example.com/> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
               ex:b1 a ex:Building ; rdfs:label "Hall" . ex:x a ex:AssetInput ; ex:n 1 .
               ex:a1 a ex:Asset ; ex:cost 5 ; ex:inBuilding ex:b1 ; ex:name "Pump"@en, "Pomp"@nl ;
                 ex:tag "a", "b" ; ex:maker [ a ex:Maker ; ex:city "Gent" ] .
               ex:a2 a ex:Asset ; ex:cost 6 ; ex:inBuilding ex:b1 ; ex:name "Fan"@en ;
                 ex:tag "a" ; ex:maker [ a ex:Maker ; ex:city "Aalst" ] ."#
                .as_bytes(),
        )
        .unwrap();
    let base = start(engine);
    let definition = get(&format!("{base}/kg/api/openapi.json")).2;
    let schemas = &definition["components"]["schemas"];
    let body = |path: &str, method: &str| {
        &definition["paths"][path][method]["requestBody"]["content"]["application/json"]["schema"]
    };
    let post = body("/v1/Asset", "post");
    let put = body("/v1/Asset/{id}", "put");
    let patch = body("/v1/Asset/{id}", "patch");
    // Asset's body keeps clear of the class that is called AssetInput.
    assert_eq!(post["$ref"], "#/components/schemas/AssetInput_");
    assert_eq!(schemas["AssetInput"]["title"], "AssetInput", "{schemas:#}");
    for (record, takes) in [
        (json!({ "cost": 7 }), true),
        (json!({ "inBuilding": "http://example.com/b1" }), true),
        (
            json!({ "inBuilding": { "id": "http://example.com/b1" } }),
            true,
        ),
        (
            json!({ "name": { "en": "Fan", "nl": ["Fan", "Waaier"] } }),
            true,
        ),
        (json!({ "tag": "one" }), true),
        (json!({ "tag": ["one", "two"] }), true),
        (json!({ "maker": { "city": "Gent" } }), true),
        (
            json!({ "type": "http://example.com/Asset", "cost": 8 }),
            true,
        ),
        (json!({ "cost": "much" }), false),
        (json!({ "inBuilding": 5 }), false),
        (json!({ "colour": "red" }), false),
    ] {
        let (status, answer) = send(
            "POST",
            &format!("{base}/kg/api/v1/Asset?dry=true"),
            Some(&record),
        );
        assert_eq!(status == 200, takes, "{record}: {answer}");
        for schema in [post, put, patch] {
            let fit = fits(&definition, schema, &record);
            assert_eq!(fit.is_ok(), takes, "{record}: {fit:?}");
        }
    }
    // null takes a key's values away.
    assert_eq!(fits(&definition, patch, &json!({ "cost": null })), Ok(()));
    // What is read can be sent back.
    let record = get(&format!(
        "{base}/kg/api/v1/Asset/http%3A%2F%2Fexample.com%2Fa1?f=json"
    ))
    .2;
    assert_eq!(fits(&definition, put, &record), Ok(()));
    let url = format!("{base}/kg/api/v1/Asset/http%3A%2F%2Fexample.com%2Fa1?dry=true");
    assert_eq!(send("PUT", &url, Some(&record)).0, 200, "{record}");
    // A bare object is one of any keys, not one without.
    let operations = &body("/batch", "post")["properties"]["operations"]["items"];
    assert_eq!(
        operations["properties"]["record"]["additionalProperties"],
        true
    );
}

/// Of a shape's messages in several languages, a violation gives the reader's one, each time:
/// in REST, a batch, an import and GraphQL (#2007).
#[test]
fn a_violation_is_told_in_the_readers_language() {
    let dir = tripletrail_testdir::tempdir("rest-message-language");
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> . ex:w1 a ex:WorkOrder ; ex:status \"open\" .\n"
                .as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shape = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        @prefix ex: <http://example.com/> .\n\
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
        ex:WO a sh:NodeShape ; sh:targetClass ex:WorkOrder ; tts:key \"WorkOrder\" ;\n\
          sh:property [ sh:path ex:status ; sh:in ( \"open\" \"done\" ) ; sh:maxCount 1 ;\n\
            sh:message \"Open or done\"@en, \"Open of klaar\"@nl, \"Offen\"@de, \"?\" ] .\n";
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/WorkOrder.ttl"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .send_string(shape)
        .unwrap();
    let record = json!({ "status": "nope" });
    let requests = [
        ("api/v1/WorkOrder?dry=true", record.clone()),
        (
            "api/batch?dry=true",
            json!({ "operations": [{ "method": "POST", "dataset": "WorkOrder", "record": record }] }),
        ),
        (
            "api/import?dry=true",
            json!({ "dataset": "WorkOrder", "csv": "status\nnope\n" }),
        ),
        (
            "graphql",
            json!({ "query": "mutation($r: JSON!) { updateWorkOrder(id: \"http://example.com/w1\", record: $r) { id } }",
                    "variables": { "r": record } }),
        ),
    ];
    let messages = ["Open or done", "Open of klaar", "Offen", "\"?\""];
    for (accept, expected) in [
        (None, 0),
        (Some("en"), 0),
        (Some("fr"), 0),
        (Some("nl-BE,en;q=0.5"), 1),
        (Some("de"), 2),
    ] {
        for (path, body) in &requests {
            // The messages came in another order each time.
            for _ in 0..8 {
                let mut request = ureq::post(&format!("{base}/kg/{path}"))
                    .set("Content-Type", "application/json");
                if let Some(accept) = accept {
                    request = request.set("Accept-Language", accept);
                }
                let answer = request.send_string(&body.to_string()).unwrap();
                let answer = answer.into_string().unwrap();
                for (i, message) in messages.iter().enumerate() {
                    assert_eq!(
                        answer.contains(message),
                        i == expected,
                        "{path} in {accept:?}: {answer}"
                    );
                }
            }
        }
    }
}

/// #2212: a delete takes the whole record, also from its other classes and with the geometry that
/// only it had; what it leaves, the dry run tells.
/// A nested blank node without a type or a shape goes with its record, or with its key (#2412).
#[test]
fn a_delete_takes_nested_nodes_without_a_type() {
    let dir = tripletrail_testdir::tempdir("rest-delete-nested");
    let engine = Engine::new_tripletrail();
    let record = |id: &str| {
        format!(
            "ex:{id} a ex:Customer ; ex:name \"{id}\" ;\n\
               ex:address [ a ex:Address ; ex:city \"Delft\" ] ;\n\
               ex:contact [ ex:phone \"015\" ; ex:at [ ex:hour 9 ] ] ; ex:tags ( \"a\" \"b\" ) .\n"
        )
    };
    let ttl = format!(
        "@prefix ex: <http://example.com/> .\n{}{}\
         ex:c3 a ex:Customer ; ex:name \"c3\" ; ex:contact _:both .\n\
         ex:c4 a ex:Customer ; ex:name \"c4\" ; ex:contact _:both .\n\
         _:both ex:phone \"016\" .\n",
        record("c1"),
        record("c2"),
    );
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let count = |pattern: &str| -> usize {
        let r = ureq::get(&format!("{base}/kg/query"))
            .query(
                "query",
                &format!("PREFIX ex: <http://example.com/> SELECT * {{ {pattern} }}"),
            )
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap();
        let v: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        v["results"]["bindings"].as_array().unwrap().len()
    };
    let one = |id: &str| format!("{base}/kg/api/v1/Customer/http%3A%2F%2Fexample.com%2F{id}");
    let dry = |id: &str| format!("{}?dry=true", one(id));

    // A key set to null: its node goes, with the one below it.
    let null = json!({ "contact": null });
    let (status, answer) = send("PATCH", &dry("c1"), Some(&null));
    assert_eq!(status, 200, "{answer}");
    assert!(answer.get("stays").is_none(), "{answer}");
    let (status, answer) = send("PATCH", &one("c1"), Some(&null));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(count("?s ex:phone \"015\""), 1, "only c2's is left");
    assert_eq!(count("?s ex:hour ?h"), 1);

    // The records: nothing of them is left, lists included.
    for id in ["c1", "c2"] {
        let (status, answer) = send("DELETE", &dry(id), None);
        assert_eq!(status, 200, "{answer}");
        assert!(answer.get("stays").is_none(), "{answer}");
        assert_eq!(send("DELETE", &one(id), None).0, 204);
    }
    assert_eq!(count("?s ?p ?o"), 7, "the triples of c3 and c4");

    // A node that another record links to stays, and the dry run says so.
    let (status, answer) = send("PATCH", &dry("c3"), Some(&null));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["stays"], json!({ "nested": 1 }), "{answer}");
    let (status, answer) = send("DELETE", &dry("c3"), None);
    assert_eq!(status, 200, "{answer}");
    let stays = json!({ "classes": [], "values": 0, "nested": 1 });
    assert_eq!(answer["stays"], stays, "{answer}");
    let (status, answer) = send(
        "POST",
        &format!("{base}/kg/api/batch?dry=true"),
        Some(
            &json!({ "operations": [{ "method": "DELETE", "dataset": "Customer", "id": "http://example.com/c3" }] }),
        ),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["results"][0]["stays"], stays, "{answer}");
    assert_eq!(send("DELETE", &one("c3"), None).0, 204);
    assert_eq!(count("?s ex:phone \"016\""), 1);
    assert_eq!(send("DELETE", &one("c4"), None).0, 204);
    assert_eq!(count("?s ?p ?o"), 0);
}

#[test]
fn a_delete_takes_the_whole_record() {
    let dir = tripletrail_testdir::tempdir("rest-delete-whole");
    let engine = Engine::new_tripletrail();
    let wkt = "\"POINT(4.4 50.9)\"^^geo:wktLiteral";
    let mut ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:hall a ex:Space ; rdfs:label \"Hall\" .\n\
         ex:door ex:opensTo ex:r1 .\n"
        .to_owned();
    // r1 has its own geometry, r2 and r3 share one, r4 has a blank one.
    for (room, geometry) in [("r1", "ex:g1"), ("r2", "ex:g2"), ("r3", "ex:g2")] {
        ttl.push_str(&format!(
            "ex:{room} a ex:Space, ex:Room ; rdfs:label \"{room}\" ; geo:hasGeometry {geometry} .\n\
             {geometry} a geo:Geometry ; geo:asWKT {wkt} .\n"
        ));
    }
    ttl.push_str(&format!(
        "ex:r4 a ex:Space, ex:Room ; rdfs:label \"r4\" ; geo:hasGeometry [ a geo:Geometry ; geo:asWKT {wkt} ] .\n\
         ex:k1 a ex:Space, ex:Kitchen ; rdfs:label \"k1\" ; ex:area 12 ; ex:floor 1 .\n"
    ));
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some(TOKEN.to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let api = format!("{base}/kg/api/v1");
    let ask = |query: &str| -> bool {
        let r = ureq::get(&format!("{base}/kg/query"))
            .query(
                "query",
                &format!("PREFIX ex: <http://example.com/> ASK {{ {query} }}"),
            )
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap();
        let v: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        v["boolean"].as_bool().unwrap()
    };
    let one = |class: &str, id: &str| format!("{api}/{class}/http%3A%2F%2Fexample.com%2F{id}");

    // The whole room: its other type, and the geometry that only it had.
    let (status, answer) = send("DELETE", &format!("{}?dry=true", one("Room", "r1")), None);
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["referencedBy"], 1);
    assert!(answer.get("stays").is_none(), "{answer}");
    assert_eq!(send("DELETE", &one("Room", "r1"), None).0, 204);
    assert!(!ask("ex:r1 ?p ?o"));
    assert!(!ask("ex:g1 ?p ?o"));
    assert_eq!(get(&one("Space", "r1")).0, 404);
    // A shared geometry stays until its last record goes; a blank one goes with its record.
    assert_eq!(send("DELETE", &one("Room", "r2"), None).0, 204);
    assert!(!ask("ex:r2 ?p ?o"));
    assert!(ask("ex:g2 a ?c"));
    assert_eq!(send("DELETE", &one("Space", "r3"), None).0, 204);
    assert!(!ask("ex:g2 ?p ?o"));
    assert_eq!(send("DELETE", &one("Room", "r4"), None).0, 204);
    assert!(!ask("?g a <http://www.opengis.net/ont/geosparql#Geometry>"));
    assert!(ask("ex:hall a ex:Space"));

    // A class whose shape shows only the label: the values it does not show stay, and are told.
    let shape = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        @prefix ex: <http://example.com/> .\n\
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
        ex:KitchenShape a sh:NodeShape ; sh:targetClass ex:Kitchen ; tts:key \"Kitchen\" ;\n\
          sh:property [ sh:path rdfs:label ] .\n";
    let saved = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Kitchen.ttl"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .send_string(shape);
    assert!(saved.is_ok(), "{saved:?}");
    let stays = json!({ "classes": [{ "class": "http://example.com/Space", "title": "Space" }], "values": 2 });
    let (status, answer) = send(
        "DELETE",
        &format!("{}?dry=true", one("Kitchen", "k1")),
        None,
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["stays"], stays, "{answer}");
    let (status, answer) = send(
        "POST",
        &format!("{base}/kg/api/batch?dry=true"),
        Some(
            &json!({ "operations": [{ "method": "DELETE", "dataset": "Kitchen", "id": "http://example.com/k1" }] }),
        ),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["results"][0]["stays"], stays, "{answer}");
    assert_eq!(send("DELETE", &one("Kitchen", "k1"), None).0, 204);
    assert!(ask("ex:k1 a ex:Space ; ex:area 12 ; ex:floor 1"));
    assert!(!ask("ex:k1 a ex:Kitchen"));
}

/// What a plain shape says of the resources a key links to holds whether or not the data has
/// any: its nested objects are read and written in the same way (#2411).
#[test]
fn a_plain_shapes_nested_objects_stay_once_the_data_has_them() {
    const SHAPES: &str = "@prefix ex: <http://example.org/> .\n\
        @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        ex:CustomerShape a sh:NodeShape ; sh:targetClass ex:Customer ;\n\
          sh:property [ sh:path ex:address ; sh:node ex:AddressShape ; sh:maxCount 1 ] ,\n\
            [ sh:path ex:billingAddress ; sh:node ex:AddressShape ; sh:maxCount 1 ] .\n\
        ex:AddressShape a sh:NodeShape ;\n\
          sh:property [ sh:path ex:street ; sh:maxCount 1 ] , [ sh:path ex:city ; sh:maxCount 1 ] .\n";
    let first = json!({ "street": "Kerkstraat 1", "city": "Delft" });
    let second = json!({ "street": "Plein 3", "city": "Gent" });
    for own_set in [false, true] {
        // The second customer's address is text, which the shape does not allow.
        for wrong in ["", "ex:c2 a ex:Customer ; ex:address \"Delft\" .\n"] {
            let what = format!("own set: {own_set}, {wrong}");
            let dir = tripletrail_testdir::tempdir("rest-nested-plain");
            let engine = Engine::new_tripletrail();
            let data = format!(
                "@prefix ex: <http://example.org/> .\n{wrong}\
                 ex:c1 a ex:Customer ; ex:name \"Jansen\" ;\n\
                   ex:address [ ex:street \"Kerkstraat 1\" ; ex:city \"Delft\" ] .\n"
            );
            engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
            if !own_set {
                let shapes = SHAPES.replacen(
                    "ex:CustomerShape",
                    "GRAPH <urn:shapes> { ex:CustomerShape",
                    1,
                );
                engine
                    .load(RdfFormat::TriG, format!("{shapes} }}").as_bytes())
                    .unwrap();
            }
            let server = Server::bind(
                "127.0.0.1:0",
                vec![("kg".to_owned(), engine)],
                Options {
                    threads: 4,
                    admin_token: Some(TOKEN.to_owned()),
                    location: Some(dir.join("data")),
                    ..Options::default()
                },
            )
            .unwrap();
            let base = format!("http://{}", server.address());
            server.spawn();
            if own_set {
                ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Customer.ttl"))
                    .set("Authorization", &format!("Bearer {TOKEN}"))
                    .send_string(SHAPES)
                    .unwrap();
            }
            let record = format!("{base}/kg/api/v1/Customer/http%3A%2F%2Fexample.org%2Fc1");
            let nested = |key: &str| {
                let mut object = get(&format!("{record}?f=json")).2[key].clone();
                if let Some(o) = object.as_object_mut() {
                    o.remove("id");
                }
                object
            };
            assert_eq!(nested("address"), first, "{what}");
            for key in ["address", "billingAddress", "billingAddress"] {
                let (status, _, made) = write("PATCH", &record, &json!({ key: second }));
                assert_eq!(status, 200, "{what}: {made}");
                assert_eq!(nested(key), second, "{what}: {key}");
            }
            let query = "{ customers { edges { node { address { street city } } } } }";
            let (status, _, graphql) = write(
                "POST",
                &format!("{base}/kg/graphql"),
                &json!({ "query": query }),
            );
            assert_eq!(status, 200, "{what}: {graphql}");
            let edges = graphql["data"]["customers"]["edges"].as_array().unwrap();
            let has = |e: &Value| e["node"]["address"] == second;
            assert!(edges.iter().any(has), "{what}: {graphql}");
            // The Records form reads its keys here.
            let classes = get(&format!("{base}/kg/search/classes")).2;
            let class = &classes["classes"][0];
            let properties = class["properties"].as_array().unwrap();
            for key in ["address", "billingAddress"] {
                let of = properties.iter().find(|p| p["key"] == key).unwrap();
                assert_eq!(of["kind"], "object", "{what}: {of}");
            }
        }
    }
}
