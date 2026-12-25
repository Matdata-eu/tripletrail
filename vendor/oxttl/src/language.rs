// tripletrail: this file is not in upstream's oxttl (#2073).
//! Language tags as they are written: stored tags are in lower case, and what leaves the engine
//! has them as RFC 5646 recommends (section 2.1.1), as Jena does: `en-GB`, `zh-Hant-TW`.

#[cfg(feature = "rdf-12")]
use oxrdf::Triple;
use oxrdf::{Literal, LiteralRef, Term, TermRef};
use std::borrow::Cow;

/// The tag in the case RFC 5646 recommends: lower case, but after the first subtag those of two
/// letters in upper case and those of four in title case, until a subtag of one character.
pub fn format_language_tag(tag: &str) -> Cow<'_, str> {
    if !tag.contains('-') && !tag.bytes().any(|b| b.is_ascii_uppercase()) {
        return Cow::Borrowed(tag);
    }
    let mut out = String::with_capacity(tag.len());
    let mut extension = false;
    for (i, subtag) in tag.split('-').enumerate() {
        if i > 0 {
            out.push('-');
        }
        let start = out.len();
        out.push_str(subtag);
        out[start..].make_ascii_lowercase();
        if i > 0 && !extension {
            match subtag.len() {
                2 => out[start..].make_ascii_uppercase(),
                4 => out[start..=start].make_ascii_uppercase(),
                _ => (),
            }
        }
        extension |= subtag.len() == 1;
    }
    Cow::Owned(out)
}

/// The literal with its language tag as [`format_language_tag`] gives it; `None` when it is that
/// already. Only to be written: it does not equal the literal of the data.
pub fn format_literal(literal: LiteralRef<'_>) -> Option<Literal> {
    let language = literal.language()?;
    let formatted = format_language_tag(language);
    if formatted == language {
        return None;
    }
    #[cfg(feature = "rdf-12")]
    if let Some(direction) = literal.direction() {
        return Some(Literal::new_directional_language_tagged_literal_unchecked(
            literal.value(),
            formatted,
            direction,
        ));
    }
    Some(Literal::new_language_tagged_literal_unchecked(
        literal.value(),
        formatted,
    ))
}

/// [`format_literal`] of a term, also inside a triple term.
pub fn format_term(term: TermRef<'_>) -> Option<Term> {
    match term {
        TermRef::Literal(literal) => format_literal(literal).map(Into::into),
        #[cfg(feature = "rdf-12")]
        TermRef::Triple(triple) => {
            let object = format_term(triple.object.as_ref())?;
            Some(Triple::new(triple.subject.clone(), triple.predicate.clone(), object).into())
        }
        TermRef::NamedNode(_) | TermRef::BlankNode(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_get_the_case_of_rfc_5646() {
        for tag in [
            "en",
            "en-GB",
            "zh-Hant-TW",
            "de-CH-1996",
            "en-CA-x-ca",
            "sgn-BE-FR",
            "i-klingon",
            "x-ab-abcd",
            "es-419",
            "sl-rozaj",
            "de-1996",
        ] {
            assert_eq!(format_language_tag(&tag.to_ascii_lowercase()), tag);
            assert_eq!(format_language_tag(&tag.to_ascii_uppercase()), tag);
        }
        assert!(matches!(format_language_tag("en"), Cow::Borrowed("en")));
    }
}
