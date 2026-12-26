//! The memory of the rows that a built-in service collects from its sub-selects, counted
//! against the query's limit (enterprise #279).

use oxigraph::model::{NamedOrBlankNode, Term, Triple};
use oxigraph::sparql::CancellationToken;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tripletrail_routing::cancel;

/// The rows of a sub-select take more memory than the query may use.
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error(
    "the rows of the sub-select need more memory than its limit of {0} bytes (the query memory): \
     select fewer rows or columns"
)]
pub struct TooManyRows(usize);

/// Why [`within_limits`] ended its work early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The query was cancelled: a timeout, or a client that left.
    Cancelled,
    /// What it made takes more than this many bytes.
    Memory(usize),
}

/// The most memory, in bytes, that what one request makes may take: the lower of the query's
/// own limit and the process's, or the default of the id joins with neither.
pub fn memory_limit(token: Option<&CancellationToken>) -> usize {
    let query = token
        .map(CancellationToken::memory_limit)
        .filter(|&bytes| bytes > 0);
    match (query, tripletrail_store::memory_limit()) {
        (Some(query), Some(process)) => query.min(process),
        (Some(limit), None) | (None, Some(limit)) => limit,
        (None, None) => tripletrail_store::join_memory(),
    }
}

/// Runs work outside the query engine, such as an algorithm or a parser, within the limits of
/// the query with this token: [`cancel::stopped`] says so in `f` once the query is cancelled, or
/// once `f` holds ([`cancel::hold`]) more than [`memory_limit`]. What a stopped `f` made is
/// incomplete, so it is dropped.
pub fn within_limits<T>(
    token: Option<&CancellationToken>,
    f: impl FnOnce() -> T,
) -> Result<T, Ended> {
    let query = token.cloned();
    let cancelled = move || query.as_ref().is_some_and(CancellationToken::is_cancelled);
    if cancelled() {
        return Err(Ended::Cancelled);
    }
    let limit = memory_limit(token);
    let budget = cancel::Budget::new(limit);
    let control =
        cancel::Control::new(Arc::new(cancelled.clone())).with_budget(Arc::clone(&budget));
    // The geometry functions leave their loops at once when they stop.
    let ran = tripletrail_geo::limited(control, f);
    if budget.is_over() {
        return Err(Ended::Memory(limit));
    }
    if cancelled() {
        return Err(Ended::Cancelled);
    }
    ran.ok_or(Ended::Cancelled)
}

/// Counts the rows that one call of a service collects, also from several threads.
pub struct HeldRows {
    /// 0 for none.
    limit: usize,
    bytes: AtomicUsize,
}

impl HeldRows {
    /// For a query with this token. Only a limit that was set counts, the lower of the query's
    /// and the process's: without one, a large network or window goes on to work.
    pub fn new(token: Option<&CancellationToken>) -> Self {
        let query = token
            .map(CancellationToken::memory_limit)
            .filter(|&bytes| bytes > 0);
        let limit = query.into_iter().chain(tripletrail_store::memory_limit());
        Self {
            limit: limit.min().unwrap_or(0),
            bytes: AtomicUsize::new(0),
        }
    }

    /// The bytes counted so far; 0 without a limit.
    pub fn bytes(&self) -> usize {
        self.bytes.load(Ordering::Relaxed)
    }

    /// Counts one more row of these values, `extra` bytes besides them.
    pub fn add<'a>(
        &self,
        values: impl IntoIterator<Item = Option<&'a Term>>,
        extra: usize,
    ) -> Result<(), TooManyRows> {
        if self.limit == 0 {
            return Ok(());
        }
        self.add_bytes(row_bytes(values) + extra)
    }

    /// Counts `bytes` more.
    pub fn add_bytes(&self, bytes: usize) -> Result<(), TooManyRows> {
        if self.limit > 0 && self.bytes.fetch_add(bytes, Ordering::Relaxed) + bytes > self.limit {
            return Err(TooManyRows(self.limit));
        }
        Ok(())
    }

    /// The limit in bytes, 0 for none.
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Counts `bytes` fewer, once they are let go.
    pub fn release(&self, bytes: usize) {
        if self.limit > 0 {
            self.bytes.fetch_sub(bytes, Ordering::Relaxed);
        }
    }

    /// Counts one more row, held as a list of its values.
    pub fn add_row(&self, row: &[Option<Term>]) -> Result<(), TooManyRows> {
        self.add(
            row.iter().map(Option::as_ref),
            size_of::<Vec<Option<Term>>>(),
        )
    }
}

/// About the bytes of a row's values, besides its list.
pub fn row_bytes<'a>(values: impl IntoIterator<Item = Option<&'a Term>>) -> usize {
    values
        .into_iter()
        .map(|value| size_of::<Option<Term>>() + value.map_or(0, text_bytes))
        .sum()
}

/// About the bytes of a triple, and of what its terms hold apart.
pub fn triple_bytes(triple: &Triple) -> usize {
    let subject = match &triple.subject {
        NamedOrBlankNode::NamedNode(n) => n.as_str().len(),
        NamedOrBlankNode::BlankNode(b) => b.as_str().len(),
    };
    size_of::<Triple>() + subject + triple.predicate.as_str().len() + text_bytes(&triple.object)
}

/// About the bytes of a term's text, which it holds apart.
pub fn text_bytes(term: &Term) -> usize {
    match term {
        Term::NamedNode(n) => n.as_str().len(),
        Term::BlankNode(b) => b.as_str().len(),
        // The datatype's IRI is a text of its own, unless it is of XSD's strings.
        Term::Literal(l) => {
            l.value().len() + l.language().map_or(l.datatype().as_str().len(), str::len)
        }
        #[allow(unreachable_patterns)]
        _ => size_of::<Triple>(),
    }
}
