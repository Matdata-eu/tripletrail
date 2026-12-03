use oxigraph::model::{GraphName, Literal, NamedNode, Quad};
use oxigraph::sparql::QueryResults;
use std::sync::Arc;
use tripletrail::{Engine, QueryOptions};
const EX: &str = "https://example.org/bench#";
fn ex(l: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{EX}{l}"))
}
#[test]
#[ignore]
fn perf() {
    let a = NamedNode::new_unchecked("http://www.w3.org/1999/02/22-rdf-syntax-ns#type");
    let geo =
        |l: &str| NamedNode::new_unchecked(format!("http://www.opengis.net/ont/geosparql#{l}"));
    let mut q = Vec::new();
    let offers = 200_000usize;
    let products = offers / 20;
    for p in 0..products {
        let s = ex(&format!("product{p}"));
        q.push(Quad::new(
            s.clone(),
            a.clone(),
            ex("Product"),
            GraphName::DefaultGraph,
        ));
        q.push(Quad::new(
            s.clone(),
            ex("label"),
            Literal::new_simple_literal(format!("product {p}")),
            GraphName::DefaultGraph,
        ));
    }
    let mut x = 12345u64;
    let mut rnd = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for o in 0..offers {
        let g: GraphName = ex(&format!("graph{}", o % 10)).into();
        let s = ex(&format!("offer{o}"));
        q.push(Quad::new(s.clone(), a.clone(), ex("Offer"), g.clone()));
        q.push(Quad::new(
            s.clone(),
            ex("product"),
            ex(&format!("product{}", rnd() % products as u64)),
            g.clone(),
        ));
        q.push(Quad::new(
            s.clone(),
            ex("price"),
            Literal::from((rnd() % 500) as i64),
            g.clone(),
        ));
        let gn = ex(&format!("offer{o}-g"));
        q.push(Quad::new(
            s.clone(),
            geo("hasGeometry"),
            gn.clone(),
            g.clone(),
        ));
        let (px, py) = (
            2.5 + (rnd() % 48000) as f64 / 10000.0,
            49.4 + (rnd() % 42000) as f64 / 10000.0,
        );
        q.push(Quad::new(
            gn,
            geo("asWKT"),
            Literal::new_typed_literal(format!("POINT({px:.5} {py:.5})"), geo("wktLiteral")),
            g,
        ));
    }
    let e = Engine::new_tripletrail();
    e.load_quads(q).unwrap();
    e.set_union_default_graph(std::env::var("NOUNION").is_err());
    e.warm_up();
    if let tripletrail::store::Dataset::TripleTrail(st) = e.store() {
        st.snapshot().warm_string_ranks(1 << 24);
    }
    std::thread::sleep(std::time::Duration::from_secs(3));
    let hidden: Vec<_> = (0..offers)
        .filter(|o| (o / 3) % 2 == 0)
        .map(|o| ex(&format!("offer{o}")).into())
        .collect();
    let rows = Arc::new(e.row_filter(&hidden, true, &[], &[]).unwrap());
    let pre = format!(
        "PREFIX ex: <{EX}>\nPREFIX geo: <http://www.opengis.net/ont/geosparql#>\nPREFIX geof: <http://www.opengis.net/def/function/geosparql/>\nPREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>\n"
    );
    let queries = [
        (
            "labels-text",
            r#"SELECT ?prod ?l WHERE { ?prod a ex:Product ; ex:label ?l FILTER(STRSTARTS(?l, "product 12")) } ORDER BY ?prod"#,
        ),
        (
            "geo-near",
            r#"SELECT ?o WHERE { ?o a ex:Offer ; geo:hasGeometry ?g . ?g geo:asWKT ?w FILTER(geof:distance(?w, "POINT(4.35 50.85)"^^geo:wktLiteral, uom:metre) < 5000) } ORDER BY ?o"#,
        ),
        (
            "geo-in-box",
            r#"SELECT (COUNT(?o) AS ?n) WHERE { ?o a ex:Offer ; geo:hasGeometry ?g . ?g geo:asWKT ?w FILTER(geof:sfWithin(?w, "POLYGON((4.2 50.7, 4.6 50.7, 4.6 51.0, 4.2 51.0, 4.2 50.7))"^^geo:wktLiteral)) }"#,
        ),
    ];
    let only = std::env::var("ONLY").ok();
    let custom = std::env::var("Q").ok();
    let queries: Vec<(&str, &str)> = match &custom {
        Some(c) => vec![("custom", c.as_str())],
        None => queries.to_vec(),
    };
    for (name, qq) in queries {
        if only.as_deref().is_some_and(|o| o != name) {
            continue;
        }
        for (label, r) in [("open", None), ("visible", Some(rows.clone()))] {
            let mut times = Vec::new();
            let mut n = 0;
            for _ in 0..int_env() {
                let t = std::time::Instant::now();
                let QueryResults::Solutions(s) = e
                    .query_with_options(
                        &format!("{pre}{qq}"),
                        QueryOptions {
                            rows: r.clone(),
                            ..Default::default()
                        },
                    )
                    .unwrap()
                else {
                    panic!()
                };
                n = s.count();
                times.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            eprintln!(
                "{name} {label}: median {:.3} ms rows {n}",
                times[times.len() / 2]
            );
        }
    }
}
fn int_env() -> usize {
    std::env::var("RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(9)
}
