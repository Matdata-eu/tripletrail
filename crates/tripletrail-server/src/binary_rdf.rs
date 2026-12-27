//! RDF4J's binary RDF format (`application/x-binary-rdf`, `.brf`), which RDF4J's
//! `HTTPRepository` uploads statements in and asks for by default (#223), and GraphDB exports
//! (#2291): read in versions 1 and 2, written in version 2.
//!
//! The document is `BRDF`, a 32-bit version (2: then the name of the string charset), then
//! records: namespace declarations, comments, value declarations (an id and a value, referred
//! to later by id) and statements (subject, predicate, object, context), up to an end record.
//! Version 1 writes ids as 32-bit integers and strings as a 32-bit length in UTF-16 code units
//! followed by UTF-16BE; version 2 writes both lengths and ids as variable-length integers (7
//! bits a byte, low bits first) and strings in the declared charset (UTF-8).
//!
//! RDF4J's triples (RDF-star) are read and written as triple terms, in the object only. A base
//! direction, which RDF4J does not know, is written behind the language as in N-Quads
//! (`ar--rtl`).

use oxttl::written::{TooLong, Written};
use std::collections::HashMap;
use std::io::{Read, Write};
use tripletrail::oxigraph::model::{
    BaseDirection, BlankNode, GraphName, GraphNameRef, Literal, LiteralRef, NamedNode,
    NamedOrBlankNode, NamedOrBlankNodeRef, Quad, QuadRef, Term, TermRef, Triple,
};

pub const MEDIA_TYPE: &str = "application/x-binary-rdf";

const MAGIC: &[u8; 4] = b"BRDF";

const NAMESPACE_DECL: u8 = 0;
const STATEMENT: u8 = 1;
const COMMENT: u8 = 2;
const VALUE_DECL: u8 = 3;
const END_OF_DATA: u8 = 127;

const NULL_VALUE: u8 = 0;
const URI_VALUE: u8 = 1;
const BNODE_VALUE: u8 = 2;
const PLAIN_LITERAL_VALUE: u8 = 3;
const LANG_LITERAL_VALUE: u8 = 4;
const DATATYPE_LITERAL_VALUE: u8 = 5;
const VALUE_REF: u8 = 6;
const TRIPLE_VALUE: u8 = 7;

/// How deeply triple terms may nest.
const MAX_DEPTH: usize = 64;

/// A value, and how deeply triple terms nest in it; `None` for no value.
type Value = Option<(Term, usize)>;

/// The statements of a binary RDF document, read one by one. After an error it ends.
pub struct Statements<R> {
    input: R,
    /// The version, once the header was read.
    version: Option<u32>,
    declared: HashMap<usize, Value>,
    /// What the values take that the document gives once and refers to.
    written: Written,
    done: bool,
}

/// The statements of a document in memory.
pub fn parse(data: &[u8]) -> Statements<&[u8]> {
    Statements::new(data, Written::new(data.len()))
}

/// The statements of a file, buffered by the caller. What they refer to has no limit: they need
/// not be held.
pub fn read<R: Read>(input: R) -> Statements<R> {
    let written = Written::new(0);
    written.from_reader();
    Statements::new(input, written)
}

impl<R: Read> Iterator for Statements<R> {
    type Item = Result<Quad, String>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let next = self.statement().transpose();
        self.done = !matches!(next, Some(Ok(_)));
        next
    }
}

impl<R: Read> Statements<R> {
    fn new(input: R, written: Written) -> Self {
        Self {
            input,
            version: None,
            declared: HashMap::new(),
            written,
            done: false,
        }
    }

    fn header(&mut self) -> Result<(), String> {
        let mut magic = [0; 4];
        if self.input.read_exact(&mut magic).is_err() || &magic != MAGIC {
            return Err("Not a binary RDF document".to_owned());
        }
        let version = self.u32()?;
        self.version = Some(version);
        match version {
            1 => Ok(()),
            2 => {
                let charset = self.string()?;
                if charset.eq_ignore_ascii_case("UTF-8") {
                    Ok(())
                } else {
                    Err(format!("Unsupported binary RDF charset {charset}"))
                }
            }
            v => Err(format!("Unsupported binary RDF version {v}")),
        }
    }

    /// The next statement; `None` at the end record.
    fn statement(&mut self) -> Result<Option<Quad>, String> {
        if self.version.is_none() {
            self.header()?;
        }
        loop {
            match self.byte()? {
                END_OF_DATA => return Ok(None),
                NAMESPACE_DECL => {
                    self.string()?;
                    self.string()?;
                }
                COMMENT => {
                    self.string()?;
                }
                VALUE_DECL => {
                    let id = self.id()?;
                    let value = self.value(0)?;
                    self.declared.insert(id, value);
                }
                STATEMENT => {
                    let subject = node(self.value(0)?)?;
                    let predicate = predicate(self.value(0)?)?;
                    let (object, _) = self.value(0)?.ok_or("A statement without an object")?;
                    let graph = match self.value(0)? {
                        None => GraphName::DefaultGraph,
                        Some((Term::NamedNode(n), _)) => GraphName::NamedNode(n),
                        Some((Term::BlankNode(b), _)) => GraphName::BlankNode(b),
                        Some((other, _)) => return Err(format!("Invalid context {other}")),
                    };
                    return Ok(Some(Quad::new(subject, predicate, object, graph)));
                }
                other => return Err(format!("Invalid binary RDF record type {other}")),
            }
        }
    }

    fn exact<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut bytes = [0; N];
        self.input.read_exact(&mut bytes).map_err(cut)?;
        Ok(bytes)
    }

    /// The next `n` bytes. The length is the document's word: only what comes is held.
    fn take(&mut self, n: usize) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        self.input
            .by_ref()
            .take(n as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() < n {
            return Err(CUT.to_owned());
        }
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8, String> {
        Ok(self.exact::<1>()?[0])
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.exact()?))
    }

    fn var_int(&mut self) -> Result<usize, String> {
        let mut value: usize = 0;
        for shift in (0..35).step_by(7) {
            let b = self.byte()?;
            value |= usize::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("Variable-length integer too long".to_owned())
    }

    fn id(&mut self) -> Result<usize, String> {
        if self.version == Some(1) {
            Ok(self.u32()? as usize)
        } else {
            self.var_int()
        }
    }

    fn string(&mut self) -> Result<String, String> {
        if self.version == Some(1) {
            let units = self.u32()? as usize;
            let bytes = self.take(units.checked_mul(2).ok_or("String too long")?)?;
            let utf16: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&utf16).map_err(|e| e.to_string())
        } else {
            let len = self.var_int()?;
            String::from_utf8(self.take(len)?).map_err(|e| e.to_string())
        }
    }

    fn iri(&mut self) -> Result<NamedNode, String> {
        let s = self.string()?;
        NamedNode::new(&s).map_err(|e| format!("Invalid IRI {s}: {e}"))
    }

    /// A value, inside `depth` triple terms.
    fn value(&mut self, depth: usize) -> Result<Value, String> {
        let term = match self.byte()? {
            NULL_VALUE => return Ok(None),
            VALUE_REF => {
                let id = self.id()?;
                let value = self
                    .declared
                    .get(&id)
                    .ok_or_else(|| format!("Undeclared value {id}"))?;
                if let Some((term, _)) = value {
                    count(&self.written, term);
                    if self.written.too_much() {
                        return Err(TooLong.to_string());
                    }
                }
                return Ok(value.clone());
            }
            URI_VALUE => self.iri()?.into(),
            BNODE_VALUE => {
                let id = self.string()?;
                BlankNode::new(&id)
                    .unwrap_or_else(|_| {
                        let hex: String = id.bytes().map(|b| format!("{b:02x}")).collect();
                        BlankNode::new_unchecked(format!("x{hex}"))
                    })
                    .into()
            }
            PLAIN_LITERAL_VALUE => Literal::new_simple_literal(self.string()?).into(),
            LANG_LITERAL_VALUE => {
                let value = self.string()?;
                in_language(value, &self.string()?).into()
            }
            DATATYPE_LITERAL_VALUE => {
                let value = self.string()?;
                Literal::new_typed_literal(value, self.iri()?).into()
            }
            TRIPLE_VALUE => {
                let too_deep = || format!("Triple terms nest more than {MAX_DEPTH} deep");
                if depth >= MAX_DEPTH {
                    return Err(too_deep());
                }
                let subject = node(self.value(depth + 1)?)?;
                let predicate = predicate(self.value(depth + 1)?)?;
                let (object, inside) = self
                    .value(depth + 1)?
                    .ok_or("A triple term without an object")?;
                if inside >= MAX_DEPTH {
                    return Err(too_deep());
                }
                let triple = Triple::new(subject, predicate, object);
                return Ok(Some((triple.into(), inside + 1)));
            }
            other => return Err(format!("Unknown binary RDF value type {other}")),
        };
        Ok(Some((term, 0)))
    }
}

const CUT: &str = "Truncated binary RDF document";

fn cut(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::UnexpectedEof {
        CUT.to_owned()
    } else {
        e.to_string()
    }
}

fn node(value: Value) -> Result<NamedOrBlankNode, String> {
    match value {
        Some((Term::NamedNode(n), _)) => Ok(n.into()),
        Some((Term::BlankNode(b), _)) => Ok(b.into()),
        Some((Term::Triple(_), _)) => Err(
            "A triple as a subject (RDF-star) is not supported: RDF 1.2 has triple terms as \
             objects only"
                .to_owned(),
        ),
        Some((other, _)) => Err(format!("Invalid subject {other}")),
        None => Err("A statement without a subject".to_owned()),
    }
}

fn predicate(value: Value) -> Result<NamedNode, String> {
    match value {
        Some((Term::NamedNode(n), _)) => Ok(n),
        Some((other, _)) => Err(format!("Invalid predicate {other}")),
        None => Err("A statement without a predicate".to_owned()),
    }
}

/// Counts a term that the document gave before. Its text too: a literal's is in the document
/// once, like a name.
fn count(written: &Written, term: &Term) {
    written.term(term);
    let mut term = term;
    while let Term::Triple(t) = term {
        term = &t.object;
    }
    if let Term::Literal(l) = term {
        written.name(l.value());
    }
}

fn in_language(value: String, tag: &str) -> Literal {
    let directed = tag.rsplit_once("--").and_then(|(language, direction)| {
        let direction = match direction {
            "ltr" => BaseDirection::Ltr,
            "rtl" => BaseDirection::Rtl,
            _ => return None,
        };
        Literal::new_directional_language_tagged_literal(value.clone(), language, direction).ok()
    });
    // RDF4J keeps a malformed tag (`en_us`) as it was given, and so does TripleTrail.
    directed.unwrap_or_else(|| {
        Literal::new_language_tagged_literal(value.clone(), tag).unwrap_or_else(|_| {
            Literal::new_language_tagged_literal_unchecked(value, tag.to_ascii_lowercase())
        })
    })
}

/// The names a [`Writer`] keeps to refer to, and their bytes together.
const MAX_NAMES: usize = 8192;
const MAX_NAME_BYTES: usize = 1 << 20;

/// Writes statements as they come. The names that come back (predicates, graphs, classes, and the
/// subject of the statements in a row) are declared, and then referred to.
pub struct Writer<W> {
    out: W,
    /// The bytes of the record being made.
    row: Vec<u8>,
    /// Ids from 1; 0 is the subject's.
    names: HashMap<String, usize>,
    name_bytes: usize,
    /// The subject of the statement before, and whether it is declared.
    subject: Option<(NamedOrBlankNode, bool)>,
}

impl<W: Write> Writer<W> {
    pub fn new(out: W) -> Self {
        let mut row = MAGIC.to_vec();
        row.extend_from_slice(&2_u32.to_be_bytes());
        string(&mut row, "UTF-8");
        Self {
            out,
            row,
            names: HashMap::new(),
            name_bytes: 0,
            subject: None,
        }
    }

    pub fn write(&mut self, q: QuadRef<'_>) -> std::io::Result<()> {
        self.declare(q.predicate.as_str());
        if let GraphNameRef::NamedNode(g) = q.graph_name {
            self.declare(g.as_str());
        }
        if let (TermRef::NamedNode(class), true) = (
            q.object,
            q.predicate == tripletrail::oxigraph::model::vocab::rdf::TYPE,
        ) {
            self.declare(class.as_str());
        }
        let again = match &mut self.subject {
            Some((subject, declared)) if subject.as_ref() == q.subject => {
                if !*declared {
                    *declared = true;
                    self.row.extend_from_slice(&[VALUE_DECL, 0]);
                    node_value(&mut self.row, &self.names, q.subject);
                }
                true
            }
            before => {
                *before = Some((q.subject.into_owned(), false));
                false
            }
        };
        self.row.push(STATEMENT);
        if again {
            self.row.extend_from_slice(&[VALUE_REF, 0]);
        } else {
            node_value(&mut self.row, &self.names, q.subject);
        }
        name_value(&mut self.row, &self.names, q.predicate.as_str());
        value(&mut self.row, &self.names, q.object);
        match q.graph_name {
            GraphNameRef::DefaultGraph => self.row.push(NULL_VALUE),
            GraphNameRef::NamedNode(n) => name_value(&mut self.row, &self.names, n.as_str()),
            GraphNameRef::BlankNode(b) => node_value(&mut self.row, &self.names, b.into()),
        }
        self.out.write_all(&self.row)?;
        self.row.clear();
        Ok(())
    }

    fn declare(&mut self, name: &str) {
        if self.names.len() >= MAX_NAMES
            || self.name_bytes + name.len() > MAX_NAME_BYTES
            || self.names.contains_key(name)
        {
            return;
        }
        let id = self.names.len() + 1;
        self.row.push(VALUE_DECL);
        var_int(&mut self.row, id);
        self.row.push(URI_VALUE);
        string(&mut self.row, name);
        self.name_bytes += name.len();
        self.names.insert(name.to_owned(), id);
    }

    pub fn finish(mut self) -> std::io::Result<W> {
        self.row.push(END_OF_DATA);
        self.out.write_all(&self.row)?;
        Ok(self.out)
    }
}

fn var_int(out: &mut Vec<u8>, mut n: usize) {
    while n > 0x7f {
        out.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn string(out: &mut Vec<u8>, s: &str) {
    var_int(out, s.len());
    out.extend_from_slice(s.as_bytes());
}

fn name_value(out: &mut Vec<u8>, names: &HashMap<String, usize>, name: &str) {
    if let Some(id) = names.get(name) {
        out.push(VALUE_REF);
        var_int(out, *id);
    } else {
        out.push(URI_VALUE);
        string(out, name);
    }
}

fn node_value(out: &mut Vec<u8>, names: &HashMap<String, usize>, node: NamedOrBlankNodeRef<'_>) {
    match node {
        NamedOrBlankNodeRef::NamedNode(n) => name_value(out, names, n.as_str()),
        NamedOrBlankNodeRef::BlankNode(b) => {
            out.push(BNODE_VALUE);
            string(out, b.as_str());
        }
    }
}

fn value(out: &mut Vec<u8>, names: &HashMap<String, usize>, term: TermRef<'_>) {
    match term {
        TermRef::NamedNode(n) => node_value(out, names, n.into()),
        TermRef::BlankNode(b) => node_value(out, names, b.into()),
        TermRef::Literal(l) => literal_value(out, l),
        TermRef::Triple(t) => {
            out.push(TRIPLE_VALUE);
            node_value(out, names, t.subject.as_ref());
            name_value(out, names, t.predicate.as_str());
            value(out, names, t.object.as_ref());
        }
    }
}

fn literal_value(out: &mut Vec<u8>, l: LiteralRef<'_>) {
    if let Some(language) = l.language() {
        out.push(LANG_LITERAL_VALUE);
        string(out, l.value());
        match l.direction() {
            Some(d) => string(out, &format!("{language}--{d}")),
            None => string(out, language),
        }
    } else if l.datatype() == tripletrail::oxigraph::model::vocab::xsd::STRING {
        out.push(PLAIN_LITERAL_VALUE);
        string(out, l.value());
    } else {
        out.push(DATATYPE_LITERAL_VALUE);
        string(out, l.value());
        string(out, l.datatype().as_str());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(d: &[u8]) -> Result<Vec<Quad>, String> {
        parse(d).collect()
    }

    fn v2_string(out: &mut Vec<u8>, s: &str) {
        let mut n = s.len();
        while n > 127 {
            out.push((n & 0x7f) as u8 | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
        out.extend_from_slice(s.as_bytes());
    }

    #[test]
    fn reads_versions_one_and_two() {
        // Version 2: a declared value referred to twice, a language literal, a context.
        let mut d = b"BRDF".to_vec();
        d.extend_from_slice(&2u32.to_be_bytes());
        v2_string(&mut d, "UTF-8");
        d.push(NAMESPACE_DECL);
        v2_string(&mut d, "ex");
        v2_string(&mut d, "urn:ex:");
        d.extend_from_slice(&[VALUE_DECL, 200, 1, URI_VALUE]); // id 200, varint
        v2_string(&mut d, "urn:ex:s");
        d.extend_from_slice(&[STATEMENT, VALUE_REF, 200, 1, URI_VALUE]);
        v2_string(&mut d, "urn:ex:p");
        d.push(LANG_LITERAL_VALUE);
        v2_string(&mut d, &"é".repeat(100));
        v2_string(&mut d, "nl");
        d.push(URI_VALUE);
        v2_string(&mut d, "urn:ex:g");
        d.extend_from_slice(&[STATEMENT, VALUE_REF, 200, 1, URI_VALUE]);
        v2_string(&mut d, "urn:ex:p");
        d.push(BNODE_VALUE);
        v2_string(&mut d, "node-1");
        d.extend_from_slice(&[NULL_VALUE, END_OF_DATA]);
        let quads = all(&d).unwrap();
        assert_eq!(quads.len(), 2);
        assert_eq!(quads[0].subject.to_string(), "<urn:ex:s>");
        assert_eq!(
            quads[0].object.to_string(),
            format!("\"{}\"@nl", "é".repeat(100))
        );
        assert_eq!(quads[0].graph_name.to_string(), "<urn:ex:g>");
        assert_eq!(quads[1].graph_name, GraphName::DefaultGraph);

        // Version 1: 32-bit ids, UTF-16 strings.
        let s1 = |out: &mut Vec<u8>, s: &str| {
            let units: Vec<u16> = s.encode_utf16().collect();
            out.extend_from_slice(&(units.len() as u32).to_be_bytes());
            for u in units {
                out.extend_from_slice(&u.to_be_bytes());
            }
        };
        let mut d = b"BRDF".to_vec();
        d.extend_from_slice(&1u32.to_be_bytes());
        d.extend_from_slice(&[STATEMENT, URI_VALUE]);
        s1(&mut d, "urn:ex:s");
        d.push(URI_VALUE);
        s1(&mut d, "urn:ex:p");
        d.push(DATATYPE_LITERAL_VALUE);
        s1(&mut d, "42");
        s1(&mut d, "http://www.w3.org/2001/XMLSchema#integer");
        d.extend_from_slice(&[NULL_VALUE, END_OF_DATA]);
        let quads = all(&d).unwrap();
        assert_eq!(
            quads[0].object.to_string(),
            "\"42\"^^<http://www.w3.org/2001/XMLSchema#integer>"
        );

        assert!(all(b"BRDF\0\0\0\x02").is_err());
        assert!(all(b"nope").is_err());
    }

    fn start() -> Vec<u8> {
        let mut d = MAGIC.to_vec();
        d.extend_from_slice(&2u32.to_be_bytes());
        v2_string(&mut d, "UTF-8");
        d
    }

    const NQUADS: &str = "\
        <urn:s> <urn:p> \"é\" .\n\
        <urn:s> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <urn:C> <urn:g> .\n\
        <urn:s> <urn:p> \"4\"^^<http://www.w3.org/2001/XMLSchema#integer> <urn:g> .\n\
        _:b <urn:p> \"hallo\"@nl-be _:g .\n\
        <urn:g> <urn:p> \"shalom\"@he--rtl .\n\
        <urn:s> <urn:says> <<( <urn:s> <urn:p> <<( _:b <urn:p> 1 )>> )>> <urn:g> .\n";

    #[test]
    fn what_is_written_is_read_back() {
        let quads: Vec<Quad> = tripletrail::oxigraph::io::RdfParser::from_format(
            tripletrail::oxigraph::io::RdfFormat::NQuads,
        )
        .for_slice(NQUADS.replace(" 1 )", " \"1\" )").as_bytes())
        .collect::<Result<_, _>>()
        .unwrap();
        let mut w = Writer::new(Vec::new());
        for q in &quads {
            w.write(q.as_ref()).unwrap();
        }
        let bytes = w.finish().unwrap();
        assert_eq!(all(&bytes).unwrap(), quads);
        // Cut anywhere, it is an error, and never a shorter document.
        for n in 0..bytes.len() {
            assert!(all(&bytes[..n]).is_err(), "{n}");
        }
        assert_eq!(all(&Writer::new(Vec::new()).finish().unwrap()), Ok(vec![]));
        // A name that comes back is in the document once.
        let mut w = Writer::new(Vec::new());
        for i in 0..100 {
            let q = Quad::new(
                NamedNode::new_unchecked("urn:the-subject"),
                NamedNode::new_unchecked("urn:the-predicate"),
                Literal::new_simple_literal(i.to_string()),
                NamedNode::new_unchecked("urn:the-graph"),
            );
            w.write(q.as_ref()).unwrap();
        }
        let bytes = w.finish().unwrap();
        assert!(bytes.len() < 1200, "{}", bytes.len());
        assert_eq!(all(&bytes).unwrap().len(), 100);
    }

    #[test]
    fn the_limits_of_the_other_formats_hold() {
        let mut d = start();
        d.extend_from_slice(&[VALUE_DECL, 0xff, 0xff, 0xff, 0xff, 0x07, NULL_VALUE]);
        d.push(END_OF_DATA);
        assert_eq!(all(&d), Ok(vec![]));
        let mut d = start();
        d.extend_from_slice(&[COMMENT, 0xff, 0xff, 0xff, 0xff, 0x07]);
        assert_eq!(all(&d), Err(CUT.to_owned()));

        let mut d = start();
        d.extend_from_slice(&[VALUE_DECL, 1, URI_VALUE]);
        v2_string(&mut d, "urn:a");
        d.extend_from_slice(&[VALUE_DECL, 2, PLAIN_LITERAL_VALUE]);
        v2_string(&mut d, &"x".repeat(1 << 20));
        for _ in 0..1000 {
            d.extend_from_slice(&[
                STATEMENT, VALUE_REF, 1, VALUE_REF, 1, VALUE_REF, 2, NULL_VALUE,
            ]);
        }
        d.push(END_OF_DATA);
        assert_eq!(all(&d), Err(TooLong.to_string()));
        // From a file, where the statements are not held, it is read.
        assert_eq!(read(d.as_slice()).filter(Result::is_ok).count(), 1000);
    }

    #[test]
    fn triple_terms_nest_to_a_limit() {
        // In one another, and through what was declared before.
        let nested = |n: usize| {
            let mut d = start();
            d.extend_from_slice(&[VALUE_DECL, 1, URI_VALUE]);
            v2_string(&mut d, "urn:a");
            d.extend_from_slice(&[STATEMENT, VALUE_REF, 1, VALUE_REF, 1]);
            for _ in 0..n {
                d.extend_from_slice(&[TRIPLE_VALUE, VALUE_REF, 1, VALUE_REF, 1]);
            }
            d.extend_from_slice(&[VALUE_REF, 1, NULL_VALUE, END_OF_DATA]);
            d
        };
        let referred = |n: usize| {
            let mut d = start();
            d.extend_from_slice(&[VALUE_DECL, 1, URI_VALUE]);
            v2_string(&mut d, "urn:a");
            d.extend_from_slice(&[VALUE_DECL, 2, VALUE_REF, 1]);
            for _ in 0..n {
                d.extend_from_slice(&[VALUE_DECL, 2, TRIPLE_VALUE]);
                d.extend_from_slice(&[VALUE_REF, 1, VALUE_REF, 1, VALUE_REF, 2]);
            }
            d.extend_from_slice(&[STATEMENT, VALUE_REF, 1, VALUE_REF, 1, VALUE_REF, 2]);
            d.extend_from_slice(&[NULL_VALUE, END_OF_DATA]);
            d
        };
        for of in [&nested as &dyn Fn(usize) -> Vec<u8>, &referred] {
            assert_eq!(all(&of(MAX_DEPTH)).unwrap().len(), 1);
            for n in [MAX_DEPTH + 1, 500_000] {
                let e = all(&of(n)).unwrap_err();
                assert!(e.contains("nest more than 64 deep"), "{e}");
            }
        }
        // RDF4J's triple as a subject.
        let mut d = start();
        d.extend_from_slice(&[STATEMENT, TRIPLE_VALUE]);
        for _ in 0..3 {
            d.push(URI_VALUE);
            v2_string(&mut d, "urn:a");
        }
        assert!(all(&d).unwrap_err().contains("RDF-star"));
    }
}
