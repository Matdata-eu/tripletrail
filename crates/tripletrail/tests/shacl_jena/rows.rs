//! The cases of `cases.jsonl`, and results as rows of text. Also used by the test of the server,
//! crates/tripletrail-server/tests/shacl_ways.rs.

use serde_json::Value;
use tripletrail::oxigraph::io::{RdfFormat, RdfParser};
use tripletrail::oxigraph::model::vocab::xsd;
use tripletrail::oxigraph::model::{Graph, NamedNodeRef, Term, Triple};

pub const PREFIXES: [(&str, &str); 5] = [
    ("ex", "http://example.com/"),
    ("sh", "http://www.w3.org/ns/shacl#"),
    ("xsd", "http://www.w3.org/2001/XMLSchema#"),
    ("rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#"),
    ("rdfs", "http://www.w3.org/2000/01/rdf-schema#"),
];

pub struct Case {
    pub name: String,
    pub shapes: String,
    /// The data, and what each change makes of it, as lines of Turtle.
    pub states: Vec<Vec<String>>,
    /// Jena's rows for each state.
    #[allow(dead_code)]
    pub jena: Vec<Vec<String>>,
}

fn strings(list: &Value) -> Vec<String> {
    let texts = list.as_array().unwrap().iter();
    texts.map(|v| v.as_str().unwrap().to_owned()).collect()
}

pub fn read(text: &str) -> Vec<Case> {
    let case = |line: &str| {
        let c: Value = serde_json::from_str(line).unwrap();
        let mut states = vec![strings(&c["data"])];
        for change in c["changes"].as_array().unwrap() {
            let (remove, add) = (strings(&change["remove"]), strings(&change["add"]));
            let mut data = states[states.len() - 1].clone();
            data.retain(|t| !remove.contains(t));
            data.extend(add);
            states.push(data);
        }
        Case {
            name: c["id"].as_str().unwrap().to_owned(),
            shapes: strings(&c["shapes"]).join("\n"),
            states,
            jena: c["jena"].as_array().unwrap().iter().map(strings).collect(),
        }
    };
    text.lines().map(case).collect()
}

/// `body` with the prefixes of the cases.
pub fn turtle(body: &str) -> String {
    let prefix = |(p, iri): &(&str, &str)| format!("@prefix {p}: <{iri}> .\n");
    PREFIXES.iter().map(prefix).collect::<String>() + body
}

pub fn graph(body: &str) -> Graph {
    let text = turtle(body);
    let quads = RdfParser::from_format(RdfFormat::Turtle).for_slice(text.as_bytes());
    quads
        .map(|q| Triple::from(q.unwrap_or_else(|e| panic!("{e}: {body}"))))
        .collect()
}

fn iri(n: NamedNodeRef<'_>) -> String {
    let short = PREFIXES.iter().find_map(|(p, iri)| {
        let local = n.as_str().strip_prefix(iri)?;
        Some(format!("{p}:{local}"))
    });
    short.unwrap_or_else(|| n.to_string())
}

/// As Jena.java writes it: a blank node that the case doesn't name is `_`.
fn term(t: &Term) -> String {
    match t {
        Term::NamedNode(n) => iri(n.as_ref()),
        Term::BlankNode(b) if b.as_str().len() == 2 => b.to_string(),
        Term::Literal(l) => {
            let text = format!("\"{}\"", l.value());
            match l.language() {
                Some(tag) => format!("{text}@{}", tag.to_lowercase()),
                None if l.datatype() == xsd::STRING => text,
                None => format!("{text}^^{}", iri(l.datatype())),
            }
        }
        _ => "_".to_owned(),
    }
}

/// A result as focus node, path, value, component, severity and shape.
pub fn row(
    focus: &Term,
    path: Option<Option<NamedNodeRef<'_>>>,
    value: Option<&Term>,
    component: &Term,
    severity: &Term,
    shape: &Term,
) -> String {
    let path = path.map(|p| p.map_or_else(|| "path".to_owned(), iri));
    let value = value.map(|v| if v == focus { "=".to_owned() } else { term(v) });
    let component = term(component).replace("sh:", "");
    [
        term(focus),
        path.unwrap_or_default(),
        value.unwrap_or_default(),
        component.replace("ConstraintComponent", ""),
        term(severity),
        term(shape),
    ]
    .join("\t")
}
