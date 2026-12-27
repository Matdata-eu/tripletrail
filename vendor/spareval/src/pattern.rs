//! tripletrail: XPath's regular expressions (`REGEX`, `REPLACE`, `sh:pattern`) with Rust's `regex`
//! (#2562, #2567).

use regex::{Regex, RegexBuilder};
use std::borrow::Cow;

/// The most memory that a compiled pattern of a query may take, in bytes.
const REGEX_SIZE_LIMIT: usize = 1_000_000;

/// The longest pattern, in bytes, as written and as written out for Rust: the library's own limit
/// only counts what it is compiled to, and reading a pattern takes hundreds of times its length.
const LONGEST_PATTERN: usize = 250_000;

/// The most characters that the classes of one pattern may have the library go through to ignore
/// case: it does so one by one, for a class within brackets again with those around it.
const MOST_FOLDED: usize = 60_000_000;
/// All characters: the size of a range or class that is not looked at any further.
const ALL: usize = 0x11_0000;

/// What `\i` stands for within brackets: the characters an XML name may start with. A range is
/// parted where letters without a second case begin or end, as the library passes over a range
/// of those: written whole, ignoring its case takes a hundred times as long.
const NAME_START: &str = r":A-Z_a-z\u{C0}-\u{D6}\u{D8}-\u{F6}\u{F8}-\u{2FF}\u{370}-\u{37D}\u{37F}-\u{58F}\u{590}-\u{109F}\u{10A0}-\u{1FFF}\u{200C}-\u{200D}\u{2070}-\u{218F}\u{2C00}-\u{2DFF}\u{2E00}-\u{2FEF}\u{3001}-\u{A63F}\u{A640}-\u{ABFF}\u{AC00}-\u{D7FF}\u{F900}-\u{FAFF}\u{FB00}-\u{FB1F}\u{FB20}-\u{FDCF}\u{FDF0}-\u{FF1F}\u{FF20}-\u{FF5F}\u{FF60}-\u{FFFD}\u{10000}-\u{103FF}\u{10400}-\u{105FF}\u{10600}-\u{10C7F}\u{10C80}-\u{10DFF}\u{10E00}-\u{1189F}\u{118A0}-\u{118DF}\u{118E0}-\u{16E3F}\u{16E40}-\u{16EFF}\u{16F00}-\u{1E8FF}\u{1E900}-\u{1E95F}\u{1E960}-\u{EFFFF}";
/// What `\c` stands for besides: the other characters of a name.
const NAME_REST: &str = r"\-.0-9\u{B7}\u{300}-\u{36F}\u{203F}-\u{2040}";
/// About as many characters of `\i` and `\c` are gone through to ignore case.
const NAME_FOLDED: usize = 20_000;

/// A pattern as it is written out for Rust.
struct Written {
    out: String,
    /// The characters gone through to ignore case, if it is.
    folded: usize,
    /// Those of each bracket that is open, and of the ones in it.
    open: Vec<usize>,
}

impl Written {
    fn push(&mut self, parts: &[&str]) -> Result<(), String> {
        self.out.extend(parts.iter().copied());
        if self.out.len() > LONGEST_PATTERN {
            return Err(too_long());
        }
        Ok(())
    }

    /// A class or range of `size` characters, in brackets or alone.
    fn class(&mut self, size: usize) {
        match self.open.last_mut() {
            Some(open) => *open = (*open + size).min(ALL),
            None => self.folded += size,
        }
    }
}

fn too_long() -> String {
    format!(
        "the pattern is too long: it may have {LONGEST_PATTERN} bytes, with \\i and \\c written out"
    )
}

/// `pattern` with what XPath writes otherwise than Rust: `\i` and `\c`, the characters of XML
/// names; `[a-z-[aeiou]]`, which leaves out; `&&` and `~~`, which are no operators; and with the
/// flag `x` (`spaced`), `#`, which starts no comment, and spaces in brackets, which count. Not
/// one that is too long, or that takes too long when it `folds` (ignores case). With the
/// characters gone through for that.
fn rust_pattern(
    pattern: &str,
    spaced: bool,
    folds: bool,
) -> Result<(Cow<'_, str>, usize), String> {
    if pattern.len() > LONGEST_PATTERN {
        return Err(too_long());
    }
    if !pattern.contains(['\\', '[']) && !(spaced && pattern.contains('#')) {
        return Ok((pattern.into(), 0));
    }
    let mut w = Written {
        out: String::with_capacity(pattern.len()),
        folded: 0,
        open: Vec::new(),
    };
    let mut buffer = [0; 4];
    let mut chars = pattern.chars().peekable();
    // The character before this one in brackets, when it is written as itself.
    let mut before = None;
    while let Some(c) = chars.next() {
        let within = !w.open.is_empty();
        let mut this = None;
        match c {
            '\\' => match chars.next() {
                Some(name @ ('i' | 'I' | 'c' | 'C')) => {
                    // The flag `i` leaves these as they are.
                    let (from, to) = if within { ("[", "]") } else { ("(?-i:[", "])") };
                    let not = if name.is_uppercase() { "^" } else { "" };
                    let rest = if matches!(name, 'c' | 'C') { NAME_REST } else { "" };
                    w.push(&[from, not, NAME_START, rest, to])?;
                    if within {
                        w.class(if not.is_empty() { NAME_FOLDED } else { ALL });
                    }
                }
                next => {
                    w.out.push(c);
                    w.out.extend(next);
                    if matches!(next, Some('p' | 'P'))
                        || within && matches!(next, Some('w' | 'W' | 'D' | 'S'))
                    {
                        w.class(ALL);
                    }
                }
            },
            '[' => {
                w.open.push(0);
                w.out.push(c);
                match chars.peek() {
                    Some('^') => {
                        w.out.extend(chars.next());
                        // What it leaves out is few, and what it has is many for those around it.
                        w.open.iter_mut().rev().skip(1).for_each(|o| *o = ALL);
                    }
                    Some(':') => w.class(ALL),
                    _ => (),
                }
            }
            ']' => {
                if let Some(size) = w.open.pop() {
                    w.folded += size;
                    if within {
                        if let Some(around) = w.open.last_mut() {
                            *around = (*around + size).min(ALL);
                        }
                    }
                }
                w.out.push(c);
            }
            '-' if within && chars.peek() == Some(&'[') => w.push(&["--"])?,
            '-' if within => {
                w.out.push(c);
                match (before, chars.peek()) {
                    (_, Some(']')) => (),
                    (Some(from), Some(&to)) if to != '\\' => {
                        w.class((to as usize).saturating_sub(from as usize));
                    }
                    _ => w.class(ALL),
                }
            }
            '&' | '~' if within => w.push(&["\\", c.encode_utf8(&mut buffer)])?,
            '#' if spaced => w.push(&["\\#"])?,
            ' ' | '\t' | '\n' | '\r' if spaced && within => {
                w.push(&["\\", c.encode_utf8(&mut buffer)])?;
            }
            _ => {
                w.out.push(c);
                this = Some(c);
            }
        }
        before = this;
        if folds && w.folded > MOST_FOLDED {
            return Err("the pattern has too many large classes to ignore the case of".to_owned());
        }
    }
    w.push(&[])?;
    Ok((w.out.into(), if folds { w.folded } else { 0 }))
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
    builder(pattern, flags)?
        .0
        .size_limit(limit)
        .build()
        .map_err(|e| e.to_string())
}

/// [`compile_pattern_within`] for a pattern that is kept, with what it takes in bytes: compiled, to
/// a factor of four, or read, which is most for a long one. The time that many patterns take
/// follows from that too, so ignoring case counts as well.
pub fn compile_kept_pattern(
    pattern: &str,
    flags: Option<&str>,
    limit: usize,
) -> Result<(Regex, usize), String> {
    let (mut builder, read) = builder(pattern, flags)?;
    let mut bytes = (limit / 256).max(1);
    loop {
        bytes = bytes.min(limit);
        match builder.size_limit(bytes).build() {
            Ok(regex) => return Ok((regex, bytes.max(read))),
            Err(regex::Error::CompiledTooBig(_)) if bytes < limit => bytes *= 4,
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// [`compile_kept_pattern`] for a pattern of a query.
pub(crate) fn compile_query_pattern(
    pattern: &str,
    flags: Option<&str>,
) -> Result<(Regex, usize), String> {
    compile_kept_pattern(pattern, flags, REGEX_SIZE_LIMIT)
}

/// The builder of `pattern`, and what reading it takes, in bytes.
fn builder(pattern: &str, flags: Option<&str>) -> Result<(RegexBuilder, usize), String> {
    let flags = flags.unwrap_or_default();
    // With `q` the pattern is a text, and `x` has no effect.
    let quoted = flags.contains('q');
    let spaced = flags.contains('x') && !quoted;
    let (pattern, folded) = if quoted {
        if pattern.len() > LONGEST_PATTERN {
            return Err(too_long());
        }
        (regex::escape(pattern).into(), 0)
    } else {
        // The library also reads flags in the pattern.
        rust_pattern(
            pattern,
            spaced,
            flags.contains('i') || pattern.contains("(?"),
        )?
    };
    let read = 64 * pattern.len() + folded / 4;
    let mut builder = RegexBuilder::new(&pattern);
    builder.ignore_whitespace(spaced);
    for flag in flags.chars() {
        match flag {
            's' => builder.dot_matches_new_line(true),
            'm' => builder.multi_line(true),
            'i' => builder.case_insensitive(true),
            'x' | 'q' => &mut builder,
            _ => return Err(format!("unsupported flags {flags:?}")),
        };
    }
    Ok((builder, read))
}

#[cfg(test)]
mod tests {
    use super::{compile_kept_pattern, compile_pattern};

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

    /// Patterns that take much more than their length: refused before the library reads them, or
    /// read in a moment. The times hold for a build without optimisation too.
    #[test]
    fn long_patterns_end_soon() {
        let mut slowest = (std::time::Duration::ZERO, String::new());
        let mut timed = |pattern: &str, flags: &str| {
            let started = std::time::Instant::now();
            let refused = compile_pattern(pattern, Some(flags)).unwrap_err();
            let start: String = pattern.chars().take(12).collect();
            slowest = slowest
                .clone()
                .max((started.elapsed(), format!("{start} {flags}")));
            refused
        };
        for flags in ["", "i", "x", "ix"] {
            for (part, times) in [
                (r"\c", 200_000),
                (r"\i", 1_000),
                (r"[\i\c]", 2_000),
                (r"[\I\C]", 1_000_000),
                ("[a]", 4_000_000),
                ("a", 300_000),
            ] {
                let pattern = part.repeat(times);
                let refused = timed(&pattern, flags);
                assert!(
                    refused.contains("too long") || refused.contains("large classes"),
                    "{part} {flags}: {refused}"
                );
                assert!(compile_kept_pattern(&pattern, Some(flags), 10 << 20).is_err());
            }
        }
        let nested = format!("{}a-\u{10FFFF}{}", "[b".repeat(200), "]".repeat(200));
        for (pattern, flags) in [
            ("[ -\u{10FFFF}]".repeat(10_000), "i"),
            (r"\P{Lu}".repeat(10_000), "i"),
            (format!("(?i){}", "[ -\u{10FFFF}]".repeat(10_000)), ""),
            (nested.repeat(50), "i"),
            ("[b[^a]]".repeat(10_000), "i"),
            (r"[a\W]".repeat(10_000), "i"),
        ] {
            let refused = timed(&pattern, flags);
            assert!(refused.contains("large classes"), "{refused}");
        }
        // Under the limits, but too large when compiled.
        for (pattern, flags) in [
            (r"[\i\c]".repeat(250), "i"),
            ("[ -\u{10FFFF}]".repeat(50) + r"\c{900}", "i"),
            (r"\p{L}".repeat(50), "i"),
            ("[a-b]".repeat(49_000), "i"),
            ("(a|b)".repeat(49_000), ""),
            (r"\c".repeat(500), ""),
        ] {
            timed(&pattern, flags);
        }
        println!("{slowest:?}");
        assert!(slowest.0.as_secs() < 60, "{slowest:?}");
    }

    #[test]
    fn a_kept_pattern_says_what_it_takes() {
        let of = |pattern: &str| compile_kept_pattern(pattern, None, 1 << 20);
        let (small, large) = (of("^a").unwrap().1, of(r"^\c{8}").unwrap().1);
        assert!(small < large, "{small} {large}");
        assert!(of(r"\c{5000}").is_err());
    }

    /// `\i` and `\c` have the characters of XML names, whatever the flag.
    #[test]
    fn names_have_the_characters_of_xml() {
        let start = |c: char| {
            matches!(c, ':' | 'A'..='Z' | '_' | 'a'..='z' | '\u{C0}'..='\u{D6}'
                | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}' | '\u{370}'..='\u{37D}'
                | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}' | '\u{2070}'..='\u{218F}'
                | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}' | '\u{F900}'..='\u{FDCF}'
                | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
        };
        let rest = |c: char| {
            matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}'
                | '\u{203F}'..='\u{2040}')
        };
        let of = |pattern: &str, flags: &str| compile_pattern(pattern, Some(flags)).unwrap();
        let (i, c) = ([of(r"^\i$", "s"), of(r"^\i$", "si")], [of(r"^\c$", "s"), of(r"^\c$", "si")]);
        let mut buffer = [0; 4];
        for a in '\0'..=char::MAX {
            let text = &*a.encode_utf8(&mut buffer);
            for i in &i {
                assert_eq!(i.is_match(text), start(a), "{a:?}");
            }
            for c in &c {
                assert_eq!(c.is_match(text), start(a) || rest(a), "{a:?}");
            }
        }
    }
}
