//! JSON numbers without loss (#2006). `serde_json` keeps a number as its text
//! (`arbitrary_precision`): this module writes that text as the lexical form of a datatype, and
//! gives a number of the store as JSON.

use serde_json::Number;
use tripletrail::oxigraph::model::NamedNodeRef;
use tripletrail::oxigraph::model::vocab::xsd;

/// The most digits a number written with an exponent may have in full.
const MAX_DIGITS: usize = 1_000;

/// A number's text without exponent, plus sign, and zeros that say nothing (`1e-7` is
/// `0.0000001`, `100.0` is `100`): the same for the same number. `None` when it is no number, or
/// has more than [`MAX_DIGITS`] digits only because of its exponent.
pub(crate) fn plain(text: &str) -> Option<String> {
    let (negative, rest) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let (mantissa, exponent) = match rest.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i64>().ok()?),
        None => (rest, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if whole.len() + fraction.len() == 0
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let digits = format!("{whole}{fraction}");
    let leading = digits.len() - digits.trim_start_matches('0').len();
    let significant = digits.trim_matches('0');
    if significant.is_empty() {
        return Some("0".to_owned());
    }
    // Where the point is, counted from the first significant digit.
    let point = (whole.len() as i64 - leading as i64).checked_add(exponent)?;
    let n = significant.len();
    let zeros = usize::try_from(point.unsigned_abs()).ok()?;
    if exponent != 0 && zeros > MAX_DIGITS {
        return None;
    }
    let mut out = String::with_capacity(n + zeros + 3);
    if negative {
        out.push('-');
    }
    if point <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', zeros));
        out.push_str(significant);
    } else if zeros >= n {
        out.push_str(significant);
        out.extend(std::iter::repeat_n('0', zeros - n));
    } else {
        out.push_str(&significant[..zeros]);
        out.push('.');
        out.push_str(&significant[zeros..]);
    }
    Some(out)
}

/// What a JSON number is as a literal of `datatype`: for `xsd:double` and `xsd:float` the double
/// it is, for `xsd:decimal` its digits as they are written, else a whole number where it is one.
pub(crate) fn lexical(n: &Number, datatype: NamedNodeRef<'_>) -> Option<String> {
    let text = n.as_str();
    let whole = text.bytes().all(|b| b.is_ascii_digit() || b == b'-');
    if whole {
        return Some(text.to_owned());
    }
    if datatype == xsd::DOUBLE || datatype == xsd::FLOAT {
        return Number::from_f64(n.as_f64()?).map(|n| n.to_string());
    }
    if datatype == xsd::DECIMAL && !text.contains(['e', 'E']) {
        return Some(text.to_owned());
    }
    plain(text)
}

/// The number of the store's integer or decimal `text`: as a double where that says the same, and
/// else with all of its digits.
pub(crate) fn exact(text: &str) -> Option<Number> {
    let double = Number::from_f64(text.parse().ok()?);
    // A double holds every number of 15 digits.
    let few = text.len() <= 15;
    if let Some(double) = double
        && !double.as_str().contains('e')
        && (few || plain(double.as_str()) == plain(text))
    {
        return Some(double);
    }
    plain(text)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{exact, lexical, plain};
    use tripletrail::oxigraph::model::vocab::xsd;

    #[test]
    fn a_number_is_written_without_exponent() {
        for (text, expected) in [
            ("0", "0"),
            ("-0.0", "0"),
            ("1e-7", "0.0000001"),
            ("1.50", "1.5"),
            ("+007", "7"),
            ("1e2", "100"),
            ("-12.5e1", "-125"),
            ("1.2345678901234568e+16", "12345678901234568"),
            ("123.45e1", "1234.5"),
            ("0.0012e2", "0.12"),
            (".5", "0.5"),
        ] {
            assert_eq!(plain(text).as_deref(), Some(expected), "{text}");
        }
        for text in [
            "",
            "-",
            "x",
            "1e",
            "INF",
            "1e999999999",
            "1e-99999999999999999999",
        ] {
            assert_eq!(plain(text), None, "{text}");
        }
    }

    #[test]
    fn a_json_number_is_a_literal_of_its_datatype() {
        let of = |text: &str, d| lexical(&text.parse().unwrap(), d);
        let some = |t: &str| Some(t.to_owned());
        assert_eq!(of("1e-7", xsd::DECIMAL), some("0.0000001"));
        assert_eq!(of("1.50", xsd::DECIMAL), some("1.50"));
        assert_eq!(of("1.0", xsd::INTEGER), some("1"));
        assert_eq!(of("1.5", xsd::INTEGER), some("1.5"));
        assert_eq!(
            of("0.12345678901234567891", xsd::DOUBLE),
            some("0.12345678901234568")
        );
        assert_eq!(of("1e999", xsd::DOUBLE), None);
    }

    #[test]
    fn a_number_of_the_store_keeps_its_digits() {
        for (text, expected) in [
            ("1.50", "1.5"),
            ("12.0", "12.0"),
            ("0.0000001", "0.0000001"),
            ("0.12345678901234567891", "0.12345678901234567891"),
            (
                "123456789012345678901234567890",
                "123456789012345678901234567890",
            ),
            ("12345678901234567.89", "12345678901234567.89"),
        ] {
            assert_eq!(exact(text).unwrap().as_str(), expected, "{text}");
        }
    }
}
