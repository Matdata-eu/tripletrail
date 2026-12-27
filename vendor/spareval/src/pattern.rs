//! tripletrail: XPath's regular expressions (`REGEX`, `REPLACE`, `sh:pattern`) with Rust's `regex`
//! (#2562, #2567).

use regex::{Regex, RegexBuilder};
use std::borrow::Cow;

/// The most memory that a compiled pattern of a query may take, in bytes.
const REGEX_SIZE_LIMIT: usize = 1_000_000;

/// What `\i` stands for within brackets: the characters an XML name may start with.
const NAME_START: &str = r":A-Z_a-z\u{C0}-\u{D6}\u{D8}-\u{F6}\u{F8}-\u{2FF}\u{370}-\u{37D}\u{37F}-\u{1FFF}\u{200C}-\u{200D}\u{2070}-\u{218F}\u{2C00}-\u{2FEF}\u{3001}-\u{D7FF}\u{F900}-\u{FDCF}\u{FDF0}-\u{FFFD}\u{10000}-\u{EFFFF}";
/// What `\c` stands for besides: the other characters of a name.
const NAME_REST: &str = r"\-.0-9\u{B7}\u{300}-\u{36F}\u{203F}-\u{2040}";

/// `pattern` with what XPath writes otherwise than Rust: `\i` and `\c`, the characters of XML
/// names; `[a-z-[aeiou]]`, which leaves out; `&&` and `~~`, which are no operators; and with the
/// flag `x` (`spaced`), `#`, which starts no comment, and spaces in brackets, which count.
fn rust_pattern(pattern: &str, spaced: bool) -> Cow<'_, str> {
    if !pattern.contains(['\\', '[']) && !(spaced && pattern.contains('#')) {
        return pattern.into();
    }
    let mut out = String::with_capacity(pattern.len());
    let mut brackets = 0_usize;
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('i') => out.extend(["[", NAME_START, "]"]),
                Some('I') => out.extend(["[^", NAME_START, "]"]),
                Some('c') => out.extend(["[", NAME_START, NAME_REST, "]"]),
                Some('C') => out.extend(["[^", NAME_START, NAME_REST, "]"]),
                next => {
                    out.push(c);
                    out.extend(next);
                }
            },
            '[' => {
                brackets += 1;
                out.push(c);
                if chars.peek() == Some(&'^') {
                    out.extend(chars.next());
                }
            }
            ']' => {
                brackets = brackets.saturating_sub(1);
                out.push(c);
            }
            '-' if brackets > 0 && chars.peek() == Some(&'[') => out.push_str("--"),
            '&' | '~' if brackets > 0 => out.extend(['\\', c]),
            '#' if spaced => out.push_str("\\#"),
            ' ' | '\t' | '\n' | '\r' if spaced && brackets > 0 => out.extend(['\\', c]),
            _ => out.push(c),
        }
    }
    out.into()
}

/// The XPath regular expression `pattern` with `flags` among `s`, `m`, `i`, `x` and `q`; the
/// error says what is wrong with it.
pub fn compile_pattern(pattern: &str, flags: Option<&str>) -> Result<Regex, String> {
    compile_pattern_within(pattern, flags, REGEX_SIZE_LIMIT)
}

/// [`compile_pattern`] that takes at most `limit` bytes when compiled.
pub fn compile_pattern_within(
    pattern: &str,
    flags: Option<&str>,
    limit: usize,
) -> Result<Regex, String> {
    let flags = flags.unwrap_or_default();
    // With `q` the pattern is a text, and `x` has no effect.
    let quoted = flags.contains('q');
    let spaced = flags.contains('x') && !quoted;
    let pattern = if quoted {
        regex::escape(pattern).into()
    } else {
        rust_pattern(pattern, spaced)
    };
    let mut builder = RegexBuilder::new(&pattern);
    builder.size_limit(limit).ignore_whitespace(spaced);
    for flag in flags.chars() {
        match flag {
            's' => builder.dot_matches_new_line(true),
            'm' => builder.multi_line(true),
            'i' => builder.case_insensitive(true),
            'x' | 'q' => &mut builder,
            _ => return Err(format!("unsupported flags {flags:?}")),
        };
    }
    builder.build().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::compile_pattern;

    #[test]
    fn patterns_are_xpaths() {
        for (pattern, flags, matches, fails) in [
            (r"^\i\c*$", "", "a:b-1.é", "1a"),
            (r"^[\i-[:]][\c-[:]]*$", "", "ab-1", "a:b"),
            (r"^\I\C$", "", "1 ", "a "),
            ("^[a-z-[aeiou]]+$", "", "xyz", "xaz"),
            ("^[^a-z-[x]]$", "", "A", "b"),
            ("^[a&&b]$", "", "&", "c"),
            ("^[a~~b]$", "", "~", "c"),
            (r"^[\]\[a]+$", "", "[a]", "b"),
            (r"^\\i$", "", r"\i", "a"),
            ("^a-[b]$", "", "a-b", "a"),
            ("^a # b$", "x", "a#b", "a"),
            ("^a [ ] b$", "x", "a b", "ab"),
            ("a.b c", "q", "a.b c", "axb c"),
            ("a b", "qx", "a b", "ab"),
            ("^A.b$", "is", "a\nB", "ab"),
            ("^b$", "m", "a\nb", "a\nbc"),
        ] {
            let regex = compile_pattern(pattern, Some(flags)).unwrap();
            assert!(regex.is_match(matches), "{pattern} {flags} {matches}");
            assert!(!regex.is_match(fails), "{pattern} {flags} {fails}");
        }
        for (pattern, flags) in [(r"(a)\1", ""), ("(", ""), ("a", "y")] {
            assert!(compile_pattern(pattern, Some(flags)).is_err(), "{pattern}");
        }
    }
}
