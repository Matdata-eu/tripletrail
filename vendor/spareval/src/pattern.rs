//! tripletrail: XPath's regular expressions (`REGEX`, `REPLACE`, `sh:pattern`) with Rust's `regex`
//! (#2562, #2567).

use regex::{Regex, RegexBuilder};
use regex_syntax::ast::{self, Ast, parse::ParserBuilder};
use std::borrow::Cow;

/// The most memory that a compiled pattern may take, in bytes, where it is not counted or is
/// compiled more than once in a query.
pub(crate) const REGEX_SIZE_LIMIT: usize = 1_000_000;
/// The most that one of a query may take in the evaluator, which counts it (#2608): the
/// same as for `sh:pattern`.
pub(crate) const QUERY_SIZE_LIMIT: usize = 10 << 20;

/// The most that the bytes of a pattern past [`REGEX_SIZE_LIMIT`] and those of a text may be
/// multiplied: matching may go through all of the pattern at each character, and doesn't stop
/// with the query.
const MOST_MATCHING: usize = 32 << 30;

/// A compiled pattern of a query.
#[derive(Clone)]
pub(crate) struct QueryPattern {
    regex: Regex,
    /// Its size, for one past [`REGEX_SIZE_LIMIT`].
    large: Option<usize>,
}

impl QueryPattern {
    /// The regular expression, to match `text`; an error when that may take too long.
    pub(crate) fn matching(&self, text: &str) -> Result<&Regex, String> {
        match self.large {
            Some(size) if size.saturating_mul(text.len()) > MOST_MATCHING => Err(format!(
                "with one of {size} bytes when compiled, a text may have {} bytes, not {}",
                MOST_MATCHING / size,
                text.len()
            )),
            _ => Ok(&self.regex),
        }
    }
}

impl From<Regex> for QueryPattern {
    fn from(regex: Regex) -> Self {
        Self { regex, large: None }
    }
}

/// Why a pattern isn't compiled.
pub(crate) enum Fault {
    /// It is no regular expression of XPath, or one that Rust's library doesn't know.
    Wrong(String),
    /// It is past a limit.
    TooLarge(String),
}

impl From<String> for Fault {
    fn from(error: String) -> Self {
        Self::Wrong(error)
    }
}

impl From<Fault> for String {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Wrong(error) | Fault::TooLarge(error) => error,
        }
    }
}

/// The longest pattern, in bytes, as written and as written out for Rust: the library's own limit
/// only counts what it is compiled to, and reading a pattern takes hundreds of times its length.
const LONGEST_PATTERN: usize = 250_000;

/// The most characters that the classes of one pattern may have the library go through to ignore
/// case: it does so one by one, for a class within brackets again with those around it, and all of
/// them take about 6 ms.
const MOST_FOLDED: usize = 28_000_000;
/// All characters: the size of a class that is not looked at any further.
const ALL: usize = 0x11_0000;
/// No fewer than the letters, or the characters of words.
const WORDS: usize = 150_000;

/// Characters without a second case, which the library passes over when a range is within them.
const CASELESS: [(char, char); 14] = [
    ('\u{590}', '\u{109F}'),
    ('\u{2E00}', '\u{2FEF}'),
    ('\u{3001}', '\u{A63F}'),
    ('\u{AC00}', '\u{D7FF}'),
    ('\u{F900}', '\u{FAFF}'),
    ('\u{FB20}', '\u{FDCF}'),
    ('\u{FDF0}', '\u{FF1F}'),
    ('\u{FF60}', '\u{FFFD}'),
    ('\u{10000}', '\u{103FF}'),
    ('\u{10600}', '\u{10C7F}'),
    ('\u{10E00}', '\u{1189F}'),
    ('\u{118E0}', '\u{16E3F}'),
    ('\u{16F00}', '\u{1E8FF}'),
    ('\u{1E960}', '\u{EFFFF}'),
];

/// What `\i` stands for within brackets: the characters an XML name may start with. A range is
/// parted where those of [`CASELESS`] begin or end: written whole, ignoring its case takes a
/// hundred times as long.
const NAME_START: &str = r":A-Z_a-z\u{C0}-\u{D6}\u{D8}-\u{F6}\u{F8}-\u{2FF}\u{370}-\u{37D}\u{37F}-\u{58F}\u{590}-\u{109F}\u{10A0}-\u{1FFF}\u{200C}-\u{200D}\u{2070}-\u{218F}\u{2C00}-\u{2DFF}\u{2E00}-\u{2FEF}\u{3001}-\u{A63F}\u{A640}-\u{ABFF}\u{AC00}-\u{D7FF}\u{F900}-\u{FAFF}\u{FB00}-\u{FB1F}\u{FB20}-\u{FDCF}\u{FDF0}-\u{FF1F}\u{FF20}-\u{FF5F}\u{FF60}-\u{FFFD}\u{10000}-\u{103FF}\u{10400}-\u{105FF}\u{10600}-\u{10C7F}\u{10C80}-\u{10DFF}\u{10E00}-\u{1189F}\u{118A0}-\u{118DF}\u{118E0}-\u{16E3F}\u{16E40}-\u{16EFF}\u{16F00}-\u{1E8FF}\u{1E900}-\u{1E95F}\u{1E960}-\u{EFFFF}";
/// What `\c` stands for besides: the other characters of a name.
const NAME_REST: &str = r"\-.0-9\u{B7}\u{300}-\u{36F}\u{203F}-\u{2040}";

/// The most bytes that the classes of one pattern may take while the library reads it, before any
/// limit of its own: it writes each out as its ranges. All else of a pattern of
/// [`LONGEST_PATTERN`] takes 90 MB at most.
const MOST_CLASSES: usize = 100 << 20;

/// What the class `\name` takes written out, as measured, and more: 760 ranges for `\w`, and
/// several copies of them for one that is negated or within brackets.
fn class_bytes(name: Option<char>, within: bool) -> usize {
    match name {
        Some('w') if !within => 8 << 10,
        Some('d' | 'D' | 's' | 'S') => 4 << 10,
        Some('w' | 'W' | 'p' | 'P') => 32 << 10,
        _ => 0,
    }
}

fn too_long() -> Fault {
    Fault::TooLarge(format!(
        "the pattern is too long: it may have {LONGEST_PATTERN} bytes, with \\i and \\c written out"
    ))
}

/// `pattern` with what XPath writes otherwise than Rust: `\i` and `\c`, the characters of XML
/// names; `[a-z-[aeiou]]`, which leaves out; `&&` and `~~`, which are no operators; and with the
/// flag `x` (`spaced`), `#`, which starts no comment, and spaces in brackets, which count. Not
/// one that is too long. Also what its classes take ([`MOST_CLASSES`]).
fn rust_pattern(pattern: &str, spaced: bool) -> Result<(Cow<'_, str>, usize), Fault> {
    if pattern.len() > LONGEST_PATTERN {
        return Err(too_long());
    }
    if !pattern.contains(['\\', '[']) && !(spaced && pattern.contains('#')) {
        return Ok((pattern.into(), 0));
    }
    let mut out = String::with_capacity(pattern.len());
    let (mut brackets, mut classes) = (0_usize, 0);
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(name @ ('i' | 'I' | 'c' | 'C')) => {
                    // The flag `i` leaves these as they are.
                    let (from, to) = if brackets > 0 {
                        ("[", "]")
                    } else {
                        ("(?-i:[", "])")
                    };
                    let not = if name.is_uppercase() { "^" } else { "" };
                    let rest = if matches!(name, 'c' | 'C') {
                        NAME_REST
                    } else {
                        ""
                    };
                    out.extend([from, not, NAME_START, rest, to]);
                }
                next => {
                    out.push(c);
                    out.extend(next);
                    classes += class_bytes(next, brackets > 0);
                    if classes > MOST_CLASSES {
                        return Err(Fault::TooLarge(
                            "the pattern has too many large classes".to_owned(),
                        ));
                    }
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
        if out.len() > LONGEST_PATTERN {
            return Err(too_long());
        }
    }
    Ok((out.into(), classes))
}

/// The characters that the library goes through to ignore the case of `pattern`, a Rust one, with
/// the flags `i` (`ignores`) and `x` (`spaced`), or with one of its own such as `(?i)`; 0 when it
/// does not ignore case. An error when they are too many.
fn folded(pattern: &str, ignores: bool, spaced: bool) -> Result<usize, Fault> {
    if !(ignores || pattern.contains('(') && pattern.contains('?'))
        || !(pattern.contains('[') || pattern.contains(r"\p") || pattern.contains(r"\P"))
    {
        return Ok(0);
    }
    // Read as the library reads it, so that nothing is taken for something else.
    let Ok(tree) = ParserBuilder::new()
        .ignore_whitespace(spaced)
        .build()
        .parse(pattern)
    else {
        // It says itself what is wrong.
        return Ok(0);
    };
    let (total, flagged) = ast::visit(
        &tree,
        Folding {
            total: 0,
            open: Vec::new(),
            ignores,
        },
    )?;
    if !flagged {
        return Ok(0);
    }
    if total > MOST_FOLDED {
        return Err(Fault::TooLarge(
            "the pattern has too many large classes to ignore the case of".to_owned(),
        ));
    }
    Ok(total)
}

/// Adds up the sizes of the classes of a pattern.
struct Folding {
    total: usize,
    /// The size of each class that is open, with those in it.
    open: Vec<usize>,
    ignores: bool,
}

impl Folding {
    fn add(&mut self, size: usize) {
        match self.open.last_mut() {
            Some(open) => *open = (*open + size).min(ALL),
            None => self.total = self.total.saturating_add(size),
        }
    }

    fn close(&mut self, negated: bool) {
        let size = self.open.pop().unwrap_or(0);
        self.total = self.total.saturating_add(size);
        if !self.open.is_empty() {
            // What it leaves out is few, and what it has is many for those around it.
            self.add(if negated { ALL } else { size });
        }
    }

    fn flags(&mut self, flags: &ast::Flags) {
        self.ignores |= flags.flag_state(ast::Flag::CaseInsensitive) == Some(true);
    }
}

fn unicode_size(class: &ast::ClassUnicode) -> usize {
    use ast::ClassUnicodeKind::{Named, NamedValue, OneLetter};
    let first = match &class.kind {
        OneLetter(c) => Some(*c),
        Named(name) if name.len() <= 2 => name.chars().next(),
        Named(_) | NamedValue { .. } => None,
    };
    if !class.is_negated() && first.is_some_and(|c| "LMNPSZ".contains(c)) {
        WORDS
    } else {
        ALL
    }
}

impl ast::Visitor for Folding {
    type Output = (usize, bool);
    type Err = String;

    fn finish(self) -> Result<(usize, bool), String> {
        Ok((self.total, self.ignores))
    }

    fn visit_pre(&mut self, tree: &Ast) -> Result<(), String> {
        match tree {
            Ast::Flags(set) => self.flags(&set.flags),
            Ast::Group(group) => {
                if let Some(flags) = group.flags() {
                    self.flags(flags);
                }
            }
            Ast::ClassUnicode(class) => self.add(unicode_size(class)),
            Ast::ClassBracketed(_) => self.open.push(0),
            _ => (),
        }
        Ok(())
    }

    fn visit_post(&mut self, tree: &Ast) -> Result<(), String> {
        if let Ast::ClassBracketed(class) = tree {
            self.close(class.negated);
        }
        Ok(())
    }

    fn visit_class_set_item_pre(&mut self, item: &ast::ClassSetItem) -> Result<(), String> {
        use ast::{ClassPerlKind, ClassSetItem as Item};
        match item {
            Item::Empty(_) | Item::Union(_) => (),
            Item::Literal(_) => self.add(1),
            Item::Range(range) => {
                let (from, to) = (range.start.c, range.end.c);
                if !CASELESS.iter().any(|(a, b)| *a <= from && to <= *b) {
                    self.add((to as usize).saturating_sub(from as usize) + 1);
                }
            }
            Item::Ascii(class) => self.add(if class.negated { ALL } else { 128 }),
            Item::Unicode(class) => self.add(unicode_size(class)),
            Item::Perl(class) => self.add(match class.kind {
                _ if class.negated => ALL,
                ClassPerlKind::Word => WORDS,
                ClassPerlKind::Digit | ClassPerlKind::Space => 1,
            }),
            Item::Bracketed(_) => self.open.push(0),
        }
        Ok(())
    }

    fn visit_class_set_item_post(&mut self, item: &ast::ClassSetItem) -> Result<(), String> {
        if let ast::ClassSetItem::Bracketed(class) = item {
            self.close(class.negated);
        }
        Ok(())
    }

    /// Both sides of `--` are gone through before the class around them is.
    fn visit_class_set_binary_op_post(
        &mut self,
        _: &ast::ClassSetBinaryOp,
    ) -> Result<(), String> {
        let sides = self.open.last().copied().unwrap_or(0);
        self.total = self.total.saturating_add(sides);
        Ok(())
    }
}

/// The XPath regular expression `pattern` with `flags` among `s`, `m`, `i`, `x` and `q`; the
/// error says what is wrong with it.
pub fn compile_pattern(pattern: &str, flags: Option<&str>) -> Result<Regex, String> {
    compile_pattern_within(pattern, flags, REGEX_SIZE_LIMIT)
}

/// Whether [`compile_quick_pattern`] takes the pattern: one that is compiled again for each part
/// of the work must not take long to read. One with a fault is quick to refuse.
pub fn is_quick_pattern(pattern: &str, flags: Option<&str>) -> bool {
    !builder(pattern, flags).is_ok_and(|(_, read)| read > QUICK_TO_READ)
}

const QUICK_TO_READ: usize = 1 << 20;

/// [`compile_pattern`] of a pattern that [`is_quick_pattern`].
pub fn compile_quick_pattern(pattern: &str, flags: Option<&str>) -> Result<Regex, String> {
    if is_quick_pattern(pattern, flags) {
        compile_pattern(pattern, flags)
    } else {
        Err("the pattern takes too long to read".to_owned())
    }
}

/// The regular expression `pattern` of a shapes graph or an option, with the flags in it.
pub fn compile_own_pattern(pattern: &str) -> Result<Regex, String> {
    compile_pattern_within(pattern, None, 10 << 20)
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
    let (regex, size, read) = compile_counted(pattern, flags, limit, limit / 256)?;
    Ok((regex, size.max(read)))
}

/// [`compile_kept_pattern`] for a pattern of a query. A small one counts for what it takes
/// whatever the limit is, as a query may have thousands.
pub(crate) fn compile_query_pattern(
    pattern: &str,
    flags: Option<&str>,
    limit: usize,
) -> Result<(QueryPattern, usize), Fault> {
    let (regex, size, read) = compile_counted(pattern, flags, limit, REGEX_SIZE_LIMIT / 256)?;
    let large = (size > REGEX_SIZE_LIMIT).then_some(size);
    Ok((QueryPattern { regex, large }, size.max(read)))
}

/// The pattern, the most bytes that it takes compiled, to a factor of four, and those that reading
/// it takes.
fn compile_counted(
    pattern: &str,
    flags: Option<&str>,
    limit: usize,
    first: usize,
) -> Result<(Regex, usize, usize), Fault> {
    let (mut builder, read) = builder(pattern, flags)?;
    // Each try reads the pattern again.
    let mut bytes = first.max(read).max(1);
    loop {
        bytes = bytes.min(limit);
        match builder.size_limit(bytes).build() {
            Ok(regex) => return Ok((regex, bytes, read)),
            Err(regex::Error::CompiledTooBig(_)) if bytes < limit => bytes *= 4,
            Err(regex::Error::CompiledTooBig(_)) => {
                return Err(Fault::TooLarge(format!(
                    "the pattern takes more than {limit} bytes when compiled"
                )));
            }
            Err(e) => return Err(e.to_string().into()),
        }
    }
}

/// The builder of `pattern`, and what reading it takes, in bytes.
fn builder(pattern: &str, flags: Option<&str>) -> Result<(RegexBuilder, usize), Fault> {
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
        let (pattern, classes) = rust_pattern(pattern, spaced)?;
        let folded = folded(&pattern, flags.contains('i'), spaced)?;
        (pattern, folded + classes)
    };
    // A class of all characters counts as 1 MB, for the 6 ms it takes: so the limit of what is kept
    // bounds the time of many patterns too.
    let read = 64 * pattern.len() + folded;
    let mut builder = RegexBuilder::new(&pattern);
    builder.ignore_whitespace(spaced);
    for flag in flags.chars() {
        match flag {
            's' => builder.dot_matches_new_line(true),
            'm' => builder.multi_line(true),
            'i' => builder.case_insensitive(true),
            'x' | 'q' => &mut builder,
            _ => return Err(format!("unsupported flags {flags:?}").into()),
        };
    }
    Ok((builder, read))
}

#[cfg(test)]
mod tests {
    use super::{compile_kept_pattern, compile_pattern, compile_quick_pattern};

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
        for part in [r"\W", r"\w", r"\D", r"\PL", r"\p{L}", r"[^\w]", r"[\W]"] {
            for flags in ["", "i"] {
                let refused = timed(&part.repeat(240_000 / part.len()), flags);
                assert!(refused.contains("large classes"), "{part}: {refused}");
            }
        }
        let nested = format!("{}a-\u{10FFFF}{}", "[b".repeat(100), "]".repeat(100));
        for (pattern, flags) in [
            ("[ -\u{10FFFF}]".repeat(10_000), "i"),
            (r"\P{Lu}".repeat(10_000), "i"),
            (format!("(?i){}", "[ -\u{10FFFF}]".repeat(10_000)), ""),
            (format!("(?i:{})", "[ -\u{10FFFF}]".repeat(10_000)), ""),
            (format!("(?s-m:a(?i:{}))", "[ -\u{10FFFF}]".repeat(10_000)), ""),
            (format!("( ?i){}", "[ -\u{10FFFF}]".repeat(10_000)), "x"),
            ("[]a-\u{10FFFF}]".repeat(10_000), "i"),
            ("[^]a-\u{10FFFF}]".repeat(10_000), "i"),
            ("[a-z-[ -\u{10FFFF}]]".repeat(10_000), "i"),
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
        let folded = compile_kept_pattern("(?i)[ -\u{10FFFF}]", None, 1 << 20);
        assert!(folded.unwrap().1 > 1 << 20);
        assert!(compile_quick_pattern("[ -\u{10FFFF}]", Some("i")).is_err());
        assert!(compile_quick_pattern(r"^\i\c*$", Some("i")).is_ok());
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
