//! The columns of a CSV file whose numbers have a decimal comma (#2014), as a spreadsheet writes
//! them where `,` is the decimal sign. Both imports read them as numbers (#2100) and say so:
//! when they are asked to, or when a column has nothing else and the cells are not separated by
//! commas.

use crate::HttpError;

/// A number with a decimal comma, also one with points between its thousands (`1.234,56`), with a
/// decimal point (`1234.56`); `None` for another cell.
pub(crate) fn pointed(cell: &str) -> Option<String> {
    let (whole, decimals) = cell.split_once(',')?;
    ((is_whole(whole) || is_grouped(whole)) && digits(decimals))
        .then(|| format!("{}.{decimals}", whole.replace('.', "")))
}

/// Whether a cell is a whole number with points between its thousands: `1.234`.
pub(crate) fn is_grouped(cell: &str) -> bool {
    let mut groups = unsigned(cell).split('.');
    let first = groups.next().unwrap_or_default();
    let mut rest = groups.peekable();
    (1..=3).contains(&first.len())
        && digits(first)
        && rest.peek().is_some()
        && rest.all(|g| g.len() == 3 && digits(g))
}

/// Whether a cell has points between its thousands and a decimal comma, which settles what a
/// point is in its column.
pub(crate) fn has_both(cell: &str) -> bool {
    cell.contains('.') && pointed(cell).is_some()
}

/// Whether the points in a column's cells are between thousands: one has a decimal comma too, and
/// no point is anywhere else.
pub(crate) fn points_group<'a>(cells: impl Iterator<Item = &'a str>) -> bool {
    let mut both = false;
    for cell in cells.map(str::trim).filter(|c| c.contains('.')) {
        if has_both(cell) {
            both = true;
        } else if !is_grouped(cell) {
            return false;
        }
    }
    both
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
        pointed(example).unwrap_or_default(),
    )
}

fn unsigned(cell: &str) -> &str {
    cell.strip_prefix(['-', '+']).unwrap_or(cell)
}

fn is_whole(cell: &str) -> bool {
    digits(unsigned(cell))
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// A number with a decimal comma of a column's cells, one with a point between its thousands
/// first, when every cell that is not empty is such a number or a whole one. Where `,` separates
/// the cells, `"1,234"` is as likely a thousand: there, one of the numbers must be none (`"1,5"`).
pub(crate) fn example<'a>(delimiter: u8, cells: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut found = None;
    let mut both = None;
    let mut grouped = false;
    let mut sure = delimiter != b',';
    for cell in cells.map(str::trim).filter(|c| !c.is_empty()) {
        if pointed(cell).is_some() {
            found = found.or(Some(cell));
            both = both.or(has_both(cell).then_some(cell));
            sure |= !maybe_thousand(cell);
        } else if is_grouped(cell) {
            grouped = true;
        } else if !is_whole(cell) {
            return None;
        }
    }
    both.or(found)
        .filter(|_| sure && (both.is_some() || !grouped))
}

/// Whether the comma of a number may be between thousands: `1,234`.
fn maybe_thousand(cell: &str) -> bool {
    !unsigned(cell).starts_with("0,") && is_grouped(&cell.replace(',', "."))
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
        assert_eq!(of(&["1,5", "1.234,56"]), Some("1.234,56")); // #2279
        assert_eq!(of(&["1.234,56", "2.000", "3"]), Some("1.234,56"));
        assert_eq!(of(&["1,5", "1.234"]), None);
        assert_eq!(of(&["1.23,5"]), None);
        assert_eq!(of(&["x, y"]), None);
        assert_eq!(of(&[",5"]), None);
        let of = |cells: &'static [&'static str]| example(b',', cells.iter().copied());
        assert_eq!(of(&["1,234", "12,500"]), None);
        assert_eq!(of(&["1,234", "2,5"]), Some("1,234"));
        assert_eq!(of(&["-0,234"]), Some("-0,234"));
        assert_eq!(of(&["1234,567"]), Some("1234,567"));
        assert_eq!(of(&["x, y", "1,5"]), None);
        assert_eq!(pointed("-0,5").as_deref(), Some("-0.5"));
        assert_eq!((pointed("5"), pointed("12.34,5")), (None, None));
        assert_eq!(pointed("-1.234.567,8").as_deref(), Some("-1234567.8"));
        let group = |cells: &'static [&'static str]| points_group(cells.iter().copied());
        assert!(group(&["1.234,5", "2.000", "7", "n/a"]));
        assert!(!group(&["1.234", "2,5"]) && !group(&["1.234,5", "2.5"]));
        assert_eq!(listed(&["a", "b", "c"]), "a, b and c");
    }
}
