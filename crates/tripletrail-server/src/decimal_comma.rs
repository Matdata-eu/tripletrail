//! The columns of a CSV file whose numbers have a decimal comma (#2014), as a spreadsheet writes
//! them where `,` is the decimal sign. They are not read as numbers, and both imports say so.

/// Whether a cell reads as a number with a decimal comma: `23,689`.
fn has_comma(cell: &str) -> bool {
    cell.split_once(',')
        .is_some_and(|(whole, decimals)| is_whole(whole) && digits(decimals))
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
        assert_eq!(listed(&["a", "b", "c"]), "a, b and c");
    }
}
