//! `serve --strict-crs` (`Options::strict_crs`): every dataset's `geof:` tests between
//! geometries in different CRSs are an error, while another server in the same process keeps
//! computing them (#525, #564).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:brussels geo:hasGeometry [ geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)"^^geo:wktLiteral ] .
ex:ghent geo:hasGeometry [ geo:asWKT "POINT(3.72 51.05)"^^geo:wktLiteral ] .
"#;

const QUERY: &str = r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
SELECT ?f WHERE {
  ?f geo:hasGeometry/geo:asWKT ?w
  FILTER(geof:sfWithin(?w, "POLYGON((3.5 50.5, 4.5 50.5, 4.5 51.5, 3.5 51.5, 3.5 50.5))"^^geo:wktLiteral))
} ORDER BY ?f"#;

fn serve(strict_crs: bool) -> String {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let options = Options {
        threads: 2,
        strict_crs,
        ..Options::default()
    };
    let server = Server::bind("127.0.0.1:0", [("ds".to_owned(), engine)], options).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn within(base: &str) -> String {
    ureq::get(&format!("{base}/ds/sparql"))
        .query("query", QUERY)
        .set("Accept", "text/csv")
        .call()
        .unwrap()
        .into_string()
        .unwrap()
}

#[test]
fn strict_crs_is_the_servers_setting() {
    let (lenient, strict) = (serve(false), serve(true));
    // The Lambert 72 point lies in the CRS84 box once transformed.
    assert_eq!(
        within(&lenient),
        "f\r\nhttp://example.com/brussels\r\nhttp://example.com/ghent\r\n"
    );
    // Strict: comparing it with the box is an error, so the filter drops it.
    assert_eq!(within(&strict), "f\r\nhttp://example.com/ghent\r\n");
    assert!(within(&lenient).contains("brussels"));
}
