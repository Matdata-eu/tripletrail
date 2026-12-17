//! Times the first range FILTER on a number and on a date-time after a store is opened, against
//! the same query again (#1327): `range_first [offers] [runs]`.
//!
//! Offers as in BSBM: each with a delivery time in days (1 to 20), a price, a valid-to
//! date-time and a few other triples. The first query of each shape builds the value-ordered
//! columns of its predicates (see `range.rs`) unless `WARM=1` builds them ahead, as `serve`
//! does; the later ones read them.
use std::fmt::Write as _;
use std::time::Instant;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

const PREFIXES: &str = "PREFIX ex: <http://example.org/1327#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
";

fn count(engine: &Engine, q: &str) -> usize {
    let QueryResults::Solutions(s) = engine.query(&format!("{PREFIXES}{q}")).unwrap() else {
        panic!("not a SELECT")
    };
    s.count()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let offers: usize = args.next().map_or(1_000_000, |a| a.parse().unwrap());
    let runs: usize = args.next().map_or(3, |a| a.parse().unwrap());
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut text = String::new();
    for i in 0..offers {
        let e = "http://example.org/1327#";
        let (days, cents) = (1 + rng.next() % 20, rng.next() % 1_000_000);
        let (month, day, hour) = (1 + rng.next() % 12, 1 + rng.next() % 28, rng.next() % 24);
        let _ = writeln!(
            text,
            "<{e}o{i}> <{e}product> <{e}p{}> .\n\
             <{e}o{i}> <{e}vendor> <{e}v{}> .\n\
             <{e}o{i}> <{e}deliveryDays> \"{days}\"^^<http://www.w3.org/2001/XMLSchema#integer> .\n\
             <{e}o{i}> <{e}price> \"{}.{:02}\"^^<http://www.w3.org/2001/XMLSchema#decimal> .\n\
             <{e}o{i}> <{e}validTo> \"2008-{month:02}-{day:02}T{hour:02}:00:00\"^^<http://www.w3.org/2001/XMLSchema#dateTime> .",
            i % 10_000,
            i % 100,
            cents / 100,
            cents % 100,
        );
    }
    let t = Instant::now();
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::NTriples, text.as_bytes()).unwrap();
    eprintln!(
        "{} triples loaded in {:.1} s",
        offers * 5,
        t.elapsed().as_secs_f64()
    );
    drop(text);
    // WARM=1: the columns built ahead, as `serve` does before the first query.
    if std::env::var("WARM").is_ok() {
        let t = Instant::now();
        let n = engine.warm_range_columns(1_000_000, usize::MAX);
        eprintln!(
            "{n:?} columns built ahead in {:.0} ms",
            t.elapsed().as_secs_f64() * 1000.0
        );
    }
    for (name, q) in [
        (
            "Q10-like",
            "SELECT ?o { ?o ex:product ex:p42 ; ex:vendor ?v ; ex:deliveryDays ?d ; ex:validTo ?t .
             FILTER(?d <= 3 && ?t > \"2008-06-20T00:00:00\"^^xsd:dateTime) }",
        ),
        (
            "price",
            "SELECT ?o { ?o ex:price ?p FILTER(?p > 9990 && ?p < 9991) }",
        ),
    ] {
        let times: Vec<String> = (0..runs)
            .map(|_| {
                let t = Instant::now();
                let n = count(&engine, q);
                format!("{:.1} ms ({n} rows)", t.elapsed().as_secs_f64() * 1000.0)
            })
            .collect();
        println!("{name}: {}", times.join(", "));
    }
}
