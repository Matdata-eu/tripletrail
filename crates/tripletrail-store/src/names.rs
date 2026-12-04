//! The name nearest to a misspelt one, for messages that suggest it (#723, #467).

/// Edit distance (insertions, deletions, substitutions), case-insensitive.
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (row[j + 1] + 1)
                .min(row[j] + 1)
                .min(diagonal + usize::from(ca != cb));
            diagonal = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// The one of `candidates` nearest to `name`: one that differs in case only, or by two edits
/// at most. Of equally near ones, one that holds all of `name`'s letters in order (a letter
/// left out, as `start_vd` for `start_vid` rather than `start_id`), then the first in byte
/// order.
pub fn nearest<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    candidates
        .into_iter()
        .map(|candidate| {
            (
                (distance(name, candidate), !holds_in_order(candidate, name)),
                candidate,
            )
        })
        .filter(|((d, _), _)| *d <= 2)
        .min()
        .map(|(_, c)| c)
}

/// Whether `text` holds the letters of `letters` in order, case aside.
fn holds_in_order(text: &str, letters: &str) -> bool {
    let mut text = text.chars().flat_map(char::to_lowercase);
    letters
        .chars()
        .flat_map(char::to_lowercase)
        .all(|c| text.any(|t| t == c))
}

#[cfg(test)]
mod tests {
    #[test]
    fn nearest_names() {
        assert_eq!(super::distance("start_vd", "start_vid"), 1);
        assert_eq!(super::distance("ABC", "abc"), 0);
        let names = ["start_id", "start_vid", "end_vid", "via"];
        assert_eq!(super::nearest("start_vd", names), Some("start_vid"));
        assert_eq!(super::nearest("nothing_like_it", names), None);
    }
}
