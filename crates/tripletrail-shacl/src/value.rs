//! Literal values: ordering for the range and property pair constraints, and well-formedness
//! for `sh:datatype`.

use oxigraph::model::{Literal, Term};
use oxsdatatypes::{
    Boolean, Date, DateTime, DayTimeDuration, Double, Duration, Float, GDay, GMonth, GMonthDay,
    GYear, GYearMonth, Time, YearMonthDuration,
};
use std::cmp::Ordering;
use std::str::FromStr;

pub(crate) const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
const RDF_LANG_STRING: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString";

/// A literal as SPARQL's `<` sees it.
#[derive(Debug, Clone, PartialEq, PartialOrd)]
enum Value<'a> {
    Number(Number<'a>),
    String(&'a str),
    Boolean(bool),
    DateTime(DateTime),
    Date(Date),
    Time(Time),
    Duration(Duration),
    Year(GYear),
    YearMonth(GYearMonth),
    MonthDay(GMonthDay),
    Month(GMonth),
    Day(GDay),
}

/// Whether `s` is of `xsd:double` or `xsd:float`: Rust also reads `inf`, `Infinity` and `nan`
/// (#2562).
fn is_double(s: &str) -> bool {
    let digits = |b: u8| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E');
    matches!(s, "INF" | "+INF" | "-INF" | "NaN")
        || s.bytes().all(digits) && s.parse::<f64>().is_ok()
}

/// A number, compared as SPARQL does (#2560): integers and decimals exactly, whatever their
/// number of digits, with a float as floats, and with a double as doubles.
#[derive(Debug, Clone, Copy)]
enum Number<'a> {
    /// The lexical form of an integer or a decimal.
    Exact(&'a str),
    Float(f32),
    Double(f64),
}

impl Number<'_> {
    fn double(self) -> Option<f64> {
        match self {
            Self::Exact(s) => s.parse().ok(),
            Self::Float(f) => Some(f.into()),
            Self::Double(d) => Some(d),
        }
    }

    fn float(self) -> Option<f32> {
        match self {
            Self::Exact(s) => s.parse().ok(),
            Self::Float(f) => Some(f),
            Self::Double(_) => None,
        }
    }
}

impl PartialEq for Number<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.partial_cmp(other) == Some(Ordering::Equal)
    }
}

impl PartialOrd for Number<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        match (*self, *other) {
            (Self::Exact(a), Self::Exact(b)) => Some(compare_exact(a, b)),
            (Self::Double(_), _) | (_, Self::Double(_)) => {
                self.double()?.partial_cmp(&other.double()?)
            }
            _ => self.float()?.partial_cmp(&other.float()?),
        }
    }
}

/// Compares two integers or decimals by their digits.
fn compare_exact(a: &str, b: &str) -> Ordering {
    // Whether it is below zero, the digits before the point, and those after it.
    fn parts(s: &str) -> (bool, &str, &str) {
        let digits = s.trim_start_matches(['+', '-']);
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let whole = whole.trim_start_matches('0');
        let fraction = fraction.trim_end_matches('0');
        let zero = whole.is_empty() && fraction.is_empty();
        (s.starts_with('-') && !zero, whole, fraction)
    }
    let ((below_a, whole_a, rest_a), (below_b, whole_b, rest_b)) = (parts(a), parts(b));
    let size = || (whole_a.len(), whole_a, rest_a).cmp(&(whole_b.len(), whole_b, rest_b));
    match (below_a, below_b) {
        (false, false) => size(),
        (true, true) => size().reverse(),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
    }
}

fn integer_range(name: &str) -> Option<(i128, i128)> {
    Some(match name {
        "integer" => (i128::MIN, i128::MAX),
        "long" => (i64::MIN.into(), i64::MAX.into()),
        "int" => (i32::MIN.into(), i32::MAX.into()),
        "short" => (i16::MIN.into(), i16::MAX.into()),
        "byte" => (i8::MIN.into(), i8::MAX.into()),
        "nonNegativeInteger" => (0, i128::MAX),
        "positiveInteger" => (1, i128::MAX),
        "nonPositiveInteger" => (i128::MIN, 0),
        "negativeInteger" => (i128::MIN, -1),
        "unsignedLong" => (0, u64::MAX.into()),
        "unsignedInt" => (0, u32::MAX.into()),
        "unsignedShort" => (0, u16::MAX.into()),
        "unsignedByte" => (0, u8::MAX.into()),
        _ => return None,
    })
}

/// The integer `s` stands for, or the nearest `i128` when it has more digits.
fn parse_integer(s: &str) -> Option<i128> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let most = if s.starts_with('-') {
        i128::MIN
    } else {
        i128::MAX
    };
    Some(s.parse().unwrap_or(most))
}

/// Whether `s` is an `xsd:decimal`, of any number of digits: SPARQL computes with 18 decimals,
/// which is no reason to call a longer one invalid (#2006).
fn is_decimal(s: &str) -> bool {
    let s = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
    whole.len() + fraction.len() > 0
        && whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
}

fn value(l: &Literal) -> Option<Value<'_>> {
    let dt = l.datatype().as_str();
    let name = dt.strip_prefix(XSD)?;
    let v = l.value();
    Some(match name {
        "string" => Value::String(v),
        "boolean" => Value::Boolean(bool::from(Boolean::from_str(v).ok()?)),
        "decimal" if is_decimal(v) => Value::Number(Number::Exact(v)),
        "double" if is_double(v) => Value::Number(Number::Double(Double::from_str(v).ok()?.into())),
        "float" if is_double(v) => Value::Number(Number::Float(Float::from_str(v).ok()?.into())),
        "dateTime" | "dateTimeStamp" => Value::DateTime(DateTime::from_str(v).ok()?),
        "date" => Value::Date(Date::from_str(v).ok()?),
        "time" => Value::Time(Time::from_str(v).ok()?),
        "duration" => Value::Duration(Duration::from_str(v).ok()?),
        "dayTimeDuration" => Value::Duration(DayTimeDuration::from_str(v).ok()?.into()),
        "yearMonthDuration" => Value::Duration(YearMonthDuration::from_str(v).ok()?.into()),
        "gYear" => Value::Year(GYear::from_str(v).ok()?),
        "gYearMonth" => Value::YearMonth(GYearMonth::from_str(v).ok()?),
        "gMonthDay" => Value::MonthDay(GMonthDay::from_str(v).ok()?),
        "gMonth" => Value::Month(GMonth::from_str(v).ok()?),
        "gDay" => Value::Day(GDay::from_str(v).ok()?),
        n => {
            let (lo, hi) = integer_range(n)?;
            let i = parse_integer(v)?;
            if i < lo || i > hi {
                return None;
            }
            Value::Number(Number::Exact(v))
        }
    })
}

/// `a` against `b` as SPARQL's `<`, `=` and `>` compare them; `None` when they cannot be
/// compared (an IRI, a number and a string, an ill-formed literal, ...).
pub fn compare(a: &Term, b: &Term) -> Option<Ordering> {
    let (Term::Literal(a), Term::Literal(b)) = (a, b) else {
        return None;
    };
    let (x, y) = (value(a)?, value(b)?);
    match (&x, &y) {
        (Value::Number(_), Value::Number(_))
        | (Value::String(_), Value::String(_))
        | (Value::Boolean(_), Value::Boolean(_))
        | (Value::DateTime(_), Value::DateTime(_))
        | (Value::Date(_), Value::Date(_))
        | (Value::Time(_), Value::Time(_))
        | (Value::Duration(_), Value::Duration(_))
        | (Value::Year(_), Value::Year(_))
        | (Value::YearMonth(_), Value::YearMonth(_))
        | (Value::MonthDay(_), Value::MonthDay(_))
        | (Value::Month(_), Value::Month(_))
        | (Value::Day(_), Value::Day(_)) => x.partial_cmp(&y),
        _ => None,
    }
}

/// The number a literal stands for, if it is numeric.
pub fn number(t: &Term) -> Option<f64> {
    match t {
        Term::Literal(l) => match value(l)? {
            Value::Number(n) => n.double(),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `l` has datatype `datatype` and a lexical form valid for it (for the XSD types
/// the validator knows; any form of another datatype is taken as valid).
pub fn has_datatype(l: &Literal, datatype: &str) -> bool {
    if l.datatype().as_str() != datatype {
        return false;
    }
    if datatype == RDF_LANG_STRING {
        return l.language().is_some();
    }
    let Some(name) = datatype.strip_prefix(XSD) else {
        return true;
    };
    let v = l.value();
    match name {
        "boolean" => Boolean::from_str(v).is_ok(),
        "decimal" => is_decimal(v),
        "double" | "float" => is_double(v),
        "dateTime" => DateTime::from_str(v).is_ok(),
        "dateTimeStamp" => DateTime::from_str(v).is_ok_and(|d| d.timezone().is_some()),
        "date" => Date::from_str(v).is_ok(),
        "time" => Time::from_str(v).is_ok(),
        "gYear" => GYear::from_str(v).is_ok(),
        "gYearMonth" => GYearMonth::from_str(v).is_ok(),
        "gMonth" => GMonth::from_str(v).is_ok(),
        "gMonthDay" => GMonthDay::from_str(v).is_ok(),
        "gDay" => GDay::from_str(v).is_ok(),
        "duration" => Duration::from_str(v).is_ok(),
        "dayTimeDuration" => DayTimeDuration::from_str(v).is_ok(),
        "yearMonthDuration" => YearMonthDuration::from_str(v).is_ok(),
        n => match integer_range(n) {
            Some((lo, hi)) => parse_integer(v).is_some_and(|i| i >= lo && i <= hi),
            None => true,
        },
    }
}

/// The string `sh:minLength`, `sh:maxLength` and `sh:pattern` look at: an IRI or a literal's
/// lexical form (blank nodes have none).
pub fn string_of(t: &Term) -> Option<&str> {
    match t {
        Term::NamedNode(n) => Some(n.as_str()),
        Term::Literal(l) => Some(l.value()),
        _ => None,
    }
}

/// `langMatches` with basic filtering (RFC 4647), as `sh:languageIn` uses it.
pub fn lang_matches(tag: &str, range: &str) -> bool {
    if range == "*" {
        return !tag.is_empty();
    }
    tag.len() >= range.len()
        && tag[..range.len()].eq_ignore_ascii_case(range)
        && (tag.len() == range.len() || tag.as_bytes()[range.len()] == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxigraph::model::NamedNode;

    fn typed(v: &str, dt: &str) -> Term {
        Literal::new_typed_literal(v, NamedNode::new_unchecked(format!("{XSD}{dt}"))).into()
    }

    #[test]
    fn decimals_of_any_length() {
        for v in [
            "1",
            "-1.5",
            "+.5",
            "1.",
            "0.12345678901234567891",
            "12345678901234567890123.5",
        ] {
            let Term::Literal(l) = typed(v, "decimal") else {
                panic!()
            };
            assert!(has_datatype(&l, &format!("{XSD}decimal")), "{v}");
        }
        for v in ["", ".", "1e2", "--1", "1.2.3", "INF"] {
            let Term::Literal(l) = typed(v, "decimal") else {
                panic!()
            };
            assert!(!has_datatype(&l, &format!("{XSD}decimal")), "{v}");
        }
        assert_eq!(
            compare(
                &typed("0.12345678901234567891", "decimal"),
                &typed("1", "integer")
            ),
            Some(Ordering::Less)
        );
    }

    #[test]
    fn ordering() {
        assert_eq!(
            compare(&typed("3", "integer"), &typed("3.5", "decimal")),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare(&typed("4.0E0", "double"), &typed("4", "int")),
            Some(Ordering::Equal)
        );
        assert_eq!(
            compare(&typed("b", "string"), &typed("a", "string")),
            Some(Ordering::Greater)
        );
        assert_eq!(compare(&typed("1", "integer"), &typed("a", "string")), None);
        assert_eq!(
            compare(
                &typed("2024-01-01T00:00:00Z", "dateTime"),
                &typed("2024-06-01T00:00:00Z", "dateTime")
            ),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare(&typed("x", "integer"), &typed("1", "integer")),
            None
        );
    }

    /// The parts of a date compare within their own type, as the query engine's `<` does.
    #[test]
    fn ordering_of_date_parts() {
        for (dt, low, high) in [
            ("gYear", "0999", "1650"),
            ("gYearMonth", "1650-03", "1650-11"),
            ("gMonthDay", "--02-28", "--10-01"),
            ("gMonth", "--02", "--11"),
            ("gDay", "---03", "---21"),
        ] {
            let (a, b) = (typed(low, dt), typed(high, dt));
            assert_eq!(compare(&a, &b), Some(Ordering::Less), "{dt}");
            assert_eq!(compare(&b, &a), Some(Ordering::Greater), "{dt}");
            assert_eq!(compare(&a, &a), Some(Ordering::Equal), "{dt}");
        }
        assert_eq!(
            compare(&typed("1650", "gYear"), &typed("1650", "integer")),
            None
        );
        assert_eq!(
            compare(&typed("1650", "gYear"), &typed("1650-03", "gYearMonth")),
            None
        );
        assert_eq!(compare(&typed("x", "gYear"), &typed("1650", "gYear")), None);
    }

    #[test]
    fn datatypes() {
        let lit = |v: &str, dt: &str| {
            Literal::new_typed_literal(v, NamedNode::new_unchecked(format!("{XSD}{dt}")))
        };
        assert!(has_datatype(
            &lit("12", "integer"),
            &format!("{XSD}integer")
        ));
        assert!(!has_datatype(
            &lit("1.5", "integer"),
            &format!("{XSD}integer")
        ));
        assert!(!has_datatype(&lit("300", "byte"), &format!("{XSD}byte")));
        assert!(!has_datatype(
            &lit("-1", "nonNegativeInteger"),
            &format!("{XSD}nonNegativeInteger")
        ));
        assert!(has_datatype(&lit("1e3", "double"), &format!("{XSD}double")));
        assert!(!has_datatype(
            &lit("2024-13-01", "date"),
            &format!("{XSD}date")
        ));
        assert!(!has_datatype(
            &lit("12", "integer"),
            &format!("{XSD}decimal")
        ));
        assert!(lang_matches("en-GB", "en"));
        assert!(!lang_matches("eng", "en"));
        assert!(lang_matches("de", "*"));
    }
}
