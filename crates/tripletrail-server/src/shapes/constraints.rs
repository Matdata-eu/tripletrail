//! The SHACL Core constraints the shapes editor sets and removes (#1136): `POST …/shapes/edit`
//! takes `{"shape", "path"?, "constraint", "value"}` beside the reader settings, and
//! `GET …/shapes/outline` gives each shape's constraints in the same forms.
//!
//! Values in JSON: an IRI as a string (`class`, `datatype`, the property-pair constraints, the
//! shapes of `node`, `not` and `qualifiedValueShape`); a count as a whole number of 0 or more;
//! a flag as `true` (`false` removes it); a list (`languageIn`, `and`, `or`, `xone`, `in`,
//! `ignoredProperties`) as an array, written as an RDF list. A value term (`hasValue`, the
//! members of `in`, the range bounds) is a number, a boolean or a string (a literal of that
//! type), `{"iri"}`, or `{"value", "datatype"?, "lang"?}`.

use crate::HttpError;
use serde_json::{Value, json};
use tripletrail::oxigraph::model::vocab::{rdf, xsd};
use tripletrail::oxigraph::model::{
    BlankNode, Graph, Literal, NamedNode, NamedNodeRef, NamedOrBlankNode, NamedOrBlankNodeRef,
    Term, TermRef, Triple,
};

const SH: &str = "http://www.w3.org/ns/shacl#";

/// What a constraint's value is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Form {
    /// An IRI: a class, a datatype, a property or a shape.
    Iri,
    /// A whole number of 0 or more.
    Count,
    /// A value term (`hasValue`, the range bounds).
    Term,
    /// A list of value terms (`in`).
    Terms,
    /// A list of IRIs (`and`, `or`, `xone`, `ignoredProperties`).
    Iris,
    /// A list of language tags (`languageIn`).
    Langs,
    /// `true`, or nothing.
    Flag,
    /// A regular expression (`pattern`).
    Pattern,
    /// The flags of the pattern, among `s`, `m`, `i`, `x` and `q`.
    Flags,
    /// One of the six node kinds, by local name or IRI.
    NodeKind,
    /// One of the severities, by local name or IRI.
    Severity,
    /// A text, by language (`message`).
    Text,
}

impl Form {
    /// Its name in `GET …/shapes/form`, from which the Shapes page picks the field (#1137).
    pub(crate) fn name(self) -> &'static str {
        match self {
            Form::Iri => "iri",
            Form::Count => "count",
            Form::Term => "term",
            Form::Terms => "terms",
            Form::Iris => "iris",
            Form::Langs => "langs",
            Form::Flag => "flag",
            Form::Pattern => "pattern",
            Form::Flags => "flags",
            Form::NodeKind => "nodeKind",
            Form::Severity => "severity",
            Form::Text => "text",
        }
    }
}

/// Where a constraint goes: on a property shape, a node shape, or either.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum On {
    Property,
    Node,
    Both,
}

/// The constraints: their name in the API (the local name of their predicate), form and shape.
pub(crate) const CONSTRAINTS: [(&str, Form, On); 34] = [
    ("class", Form::Iri, On::Property),
    ("datatype", Form::Iri, On::Property),
    ("nodeKind", Form::NodeKind, On::Property),
    ("minCount", Form::Count, On::Property),
    ("maxCount", Form::Count, On::Property),
    ("minExclusive", Form::Term, On::Property),
    ("minInclusive", Form::Term, On::Property),
    ("maxExclusive", Form::Term, On::Property),
    ("maxInclusive", Form::Term, On::Property),
    ("minLength", Form::Count, On::Property),
    ("maxLength", Form::Count, On::Property),
    ("pattern", Form::Pattern, On::Property),
    ("flags", Form::Flags, On::Property),
    ("languageIn", Form::Langs, On::Property),
    ("uniqueLang", Form::Flag, On::Property),
    ("equals", Form::Iri, On::Property),
    ("disjoint", Form::Iri, On::Property),
    ("lessThan", Form::Iri, On::Property),
    ("lessThanOrEquals", Form::Iri, On::Property),
    ("node", Form::Iri, On::Property),
    ("qualifiedValueShape", Form::Iri, On::Property),
    ("qualifiedMinCount", Form::Count, On::Property),
    ("qualifiedMaxCount", Form::Count, On::Property),
    ("qualifiedValueShapesDisjoint", Form::Flag, On::Property),
    ("and", Form::Iris, On::Property),
    ("or", Form::Iris, On::Property),
    ("xone", Form::Iris, On::Property),
    ("not", Form::Iri, On::Property),
    ("hasValue", Form::Term, On::Property),
    ("in", Form::Terms, On::Property),
    ("severity", Form::Severity, On::Both),
    ("message", Form::Text, On::Both),
    ("closed", Form::Flag, On::Node),
    ("ignoredProperties", Form::Iris, On::Node),
];

const NODE_KINDS: [&str; 6] = [
    "IRI",
    "BlankNode",
    "Literal",
    "BlankNodeOrIRI",
    "BlankNodeOrLiteral",
    "IRIOrLiteral",
];
const SEVERITIES: [&str; 5] = ["Violation", "Warning", "Info", "Debug", "Trace"];

fn sh(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{SH}{local}"))
}

/// The constraint of that name: its predicate, form and shape.
pub(crate) fn constraint(name: &str) -> Result<(NamedNode, Form, On), HttpError> {
    CONSTRAINTS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(n, f, o)| (sh(n), *f, *o))
        .ok_or_else(|| {
            HttpError::bad_request(format!(
                "Unknown constraint {name}: the constraints are {}",
                CONSTRAINTS.map(|(n, _, _)| n).join(", ")
            ))
        })
}

/// The constraint whose predicate is `iri`: its name and form.
pub(crate) fn by_predicate(iri: &str) -> Option<(&'static str, Form)> {
    let local = iri.strip_prefix(SH)?;
    CONSTRAINTS
        .iter()
        .find(|(n, _, _)| *n == local)
        .map(|(n, f, _)| (*n, *f))
}

/// The objects a constraint is set to, with the triples of its RDF list when it is one: none
/// removes it. An invalid value is `400`, naming the constraint.
pub(crate) fn objects(
    name: &str,
    form: Form,
    value: &Value,
    lang: Option<&str>,
) -> Result<(Vec<Term>, Vec<Triple>), HttpError> {
    let bad = |what: &str| HttpError::bad_request(format!("edit: {name} is {what}, not {value}"));
    let iri = |v: &Value| -> Option<NamedNode> { v.as_str().and_then(|s| NamedNode::new(s).ok()) };
    let one = |t: Term| Ok((vec![t], Vec::new()));
    if value.is_null() || value.as_str() == Some("") || value.as_array().is_some_and(Vec::is_empty)
    {
        return Ok((Vec::new(), Vec::new()));
    }
    match form {
        Form::Iri => one(iri(value).ok_or_else(|| bad("an IRI"))?.into()),
        Form::Count => {
            let n = match value {
                Value::Number(n) => n.as_u64(),
                Value::String(s) => s.trim().parse::<u64>().ok(),
                _ => None,
            }
            .ok_or_else(|| bad("a whole number of 0 or more"))?;
            one(Literal::new_typed_literal(n.to_string(), xsd::INTEGER).into())
        }
        Form::Term => one(term(value).ok_or_else(|| bad(TERM))?),
        Form::Flag => match value {
            Value::Bool(true) => one(Literal::new_typed_literal("true", xsd::BOOLEAN).into()),
            Value::Bool(false) => Ok((Vec::new(), Vec::new())),
            _ => Err(bad("true or false")),
        },
        Form::Pattern => {
            let p = value.as_str().ok_or_else(|| bad("a regular expression"))?;
            tripletrail::shacl::compile_pattern(p, "").map_err(|e| {
                HttpError::bad_request(format!("edit: pattern {p} is no regular expression: {e}"))
            })?;
            one(Literal::new_simple_literal(p).into())
        }
        Form::Flags => {
            let f = value
                .as_str()
                .filter(|f| f.chars().all(|c| "smixq".contains(c)))
                .ok_or_else(|| bad("flags among s, m, i, x and q"))?;
            one(Literal::new_simple_literal(f).into())
        }
        Form::NodeKind | Form::Severity => {
            let names: &[&str] = if form == Form::NodeKind {
                &NODE_KINDS
            } else {
                &SEVERITIES
            };
            let v = value.as_str().unwrap_or_default();
            let local = v.strip_prefix(SH).unwrap_or(v);
            if names.contains(&local) {
                one(sh(local).into())
            } else {
                Err(bad(&format!("one of {}", names.join(", "))))
            }
        }
        Form::Text => {
            let s = value.as_str().ok_or_else(|| bad("a text"))?;
            one(match lang {
                Some(l) => Literal::new_language_tagged_literal(s, l)
                    .map_err(|e| HttpError::bad_request(format!("edit: lang {l}: {e}")))?
                    .into(),
                None => Literal::new_simple_literal(s).into(),
            })
        }
        Form::Iris | Form::Terms | Form::Langs => {
            let items = match value {
                Value::Array(items) => items.clone(),
                v => vec![v.clone()],
            };
            let members = items
                .iter()
                .map(|v| match form {
                    Form::Iris => iri(v).map(Term::from).ok_or_else(|| bad("a list of IRIs")),
                    Form::Terms => term(v).ok_or_else(|| bad(&format!("a list of {TERM}s"))),
                    _ => v
                        .as_str()
                        .and_then(|l| Literal::new_language_tagged_literal("x", l).ok().map(|_| l))
                        .map(|l| Literal::new_simple_literal(l).into())
                        .ok_or_else(|| bad("a list of language tags")),
                })
                .collect::<Result<Vec<Term>, _>>()?;
            let (head, triples) = list(members);
            Ok((vec![head], triples))
        }
    }
}

/// The range bounds: a value of the property's own datatype, so that values compare (#1304).
pub(crate) const RANGE: [&str; 4] = [
    "minInclusive",
    "minExclusive",
    "maxInclusive",
    "maxExclusive",
];

/// A range bound (`objects`' one term for it) checked and typed (#1304): of `datatype`, the
/// property's, when it has one (its lexical form must be one of that datatype); else a number
/// or a date, typed as one. Anything else is `400`, naming the constraint: a bound that can't
/// be compared with the values would flag every record.
pub(crate) fn bound(
    name: &str,
    given: Term,
    datatype: Option<NamedNodeRef<'_>>,
    value: &Value,
) -> Result<Term, HttpError> {
    let Term::Literal(l) = given else {
        return Err(HttpError::bad_request(format!(
            "edit: {name} is a number or a date, not {value}"
        )));
    };
    let text = l.value().trim();
    // As given when typed, as the property's datatype says when it has one.
    let own = (l.datatype() != xsd::STRING).then(|| l.datatype().into_owned());
    match datatype.map(NamedNodeRef::into_owned).or(own) {
        Some(dt) => {
            if fits(text, dt.as_ref()) {
                Ok(Literal::new_typed_literal(text, dt).into())
            } else {
                let short = dt
                    .as_str()
                    .strip_prefix(xsd::INTEGER.as_str().trim_end_matches("integer"))
                    .map_or_else(|| dt.as_str().to_owned(), |l| format!("xsd:{l}"));
                Err(HttpError::bad_request(format!(
                    "edit: {name} is a value of the property's datatype ({short}), not {value}"
                )))
            }
        }
        None => [
            xsd::INTEGER,
            xsd::DECIMAL,
            xsd::DOUBLE,
            xsd::DATE_TIME,
            xsd::DATE,
        ]
        .into_iter()
        .find(|dt| fits(text, *dt))
        .map(|dt| Literal::new_typed_literal(text, dt).into())
        .ok_or_else(|| {
            HttpError::bad_request(format!("edit: {name} is a number or a date, not {value}"))
        }),
    }
}

/// Whether `text` is a value of `datatype`: checked for XSD's numbers, dates and times, and
/// booleans; any text for other datatypes (a text compares as a text).
fn fits(text: &str, datatype: NamedNodeRef<'_>) -> bool {
    use oxsdatatypes::{
        Boolean, Date, DateTime, Decimal, Double, Duration, Float, GYear, Integer, Time,
    };
    use std::str::FromStr;
    let Some(local) = datatype
        .as_str()
        .strip_prefix("http://www.w3.org/2001/XMLSchema#")
    else {
        return true;
    };
    match local {
        "integer" | "long" | "int" | "short" | "byte" | "nonNegativeInteger"
        | "nonPositiveInteger" | "positiveInteger" | "negativeInteger" | "unsignedLong"
        | "unsignedInt" | "unsignedShort" | "unsignedByte" => Integer::from_str(text).is_ok(),
        "decimal" => Decimal::from_str(text).is_ok(),
        "double" => Double::from_str(text).is_ok(),
        "float" => Float::from_str(text).is_ok(),
        "boolean" => Boolean::from_str(text).is_ok(),
        "date" => Date::from_str(text).is_ok(),
        "dateTime" => DateTime::from_str(text).is_ok(),
        "time" => Time::from_str(text).is_ok(),
        "gYear" => GYear::from_str(text).is_ok(),
        "duration" => Duration::from_str(text).is_ok(),
        _ => true,
    }
}

const TERM: &str =
    "a value: a number, a boolean, a text, {\"iri\"} or {\"value\", \"datatype\"?, \"lang\"?}";

/// A value term from its JSON form.
fn term(v: &Value) -> Option<Term> {
    Some(match v {
        Value::Bool(b) => Literal::from(*b).into(),
        Value::Number(n) => {
            let dt = if n.is_f64() {
                xsd::DECIMAL
            } else {
                xsd::INTEGER
            };
            Literal::new_typed_literal(crate::json_number::lexical(n, dt)?, dt).into()
        }
        Value::String(s) => Literal::new_simple_literal(s).into(),
        Value::Object(o) => {
            if let Some(i) = o.get("iri") {
                NamedNode::new(i.as_str()?).ok()?.into()
            } else {
                let value = o.get("value")?.as_str()?;
                match (o.get("datatype"), o.get("lang")) {
                    (Some(d), None) => {
                        Literal::new_typed_literal(value, NamedNode::new(d.as_str()?).ok()?).into()
                    }
                    (None, Some(l)) => Literal::new_language_tagged_literal(value, l.as_str()?)
                        .ok()?
                        .into(),
                    (None, None) => Literal::new_simple_literal(value).into(),
                    _ => return None,
                }
            }
        }
        _ => return None,
    })
}

/// A term in its JSON form, as `term` reads it.
fn term_json(t: TermRef<'_>) -> Value {
    match t {
        TermRef::NamedNode(n) => json!({ "iri": n.as_str() }),
        TermRef::Literal(l) => {
            let dt = l.datatype();
            if let Some(lang) = l.language() {
                json!({ "value": l.value(), "lang": tripletrail::language::format_language_tag(lang) })
            } else if dt == xsd::STRING {
                json!(l.value())
            } else if dt == xsd::BOOLEAN {
                json!(l.value() == "true")
            } else if let (true, Ok(i)) = (dt == xsd::INTEGER, l.value().parse::<i64>()) {
                json!(i)
            } else {
                json!({ "value": l.value(), "datatype": dt.as_str() })
            }
        }
        _ => Value::Null,
    }
}

/// An RDF list of `members`: its head and its triples.
pub(crate) fn list(members: Vec<Term>) -> (Term, Vec<Triple>) {
    let mut head: Term = rdf::NIL.into_owned().into();
    let mut triples = Vec::new();
    for m in members.into_iter().rev() {
        let cell = BlankNode::default();
        triples.push(Triple::new(cell.clone(), rdf::FIRST, m));
        triples.push(Triple::new(cell.clone(), rdf::REST, head));
        head = cell.into();
    }
    (head, triples)
}

/// The members of the RDF list at `head`.
pub(crate) fn members<'a>(graph: &'a Graph, head: TermRef<'a>) -> Vec<TermRef<'a>> {
    let mut out = Vec::new();
    let mut at = head;
    while let Some(cell) = node(at) {
        let Some(first) = graph.object_for_subject_predicate(cell, rdf::FIRST) else {
            break;
        };
        out.push(first);
        match graph.object_for_subject_predicate(cell, rdf::REST) {
            Some(next) if out.len() < 100_000 => at = next,
            _ => break,
        }
    }
    out
}

fn node(t: TermRef<'_>) -> Option<NamedOrBlankNodeRef<'_>> {
    match t {
        TermRef::BlankNode(b) => Some(b.into()),
        _ => None,
    }
}

/// Removes the blank nodes `object` reaches that nothing else in `graph` points to: the cells of
/// a removed list.
pub(crate) fn remove_unused(graph: &mut Graph, object: TermRef<'_>) {
    let mut todo: Vec<NamedOrBlankNode> =
        node(object).map(|n| n.into_owned()).into_iter().collect();
    while let Some(n) = todo.pop() {
        let NamedOrBlankNode::BlankNode(b) = &n else {
            continue;
        };
        if graph.triples_for_object(b).next().is_some() {
            continue;
        }
        let triples: Vec<Triple> = graph
            .triples_for_subject(&n)
            .map(|t| t.into_owned())
            .collect();
        for t in &triples {
            graph.remove(t);
            if let Term::BlankNode(o) = &t.object {
                todo.push(o.clone().into());
            }
        }
    }
}

/// The constraints of `subject`, in the forms `objects` reads: one value each, a list as an
/// array, and the messages by language (`messageByLanguage`).
pub(crate) fn of(
    graph: &Graph,
    subject: NamedOrBlankNodeRef<'_>,
) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    // Those set in a way these forms cannot give (#1137): an inline shape, a list with inline
    // members, several values. Named, not given, so that an editor shows them as set in the
    // Turtle and does not replace them unknowingly.
    let mut in_turtle = Vec::new();
    for (name, form, _) in CONSTRAINTS {
        let p = sh(name);
        let values: Vec<TermRef<'_>> = graph.objects_for_subject_predicate(subject, &p).collect();
        let Some(first) = values.first().copied() else {
            continue;
        };
        let plain = |t: TermRef<'_>| matches!(t, TermRef::NamedNode(_) | TermRef::Literal(_));
        let list = |t: TermRef<'_>| {
            (t == rdf::NIL.into() || node(t).is_some()) && members(graph, t).into_iter().all(plain)
        };
        let shown = match form {
            Form::Text => values.iter().all(|v| matches!(v, TermRef::Literal(_))),
            _ if values.len() > 1 => false,
            Form::Iri | Form::NodeKind | Form::Severity => matches!(first, TermRef::NamedNode(_)),
            Form::Iris | Form::Langs | Form::Terms => list(first),
            Form::Term => plain(first),
            _ => matches!(first, TermRef::Literal(_)),
        };
        if !shown {
            in_turtle.push(name);
            continue;
        }
        let v = match form {
            Form::Iri | Form::NodeKind | Form::Severity => match first {
                TermRef::NamedNode(n) => match form {
                    Form::Iri => json!(n.as_str()),
                    _ => json!(n.as_str().strip_prefix(SH).unwrap_or(n.as_str())),
                },
                _ => json!(null),
            },
            Form::Iris | Form::Langs => json!(
                members(graph, first)
                    .into_iter()
                    .map(|m| match m {
                        TermRef::NamedNode(n) => json!(n.as_str()),
                        TermRef::Literal(l) => json!(l.value()),
                        _ => Value::Null,
                    })
                    .collect::<Vec<_>>()
            ),
            Form::Terms => json!(
                members(graph, first)
                    .into_iter()
                    .map(term_json)
                    .collect::<Vec<_>>()
            ),
            Form::Term => term_json(first),
            Form::Count => match first {
                TermRef::Literal(l) => l
                    .value()
                    .parse::<u64>()
                    .map_or_else(|_| json!(l.value()), |n| json!(n)),
                _ => Value::Null,
            },
            Form::Flag => json!(matches!(first, TermRef::Literal(l) if l.value() == "true")),
            Form::Pattern | Form::Flags => match first {
                TermRef::Literal(l) => json!(l.value()),
                _ => Value::Null,
            },
            Form::Text => {
                let mut by_lang = serde_json::Map::new();
                for v in &values {
                    if let TermRef::Literal(l) = v {
                        let lang = l.language().unwrap_or("");
                        by_lang.insert(
                            tripletrail::language::format_language_tag(lang).into_owned(),
                            json!(l.value()),
                        );
                    }
                }
                let first = by_lang
                    .get("")
                    .or_else(|| by_lang.get("en"))
                    .or_else(|| by_lang.values().next())
                    .cloned()
                    .unwrap_or(Value::Null);
                if by_lang.len() > 1 || by_lang.keys().any(|k| !k.is_empty()) {
                    out.insert(format!("{name}ByLanguage"), Value::Object(by_lang));
                }
                first
            }
        };
        out.insert(name.to_owned(), v);
    }
    if !in_turtle.is_empty() {
        out.insert("inTurtle".to_owned(), json!(in_turtle));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(name: &str, value: Value) -> Result<(Vec<Term>, Vec<Triple>), u16> {
        let (_, form, _) = constraint(name).map_err(|e| e.0)?;
        objects(name, form, &value, None).map_err(|e| e.0)
    }

    /// Each form reads its JSON, and answers 400 naming the constraint for a wrong value.
    #[test]
    fn values_are_read_by_form() {
        assert_eq!(
            set("minCount", json!(1)).unwrap().0,
            vec![Term::from(Literal::new_typed_literal("1", xsd::INTEGER))]
        );
        for (name, wrong) in [
            ("minCount", json!(-1)),
            ("maxLength", json!("many")),
            ("class", json!("not an iri")),
            ("nodeKind", json!("Thing")),
            ("severity", json!("Fatal")),
            ("pattern", json!("(")),
            ("flags", json!("g")),
            ("languageIn", json!(["not a tag!"])),
            ("uniqueLang", json!("yes")),
            ("hasValue", json!([1])),
            ("in", json!([{ "iri": "nope" }])),
        ] {
            let e = constraint(name)
                .and_then(|(_, f, _)| objects(name, f, &wrong, None))
                .err()
                .unwrap_or_else(|| panic!("{name} took {wrong}"));
            assert_eq!(e.0, 400);
            assert!(e.1.contains(name), "{}", e.1);
        }
        assert_eq!(set("unknown", json!(1)).err(), Some(400));
        assert_eq!(
            set("nodeKind", json!("IRI")).unwrap().0,
            vec![Term::from(sh("IRI"))]
        );
        assert_eq!(
            set("severity", json!(format!("{SH}Warning"))).unwrap().0,
            vec![Term::from(sh("Warning"))]
        );
        let pattern = Term::from(Literal::new_simple_literal(r"^\i\c*$"));
        assert_eq!(set("pattern", json!(r"^\i\c*$")).unwrap().0, vec![pattern]);
        // null, "", [] and false remove.
        for (name, v) in [
            ("minCount", Value::Null),
            ("pattern", json!("")),
            ("in", json!([])),
            ("closed", json!(false)),
        ] {
            assert!(set(name, v).unwrap().0.is_empty(), "{name}");
        }
    }

    /// Lists and value terms go there and back in the same JSON.
    #[test]
    fn lists_and_terms_round_trip() {
        let s = NamedNode::new_unchecked("urn:s");
        let mut g = Graph::new();
        let values = [
            (
                "in",
                json!([{ "iri": "urn:a" }, "b", 3, true, { "value": "c", "lang": "en" }]),
            ),
            ("languageIn", json!(["en", "nl-BE"])),
            ("or", json!(["urn:A", "urn:B"])),
            (
                "minInclusive",
                json!({ "value": "2020-01-01", "datatype": format!("{}", xsd::DATE.as_str()) }),
            ),
            ("hasValue", json!({ "iri": "urn:v" })),
            ("maxCount", json!(2)),
        ];
        for (name, v) in &values {
            let (_, form, _) = constraint(name).unwrap();
            let (objects, triples) = objects(name, form, v, None).unwrap();
            for o in objects {
                g.insert(&Triple::new(s.clone(), sh(name), o));
            }
            for t in &triples {
                g.insert(t);
            }
        }
        let out = of(&g, s.as_ref().into());
        for (name, v) in &values {
            assert_eq!(&out[*name], v, "{name}");
        }
        // Removing a list removes its cells.
        let head = g
            .object_for_subject_predicate(&s, &sh("in"))
            .unwrap()
            .into_owned();
        g.remove(&Triple::new(s.clone(), sh("in"), head.clone()));
        let before = g.len();
        remove_unused(&mut g, head.as_ref());
        assert_eq!(before - g.len(), 10);
    }
}
