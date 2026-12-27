//! A spatial join with a measure of each pair in a `BIND` and a `FILTER` on that measure is
//! planned, and answered, as the same join in a sub-select.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = r#"
PREFIX ex: <http://example.com/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
"#;

const LAMBERT: &str = "<http://www.opengis.net/def/crs/EPSG/0/31370> ";

/// Twelve roads and three zones across them in EPSG:31370, one road without a name and one zone
/// in CRS84; and, in no query, `parcels` parcels that meet each other, roads and zones, and as
/// many addresses in CRS84.
fn engine(parcels: usize) -> Engine {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    let mut add = |id: String, class: &str, more: &str, wkt: String| {
        ttl += &format!(
            "ex:{id} a ex:{class} ; {more} geo:hasGeometry [ geo:asWKT \"{wkt}\"^^geo:wktLiteral ] .\n"
        );
    };
    for i in 0..12 {
        let y = 170_000 + i * 10;
        let name = if i == 4 {
            String::new()
        } else {
            format!("ex:name \"road {i}\" ; ")
        };
        add(
            format!("r{i}"),
            "Road",
            &format!("{name}ex:lanes {} ;", i % 3 + 1),
            format!("{LAMBERT}LINESTRING(150000 {y}, 150300 {})", y + 3),
        );
    }
    for k in 0..3 {
        // The first only touches the ends of the roads: 0 m in it.
        let (x, y) = (149_900 + k * 100, 169_990 + k * 35);
        add(
            format!("f{k}"),
            "FloodZone",
            &format!("ex:risk {k} ;"),
            format!(
                "{LAMBERT}POLYGON(({x} {y}, {0} {y}, {0} {1}, {x} {1}, {x} {y}))",
                x + 100,
                y + 60
            ),
        );
    }
    add(
        "f9".to_owned(),
        "OldZone",
        "",
        "POLYGON((4.3 50.7, 4.5 50.7, 4.5 50.95, 4.3 50.95, 4.3 50.7))".to_owned(),
    );
    for i in 0..parcels {
        let (x, y) = (150_000 + (i % 30) * 10, 170_000 + (i / 30) * 10);
        add(
            format!("p{i}"),
            "Parcel",
            "",
            format!(
                "{LAMBERT}POLYGON(({x} {y}, {0} {y}, {0} {1}, {x} {1}, {x} {y}))",
                x + 10,
                y + 10
            ),
        );
        add(
            format!("a{i}"),
            "Address",
            "",
            format!("POINT({} 50.84)", 4.35 + i as f64 * 1e-5),
        );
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
            let mut row: Vec<String> = r.unwrap().iter().map(|(v, t)| format!("{v}={t}")).collect();
            row.sort();
            row.join(" ")
        })
        .collect();
    out.sort();
    out
}

const ROADS: &str = "?r a ex:Road ; geo:hasGeometry/geo:asWKT ?rg .";
const ZONES: &str = "?f a ex:FloodZone ; geo:hasGeometry/geo:asWKT ?fg .";
const MEET: &str = "FILTER(geof:sfIntersects(?rg, ?fg))";
const MEASURE: &str = "BIND(geof:metricLength(geof:intersection(?rg, ?fg)) AS ?m)";

/// The rows of `group`, the same as those of `sub_select` and without the index, with the join
/// answered from as few pairs of geometries as in the sub-select.
fn check(e: &Engine, group: &str, sub_select: &str) -> Vec<String> {
    let all = format!("SELECT * {{ {group} }}");
    let rows = sorted(e, &all);
    let stats = e.last_spatial_stats();
    let expected = sorted(e, &format!("SELECT * {{ {sub_select} }}"));
    let joined = e.last_spatial_stats();
    assert_eq!(rows, expected, "not the rows of the sub-select: {group}");
    assert_eq!(
        (stats.joins, stats.candidates),
        (joined.joins, joined.candidates),
        "another join than the sub-select's: {group}"
    );
    assert!(stats.joins > 0, "not joined: {group}");
    e.set_spatial_rewrite(false);
    assert_eq!(rows, sorted(e, &all), "other rows with the index: {group}");
    e.set_spatial_rewrite(true);
    rows
}

#[test]
fn a_measure_in_a_bind_leaves_the_join_to_its_classes() {
    let e = engine(300);
    let join = format!("{ROADS} {ZONES} {MEET}");
    let sub = format!("{{ SELECT * {{ {join} }} }}");
    let rows = check(
        &e,
        &format!("{join} {MEASURE} FILTER(?m > 1)"),
        &format!("{sub} {MEASURE} FILTER(?m > 1)"),
    );
    assert_eq!(rows.len(), 12, "{rows:?}");
    // The road ends on the edge of the first zone, 0 m in it.
    let all = check(
        &e,
        &format!("{join} {MEASURE} FILTER(?m >= 0)"),
        &format!("{sub} {MEASURE} FILTER(?m >= 0)"),
    );
    assert!(all.len() > rows.len(), "{all:?}");
    for (group, sub_select) in [
        // All tests in one FILTER, before the BIND and after it.
        (
            format!("{ROADS} {ZONES} {MEASURE} FILTER(?m > 1 && geof:sfIntersects(?rg, ?fg))"),
            format!("{sub} {MEASURE} FILTER(?m > 1)"),
        ),
        // A BIND of the BIND, and one that no test reads.
        (
            format!("{join} {MEASURE} BIND(?m / 10 AS ?t) BIND(STR(?r) AS ?n) FILTER(?t > 1)"),
            format!("{sub} {MEASURE} BIND(?m / 10 AS ?t) BIND(STR(?r) AS ?n) FILTER(?t > 1)"),
        ),
        // The intersection by itself, tested in its turn.
        (
            format!(
                "{join} BIND(geof:intersection(?rg, ?fg) AS ?i) \
                 FILTER(!geof:isEmpty(?i) && geof:metricLength(?i) > 1)"
            ),
            format!(
                "{sub} BIND(geof:intersection(?rg, ?fg) AS ?i) \
                 FILTER(!geof:isEmpty(?i) && geof:metricLength(?i) > 1)"
            ),
        ),
        // More triples after the BIND.
        (
            format!("{join} {MEASURE} ?r ex:lanes ?lanes . FILTER(?m > 1)"),
            format!("{{ SELECT * {{ {join} ?r ex:lanes ?lanes }} }} {MEASURE} FILTER(?m > 1)"),
        ),
        // A test of a pattern, and a measure without a value where there is none.
        (
            format!("{join} {MEASURE} FILTER(?m > 1) FILTER EXISTS {{ ?r ex:lanes 2 }}"),
            format!("{sub} {MEASURE} FILTER(?m > 1) FILTER EXISTS {{ ?r ex:lanes 2 }}"),
        ),
        (
            format!("{join} BIND(1 / 0 AS ?m) FILTER(!BOUND(?m))"),
            format!("{sub} BIND(1 / 0 AS ?m) FILTER(!BOUND(?m))"),
        ),
    ] {
        assert!(!check(&e, &group, &sub_select).is_empty(), "{group}");
    }
}

#[test]
fn an_optional_beside_the_measure_keeps_its_rows() {
    let e = engine(300);
    let join = format!("{ROADS} {ZONES} {MEET}");
    let sub = format!("{{ SELECT * {{ {join} }} }}");
    for optional in [
        // Not every road has a name.
        "OPTIONAL { ?r ex:name ?name }",
        // The optional part tests the measure.
        "OPTIONAL { ?f ex:risk ?risk FILTER(?risk > 1) }",
    ] {
        for (group, sub_select) in [
            (
                format!("{join} {optional} {MEASURE} FILTER(?m > 1)"),
                format!("{sub} {optional} {MEASURE} FILTER(?m > 1)"),
            ),
            (
                format!("{join} {MEASURE} {optional} FILTER(?m > 1)"),
                format!("{sub} {MEASURE} {optional} FILTER(?m > 1)"),
            ),
            (
                format!("{join} {MEASURE} {optional}"),
                format!("{sub} {MEASURE} {optional}"),
            ),
        ] {
            let rows = check(&e, &group, &sub_select);
            assert!(rows.len() >= 12, "{group}: {rows:?}");
            let without = rows
                .iter()
                .filter(|r| !r.contains("name=") && !r.contains("risk="))
                .count();
            assert!(without > 0 && without < rows.len(), "{group}: {rows:?}");
        }
    }
}

#[test]
fn a_bind_read_by_the_rest_of_the_group_stays_where_it_is() {
    let e = engine(300);
    // `?lanes` is the BIND's in the first, and joined with the triple's in the second.
    for (group, rows) in [
        (
            format!("{ROADS} {ZONES} BIND(2 AS ?lanes) {MEASURE} {MEET} FILTER(?m > 1)"),
            12,
        ),
        (
            format!(
                "{ROADS} {ZONES} BIND(2 AS ?lanes) {MEASURE} ?r ex:lanes ?lanes {MEET} FILTER(?m > 1)"
            ),
            4,
        ),
    ] {
        let q = format!("SELECT * {{ {group} }}");
        let found = sorted(&e, &q);
        assert_eq!(found.len(), rows, "{group}");
        e.set_spatial_rewrite(false);
        assert_eq!(found, sorted(&e, &q), "{group}");
        e.set_spatial_rewrite(true);
    }
}

#[test]
fn two_coordinate_systems_give_the_rows_of_the_sub_select() {
    let e = engine(300);
    let zones = "?f a ?class ; geo:hasGeometry/geo:asWKT ?fg . \
                 VALUES ?class { ex:FloodZone ex:OldZone }";
    let join = format!("{ROADS} {zones} {MEET}");
    let sub = format!("{{ SELECT * {{ {join} }} }}");
    let rows = check(
        &e,
        &format!("{join} {MEASURE} FILTER(?m > 1)"),
        &format!("{sub} {MEASURE} FILTER(?m > 1)"),
    );
    // Every road is in the zone in CRS84.
    assert_eq!(rows.iter().filter(|r| r.contains("/f9>")).count(), 12);
}

#[test]
fn classes_the_query_does_not_name_change_nothing() {
    let q = format!("SELECT * {{ {ROADS} {ZONES} {MEET} {MEASURE} FILTER(?m > 1) }}");
    let (few, many) = (engine(3), engine(600));
    assert_eq!(sorted(&few, &q).len(), sorted(&many, &q).len());
    assert_eq!(
        few.last_spatial_stats().candidates,
        many.last_spatial_stats().candidates
    );
}

/// A new value per row of the join stays one, also when more triples multiply the rows.
#[test]
fn a_new_value_per_pair_is_not_one_per_row() {
    let e = engine(0);
    e.load(
        RdfFormat::Turtle,
        "@prefix ex: <http://example.com/> . ex:r5 ex:tag 'a', 'b', 'c' . ex:r6 ex:tag 'a', 'b' ."
            .as_bytes(),
    )
    .unwrap();
    for new in [
        "STRUUID()",
        "UUID()",
        "RAND()",
        "BNODE()",
        "CONCAT(\"n\", STRUUID())",
    ] {
        for tests in [MEET.to_owned(), format!("{MEASURE} {MEET} FILTER(?m > 1)")] {
            let group = format!("{ROADS} {ZONES} BIND({new} AS ?id) ?r ex:tag ?tag . {tests}");
            let q = format!(
                "SELECT (COUNT(*) AS ?rows) (COUNT(DISTINCT ?id) AS ?ids) \
                 (COUNT(DISTINCT CONCAT(STR(?r), STR(?f))) AS ?pairs) {{ {group} }}"
            );
            let found = sorted(&e, &q);
            e.set_spatial_rewrite(false);
            assert_eq!(found, sorted(&e, &q), "{group}");
            e.set_spatial_rewrite(true);
            let count = |name: &str| {
                let at = found[0].find(&format!("{name}=\"")).unwrap() + name.len() + 2;
                found[0][at..]
                    .split('"')
                    .next()
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
            };
            assert_eq!(count("?ids"), count("?pairs"), "{group}: {found:?}");
            assert!(count("?rows") > count("?ids"), "{group}: {found:?}");
        }
    }
}

/// A test of the pairs that a sub-select, an inner group or a `UNION` gives is no second join of
/// all the geometries of the store.
#[test]
fn a_test_of_the_pairs_of_a_sub_select_joins_no_others() {
    let e = engine(300);
    let join = format!("{ROADS} {ZONES} {MEET}");
    let near = "BIND(geof:distance(?rg, ?fg, uom:metre) AS ?d) FILTER(?d < 1)";
    let within = "FILTER(geof:distance(?rg, ?fg, uom:metre) < 5)";
    let pairs = sorted(&e, &format!("SELECT * {{ {join} }}")).len();
    for group in [
        format!("{{ SELECT * {{ {join} }} }} {near}"),
        format!("{{ SELECT DISTINCT ?rg ?fg {{ {join} }} }} {near}"),
        format!("{{ SELECT ?rg ?fg {{ {join} }} ORDER BY ?r }} {near}"),
        format!("{{ SELECT ?rg ?fg (STR(?r) AS ?name) {{ {join} }} }} {near}"),
        format!("{{ SELECT ?rg ?fg {{ {{ SELECT * {{ {join} }} }} }} }} {near}"),
        // The join is in the test outside only, or a distance itself.
        format!("{{ SELECT * {{ {ROADS} {ZONES} }} }} {near} {MEET}"),
        format!("{{ SELECT * {{ {ROADS} {ZONES} {within} }} }} {near}"),
        // Beside more triples, and with an OPTIONAL inside or outside.
        format!("{{ SELECT ?r ?rg ?fg {{ {join} }} }} ?r ex:lanes ?lanes . {near}"),
        format!("{{ SELECT ?r ?rg ?fg {{ {join} }} }} OPTIONAL {{ ?r ex:name ?name }} {near}"),
        format!("{{ SELECT ?rg ?fg ?name {{ {join} OPTIONAL {{ ?r ex:name ?name }} }} }} {near}"),
        // Rows are counted before the test: it stays outside.
        format!("{{ SELECT ?rg ?fg {{ {join} }} ORDER BY ?r ?f LIMIT 9 }} {near}"),
        format!("{{ SELECT ?rg ?fg {{ {join} }} ORDER BY ?r ?f OFFSET 3 }} {near}"),
        format!("{{ SELECT ?rg ?fg (COUNT(*) AS ?n) {{ {join} }} GROUP BY ?rg ?fg }} {near}"),
        // An inner group, and the two of a UNION.
        format!("{{ {join} }} {near}"),
        format!("{{ {join} }} UNION {{ {join} FILTER(STRENDS(STR(?r), \"1\")) }} {near}"),
        format!("{{ {join} }} UNION {{ {ROADS} }} {near}"),
    ] {
        let q = format!("SELECT * {{ {group} }}");
        let rows = sorted(&e, &q);
        let stats = e.last_spatial_stats();
        assert!(!rows.is_empty(), "{group}");
        assert!(
            stats.candidates <= 3 * pairs,
            "{} pairs, of {pairs} in the sub-select: {group}",
            stats.candidates
        );
        e.set_spatial_rewrite(false);
        assert_eq!(rows, sorted(&e, &q), "other rows with the index: {group}");
        e.set_spatial_rewrite(true);
    }
}

/// A geometry that a sub-select leaves unbound comes from the rest of the group, so the test
/// stays there; and a variable that it doesn't return is another than the one outside.
#[test]
fn a_test_stays_outside_a_sub_select_that_does_not_give_both() {
    let e = engine(30);
    for group in [
        format!(
            "{{ SELECT ?r ?rg {{ {ROADS} {ZONES} {MEET} }} }} {ZONES} FILTER(geof:distance(?rg, ?fg, uom:metre) < 1)"
        ),
        format!(
            "{{ SELECT ?r ?rg ?fg {{ {ROADS} OPTIONAL {{ ?z a ex:FloodZone ; ex:risk 1 ; \
             geo:hasGeometry/geo:asWKT ?fg . {MEET} }} }} }} {ZONES} {MEET}"
        ),
        format!("{{ {ROADS} }} UNION {{ {ROADS} {ZONES} }} {ZONES} {MEET}"),
        format!(
            "{{ SELECT ?rg ?fg {{ {ROADS} {ZONES} }} }} MINUS {{ ?z ex:risk 1 ; geo:hasGeometry/geo:asWKT ?fg }} {MEET}"
        ),
    ] {
        let q = format!("SELECT * {{ {group} }}");
        let rows = sorted(&e, &q);
        assert!(!rows.is_empty(), "{group}");
        e.set_spatial_rewrite(false);
        assert_eq!(rows, sorted(&e, &q), "{group}");
        e.set_spatial_rewrite(true);
    }
}
