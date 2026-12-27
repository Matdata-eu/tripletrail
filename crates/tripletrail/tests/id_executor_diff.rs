//! The id executor against the evaluator, differentially (#585): from a seed, a small random
//! dataset and random queries of the shapes the id executor covers (BGPs, `OPTIONAL`, `MINUS`,
//! `UNION`, `FILTER` and `BIND` with the kernels' functions, `GROUP BY` with `COUNT`, `SUM`,
//! `SAMPLE`, `MIN` and `MAX`, `ORDER BY`, `DISTINCT`, `LIMIT` and `OFFSET`, `VALUES`, `GRAPH`),
//! each run by the default executor (ids) and by the evaluator alone, before and after random
//! writes. The answers must be the same: as multisets, or in order where the query orders
//! every column. A mismatch names the seed and the query.
//!
//! `ID_DIFF_SEEDS` sets how many datasets (24 by default, with `ID_DIFF_QUERIES` queries each,
//! 25 by default: 600 queries, each before and after the writes); `ID_DIFF_SEED` runs one seed
//! alone, as a failure names it.

use oxigraph::io::RdfFormat;
use oxigraph::sparql::QueryResults;
use std::fmt::Write as _;
use tripletrail::Engine;

const PREFIX: &str =
    "PREFIX ex: <http://example.org/> PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> ";
const EVALUATOR: &str = "#pragma tt.executor spareval\n#pragma tt.id-rewrites off\n";

/// A seeded xorshift generator.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// Values of the objects: every kind of term, canonical and not.
const LITERALS: &[&str] = &[
    "\"a\"",
    "\"b\"",
    "\"Abc\"",
    "\"\"",
    "\"a\"@en",
    "\"a\"@EN-gb",
    "\"b\"@nl",
    "\"7\"^^xsd:integer",
    "\"+7\"^^xsd:integer",
    "\"07\"^^xsd:integer",
    "\"-3\"^^xsd:integer",
    "\"0\"^^xsd:integer",
    "\"-92\"^^xsd:int",
    "\"300\"^^xsd:byte",
    "\"2.50\"^^xsd:decimal",
    "\"1.0\"^^xsd:decimal",
    "\"-0.5\"^^xsd:decimal",
    "\"1.5e0\"^^xsd:double",
    "\"28.0e0\"^^xsd:double",
    "\"7\"^^xsd:double",
    "\"NaN\"^^xsd:double",
    "\"2024-05-01\"^^xsd:date",
    "\"2024-05-01T10:00:00\"^^xsd:dateTime",
    "\"2024-05-01T10:00:00Z\"^^xsd:dateTime",
    "\"2024-05-01T12:00:00+02:00\"^^xsd:dateTime",
    "\"true\"^^xsd:boolean",
    "\"false\"^^xsd:boolean",
    "\"1\"^^xsd:boolean",
    "\"abc\"^^xsd:integer",
    "\"PT90M\"^^xsd:dayTimeDuration",
    "\"P1DT2H\"^^xsd:dayTimeDuration",
    "\"P1Y6M\"^^xsd:yearMonthDuration",
    "\"PT1H\"^^xsd:duration",
    "\"x\"^^ex:dt",
];

fn subject(rng: &mut Rng) -> String {
    if rng.chance(15) {
        format!("_:b{}", rng.below(4))
    } else {
        format!("ex:s{}", rng.below(12))
    }
}

fn object(rng: &mut Rng) -> String {
    match rng.below(10) {
        0..=3 => format!("ex:s{}", rng.below(12)),
        4 => format!("_:b{}", rng.below(4)),
        _ => (*rng.pick(LITERALS)).to_owned(),
    }
}

fn predicate(rng: &mut Rng) -> String {
    format!("ex:p{}", rng.below(4))
}

/// A few hundred quads, some in named graphs, as TriG.
fn dataset(rng: &mut Rng) -> String {
    let mut trig = String::from(
        "@prefix ex: <http://example.org/> .\n@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n",
    );
    for i in 0..12 {
        writeln!(trig, "ex:s{i} a ex:C{} .", i % 3).unwrap();
    }
    for _ in 0..(150 + rng.below(150)) {
        let triple = format!("{} {} {} .", subject(rng), predicate(rng), object(rng));
        match rng.below(6) {
            0 => writeln!(trig, "ex:g1 {{ {triple} }}").unwrap(),
            1 => writeln!(trig, "ex:g2 {{ {triple} }}").unwrap(),
            _ => writeln!(trig, "{triple}").unwrap(),
        }
    }
    trig
}

/// A random write: data added or removed, in the default graph or a named one.
fn write(rng: &mut Rng) -> String {
    let mut triples = String::new();
    for _ in 0..(1 + rng.below(8)) {
        // No blank nodes: a DELETE DATA may not name them.
        let s = format!("ex:s{}", rng.below(12));
        let o = match rng.below(3) {
            0 => format!("ex:s{}", rng.below(12)),
            _ => (*rng.pick(LITERALS)).to_owned(),
        };
        write!(triples, "{s} {} {o} . ", predicate(rng)).unwrap();
    }
    let body = if rng.chance(25) {
        format!("GRAPH ex:g1 {{ {triples} }}")
    } else {
        triples
    };
    let verb = if rng.chance(70) { "INSERT" } else { "DELETE" };
    format!("{PREFIX}{verb} DATA {{ {body} }}")
}

/// The query generator: its variables in scope, and how deep it may nest.
struct Query<'r> {
    rng: &'r mut Rng,
    fresh: usize,
}

const VARS: &[&str] = &["?a", "?b", "?c", "?d"];

impl Query<'_> {
    fn var(&mut self) -> &'static str {
        self.rng.pick(VARS)
    }

    fn term(&mut self) -> String {
        if self.rng.chance(85) {
            self.var().to_owned()
        } else {
            object(self.rng)
        }
    }

    fn triple(&mut self) -> String {
        let s = if self.rng.chance(80) {
            self.var().to_owned()
        } else {
            format!("ex:s{}", self.rng.below(12))
        };
        let p = match self.rng.below(10) {
            0 => "?p".to_owned(),
            1 => "a".to_owned(),
            _ => predicate(self.rng),
        };
        let o = if p == "a" {
            format!("ex:C{}", self.rng.below(3))
        } else {
            self.term()
        };
        format!("{s} {p} {o} .")
    }

    fn bgp(&mut self) -> String {
        let n = 1 + self.rng.below(3);
        (0..n).map(|_| self.triple()).collect::<Vec<_>>().join(" ")
    }

    /// An expression the id kernels evaluate, or that the evaluator computes.
    fn expression(&mut self, depth: usize) -> String {
        let v = self.var();
        let w = self.var();
        let c = *self.rng.pick(LITERALS);
        if depth > 1 {
            return match self.rng.below(4) {
                0 => v.to_owned(),
                1 => c.to_owned(),
                2 => "1".to_owned(),
                _ => format!("STR({v})"),
            };
        }
        let kind = self.rng.below(24);
        let mut e = || self.expression(depth + 1);
        match kind {
            0 => format!("BOUND({v})"),
            1 => format!("isIRI({v})"),
            2 => format!("isLiteral({v})"),
            3 => format!("isBlank({v})"),
            4 => format!("isNumeric({v})"),
            5 => format!("LANG({v}) = \"en\""),
            6 => format!("langMatches(LANG({v}), \"en\")"),
            7 => format!("DATATYPE({v}) = xsd:integer"),
            8 => format!("{v} = {c}"),
            9 => format!("{v} != {w}"),
            10 => format!("{v} < {c}"),
            11 => format!("{v} >= {w}"),
            12 => format!("sameTerm({v}, {w})"),
            13 => format!("{v} + 1"),
            14 => format!("{v} * 2 - {w}"),
            15 => format!("COALESCE({v}, {w}, {})", e()),
            16 => format!("IF(BOUND({v}), {v}, {})", e()),
            17 => format!("IF({v} > {w}, {}, {})", e(), e()),
            18 => format!("STR({v})"),
            19 => format!("STRLEN(STR({v}))"),
            20 => format!("CONTAINS(STR({v}), \"a\")"),
            21 => format!("({}) && ({})", e(), e()),
            22 => format!("({}) || ({})", e(), e()),
            _ => format!("!({})", e()),
        }
    }

    /// A group graph pattern, `depth` levels deep at most.
    fn group(&mut self, depth: usize) -> String {
        let mut out = self.bgp();
        let parts = if depth >= 2 { 0 } else { self.rng.below(3) };
        for _ in 0..parts {
            let part = match self.rng.below(8) {
                0 => format!("OPTIONAL {{ {} }}", self.group(depth + 1)),
                1 => format!("MINUS {{ {} }}", self.group(depth + 1)),
                2 => format!(
                    "{{ {} }} UNION {{ {} }}",
                    self.group(depth + 1),
                    self.group(depth + 1)
                ),
                3 => format!("FILTER({})", self.expression(0)),
                4 => {
                    self.fresh += 1;
                    format!("BIND({} AS ?x{})", self.expression(0), self.fresh)
                }
                5 => format!(
                    "GRAPH {} {{ {} }}",
                    if self.rng.chance(50) { "?g" } else { "ex:g1" },
                    self.bgp()
                ),
                6 => {
                    let v = self.var();
                    let values: Vec<String> = (0..1 + self.rng.below(3))
                        .map(|_| {
                            if self.rng.chance(15) {
                                "UNDEF".to_owned()
                            } else {
                                object(self.rng).replace("_:b", "ex:s")
                            }
                        })
                        .collect();
                    format!("VALUES {v} {{ {} }}", values.join(" "))
                }
                _ => format!(
                    "FILTER {}EXISTS {{ {} }}",
                    if self.rng.chance(50) { "NOT " } else { "" },
                    self.bgp()
                ),
            };
            out.push(' ');
            out.push_str(&part);
        }
        out
    }

    /// A whole query, and whether its answer's order is to be compared.
    fn query(&mut self) -> (String, bool) {
        let pattern = self.group(0);
        // Every column, then its text, datatype and language: terms of equal value
        // (`7` and `"+7"`, `"a"@en` and `"a"@en-GB`) tie on the column alone, and SPARQL leaves
        // the order of ties open, so without these an order would differ by right.
        let order_all = "ORDER BY ?a ?b ?c ?d STR(?a) STR(?b) STR(?c) STR(?d) \
            DATATYPE(?a) DATATYPE(?b) DATATYPE(?c) DATATYPE(?d) LANG(?a) LANG(?b) LANG(?c) LANG(?d)";
        match self.rng.below(10) {
            0..=2 => {
                let v = self.var();
                let w = self.var();
                // SAMPLE picks any value of a group: the same both ways only for a group of one
                // value, so it samples the grouped variable, or an expression of it.
                let aggregate = match self.rng.below(10) {
                    0 => "(COUNT(*) AS ?n)".to_owned(),
                    1 => format!("(COUNT(DISTINCT {w}) AS ?n)"),
                    2 => format!("(SUM({w}) AS ?n)"),
                    3 => format!("(SAMPLE({v}) AS ?n)"),
                    4 => format!("(SAMPLE(COALESCE({v}, {w})) AS ?n)"),
                    5 => format!("(MIN({w}) AS ?n)"),
                    // Of an expression, with errors for what is no number (#2300).
                    6 => format!("(MAX({w} * 2) AS ?n) (MIN({w} * 2) AS ?m)"),
                    7 => format!("(MAX({v} - {w}) AS ?n) (COUNT({v} - {w}) AS ?m)"),
                    8 => format!("(MIN(ABS({w})) AS ?n) (COUNT(DISTINCT ABS({w})) AS ?m)"),
                    _ => format!("(MAX({w}) AS ?n)"),
                };
                // The grouped variable also an object, so that it takes literals.
                let s = self.var();
                let p = predicate(self.rng);
                (
                    format!(
                        "SELECT {v} {aggregate} WHERE {{ {s} {p} {v} . {pattern} }} GROUP BY {v}"
                    ),
                    false,
                )
            }
            3 => {
                // A computed column: the term an expression gives back (COALESCE, IF).
                let e = self.expression(0);
                (
                    format!("SELECT ?a ?b ({e} AS ?e) WHERE {{ {pattern} }}"),
                    false,
                )
            }
            4 => (format!("SELECT DISTINCT * WHERE {{ {pattern} }}"), false),
            5 => (
                format!(
                    "SELECT ?a ?b ?c ?d WHERE {{ {pattern} }} {order_all} LIMIT {} OFFSET {}",
                    1 + self.rng.below(10),
                    self.rng.below(5)
                ),
                true,
            ),
            6 => (
                format!("SELECT ?a ?b ?c ?d WHERE {{ {pattern} }} {order_all}"),
                true,
            ),
            7 => (
                format!("SELECT (COUNT(*) AS ?n) WHERE {{ {pattern} }}"),
                false,
            ),
            _ => (format!("SELECT * WHERE {{ {pattern} }}"), false),
        }
    }
}

/// The answer to `query`: its rows, each as its sorted cells, sorted unless `ordered`; or the
/// error.
fn answer(engine: &Engine, query: &str, ordered: bool) -> Result<Vec<String>, String> {
    let QueryResults::Solutions(solutions) = engine.query(query).map_err(|e| e.to_string())? else {
        return Err("not a SELECT".to_owned());
    };
    let mut rows = Vec::new();
    for s in solutions {
        let s = s.map_err(|e| e.to_string())?;
        let mut cells: Vec<String> = s.iter().map(|(v, t)| format!("{v}={t}")).collect();
        cells.sort();
        rows.push(cells.join(" "));
    }
    if !ordered {
        rows.sort();
    }
    Ok(rows)
}

/// One seed: its dataset, `queries` queries before the writes and the same after. The
/// mismatches, as text naming the seed; and how many queries the id executor answered.
fn check_seed(seed: u64, queries: usize, rows_seen: &mut usize) -> (Vec<String>, usize) {
    let mut rng = Rng::new(seed);
    let engine = Engine::new_tripletrail();
    engine
        .load(RdfFormat::TriG, dataset(&mut rng).as_bytes())
        .unwrap();
    let mut generator = Query {
        rng: &mut rng,
        fresh: 0,
    };
    let queries: Vec<(String, bool)> = (0..queries).map(|_| generator.query()).collect();
    let mut mismatches = Vec::new();
    let mut on_ids = 0;
    for round in ["before", "after"] {
        if round == "after" {
            for _ in 0..3 {
                engine.update(&write(&mut rng)).unwrap();
            }
        }
        for (q, ordered) in &queries {
            let text = format!("{PREFIX}{q}");
            let ids = answer(&engine, &text, *ordered);
            let evaluator = answer(&engine, &format!("{EVALUATOR}{text}"), *ordered);
            let same = match (&ids, &evaluator) {
                (Ok(a), Ok(b)) => a == b,
                (Err(_), Err(_)) => true,
                _ => false,
            };
            if matches!(&ids, Ok(rows) if !rows.is_empty()) {
                *rows_seen += 1;
            }
            if !same {
                mismatches.push(format!(
                    "seed {seed} ({round} the writes): {q}\n  ids:       {ids:?}\n  evaluator: {evaluator:?}"
                ));
            }
            if round == "before"
                && engine
                    .explain(&text)
                    .is_ok_and(|plan| plan.contains(r#""executor":"ids""#))
            {
                on_ids += 1;
            }
        }
    }
    (mismatches, on_ids)
}

#[test]
fn the_id_executor_answers_as_the_evaluator() {
    let number = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(default)
    };
    let queries = number("ID_DIFF_QUERIES", 25) as usize;
    let seeds: Vec<u64> = match std::env::var("ID_DIFF_SEED") {
        Ok(one) => vec![one.parse().expect("ID_DIFF_SEED is a number")],
        Err(_) => (1..=number("ID_DIFF_SEEDS", 24)).collect(),
    };
    let mut mismatches = Vec::new();
    let (mut total, mut on_ids, mut rows_seen) = (0, 0, 0);
    for seed in seeds {
        let (found, ids) = check_seed(seed, queries, &mut rows_seen);
        mismatches.extend(found);
        total += queries;
        on_ids += ids;
    }
    eprintln!(
        "{on_ids} of {total} queries ran on the id executor; {rows_seen} of {} answers had rows",
        total * 2
    );
    // Most queries must reach the id executor, or the test checks the evaluator against itself.
    assert!(
        on_ids * 3 >= total,
        "only {on_ids} of {total} queries ran on ids"
    );
    assert!(
        mismatches.is_empty(),
        "{} mismatches (ID_DIFF_SEED=n reruns one seed):\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}
