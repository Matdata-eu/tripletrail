//! On an engine `with_strict_crs(true)` (`serve --strict-crs`), `geof:` tests between
//! geometries in different CRSs are an error again, through the spatial index as in the
//! evaluator (#525). The setting is the engine's: another engine of the same store, in the
//! same process and at the same time, keeps its own (#564).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = r#"
PREFIX ex: <http://example.com/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
"#;

fn sorted(e: &Engine, q: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = e.query(&format!("{PREFIXES}{q}")).unwrap() else {
        panic!()
    };
    let mut out: Vec<String> = s.map(|r| r.unwrap()[0].to_string()).collect();
    out.sort();
    out
}

#[test]
fn strict_crs_refuses_other_crss_through_the_index_too() {
    let lambert = "http://www.opengis.net/def/crs/EPSG/0/31370";
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..10 {
        for j in 0..10 {
            let (x, y) = (4.30 + i as f64 * 0.01, 50.80 + j as f64 * 0.006);
            let (u, v) = (145_000 + i * 700, 165_000 + j * 700);
            ttl += &format!(
                "ex:p{i}_{j} geo:hasGeometry [ geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral ] .\n\
                 ex:q{i}_{j} geo:hasGeometry [ geo:asWKT \"<{lambert}> POINT({u} {v})\"^^geo:wktLiteral ] .\n"
            );
        }
    }
    let lenient = Engine::new().unwrap();
    lenient.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let strict = lenient.with_strict_crs(true);
    assert!(strict.strict_crs() && !lenient.strict_crs());
    let area = r#""POLYGON((4.32 50.82, 4.35 50.82, 4.35 50.84, 4.32 50.84, 4.32 50.82))"^^geo:wktLiteral"#;
    let filter = format!(
        "SELECT ?f WHERE {{ ?f geo:hasGeometry/geo:asWKT ?w FILTER(geof:sfWithin(?w, {area})) }}"
    );
    let nearest = r#"SELECT ?f WHERE { ?f geo:hasGeometry/geo:asWKT ?w } ORDER BY (geof:distance(?w, "POINT(4.3517 50.8466)"^^geo:wktLiteral)) LIMIT 5"#;
    let run = |e: &Engine, q: &str| {
        e.set_spatial_rewrite(false);
        let scan = sorted(e, q);
        e.set_spatial_rewrite(true);
        let fast = sorted(e, q);
        assert_eq!(scan, fast, "{q}");
        assert!(e.last_spatial_stats().filters > 0, "{q}");
        fast
    };
    let lambert_points = |rows: &[String]| rows.iter().filter(|f| f.contains("/q")).count();
    // By default the Lambert 72 points are transformed, and some are in the area and near.
    assert!(lambert_points(&run(&lenient, &filter)) > 2);
    assert!(lambert_points(&run(&lenient, nearest)) > 0);
    // Strict: none is within the area, and all sort first as errors.
    let within = run(&strict, &filter);
    assert_eq!(lambert_points(&within), 0, "{within:?}");
    assert!(!within.is_empty());
    // Errors sort first in no particular order among themselves: which five may differ.
    strict.set_spatial_rewrite(false);
    assert_eq!(lambert_points(&sorted(&strict, nearest)), 5);
    strict.set_spatial_rewrite(true);
    assert_eq!(lambert_points(&sorted(&strict, nearest)), 5);
    assert!(strict.last_spatial_stats().filters > 0);
    assert!(lambert_points(&run(&lenient, &filter)) > 2);
    // Both at once, on threads of their own, many times over: each answers in its setting.
    std::thread::scope(|s| {
        for e in [&lenient, &strict, &lenient, &strict] {
            let filter = &filter;
            s.spawn(move || {
                for _ in 0..20 {
                    let n = lambert_points(&sorted(e, filter));
                    assert_eq!(n == 0, e.strict_crs(), "{n}");
                }
            });
        }
    });
}
