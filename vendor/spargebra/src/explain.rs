//! tripletrail: syntax errors a SPARQL user can act on (TripleTrail #465).
//!
//! The PEG parser reports the furthest position it reached and the tokens it expected there,
//! including its internal character classes (`['%']`, `[_]`). After a failed parse, this reads
//! the query again with a small tokenizer and names the most likely mistake: a string or IRI
//! left open, an undeclared prefix, an unknown keyword, a triple pattern without its object.
//! When none of those is found, it keeps the parser's expected tokens without the character
//! classes. It runs only on queries that failed to parse.

use oxrdf::Variable;
use peg::error::ParseError;
use peg::str::LineCol;
use std::collections::{HashMap, HashSet};

/// Every keyword of the grammar (the `i("…")` rules of `parser.rs`) and `a`.
const KEYWORDS: &[&str] = &[
    "a",
    "ABS",
    "ADD",
    "ADJUST",
    "ALL",
    "AS",
    "ASC",
    "ASK",
    "AVG",
    "BASE",
    "BIND",
    "BNODE",
    "BOUND",
    "BY",
    "CEIL",
    "CLEAR",
    "COALESCE",
    "CONCAT",
    "CONSTRUCT",
    "CONTAINS",
    "COPY",
    "COUNT",
    "CREATE",
    "DATA",
    "DATATYPE",
    "DAY",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DESCRIBE",
    "DISTINCT",
    "DROP",
    "ENCODE_FOR_URI",
    "EXISTS",
    "FILTER",
    "FLOOR",
    "FROM",
    "GRAPH",
    "GROUP",
    "GROUP_CONCAT",
    "HAVING",
    "HOURS",
    "IF",
    "IN",
    "INSERT",
    "INTO",
    "IRI",
    "LANG",
    "LANGDIR",
    "LANGMATCHES",
    "LATERAL",
    "LCASE",
    "LIMIT",
    "LOAD",
    "MAX",
    "MD5",
    "MIN",
    "MINUS",
    "MINUTES",
    "MONTH",
    "MOVE",
    "NAMED",
    "NOT",
    "NOW",
    "OBJECT",
    "OFFSET",
    "OPTIONAL",
    "ORDER",
    "PREDICATE",
    "PREFIX",
    "RAND",
    "REDUCED",
    "REGEX",
    "REPLACE",
    "ROUND",
    "SAMPLE",
    "SECONDS",
    "SELECT",
    "SEPARATOR",
    "SERVICE",
    "SHA1",
    "SHA256",
    "SHA384",
    "SHA512",
    "SILENT",
    "STR",
    "STRAFTER",
    "STRBEFORE",
    "STRDT",
    "STRENDS",
    "STRLANG",
    "STRLANGDIR",
    "STRLEN",
    "STRSTARTS",
    "STRUUID",
    "SUBJECT",
    "SUBSTR",
    "SUM",
    "TIMEZONE",
    "TO",
    "TRIPLE",
    "TZ",
    "UCASE",
    "UNDEF",
    "UNION",
    "URI",
    "USING",
    "UUID",
    "VALUES",
    "VERSION",
    "WHERE",
    "WITH",
    "YEAR",
    "false",
    "hasLang",
    "hasLangDir",
    "isBLANK",
    "isIRI",
    "isLITERAL",
    "isNUMERIC",
    "isTriple",
    "isURI",
    "sameTerm",
    "true",
];

const QUERY_FORMS: &[&str] = &["SELECT", "CONSTRUCT", "ASK", "DESCRIBE"];
const UPDATE_FORMS: &[&str] = &[
    "INSERT", "DELETE", "LOAD", "CLEAR", "CREATE", "DROP", "COPY", "MOVE", "ADD", "WITH",
];

/// What the parser was reading.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unit {
    Query,
    Update,
}

/// What is wrong with a variable in the SELECT of a query that is otherwise well formed (#2059).
pub(crate) struct Mistake {
    /// Where the member of the SELECT with the variable starts.
    pub at: usize,
    pub variable: Variable,
    pub message: String,
}

impl Mistake {
    /// What the grammar says it expected when it refuses such a query.
    pub const MARK: &'static str = "a SELECT with valid variables";
}

/// The message and position to show for `error`, a failed parse of `text`.
pub(crate) fn explain(
    text: &str,
    unit: Unit,
    prefixes: &HashMap<String, String>,
    mistake: Option<&Mistake>,
    error: &ParseError<LineCol>,
) -> (LineCol, String) {
    let (tokens, open) = tokenize(text);
    // The parser read up to the end of a well-formed SELECT, and refused it.
    if let Some(mistake) = mistake
        && error.expected.tokens().any(|t| t == Mistake::MARK)
    {
        let name = mistake.variable.as_str();
        let at = tokens
            .iter()
            .filter(|t| t.at.offset >= mistake.at)
            .find(|t| t.text.strip_prefix(['?', '$']) == Some(name))
            .map_or_else(|| error.location.clone(), |t| t.at.clone());
        return (at, mistake.message.clone());
    }
    if let Some(open) = open {
        return open;
    }
    if let Some(found) = undeclared_prefix(&tokens, prefixes) {
        return found;
    }
    if let Some(found) = wrong_form(&tokens, unit) {
        return found;
    }
    if let Some(found) = unknown_keyword(&tokens) {
        return found;
    }
    if let Some(found) = short_triple(&tokens) {
        return found;
    }
    if let Some(found) = unclosed_brace(&tokens, text) {
        return found;
    }
    (error.location.clone(), expected(&tokens, unit, error))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A variable, IRI, literal, number or blank node: one term of a triple.
    Term,
    /// A prefixed name; `prefix` is its prefix.
    PName,
    /// A name that is not a prefixed name: a keyword, or a mistake.
    Word,
    Punct,
}

#[derive(Debug)]
struct Token<'a> {
    kind: Kind,
    text: &'a str,
    /// The prefix of a prefixed name.
    prefix: &'a str,
    at: LineCol,
}

/// Walks a text and tracks the line and column as the parser counts them.
struct Cursor<'a> {
    text: &'a str,
    offset: usize,
    line: usize,
    column: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<char> {
        self.text[self.offset..].chars().next()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.text[self.offset..].chars().nth(n)
    }

    fn rest(&self) -> &'a str {
        &self.text[self.offset..]
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.offset += c.len_utf8();
        if c == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(c)
    }

    fn at(&self) -> LineCol {
        LineCol {
            line: self.line,
            column: self.column,
            offset: self.offset,
        }
    }

    fn bump_while(&mut self, f: impl Fn(char) -> bool) {
        while self.peek().is_some_and(&f) {
            self.bump();
        }
    }
}

fn name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-' || c == '.' || c == '\u{00B7}'
}

/// The tokens of `text`, or the message for a string or IRI that is not closed.
fn tokenize(text: &str) -> (Vec<Token<'_>>, Option<(LineCol, String)>) {
    let mut tokens = Vec::new();
    let mut c = Cursor {
        text,
        offset: 0,
        line: 1,
        column: 1,
    };
    while let Some(ch) = c.peek() {
        let at = c.at();
        let start = c.offset;
        let token = |kind, c: &Cursor<'_>| Token {
            kind,
            text: &text[start..c.offset],
            prefix: "",
            at: at.clone(),
        };
        match ch {
            _ if ch.is_whitespace() => {
                c.bump();
            }
            '#' => c.bump_while(|x| x != '\n'),
            '"' | '\'' => {
                let long = c.rest().starts_with(&format!("{ch}{ch}{ch}"));
                let quotes = if long { 3 } else { 1 };
                for _ in 0..quotes {
                    c.bump();
                }
                let mut closed = false;
                while let Some(x) = c.bump() {
                    if x == '\\' {
                        c.bump();
                    } else if x == ch && (!long || c.rest().starts_with(&format!("{ch}{ch}"))) {
                        if long {
                            c.bump();
                            c.bump();
                        }
                        closed = true;
                        break;
                    } else if x == '\n' && !long {
                        break;
                    }
                }
                if !closed {
                    return (
                        tokens,
                        Some((at, format!("string not closed: add its closing {ch}"))),
                    );
                }
                tokens.push(token(Kind::Term, &c));
                if c.peek() == Some('@') {
                    // A language tag belongs to the literal.
                    c.bump();
                    c.bump_while(|x| x.is_alphanumeric() || x == '-' || x == '_');
                }
            }
            '<' => {
                // An IRI is `<` and then no space up to `>`; otherwise `<` compares.
                let after = &c.rest()[1..];
                let end =
                    after.find(|x: char| x == '>' || x.is_whitespace() || "<\"{}|^`\\".contains(x));
                let word = after.split(char::is_whitespace).next().unwrap_or("");
                match end {
                    Some(e) if after[e..].starts_with('>') => {
                        for _ in 0..after[..e].chars().count() + 2 {
                            c.bump();
                        }
                        tokens.push(token(Kind::Term, &c));
                    }
                    _ if word.contains(':') && !word.contains('>') && !word.starts_with('<') => {
                        return (
                            tokens,
                            Some((at, "IRI not closed: add its closing >".into())),
                        );
                    }
                    _ => {
                        c.bump();
                        if c.peek() == Some('<') || c.peek() == Some('=') {
                            c.bump();
                        }
                        tokens.push(token(Kind::Punct, &c));
                    }
                }
            }
            '?' | '$'
                if c.peek_at(1)
                    .is_some_and(|x| x.is_alphanumeric() || x == '_') =>
            {
                c.bump();
                c.bump_while(|x| x.is_alphanumeric() || x == '_' || x == '\u{00B7}');
                tokens.push(token(Kind::Term, &c));
            }
            '_' if c.peek_at(1) == Some(':') => {
                c.bump();
                c.bump();
                c.bump_while(name_char);
                tokens.push(token(Kind::Term, &c));
            }
            _ if ch.is_ascii_digit()
                || (ch == '.' && c.peek_at(1).is_some_and(|x| x.is_ascii_digit())) =>
            {
                c.bump_while(|x| x.is_ascii_digit() || x == '.' || x == 'e' || x == 'E');
                tokens.push(token(Kind::Term, &c));
            }
            _ if ch.is_alphabetic() || ch == '_' || ch == ':' => {
                c.bump_while(name_char);
                if c.peek() == Some(':') {
                    let prefix = &text[start..c.offset];
                    c.bump();
                    c.bump_while(|x| name_char(x) || x == ':' || x == '%' || x == '\\');
                    // A dot ends a prefixed name: `ex:a.` is `ex:a` and `.`.
                    while text[..c.offset].ends_with('.') {
                        c.offset -= 1;
                        c.column -= 1;
                    }
                    tokens.push(Token {
                        prefix,
                        ..token(Kind::PName, &c)
                    });
                } else {
                    while text[..c.offset].ends_with('.') && c.offset > start {
                        c.offset -= 1;
                        c.column -= 1;
                    }
                    tokens.push(token(Kind::Word, &c));
                }
            }
            _ => {
                c.bump();
                let two = &text[start..];
                for pair in ["{|", "|}", ">>", "&&", "||", "!=", ">=", "^^"] {
                    if two.starts_with(pair) {
                        c.bump();
                        break;
                    }
                }
                tokens.push(token(Kind::Punct, &c));
            }
        }
    }
    (tokens, None)
}

fn is_keyword(word: &str, keyword: &str) -> bool {
    word.eq_ignore_ascii_case(keyword)
}

/// The first prefixed name whose prefix is neither declared in the text nor given to the
/// parser.
fn undeclared_prefix(
    tokens: &[Token<'_>],
    prefixes: &HashMap<String, String>,
) -> Option<(LineCol, String)> {
    let mut declared: HashSet<&str> = prefixes.keys().map(String::as_str).collect();
    let mut after_prefix = false;
    for token in tokens {
        if token.kind == Kind::PName {
            if after_prefix {
                declared.insert(token.prefix);
            } else if !declared.contains(token.prefix) {
                let prefix = token.prefix;
                return Some((
                    token.at.clone(),
                    format!(
                        "unknown prefix {prefix}: in {}; declare it with PREFIX {prefix}: <…>",
                        token.text
                    ),
                ));
            }
        }
        after_prefix = token.kind == Kind::Word && is_keyword(token.text, "PREFIX");
    }
    None
}

/// A query given as an update or the other way around, or a first word that is no form.
fn wrong_form(tokens: &[Token<'_>], unit: Unit) -> Option<(LineCol, String)> {
    let mut rest = tokens;
    // Skip the prologue: BASE <iri>, PREFIX p: <iri>.
    loop {
        match rest {
            [w, _, ..] if w.kind == Kind::Word && is_keyword(w.text, "BASE") => rest = &rest[2..],
            [w, _, _, ..] if w.kind == Kind::Word && is_keyword(w.text, "PREFIX") => {
                rest = &rest[3..]
            }
            _ => break,
        }
    }
    let first = rest.first()?;
    if first.kind != Kind::Word {
        return None;
    }
    let is = |forms: &[&str]| forms.iter().any(|f| is_keyword(first.text, f));
    let word = first.text;
    match unit {
        Unit::Query if is(QUERY_FORMS) => None,
        Unit::Update if is(UPDATE_FORMS) => None,
        Unit::Query if is(UPDATE_FORMS) => Some((
            first.at.clone(),
            format!("{word} starts an update, not a query; send it as an update"),
        )),
        Unit::Update if is(QUERY_FORMS) => Some((
            first.at.clone(),
            format!("{word} starts a query, not an update; send it as a query"),
        )),
        Unit::Query => Some((
            first.at.clone(),
            format!(
                "unknown keyword {word}; a query starts with SELECT, CONSTRUCT, ASK or DESCRIBE"
            ),
        )),
        Unit::Update => Some((
            first.at.clone(),
            format!(
                "unknown keyword {word}; an update starts with INSERT, DELETE, LOAD, CLEAR, \
                 CREATE, DROP, COPY, MOVE, ADD or WITH"
            ),
        )),
    }
}

/// The first bare word that is no keyword of the grammar.
fn unknown_keyword(tokens: &[Token<'_>]) -> Option<(LineCol, String)> {
    let token = tokens.iter().find(|t| {
        t.kind == Kind::Word
            && !KEYWORDS.iter().any(|k| {
                if *k == "a" {
                    t.text == "a"
                } else {
                    is_keyword(t.text, k)
                }
            })
    })?;
    Some((token.at.clone(), format!("unknown keyword {}", token.text)))
}

/// A triple pattern of one or two terms, closed by `.` or `}`: `{ ?x ?p }`.
fn short_triple(tokens: &[Token<'_>]) -> Option<(LineCol, String)> {
    // The braces of VALUES hold rows, not patterns.
    let mut data_depth: Vec<bool> = Vec::new();
    let mut values = false;
    let mut start: Option<usize> = None;
    for (i, token) in tokens.iter().enumerate() {
        let in_values = data_depth.last().copied().unwrap_or(false);
        match (token.kind, token.text) {
            (Kind::Word, w) if is_keyword(w, "VALUES") => {
                values = true;
                start = None;
            }
            (Kind::Punct, "{") => {
                data_depth.push(values || in_values);
                values = false;
                start = Some(i + 1);
            }
            (Kind::Punct, "." | "}") => {
                if let Some(s) = start {
                    let terms = &tokens[s..i];
                    if !in_values
                        && !terms.is_empty()
                        && terms.len() < 3
                        && terms.iter().all(|t| {
                            matches!(t.kind, Kind::Term | Kind::PName)
                                || (t.kind == Kind::Word && t.text == "a")
                        })
                    {
                        let last = terms.last()?;
                        let message = if terms.len() == 1 {
                            format!(
                                "the triple pattern {} needs a predicate and an object",
                                last.text
                            )
                        } else {
                            format!(
                                "the triple pattern {} {} needs an object after {}",
                                terms[0].text, last.text, last.text
                            )
                        };
                        return Some((token.at.clone(), message));
                    }
                }
                if token.text == "}" {
                    data_depth.pop();
                    // What follows a group (`} ?s ?p ?o`) starts a new pattern.
                }
                start = Some(i + 1);
            }
            (Kind::Term | Kind::PName, _) => {}
            (Kind::Word, "a") => {}
            _ => start = None,
        }
    }
    None
}

/// A `{` that is never closed.
fn unclosed_brace(tokens: &[Token<'_>], text: &str) -> Option<(LineCol, String)> {
    let mut open = Vec::new();
    for token in tokens {
        match token.text {
            "{" if token.kind == Kind::Punct => open.push(token),
            "}" if token.kind == Kind::Punct => {
                open.pop()?;
            }
            _ => {}
        }
    }
    let first = open.first()?;
    let end = end_of(text);
    Some((
        end,
        format!(
            "{{ at {}:{} is not closed: add }}",
            first.at.line, first.at.column
        ),
    ))
}

fn end_of(text: &str) -> LineCol {
    let line = text.matches('\n').count() + 1;
    let column = text.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    LineCol {
        line,
        column,
        offset: text.len(),
    }
}

/// The parser's own message, with the token it stopped at and the keywords and punctuation it
/// expected there, without its character classes and internal messages.
fn expected(tokens: &[Token<'_>], unit: Unit, error: &ParseError<LineCol>) -> String {
    if tokens.is_empty() {
        return match unit {
            Unit::Query => "the query is empty".into(),
            Unit::Update => "the update is empty".into(),
        };
    }
    let stopped = tokens
        .iter()
        .find(|t| t.at.offset >= error.location.offset);
    let found = stopped.map_or_else(
        || "unexpected end of the text".to_owned(),
        |t| format!("unexpected {}", t.text),
    );
    // The grammar's own messages ("IRI parsing failed", "Already used blank node id").
    if let Some(message) = error
        .expected
        .tokens()
        .find(|t| t.contains(' ') && !t.starts_with('[') && *t != "Prefix not found")
    {
        // At the end of the text, the query is complete and the message says what is wrong.
        return if stopped.is_none() {
            message.to_lowercase()
        } else {
            format!("{found}: {}", message.to_lowercase())
        };
    }
    let mut wanted: Vec<String> = error
        .expected
        .tokens()
        .filter(|t| !t.starts_with('[') && !t.contains(' '))
        .map(|t| {
            t.strip_prefix('"')
                .and_then(|t| t.strip_suffix('"'))
                .map_or_else(
                    || t.to_owned(),
                    |t| t.replace("\\\"", "\"").replace("\\\\", "\\"),
                )
        })
        .collect();
    wanted.sort_unstable();
    wanted.dedup();
    let words: Vec<&String> = wanted
        .iter()
        .filter(|t| t.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .collect();
    let operators = wanted.iter().filter(|t| !words.contains(t)).all(|t| {
        [
            "!=", "&&", "*", "+", "-", "/", "<", "<=", "=", ">", ">=", "||",
        ]
        .contains(&t.as_str())
    });
    match wanted.as_slice() {
        [] => found,
        [one] => format!("{found}; expected {one}"),
        few if few.len() <= 6 => format!("{found}; expected one of {}", few.join(" ")),
        _ if operators && !words.is_empty() && words.len() <= 6 => format!(
            "{found}; expected {} or an operator",
            words
                .iter()
                .map(|w| w.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => found,
    }
}

#[cfg(test)]
mod tests {
    use super::KEYWORDS;

    #[test]
    fn every_keyword_of_the_grammar_is_known() {
        let grammar = include_str!("parser.rs");
        for part in grammar.split("i(\"").skip(1) {
            let keyword = part.split('"').next().unwrap();
            if keyword.chars().all(|c| c.is_alphanumeric() || c == '_') {
                assert!(KEYWORDS.contains(&keyword), "{keyword} is missing");
            }
        }
    }
}
