//! `FILTER(?x = ?y)` between parts of a pattern that share no variable, on literal values
//! (#1479): a join on a value key (`1` meets `1.0`, an instant meets itself in another time
//! zone), not a cross product filtered pair by pair. The answers are those of the cross
//! product, which `#pragma tt.equality-rewrite off` gives.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = "PREFIX ex: <http://example.com/>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
";

/// Values whose `=` is the tricky part: numbers of every type, `-0`, NaN, big integers,
/// strings with and without a language, booleans, dates and times with and without a time
/// zone, durations of the three types, ill-typed and unknown literals, IRIs and blank nodes.
const VALUES: &[&str] = &[
    "<http://example.com/a>",
    "_:b",
    "\"a\"",
    "\"a\"^^xsd:string",
    "\"a\"@en",
    "\"a\"@fr",
    "\"1\"",
    "1",
    "1.0",
    "\"01\"^^xsd:int",
    "\"1\"^^xsd:byte",
    "\"1\"^^xsd:double",
    "\"1.0E0\"^^xsd:float",
    "\"0\"^^xsd:double",
    "\"-0\"^^xsd:double",
    "\"-0.0\"^^xsd:float",
    "0",
    "\"NaN\"^^xsd:double",
    "\"INF\"^^xsd:float",
    "\"0.1\"^^xsd:decimal",
    "\"0.10\"^^xsd:decimal",
    "\"0.1\"^^xsd:double",
    "\"0.1\"^^xsd:float",
    "9007199254740993",
    "\"9007199254740992\"^^xsd:float",
    "\"16777217\"^^xsd:integer",
    "\"16777216\"^^xsd:float",
    "true",
    "\"1\"^^xsd:boolean",
    "\"false\"^^xsd:boolean",
    "\"2020-01-01T00:00:00Z\"^^xsd:dateTime",
    "\"2020-01-01T01:00:00+01:00\"^^xsd:dateTime",
    "\"2020-01-01T00:00:00.000Z\"^^xsd:dateTime",
    "\"2020-01-01T00:00:00\"^^xsd:dateTime",
    "\"2020-01-01T00:00:00.0\"^^xsd:dateTime",
    "\"2020-01-01T00:00:00Z\"^^xsd:dateTimeStamp",
    "\"2020-01-01\"^^xsd:date",
    "\"2020-01-01Z\"^^xsd:date",
    "\"2020-01-01+00:00\"^^xsd:date",
    "\"2020-01-02+14:00\"^^xsd:date",
    "\"12:00:00Z\"^^xsd:time",
    "\"13:00:00+01:00\"^^xsd:time",
    "\"12:00:00\"^^xsd:time",
    "\"P1Y\"^^xsd:duration",
    "\"P12M\"^^xsd:yearMonthDuration",
    "\"PT0S\"^^xsd:dayTimeDuration",
    "\"P0M\"^^xsd:yearMonthDuration",
    "\"2020\"^^xsd:gYear",
    "\"2020Z\"^^xsd:gYear",
    "\"abc\"^^xsd:integer",
    "\"300\"^^xsd:byte",
    "\"x\"^^<http://example.com/type>",
    "\"POINT(1 2)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>",
];

/// Every value of [`VALUES`] once as an `ex:k` of a left item and once as an `ex:k2` of a
/// right item, with an `ex:name` on each right item for the `||` form.
fn mixed() -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n",
    );
    // Integers and decimals of the same values, compared exactly, whatever their conversions
    // to floating point.
    let mut n: i64 = 1479;
    let mut values: Vec<String> = VALUES.iter().map(|v| (*v).to_owned()).collect();
    for _ in 0..40 {
        n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1) >> 10;
        let i = n % (1 << 54);
        values.push(i.to_string());
        values.push(format!("{i}.0"));
    }
    for (i, v) in values.iter().enumerate() {
        ttl.push_str(&format!("ex:l{i} ex:k {v} .\n"));
        ttl.push_str(&format!("ex:r{i} ex:k2 {v} ; ex:name \"{i}\" .\n"));
    }
    ttl
}

fn rows(e: &Engine, q: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = e.query(q).unwrap() else {
        panic!("not a SELECT: {q}")
    };
    let mut out: Vec<String> = s
        .map(|r| {
            let r = r.unwrap();
            let mut cells: Vec<String> = r
                .iter()
                .map(|(v, t)| match t {
                    // Blank nodes are named afresh by every run.
                    tripletrail::oxigraph::model::Term::BlankNode(_) => format!("{v}=_"),
                    t => format!("{v}={t}"),
                })
                .collect();
            cells.sort();
            cells.join(" ")
        })
        .collect();
    out.sort();
    out
}

/// The rows of `q` with the rewrite, checked against those of the cross product; how many.
fn check(e: &Engine, q: &str) -> usize {
    let q = format!("{PREFIXES}{q}");
    let product = rows(e, &format!("#pragma tt.equality-rewrite off\n{q}"));
    // Each executor computes the keys: the id executor, and the evaluator.
    for keyed in [
        rows(e, &q),
        rows(e, &format!("#pragma tt.executor spareval\n{q}")),
    ] {
        compare(&q, &product, &keyed);
    }
    product.len()
}

fn compare(q: &str, product: &[String], keyed: &[String]) {
    if product != keyed {
        let missing: Vec<_> = product.iter().filter(|r| !keyed.contains(r)).collect();
        let extra: Vec<_> = keyed.iter().filter(|r| !product.contains(r)).collect();
        panic!(
            "the rewrite changed the answer of {q}: {} rows instead of {}\nmissing: {missing:#?}\n\
             extra: {extra:#?}",
            keyed.len(),
            product.len()
        );
    }
}

#[test]
fn equal_values_of_every_type_join_as_the_cross_product_does() {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, mixed().as_bytes()).unwrap();
    let plain = check(&e, "SELECT * { ?a ex:k ?x . ?b ex:k2 ?y FILTER(?x = ?y) }");
    // More than the identical pairs: 1 = 1.0, an instant in two time zones, P1Y = P12M.
    assert!(plain > VALUES.len(), "{plain} rows");
    check(
        &e,
        "SELECT ?a ?b { ?a ex:k ?x . ?b ex:k2 ?y BIND(?y AS ?z) FILTER(?x = ?z) }",
    );
    check(
        &e,
        "SELECT * { { SELECT DISTINCT ?x { ?a ex:k ?x } } ?b ex:k2 ?y FILTER(?x = ?y) }",
    );
    check(
        &e,
        "SELECT * { ?a ex:k ?x . ?b ex:k2 ?y ; ex:name ?n FILTER(?x = ?y || ?x = ?n) }",
    );
    check(
        &e,
        "SELECT * { ?a ex:k ?x . ?b ex:k2 ?y FILTER(?x = ?y || ?x = STR(?b) || ?y = 1) }",
    );
    check(
        &e,
        "SELECT * { ?a ex:k ?x . ?b ex:k2 ?y ; ex:name ?n FILTER(?x = ?y || ?a = ?b || ?n = ?x) }",
    );
    check(
        &e,
        "SELECT * { ?a ex:k ?x . ?b ex:k2 ?y FILTER((?y = ?x || STR(?a) = ?y) && ?a != ?b) }",
    );
    check(
        &e,
        "SELECT * { ?a ex:k ?x . ?b ex:k2 ?y FILTER(isLiteral(?x) && ?y = ?x && ?a != ?b) }",
    );
    check(
        &e,
        "SELECT * { ?a ex:k ?x . ?b ex:k2 ?y FILTER(?x + 1 = ?y) }",
    );
    check(
        &e,
        "SELECT * { ?a ex:k ?x . ?b ex:k2 ?y FILTER(?x + 1 = ?y * 1) }",
    );
    check(
        &e,
        "SELECT * { ?a ex:k ?x . OPTIONAL { ?a ex:none ?o } ?b ex:k2 ?y FILTER(?x = ?y) }",
    );
    check(
        &e,
        "SELECT (COUNT(*) AS ?n) { ?a ex:k ?x . ?b ex:k2 ?y FILTER(?x = ?y) }",
    );
    check(
        &e,
        "SELECT * { ?a ex:k ?x . GRAPH ?g { ?b ex:k2 ?y } FILTER(?x = ?y) }",
    );
}

#[test]
fn the_key_variable_stays_out_of_the_answers() {
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, mixed().as_bytes()).unwrap();
    let QueryResults::Solutions(s) = e
        .query(&format!(
            "{PREFIXES}SELECT * {{ ?a ex:k ?x . ?b ex:k2 ?y FILTER(?x = ?y) }}"
        ))
        .unwrap()
    else {
        panic!()
    };
    let names: Vec<String> = s
        .variables()
        .iter()
        .map(|v| v.as_str().to_owned())
        .collect();
    assert_eq!(names, ["a", "x", "b", "y"]);
}

/// The issue's data, a tenth of it: 30,000 left items with 2,000 distinct keys and 2,000
/// right ones. The cross product is 60 million pairs; the keyed join answers its 30,000 rows
/// at once.
#[test]
fn a_join_written_as_an_equality_is_not_a_cross_product() {
    let mut ttl = String::from("@prefix ex: <http://example.com/> .\n");
    for i in 0..30_000 {
        ttl.push_str(&format!("ex:a{i} ex:k \"key{}\" .\n", i % 2_000));
    }
    for i in 0..2_000 {
        ttl.push_str(&format!("ex:b{i} ex:k2 \"key{i}\" .\n"));
    }
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    for filter in [
        "FILTER(?x = ?y)",
        "BIND(?y AS ?z) FILTER(?x = ?z)",
        "FILTER(?x = ?y || ?x = STR(?b))",
    ] {
        let q =
            format!("{PREFIXES}SELECT (COUNT(*) AS ?n) {{ ?a ex:k ?x . ?b ex:k2 ?y {filter} }}");
        let started = std::time::Instant::now();
        let QueryResults::Solutions(mut s) = e.query(&q).unwrap() else {
            panic!()
        };
        let n = s.next().unwrap().unwrap().get("n").unwrap().to_string();
        assert_eq!(
            n, "\"30000\"^^<http://www.w3.org/2001/XMLSchema#integer>",
            "{filter}"
        );
        // About 0.5 s in a debug build; the cross product takes minutes.
        assert!(
            started.elapsed().as_secs() < 20,
            "{filter}: {:?}",
            started.elapsed()
        );
    }
}

/// A spatial relation between the same parts is left to the spatial rewrite, which joins on
/// the index: a key join first would pair every feature with all those of its class. The
/// equality then reads columns of the spatial join's table, which hold literals: `1` meets
/// `1.0` there too.
#[test]
fn a_spatial_join_with_an_equality_stays_a_spatial_join() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..200 {
        let (x, y) = (i % 20, i / 20);
        ttl.push_str(&format!(
            "ex:f{i} ex:class {} ; geo:hasGeometry [ geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral ] .\n",
            ["1", "1.0", "2"][i % 3]
        ));
    }
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let q = "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
SELECT * {
  ?a ex:class ?ka ; geo:hasGeometry/geo:asWKT ?wa .
  ?b ex:class ?kb ; geo:hasGeometry/geo:asWKT ?wb .
  FILTER(?ka = ?kb && geof:distance(?wa, ?wb) < 150000)
}";
    let n = check(&e, q);
    assert!(n > 400, "{n} rows");
    rows(&e, &format!("{PREFIXES}{q}"));
    assert_eq!(e.last_spatial_stats().joins, 1);
}

/// #1591: a `FILTER(?a = ?b)` in an update is judged on the data the update runs on, not on
/// what the store held when the update came and had to wait for another write. Here only IRIs
/// are values of the two predicates when it comes, and that write gives them numbers.
#[test]
fn an_update_that_waited_joins_on_the_data_it_runs_on() {
    let e = Engine::new_tripletrail();
    e.update(&format!(
        "{PREFIXES} INSERT DATA {{ ex:a ex:p ex:x . ex:b ex:q ex:x }}"
    ))
    .unwrap();
    let tripletrail::store::Dataset::TripleTrail(store) = e.store() else {
        panic!("the tripletrail store");
    };
    let numbers = [("c", "p", "1"), ("d", "q", "01")].map(|(s, p, value)| {
        use tripletrail::oxigraph::model::{GraphName, Literal, NamedNode, Quad, vocab::xsd};
        let iri = |name: &str| NamedNode::new_unchecked(format!("http://example.com/{name}"));
        let value = Literal::new_typed_literal(value, xsd::INTEGER);
        Quad::new(iri(s), iri(p), value, GraphName::DefaultGraph)
    });
    std::thread::scope(|scope| {
        let waiting = store
            .transaction(|t| {
                for quad in &numbers {
                    t.insert(quad.as_ref());
                }
                let waiting = scope.spawn(|| {
                    e.update(&format!(
                        "{PREFIXES} INSERT {{ ?s ex:same ?t }}
                         WHERE {{ ?s ex:p ?a . ?t ex:q ?b FILTER(?a = ?b) }}"
                    ))
                });
                // Long enough for the update to come as far as the writer lock.
                std::thread::sleep(std::time::Duration::from_millis(500));
                assert!(!waiting.is_finished());
                Ok::<_, tripletrail::store::StoreError>(waiting)
            })
            .unwrap();
        waiting.join().unwrap().unwrap();
    });
    for (s, t) in [("a", "b"), ("c", "d")] {
        let ask = format!("{PREFIXES} ASK {{ ex:{s} ex:same ex:{t} }}");
        let Ok(QueryResults::Boolean(found)) = e.query(&ask) else {
            panic!("{ask}");
        };
        assert!(found, "ex:{s} ex:same ex:{t}");
    }
}
