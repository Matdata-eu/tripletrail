//! A row rule shape as the Access page's builder shows it (enterprise#119): the form that
//! `ui/admin/row-rules.js`'s `turtle()` turns back into the same graph. A shape outside the subset the
//! builder writes has no form, and the page shows it only as Turtle.
//!
//! The subset: a node shape with at most one `sh:targetClass`, then either property shapes
//! with only a path (properties to hide) or conditions: property shapes (all of them must hold)
//! and `sh:or` lists of `[ sh:property … ]` ("any of" groups). A condition is a path (an IRI, or
//! a list of two IRIs or more) with one of `sh:hasValue sg:requestingAgent` (agent),
//! `sh:hasValue` (equals), `sh:in` (in), `sh:maxInclusive` (up to), `sh:minCount 1` (exists) or
//! `sh:maxCount 0` (absent).

use crate::policy::SG;
use serde_json::{Value, json};
use tripletrail::oxigraph::model::{NamedOrBlankNode, Term, Triple};

const SH: &str = "http://www.w3.org/ns/shacl#";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

/// The builder's form of the shape `id`, from `triples` (those about it and the blank nodes
/// under it): `{target, conditions, anyOf, properties}`, or `None` when the builder could not
/// write it back as it is.
pub(crate) fn form(id: &str, triples: &[Triple]) -> Option<Value> {
    let about = |s: NamedOrBlankNode| triples.iter().filter(move |t| t.subject == s);
    let shape = NamedOrBlankNode::NamedNode(tripletrail::oxigraph::model::NamedNode::new(id).ok()?);
    let mut target = None;
    let mut properties = Vec::new();
    let mut hidden = Vec::new();
    let mut conditions = Vec::new();
    let mut any_of = Vec::new();
    for t in about(shape.clone()) {
        match t.predicate.as_str().strip_prefix(SH) {
            _ if t.predicate.as_str() == format!("{RDF}type") => {
                if !matches!(&t.object, Term::NamedNode(n) if n.as_str() == format!("{SH}NodeShape"))
                {
                    return None;
                }
            }
            Some("targetClass") if target.is_none() => target = Some(iri(&t.object)?),
            Some("property") => properties.push(&t.object),
            Some("or") => {
                let mut group = Vec::new();
                for member in list(&t.object, triples)? {
                    let mut inner = about(blank(member)?);
                    let (Some(p), None) = (inner.next(), inner.next()) else {
                        return None;
                    };
                    if p.predicate.as_str() != format!("{SH}property") {
                        return None;
                    }
                    group.push(condition(&p.object, triples)?);
                }
                if group.is_empty() {
                    return None;
                }
                any_of.push(Value::Array(group));
            }
            _ => return None,
        }
    }
    for p in properties {
        let node = blank(p)?;
        let mut inner = about(node);
        match (inner.next(), inner.next()) {
            (Some(only), None) if only.predicate.as_str() == format!("{SH}path") => {
                hidden.push(Value::String(iri(&only.object)?))
            }
            _ => conditions.push(condition(p, triples)?),
        }
    }
    // Properties to hide, or conditions: the builder writes one or the other, and conditions
    // need a class.
    let some_conditions = !conditions.is_empty() || !any_of.is_empty();
    if hidden.is_empty() == !some_conditions || (some_conditions && target.is_none()) {
        return None;
    }
    Some(json!({
        "target": target.unwrap_or_default(),
        "conditions": conditions,
        "anyOf": any_of,
        "properties": hidden,
    }))
}

/// A condition from a property shape: `{path, op, value?, valueKind?}`.
fn condition(node: &Term, triples: &[Triple]) -> Option<Value> {
    let node = blank(node)?;
    let mut path = None;
    let mut test = None;
    for t in triples.iter().filter(|t| t.subject == node) {
        match t.predicate.as_str().strip_prefix(SH)? {
            "path" if path.is_none() => path = Some(path_of(&t.object, triples)?),
            "hasValue" | "in" | "maxInclusive" | "minCount" | "maxCount" if test.is_none() => {
                test = Some(t)
            }
            _ => return None,
        }
    }
    let (path, t) = (path?, test?);
    let op = |op: &str| Some(json!({ "path": path, "op": op }));
    match (t.predicate.as_str().strip_prefix(SH)?, &t.object) {
        ("hasValue", Term::NamedNode(n)) if n.as_str() == format!("{SG}requestingAgent") => {
            op("agent")
        }
        ("hasValue", v) => {
            let (value, kind, _) = value(v)?;
            Some(json!({ "path": path, "op": "equals", "value": value, "valueKind": kind }))
        }
        ("maxInclusive", v @ Term::Literal(_)) => {
            let (value, kind, _) = value(v)?;
            Some(json!({ "path": path, "op": "upTo", "value": value, "valueKind": kind }))
        }
        ("in", list_head) => {
            let values = list(list_head, triples)?
                .into_iter()
                .map(value)
                .collect::<Option<Vec<_>>>()?;
            // Text that reads as a number among other text (#901): all of it written as text.
            let kind = if values.iter().any(|(_, k, _)| *k == "string") {
                if !values.iter().all(|(_, _, text)| *text) {
                    return None;
                }
                "string"
            } else {
                values.first()?.1
            };
            // One kind for them all, and no value the page would split.
            if values
                .iter()
                .any(|(v, k, _)| (*k != kind && kind != "string") || v.contains([',', '\n']))
            {
                return None;
            }
            let text: Vec<&str> = values.iter().map(|(v, _, _)| v.as_str()).collect();
            Some(json!({ "path": path, "op": "in", "value": text.join("\n"), "valueKind": kind }))
        }
        ("minCount", Term::Literal(l)) if integer(l) == Some(1) => op("exists"),
        ("maxCount", Term::Literal(l)) if integer(l) == Some(0) => op("absent"),
        _ => None,
    }
}

fn integer(l: &tripletrail::oxigraph::model::Literal) -> Option<i64> {
    (l.datatype().as_str() == format!("{XSD}integer")).then(|| l.value().parse().ok())?
}

/// A value as the page writes it back, its `valueKind`, and whether it is text (`xsd:string`):
/// an IRI ("iri"); a literal that `literal()` gives again ("literal": a string that does not
/// read as a number or boolean, a boolean, an integer or a decimal); or a string that reads as
/// one, which the page writes quoted ("string", #901).
fn value(term: &Term) -> Option<(String, &'static str, bool)> {
    match term {
        Term::NamedNode(n) => Some((n.as_str().to_owned(), "iri", false)),
        Term::Literal(l) => {
            let v = l.value();
            let number = |v: &str, decimal: bool| {
                let v = v.strip_prefix(['+', '-']).unwrap_or(v);
                let (whole, part) = v.split_once('.').unwrap_or((v, ""));
                let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                digits(whole)
                    && if decimal {
                        digits(part)
                    } else {
                        !v.contains('.')
                    }
            };
            let text = l.datatype().as_str() == format!("{XSD}string");
            let (fits, kind) = match l.datatype().as_str().strip_prefix(XSD)? {
                "string" => {
                    let looks =
                        matches!(v, "true" | "false") || number(v, false) || number(v, true);
                    (
                        l.language().is_none(),
                        if looks { "string" } else { "literal" },
                    )
                }
                "boolean" => (matches!(v, "true" | "false"), "literal"),
                "integer" => (number(v, false), "literal"),
                "decimal" => (number(v, true), "literal"),
                "date" => (day(v).is_some_and(zone), "date"),
                "dateTime" => (moment(v), "dateTime"),
                _ => (false, "literal"),
            };
            // The page trims a value, and writes no empty one. Its trim (JavaScript's) also
            // takes a byte order mark, which Rust's leaves.
            let trimmed = v.trim().trim_matches('\u{feff}');
            (fits && !v.is_empty() && trimmed == v).then(|| (v.to_owned(), kind, text))
        }
        _ => None,
    }
}

/// What follows the day (`2027-01-31`) that `v` starts with, as the page's `DATE` reads it.
fn day(v: &str) -> Option<&str> {
    let (day, rest) = v.split_at_checked(10)?;
    like(day, "0000-00-00").then_some(rest)
}

/// Whether `v` is a day, `T`, a time and perhaps parts of a second and a zone.
fn moment(v: &str) -> bool {
    let Some((time, rest)) = day(v).and_then(|v| v.split_at_checked(9)) else {
        return false;
    };
    let rest = match rest.strip_prefix('.') {
        Some(parts) => {
            let zone = parts.trim_start_matches(|c: char| c.is_ascii_digit());
            if zone.len() == parts.len() {
                return false;
            }
            zone
        }
        None => rest,
    };
    like(time, "T00:00:00") && zone(rest)
}

fn zone(v: &str) -> bool {
    matches!(v, "" | "Z") || like(v, "+00:00") || like(v, "-00:00")
}

/// Whether `v` is `form` with any digit for each `0`.
fn like(v: &str, form: &str) -> bool {
    v.len() == form.len()
        && v.bytes().zip(form.bytes()).all(|(b, f)| match f {
            b'0' => b.is_ascii_digit(),
            f => b == f,
        })
}

fn iri(term: &Term) -> Option<String> {
    match term {
        Term::NamedNode(n) => Some(n.as_str().to_owned()),
        _ => None,
    }
}

fn blank(term: &Term) -> Option<NamedOrBlankNode> {
    match term {
        Term::BlankNode(b) => Some(NamedOrBlankNode::BlankNode(b.clone())),
        _ => None,
    }
}

/// A path: one IRI, or a sequence of two IRIs or more.
fn path_of(term: &Term, triples: &[Triple]) -> Option<Value> {
    if let Some(one) = iri(term) {
        return Some(json!([one]));
    }
    let steps = list(term, triples)?
        .into_iter()
        .map(iri)
        .collect::<Option<Vec<_>>>()?;
    (steps.len() > 1).then(|| json!(steps))
}

/// The members of an RDF list whose nodes have only `rdf:first` and `rdf:rest`.
fn list<'a>(mut node: &'a Term, triples: &'a [Triple]) -> Option<Vec<&'a Term>> {
    let mut out = Vec::new();
    while !matches!(node, Term::NamedNode(n) if n.as_str() == format!("{RDF}nil")) {
        let s = blank(node)?;
        let (mut first, mut rest) = (None, None);
        for t in triples.iter().filter(|t| t.subject == s) {
            match t.predicate.as_str().strip_prefix(RDF)? {
                "first" if first.is_none() => first = Some(&t.object),
                "rest" if rest.is_none() => rest = Some(&t.object),
                _ => return None,
            }
        }
        out.push(first?);
        node = rest?;
        if out.len() > triples.len() {
            return None; // a cycle
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tripletrail::oxigraph::io::{RdfFormat, RdfParser};

    fn form_of(turtle: &str, id: &str) -> Option<Value> {
        let triples: Vec<Triple> = RdfParser::from_format(RdfFormat::Turtle)
            .for_slice(turtle.as_bytes())
            .map(|t| Triple::from(t.unwrap()))
            .collect();
        form(id, &triples)
    }

    /// The same examples as the page's tests (`ui/test/policy-examples.json`): the form read
    /// from each is the form the page writes it from.
    #[test]
    fn sparql_guards_examples_read_into_the_builders_form() {
        let fixture: Value =
            serde_json::from_str(include_str!("../ui/test/policy-examples.json")).unwrap();
        let examples = fixture["examples"].as_array().unwrap();
        assert_eq!(examples.len(), 13);
        for e in examples {
            let id = e["id"].as_str().unwrap();
            let got = form_of(e["turtle"].as_str().unwrap(), id);
            assert_eq!(got.as_ref(), Some(&e["form"]), "{}", e["name"]);
        }
    }

    #[test]
    fn a_shape_the_builder_cannot_write_back_has_no_form() {
        let head = "@prefix sh: <http://www.w3.org/ns/shacl#> .
            @prefix sg: <https://matdata.eu/ns/sparql-guard#> .
            @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
            @prefix ex: <http://e/> .
            ex:S a sh:NodeShape ; sh:targetClass ex:C ; ";
        let form = |rest: &str| form_of(&format!("{head}{rest} ."), "http://e/S");
        let fine = form("sh:property [ sh:path ( ex:a ex:b ) ; sh:in ( 1 2.5 ) ], [ sh:path ex:c ; sh:minCount 1 ]").unwrap();
        assert_eq!(fine["conditions"][0]["value"], "1\n2.5", "{fine}");
        assert_eq!(fine["conditions"][1]["op"], "exists", "{fine}");
        for rest in [
            // Something the builder has no field for.
            "rdfs:label \"Rule\" ; sh:property [ sh:path ex:a ; sh:minCount 1 ]",
            "sh:property [ sh:path ex:a ; sh:minCount 2 ]",
            "sh:property [ sh:path ex:a ; sh:hasValue ex:x ; sh:message \"m\" ]",
            "sh:property [ sh:path [ sh:inversePath ex:a ] ; sh:minCount 1 ]",
            "sh:property [ sh:path ( ex:a ) ; sh:minCount 1 ]",
            "sh:or ( [ sh:property [ sh:path ex:a ; sh:minCount 1 ] ; sh:minCount 1 ] )",
            "sh:or ( )",
            "sh:targetClass ex:D ; sh:property [ sh:path ex:a ; sh:minCount 1 ]",
            // Values the page would write differently.
            "sh:property [ sh:path ex:a ; sh:hasValue \"x\"@en ]",
            "sh:property [ sh:path ex:a ; sh:hasValue \" x\" ]",
            "sh:property [ sh:path ex:a ; sh:hasValue \"\\uFEFFx\" ]",
            "sh:property [ sh:path ex:a ; sh:in ( \"x\\uFEFF\" \"y\" ) ]",
            "sh:property [ sh:path ex:a ; sh:hasValue 1e3 ]",
            "sh:property [ sh:path ex:a ; sh:in ( \"a,b\" ) ]",
            "sh:property [ sh:path ex:a ; sh:in ( ex:x \"y\" ) ]",
            "sh:property [ sh:path ex:a ; sh:in ( \"3\" 4 ) ]",
            // Hidden properties and conditions in one shape.
            "sh:property [ sh:path ex:a ], [ sh:path ex:b ; sh:minCount 1 ]",
        ] {
            assert_eq!(form(rest), None, "{rest}");
        }
        // Conditions need a class; properties to hide do not.
        let none = "@prefix sh: <http://www.w3.org/ns/shacl#> . <http://e/S> a sh:NodeShape ;";
        assert_eq!(
            form_of(
                &format!("{none} sh:property [ sh:path <http://e/a> ; sh:minCount 1 ] ."),
                "http://e/S"
            ),
            None
        );
        assert_eq!(
            form_of(
                &format!("{none} sh:property [ sh:path <http://e/a> ] ."),
                "http://e/S"
            ),
            Some(
                json!({ "target": "", "conditions": [], "anyOf": [], "properties": ["http://e/a"] })
            )
        );
    }

    /// Codes kept as text that read as numbers (#901): the guide's shapes get a form, with
    /// `valueKind` "string" so the page writes them back quoted.
    #[test]
    fn text_that_reads_as_a_number_has_a_form() {
        let turtle = r#"@prefix sh: <http://www.w3.org/ns/shacl#> .
            @prefix ex: <https://example.org/rail#> .
            ex:Lines25And36 a sh:NodeShape ; sh:targetClass ex:Section ;
              sh:property [ sh:path ex:line ; sh:in ( "25" "36" ) ] .
            ex:Line25 a sh:NodeShape ; sh:targetClass ex:Section ;
              sh:property [ sh:path ex:line ; sh:hasValue "25" ] .
            ex:Mixed a sh:NodeShape ; sh:targetClass ex:Section ;
              sh:property [ sh:path ex:line ; sh:in ( "25" "A1" "true" ) ] .
            ex:Number a sh:NodeShape ; sh:targetClass ex:Section ;
              sh:property [ sh:path ex:line ; sh:hasValue 25 ] ."#;
        let condition = |id: &str| {
            form_of(turtle, &format!("https://example.org/rail#{id}")).unwrap()["conditions"][0]
                .clone()
        };
        let line = "https://example.org/rail#line";
        assert_eq!(
            condition("Line25"),
            json!({ "path": [line], "op": "equals", "value": "25", "valueKind": "string" })
        );
        assert_eq!(
            condition("Lines25And36"),
            json!({ "path": [line], "op": "in", "value": "25\n36", "valueKind": "string" })
        );
        assert_eq!(condition("Mixed")["value"], "25\nA1\ntrue");
        assert_eq!(condition("Mixed")["valueKind"], "string");
        assert_eq!(condition("Number")["valueKind"], "literal");
    }

    /// The page's templates (enterprise#329): every rule that one makes opens in the builder.
    #[test]
    fn the_rules_of_the_templates_have_a_form() {
        let file: Value =
            serde_json::from_str(include_str!("../ui/test/policy-templates.json")).unwrap();
        let id = file["shape"].as_str().unwrap();
        for case in file["cases"].as_array().unwrap() {
            let form = form_of(case["turtle"].as_str().unwrap(), id);
            assert!(form.is_some(), "{}", case["name"]);
        }
    }

    #[test]
    fn dates_have_a_form_when_the_page_would_write_them_the_same() {
        let condition = |value: &str| {
            let turtle = format!(
                "@prefix sh: <http://www.w3.org/ns/shacl#> .
                 @prefix xsd: <{XSD}> .
                 <http://e/S> a sh:NodeShape ; sh:targetClass <http://e/C> ;
                   sh:property [ sh:path <http://e/d> ; sh:maxInclusive {value} ] ."
            );
            form_of(&turtle, "http://e/S").map(|f| f["conditions"][0].clone())
        };
        for (value, text, kind) in [
            ("\"2027-01-31\"^^xsd:date", "2027-01-31", "date"),
            ("\"2027-01-31+01:00\"^^xsd:date", "2027-01-31+01:00", "date"),
            (
                "\"2027-01-31T10:00:00Z\"^^xsd:dateTime",
                "2027-01-31T10:00:00Z",
                "dateTime",
            ),
            (
                "\"2027-01-31T10:00:00.25-05:30\"^^xsd:dateTime",
                "2027-01-31T10:00:00.25-05:30",
                "dateTime",
            ),
            ("\"2027-01-31\"", "2027-01-31", "literal"),
            ("120", "120", "literal"),
        ] {
            assert_eq!(
                condition(value),
                Some(
                    json!({ "path": ["http://e/d"], "op": "upTo", "value": text, "valueKind": kind })
                )
            );
        }
        for value in [
            "<http://e/x>",
            "\"soon\"^^xsd:date",
            "\"12027-01-31\"^^xsd:date",
            "\"2027-01-31é\"^^xsd:date",
            "\"2027-01-31T10:00\"^^xsd:dateTime",
            "\"2027-01-31T10:00:00.Z\"^^xsd:dateTime",
            "\"2027\"^^xsd:gYear",
        ] {
            assert_eq!(condition(value), None, "{value}");
        }
    }
}
