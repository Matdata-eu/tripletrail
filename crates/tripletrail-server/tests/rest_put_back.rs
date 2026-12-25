//! A record read from the REST API and written back stays as it was, with what the record does
//! not show (#2002).

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const PREFIXES: &str = "@prefix ex: <http://example.com/> .\n\
    @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
    @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
    @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n";

struct Kg {
    base: String,
}

impl Kg {
    fn of(data: &str) -> Kg {
        let engine = Engine::new_tripletrail();
        let data = format!("{PREFIXES}{data}");
        engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
        Kg::on(engine)
    }

    fn on(engine: Engine) -> Kg {
        let options = Options {
            threads: 4,
            ..Options::default()
        };
        let server = Server::bind("127.0.0.1:0", vec![("kg".to_owned(), engine)], options).unwrap();
        let base = format!("http://{}/kg", server.address());
        server.spawn();
        Kg { base }
    }

    fn record(&self, class: &str, iri: &str) -> String {
        let iri = iri
            .replace(':', "%3A")
            .replace('/', "%2F")
            .replace('#', "%23");
        format!("{}/api/v1/{class}/{iri}", self.base)
    }

    fn send(&self, method: &str, url: &str, body: Option<&Value>) -> (u16, Value) {
        let request = ureq::request(method, url).set("Content-Type", "application/json");
        let r = match body {
            Some(body) => request.send_string(&body.to_string()),
            None => request.call(),
        };
        let r = match r {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("{e}"),
        };
        let code = r.status();
        let text = r.into_string().unwrap();
        (
            code,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    /// Every quad, sorted. The store names its blank nodes the same as long as they are.
    fn quads(&self) -> Vec<String> {
        let text = ureq::get(&format!("{}/data", self.base))
            .set("Accept", "application/n-quads")
            .call()
            .unwrap()
            .into_string()
            .unwrap();
        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        lines.sort();
        lines
    }

    fn holds(&self, part: &str) -> bool {
        self.quads().iter().any(|q| q.contains(part))
    }

    /// Reads a record and writes it back, each way there is; nothing may change.
    fn put_back(&self, class: &str, iri: &str) {
        let url = self.record(class, iri);
        let before = self.quads();
        for f in ["json", "jsonld"] {
            let (code, read) = self.send("GET", &format!("{url}?f={f}"), None);
            assert_eq!(code, 200, "{read}");
            let (code, dry) = self.send("PUT", &format!("{url}?dry=true"), Some(&read));
            assert_eq!(code, 200, "{dry}");
            let (code, out) = self.send("PUT", &url, Some(&read));
            assert_eq!(code, 200, "{out}");
            assert_eq!(self.quads(), before, "{f}: {read}");
            let batch = json!({ "operations": [
                { "method": "PUT", "dataset": class, "id": iri, "record": read },
            ] });
            let (code, out) = self.send("POST", &format!("{}/api/batch", self.base), Some(&batch));
            assert_eq!((code, &out["written"]), (200, &json!(true)), "{out}");
            assert_eq!(self.quads(), before, "{f}, in a batch: {read}");
        }
    }
}

const BUILDING: &str = "ex:b1 a ex:Building ; rdfs:label \"HQ\" ;\n\
    geo:hasGeometry [ geo:asWKT \"POINT(4 50)\"^^geo:wktLiteral ] ; ex:addr [ ex:city \"Gent\" ] .\n";
const NESTED: &str = "ex:t a ex:T ; ex:nested [ a ex:N ; ex:v 1 ;\n\
    ex:deep [ a ex:N ; ex:v 2 ; ex:deep [ a ex:N ; ex:v 3 ] ] ] .\n";

#[test]
fn a_record_written_back_keeps_what_it_does_not_show() {
    let kg = Kg::of(BUILDING);
    let b1 = "http://example.com/b1";
    let url = kg.record("Building", b1);
    let (_, read) = kg.send("GET", &format!("{url}?f=json"), None);
    assert!(read.get("hasGeometry").is_none(), "{read}");
    kg.put_back("Building", b1);

    // What the record shows is written, and what it leaves out removed, beside it.
    let (code, out) = kg.send("PUT", &url, Some(&json!({ "label": "Head office" })));
    assert_eq!(code, 200, "{out}");
    let (code, _) = kg.send("PUT", &url, Some(&json!({})));
    assert_eq!(code, 200);
    assert!(!kg.holds("rdf-schema#label"));
    assert!(kg.holds("POINT(4 50)") && kg.holds("b1> <http://example.com/addr> _:"));
    assert!(kg.holds("b1> <http://www.opengis.net/ont/geosparql#hasGeometry> _:"));
    // A PATCH that names the key takes them.
    let (code, out) = kg.send("PATCH", &url, Some(&json!({ "addr": null })));
    assert_eq!(code, 200, "{out}");
    assert!(!kg.holds("b1> <http://example.com/addr>"));
}

/// The third level of nested objects is in no record: it stays when its object does, and a PUT
/// that would take it is refused.
#[test]
fn an_object_with_hidden_data_stays_or_the_write_is_refused() {
    let kg = Kg::of(NESTED);
    let t = "http://example.com/t";
    kg.put_back("T", t);

    let url = kg.record("T", t);
    let before = kg.quads();
    let (_, read) = kg.send("GET", &format!("{url}?f=json"), None);
    let mut edited = read.clone();
    let nested = match &mut edited["nested"] {
        Value::Array(nested) => &mut nested[0],
        one => one,
    };
    assert!(nested["deep"].to_string().contains('2'), "{read}");
    nested["v"] = json!(9);
    let without = json!({ "id": t });
    for body in [&edited, &without] {
        for query in ["?dry=true", ""] {
            let (code, out) = kg.send("PUT", &format!("{url}{query}"), Some(body));
            assert_eq!(code, 422, "{out}");
            assert_eq!(out["errors"][0]["key"], "nested", "{out}");
        }
    }
    assert_eq!(kg.quads(), before);
    // PATCH replaces the object as a whole.
    let (code, out) = kg.send(
        "PATCH",
        &url,
        Some(&json!({ "nested": edited["nested"].clone() })),
    );
    assert_eq!(code, 200, "{out}");
    assert!(kg.holds("\"9\"") && !kg.holds("\"3\""));
}

#[test]
fn every_station_of_the_guide_is_as_it_was() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/guide/data/network.ttl"
    );
    let engine = Engine::new_tripletrail();
    engine
        .load(RdfFormat::Turtle, &*std::fs::read(path).unwrap())
        .unwrap();
    let kg = Kg::on(engine);
    let (_, page) = kg.send("GET", &format!("{}/api/v1/Station?f=json", kg.base), None);
    let stations = page["records"].as_array().unwrap();
    assert!(stations.len() >= 10, "{page}");
    for station in stations {
        kg.put_back("Station", station["id"].as_str().unwrap());
    }
}

/// Values that a record's JSON gives in another form (`1.50` as `1.5`) keep their own, and
/// values in several graphs stay where they are.
#[test]
fn values_keep_their_form_and_their_graph() {
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine
        .load(
            RdfFormat::TriG,
            format!(
                "{PREFIXES}ex:g {{ ex:p a ex:Pole ; ex:height 1.50 ; ex:tag \"b\", \"a\"@en, \"c\"@fr }}\n\
                 ex:h {{ ex:p ex:height 1.50 ; ex:code \"07\"^^xsd:integer ; ex:at [ ex:km 3 ] }}\n\
                 ex:h {{ ex:p ex:size 12, 12.0, 3.25 ; ex:on true, \"1\"^^xsd:boolean }}\n"
            )
            .as_bytes(),
        )
        .unwrap();
    let kg = Kg::on(engine);
    let p = "http://example.com/p";
    kg.put_back("Pole", p);
    // One value changes: the others stay.
    let url = kg.record("Pole", p);
    let (_, mut read) = kg.send("GET", &format!("{url}?f=json"), None);
    read["code"] = if read["code"].is_array() {
        json!([8])
    } else {
        json!(8)
    };
    let before = kg.quads();
    let (code, out) = kg.send("PUT", &url, Some(&read));
    assert_eq!(code, 200, "{out}");
    let after = kg.quads();
    let gone: Vec<&String> = before.iter().filter(|q| !after.contains(q)).collect();
    let new: Vec<&String> = after.iter().filter(|q| !before.contains(q)).collect();
    assert_eq!((gone.len(), new.len()), (1, 1), "{gone:?} {new:?}");
    assert!(gone[0].contains("\"07\"") && new[0].contains("\"8\""));
}

/// The same through the OGC API, whose PUT replaces a feature's properties.
#[test]
fn a_feature_written_back_keeps_what_it_does_not_show() {
    let kg = Kg::of(
        "ex:b1 a ex:Building ; rdfs:label \"HQ\" ; ex:near [ ex:km 3 ] ;\n\
         geo:hasGeometry [ geo:asWKT \"POINT(4 50)\"^^geo:wktLiteral ] .\n",
    );
    let items = format!("{}/ogc/collections/Building/items", kg.base);
    let url = format!("{items}/http%3A%2F%2Fexample.com%2Fb1");
    let (code, mut feature) = kg.send("GET", &url, None);
    assert_eq!(code, 200, "{feature}");
    let before = kg.quads();
    let (code, out) = kg.send("PUT", &url, Some(&feature));
    assert!(code < 300, "{code} {out}");
    assert_eq!(kg.quads(), before);
    let shown = feature["properties"].as_object_mut().unwrap();
    assert!(shown.remove("label").is_some(), "{shown:?}");
    let (code, out) = kg.send("PUT", &url, Some(&feature));
    assert!(code < 300, "{code} {out}");
    assert!(!kg.holds("rdf-schema#label"));
    assert!(kg.holds("POINT(4 50)"));
    assert!(kg.holds("b1> <http://example.com/near> _:"));
}

/// #2006: a JSON number is written as its digits say, not as the nearest double, and read so.
#[test]
fn numbers_keep_their_digits() {
    let kg = Kg::of(
        "ex:n a ex:N ; ex:dec 1.5 ; ex:big 5 ; ex:dbl 1.5e0 .\n\
         ex:m a ex:N ; ex:dec 2.5 ; ex:big 6 ; ex:dbl 2.5e0 .\n",
    );
    let url = kg.record("N", "http://example.com/n");
    let raw = |method: &str, url: &str, body: &str| -> (u16, String) {
        let r = ureq::request(method, url).set("Content-Type", "application/json");
        match if body.is_empty() {
            r.call()
        } else {
            r.send_string(body)
        } {
            Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };
    for (key, sent, stored, read) in [
        ("dec", "0.0000001", "0.0000001", "0.0000001"),
        ("dec", "1e-7", "0.0000001", "0.0000001"),
        ("dec", "1.5e1", "15", "15"),
        ("dec", "1.50", "1.50", "1.5"),
        (
            "dec",
            "0.12345678901234567891",
            "0.12345678901234567891",
            "0.12345678901234567891",
        ),
        (
            "dec",
            "12345678901234567.89",
            "12345678901234567.89",
            "12345678901234567.89",
        ),
        (
            "big",
            "123456789012345678901234567890",
            "123456789012345678901234567890",
            "123456789012345678901234567890",
        ),
        ("big", "1.0", "1", "1"),
        ("big", "1e2", "100", "100"),
        ("big", "101.0", "101", "101"),
        ("dbl", "0.5", "0.5", "0.5"),
        ("dbl", "3", "3", "3"),
    ] {
        let (code, out) = raw("PATCH", &url, &format!("{{\"{key}\":{sent}}}"));
        assert_eq!(code, 200, "{sent}: {out}");
        let line = format!("n> <http://example.com/{key}> \"{stored}\"^^");
        assert!(kg.holds(&line), "{sent}: {:?}", kg.quads());
        let (_, out) = raw("GET", &format!("{url}?f=json"), "");
        assert!(out.contains(&format!("\"{key}\":{read},")), "{sent}: {out}");
        kg.put_back("N", "http://example.com/n");
    }
    for (key, sent) in [("big", "1.5"), ("dec", "1e999999999"), ("dbl", "1e999")] {
        let (code, out) = raw("PATCH", &url, &format!("{{\"{key}\":{sent}}}"));
        assert_eq!(code, 422, "{sent}: {out}");
    }

    // A client that reads numbers as doubles sends one back rounded: the value stays.
    let exact = "0.12345678901234567891";
    let (code, _) = raw("PATCH", &url, &format!("{{\"dec\":{exact}}}"));
    assert_eq!(code, 200);
    let (code, _) = raw("PATCH", &url, "{\"dec\":0.12345678901234568}");
    assert_eq!(code, 200);
    assert!(kg.holds(exact));
    let (code, _) = raw("PATCH", &url, "{\"dec\":0.12345678901234567892}");
    assert_eq!(code, 200);
    assert!(kg.holds("0.12345678901234567892"));

    // GraphQL mutations write the same records.
    for query in [
        json!({ "query": "mutation { updateN(id: \"http://example.com/n\", record: { dec: 0.98765432109876543210 }) { dec } }" }),
        serde_json::from_str(
            "{\"query\":\"mutation($r: JSON!) { updateN(id: \\\"http://example.com/n\\\", record: $r) { dec } }\",\"variables\":{\"r\":{\"dec\":0.98765432109876543211}}}",
        )
        .unwrap(),
    ] {
        let (code, out) = raw("POST", &format!("{}/graphql", kg.base), &query.to_string());
        assert_eq!(code, 200, "{out}");
        assert!(out.contains("0.9876543210987654321"), "{out}");
    }
    assert!(kg.holds("\"0.98765432109876543211\""), "{:?}", kg.quads());
}
