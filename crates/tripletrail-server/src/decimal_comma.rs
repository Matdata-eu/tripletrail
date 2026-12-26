//! The columns of a CSV file whose numbers have a decimal comma (#2014), as a spreadsheet writes
//! them where `,` is the decimal sign. Both imports read them as numbers (#2100) and say so:
//! when they are asked to, or when a column has nothing else and the cells are not separated by
//! commas.

use crate::HttpError;

/// Whether a cell reads as a number with a decimal comma: `23,689`.
fn has_comma(cell: &str) -> bool {
    cell.split_once(',')
        .is_some_and(|(whole, decimals)| is_whole(whole) && digits(decimals))
}

/// A number with a decimal comma with a point; `None` for another cell.
pub(crate) fn pointed(cell: &str) -> Option<String> {
    has_comma(cell).then(|| cell.replacen(',', ".", 1))
}

/// The decimal sign that a request names: whether it is the comma, `None` when it names none.
pub(crate) fn asked(sign: Option<&str>) -> Result<Option<bool>, HttpError> {
    match sign {
        None => Ok(None),
        Some("comma") => Ok(Some(true)),
        Some("point") => Ok(Some(false)),
        Some(other) => Err(HttpError::bad_request(format!(
            "decimal is comma or point, not {other}"
        ))),
    }
}

/// The name of a decimal sign, as [`asked`] takes it.
pub(crate) fn sign(comma: bool) -> &'static str {
    if comma { "comma" } else { "point" }
}

/// What to say of the columns `names`, whose numbers were read with a decimal comma.
pub(crate) fn read_so(names: &[&str], example: &str) -> String {
    format!(
        "Numbers with a decimal comma in {}: they are read as numbers, {example} as {}.",
        listed(names),
        example.replace(',', "."),
    )
}

fn is_whole(cell: &str) -> bool {
    digits(cell.strip_prefix(['-', '+']).unwrap_or(cell))
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// The first number with a decimal comma of a column's cells, when every cell that is not empty
/// is such a number or a whole one. `None` where `,` separates the cells: `"1,234"` is as likely
/// a thousand there.
pub(crate) fn example<'a>(delimiter: u8, cells: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    if delimiter == b',' {
        return None;
    }
    let mut found = None;
    for cell in cells.map(str::trim).filter(|c| !c.is_empty()) {
        if has_comma(cell) {
            found = found.or(Some(cell));
        } else if !is_whole(cell) {
            return None;
        }
    }
    found
}

/// `km`, `km and x`, `km, x and y`.
pub(crate) fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_of_numbers_with_a_comma() {
        let of = |cells: &'static [&'static str]| example(b';', cells.iter().copied());
        assert_eq!(of(&["12", "", " 23,689 ", "-0,5"]), Some("23,689"));
        assert_eq!(of(&["12", "13"]), None);
        assert_eq!(of(&["23,689", "n/a"]), None);
        assert_eq!(of(&["1,234,567"]), None);
        assert_eq!(of(&["1.234,5"]), None);
        assert_eq!(of(&[",5"]), None);
        assert_eq!(example(b',', ["1,234"].into_iter()), None);
        assert_eq!(pointed("-0,5").as_deref(), Some("-0.5"));
        assert_eq!((pointed("5"), pointed("1.234,5")), (None, None));
        assert_eq!(listed(&["a", "b", "c"]), "a, b and c");
    }
}
