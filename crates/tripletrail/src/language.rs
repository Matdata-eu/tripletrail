//! Language tags in answers (#2073): `en-GB` and `zh-Hant-TW`, the case RFC 5646 recommends and
//! Jena gives. The dictionary, the log and `Literal::language` keep the tag in lower case, so
//! that `"a"@en-GB` and `"a"@en-gb` are one term; what is written, and `LANG`, has this form.
//!
//! The vendored writers (Turtle and its family, RDF/XML, the SPARQL results) do it themselves.
//! JSON-LD's is not vendored, so whatever may write JSON-LD goes through [`WriteFormatted`].

use oxigraph::io::WriterQuadSerializer;
use oxigraph::model::{QuadRef, TripleRef};
use std::io::{Result, Write};

pub use oxttl::language::{format_language_tag, format_literal, format_term};

/// Writes triples and quads with their language tags formatted, whatever the format.
pub trait WriteFormatted {
    fn write_triple<'a>(&mut self, t: impl Into<TripleRef<'a>>) -> Result<()>;
    fn write_quad<'a>(&mut self, q: impl Into<QuadRef<'a>>) -> Result<()>;
}

impl<W: Write> WriteFormatted for WriterQuadSerializer<W> {
    fn write_triple<'a>(&mut self, t: impl Into<TripleRef<'a>>) -> Result<()> {
        let t = t.into();
        match format_term(t.object) {
            Some(object) => {
                self.serialize_triple(TripleRef::new(t.subject, t.predicate, object.as_ref()))
            }
            None => self.serialize_triple(t),
        }
    }

    fn write_quad<'a>(&mut self, q: impl Into<QuadRef<'a>>) -> Result<()> {
        let q = q.into();
        match format_term(q.object) {
            Some(object) => self.serialize_quad(QuadRef::new(
                q.subject,
                q.predicate,
                object.as_ref(),
                q.graph_name,
            )),
            None => self.serialize_quad(q),
        }
    }
}
