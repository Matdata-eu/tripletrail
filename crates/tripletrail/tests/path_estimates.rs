//! A property path is sized from the data when the plan is chosen (#732). An OGC items page of
//! a class whose geometry path reaches the geometry through a parent (`(:isPartOf|^:hasPart)/
//! :hasGeometry/:asWKT`, as the RINF pack's) started from that path over every geometry of the
//! store, and joined the class last: the page cost the same whatever its size, 4 to 15 s on a
//! national store. It now starts from the class.

use oxigraph::io::RdfFormat;
use tripletrail::Engine;

const PAGE: &str =
    "PREFIX ex: <http://example.org/> PREFIX geo: <http://www.opengis.net/ont/geosparql#>
SELECT DISTINCT ?f WHERE { ?f a ex:Tunnel .
  ?f (ex:netReference/geo:hasGeometry/geo:asWKT | geo:hasGeometry/geo:asWKT
      | (ex:isPartOf|^ex:hasPart)/ex:netReference/geo:hasGeometry/geo:asWKT
      | (ex:isPartOf|^ex:hasPart)/geo:hasGeometry/geo:asWKT) ?w }
LIMIT 11";

/// 20 named graphs holding 20,000 tracks with a geometry each and 16,000 tunnels (as many as
/// RINF has), half with their own geometry, half part of a track.
fn engine() -> Engine {
    let mut data = String::from(
        "@prefix ex: <http://example.org/> . @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for g in 0..20 {
        data.push_str(&format!("ex:g{g} {{\n"));
        for i in 0..1000 {
            let t = g * 1000 + i;
            data.push_str(&format!(
                "ex:t{t} a ex:Track ; geo:hasGeometry ex:tg{t} . ex:tg{t} geo:asWKT \"LINESTRING({t} 0, {t} 1)\"^^geo:wktLiteral .\n"
            ));
        }
        for i in 0..800 {
            let n = g * 800 + i;
            if i % 2 == 0 {
                data.push_str(&format!(
                    "ex:n{n} a ex:Tunnel ; geo:hasGeometry ex:ng{n} . ex:ng{n} geo:asWKT \"POINT({n} 2)\"^^geo:wktLiteral .\n"
                ));
            } else {
                data.push_str(&format!(
                    "ex:n{n} a ex:Tunnel . ex:t{} ex:hasPart ex:n{n} .\n",
                    g * 1000 + i
                ));
            }
        }
        data.push_str("}\n");
    }
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::TriG, data.as_bytes()).unwrap();
    e.set_union_default_graph(true);
    e
}

/// The most rows any step of the plan gave.
fn widest_step(plan: &serde_json::Value) -> u64 {
    let own = plan["number of results"].as_u64().unwrap_or(0);
    plan["children"]
        .as_array()
        .into_iter()
        .flatten()
        .map(widest_step)
        .fold(own, u64::max)
}

#[test]
fn a_page_of_a_class_starts_from_the_class_not_the_geometry_path() {
    let e = engine();
    let explained = e.explain(PAGE).unwrap();
    let json: serde_json::Value = serde_json::from_str(&explained).unwrap();
    let plan = json.pointer("/plan/plan").unwrap();
    let widest = widest_step(plan);
    // A page from the class reads a few tunnels; from the path, it reads the tracks' geometries
    // first (28,000 rows in all).
    assert!(widest <= 100, "a step gave {widest} rows: {explained}");
}

/// The geometries of a page's features, as the OGC items page asks for them: the page's
/// features are given beside each way too, so a way with `FILTER NOT EXISTS` is not first
/// found for every feature of the store (#732), as it is when the ways are joined with the
/// page alone.
#[test]
fn the_geometries_of_a_page_start_from_its_features() {
    let e = engine();
    let page = "VALUES ?f { ex:n0 ex:n1 }";
    // The first way found wins, as `geometry_ways::Ways::chosen` writes them.
    let ways = |beside: &str| {
        format!(
            "{{ ?f ex:netReference/geo:hasGeometry/geo:asWKT ?w . {beside} }}
            UNION {{ ?f geo:hasGeometry/geo:asWKT ?w .
                FILTER NOT EXISTS {{ ?f ex:netReference/geo:hasGeometry/geo:asWKT ?w1 }} {beside} }}
            UNION {{ ?f (ex:isPartOf|^ex:hasPart)/geo:hasGeometry/geo:asWKT ?w .
                FILTER NOT EXISTS {{ ?f ex:netReference/geo:hasGeometry/geo:asWKT ?w1 }}
                FILTER NOT EXISTS {{ ?f geo:hasGeometry/geo:asWKT ?w2 }} {beside} }}"
        )
    };
    let widest = |body: String| {
        let q = format!(
            "PREFIX ex: <http://example.org/> PREFIX geo: <http://www.opengis.net/ont/geosparql#>
            SELECT DISTINCT ?f ?w WHERE {{ {page} {body} }}"
        );
        let explained = e.explain(&q).unwrap();
        let json: serde_json::Value = serde_json::from_str(&explained).unwrap();
        assert_eq!(json["rows"], 2, "{explained}");
        widest_step(json.pointer("/plan/plan").unwrap())
    };
    let beside = widest(ways(page));
    assert!(beside <= 100, "a step gave {beside} rows");
    // Joined with the page alone, a way is found for every feature first.
    let joined = widest(ways(""));
    assert!(joined >= 10_000, "a step gave {joined} rows");
}
