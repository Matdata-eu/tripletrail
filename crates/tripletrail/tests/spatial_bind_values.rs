//! Distance joins and selections written with `BIND` or a one-row `VALUES` (#727): the distance,
//! its bound or its unit given through a variable are planned as the spatial join or index
//! selection the inline `FILTER` gets, with the same answers as a full scan.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = r#"
PREFIX ex: <http://example.com/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
"#;

/// 20 x 20 points about 50 m apart around 4.4°E 50.8°N, as features with a geometry.
fn engine() -> Engine {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..20 {
        for j in 0..20 {
            let (x, y) = (4.4 + i as f64 * 0.0007, 50.8 + j as f64 * 0.00045);
            ttl += &format!(
                "ex:p{i}_{j} a ex:Spot ; geo:hasGeometry ex:g{i}_{j} . \
                 ex:g{i}_{j} geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral .\n"
            );
        }
    }
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    e
}

fn sorted(e: &Engine, q: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = e.query(&format!("{PREFIXES}{q}")).unwrap() else {
        panic!()
    };
    let mut out: Vec<String> = s
        .map(|r| {
            r.unwrap()
                .iter()
                .map(|(_, t)| t.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    out.sort();
    out
}

/// The answers with and without the spatial rewrite, which must be the same; and whether the
/// rewrite answered a join or a selection from the index.
fn check(e: &Engine, q: &str) -> (usize, bool) {
    e.set_spatial_rewrite(false);
    let scan = sorted(e, q);
    e.set_spatial_rewrite(true);
    let indexed = sorted(e, q);
    assert_eq!(scan, indexed, "different results for {q}");
    let stats = e.last_spatial_stats();
    (indexed.len(), stats.filters + stats.joins > 0)
}

const JOIN: &str = "?a geo:hasGeometry/geo:asWKT ?wa . ?b geo:hasGeometry/geo:asWKT ?wb .";

#[test]
fn distance_joins_through_bind_or_values_use_the_index() {
    let e = engine();
    let inline = check(
        &e,
        &format!("SELECT ?a ?b WHERE {{ {JOIN} FILTER(geof:distance(?wa, ?wb, uom:metre) < 60) }}"),
    );
    assert!(inline.1 && inline.0 > 400, "{inline:?}");
    for body in [
        // The bound from a one-row VALUES block or a BIND of a constant.
        "FILTER(geof:distance(?wa, ?wb, uom:metre) < ?d) VALUES ?d { 60 }",
        "BIND(60 AS ?d) FILTER(geof:distance(?wa, ?wb, uom:metre) < ?d)",
        "FILTER(?d > geof:distance(?wa, ?wb, uom:metre)) BIND(60 AS ?d)",
        // The distance computed in a BIND, compared in the FILTER.
        "BIND(geof:distance(?wa, ?wb, uom:metre) AS ?d) FILTER(?d < 60)",
        "BIND(geof:distance(?wa, ?wb, uom:metre) AS ?d) FILTER(60 > ?d)",
        // The unit through a variable.
        "BIND(uom:metre AS ?u) FILTER(geof:distance(?wa, ?wb, ?u) < 60)",
        "VALUES ?u { uom:metre } FILTER(geof:distance(?wa, ?wb, ?u) < 60)",
        // All of them.
        "VALUES (?u ?max) { (uom:metre 60) } BIND(geof:distance(?wa, ?wb, ?u) AS ?d) FILTER(?d < ?max)",
    ] {
        let got = check(&e, &format!("SELECT ?a ?b WHERE {{ {JOIN} {body} }}"));
        assert_eq!(got, inline, "{body}");
    }
}

#[test]
fn distance_selections_through_bind_or_values_use_the_index() {
    let e = engine();
    let point = r#""POINT(4.41 50.805)"^^geo:wktLiteral"#;
    let one = "?a geo:hasGeometry/geo:asWKT ?wa .";
    let inline = check(
        &e,
        &format!(
            "SELECT ?a WHERE {{ {one} FILTER(geof:distance(?wa, {point}, uom:metre) < 120) }}"
        ),
    );
    assert!(inline.1 && inline.0 > 3, "{inline:?}");
    for body in [
        format!("BIND(geof:distance(?wa, {point}, uom:metre) AS ?d) FILTER(?d < 120)"),
        format!("BIND({point} AS ?p) FILTER(geof:distance(?wa, ?p, uom:metre) < 120)"),
        format!("VALUES ?p {{ {point} }} FILTER(geof:distance(?wa, ?p, uom:metre) < 120)"),
        format!(
            "BIND({point} AS ?p) BIND(geof:distance(?p, ?wa, uom:metre) AS ?d) FILTER(?d <= 120)"
        ),
    ] {
        let got = check(&e, &format!("SELECT ?a WHERE {{ {one} {body} }}"));
        assert_eq!(got, inline, "{body}");
    }
}

/// What a BIND or VALUES does not fix stays a plain FILTER, with the same answers: a VALUES
/// block of two rows, a BIND in another group, a variable the FILTER is not in scope of.
#[test]
fn bindings_that_are_not_fixed_are_not_substituted() {
    let e = engine();
    for body in [
        "FILTER(geof:distance(?wa, ?wb, uom:metre) < ?d) VALUES ?d { 60 70 }",
        "FILTER(geof:distance(?wa, ?wb, uom:metre) < ?d) VALUES ?d { UNDEF }",
        "OPTIONAL { BIND(60 AS ?d) } FILTER(geof:distance(?wa, ?wb, uom:metre) < ?d)",
        "{ BIND(60 AS ?d) } UNION { BIND(70 AS ?d) } FILTER(geof:distance(?wa, ?wb, uom:metre) < ?d)",
        // In its own group, the BIND is evaluated before ?wb is bound: ?d stays unbound.
        "{ ?a geo:hasGeometry/geo:asWKT ?wa2 BIND(geof:distance(?wa2, ?wb, uom:metre) AS ?d) } FILTER(?d < 60)",
    ] {
        // No LIMIT: the scan and the rewrite may return rows in another order.
        check(&e, &format!("SELECT ?a ?b WHERE {{ {JOIN} {body} }}"));
    }
    // A distance BIND that fails (an unknown unit) leaves ?d to another pattern of the group,
    // which the FILTER then compares: not the distance.
    e.load(
        RdfFormat::Turtle,
        "@prefix ex: <http://example.com/> . ex:x1 ex:len 5 . ex:x2 ex:len 500 .".as_bytes(),
    )
    .unwrap();
    let body = "BIND(geof:distance(?wa, ?wb, ex:noUnit) AS ?d) ?x ex:len ?d FILTER(?d < 60)";
    let q = format!("SELECT (COUNT(*) AS ?n) WHERE {{ {JOIN} {body} }}");
    assert_eq!(
        sorted(&e, &q),
        ["\"160000\"^^<http://www.w3.org/2001/XMLSchema#integer>"]
    );
    check(&e, &q);
}

/// The variable of a distance BIND is returned, with the distance the scan gives it.
#[test]
fn the_distance_of_a_bind_is_returned() {
    let e = engine();
    let (n, indexed) = check(
        &e,
        &format!(
            "SELECT ?a ?b ?d WHERE {{ {JOIN} BIND(geof:distance(?wa, ?wb, uom:metre) AS ?d) FILTER(?d < 60) }}"
        ),
    );
    assert!(indexed && n > 400, "{n}");
    let point = r#""POINT(4.41 50.805)"^^geo:wktLiteral"#;
    let (n, indexed) = check(
        &e,
        &format!(
            "SELECT ?a ?d WHERE {{ ?a geo:hasGeometry/geo:asWKT ?wa . \
             BIND(geof:distance(?wa, {point}, uom:metre) AS ?d) FILTER(?d < 120) }}"
        ),
    );
    assert!(indexed && n > 3, "{n}");
}

/// Whether the plan of `q` still computes a distance in a `BIND`.
fn binds_a_distance(e: &Engine, q: &str) -> bool {
    let plan = e.explain(&format!("{PREFIXES}{q}")).unwrap();
    plan.contains("Extend(<http://www.opengis.net/def/function/geosparql/distance>")
}

/// A distance BIND of the call the join compares takes the distances the join measured
/// (#1016), the same values as a scan computes; a BIND of another call (another unit, the
/// geometries the other way round) computes its own.
#[test]
fn a_distance_bind_takes_the_distances_the_join_measured() {
    let e = engine();
    for body in [
        "BIND(geof:distance(?wa, ?wb, uom:metre) AS ?d) FILTER(?d < 60)",
        "BIND(geof:distance(?wa, ?wb, uom:metre) AS ?d) FILTER(60 >= ?d)",
        "FILTER(geof:distance(?wa, ?wb, uom:metre) < 60) BIND(geof:distance(?wa, ?wb, uom:metre) AS ?d)",
        "BIND(uom:metre AS ?u) BIND(geof:distance(?wa, ?wb, ?u) AS ?d) FILTER(?d < 60)",
        "BIND(geof:distance(?wa, ?wb, uom:kilometre) AS ?d) FILTER(?d < 0.06)",
        "BIND(geof:distance(?wa, ?wb) AS ?d) FILTER(?d < 60)",
    ] {
        let q = format!("SELECT ?a ?b ?d WHERE {{ {JOIN} {body} }}");
        let (n, indexed) = check(&e, &q);
        assert!(indexed && n > 400, "{body}: {n}");
        assert!(!binds_a_distance(&e, &q), "{body}");
    }
    for body in [
        "BIND(geof:distance(?wa, ?wb, uom:kilometre) AS ?d) FILTER(geof:distance(?wa, ?wb, uom:metre) < 60)",
        "BIND(geof:distance(?wb, ?wa, uom:metre) AS ?d) FILTER(geof:distance(?wa, ?wb, uom:metre) < 60)",
    ] {
        let q = format!("SELECT ?a ?b ?d WHERE {{ {JOIN} {body} }}");
        let (n, indexed) = check(&e, &q);
        assert!(indexed && n > 400, "{body}: {n}");
        assert!(binds_a_distance(&e, &q), "{body}");
    }
}

/// A join whose sides are not both plain triples (a sub-select on either side) gives its rows
/// as a block of values: the geometries a distance BIND reads stay in it, so the distance is
/// bound in every row, few pairs or many (#1690).
#[test]
fn a_distance_bind_beside_a_sub_select_is_bound() {
    let e = Engine::new_tripletrail();
    // Points at random, so that the pairs per point vary around where the join changes.
    let mut seed = 1690u64;
    let mut random = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as f64 / (1u64 << 31) as f64
    };
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for (class, n) in [("S", 150), ("C", 60)] {
        for i in 0..n {
            let (x, y) = (4.0 + random() * 0.2, 50.0 + random() * 0.2);
            ttl += &format!(
                "ex:{class}{i} a ex:{class} ; geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral .\n"
            );
        }
    }
    e.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let plain = |v: &str, class: &str| format!("?{v} a ex:{class} .");
    let select =
        |v: &str, class: &str| format!("{{ SELECT DISTINCT ?{v} {{ ?{v} a ex:{class} }} }}");
    let bind = "BIND(geof:distance(?wa, ?wb, uom:metre) AS ?d)";
    for (a, b) in [
        (plain("a", "S"), plain("b", "C")),
        (select("a", "S"), plain("b", "C")),
        (plain("a", "S"), select("b", "C")),
        (select("a", "S"), select("b", "C")),
    ] {
        let sides = format!("{a} ?a geo:asWKT ?wa . {b} ?b geo:asWKT ?wb . {bind}");
        for (dist, least) in [(1000, 40), (2500, 300)] {
            let filter = format!("FILTER(?d <= {dist})");
            let (n, _) = check(&e, &format!("SELECT ?a ?b ?d WHERE {{ {sides} {filter} }}"));
            assert!(n >= least, "{sides} {filter}: {n}");
            let bound = format!("SELECT ?a ?b WHERE {{ {sides} {filter} FILTER(BOUND(?d)) }}");
            assert_eq!(check(&e, &bound).0, n, "{bound}");
            // What reads the distance: another test, an aggregate, an order.
            let between =
                format!("SELECT ?a ?b ?d WHERE {{ {sides} FILTER(?d <= {dist} && ?d > 200) }}");
            assert!(check(&e, &between).0 > 0, "{between}");
            check(
                &e,
                &format!("SELECT ?a (MIN(?d) AS ?m) WHERE {{ {sides} {filter} }} GROUP BY ?a"),
            );
            check(
                &e,
                &format!("SELECT ?a ?b ?d WHERE {{ {sides} {filter} }} ORDER BY ?d LIMIT 20"),
            );
            // Read by a BIND of the group, not returned.
            check(
                &e,
                &format!("SELECT ?a ?km WHERE {{ {sides} BIND(?d / 1000 AS ?km) {filter} }}"),
            );
        }
    }
}
