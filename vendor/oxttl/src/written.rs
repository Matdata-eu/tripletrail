//! tripletrail: what the names of a document take once they are written out in full.
//!
//! A prefix or a base address is in a document once, and in each term made from it again: a long
//! one makes a small document very large in memory. The parsers count the long names they write
//! out here, and end with an error past [`Written::limit`]. The module is public: the other
//! vendored parsers and TripleTrail's own readers count with it.
//!
//! The limit is for a text that is in memory as a whole. A document read from a reader is parsed
//! piece by piece, and the terms made so far need not be held: it has no limit, unless the parser
//! is made in [`limited`].

use oxrdf::{GraphName, Literal, NamedOrBlankNode, Quad, Term, Triple};
use std::cell::Cell;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Shorter names are not counted: what a term takes besides its text is as much.
const LONG: usize = 256;

/// What the long names may take in any document.
const ALWAYS: u64 = 32 * 1024 * 1024;

/// How many times the length of the document they may take on top.
const TIMES: u64 = 16;

thread_local! {
    static LIMITED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f`, in which the parsers this thread makes keep to the limit for readers too: for
/// documents that someone else gave.
pub fn limited<T>(f: impl FnOnce() -> T) -> T {
    struct Before(bool);
    impl Drop for Before {
        fn drop(&mut self) {
            LIMITED.set(self.0);
        }
    }
    let _before = Before(LIMITED.replace(true));
    f()
}

/// The bytes of the long names written out so far, and those of the document they come from.
#[derive(Debug, Default)]
pub struct Written {
    names: AtomicU64,
    read: AtomicU64,
    /// The document has no limit.
    unlimited: AtomicBool,
}

// Only one thread counts at a time, so that adding does not need an atomic operation.
impl Written {
    /// Counts from nothing, for a document of which `read` bytes are read.
    pub fn new(read: usize) -> Self {
        let written = Self::default();
        written.set_read(read as u64);
        written
    }

    /// The document comes from a reader: it has no limit, but in [`limited`].
    pub fn from_reader(&self) {
        self.unlimited.store(!LIMITED.get(), Ordering::Relaxed);
    }

    /// Says how many bytes of the document are read by now.
    #[inline]
    pub fn set_read(&self, bytes: u64) {
        self.read.store(bytes, Ordering::Relaxed);
    }

    /// Counts a name, or another text that a document may give once for many terms.
    #[inline]
    pub fn name(&self, name: &str) {
        if name.len() > LONG {
            self.bytes(name.len());
        }
    }

    /// Counts bytes.
    pub fn bytes(&self, bytes: usize) {
        let names = self.names.load(Ordering::Relaxed);
        self.names
            .store(names.saturating_add(bytes as u64), Ordering::Relaxed);
    }

    /// Counts the names of a quad. The value of a literal is not one.
    pub fn quad(&self, quad: &Quad) {
        self.node(&quad.subject);
        self.name(quad.predicate.as_str());
        self.term(&quad.object);
        match &quad.graph_name {
            GraphName::NamedNode(node) => self.name(node.as_str()),
            GraphName::BlankNode(node) => self.name(node.as_str()),
            GraphName::DefaultGraph => (),
        }
    }

    pub fn node(&self, node: &NamedOrBlankNode) {
        self.name(match node {
            NamedOrBlankNode::NamedNode(node) => node.as_str(),
            NamedOrBlankNode::BlankNode(node) => node.as_str(),
        });
    }

    pub fn term(&self, term: &Term) {
        match term {
            Term::NamedNode(node) => self.name(node.as_str()),
            Term::BlankNode(node) => self.name(node.as_str()),
            Term::Literal(literal) => self.literal(literal),
            #[cfg(feature = "rdf-12")]
            Term::Triple(triple) => self.triple(triple),
        }
    }

    fn literal(&self, literal: &Literal) {
        self.name(literal.datatype().as_str());
        if let Some(language) = literal.language() {
            self.name(language);
        }
    }

    pub fn triple(&self, triple: &Triple) {
        self.node(&triple.subject);
        self.name(triple.predicate.as_str());
        self.term(&triple.object);
    }

    /// What the long names of the document may take.
    pub fn limit(&self) -> u64 {
        self.read
            .load(Ordering::Relaxed)
            .saturating_mul(TIMES)
            .saturating_add(ALWAYS)
    }

    /// Whether they take more than that: the parse should end with [`TooLong`].
    #[inline]
    pub fn too_much(&self) -> bool {
        let names = self.names.load(Ordering::Relaxed);
        names > ALWAYS && names > self.limit() && !self.unlimited.load(Ordering::Relaxed)
    }
}

/// The error of a document whose names take too much.
#[derive(Debug, Clone, Copy)]
pub struct TooLong;

impl fmt::Display for TooLong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Names of more than {LONG} bytes take more than the limit once they are written out in \
             full: {} MiB and {TIMES} times the length of the text. Use a shorter prefix, base \
             address or name",
            ALWAYS / 1024 / 1024
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_long_names_count_and_a_longer_text_may_have_more() {
        let written = Written::new(0);
        for _ in 0..1_000_000 {
            written.name("http://example.com/a");
        }
        let long = "a".repeat(1024 * 1024);
        for _ in 0..32 {
            written.name(&long);
        }
        assert!(!written.too_much());
        written.name(&long);
        assert!(written.too_much());
        written.set_read(1024 * 1024);
        assert!(!written.too_much());
    }

    #[test]
    fn a_reader_has_the_limit_only_when_asked() {
        let written = Written::new(0);
        written.bytes(33 * 1024 * 1024);
        assert!(written.too_much());
        written.from_reader();
        assert!(!written.too_much());
        limited(|| written.from_reader());
        assert!(written.too_much());
        written.from_reader();
        assert!(!written.too_much());
    }
}
