//! Spatial joins on a geometry a `BIND` computes (#1796): `BIND(geof:buffer(?a, 500, uom:metre)
//! AS ?b) FILTER(geof:sfWithin(?w, ?b))` computes each buffer once and probes the spatial index
//! with it, with the same answers as testing every pair.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = r#"
PREFIX ex: <http://example.com/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX st: <http://w3id.org/tripletrail/st#>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
"#;

/// 30 x 30 points about 50 m apart, each a feature with a blank geometry node, and six lines
/// across them, one far away; `extra` is more Turtle.
fn engine(extra: &str) -> Engine {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..30 {
        for j in 0..30 {
            let (x, y) = (4.4 + i as f64 * 0.0007, 50.8 + j as f64 * 0.00045);
            ttl += &format!(
                "ex:p{i}_{j} a ex:Spot ; ex:row {j} ; \
                 geo:hasGeometry [ geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral ] .\n"
            );
        }
    }
    for k in 0..6 {
        let y = 50.801 + k as f64 * 0.0021 + if k == 5 { 1.0 } else { 0.0 };
        ttl += &format!(
            "ex:r{k} a ex:River ; ex:width {k} ; geo:hasGeometry ex:rg{k} .\n\
             ex:rg{k} geo:asWKT \"LINESTRING(4.401 {y}, 4.407 {}, 4.415 {y})\"^^geo:wktLiteral .\n",
            y + 0.0008
        );
    }
    ttl += extra;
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
                .map(|(v, t)| format!("{v}={t}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    out.sort();
    out
}

/// The number of rows, the same with and without the spatial rewrite, and the joins the
/// rewrite answered.
fn check(e: &Engine, q: &str) -> (usize, usize) {
    e.set_spatial_rewrite(false);
    let scan = sorted(e, q);
    e.set_spatial_rewrite(true);
    let joined = sorted(e, q);
    assert_eq!(scan, joined, "different results for {q}");
    (joined.len(), e.last_spatial_stats().joins)
}

const RIVERS: &str = "?r a ex:River ; ex:width ?width ; geo:hasGeometry/geo:asWKT ?rw .";
const SPOTS: &str = "?s a ex:Spot ; ex:row ?row ; geo:hasGeometry/geo:asWKT ?w .";
const BUFFER: &str = "BIND(geof:buffer(?rw, 60, uom:metre) AS ?buf)";

#[test]
fn a_buffer_made_with_bind_probes_the_index() {
    let e = engine("");
    for q in [
        // The BIND before the other side, after both sides, and the arguments the other way.
        format!("SELECT ?r ?s {{ {RIVERS} {BUFFER} {SPOTS} FILTER(geof:sfWithin(?w, ?buf)) }}"),
        format!("SELECT ?r ?s {{ {SPOTS} {RIVERS} {BUFFER} FILTER(geof:sfWithin(?w, ?buf)) }}"),
        format!("SELECT ?r ?s {{ {RIVERS} {BUFFER} {SPOTS} FILTER(geof:sfContains(?buf, ?w)) }}"),
        // The buffer and the line are read above the join.
        format!("SELECT * {{ {RIVERS} {BUFFER} {SPOTS} FILTER(geof:sfWithin(?w, ?buf)) }}"),
        // Another BIND on top, tests of both sides, and a distance to the buffer.
        format!(
            "SELECT ?r ?s ?d {{ {RIVERS} {BUFFER} {SPOTS} \
             BIND(geof:distance(?w, ?rw, uom:metre) AS ?d) \
             FILTER(geof:sfWithin(?w, ?buf) && ?width > 1 && ?row < 20) }}"
        ),
        format!(
            "SELECT ?r ?s {{ {RIVERS} {BUFFER} {SPOTS} \
             FILTER(geof:distance(?w, ?buf, uom:metre) < 30) }}"
        ),
        // The buffer of a constant distance bound before it, and one of the st: functions.
        format!(
            "SELECT ?r ?s {{ {RIVERS} BIND(60 AS ?m) BIND(geof:buffer(?rw, ?m, uom:metre) AS ?buf) \
             {SPOTS} FILTER(geof:sfWithin(?w, ?buf)) }}"
        ),
        format!(
            "SELECT ?r ?s {{ {RIVERS} BIND(st:ST_Envelope(?rw) AS ?buf) {SPOTS} \
             FILTER(geof:sfIntersects(?w, ?buf)) }}"
        ),
    ] {
        let (rows, joins) = check(&e, &q);
        assert!(rows > 50, "{rows} rows for {q}");
        assert_eq!(joins, 1, "not joined: {q}");
    }
}

#[test]
fn a_buffer_written_in_the_filter_probes_the_index() {
    let e = engine("");
    const CALL: &str = "geof:buffer(?rw, 60, uom:metre)";
    for (q, joined) in [
        (
            format!("SELECT ?r ?s {{ {SPOTS} {RIVERS} FILTER(geof:sfWithin(?w, {CALL})) }}"),
            1,
        ),
        (
            format!("SELECT * {{ {RIVERS} {SPOTS} FILTER(geof:sfContains({CALL}, ?w)) }}"),
            1,
        ),
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} FILTER(geof:distance(?w, {CALL}, uom:metre) < 30) }}"
            ),
            1,
        ),
        // A call in a call, the bound and the test of a side in the same FILTER.
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} FILTER(?width > 1 && ?row < 20 && \
                 geof:sfIntersects(?w, geof:envelope({CALL}))) }}"
            ),
            1,
        ),
        // The second of two such tests stays in the FILTER, with its call.
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} FILTER(geof:sfWithin(?w, {CALL}) && \
                 geof:sfWithin(?w, geof:buffer(?rw, 50, uom:metre))) }}"
            ),
            1,
        ),
        // Calls on both sides (#2438).
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} \
                 FILTER(geof:sfIntersects(geof:buffer(?w, 20, uom:metre), {CALL})) }}"
            ),
            1,
        ),
        // Under a NOT or an OR, left to the FILTER.
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} FILTER(!geof:sfWithin(?w, {CALL}) || ?row = 3) }}"
            ),
            0,
        ),
    ] {
        let (rows, joins) = check(&e, &q);
        assert!(rows > 50, "{rows} rows for {q}");
        assert_eq!(joins, joined, "{q}");
    }
}

#[test]
fn rows_whose_buffer_fails_do_not_join() {
    // A river whose geometry is no geometry has no buffer: its variable is unbound, and the
    // test an error.
    let e = engine(
        "ex:bad a ex:River ; ex:width 9 ; geo:hasGeometry [ geo:asWKT \"LINE(1)\"^^geo:wktLiteral ] .",
    );
    let q = format!("SELECT ?r ?s {{ {RIVERS} {BUFFER} {SPOTS} FILTER(geof:sfWithin(?w, ?buf)) }}");
    let written = format!(
        "SELECT ?r ?s {{ {RIVERS} {SPOTS} FILTER(geof:sfWithin(?w, geof:buffer(?rw, 60, uom:metre))) }}"
    );
    for q in [q, written] {
        let (rows, joins) = check(&e, &q);
        assert!(rows > 50);
        assert_eq!(joins, 1);
    }
}

#[test]
fn a_side_with_blank_nodes_joins_on_the_buffer_alone() {
    let e = engine("");
    // ?g is a blank node for the spots here, on the side the buffers are made of.
    let q = "SELECT ?s ?r { ?s a ex:Spot ; ex:row 3 ; geo:hasGeometry ?g . ?g geo:asWKT ?w . \
             BIND(geof:buffer(?w, 60, uom:metre) AS ?buf) \
             ?r a ex:River ; geo:hasGeometry/geo:asWKT ?rw . FILTER(geof:sfIntersects(?rw, ?buf)) }";
    let (rows, joins) = check(&e, q);
    assert!(rows > 5, "{rows}");
    assert_eq!(joins, 1);
}

#[test]
fn the_other_shapes_keep_their_answers() {
    let e = engine("");
    for q in [
        // The BIND under an OPTIONAL, in a sub-select, one that isn't a geometry function, one
        // of both sides' geometries, and a relation that also holds far away.
        format!(
            "SELECT ?r ?s {{ {SPOTS} OPTIONAL {{ {RIVERS} {BUFFER} }} FILTER(geof:sfWithin(?w, ?buf)) }}"
        ),
        format!(
            "SELECT ?r ?s {{ {{ SELECT ?r ?buf {{ {RIVERS} {BUFFER} }} }} {SPOTS} FILTER(geof:sfWithin(?w, ?buf)) }}"
        ),
        format!(
            "SELECT ?r ?s {{ {RIVERS} BIND(IF(?width > 2, ?rw, ?none) AS ?buf) {SPOTS} FILTER(geof:sfIntersects(?w, ?buf)) }}"
        ),
        format!(
            "SELECT ?r ?s {{ {RIVERS} {SPOTS} BIND(geof:union(?w, ?rw) AS ?buf) FILTER(geof:sfWithin(?w, ?buf)) }}"
        ),
        format!(
            "SELECT (COUNT(*) AS ?n) {{ {RIVERS} {BUFFER} {SPOTS} FILTER(geof:sfDisjoint(?w, ?buf)) }}"
        ),
        // Two joins, the second on the line itself, and an exists test after the join.
        format!(
            "SELECT ?r ?s ?q {{ {RIVERS} {BUFFER} {SPOTS} ?q a ex:River ; geo:hasGeometry/geo:asWKT ?qw . \
             FILTER(geof:sfWithin(?w, ?buf) && geof:distance(?w, ?qw, uom:metre) < 80) }}"
        ),
        format!(
            "SELECT ?r ?s {{ {RIVERS} {BUFFER} {SPOTS} FILTER(geof:sfWithin(?w, ?buf)) \
             FILTER NOT EXISTS {{ ?s ex:row 4 }} }}"
        ),
    ] {
        check(&e, &q);
    }
}

/// Rows past which a side was left to the evaluator, by the estimate; the join on term ids
/// takes any number of them (#2438). Here small sides go that way too: nothing reads the
/// computed geometry but the test, or both sides compute theirs.
#[test]
fn a_computed_side_is_joined_on_term_ids() {
    let e =
        engine("ex:x a ex:River ; ex:width 9 ; geo:hasGeometry [ geo:asWKT \"no geometry\" ] .\n");
    let near = "st:ST_Buffer(?rw, 0.0005)";
    for (q, joins) in [
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} BIND({near} AS ?b) FILTER(geof:sfWithin(?w, ?b)) }}"
            ),
            1,
        ),
        (
            format!("SELECT ?r ?s {{ {RIVERS} {SPOTS} FILTER(geof:sfWithin(?w, {near})) }}"),
            1,
        ),
        // The BIND between the triples of its side, and tests of either side.
        (
            format!(
                "SELECT ?r ?s {{ ?r geo:hasGeometry/geo:asWKT ?rw . BIND({near} AS ?b) ?r a ex:River ; ex:width ?width . {SPOTS} \
                  FILTER(geof:sfWithin(?w, ?b) && ?width > 1 && ?row < 20) }}"
            ),
            1,
        ),
        // A call that reads two variables of the row, and one of a call.
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} FILTER(geof:sfWithin(?w, st:ST_Buffer(?rw, ?width))) }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} FILTER(geof:sfContains(st:ST_Envelope(st:ST_Buffer(?rw, 0.0003)), ?w)) }}"
            ),
            1,
        ),
        // Both sides computed, by a BIND, in the test, and read by the SELECT.
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} FILTER(geof:sfIntersects({near}, st:ST_Buffer(?w, 0.0001))) }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT * {{ {RIVERS} {SPOTS} BIND({near} AS ?b) BIND(st:ST_Buffer(?w, 0.0001) AS ?c) FILTER(geof:sfIntersects(?b, ?c)) }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} FILTER(geof:distance(st:ST_Centroid(?rw), st:ST_Centroid(?w), uom:metre) < 200) }}"
            ),
            1,
        ),
        // A BIND that another one reads.
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} BIND(st:ST_Transform(?rw, 31370) AS ?t) BIND(st:ST_Buffer(?t, 50) AS ?b) \
                  FILTER(geof:sfIntersects(?b, st:ST_Transform(?w, 31370))) }}"
            ),
            1,
        ),
        // Another coordinate system.
        (
            format!(
                "SELECT ?r ?s {{ {RIVERS} {SPOTS} FILTER(geof:sfIntersects(st:ST_Transform(?w, 31370), st:ST_Buffer(st:ST_Transform(?rw, 31370), 50))) }}"
            ),
            1,
        ),
    ] {
        let (rows, answered) = check(&e, &q);
        assert!(rows > 0, "{q}");
        assert_eq!(answered, joins, "{q}");
    }
}

/// A chain of `BIND`s, also where something else reads a geometry of its middle (#2438).
#[test]
fn a_chain_of_binds_keeps_what_else_is_read() {
    let e = engine("");
    let (en, m) = (
        "BIND(st:ST_Envelope(?rw) AS ?en)",
        "BIND(st:ST_Buffer(?en, 0.0005) AS ?m)",
    );
    let three = "BIND(st:ST_Centroid(?en) AS ?c) BIND(st:ST_Buffer(?c, 0.002) AS ?m)";
    let within = "FILTER(geof:sfWithin(?w, ?m))";
    for q in [
        format!("SELECT ?r ?s {{ {RIVERS} {en} {m} {SPOTS} {within} }}"),
        format!("SELECT ?r ?s ?en {{ {RIVERS} {en} {m} {SPOTS} {within} }}"),
        format!("SELECT ?r ?s ?en ?m {{ {RIVERS} {en} {m} {SPOTS} {within} }}"),
        format!("SELECT * {{ {RIVERS} {en} {m} {SPOTS} {within} }}"),
        format!(
            "SELECT ?r ?s {{ {RIVERS} {en} {m} {SPOTS} FILTER(geof:sfWithin(?w, ?m) && st:ST_XMin(?en) > 0) }}"
        ),
        format!("SELECT ?r ?s ?en {{ {RIVERS} {en} {three} {SPOTS} {within} }}"),
        format!("SELECT ?r ?s ?c {{ {RIVERS} {en} {three} {SPOTS} {within} }}"),
        format!("SELECT ?r ?s ?en ?c ?m {{ {RIVERS} {en} {three} {SPOTS} {within} }}"),
        // The middle of either side's chain, where both sides are computed: on term ids.
        format!(
            "SELECT ?r ?s ?en ?sc {{ {RIVERS} {en} {m} {SPOTS} BIND(st:ST_Centroid(?w) AS ?sc) \
             BIND(st:ST_Buffer(?sc, 0.0001) AS ?sb) FILTER(geof:sfIntersects(?sb, ?m)) }}"
        ),
        format!(
            "SELECT ?r ?s ?en ?c ?sc ?sb {{ {RIVERS} {en} {three} {SPOTS} BIND(st:ST_Centroid(?w) AS ?sc) \
             BIND(st:ST_Buffer(?sc, 0.0001) AS ?sb) FILTER(geof:sfIntersects(?sb, ?m)) }}"
        ),
    ] {
        let (rows, joins) = check(&e, &q);
        assert!(rows > 0, "{q}");
        assert_eq!(joins, 1, "{q}");
    }
}

/// A geometry that a sub-select computes, or a service gives (#2438), probes the index too.
#[test]
fn a_geometry_of_a_sub_select_or_a_service_probes_the_index() {
    let e = engine("");
    for (q, joins) in [
        (
            format!(
                "SELECT ?r ?s {{ {{ SELECT ?r (st:ST_Buffer(?rw, 0.0005) AS ?b) {{ {RIVERS} }} }} {SPOTS} FILTER(geof:sfWithin(?w, ?b)) }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?s ?b {{ {{ SELECT (st:ST_Envelope(st:ST_Union(?rw)) AS ?b) {{ {RIVERS} FILTER(?width < 3) }} }} {SPOTS} FILTER(geof:sfWithin(?w, ?b)) }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?r ?s ?width {{ {{ SELECT ?r (st:ST_Buffer(?rw, 0.0005) AS ?b) {{ {RIVERS} }} ORDER BY ?r LIMIT 2 }} ?r ex:width ?width . {SPOTS} FILTER(geof:sfWithin(?w, ?b)) }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?cell (COUNT(*) AS ?n) {{ SERVICE <http://w3id.org/tripletrail/st> {{ [] st:function st:ST_SquareGrid ; st:size 0.005 ; \
                  st:bounds \"POLYGON((4.4 50.8, 4.43 50.8, 4.43 50.82, 4.4 50.82, 4.4 50.8))\"^^geo:wktLiteral ; st:geom ?cell }} \
                  {SPOTS} FILTER(geof:sfWithin(?w, ?cell)) }} GROUP BY ?cell"
            ),
            1,
        ),
        // Sub-selects without rows, and one that a LATERAL gives the values of each row.
        (
            format!(
                "SELECT ?r ?s {{ {{ SELECT ?r (st:ST_Buffer(?rw, 0.0005) AS ?b) {{ {RIVERS} FILTER(?width > 99) }} }} {SPOTS} FILTER(geof:sfWithin(?w, ?b)) }}"
            ),
            1,
        ),
        (
            format!(
                "SELECT ?r ?s {{ ?r a ex:River LATERAL {{ {{ SELECT ?r (st:ST_Buffer(?rw, 0.0005) AS ?b) {{ {RIVERS} }} LIMIT 1 }} {SPOTS} FILTER(geof:sfWithin(?w, ?b)) }} }}"
            ),
            0,
        ),
    ] {
        let (rows, answered) = check(&e, &q);
        assert!(rows > 0 || q.contains("> 99"), "{q}");
        assert_eq!(answered, joins, "{q}");
    }
}
