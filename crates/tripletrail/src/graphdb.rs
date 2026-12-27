//! The functions GraphDB has beside SPARQL's own (#2293): `ofn:` (Java's `Math`, durations and
//! the time between two dates) and `spif:` (TopBraid SPIF: text, IRIs and numbers). Those that
//! do what a `tt:` function does are aliases in [`crate::ttfn`].
//!
//! The answers are GraphDB's (compared with 10.8.5), but for these: positions in a text count
//! characters, as SPARQL's functions do, not UTF-16 units; `spif:titleCase` and
//! `spif:lowerTitleCase` do what GraphDB's reference says, where it gives upper case or its
//! argument; a duration with years or months has no length in days or less, which GraphDB takes
//! from today's date; and what makes GraphDB's query fail has no value.

use crate::ttfn::{OFN, Parts, SPIF, capitalize, civil_days, func, parts, string_term};
use crate::xfn::{Func, double, f64_arg, format_number, integer, math1, num, numeric_mod};
use oxigraph::model::vocab::xsd;
use oxigraph::model::{NamedNode, Term};
use oxsdatatypes::Duration;
use spareval::custom_function_value_fits as value_fits;
use spargebra::algebra::{Expression, Function};
use std::str::FromStr;

const DAY_MILLIS: i64 = 86_400_000;

/// The names [`rewrite`] handles.
const REWRITTEN: [&str; 5] = [
    "cast",
    "currentTimeMillis",
    "generateUUID",
    "random",
    "replaceAll",
];

/// Calls written as expressions over SPARQL's own functions.
pub(crate) fn rewrite(iri: &str, args: &mut Vec<Expression>) -> Option<Expression> {
    use Expression::FunctionCall as Call;
    use Function as F;
    let name = iri.strip_prefix(SPIF)?;
    let text = |e: Expression| Call(F::Str, vec![e]);
    match (name, args.len()) {
        ("random", 0) => Some(Call(F::Rand, Vec::new())),
        ("generateUUID", 0) => Some(Call(F::StrUuid, Vec::new())),
        ("currentTimeMillis", 0) => Some(Call(
            F::Custom(NamedNode::new_unchecked(format!("{SPIF}timeMillis"))),
            vec![Call(F::Now, Vec::new())],
        )),
        ("replaceAll", 3) => Some(Call(F::Replace, args.drain(..).map(text).collect())),
        // To a datatype of XML Schema a cast, as GraphDB does; to another its literal.
        ("cast", 2) => {
            let datatype = args.pop()?;
            let value = args.pop()?;
            Some(match datatype {
                Expression::NamedNode(to) if to.as_ref() == xsd::STRING => text(value),
                Expression::NamedNode(to)
                    if to.as_str().starts_with("http://www.w3.org/2001/XMLSchema#") =>
                {
                    Call(F::Custom(to), vec![value])
                }
                to => Call(F::StrDt, vec![text(value), to]),
            })
        }
        _ => None,
    }
}

/// The IRIs [`rewrite`] handles (for the service description).
pub fn rewritten() -> impl Iterator<Item = NamedNode> {
    REWRITTEN
        .iter()
        .map(|n| NamedNode::new_unchecked(format!("{SPIF}{n}")))
}

// ---------------------------------------------------------------------------------------------
// Numbers
// ---------------------------------------------------------------------------------------------

type Math1 = fn(f64) -> f64;
type Math2 = fn(f64, f64) -> Option<f64>;

fn math2(f: Math2) -> Func {
    func(move |a| match a {
        [x, y] => double(f(f64_arg(x)?, f64_arg(y)?)?),
        _ => None,
    })
}

fn constant(value: f64) -> Func {
    func(move |a| if a.is_empty() { double(value) } else { None })
}

/// `Math.getExponent`: that of the binary form, -1023 for zero.
fn exponent(x: f64) -> f64 {
    ((x.to_bits() >> 52) & 0x7FF) as f64 - 1023.0
}

/// `Math.ulp`: the distance to the next number away from zero.
fn ulp(x: f64) -> f64 {
    let x = x.abs();
    if x == f64::MAX {
        x - x.next_down()
    } else if x.is_infinite() {
        x
    } else {
        x.next_up() - x
    }
}

/// `Math.IEEEremainder`: `x - y * n` for the whole number `n` nearest to `x / y`, the even one of
/// two.
fn ieee_remainder(x: f64, y: f64) -> f64 {
    if x.is_nan() || y.is_nan() || x.is_infinite() || y == 0.0 {
        return f64::NAN;
    }
    if y.is_infinite() {
        return x;
    }
    let y = y.abs();
    // With two times y the parity of n is known.
    let mut r = x.abs()
        % if y <= f64::MAX / 2.0 {
            y + y
        } else {
            f64::INFINITY
        };
    if r - y > -r || r > y {
        r -= y;
        if r + r >= y {
            r -= y;
        }
    }
    if x.is_sign_negative() { -r } else { r }
}

/// `f` of the two numbers cut to whole ones, as Java casts them.
fn whole(a: f64, b: f64, f: fn(i64, i64) -> Option<i64>) -> Option<f64> {
    let cut = |x: f64| (x.abs() < i64::MAX as f64).then_some(x as i64);
    Some(f(cut(a)?, cut(b)?)? as f64)
}

fn floor_mod(a: i64, b: i64) -> Option<i64> {
    let r = a.checked_rem(b)?;
    Some(if r != 0 && (r < 0) != (b < 0) {
        r + b
    } else {
        r
    })
}

fn floor_div(a: i64, b: i64) -> Option<i64> {
    let q = a.checked_div(b)?;
    Some(if a % b != 0 && (a < 0) != (b < 0) {
        q - 1
    } else {
        q
    })
}

fn signum(x: f64) -> f64 {
    if x == 0.0 { x } else { x.signum() }
}

/// `Math.scalb`; the factor is cut to a whole number.
fn scalb(x: f64, by: f64) -> Option<f64> {
    if by.is_nan() || by.abs() > f64::from(i32::MAX) {
        return None;
    }
    // In steps, as 2 to the whole power may not be a number itself.
    let (mut x, mut by) = (x, by as i32);
    while by != 0 && x != 0.0 && x.is_finite() {
        let step = by.clamp(-1000, 1000);
        x *= 2_f64.powi(step);
        by -= step;
    }
    Some(x)
}

/// `spif:decimalFormat`: the patterns of Java's `DecimalFormat` that `fn:format-number` has too,
/// so no exponent, currency or quoted text.
fn decimal_format(value: &Term, pattern: &str) -> Option<String> {
    if pattern.contains(['E', '\'', '¤']) {
        return None;
    }
    // Java writes the zero of `#.##`.
    let zero = |p: &str| match p.split_once('.') {
        Some((i, f)) if i.ends_with('#') && !i.contains('0') => {
            format!("{}0.{f}", &i[..i.len() - 1])
        }
        _ => p.to_owned(),
    };
    let pattern: Vec<_> = pattern.split(';').map(zero).collect();
    format_number(num(value)?, &pattern.join(";"))
}

// ---------------------------------------------------------------------------------------------
// Durations and dates
// ---------------------------------------------------------------------------------------------

/// The fields of a duration as they are written: years, months, days, hours, minutes, seconds and
/// milliseconds, and whether it is negative.
fn duration_fields(t: &Term) -> Option<([i64; 7], bool)> {
    let Term::Literal(l) = t else { return None };
    if ![
        xsd::DURATION,
        xsd::DAY_TIME_DURATION,
        xsd::YEAR_MONTH_DURATION,
    ]
    .contains(&l.datatype())
    {
        return None;
    }
    let text = l.value().trim();
    Duration::from_str(text).ok()?;
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (mut out, mut time, mut digits) = ([0; 7], false, String::new());
    for c in text.chars() {
        let field = match c {
            'P' => continue,
            'T' => {
                time = true;
                continue;
            }
            'Y' => 0,
            'M' if !time => 1,
            'D' => 2,
            'H' => 3,
            'M' => 4,
            'S' => 5,
            c => {
                digits.push(c);
                continue;
            }
        };
        let (int, fraction) = digits.split_once('.').unwrap_or((&digits, ""));
        out[field] = if int.is_empty() { 0 } else { int.parse().ok()? };
        if field == 5 {
            out[6] = millis(fraction)?;
        }
        digits.clear();
    }
    Some((out, negative))
}

/// The milliseconds of the digits of a fraction, the rest cut off.
fn millis(fraction: &str) -> Option<i64> {
    let digits: String = fraction.chars().chain("000".chars()).take(3).collect();
    digits.parse().ok()
}

fn duration_part(field: usize) -> Func {
    func(move |a| match a {
        [d] => integer(duration_fields(d)?.0[field]),
        _ => None,
    })
}

/// The whole length of a duration of days and less.
fn duration_millis(t: &Term) -> Option<i64> {
    let ([years, months, days, hours, minutes, seconds, millis], negative) = duration_fields(t)?;
    if years != 0 || months != 0 {
        return None;
    }
    let total = days
        .checked_mul(24)?
        .checked_add(hours)?
        .checked_mul(60)?
        .checked_add(minutes)?
        .checked_mul(60)?
        .checked_add(seconds)?
        .checked_mul(1000)?
        .checked_add(millis)?;
    Some(if negative { -total } else { total })
}

/// The milliseconds since 1970 of a date (its start), a time (on the first day) or both; UTC
/// without a timezone.
fn epoch_millis(t: &Term) -> Option<i64> {
    let p: Parts = parts(t)?;
    let days = if p.year.is_some() { civil_days(&p)? } else { 0 };
    let minutes = p.hour.unwrap_or(0) * 60 + p.minute.unwrap_or(0) - p.tz.unwrap_or(0);
    days.checked_mul(DAY_MILLIS)?
        .checked_add(minutes * 60_000 + p.second.unwrap_or(0) * 1000 + millis(&p.fraction)?)
}

/// The whole units of `unit` milliseconds between two dates or times, whichever is first.
fn between(unit: i64) -> Func {
    func(move |a| match a {
        [x, y] => {
            let has_date = |t| Some(parts(t)?.year.is_some());
            if has_date(x)? != has_date(y)? {
                return None;
            }
            integer(epoch_millis(y)?.checked_sub(epoch_millis(x)?)?.abs() / unit)
        }
        _ => None,
    })
}

// ---------------------------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------------------------

/// The text of any literal.
fn text(t: &Term) -> Option<&str> {
    match t {
        Term::Literal(l) => Some(l.value()),
        _ => None,
    }
}

fn text1(f: fn(&str) -> Option<String>) -> Func {
    func(move |a| match a {
        [s] => string_term(f(text(s)?)?),
        _ => None,
    })
}

/// The position of the first (or last) `part` in a text, from 0; none if it is not there. A third
/// argument is where the search starts.
fn position(last: bool) -> Func {
    func(move |a| {
        let (s, part, from) = match a {
            [s, part] => (text(s)?, text(part)?, None),
            [s, part, from] => (text(s)?, text(part)?, Some(f64_arg(from)?)),
            _ => return None,
        };
        // The byte where the character `n` starts.
        let byte = |n: f64| {
            s.char_indices()
                .nth(n.max(0.0) as usize)
                .map_or(s.len(), |(i, _)| i)
        };
        let at = match (last, from) {
            (false, None) => s.find(part)?,
            (false, Some(n)) => {
                let start = byte(n);
                start + s[start..].find(part)?
            }
            (true, None) => s.rfind(part)?,
            (true, Some(n)) if n < 0.0 => return None,
            (true, Some(n)) => {
                let end = byte(n).saturating_add(part.len()).min(s.len());
                // The end may be inside a character: no part ends there.
                let end = (0..=end).rev().find(|&i| s.is_char_boundary(i))?;
                s[..end].rfind(part)?
            }
        };
        integer(i64::try_from(s[..at].chars().count()).ok()?)
    })
}

/// `helloWorld` as `hello world`: a capital after a small letter starts a word.
fn un_camel_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut small = false;
    for c in s.chars() {
        if small && c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(if c == '_' { ' ' } else { c });
        }
        small = c.is_lowercase();
    }
    out
}

/// Java's `URLEncoder`: as a form sends a text.
fn encode_url(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b' ' => out.push('+'),
            b if b.is_ascii_alphanumeric() || b"*-._".contains(&b) => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    value_fits(out.len()).then_some(out)
}

/// Java's `URLDecoder`.
fn decode_url(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                let mut digit = || char::from(bytes.next()?).to_digit(16);
                (digit()? * 16 + digit()?) as u8
            }
            b => b,
        });
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// Whether `s` has a scheme and something after it, which is all GraphDB asks.
fn is_absolute(s: &str) -> bool {
    s.split_once(':').is_some_and(|(scheme, rest)| {
        !rest.is_empty()
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    })
}

/// Every custom function of this module, by IRI.
pub(crate) fn functions() -> Vec<(NamedNode, Func)> {
    let mut out: Vec<(String, Func)> = Vec::new();
    let mut ofn = |name: &str, f: Func| out.push((format!("{OFN}{name}"), f));

    let one: [(&str, Math1); 24] = [
        ("acos", f64::acos),
        ("asin", f64::asin),
        ("atan", f64::atan),
        ("cbrt", f64::cbrt),
        ("cos", f64::cos),
        ("cosh", f64::cosh),
        ("exp", f64::exp),
        ("expm1", f64::exp_m1),
        ("getExponent", exponent),
        ("log", f64::ln),
        ("log10", f64::log10),
        ("log1p", f64::ln_1p),
        ("nextDown", f64::next_down),
        ("nextUp", f64::next_up),
        ("rint", f64::round_ties_even),
        ("signum", signum),
        ("sin", f64::sin),
        ("sinh", f64::sinh),
        ("sqrt", f64::sqrt),
        ("tan", f64::tan),
        ("tanh", f64::tanh),
        ("toDegrees", f64::to_degrees),
        ("toRadians", f64::to_radians),
        ("ulp", ulp),
    ];
    for (name, f) in one {
        ofn(name, math1(f));
    }
    let two: [(&str, Math2); 11] = [
        ("atan2", |y, x| Some(y.atan2(x))),
        ("copySign", |x, sign| Some(x.copysign(sign))),
        ("floorDiv", |x, y| whole(x, y, floor_div)),
        ("floorMod", |x, y| whole(x, y, floor_mod)),
        ("hypot", |x, y| Some(x.hypot(y))),
        ("IEEEremainder", |x, y| Some(ieee_remainder(x, y))),
        // Not a number if one of them is not, unlike `f64::max`.
        ("max", |x, y| Some(if x.is_nan() || x > y { x } else { y })),
        ("min", |x, y| Some(if x.is_nan() || x < y { x } else { y })),
        ("nextAfter", |x, to| {
            Some(match x.partial_cmp(&to) {
                None => f64::NAN,
                Some(std::cmp::Ordering::Less) => x.next_up(),
                Some(std::cmp::Ordering::Equal) => to,
                Some(std::cmp::Ordering::Greater) => x.next_down(),
            })
        }),
        ("pow", |x, y| {
            // Java has no 1 for the power NaN of 1, nor for the infinite power of 1 and -1.
            Some(if y.is_nan() || (x.abs() == 1.0 && y.is_infinite()) {
                f64::NAN
            } else {
                x.powf(y)
            })
        }),
        ("scalb", scalb),
    ];
    for (name, f) in two {
        ofn(name, math2(f));
    }
    ofn("e", constant(std::f64::consts::E));
    ofn("pi", constant(std::f64::consts::PI));

    let fields = [
        "years", "months", "days", "hours", "minutes", "seconds", "millis",
    ];
    for (i, field) in fields.into_iter().enumerate() {
        ofn(&format!("{field}-from-duration"), duration_part(i));
    }
    let units = [
        ("Weeks", "weeks", 7 * DAY_MILLIS),
        ("Days", "days", DAY_MILLIS),
        ("Hours", "hours", 3_600_000),
        ("Minutes", "minutes", 60_000),
        ("Seconds", "seconds", 1000),
        ("Millis", "millis", 1),
    ];
    for (of, start, unit) in units {
        ofn(
            &format!("as{of}"),
            func(move |a| match a {
                [d] => integer(duration_millis(d)? / unit),
                _ => None,
            }),
        );
        ofn(&format!("{start}Between"), between(unit));
    }

    let mut spif = |name: &str, f: Func| out.push((format!("{SPIF}{name}"), f));
    spif("indexOf", position(false));
    spif("lastIndexOf", position(true));
    // Java's `trim`: everything up to the space.
    spif(
        "trim",
        text1(|s| Some(s.trim_matches(|c| c <= ' ').to_owned())),
    );
    spif("upperCase", text1(|s| Some(s.to_uppercase())));
    spif("lowerCase", text1(|s| Some(s.to_lowercase())));
    spif(
        "lowerTitleCase",
        text1(|s| {
            let words = s.split(' ').enumerate();
            let words = words.map(|(i, w)| {
                if i == 0 {
                    w.to_lowercase()
                } else {
                    capitalize(w)
                }
            });
            Some(words.collect::<Vec<_>>().join(" "))
        }),
    );
    spif("unCamelCase", text1(|s| Some(un_camel_case(s))));
    spif("encodeURL", text1(encode_url));
    spif("decodeURL", text1(decode_url));
    spif(
        "isValidURI",
        func(|a| match a {
            [s] => Some(oxigraph::model::Literal::from(is_absolute(text(s)?)).into()),
            _ => None,
        }),
    );
    spif("mod", func(numeric_mod));
    spif(
        "decimalFormat",
        func(|a| match a {
            [x, pattern] => string_term(decimal_format(x, text(pattern)?)?),
            _ => None,
        }),
    );
    spif(
        "timeMillis",
        func(|a| match a {
            [t] => integer(epoch_millis(t)?),
            _ => None,
        }),
    );

    out.into_iter()
        .map(|(n, f)| (NamedNode::new_unchecked(n), f))
        .collect()
}
