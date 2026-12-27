//! Queries and updates against the answers of Apache Jena, the engine of Fuseki, in
//! `tests/fuseki/` (#2571). The README there says how the cases are made.

use oxsdatatypes::{
    Boolean, DateTime, DayTimeDuration, Decimal, Double, Duration, Time, YearMonthDuration,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::str::FromStr;
use std::thread;
use tripletrail::Engine;
use tripletrail::oxigraph::io::{RdfFormat, RdfParser};
use tripletrail::oxigraph::model::{Quad, Term, vocab::xsd};
use tripletrail::oxigraph::sparql::QueryResults;

const CASES: &str = include_str!("fuseki/cases.jsonl");
const DIFFERENCES: &str = include_str!("fuseki/differences.txt");

const PREFIXES: [(&str, &str); 3] = [
    ("ex", "http://example.com/"),
    ("xsd", "http://www.w3.org/2001/XMLSchema#"),
    ("rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#"),
];

fn prefixed(text: &str) -> String {
    let mut all = String::new();
    for (prefix, iri) in PREFIXES {
        writeln!(all, "PREFIX {prefix}: <{iri}>").unwrap();
    }
    all + text
}

/// A term as `Jena.java` writes it. A blank node that isn't in the data is `_`.
fn term(term: &Term) -> String {
    match term {
        Term::NamedNode(n) => {
            let short = |(prefix, iri)| Some(format!("{prefix}:{}", n.as_str().strip_prefix(iri)?));
            let short = PREFIXES.into_iter().find_map(short);
            short.unwrap_or_else(|| n.to_string())
        }
        Term::BlankNode(b) if ["b1", "b2"].contains(&b.as_str()) => b.to_string(),
        Term::BlankNode(_) => "_".to_owned(),
        Term::Triple(t) => format!(
            "<<( {} {} {} )>>",
            self::term(&t.subject.clone().into()),
            self::term(&t.predicate.clone().into()),
            self::term(&t.object)
        ),
        Term::Literal(l) => {
            let text = format!("\"{}\"", l.value());
            match l.language() {
                Some(tag) => format!("{text}@{}", tag.to_lowercase()),
                None if l.datatype() == xsd::STRING => text,
                None => format!("{text}^^{}", self::term(&l.datatype().into_owned().into())),
            }
        }
    }
}

/// `row` with the text of each number in one form, for Jena writes some in another; and of `all`
/// the kinds of literals that have several texts for one value.
fn by_value(row: &str, all: bool) -> String {
    let mut out = String::new();
    let mut rest = row;
    while let Some(at) = rest.find("\"^^xsd:") {
        let start = rest[..at].rfind('"').map_or(0, |i| i + 1);
        let (text, after) = (&rest[start..at], at + "\"^^xsd:".len());
        let datatype = rest[after..].split([' ', '\n']).next().unwrap();
        out.push_str(&rest[..start]);
        out.push_str(&canonical(text, datatype, all).unwrap_or_else(|| text.to_owned()));
        out.push_str(&rest[at..after]);
        rest = &rest[after..];
    }
    out + rest
}

/// `None` when the text is no value of the datatype.
fn canonical(text: &str, datatype: &str, all: bool) -> Option<String> {
    fn read<T: FromStr + ToString>(text: &str) -> Option<String> {
        Some(text.parse::<T>().ok()?.to_string())
    }
    match datatype {
        // Read by oxsdatatypes, but not one of XSD's texts.
        "double" | "float" if text.contains("infinity") => None,
        "double" | "float" => {
            let n: Double = text.parse().ok()?;
            Some(format!("{:e}", f64::from(n)))
        }
        _ if !all => None,
        "decimal" => read::<Decimal>(text),
        "boolean" => read::<Boolean>(text),
        "dateTime" | "dateTimeStamp" => read::<DateTime>(text),
        "time" => read::<Time>(text),
        "duration" => read::<Duration>(text),
        "dayTimeDuration" => read::<DayTimeDuration>(text),
        "yearMonthDuration" => read::<YearMonthDuration>(text),
        _ => read::<i128>(text), // the integers
    }
}

fn quads(engine: &Engine) -> Vec<String> {
    let query = "SELECT ?g ?s ?p ?o { { ?s ?p ?o } UNION { GRAPH ?g { ?s ?p ?o } } }";
    let QueryResults::Solutions(found) = engine.query(query).unwrap() else {
        panic!("not a SELECT")
    };
    let row = |r: Result<_, _>| {
        let r: tripletrail::oxigraph::sparql::QuerySolution = r.unwrap();
        r.iter().map(|(_, t)| term(t)).collect::<Vec<_>>().join(" ")
    };
    found.map(row).collect()
}

fn rows(engine: &Engine, query: &str) -> Vec<String> {
    match engine
        .query(query)
        .unwrap_or_else(|e| panic!("{e}\n{query}"))
    {
        QueryResults::Boolean(is) => vec![is.to_string()],
        QueryResults::Graph(triples) => {
            let triple = |t: Result<_, _>| {
                let t: tripletrail::oxigraph::model::Triple = t.unwrap();
                let (s, p) = (t.subject.into(), t.predicate.into());
                format!("{} {} {}", term(&s), term(&p), term(&t.object))
            };
            let triples: BTreeSet<_> = triples.map(triple).collect();
            triples.into_iter().collect()
        }
        QueryResults::Solutions(found) => {
            let select = query.rsplit_once(">\n").map_or(query, |(_, after)| after);
            let any_order =
                select.starts_with("SELECT *") || select.starts_with("SELECT DISTINCT *");
            let row = |r: Result<_, _>| {
                let r: tripletrail::oxigraph::sparql::QuerySolution = r.unwrap();
                let value = |(v, t): (_, _)| format!("{v} {}", term(t));
                let mut values: Vec<_> = r.iter().map(value).collect();
                if any_order {
                    values.sort();
                }
                values.join(" ")
            };
            found.map(row).collect()
        }
    }
}

/// The answers of one way to run the steps of a case.
fn answers(case: &Value, way: &str) -> Vec<Vec<String>> {
    let engine = Engine::new_tripletrail();
    let data = prefixed(case["data"].as_str().unwrap());
    let parser = RdfParser::from_format(RdfFormat::TriG).lenient(); // keeps ill-typed literals
    let data: Result<Vec<Quad>, _> = parser.for_slice(data.as_bytes()).collect();
    engine.load_quads(data.unwrap()).unwrap();
    let steps = case["steps"].as_array().unwrap().iter().map(|step| {
        let mut found = if let Some(update) = step["u"].as_str() {
            engine.update(&prefixed(update)).unwrap();
            quads(&engine)
        } else {
            rows(
                &engine,
                &format!("{way}{}", prefixed(step["q"].as_str().unwrap())),
            )
        };
        if step["ordered"] != true {
            found.sort();
        }
        found
    });
    steps.collect()
}

/// How often each row of `a` comes more often than in `b`.
fn more<'a>(a: &'a [String], b: &'a [String]) -> Vec<&'a String> {
    let mut times: BTreeMap<&str, usize> = BTreeMap::new();
    for row in b {
        *times.entry(row).or_default() += 1;
    }
    let is_more = |row: &&String| match times.get_mut(row.as_str()) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => true,
    };
    a.iter().filter(is_more).collect()
}

/// The differences of one case, as lines of differences.txt.
fn differences(line: &str) -> Vec<String> {
    let case: Value = serde_json::from_str(line).unwrap();
    let id = case["id"].as_str().unwrap();
    let all = id.starts_with("values");
    let ours = answers(&case, "");
    let evaluator = "#pragma tt.executor spareval\n#pragma tt.id-rewrites off\n";
    let evaluated = answers(&case, evaluator);
    let mut out = Vec::new();
    for ((step, ours), evaluated) in case["steps"]
        .as_array()
        .unwrap()
        .iter()
        .zip(ours)
        .zip(evaluated)
    {
        let text = step["q"].as_str().or(step["u"].as_str()).unwrap();
        let jena = step["rows"].as_array().unwrap().iter();
        let jena: Vec<_> = jena.map(|r| by_value(r.as_str().unwrap(), all)).collect();
        let ours: Vec<_> = ours.iter().map(|r| by_value(r, all)).collect();
        let evaluated: Vec<_> = evaluated.iter().map(|r| by_value(r, all)).collect();
        assert_eq!(
            ours, evaluated,
            "{id}: {text}: on ids, and by the evaluator"
        );
        let mut add = |who: &str, rows: Vec<&String>| {
            out.extend(rows.iter().map(|r| format!("{id} | {text} | {who} {r}")));
        };
        if step["ordered"] == true {
            let other = (jena.iter().zip(&ours).enumerate()).find(|(_, (a, b))| a != b);
            if let Some((at, (jena, ours))) = other {
                out.push(format!(
                    "{id} | {text} | row {at}: Jena: {jena} ours: {ours}"
                ));
                continue;
            }
        }
        add("Jena:", more(&jena, &ours));
        add("ours:", more(&ours, &jena));
    }
    out
}

/// `…` in `pattern` is any text.
fn matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('…');
    let Some(mut rest) = text.strip_prefix(parts.next().unwrap()) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for p in parts {
        let Some(at) = rest.find(p) else { return false };
        rest = &rest[at + p.len()..];
    }
    rest.ends_with(last)
}

#[test]
fn answers_are_jenas() {
    let other = std::env::var("FUSEKI_CASES").ok();
    let text = other.as_ref().map(|f| std::fs::read_to_string(f).unwrap());
    let cases: Vec<&str> = text.as_deref().unwrap_or(CASES).lines().collect();
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let found: Vec<String> = thread::scope(|s| {
        // Every so many cases to each thread, as the large ones are together.
        let started: Vec<_> = (0..threads)
            .map(|t| {
                let own = cases.iter().skip(t).step_by(threads);
                s.spawn(move || own.flat_map(|c| differences(c)).collect::<Vec<_>>())
            })
            .collect();
        let joined = started.into_iter().map(|t| t.join().unwrap());
        joined.flatten().collect()
    });

    let known = DIFFERENCES.lines().filter(|l| !l.is_empty());
    let known: Vec<&str> = known.filter(|l| !l.starts_with(['#', '['])).collect();
    let mut used = BTreeSet::new();
    let mut new = String::new();
    for line in &found {
        let all: Vec<_> = (0..known.len())
            .filter(|&i| matches(known[i], line))
            .collect();
        if all.is_empty() {
            writeln!(new, "{line}").unwrap();
        }
        used.extend(all);
    }
    assert!(
        new.is_empty(),
        "differences that no line of differences.txt has:\n{new}"
    );
    if other.is_none() {
        for (i, line) in known.iter().enumerate() {
            assert!(used.contains(&i), "no longer different: {line}");
        }
    }
}
