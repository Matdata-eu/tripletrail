//! Numbers by their value (#1751): `400`, `400.0` and `400e0` are one number, whatever their
//! datatype. A filter on a value (`?rating=400`) finds them all, and a facet lists them once,
//! in one way to write it.

use crate::tiles::number;
use oxsdatatypes::{Decimal, Double, Float, Integer};
use std::borrow::Cow;
use tripletrail::oxigraph::model::Term;

/// The one way a facet writes the number `text` holds: `400` for `400.0`, `4e2` and `+400`.
/// None when it is no number.
pub(crate) fn plain(text: &str) -> Option<String> {
    let text = text.trim();
    // Exactly, where they fit: an integer above 2^53 is no double.
    if let Ok(n) = text.parse::<Integer>() {
        return Some(n.to_string());
    }
    if let Ok(n) = text.parse::<Decimal>() {
        return Some(n.to_string());
    }
    let n = f64::from(text.parse::<Double>().ok()?);
    n.is_finite().then(|| written(n.abs(), n))
}

/// `n`, a float or a double of the size `size`, in the fewest digits that give it back.
fn written(size: f64, n: impl std::fmt::Display + std::fmt::LowerExp) -> String {
    if size == 0.0 {
        "0".to_owned()
    } else if (1e-9..1e18).contains(&size) {
        n.to_string()
    } else {
        format!("{n:e}")
    }
}

/// The number a literal of a numeric datatype holds, as [`plain`] writes it.
pub(crate) fn plain_term(t: &Term) -> Option<String> {
    number(t).filter(|n| n.is_finite())?;
    let Term::Literal(l) = t else {
        return None;
    };
    // The digits of the float, not those of the double nearest to it.
    if l.datatype() == tripletrail::oxigraph::model::vocab::xsd::FLOAT {
        let n = f32::from(l.value().parse::<Float>().ok()?);
        return Some(written(f64::from(n.abs()), n));
    }
    plain(l.value())
}

/// A double near the number a literal holds: the same one for all that [`plain_term`] writes
/// alike, and for little else. None where that gives none.
pub(crate) fn near(t: &Term) -> Option<f64> {
    number(t).filter(|n| n.is_finite())?;
    let Term::Literal(l) = t else {
        return None;
    };
    let n = if l.datatype() == tripletrail::oxigraph::model::vocab::xsd::FLOAT {
        plain_term(t)?.parse().ok()
    } else {
        l.value().trim().parse::<f64>().ok()
    };
    // Zero has one sign.
    Some(n? + 0.0)
}

/// A value as the facets list it: an IRI, a literal's text, or a number as [`plain`] has it.
pub(crate) fn value_text(t: &Term) -> Option<Cow<'_, str>> {
    match t {
        Term::NamedNode(n) => Some(n.as_str().into()),
        Term::Literal(l) => Some(plain_term(t).map_or_else(|| l.value().into(), Cow::Owned)),
        _ => None,
    }
}

/// The SPARQL condition that `var` has one of `values`: as text, or as the number it writes.
pub(crate) fn one_of(var: &str, values: &[&str]) -> String {
    let texts: Vec<String> = values.iter().map(|v| crate::json_string(v)).collect();
    let mut numbers: Vec<String> = values.iter().filter_map(|v| plain(v)).collect();
    numbers.sort_unstable();
    numbers.dedup();
    let text = format!("STR({var}) IN ({})", texts.join(", "));
    if numbers.is_empty() {
        text
    } else {
        // Of a value that is no number the second test is an error, which leaves the first.
        format!("({text} || {var} IN ({}))", numbers.join(", "))
    }
}

/// Counts of values, those of one number together, under its first term.
pub(crate) struct Merged {
    pub(crate) counted: Vec<(Option<Term>, u64)>,
    /// The terms of each number that came in several, and its place in `counted`: its count is
    /// a sum, in which what has it in two ways counts twice.
    pub(crate) several: Vec<(usize, Vec<Term>)>,
}

/// Puts the values of `counted` that are the same number together.
pub(crate) fn merged(counted: Vec<(Option<Term>, u64)>) -> Merged {
    let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut out: Vec<(Option<Term>, u64)> = Vec::with_capacity(counted.len());
    let mut several: std::collections::BTreeMap<usize, Vec<Term>> =
        std::collections::BTreeMap::new();
    for (term, n) in counted {
        let Some((term, text)) = term
            .as_ref()
            .and_then(|t| Some((t.clone(), plain_term(t)?)))
        else {
            out.push((term, n));
            continue;
        };
        if let Some(&i) = at.get(&text) {
            out[i].1 += n;
            several
                .entry(i)
                .or_insert_with(|| out[i].0.iter().cloned().collect())
                .push(term);
        } else {
            at.insert(text, out.len());
            out.push((Some(term), n));
        }
    }
    Merged {
        counted: out,
        several: several.into_iter().collect(),
    }
}

/// `VALUES` that bind `var` to the terms of each number of `several` and `?same` to its place.
pub(crate) fn same_values(several: &[(usize, Vec<Term>)], var: &str) -> String {
    let rows: Vec<String> = several
        .iter()
        .flat_map(|(i, terms)| terms.iter().map(move |t| format!("({t} {i})")))
        .collect();
    format!("VALUES ({var} ?same) {{ {} }}", rows.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tripletrail::oxigraph::model::{Literal, vocab::xsd};

    /// What is written alike is near the same double (#2603), so no pair is missed.
    #[test]
    fn numbers_written_alike_are_near_the_same_double() {
        let texts = [
            "400",
            "400.0",
            "4e2",
            "+400",
            "0400",
            "0",
            "-0",
            "-0.0",
            "-0e0",
            "0.1",
            "0.10",
            "1e-1",
            ".1",
            "9007199254740993",
            "9007199254740992",
            "9007199254740993.0",
            "1e30",
            "1E30",
            "100000000000000000000",
            "1e20",
            "1.5e-12",
            "0.0000000000015",
            "3.4028235e38",
            "16777217",
            "0.30000000000000004",
            "0.3",
            "12a",
            "INF",
        ];
        let kinds = [
            xsd::INTEGER,
            xsd::DECIMAL,
            xsd::DOUBLE,
            xsd::FLOAT,
            xsd::STRING,
        ];
        let terms: Vec<Term> = texts
            .iter()
            .flat_map(|t| kinds.map(|k| Literal::new_typed_literal(*t, k).into()))
            .collect();
        for a in &terms {
            assert_eq!(near(a).is_some(), plain_term(a).is_some(), "{a}");
            for b in &terms {
                if plain_term(a).is_some() && plain_term(a) == plain_term(b) {
                    let bits = |t| near(t).map(f64::to_bits);
                    assert_eq!(bits(a), bits(b), "{a} {b}");
                }
            }
        }
    }

    #[test]
    fn a_number_is_written_in_one_way() {
        for text in ["400", "400.0", "4e2", "400e0", "+400", "0400", " 400 "] {
            assert_eq!(plain(text).as_deref(), Some("400"), "{text}");
        }
        for (text, one) in [
            ("-0.50", "-0.5"),
            ("-0", "0"),
            ("-0e0", "0"),
            ("9007199254740993", "9007199254740993"),
            ("1e30", "1e30"),
            ("1.5E-12", "1.5e-12"),
        ] {
            assert_eq!(plain(text).as_deref(), Some(one), "{text}");
        }
        for text in ["", "INF", "NaN", "4 00", "12a", "0x10", "1650-01-01"] {
            assert_eq!(plain(text), None, "{text}");
        }
        let float = Term::from(Literal::new_typed_literal("0.10", xsd::FLOAT));
        assert_eq!(value_text(&float).as_deref(), Some("0.1"));
        // A text that looks like a number stays as it is.
        let code = Term::from(Literal::new_simple_literal("0400"));
        assert_eq!(value_text(&code).as_deref(), Some("0400"));
    }
}
