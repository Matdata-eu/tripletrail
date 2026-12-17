//! Times a distance join written inline and through a `BIND` of the distance (#727, #1016):
//! `distance_bind [points] [runs] [metres]`.
//!
//! The points are spread at random over a 0.5° box; every query returns the pairs within
//! 30 m (or `metres`) with their distance, each pair of a point with itself included. Prints
//! the median of the runs for each form and checks that the `BIND` forms give the same rows.
use std::fmt::Write as _;
use std::time::Instant;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

/// A small deterministic generator (xorshift), so every run writes the same data.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

const PREFIXES: &str = "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/>
";

const FORMS: [(&str, &str); 3] = [
    (
        "inline FILTER",
        "SELECT ?a ?b ?wa ?wb { ?a geo:asWKT ?wa . ?b geo:asWKT ?wb .
         FILTER(geof:distance(?wa, ?wb, uom:metre) < METRES) }",
    ),
    (
        "BIND",
        "SELECT ?a ?b ?d { ?a geo:asWKT ?wa . ?b geo:asWKT ?wb .
         BIND(geof:distance(?wa, ?wb, uom:metre) AS ?d) FILTER(?d < METRES) }",
    ),
    (
        "inline FILTER + BIND",
        "SELECT ?a ?b ?d { ?a geo:asWKT ?wa . ?b geo:asWKT ?wb .
         FILTER(geof:distance(?wa, ?wb, uom:metre) < METRES)
         BIND(geof:distance(?wa, ?wb, uom:metre) AS ?d) }",
    ),
];

/// The rows of `q`, each as its values written out and sorted.
fn rows(engine: &Engine, q: &str) -> Vec<String> {
    let QueryResults::Solutions(s) = engine.query(&format!("{PREFIXES}{q}")).unwrap() else {
        panic!("not a SELECT")
    };
    let mut out: Vec<String> = s
        .map(|r| {
            let r = r.unwrap();
            ["a", "b", "d"]
                .iter()
                .map(|v| r.get(*v).map_or(String::new(), ToString::to_string))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    out.sort_unstable();
    out
}

fn main() {
    let mut args = std::env::args().skip(1);
    let points: usize = args.next().map_or(40_000, |a| a.parse().unwrap());
    let runs: usize = args.next().map_or(5, |a| a.parse().unwrap());
    let metres: String = args.next().unwrap_or_else(|| "30".to_owned());
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut text = String::new();
    for i in 0..points {
        let (x, y) = (4.0 + rng.next() * 0.5, 50.5 + rng.next() * 0.5);
        let _ = writeln!(
            text,
            "<http://example.org/p{i}> <http://www.opengis.net/ont/geosparql#asWKT> \
             \"POINT({x} {y})\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> ."
        );
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::NTriples, text.as_bytes()).unwrap();
    engine.spatial_index().unwrap();
    let mut answers = Vec::new();
    for (name, q) in FORMS {
        let q = q.replace("METRES", &metres);
        if std::env::var("EXPLAIN").is_ok() {
            println!("{}", engine.explain(&format!("{PREFIXES}{}", q)).unwrap());
        }
        let mut times = Vec::new();
        let mut last = Vec::new();
        for _ in 0..runs {
            let t = Instant::now();
            last = rows(&engine, &q);
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "{name}: {} rows, median {:.0} ms (runs {})",
            last.len(),
            times[times.len() / 2],
            times
                .iter()
                .map(|t| format!("{t:.0}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        answers.push(last);
    }
    // The BIND forms give the same pairs and the same distances.
    assert_eq!(answers[1], answers[2], "the BIND forms differ");
}
