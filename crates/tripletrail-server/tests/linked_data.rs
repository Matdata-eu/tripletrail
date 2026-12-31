//! Linked Data publishing (#141): dataset IRIs dereference with content negotiation, as in the
//! W3C "Best Practice Recipes for Publishing RDF Vocabularies" (recipes 3 and 5).

use std::path::PathBuf;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const DATA: &str = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix op: <https://data.example.org/op/> .
@prefix ex: <http://example.com/> .
op:BE1 a ex:OperationalPoint ; rdfs:label "Brussel-Zuid" ;
    ex:position [ ex:km 12.5 ; ex:line ex:L50 ] .
<https://data.example.org/op/v1.ttl> rdfs:label "a resource whose IRI ends in .ttl" .
<https://data.example.org/vocab> a owl:Ontology ; rdfs:label "Rail vocabulary" .
<https://data.example.org/vocab#Track> a owl:Class ; rdfs:label "Track" .
<https://data.example.org/vocab#length> a owl:DatatypeProperty .
"#;

fn start(see_other: bool) -> String {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    serve(engine, see_other, None)
}

fn serve(engine: Engine, see_other: bool, auth_config: Option<PathBuf>) -> String {
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            base_iris: vec![("https://data.example.org/".to_owned(), "kg".to_owned())],
            see_other,
            auth_config,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// A request to `base` as if it came through a proxy for `https://data.example.org`.
fn get(base: &str, path: &str, accept: Option<&str>) -> ureq::Response {
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    let mut r = agent
        .get(&format!("{base}{path}"))
        .set("X-Forwarded-Host", "data.example.org")
        .set("X-Forwarded-Proto", "https");
    if let Some(a) = accept {
        r = r.set("Accept", a);
    }
    match r.call() {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn resources_dereference_in_the_format_asked_for() {
    let base = start(false);
    let r = get(&base, "/op/BE1", Some("text/turtle"));
    assert_eq!(r.status(), 200);
    assert_eq!(r.content_type(), "text/turtle");
    assert_eq!(r.header("Vary"), Some("Accept"));
    let link = r.header("Link").unwrap().to_owned();
    assert!(
        link.contains("<https://data.example.org/op/BE1.jsonld>; rel=\"alternate\"; type=\"application/ld+json\""),
        "{link}"
    );
    let ttl = r.into_string().unwrap();
    // The blank node of the position comes with it (concise bounded description).
    assert!(
        ttl.contains("Brussel-Zuid") && ttl.contains("12.5"),
        "{ttl}"
    );

    // Suffixes and ?format= pick the format too, whatever Accept says.
    let r = get(&base, "/op/BE1.nt", Some("text/html"));
    assert_eq!(r.content_type(), "application/n-triples");
    assert_eq!(r.into_string().unwrap().lines().count(), 5);
    let r = get(&base, "/op/BE1?format=jsonld", None);
    assert_eq!(r.content_type(), "application/ld+json");
    let r = get(&base, "/op/BE1", Some("application/rdf+xml"));
    assert_eq!(r.content_type(), "application/rdf+xml");
    // No Accept: Turtle. A browser: a page.
    assert_eq!(get(&base, "/op/BE1", None).content_type(), "text/turtle");
    let r = get(
        &base,
        "/op/BE1",
        Some("text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"),
    );
    assert_eq!(r.content_type(), "text/html");
    let page = r.into_string().unwrap();
    assert!(
        page.contains("Brussel-Zuid") && page.contains("BE1.ttl"),
        "{page}"
    );
    // Unknown resources and formats.
    assert_eq!(get(&base, "/op/BE2", None).status(), 404);
    assert_eq!(get(&base, "/op/BE1", Some("image/png")).status(), 406);
    // An IRI that itself ends in .ttl is that resource, not a document of /op/v1.
    let r = get(&base, "/op/v1.ttl", Some("application/n-triples"));
    assert_eq!(r.status(), 200);
    assert!(r.into_string().unwrap().contains("ends in .ttl"));
    // The server's own paths still answer as before.
    assert_eq!(get(&base, "/$/ping", None).status(), 200);
}

#[test]
fn etags_answer_not_modified_until_the_data_changes() {
    let base = start(false);
    let r = get(&base, "/op/BE1", Some("text/turtle"));
    let etag = r.header("ETag").unwrap().to_owned();
    let agent = ureq::AgentBuilder::new().build();
    let again = |tag: &str| match agent
        .get(&format!("{base}/op/BE1"))
        .set("X-Forwarded-Host", "data.example.org")
        .set("X-Forwarded-Proto", "https")
        .set("Accept", "text/turtle")
        .set("If-None-Match", tag)
        .call()
    {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(e) => panic!("{e}"),
    };
    assert_eq!(again(&etag), 304);
    // Another format has another tag.
    let json = get(&base, "/op/BE1", Some("application/ld+json"));
    assert_ne!(json.header("ETag").unwrap(), etag);
    // A write changes it.
    ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string("INSERT DATA { <https://data.example.org/op/BE1> <http://example.com/x> 1 }")
        .unwrap();
    assert_eq!(again(&etag), 200);
}

#[test]
fn recipe_3_hash_namespace_is_one_document() {
    let base = start(false);
    let r = get(&base, "/vocab", Some("application/rdf+xml"));
    assert_eq!(r.status(), 200);
    assert_eq!(r.content_type(), "application/rdf+xml");
    let xml = r.into_string().unwrap();
    for term in ["Rail vocabulary", "vocab#Track", "vocab#length"] {
        assert!(xml.contains(term), "{term}: {xml}");
    }
    let ttl = get(&base, "/vocab", Some("text/turtle"))
        .into_string()
        .unwrap();
    // Turtle names the namespaces it uses with prefixes.
    assert!(ttl.contains("#> .") && ttl.contains("vocab:Track"), "{ttl}");
}

#[test]
fn recipe_5_slash_namespace_redirects_with_303() {
    let base = start(true);
    let r = get(&base, "/op/BE1", Some("application/rdf+xml"));
    assert_eq!(r.status(), 303);
    assert_eq!(
        r.header("Location"),
        Some("https://data.example.org/op/BE1.rdf")
    );
    assert_eq!(r.header("Vary"), Some("Accept"));
    let r = get(&base, "/op/BE1", Some("text/html"));
    assert_eq!(
        r.header("Location"),
        Some("https://data.example.org/op/BE1.html")
    );
    // The documents themselves answer 200.
    let r = get(&base, "/op/BE1.rdf", None);
    assert_eq!(r.status(), 200);
    assert_eq!(r.content_type(), "application/rdf+xml");
}

#[test]
fn any_iri_can_be_described_by_query() {
    let base = start(false);
    let r = ureq::get(&format!("{base}/kg/describe"))
        .query("iri", "https://data.example.org/vocab#Track")
        .set("Accept", "application/n-triples")
        .call()
        .unwrap();
    assert_eq!(r.content_type(), "application/n-triples");
    assert_eq!(r.into_string().unwrap().lines().count(), 2);
    let missing = ureq::get(&format!("{base}/kg/describe")).call();
    assert!(matches!(missing, Err(ureq::Error::Status(400, _))));
}

/// Two resources with letters outside ASCII, one that is there both ways, and one whose IRI has a
/// percent-encoded space.
const LETTERS: &str = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix id: <https://data.example.org/id/> .
<https://data.example.org/id/Liège> rdfs:label "Luik" ; rdfs:seeAlso <https://data.example.org/id/só> .
<https://data.example.org/id/日本.x> rdfs:label "Japan" .
<https://data.example.org/id/café> rdfs:label "as letters" .
<https://data.example.org/id/caf%C3%A9> rdfs:label "as sent" .
<https://data.example.org/id/b%20c> rdfs:label "a space" .
<https://data.example.org/v/é#Term> rdfs:label "a term" .
"#;

/// #2626: clients send a letter outside ASCII percent-encoded.
#[test]
fn an_iri_with_letters_outside_ascii_is_found_at_its_address() {
    let start = |see_other: bool| {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, LETTERS.as_bytes()).unwrap();
        serve(engine, see_other, None)
    };
    let base = start(false);
    let told = |path: &str, accept: Option<&str>| {
        let r = get(&base, path, accept);
        (r.status(), r.into_string().unwrap())
    };
    for accept in [
        "text/turtle",
        "application/ld+json",
        "application/n-triples",
        "application/rdf+xml",
        "text/html",
    ] {
        let (status, body) = told("/id/Li%C3%A8ge", Some(accept));
        assert_eq!(status, 200, "{accept}: {body}");
        assert!(body.contains("Luik"), "{accept}: {body}");
    }
    for path in [
        "/id/Li%C3%A8ge.ttl",
        "/id/Li%c3%a8ge.html",
        "/id/Li%C3%A8ge?format=view",
    ] {
        let (status, body) = told(path, None);
        assert_eq!(status, 200, "{path}: {body}");
        assert!(body.contains("Luik"), "{path}: {body}");
    }
    let (_, triples) = told("/id/Li%C3%A8ge.nt", None);
    assert!(
        triples.starts_with("<https://data.example.org/id/Liège> "),
        "{triples}"
    );
    assert!(told("/id/%E6%97%A5%E6%9C%AC.x", None).1.contains("Japan"));
    // A vocabulary of hash IRIs, and what only another resource names.
    assert!(told("/v/%C3%A9", None).1.contains("a term"));
    let (status, page) = told("/id/s%C3%B3", Some("text/html"));
    assert_eq!(status, 200, "{page}");
    // The IRI as it was sent wins, and ASCII stays encoded.
    let sent = told("/id/caf%C3%A9", None).1;
    assert!(
        sent.contains("as sent") && !sent.contains("as letters"),
        "{sent}"
    );
    assert!(told("/id/b%20c", None).1.contains("a space"));
    // What is not there is named as it was sent.
    let (status, body) = told("/id/n%C3%A9ant", None);
    assert_eq!(status, 404);
    assert!(body.contains("/id/n%C3%A9ant>"), "{body}");
    // The addresses in headers are ASCII.
    let r = get(&base, "/id/Li%C3%A8ge.ttl", None);
    let links = r.header("Link").unwrap();
    assert!(
        links.contains("<https://data.example.org/id/Li%C3%A8ge.jsonld>"),
        "{links}"
    );
    let base = start(true);
    let r = get(&base, "/id/Li%C3%A8ge", Some("text/turtle"));
    assert_eq!(r.status(), 303);
    let to = r.header("Location").unwrap();
    assert_eq!(to, "https://data.example.org/id/Li%C3%A8ge.ttl");
    let path = to.strip_prefix("https://data.example.org").unwrap();
    assert_eq!(get(&base, path, None).status(), 200);
}

/// The address of a resource that the caller may not read answers as that of one that is not
/// there, in either form of its IRI.
#[test]
fn letters_outside_ascii_keep_to_access() {
    let dir = tripletrail_testdir::tempdir("linked-data-letters");
    let sg = "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
        @prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://example.org/> .\n";
    let open = dir.join("open.ttl");
    let graph = "ex:P a sg:Policy ; sg:agent sg:Anyone ; sg:readGraph ex:open .";
    std::fs::write(&open, format!("{sg}{graph}")).unwrap();
    std::fs::write(
        dir.join("auth.json"),
        r#"{"auth": {"anonymous": true}, "datasets": {"kg": {"policies": ["open.ttl"]}}}"#,
    )
    .unwrap();
    let data = "@prefix ex: <http://example.org/> .
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
        ex:open { <https://data.example.org/id/Liège> a ex:Place ; rdfs:label \"Luik\" .
                  <https://data.example.org/id/Mège> a ex:Place ; ex:closed true ; rdfs:label \"Mège\" . }
        ex:shut { <https://data.example.org/id/Hélécine> rdfs:label \"Heylissem\" . }";
    let ask = |path: &str| {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::TriG, data.as_bytes()).unwrap();
        let base = serve(engine, false, Some(dir.join("auth.json")));
        [None, Some("text/html")].map(|accept| get(&base, path, accept).status())
    };
    assert_eq!(ask("/id/Li%C3%A8ge"), [200, 200]);
    assert_eq!(ask("/id/H%C3%A9l%C3%A9cine"), [404, 404]);
    assert_eq!(ask("/id/M%C3%A8ge"), [200, 200]);
    #[cfg(feature = "enterprise")]
    {
        let rule = "ex:P sg:visibleIf ex:Open . ex:Open a sh:NodeShape ; sh:targetClass ex:Place ;
            sh:property [ sh:path ex:closed ; sh:maxCount 0 ] .";
        std::fs::write(&open, format!("{sg}{graph}\n{rule}")).unwrap();
        assert_eq!(ask("/id/Li%C3%A8ge"), [200, 200]);
        assert_eq!(ask("/id/M%C3%A8ge"), [404, 404]);
    }
}
