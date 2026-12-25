//! Every format an answer can have writes language tags as `en-GB` (#2073), also those of a
//! directional string and inside a triple term, and reads back as the same terms.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const DATA: &str = r#"
@prefix ex: <http://example.org/> .
ex:a ex:label "colour"@en-GB , "x"@zh-Hant-TW , "taal"@nl , "plain" ; ex:n 1 .
"#;
/// What some formats have no form for.
const DIRECTIONAL: &str = "@prefix ex: <http://example.org/> . ex:b ex:label \"r\"@ar-EG--rtl .";
const NESTED: &str =
    "@prefix ex: <http://example.org/> . ex:c ex:says <<( ex:a ex:label \"in\"@fr-BE )>> .";

fn start(data: &[&str]) -> String {
    let engine = Engine::new_tripletrail();
    for text in data {
        engine.load(RdfFormat::Turtle, text.as_bytes()).unwrap();
    }
    let datasets = vec![
        ("kg".to_owned(), engine),
        ("back".to_owned(), Engine::new_tripletrail()),
    ];
    let server = Server::bind("127.0.0.1:0", datasets, Options::default()).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn get(base: &str, path: &str, query: Option<&str>, accept: &str) -> Vec<u8> {
    let mut request = ureq::get(&format!("{base}{path}")).set("Accept", accept);
    if let Some(query) = query {
        request = request.query("query", query);
    }
    let response = request.call().unwrap_or_else(|e| panic!("{accept}: {e}"));
    let mut body = Vec::new();
    std::io::Read::read_to_end(&mut response.into_reader(), &mut body).unwrap();
    body
}

fn has(body: &[u8], text: &str) -> bool {
    body.windows(text.len()).any(|w| w == text.as_bytes())
}

fn check(data: &[&str], tags: &[&str], formats: &[&str]) {
    let base = start(data);
    let sorted = |path: &str| {
        let text = String::from_utf8(get(&base, path, None, "application/n-triples")).unwrap();
        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        lines.sort();
        lines
    };
    let expected = sorted("/kg/data?default");
    for format in formats {
        let query = "CONSTRUCT { ?s ?p ?o } WHERE { ?s ?p ?o }";
        // The formats of quads are for the whole dataset.
        let quads = ["application/n-quads", "application/trig"].contains(format);
        let (path, bodies) = if quads {
            ("/back/data", vec![get(&base, "/kg/data", None, format)])
        } else {
            let whole = get(&base, "/kg/data?default", None, format);
            let made = get(&base, "/kg/query", Some(query), format);
            ("/back/data?default", vec![whole, made])
        };
        for body in bodies {
            for tag in tags {
                assert!(
                    has(&body, tag),
                    "{tag} in {format}: {}",
                    String::from_utf8_lossy(&body)
                );
                assert!(!has(&body, &tag.to_ascii_lowercase()), "{format}");
            }
            let put = ureq::put(&format!("{base}{path}"))
                .set("Content-Type", format)
                .send_bytes(&body);
            put.unwrap_or_else(|e| panic!("{format}: {e}"));
            assert_eq!(sorted("/back/data?default"), expected, "{format}");
        }
    }
}

#[test]
fn graphs_are_written_with_the_tags_of_rfc_5646() {
    check(
        &[DATA],
        &["en-GB", "zh-Hant-TW"],
        &[
            "text/turtle",
            "application/n-triples",
            "application/n-quads",
            "application/trig",
            "application/rdf+xml",
            "application/ld+json",
            "application/rdf+json",
            "application/trix+xml",
            "application/rdf+thrift",
            "application/rdf+protobuf",
        ],
    );
    check(
        &[DATA, DIRECTIONAL, NESTED],
        &["en-GB", "ar-EG", "fr-BE"],
        &[
            "text/turtle",
            "application/n-triples",
            "application/n-quads",
            "application/trig",
            "application/rdf+xml",
            "application/rdf+thrift",
            "application/rdf+protobuf",
        ],
    );
}

#[test]
fn results_are_written_with_the_tags_of_rfc_5646() {
    let base = start(&[DATA, DIRECTIONAL, NESTED]);
    for (query, tags) in [
        (
            "SELECT ?o { ?s ?p ?o }",
            &["en-GB", "zh-Hant-TW", "ar-EG", "fr-BE"][..],
        ),
        // Not from the ids of the store.
        ("SELECT (STRLANG('a', 'en-gb') AS ?o) {}", &["en-GB"]),
    ] {
        for format in [
            "application/sparql-results+json",
            "application/sparql-results+xml",
            "text/tab-separated-values",
            "application/sparql-results+thrift",
            "application/sparql-results+protobuf",
        ] {
            let body = get(&base, "/kg/query", Some(query), format);
            for tag in tags {
                assert!(
                    has(&body, tag),
                    "{tag} in {format}: {}",
                    String::from_utf8_lossy(&body)
                );
                assert!(!has(&body, &tag.to_ascii_lowercase()), "{format}");
            }
        }
    }
}
