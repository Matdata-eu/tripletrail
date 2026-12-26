//! A quad as a line of the write-ahead log: N-Quads that reads back as the same quad, whatever its
//! terms hold. A lenient load and the unchecked constructors store IRIs that N-Quads takes only
//! with escapes, such as `http://x/a b` (#2225).

use std::borrow::Cow;
use std::fmt::Write as _;
use std::io;

use oxigraph::io::{RdfFormat, RdfParser};
use oxigraph::model::{GraphName, Literal, NamedNode, NamedOrBlankNode, Quad, Term, Triple};

/// A text of a quad that its line holds outside of quotes.
#[derive(Clone, Copy)]
enum Part<'a> {
    Iri(&'a str),
    Label(&'a str),
    Language(&'a str),
}

/// Whether `test` holds for every [`Part`] of `quad`.
fn all(quad: &Quad, test: &impl Fn(Part<'_>) -> bool) -> bool {
    fn subject(s: &NamedOrBlankNode, test: &impl Fn(Part<'_>) -> bool) -> bool {
        match s {
            NamedOrBlankNode::NamedNode(n) => test(Part::Iri(n.as_str())),
            NamedOrBlankNode::BlankNode(b) => test(Part::Label(b.as_str())),
        }
    }
    fn object(o: &Term, test: &impl Fn(Part<'_>) -> bool) -> bool {
        match o {
            Term::NamedNode(n) => test(Part::Iri(n.as_str())),
            Term::BlankNode(b) => test(Part::Label(b.as_str())),
            Term::Literal(l) => match l.language() {
                Some(language) => test(Part::Language(language)),
                None => test(Part::Iri(l.datatype().as_str())),
            },
            Term::Triple(t) => {
                subject(&t.subject, test)
                    && test(Part::Iri(t.predicate.as_str()))
                    && object(&t.object, test)
            }
        }
    }
    subject(&quad.subject, test)
        && test(Part::Iri(quad.predicate.as_str()))
        && object(&quad.object, test)
        && match &quad.graph_name {
            GraphName::NamedNode(n) => test(Part::Iri(n.as_str())),
            GraphName::BlankNode(b) => test(Part::Label(b.as_str())),
            GraphName::DefaultGraph => true,
        }
}

/// Whether N-Quads takes `b` in an IRI only as an escape.
fn escaped(b: u8) -> bool {
    b <= b' '
        || matches!(
            b,
            b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'^' | b'`' | b'\\'
        )
}

/// Whether the line of a quad with this part reads back as it is, as far as is seen at once.
fn is_plain(part: Part<'_>) -> bool {
    match part {
        Part::Iri(iri) => !iri.bytes().any(escaped),
        Part::Label(l) => {
            !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        }
        Part::Language(l) => {
            let mut tags = l.split('-');
            tags.next()
                .is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphabetic()))
                && tags.all(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric()))
        }
    }
}

/// `iri` as it is written between `<` and `>`.
fn escape_iri(iri: &str) -> Cow<'_, str> {
    if !iri.bytes().any(escaped) {
        return Cow::Borrowed(iri);
    }
    let mut out = String::with_capacity(iri.len() + 10);
    for c in iri.chars() {
        if u8::try_from(c).is_ok_and(escaped) {
            let _ = write!(out, "\\u{:04X}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// `quad` with its IRIs as they are written.
fn escape(quad: &Quad) -> Quad {
    let iri = |n: &NamedNode| NamedNode::new_unchecked(escape_iri(n.as_str()));
    let subject = |s: &NamedOrBlankNode| match s {
        NamedOrBlankNode::NamedNode(n) => iri(n).into(),
        NamedOrBlankNode::BlankNode(b) => b.clone().into(),
    };
    fn object(
        o: &Term,
        iri: &impl Fn(&NamedNode) -> NamedNode,
        subject: &impl Fn(&NamedOrBlankNode) -> NamedOrBlankNode,
    ) -> Term {
        match o {
            Term::NamedNode(n) => iri(n).into(),
            Term::Literal(l) if l.language().is_none() => {
                Literal::new_typed_literal(l.value(), iri(&l.datatype().into_owned())).into()
            }
            Term::Triple(t) => Triple::new(
                subject(&t.subject),
                iri(&t.predicate),
                object(&t.object, iri, subject),
            )
            .into(),
            o => o.clone(),
        }
    }
    Quad::new(
        subject(&quad.subject),
        iri(&quad.predicate),
        object(&quad.object, &iri, &subject),
        match &quad.graph_name {
            GraphName::NamedNode(n) => iri(n).into(),
            g => g.clone(),
        },
    )
}

/// Adds the line of a change to `text`: `+ <quad> .` or `- <quad> .`. An error, and no line, for a
/// quad that no line can hold, such as one with a language tag with a space in it.
pub(crate) fn write(text: &mut String, sign: char, quad: &Quad) -> io::Result<()> {
    if all(quad, &is_plain) {
        let _ = writeln!(text, "{sign} {quad} .");
        return Ok(());
    }
    let line = format!("{} .", escape(quad));
    // Language tags are read in lower case.
    let same = read(line.as_bytes())
        .is_ok_and(|q| format!("{} .", escape(&q)).eq_ignore_ascii_case(&line));
    if !same {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("a term that is not valid RDF cannot be stored: {line}"),
        ));
    }
    let _ = writeln!(text, "{sign} {line}");
    Ok(())
}

/// The quad of `line`, `<quad> .`, or what is wrong with it. IRIs are not checked: they were in the
/// store. Versions before #2225 wrote them without escapes, so what they hold is taken as it is
/// where that leaves no doubt.
pub(crate) fn read(line: &[u8]) -> Result<Quad, String> {
    parse(line).or_else(|why| with_escapes(line).and_then(|l| parse(&l).ok()).ok_or(why))
}

fn parse(line: &[u8]) -> Result<Quad, String> {
    let mut quads = RdfParser::from_format(RdfFormat::NQuads)
        .lenient()
        .for_slice(line);
    let quad = match quads.next() {
        Some(Ok(quad)) => quad,
        Some(Err(e)) => return Err(e.to_string()),
        None => return Err("no quad".into()),
    };
    if let Some(Err(e)) = quads.next() {
        return Err(e.to_string());
    }
    // A `<` in an IRI that is no escape: the `>` before it may be what is missing.
    let brackets = |iri: &str| iri.bytes().filter(|&b| b == b'<').count();
    if !all(
        &quad,
        &|p| !matches!(p, Part::Iri(iri) if brackets(iri) > 0),
    ) && !line.windows(6).any(|w| w == b"\\u003C")
    {
        return Err("an IRI has a `<` in it".into());
    }
    Ok(quad)
}

/// `line` with escapes in its IRIs, each read up to the first `>` with a space after it. `None` when
/// it is no line of terms with a space between them.
fn with_escapes(line: &[u8]) -> Option<Vec<u8>> {
    let mut rest = std::str::from_utf8(line).ok()?;
    let mut out = String::with_capacity(rest.len() + 20);
    // Takes `<iri>` from the start of `rest`.
    let iri = |rest: &mut &str, out: &mut String| {
        let end = rest.find("> ")?;
        // With a `<` in it, a `>` before that may be what is missing.
        let iri = rest[1..end].to_owned();
        if iri.contains('<') {
            return None;
        }
        let _ = write!(out, "<{}>", escape_iri(&iri));
        *rest = &rest[end + 1..];
        Some(())
    };
    while rest.trim_end() != "." {
        if rest.starts_with('<') && !rest.starts_with("<<") {
            iri(&mut rest, &mut out)?;
        } else if rest.starts_with('"') {
            let mut escape = false;
            let end = 1 + rest[1..].find(|c| {
                let end = c == '"' && !escape;
                escape = c == '\\' && !escape;
                end
            })?;
            out.push_str(&rest[..=end]);
            rest = &rest[end + 1..];
            if let Some(datatype) = rest.strip_prefix("^^") {
                out.push_str("^^");
                rest = datatype;
                iri(&mut rest, &mut out)?;
            }
        }
        let end = rest.find(' ')? + 1;
        out.push_str(&rest[..end]);
        rest = &rest[end..];
    }
    out.push('.');
    Some(out.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxigraph::model::BlankNode;

    fn iris() -> Vec<String> {
        let mut out: Vec<String> = (1..=0x20u8)
            .chain(*b"<>\"{}|^`\\")
            .map(|b| format!("http://x/a{}b", char::from(b)))
            .collect();
        out.extend(
            [
                "",
                "rel",
                "a> <b",
                "a> .",
                "> ",
                ">",
                "<",
                "\\u0020",
                "C:\\dir\\new",
                "http://x/é b",
                "http://x/\u{7f}",
            ]
            .map(String::from),
        );
        out
    }

    fn quads(iri: &str) -> Vec<Quad> {
        let bad = NamedNode::new_unchecked(iri);
        let good = NamedNode::new_unchecked("http://e/g");
        let typed = Literal::new_typed_literal("1 > 0 \" \\", bad.clone());
        let triple = Triple::new(bad.clone(), good.clone(), typed.clone());
        vec![
            Quad::new(
                bad.clone(),
                good.clone(),
                good.clone(),
                GraphName::DefaultGraph,
            ),
            Quad::new(good.clone(), bad.clone(), good.clone(), bad.clone()),
            Quad::new(good.clone(), good.clone(), bad.clone(), good.clone()),
            Quad::new(good.clone(), good.clone(), typed, bad.clone()),
            Quad::new(good.clone(), good, triple, bad),
        ]
    }

    #[test]
    fn every_iri_reads_back() {
        for iri in iris() {
            for quad in quads(&iri) {
                let mut text = String::new();
                write(&mut text, '+', &quad).unwrap();
                assert_eq!(text.matches('\n').count(), 1, "{text}");
                assert_eq!(read(&text.as_bytes()[2..]).as_ref(), Ok(&quad), "{text}");
            }
        }
    }

    /// The lines of versions that wrote the IRIs as they are.
    #[test]
    fn a_line_without_escapes_reads_where_there_is_no_doubt() {
        let mut read_back = 0;
        for iri in iris() {
            for quad in quads(&iri) {
                let line = format!("{quad} .\n");
                match read(line.as_bytes()) {
                    Ok(q) if q == quad => read_back += 1,
                    // The text of an escape, or of the end of the IRI.
                    Ok(q) => assert!(["\\u0020", "a> <b"].contains(&&*iri), "{line} {q}"),
                    Err(_) => assert!(iri.contains(['\n', '<', '>', '\\']), "{line}"),
                }
            }
        }
        assert!(read_back > 180, "{read_back}");
        for (iri, line) in [
            ("http://x/a b", "<http://x/a b> <http://e/g> \"2\" ."),
            ("http://x/a>b", "<http://x/a>b> <http://e/g> \"2\" ."),
            ("C:\\dir", "<C:\\dir> <http://e/g> \"2\" ."),
            ("rel", "<rel> <http://e/g> \"2\" ."),
            ("", "<> <http://e/g> \"2\" ."),
        ] {
            let quad = read(line.as_bytes()).unwrap();
            assert_eq!(quad.subject, NamedNode::new_unchecked(iri).into());
        }
    }

    #[test]
    fn a_damaged_line_is_an_error() {
        for line in [
            "",
            ".",
            "<http://e/s> <http://e/p> .",
            "<http://e/s> <http://e/p> <http://e/o>",
            "<http://e/s> <http://e/p> <http://e/o> . x",
            "<http://e/s> <http://e/p> <http://e/o> x .",
            "<http://e/s <http://e/p> <http://e/o> <http://e/g> .",
            "<http://e/s> <http://e/p> \"o .",
            "<http://e/s> <http://e/p> \"o\"^^<http://e/d .",
            "b> <http://e/p> <http://e/o> .",
        ] {
            assert!(
                read(line.as_bytes()).is_err(),
                "{line}: {:?}",
                read(line.as_bytes())
            );
        }
    }

    /// Not the text of a line: refused rather than read back as something else, or not at all.
    #[test]
    fn a_term_that_no_line_holds_is_refused() {
        let g = NamedNode::new_unchecked("http://e/g");
        let object = |o: Term| Quad::new(g.clone(), g.clone(), o, GraphName::DefaultGraph);
        let mut text = String::new();
        for o in [
            Literal::new_language_tagged_literal_unchecked("a", "en us").into(),
            Literal::new_language_tagged_literal_unchecked("a", "").into(),
            Term::from(BlankNode::new_unchecked("a b")),
            BlankNode::new_unchecked("").into(),
        ] {
            assert!(write(&mut text, '+', &object(o)).is_err());
        }
        assert_eq!(text, "");
        for o in [
            Literal::new_language_tagged_literal_unchecked("a", "abcdefghijkl-mnopqrstuvw").into(),
            Term::from(BlankNode::new_unchecked("a.b-c")),
            BlankNode::new_unchecked("é1").into(),
        ] {
            let quad = object(o);
            text.clear();
            write(&mut text, '-', &quad).unwrap();
            assert_eq!(read(&text.as_bytes()[2..]), Ok(quad));
        }
    }
}
