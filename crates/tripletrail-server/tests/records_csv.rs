//! A search's CSV imported again (#2419): a file that was not changed leaves the data as it
//! was, and the report has every value that a changed one would delete.

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const DATA: &str = r##"
@prefix ex: <http://example.com/> .
@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:c1 a ex:Contract ; rdfs:label "Roads"@en, "Wegen"@nl ; ex:code "C1", "C1-old" ;
  ex:road "N100", "N101", "N102", "N103", "N104", "N105", "N106", "N107", "N108", "N109", "N110", "N111" ;
  ex:phone "+32 2 111", "+32 2 222" ; ex:price 1.50, 20 ; ex:signed true ;
  ex:alias "Noord|Zuid"@nl, "Nord"@fr ; ex:partner ex:p1, ex:p2 .
ex:c2 a ex:Contract ; rdfs:label "Bridges"@en ; ex:code "=C2" ;
  ex:road "N100", "N101", "N102", "a, \"quoted\"\nroad" .
ex:c3 a ex:Contract ; ex:code "C3" ; ex:road "N200" .
"##;

/// The dataset's own shapes: a contract has one code, which `ex:c1` breaks.
const SHAPES: &str = r##"
@prefix ex: <http://example.com/> .
@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:ContractShape a sh:NodeShape ; sh:targetClass ex:Contract ; <http://w3id.org/tripletrail/shapes#key> "Contract" ;
  sh:property [ sh:path rdfs:label ; sh:datatype rdf:langString ] ;
  sh:property [ sh:path ex:code ; sh:maxCount 1 ; sh:datatype xsd:string ] ;
  sh:property [ sh:path ex:road ; sh:datatype xsd:string ] ;
  sh:property [ sh:path ex:phone ; sh:datatype xsd:string ] ;
  sh:property [ sh:path ex:price ; sh:datatype xsd:decimal ] ;
  sh:property [ sh:path ex:alias ; sh:datatype rdf:langString ] ;
  sh:property [ sh:path ex:signed ; sh:maxCount 1 ; sh:datatype xsd:boolean ] ;
  sh:property [ sh:path ex:partner ; sh:nodeKind sh:IRI ] .
"##;

const TOKEN: &str = "secret";

const KEYS: [&str; 7] = [
    "code", "road", "phone", "price", "alias", "signed", "partner",
];

fn start() -> (tripletrail_testdir::TestDir, String) {
    let dir = tripletrail_testdir::tempdir("records-csv");
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let options = Options {
        threads: 4,
        admin_token: Some(TOKEN.to_owned()),
        location: Some(dir.join("data")),
        ..Options::default()
    };
    let server = Server::bind("127.0.0.1:0", vec![("kg".to_owned(), engine)], options).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Contract.ttl"))
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .set("Content-Type", "text/turtle")
        .send_string(SHAPES)
        .unwrap();
    (dir, base)
}

fn results(base: &str, model: &Value, format: &str) -> String {
    ureq::get(&format!("{base}/kg/search/results"))
        .query("m", &model.to_string())
        .query("f", format)
        .call()
        .unwrap()
        .into_string()
        .unwrap()
}

/// Every triple of the dataset, sorted.
fn triples(base: &str) -> Vec<String> {
    let all = ureq::get(&format!("{base}/kg/data?default"))
        .set("Accept", "application/n-triples")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    // The shapes' blank nodes get other names in each answer.
    let mut lines: Vec<String> = all
        .lines()
        .filter(|l| l.starts_with("<http://example.com/c"))
        .map(str::to_owned)
        .collect();
    lines.sort_unstable();
    lines
}

fn import(base: &str, csv: &str, columns: &Value, dry: bool) -> Value {
    let body = json!({ "dataset": "Contract", "csv": csv, "columns": columns });
    let url = format!("{base}/kg/api/import?dry={dry}");
    match ureq::post(&url)
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .set("Content-Type", "application/json")
        .send_string(&body.to_string())
    {
        Ok(r) => serde_json::from_str(&r.into_string().unwrap()).unwrap(),
        Err(ureq::Error::Status(code, r)) => panic!("{code}: {}", r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn a_downloaded_csv_imported_again_changes_nothing() {
    let (_dir, base) = start();
    let before = triples(&base);
    let columns = json!({ "iri": "id" });
    for conditions in [
        json!([]),
        json!([{ "key": "road", "op": "is", "value": "N101" }]),
        json!([{ "key": "code", "op": "is", "value": "C1-old" }]),
        json!([{ "key": "road", "op": "starts", "value": "N10" }, { "key": "price", "op": "gt", "value": "2" }]),
    ] {
        let model = json!({ "class": "Contract", "where": conditions, "show": KEYS });
        let csv = results(&base, &model, "csv");
        assert!(csv.contains("N109 | N110 | N111"), "{csv}");
        for dry in [true, false] {
            let report = import(&base, &csv, &columns, dry);
            assert_eq!(report["written"], !dry, "{report}");
            for row in report["rows"].as_array().unwrap() {
                assert_eq!(row["before"], json!({}), "{conditions}: {row}");
            }
            assert_eq!(triples(&base), before, "{conditions}\n{csv}");
        }
    }
    // The condition's property alone, not among the shown ones, has all its values too.
    let model =
        json!({ "class": "Contract", "where": [{ "key": "road", "op": "is", "value": "N101" }] });
    let csv = results(&base, &model, "csv");
    assert!(csv.contains("N100 | N101 | N102 | N103"), "{csv}");
}

#[test]
fn the_report_has_every_value_that_goes() {
    let (_dir, base) = start();
    let columns = json!({ "iri": "id" });
    // A file from before, with ten of the twelve roads.
    let ten = (0..10)
        .map(|i| format!("N10{i}"))
        .collect::<Vec<_>>()
        .join(" | ");
    let csv =
        format!("iri,code,road\nhttp://example.com/c1,C9,{ten}\nhttp://example.com/c3,,N200\n");
    let report = import(&base, &csv, &columns, true);
    let was = &report["rows"][0]["before"];
    assert_eq!(was["road"].as_array().unwrap().len(), 12, "{report}");
    assert_eq!(was["code"], json!(["C1", "C1-old"]), "{report}");
    assert_eq!(report["rows"][1]["before"], json!({}), "{report}");

    // One value of a list changed: the others stay, also those a spreadsheet would run.
    let csv =
        "iri,phone,partner\nhttp://example.com/c1,'+32 2 111 | +32 2 333,http://example.com/p1\n";
    let report = import(&base, csv, &columns, false);
    assert_eq!(
        report["rows"][0]["before"]["partner"],
        json!([{ "iri": "http://example.com/p1" }, { "iri": "http://example.com/p2" }]),
        "{report}"
    );
    let now = triples(&base).join("\n");
    assert!(
        now.contains("\"+32 2 111\"") && now.contains("\"+32 2 333\""),
        "{now}"
    );
    assert!(
        !now.contains("\"+32 2 222\"") && !now.contains("'+32"),
        "{now}"
    );

    // A column of one language leaves the texts of the others.
    let csv = "iri,Dutch,French\nhttp://example.com/c1,Wegenwerken,\n";
    let columns = json!({ "iri": "id", "Dutch": "label@nl", "French": "label@fr" });
    import(&base, csv, &columns, false);
    let now = triples(&base).join("\n");
    assert!(
        now.contains("\"Wegenwerken\"@nl") && now.contains("\"Roads\"@en"),
        "{now}"
    );
    assert!(!now.contains("\"Wegen\"@nl"), "{now}");
}

#[test]
fn the_rows_say_when_a_cell_has_not_all_values() {
    let (_dir, base) = start();
    let model = json!({ "class": "Contract", "where": [{ "key": "road", "op": "is", "value": "N101" }],
        "show": ["code", "road"] });
    let answer: Value = serde_json::from_str(&results(&base, &model, "json")).unwrap();
    let rows = answer["rows"].as_array().unwrap();
    let row = |c: &str| {
        let iri = format!("http://example.com/{c}");
        rows.iter().find(|r| r["iri"] == iri.as_str()).unwrap()
    };
    // The condition chooses the records, not which of their values to show.
    assert_eq!(row("c1")["values"]["road"].as_array().unwrap().len(), 10);
    assert_eq!(row("c1")["moreValues"], json!({ "road": 2, "code": 1 }));
    assert_eq!(row("c2")["values"]["road"].as_array().unwrap().len(), 4);
    assert_eq!(row("c2").get("moreValues"), None);

    // A condition's property that is not a shown one shows a value that meets it.
    let model = json!({ "class": "Contract", "where": model["where"] });
    let answer: Value = serde_json::from_str(&results(&base, &model, "json")).unwrap();
    let rows = answer["rows"].as_array().unwrap();
    let c2 = (rows.iter())
        .find(|r| r["iri"] == "http://example.com/c2")
        .unwrap();
    assert_eq!(c2["values"]["road"], "N101");
    assert_eq!(c2["moreValues"], json!({ "road": 3 }));
}

/// #2647: a file without a column for any key would be as many empty records as it has rows.
#[test]
fn a_file_without_a_column_for_a_key_is_refused() {
    let (_dir, base) = start();
    let before = triples(&base);
    let import = |csv: &str, columns: Value, dry: bool| {
        let body = json!({ "dataset": "Contract", "csv": csv, "columns": columns });
        let answer = ureq::post(&format!("{base}/kg/api/import?dry={dry}"))
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .set("Content-Type", "application/json")
            .send_string(&body.to_string());
        let r = match answer {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("{e}"),
        };
        (r.status(), r.into_string().unwrap())
    };
    for dry in [true, false] {
        let (status, body) = import("nope\nx\ny\n", json!({}), dry);
        assert_eq!(status, 400, "{body}");
        assert!(body.contains("nothing to import"), "{body}");
        assert!(!body.contains("tabs"), "{body}");
        let (status, body) = import("code\nC9\n", json!({ "code": null }), dry);
        assert_eq!(status, 400, "{body}");
        let (status, body) = import("id\tcode\nhttp://example.com/c9\tC9\n", json!({}), dry);
        assert_eq!(status, 400, "{body}");
        assert!(body.contains("separated by tabs"), "{body}");
    }
    assert_eq!(triples(&base), before);
    // One column with a key is enough, and so is the id.
    for csv in ["nope,code\nx,C9\n", "id\nhttp://example.com/c9\n"] {
        let (status, body) = import(csv, json!({}), false);
        assert_eq!(status, 200, "{body}");
    }
    assert_ne!(triples(&base), before);
}
