//! ETRS89 (EPSG:4258, and 4937 with heights) keeps its CRS identity (#524): it shares the
//! geographic coordinate space with CRS84 and EPSG:4326, but is not relabelled WGS 84 in the
//! store, in `geof:getSRID`, in results or after a checkpoint.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

const P: &str = "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX ex: <http://example.com/>
";

const ETRS89: &str = "http://www.opengis.net/def/crs/EPSG/0/4258";

/// Brussels in ETRS89 (latitude first), Ghent in EPSG:4326 and Antwerp in CRS84, a line in
/// ETRS89 and a point of ETRS89 3-D.
const DATA: &str = r#"@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix ex: <http://example.com/> .
ex:brussels geo:hasGeometry ex:gb . ex:gb geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/4258> POINT(50.85 4.35)"^^geo:wktLiteral .
ex:ghent geo:hasGeometry ex:gg . ex:gg geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/4326> POINT(51.05 3.72)"^^geo:wktLiteral .
ex:antwerp geo:hasGeometry ex:ga . ex:ga geo:asWKT "POINT(4.40 51.22)"^^geo:wktLiteral .
ex:line geo:hasGeometry ex:gl . ex:gl geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/4258> LINESTRING(50.85 4.35, 51.05 3.72)"^^geo:wktLiteral .
ex:mast geo:hasGeometry ex:gm . ex:gm geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/4937> POINT Z(50.85 4.35 112.5)"^^geo:wktLiteral .
"#;

fn rows(engine: &Engine, query: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = engine.query(&format!("{P}{query}")).unwrap() else {
        panic!("SELECT")
    };
    let mut rows: Vec<String> = s
        .map(|r| {
            r.unwrap()
                .iter()
                .map(|(v, t)| format!("{v}={t}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    rows.sort();
    rows
}

fn check(engine: &Engine) {
    // The literal as it was loaded, and its CRS by geof:getSRID.
    let got = rows(
        engine,
        "SELECT ?w ?srid WHERE { ex:gb geo:asWKT ?w BIND(geof:getSRID(?w) AS ?srid) }",
    );
    assert_eq!(
        got,
        [format!(
            "?w=\"<{ETRS89}> POINT(50.85 4.35)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> ?srid=\"{ETRS89}\"^^<http://www.w3.org/2001/XMLSchema#anyURI>"
        )]
    );
    let srid = |g: &str| {
        rows(
            engine,
            &format!(
                "SELECT ?srid WHERE {{ {g} geo:asWKT ?w BIND(STR(geof:getSRID(?w)) AS ?srid) }}"
            ),
        )
    };
    assert_eq!(srid("ex:gl"), [format!("?srid=\"{ETRS89}\"")]);
    assert_eq!(
        srid("ex:gm"),
        ["?srid=\"http://www.opengis.net/def/crs/EPSG/0/4937\""]
    );
    assert_eq!(
        srid("ex:gg"),
        ["?srid=\"http://www.opengis.net/def/crs/EPSG/0/4326\""]
    );
    // An ETRS89 geometry against EPSG:4326 and CRS84 ones: no error, the same space.
    let got = rows(
        engine,
        "SELECT ?d WHERE { ex:gb geo:asWKT ?a . ex:gg geo:asWKT ?b BIND(ROUND(geof:distance(?a, ?b, uom:metre) / 1000) AS ?d) }",
    );
    assert_eq!(
        got,
        ["?d=\"50\"^^<http://www.w3.org/2001/XMLSchema#double>"]
    );
    let got = rows(
        engine,
        "SELECT ?s WHERE { ?s geo:hasGeometry/geo:asWKT ?w FILTER(geof:sfIntersects(?w, \"<http://www.opengis.net/def/crs/EPSG/0/4326> POLYGON((50.8 4.3, 50.9 4.3, 50.9 4.4, 50.8 4.4, 50.8 4.3))\"^^geo:wktLiteral)) }",
    );
    assert_eq!(
        got,
        [
            "?s=<http://example.com/brussels>",
            "?s=<http://example.com/line>",
            "?s=<http://example.com/mast>"
        ]
    );
    // A CRS84 window finds the ETRS89 features, through the spatial index.
    let got = rows(
        engine,
        "SELECT ?s WHERE { ?s geo:hasGeometry/geo:asWKT ?w FILTER(geof:sfWithin(?w, \"POLYGON((4.2 50.7, 4.5 50.7, 4.5 51.0, 4.2 51.0, 4.2 50.7))\"^^geo:wktLiteral)) }",
    );
    assert_eq!(
        got,
        [
            "?s=<http://example.com/brussels>",
            "?s=<http://example.com/mast>"
        ]
    );
    // A function's result in ETRS89 is written in ETRS89, latitude first.
    let got = rows(
        engine,
        "SELECT ?e WHERE { ex:gl geo:asWKT ?w BIND(STR(geof:envelope(?w)) AS ?e) }",
    );
    assert!(
        got.len() == 1
            && got[0].contains(&format!(
                "<{ETRS89}> POLYGON((50.85 4.35,51.05 4.35,51.05 3.72"
            )),
        "{got:?}"
    );
}

#[test]
fn etrs89_keeps_its_crs() {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    check(&engine);
}

#[test]
fn etrs89_keeps_its_crs_after_a_checkpoint() {
    let dir = tripletrail_testdir::tempdir("etrs89");
    {
        let engine = Engine::open_tripletrail(&dir).unwrap();
        engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
        check(&engine);
    }
    // Reopened: the geometries come from the checkpoint's records, with their own tags.
    let engine = Engine::open_tripletrail(&dir).unwrap();
    check(&engine);
    drop(engine);
    let saved = tripletrail_testdir::tempdir("etrs89-saved");
    std::fs::remove_dir(&saved).ok();
    Engine::open_tripletrail(&dir)
        .unwrap()
        .save(&saved)
        .unwrap();
    check(&Engine::open_read_only(&saved).unwrap());
}
