//! The columns of a CSV file whose numbers have a decimal comma (#2014), as a spreadsheet writes
//! them where `,` is the decimal sign. They are not read as numbers, and both imports say so.

/// The rows of a file looked at.
const ROWS: usize = 200;
/// The bytes they are looked for in.
const BYTES: usize = 1 << 18;

/// What to say of the columns of a CSV file whose numbers have a decimal comma (#2014).
pub(crate) fn in_file(bytes: &[u8], delimiter: u8) -> Option<String> {
    let (headers, rows) = first_rows(bytes, delimiter)?;
    let found: Vec<(&str, &str)> = headers
        .iter()
        .enumerate()
        .filter_map(|(c, name)| {
            let cells = rows
                .iter()
                .map(|r| std::str::from_utf8(r.get(c).unwrap_or_default()).unwrap_or("?"));
            Some((name.as_str(), example(delimiter, cells)?))
        })
        .collect();
    // One with points between its thousands needs both conversions.
    let (_, example) = found.iter().find(|(_, e)| has_both(e)).or(found.first())?;
    let names: Vec<&str> = found.iter().map(|(name, _)| *name).collect();
    Some(format!(
        "Numbers with a decimal comma in {}: they stay text, so they cannot be compared or added \
         up. Write them with a point in the file ({} for {example}), or convert them in the query, \
         such as with xsd:decimal({}).",
        listed(&names),
        pointed(example)?,
        if has_both(example) {
            "REPLACE(REPLACE(STR(?value), \"[.]\", \"\"), \",\", \".\")"
        } else {
            "REPLACE(STR(?value), \",\", \".\")"
        },
    ))
}

/// The names of a CSV file's columns, from its first row, and its first rows.
fn first_rows(bytes: &[u8], delimiter: u8) -> Option<(Vec<String>, Vec<csv::ByteRecord>)> {
    let cut = bytes.len() > BYTES;
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .from_reader(&bytes[..bytes.len().min(BYTES)]);
    let headers: Vec<String> = reader
        .byte_headers()
        .ok()?
        .iter()
        .map(|h| {
            let h = String::from_utf8_lossy(h).into_owned();
            h.strip_prefix('\u{feff}').map(str::to_owned).unwrap_or(h)
        })
        .collect();
    let mut rows: Vec<csv::ByteRecord> = reader
        .byte_records()
        .take(ROWS + 1)
        .map_while(Result::ok)
        .collect();
    // The last one may be a part of a row.
    if cut || rows.len() > ROWS {
        rows.pop();
    }
    Some((headers, rows))
}

/// A number with a decimal comma, also one with points between its thousands (`1.234,56`), with a
/// decimal point (`1234.56`); `None` for another cell.
pub(crate) fn pointed(cell: &str) -> Option<String> {
    let (whole, decimals) = cell.split_once(',')?;
    ((is_whole(whole) || is_grouped(whole)) && digits(decimals))
        .then(|| format!("{}.{decimals}", whole.replace('.', "")))
}

/// Whether a cell is a whole number with points between its thousands: `1.234`.
fn is_grouped(cell: &str) -> bool {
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
fn has_both(cell: &str) -> bool {
    cell.contains('.') && pointed(cell).is_some()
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
        assert_eq!(listed(&["a", "b", "c"]), "a, b and c");
    }
}
