//! The direction a ring is drawn in has no meaning in WKT and Simple Features: every aggregate and
//! overlay gives the same area for a set of polygons however their rings are drawn (#2310, #2275).
//! The expected areas are those of GEOS 3.14.

use oxigraph::sparql::QueryResults;
use tripletrail::Engine;

type Ring = Vec<[f64; 2]>;

/// Polygons as their rings, the outer one first, and the area of their union.
fn cases() -> Vec<(&'static str, Vec<Vec<Ring>>, f64)> {
    let square = |x: f64, y: f64, size: f64| {
        let (a, b) = (x + size, y + size);
        vec![[x, y], [a, y], [a, b], [x, b], [x, y]]
    };
    vec![
        (
            "apart",
            vec![vec![square(0., 0., 10.)], vec![square(40., 0., 10.)]],
            200.,
        ),
        (
            "two that overlap and one apart",
            vec![
                vec![square(0., 0., 10.)],
                vec![square(5., 5., 10.)],
                vec![square(40., 0., 10.)],
            ],
            275.,
        ),
        (
            "a hole and one apart",
            vec![
                vec![square(0., 0., 10.), square(2., 2., 2.)],
                vec![square(40., 0., 10.)],
            ],
            196.,
        ),
        (
            "a hole that another covers in part",
            vec![
                vec![square(0., 0., 100.), square(40., 40., 20.)],
                vec![square(50., 50., 100.)],
            ],
            17_200.,
        ),
        (
            "an island in a lake",
            vec![
                vec![square(0., 0., 10.), square(2., 2., 6.)],
                vec![square(3., 3., 4.)],
            ],
            80.,
        ),
        (
            "two holes, of which one touches the other",
            vec![vec![
                square(0., 0., 20.),
                square(2., 2., 4.),
                square(6., 6., 4.),
            ]],
            368.,
        ),
        (
            "one twice",
            vec![vec![square(0., 0., 10.)], vec![square(0., 0., 10.)]],
            100.,
        ),
        (
            "side by side",
            vec![vec![square(0., 0., 10.)], vec![square(10., 0., 10.)]],
            200.,
        ),
    ]
}

/// Every choice of rings to draw the other way round.
fn directions(polygons: &[Vec<Ring>]) -> Vec<Vec<Vec<Ring>>> {
    let rings: usize = polygons.iter().map(Vec::len).sum();
    (0..1u32 << rings)
        .map(|reversed| {
            let mut n = 0;
            polygons
                .iter()
                .map(|polygon| {
                    let turn = |ring: &Ring| {
                        let mut ring = ring.clone();
                        if reversed >> n & 1 == 1 {
                            ring.reverse();
                        }
                        n += 1;
                        ring
                    };
                    polygon.iter().map(turn).collect()
                })
                .collect()
        })
        .collect()
}

/// The text of a polygon after its keyword.
fn text(polygon: &[Ring]) -> String {
    let ring = |r: &Ring| {
        let points: Vec<String> = r.iter().map(|[x, y]| format!("{x} {y}")).collect();
        format!("({})", points.join(","))
    };
    let rings: Vec<String> = polygon.iter().map(ring).collect();
    format!("({})", rings.join(","))
}

fn numbers(engine: &Engine, select: &str, body: &str) -> Vec<f64> {
    let query = format!(
        "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
         PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
         PREFIX st: <http://w3id.org/tripletrail/st#>
         SELECT {select} {{ {body} }}"
    );
    let QueryResults::Solutions(mut rows) = engine.query(&query).unwrap() else {
        panic!()
    };
    let row = rows.next().unwrap().unwrap();
    row.values()
        .iter()
        .enumerate()
        .map(|(i, v)| match v {
            Some(oxigraph::model::Term::Literal(l)) => l.value().parse().unwrap(),
            v => panic!("column {i}: {v:?} for {query}"),
        })
        .collect()
}

#[test]
fn no_union_depends_on_the_direction_of_a_ring() {
    let engine = Engine::new_tripletrail();
    let area = |f: &str| format!("(st:ST_Area({f}(?g)) AS ?{})", f.replace(':', "_"));
    let unions = [
        "geof:aggUnion",
        "st:ST_UnionAgg",
        "st:ST_MemUnion",
        "st:ST_CoverageUnion",
    ];
    let others = [
        "geof:aggConvexHull",
        "geof:aggConcaveHull",
        "geof:aggBoundingBox",
        "geof:aggBoundingCircle",
    ];
    let aggregates: String = unions.iter().chain(&others).map(|f| area(f)).collect();
    let aggregates = format!(
        "{aggregates} (st:ST_X(geof:aggCentroid(?g)) AS ?x) (st:ST_Y(geof:aggCentroid(?g)) AS ?y)"
    );
    for (name, polygons, expected) in cases() {
        let mut first: Option<(Vec<f64>, Vec<f64>)> = None;
        for polygons in directions(&polygons) {
            let texts: Vec<String> = polygons.iter().map(|p| text(p)).collect();
            let values: String = texts
                .iter()
                .map(|t| format!("\"POLYGON{t}\"^^geo:wktLiteral "))
                .collect();
            let of_group = numbers(&engine, &aggregates, &format!("VALUES ?g {{ {values} }}"));
            for (f, area) in unions.iter().zip(&of_group) {
                assert!(
                    (area - expected).abs() < 1e-5,
                    "{name}: {f} {area} of {texts:?}"
                );
            }

            // The set as one geometry, against a square that meets some of it.
            let multi = format!("\"MULTIPOLYGON({})\"^^geo:wktLiteral", texts.join(","));
            let parts: Vec<String> = texts.iter().map(|t| format!("POLYGON{t}")).collect();
            let collection = format!(
                "\"GEOMETRYCOLLECTION({})\"^^geo:wktLiteral",
                parts.join(",")
            );
            let first_part = format!("\"POLYGON{}\"^^geo:wktLiteral", texts[0]);
            let of_one = numbers(
                &engine,
                "(st:ST_Area(st:ST_UnaryUnion(?m)) AS ?a1) (st:ST_Area(st:ST_UnaryUnion(?c)) AS ?a2)
                 (st:ST_Area(geof:union(?p, ?s)) AS ?b1) (st:ST_Area(geof:intersection(?p, ?s)) AS ?b2)
                 (st:ST_Area(geof:difference(?p, ?s)) AS ?b3) (st:ST_Area(geof:symDifference(?p, ?s)) AS ?b4)
                 (st:ST_Area(st:ST_Buffer(?p, 1)) AS ?b5) (st:ST_Area(st:ST_Buffer(?p, -0.5)) AS ?b6)
                 (st:ST_Area(st:ST_BuildArea(?p)) AS ?b7) (st:ST_Area(st:ST_MinkowskiSum(?p, ?s)) AS ?b8)
                 (st:ST_X(st:ST_Centroid(?p)) AS ?b9) (st:ST_Area(?p) AS ?b10)",
                &format!(
                    "BIND({multi} AS ?m) BIND({collection} AS ?c) BIND({first_part} AS ?p)
                     BIND(\"POLYGON((1 1,1 7,7 7,7 1,1 1),(3 3,5 3,5 5,3 5,3 3))\"^^geo:wktLiteral AS ?s)"
                ),
            );
            for area in &of_one[..2] {
                assert!(
                    (area - expected).abs() < 1e-5,
                    "{name}: {area} of {texts:?}"
                );
            }
            // Nothing else depends on it either.
            let (group, one) = first.get_or_insert_with(|| (of_group.clone(), of_one.clone()));
            for (a, b) in of_group
                .iter()
                .chain(&of_one)
                .zip(group.iter().chain(one.iter()))
            {
                assert!(
                    (a - b).abs() < 1e-5,
                    "{name}: {texts:?}\n{of_group:?}\n{group:?}\n{of_one:?}\n{one:?}"
                );
            }
        }
    }
}
