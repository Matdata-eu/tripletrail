//! The memory of the rows that a built-in service collects from its sub-selects, counted
//! against the query's limit (enterprise #279).

use oxigraph::model::Term;
use oxigraph::sparql::CancellationToken;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The rows of a sub-select take more memory than the query may use.
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error(
    "the rows of the sub-select need more memory than its limit of {0} bytes (the query memory): \
     select fewer rows or columns"
)]
pub struct TooManyRows(usize);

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

    /// Counts one more row of these values, `extra` bytes besides them.
    pub fn add<'a>(
        &self,
        values: impl IntoIterator<Item = Option<&'a Term>>,
        extra: usize,
    ) -> Result<(), TooManyRows> {
        if self.limit == 0 {
            return Ok(());
        }
        let row: usize = values
            .into_iter()
            .map(|value| size_of::<Option<Term>>() + value.map_or(0, text_bytes))
            .sum();
        let row = row + extra;
        if self.bytes.fetch_add(row, Ordering::Relaxed) + row > self.limit {
            return Err(TooManyRows(self.limit));
        }
        Ok(())
    }

    /// Counts one more row, held as a list of its values.
    pub fn add_row(&self, row: &[Option<Term>]) -> Result<(), TooManyRows> {
        self.add(
            row.iter().map(Option::as_ref),
            size_of::<Vec<Option<Term>>>(),
        )
    }
}

/// About the bytes of a term's text, which it holds apart.
fn text_bytes(term: &Term) -> usize {
    match term {
        Term::NamedNode(n) => n.as_str().len(),
        Term::BlankNode(b) => b.as_str().len(),
        // The datatype's IRI is a text of its own, unless it is of XSD's strings.
        Term::Literal(l) => {
            l.value().len() + l.language().map_or(l.datatype().as_str().len(), str::len)
        }
        #[allow(unreachable_patterns)]
        _ => size_of::<oxigraph::model::Triple>(),
    }
}
