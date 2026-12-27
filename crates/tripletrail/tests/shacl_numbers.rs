//! The range and property pair constraints of SHACL compare numbers as SPARQL does (#2560).

use tripletrail::Engine;
use tripletrail::oxigraph::io::{RdfFormat, RdfParser};
use tripletrail::oxigraph::model::{Graph, Term, Triple};
use tripletrail::oxigraph::sparql::QueryResults;

const PREFIXES: &str = "PREFIX ex: <http://example.com/>
PREFIX sh: <http://www.w3.org/ns/shacl#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
";

/// Of every numeric type, close to each other where the types differ in precision.
const NUMBERS: [&str; 40] = [
    "0",
    "-0",
    "1",
    "+01",
    "-1",
    "16777216",
    "16777217",
    "9007199254740992",
    "9007199254740993",
    "-9007199254740992",
    "-9007199254740993",
    "9223372036854775807",
    "9223372036854775806",
    "0.0",
    "-0.00",
    "1.0",
    "0.1",
    "0.10",
    "-0.1",
    "0.100000000000000001",
    "0.3",
    "0.30000000000000004",
    "9007199254740992.5",
    "0.1e0",
    "3e-1",
    "-0e0",
    "9007199254740992e0",
    "9007199254740994e0",
    "\"0.1\"^^xsd:float",
    "\"0.3\"^^xsd:float",
    "\"16777216\"^^xsd:float",
    "\"-0\"^^xsd:float",
    "\"INF\"^^xsd:float",
    "\"NaN\"^^xsd:float",
    "\"INF\"^^xsd:double",
    "\"-INF\"^^xsd:double",
    "\"NaN\"^^xsd:double",
    "\"9223372036854775807\"^^xsd:long",
    "\"5\"^^xsd:byte",
    "\"9007199254740993\"^^xsd:unsignedLong",
];

fn graph(turtle: &str) -> Graph {
    RdfParser::from_format(RdfFormat::Turtle)
        .for_slice(format!("{PREFIXES}{turtle}").as_bytes())
        .map(|q| Triple::from(q.unwrap()))
        .collect()
}

#[test]
fn numbers_compare_as_in_sparql() {
    let values = NUMBERS.join(" , ");
    let e = Engine::new_tripletrail();
    e.load(
        RdfFormat::Turtle,
        format!("{PREFIXES} ex:a ex:p {values} .").as_bytes(),
    )
    .unwrap();
    for (constraint, operator) in [
        ("minInclusive", ">="),
        ("minExclusive", ">"),
        ("maxInclusive", "<="),
        ("maxExclusive", "<"),
        ("lessThan", "<"),
        ("lessThanOrEquals", "<="),
    ] {
        for bound in NUMBERS {
            let query = format!(
                "{PREFIXES} SELECT ?v {{ VALUES ?v {{ {} }} FILTER(!COALESCE(?v {operator} {bound}, false)) }}",
                NUMBERS.join(" ")
            );
            let QueryResults::Solutions(rows) = e.query(&query).unwrap() else {
                panic!("rows")
            };
            let mut expected: Vec<Term> = rows.map(|r| r.unwrap()[0].clone()).collect();
            // Some of the numbers are the same term.
            expected.sort_by_key(ToString::to_string);
            expected.dedup();

            let pair = constraint.starts_with("less");
            let to = if pair { "ex:q" } else { bound };
            let shapes = graph(&format!(
                "ex:S a sh:PropertyShape ; sh:targetNode ex:a ; sh:path ex:p ; sh:{constraint} {to} ."
            ));
            if pair {
                e.update(&format!(
                    "{PREFIXES} DELETE WHERE {{ ex:a ex:q ?o }} ; INSERT DATA {{ ex:a ex:q {bound} }}"
                ))
                .unwrap();
            }
            let mut found = Vec::new();
            e.validate_graphs_results(&[&shapes], &mut |_, r| found.extend(r.value))
                .unwrap();
            found.sort_by_key(ToString::to_string);
            assert_eq!(found, expected, "sh:{constraint} {bound}");
        }
    }
}
