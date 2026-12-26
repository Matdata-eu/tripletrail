//! `serve --base-path` (#588): behind a reverse proxy that serves the server under a path and
//! takes it off, the links, scripts and redirects the server writes, and the URLs in its
//! answers, carry the path.

use serde_json::Value;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const DATA: &str = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix ex: <http://example.com/> .
ex:BE1 a ex:OperationalPoint ; rdfs:label "Brussels-South"@en ; ex:line ex:L50 .
ex:L50 rdfs:label "Line 50"@en .
"#;

fn start(base_path: &str) -> String {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            base_path: base_path.to_owned(),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn get(url: &str) -> String {
    ureq::get(url)
        .set("Accept", "text/html")
        .call()
        .unwrap()
        .into_string()
        .unwrap()
}

/// The root paths in a page's attributes: `href="/…"`, `src="/…"` and the like.
fn rooted_attributes(html: &str) -> Vec<String> {
    let mut found = Vec::new();
    for quote in ['"', '\''] {
        for (i, _) in html.match_indices(&format!("={quote}/")) {
            let value = &html[i + 2..];
            if !value.starts_with("//") {
                found.push(value[..value.find(quote).unwrap()].to_owned());
            }
        }
    }
    found
}

#[test]
fn a_describe_page_links_under_the_base_path() {
    let base = start("/tt");
    let page = get(&format!(
        "{base}/kg/describe?iri=http%3A%2F%2Fexample.com%2FBE1"
    ));
    let links = rooted_attributes(&page);
    assert!(!links.is_empty(), "{page}");
    for link in &links {
        assert!(link.starts_with("/tt/"), "{link} in {page}");
    }
    assert!(page.contains("href=\"/tt/kg/describe?iri="), "{page}");
    assert!(
        page.contains("src=\"/tt/$/ui/assets/") && page.contains("/describe.js\""),
        "{page}"
    );
    assert!(page.contains("href=\"/tt/$/ui/explore/kg?iri="), "{page}");
    // The `Link` header's other formats of the page.
    let reply = ureq::get(&format!(
        "{base}/kg/describe?iri=http%3A%2F%2Fexample.com%2FBE1"
    ))
    .set("Accept", "text/html")
    .call()
    .unwrap();
    let link = reply.header("Link").unwrap();
    assert!(link.starts_with("</tt/kg/describe?iri="), "{link}");
    assert!(!link.contains("</kg/"), "{link}");
    // base.js comes first in the head, before any other script.
    let head = page.find("<head").unwrap();
    let script = page.find("<script").unwrap();
    assert!(script > head, "{page}");
    assert!(
        page[script..].starts_with("<script src=\"/tt/$/ui/base.js\"></script>"),
        "{page}"
    );
}

#[test]
fn the_web_ui_loads_its_scripts_under_the_base_path() {
    let base = start("/tt");
    let page = get(&format!("{base}/$/ui/"));
    for link in rooted_attributes(&page) {
        assert!(link.starts_with("/tt/"), "{link} in the web UI's page");
    }
    assert!(page.contains("src=\"/tt/$/ui/app.js\""));
    assert!(page.contains("<script src=\"/tt/$/ui/base.js\"></script>"));
    let script = get(&format!("{base}/$/ui/base.js"));
    assert!(script.contains("const BASE = \"/tt\";"), "{script}");
}

#[test]
fn redirects_and_api_urls_carry_the_base_path() {
    let base = start("/tt");
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    let r = agent
        .get(&format!("{base}/"))
        .set("Accept", "text/html")
        .call()
        .unwrap();
    assert_eq!(r.header("Location"), Some("/tt/$/ui/"));
    // The OGC API's links: a client follows them from the proxy's address.
    let landing: Value = serde_json::from_str(
        &ureq::get(&format!("{base}/kg/ogc?f=json"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    let links = landing["links"].as_array().unwrap();
    assert!(!links.is_empty());
    for link in links {
        let href = link["href"].as_str().unwrap();
        assert!(href.starts_with(&format!("{base}/tt/kg/ogc")), "{href}");
    }
}

#[test]
fn without_a_base_path_nothing_changes() {
    let base = start("");
    let page = get(&format!(
        "{base}/kg/describe?iri=http%3A%2F%2Fexample.com%2FBE1"
    ));
    assert!(page.contains("src=\"/$/ui/assets/") && page.contains("/describe.js\""));
    assert!(!page.contains("base.js"));
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    let r = agent
        .get(&format!("{base}/"))
        .set("Accept", "text/html")
        .call()
        .unwrap();
    assert_eq!(r.header("Location"), Some("/$/ui/"));
    let script = get(&format!("{base}/$/ui/base.js"));
    assert!(script.contains("const BASE = \"\";"));
}
