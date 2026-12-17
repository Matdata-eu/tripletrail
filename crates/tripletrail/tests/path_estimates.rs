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
    // Joined with the page alone, the ways are looked up from the page's features too: the
    // id rewrite leaves a way with `FILTER NOT EXISTS` to the planner (#746), which found it
    // for every feature of the store first.
    let joined = widest(ways(""));
    assert!(joined <= 100, "a step gave {joined} rows");
}

/// A `UNION` joined with a small `VALUES` is looked up from the block's rows, with the same
/// answers as without the id rewrite (#746); a larger block is joined by hash, and the id
/// rewrite still takes a part of the union there.
#[test]
fn a_union_joined_with_a_small_values_block_starts_from_it() {
    let e = engine();
    let query = |features: &[usize]| {
        let page: Vec<String> = features.iter().map(|n| format!("ex:n{n}")).collect();
        format!(
            "PREFIX ex: <http://example.org/> PREFIX geo: <http://www.opengis.net/ont/geosparql#>
            SELECT DISTINCT ?f ?w WHERE {{ VALUES ?f {{ {} }}
              {{ ?f ex:netReference/geo:hasGeometry/geo:asWKT ?w }}
              UNION {{ ?f geo:hasGeometry/geo:asWKT ?w
                FILTER NOT EXISTS {{ ?f ex:netReference/geo:hasGeometry/geo:asWKT ?w1 }} }} }}",
            page.join(" ")
        )
    };
    let rows = |q: &str| {
        let oxigraph::sparql::QueryResults::Solutions(s) = e.query(q).unwrap() else {
            panic!("not a SELECT")
        };
        let mut rows: Vec<String> = s.map(|s| format!("{:?}", s.unwrap())).collect();
        rows.sort();
        rows
    };
    for features in [(0..10).collect::<Vec<_>>(), (0..200).collect()] {
        let q = query(&features);
        let explained = e.explain(&q).unwrap();
        let json: serde_json::Value = serde_json::from_str(&explained).unwrap();
        let widest = widest_step(json.pointer("/plan/plan").unwrap());
        if features.len() <= 64 {
            assert!(widest <= 100, "a step gave {widest} rows: {explained}");
            assert!(explained.contains("Lateral"), "{explained}");
        } else {
            assert!(explained.contains("urn:tripletrail:table"), "{explained}");
        }
        let off = format!("#pragma tt.id-rewrites off\n{q}");
        // The tunnels with a geometry of their own: every other one.
        assert_eq!(rows(&q).len(), features.len().div_ceil(2), "{q}");
        assert_eq!(rows(&q), rows(&off), "{q}");
    }
}

/// A path with both ends free is evaluated from its start, so it is sized from its start
/// (#1319). Sized as if read from its rarer end, `?t (ex:tent/ex:corridor | ex:corridor) ?v`
/// (a corridor of 5 triples, as RINF's) looked a smaller start than the parts of a bound
/// section, and a `UNION` branch looked up for each section of a page read every track's TEN-T
/// entry first: 2.7 s for 50 of RINF's sections of line.
#[test]
fn a_union_branch_starts_from_the_bound_subject_not_a_rare_end() {
    let mut data = String::from("@prefix ex: <http://example.org/> .\nex:g {\n");
    for s in 0..2000 {
        for k in 0..8 {
            let (a, b) = (s * 16 + k, s * 16 + 8 + k);
            data.push_str(&format!(
                "ex:s{s} ex:hasPart ex:t{a} . ex:t{b} ex:isPartOf ex:s{s} .\n\
                 ex:t{a} ex:tent ex:e{a} . ex:t{b} ex:tent ex:e{b} .\n\
                 ex:e{a} ex:level \"core\" . ex:e{b} ex:level \"core\" .\n"
            ));
        }
    }
    // 200 tracks in the TEN-T entries of 5 corridors.
    for t in 0..200 {
        data.push_str(&format!("ex:t{t} ex:tent ex:c{} .\n", t % 5));
    }
    for c in 0..5 {
        data.push_str(&format!("ex:c{c} ex:corridor ex:north-sea .\n"));
    }
    data.push_str("}\n");
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::TriG, data.as_bytes()).unwrap();
    e.set_union_default_graph(true);
    let page: Vec<String> = (0..50).map(|s| format!("ex:s{s}")).collect();
    let q = format!(
        "PREFIX ex: <http://example.org/>
        SELECT ?f ?k ?v WHERE {{ VALUES ?f {{ {} }}
          {{ ?f (ex:hasPart|^ex:isPartOf)/(ex:tent/ex:level|ex:level) ?v . BIND(1 AS ?k) }}
          UNION {{ ?f (ex:hasPart|^ex:isPartOf)/(ex:tent/ex:corridor|ex:corridor) ?v . BIND(2 AS ?k) }} }}",
        page.join(" ")
    );
    let explained = e.explain(&q).unwrap();
    let json: serde_json::Value = serde_json::from_str(&explained).unwrap();
    // A level for each of the 16 tracks of the 50 sections, and a corridor for each of the 200
    // tracks in one (of the first 13 sections).
    assert_eq!(json["rows"], 50 * 16 + 200, "{explained}");
    // From the sections: 800 tracks, and their entries. From the corridors: their 200 tracks
    // for each of the 50 sections, 10,000 rows.
    let widest = widest_step(json.pointer("/plan/plan").unwrap());
    assert!(widest <= 1_000, "a step gave {widest} rows: {explained}");
}
