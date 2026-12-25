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

/// The `TripleTrail-Warning` header and the CSV rows of `select` with the prefixes below.
fn warned(base: &str, select: &str) -> (Option<String>, String) {
    let query = format!(
        "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
         PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
         PREFIX st: <http://w3id.org/tripletrail/st#> {select}"
    );
    let answer = ureq::get(&format!("{base}/ds/sparql"))
        .query("query", &query)
        .set("Accept", "text/csv")
        .call()
        .unwrap();
    let warning = answer.header("TripleTrail-Warning").map(str::to_owned);
    (warning, answer.into_string().unwrap())
}

/// An `st:` function that gets two CRSs leaves the row out, and the answer says so (#1763).
#[test]
fn two_crss_in_an_st_function_give_a_warning() {
    let (base, strict) = (serve(false), serve(true));
    const NEAR_PARIS: &str = r#""POINT(2.35 48.85)"^^geo:wktLiteral"#;
    const EPSG_3857: &str =
        r#""<http://www.opengis.net/def/crs/EPSG/0/3857> POINT(414000 6630000)"^^geo:wktLiteral"#;
    let mixed = [
        // The spatial index answers these two, and the function is never called.
        format!("SELECT ?w {{ ?f geo:asWKT ?w FILTER(st:ST_Intersects(?w, {EPSG_3857})) }}"),
        format!("SELECT ?w {{ ?f geo:asWKT ?w FILTER(st:ST_DWithin(?w, {NEAR_PARIS}, 0.1)) }}"),
        // Here it is.
        "SELECT ?d { ?f geo:asWKT ?a . ?g geo:asWKT ?b FILTER(?f != ?g)
           FILTER(st:ST_Distance(?a, ?b) < 10) }"
            .to_owned(),
        format!(
            "SELECT ?w {{ ?f geo:asWKT ?w FILTER(BOUND(?w) && st:ST_Distance(?w, {EPSG_3857}) < 9) }}"
        ),
    ];
    for query in &mixed {
        // Twice: a kept answer would lose the warning.
        for _ in 0..2 {
            let (warning, rows) = warned(&base, query);
            let warning = warning.unwrap_or_else(|| panic!("no warning: {query}"));
            assert!(
                warning.contains("EPSG:31370") || warning.contains("EPSG:3857"),
                "{warning}"
            );
            assert!(warning.contains("st:ST_Transform"), "{warning}");
            assert_eq!(rows.lines().count(), 1, "{query}: {rows}");
        }
    }
    // The geof: function transforms: nothing to say, unless the server is strict.
    let geof =
        format!("SELECT ?w {{ ?f geo:asWKT ?w FILTER(geof:sfIntersects(?w, {EPSG_3857})) }}");
    assert_eq!(warned(&base, &geof).0, None);
    assert!(warned(&strict, &geof).0.is_some());
    // One system, and rows found: nothing to say either.
    let one = r#"SELECT ?w { ?f geo:asWKT ?w
        FILTER(st:ST_DWithin(?w, "POINT(3.72 51.05)"^^geo:wktLiteral, 0.1)) }"#;
    let (warning, rows) = warned(&base, one);
    assert_eq!((warning, rows.lines().count()), (None, 2));
}
