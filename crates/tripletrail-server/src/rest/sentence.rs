//! What is wrong with a record, in a sentence for someone who does not know SHACL (#2244): for a
//! violation of a shape without an `sh:message`. It begins with the property's name, so that it
//! can stand alone: "Kamernummer is missing.", "Oppervlakte must be 0 or more."

use super::Field;
use tripletrail::oxigraph::model::vocab::xsd;
use tripletrail::oxigraph::model::{Graph, NamedNode, NamedOrBlankNodeRef, Term, TermRef};
use tripletrail::shacl::Path;

/// The parameters of the constraints that a sentence tells of.
const TOLD: [&str; 14] = [
    "minCount",
    "maxCount",
    "datatype",
    "minInclusive",
    "minExclusive",
    "maxInclusive",
    "maxExclusive",
    "minLength",
    "maxLength",
    "pattern",
    "in",
    "class",
    "nodeKind",
    "hasValue",
];
/// The values of an `sh:in` that a sentence lists.
const LISTED: usize = 10;
/// The characters of a value, or of a pattern, that a sentence shows.
const SHOWN: usize = 80;

/// The parameters of the constraints of the property shape `p`, by the name of their property,
/// lists as their members.
pub(super) fn parameters(
    shapes: &Graph,
    p: NamedOrBlankNodeRef<'_>,
) -> Vec<(&'static str, Vec<Term>)> {
    TOLD.into_iter()
        .filter_map(|name| {
            let of = NamedNode::new_unchecked(format!("{}{name}", super::SH));
            let mut terms: Vec<Term> = Vec::new();
            for t in shapes.objects_for_subject_predicate(p, &of) {
                match crate::ogc::rdf_list(shapes, t).filter(|_| !matches!(t, TermRef::Literal(_)))
                {
                    Some(members) => {
                        terms.extend(members.into_iter().map(TermRef::into_owned));
                    }
                    None => terms.push(t.into_owned()),
                }
            }
            (!terms.is_empty()).then_some((name, terms))
        })
        .collect()
}

/// [`parameters`] of all property shapes of one path: a constraint may be of a shape beside the
/// class's own. The generated ones, which describe the data, only when there are no others. A
/// constraint that two shapes state differently is there without its parameter, as a refused
/// write does not say which of them it broke.
pub(super) fn parameters_of<'a>(
    shapes: &Graph,
    of: impl Iterator<Item = NamedOrBlankNodeRef<'a>>,
) -> Vec<(&'static str, Vec<Term>)> {
    let (generated, own): (Vec<_>, Vec<_>) =
        of.partition(|p| p.to_string().starts_with("<urn:tripletrail:shape:"));
    let mut out: Vec<(&'static str, Vec<Term>)> = Vec::new();
    for p in if own.is_empty() { generated } else { own } {
        for (name, terms) in parameters(shapes, p) {
            match out.iter_mut().find(|(n, _)| *n == name) {
                Some((_, known)) if *known != terms => known.clear(),
                Some(_) => {}
                None => out.push((name, terms)),
            }
        }
    }
    out
}

/// The property's name for the reader: the field's, else that of the property shape `p`, else
/// the end of the path's IRI. `None` for a violation of the record as a whole.
pub(super) fn name(
    field: Option<&Field>,
    shape: Option<(&Graph, NamedOrBlankNodeRef<'_>)>,
    path: Option<&Path>,
    lang: &str,
) -> Option<String> {
    if let Some(field) = field {
        return Some(field.title(lang).to_owned());
    }
    path?;
    shape
        .and_then(|(shapes, p)| {
            let names = crate::ogc::names_of(shapes, p);
            crate::ogc::name_for(&names, lang).map(str::to_owned)
        })
        .or_else(|| match path? {
            Path::Predicate(n) => Some(crate::ogc::local_name(n.as_str()).to_owned()),
            _ => None,
        })
}

/// What `constraint` (`sh:minCount`) asks of the property `name`, or `None` for a constraint that
/// has no sentence. `value`: the value that fails it.
pub(super) fn sentence(
    constraint: &str,
    parameters: &[(&'static str, Vec<Term>)],
    name: Option<&str>,
    value: Option<&Term>,
) -> Option<String> {
    let constraint = constraint.strip_prefix("sh:")?;
    let name = name.unwrap_or("This record");
    let asked = parameters
        .iter()
        .find(|(n, _)| *n == constraint)
        .map_or(&[][..], |(_, t)| t.as_slice());
    let one = asked.first().map(text);
    let whole = one.as_deref().and_then(|n| n.trim().parse::<u64>().ok());
    let v = value.filter(|v| !v.is_blank_node()).map_or_else(
        || "a value".to_owned(),
        |v| format!("“{}”", short(&text(v))),
    );
    Some(match constraint {
        "minCount" => match whole {
            Some(n) if n > 1 => format!("{name} has fewer than {n} values."),
            Some(_) => format!("{name} is missing."),
            None => format!("{name} is missing, or has too few values."),
        },
        "maxCount" => match whole {
            Some(0) => format!("{name} may not have a value."),
            Some(1) => format!("{name} has more than one value; one is allowed."),
            Some(n) => format!("{name} has more than {n} values."),
            None => format!("{name} has too many values."),
        },
        "datatype" => {
            let kinds: Vec<String> = asked.iter().map(kind).collect();
            if kinds.is_empty() {
                format!("{name}: {v} is not of the right type.")
            } else {
                let wanted = kinds.join(" or ");
                match value.and_then(|v| stored_as(v, asked)) {
                    Some(stored) => format!("{name}: {v} is {stored}, not {wanted}."),
                    None => format!("{name}: {v} is not {wanted}."),
                }
            }
        }
        "minInclusive" | "minExclusive" | "maxInclusive" | "maxExclusive" => {
            let Some(limit) = one else {
                return Some(format!("{name}: {v} is outside the range allowed."));
            };
            let date = matches!(asked.first(), Some(Term::Literal(l))
                if kind(&l.datatype().into_owned().into()).starts_with("a date"));
            match (constraint, date) {
                ("minInclusive", false) => format!("{name} must be {limit} or more."),
                ("minInclusive", true) => format!("{name} must be {limit} or later."),
                ("minExclusive", false) => format!("{name} must be more than {limit}."),
                ("minExclusive", true) => format!("{name} must be after {limit}."),
                ("maxInclusive", false) => format!("{name} must be {limit} or less."),
                ("maxInclusive", true) => format!("{name} must be {limit} or earlier."),
                (_, false) => format!("{name} must be less than {limit}."),
                (_, true) => format!("{name} must be before {limit}."),
            }
        }
        "minLength" | "maxLength" => {
            let (short, bound) = if constraint == "minLength" {
                ("short", "at least")
            } else {
                ("long", "at most")
            };
            match whole {
                Some(n) => format!(
                    "{name}: {v} is too {short}; it takes {bound} {n} character{}.",
                    if n == 1 { "" } else { "s" }
                ),
                None => format!("{name}: {v} is too {short}."),
            }
        }
        "pattern" => match one {
            Some(p) => format!(
                "{name}: {v} is not written as asked: it does not match {}.",
                short(&p)
            ),
            None => format!("{name}: {v} is not written as asked."),
        },
        "in" => {
            if asked.is_empty() {
                format!("{name}: {v} is not one of the values allowed.")
            } else {
                let mut listed: Vec<String> =
                    asked.iter().take(LISTED).map(|t| short(&text(t))).collect();
                if asked.len() > LISTED {
                    listed.push(format!("and {} more", asked.len() - LISTED));
                }
                format!("{name}: {v} is not one of: {}.", listed.join(", "))
            }
        }
        "class" => match one {
            Some(class) => format!("{name}: {v} is not in the dataset as a record of {class}."),
            None => format!("{name}: {v} is not a record of the right class."),
        },
        "nodeKind" => {
            let is = if matches!(value, Some(Term::Literal(_))) {
                "text"
            } else {
                "a link"
            };
            match one.as_deref() {
                Some("IRI") => format!("{name}: {v} must be a link to a record (an IRI)."),
                Some("Literal") => format!("{name}: {v} must be a value, not {is}."),
                Some("BlankNode") => format!("{name}: {v} must be a nested record, not {is}."),
                Some("BlankNodeOrIRI") => {
                    format!("{name}: {v} must be a link or a nested record, not {is}.")
                }
                Some("IRIOrLiteral" | "BlankNodeOrLiteral") => {
                    format!("{name}: {v} is not of a kind that is allowed.")
                }
                _ => format!("{name}: {v} is not of the right kind."),
            }
        }
        "hasValue" => match one {
            Some(asked) => format!("{name} must have the value “{}”.", short(&asked)),
            None => format!("{name} does not have the value it must have."),
        },
        "uniqueLang" => format!("{name} has more than one text in the same language."),
        _ => return None,
    })
}

/// A term as a reader knows it: a literal's text, the end of an IRI.
fn text(t: &Term) -> String {
    match t {
        Term::Literal(l) => l.value().to_owned(),
        Term::NamedNode(n) => crate::ogc::local_name(n.as_str()).to_owned(),
        t => t.to_string(),
    }
}

fn short(s: &str) -> String {
    match s.char_indices().nth(SHOWN) {
        Some((end, _)) => format!("{}…", &s[..end]),
        None => s.to_owned(),
    }
}

/// A datatype in words, with its article.
fn kind(datatype: &Term) -> String {
    let Term::NamedNode(n) = datatype else {
        return "of the right type".to_owned();
    };
    let named = match n
        .as_str()
        .strip_prefix(xsd::STRING.as_str().trim_end_matches("string"))
    {
        Some(
            "integer" | "int" | "long" | "short" | "byte" | "nonNegativeInteger" | "unsignedInt"
            | "unsignedLong" | "unsignedShort" | "unsignedByte",
        ) => "a whole number",
        Some("positiveInteger") => "a whole number above 0",
        Some("negativeInteger") => "a whole number below 0",
        Some("nonPositiveInteger") => "a whole number of 0 or less",
        Some("decimal" | "double" | "float") => "a number",
        Some("boolean") => "true or false",
        Some("date") => "a date",
        Some("dateTime" | "dateTimeStamp") => "a date and time",
        Some("time") => "a time",
        Some("gYear") => "a year",
        Some("gYearMonth") => "a month of a year",
        Some("duration" | "dayTimeDuration" | "yearMonthDuration") => "a duration",
        Some("anyURI") => "a web address",
        Some("string") => "text",
        _ => match n.as_str() {
            "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString" => "text with a language",
            "http://www.opengis.net/ont/geosparql#wktLiteral" => "a geometry (WKT)",
            iri => return format!("of the type {}", crate::ogc::local_name(iri)),
        },
    };
    named.to_owned()
}

/// What `v` is, when that says more than that it isn't `asked`: `5` that is kept as text can look
/// like a number.
fn stored_as(v: &Term, asked: &[Term]) -> Option<String> {
    let l = match v {
        Term::Literal(l) => l,
        Term::BlankNode(_) => return Some("a nested record".to_owned()),
        _ => return Some("a link".to_owned()),
    };
    let own = kind(&l.datatype().into_owned().into());
    let same = asked.iter().any(|a| kind(a) == own);
    let text = l.datatype() == xsd::STRING;
    (!same && !(text && l.value().trim().parse::<f64>().is_err())).then_some(own)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tripletrail::oxigraph::model::Literal;

    fn x(local: &str) -> Term {
        NamedNode::new_unchecked(format!("http://www.w3.org/2001/XMLSchema#{local}")).into()
    }

    fn typed(value: &str, datatype: &str) -> Term {
        let Term::NamedNode(d) = x(datatype) else {
            unreachable!()
        };
        Literal::new_typed_literal(value, d).into()
    }

    fn said(constraint: &'static str, asked: Vec<Term>, value: Option<Term>) -> String {
        sentence(
            &format!("sh:{constraint}"),
            &[(constraint, asked)],
            Some("Area"),
            value.as_ref(),
        )
        .unwrap()
    }

    #[test]
    fn each_constraint_has_a_sentence_with_the_name() {
        let n = |n: &str| vec![typed(n, "integer")];
        let s = |s: &str| Some(typed(s, "string"));
        let iri = |i: &str| Term::from(NamedNode::new_unchecked(format!("http://e.org/{i}")));
        let sh = |k: &str| {
            vec![Term::from(NamedNode::new_unchecked(format!(
                "{}{k}",
                super::super::SH
            )))]
        };
        for (got, want) in [
            (said("minCount", n("1"), None), "Area is missing."),
            (
                said("minCount", n("2"), None),
                "Area has fewer than 2 values.",
            ),
            (
                said("maxCount", n("1"), None),
                "Area has more than one value; one is allowed.",
            ),
            (
                said("maxCount", n("3"), None),
                "Area has more than 3 values.",
            ),
            (
                said("minInclusive", n("0"), None),
                "Area must be 0 or more.",
            ),
            (
                said("maxExclusive", n("9"), None),
                "Area must be less than 9.",
            ),
            (
                said("minInclusive", vec![typed("2026-01-01", "date")], None),
                "Area must be 2026-01-01 or later.",
            ),
            (
                said("datatype", vec![x("decimal")], s("groot")),
                "Area: “groot” is not a number.",
            ),
            (
                said("datatype", vec![x("decimal")], s("5")),
                "Area: “5” is text, not a number.",
            ),
            (
                said("datatype", vec![x("integer")], Some(typed("x", "integer"))),
                "Area: “x” is not a whole number.",
            ),
            (
                said("datatype", vec![x("date"), x("dateTime")], Some(iri("R1"))),
                "Area: “R1” is a link, not a date or a date and time.",
            ),
            (
                said("minLength", n("1"), s("")),
                "Area: “” is too short; it takes at least 1 character.",
            ),
            (
                said("maxLength", n("3"), s("ABCD")),
                "Area: “ABCD” is too long; it takes at most 3 characters.",
            ),
            (
                said("pattern", vec![typed("^[A-Z]+$", "string")], s("ab")),
                "Area: “ab” is not written as asked: it does not match ^[A-Z]+$.",
            ),
            (
                said("in", vec![typed("A", "string"), iri("B")], s("C")),
                "Area: “C” is not one of: A, B.",
            ),
            (
                said("class", vec![iri("Street")], Some(iri("R9"))),
                "Area: “R9” is not in the dataset as a record of Street.",
            ),
            (
                said("nodeKind", sh("IRI"), s("Main")),
                "Area: “Main” must be a link to a record (an IRI).",
            ),
            (
                said("nodeKind", sh("Literal"), Some(iri("R9"))),
                "Area: “R9” must be a value, not a link.",
            ),
            // Without the shape at hand.
            (
                said("minInclusive", vec![], s("3")),
                "Area: “3” is outside the range allowed.",
            ),
        ] {
            assert_eq!(got, want);
        }
        assert_eq!(sentence("sh:xone", &[], Some("Area"), None), None);
        let many = (0..12).map(|i| typed(&i.to_string(), "integer")).collect();
        assert_eq!(
            said("in", many, s("C")),
            "Area: “C” is not one of: 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, and 2 more."
        );
    }
}
