//! Result tables a query hands to its own evaluation: rows of term ids computed outside the
//! evaluator (a spatial join on ids), read back through virtual triples
//! `_:row <urn:tripletrail:table:N:C> ?var` that the snapshot answers from the table, so the
//! rows are neither decoded to terms nor looked up again.
//!
//! A table is registered on the thread that rewrites the query and taken by every snapshot
//! made on that thread afterwards (the query's evaluation), until the outermost
//! [`table_scope`] ends.
//!
//! A table may also hold a column of terms computed outside the store (the distances a
//! spatial join measured, #1016): each view that takes the table gives them ids of its own,
//! as it does to the terms its evaluation makes, the first time it reads the table's values.

use crate::bgp::IdRows;
use crate::id::{Kind, TermId};
use oxigraph::model::{NamedNode, Term};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

const PREFIX: &str = "urn:tripletrail:table:";
/// Rows per table, as row ids carry the row in 36 bits.
const ROW_BITS: u32 = 36;
/// Bits of a table's number: a row id carries it above the row, in the payload of a table id
/// ([`crate::id::TABLE_PAYLOAD_BITS`]), so numbers wrap past this many bits.
const TABLE_BITS: u32 = crate::id::TABLE_PAYLOAD_BITS - ROW_BITS;
pub(crate) type Tables = Arc<[(u32, Table)]>;

/// A registered table, as one view holds it.
pub(crate) struct Table {
    rows: Arc<IdRows>,
    /// A column of terms, one per row, whose cells in `rows` are left unbound.
    terms: Option<Arc<TermColumn>>,
    /// `rows` with the ids this view gave the terms, made on first read.
    made: OnceLock<Arc<IdRows>>,
}

pub(crate) struct TermColumn {
    column: usize,
    values: Vec<Term>,
}

/// The ids of terms, as the view reading a table gives them (see [`Table::rows`]).
pub(crate) type MakeIds<'a> = &'a dyn Fn(&[Term]) -> Vec<TermId>;

impl Table {
    fn len(&self) -> usize {
        self.rows.len()
    }

    /// The rows, with the ids `ids` gives the terms of a term column.
    fn rows(&self, ids: MakeIds<'_>) -> &IdRows {
        let Some(terms) = &self.terms else {
            return &self.rows;
        };
        self.made.get_or_init(|| {
            let mut rows = IdRows::clone(&self.rows);
            for (r, id) in ids(&terms.values).into_iter().enumerate() {
                rows.ids[r * rows.width + terms.column] = id;
            }
            Arc::new(rows)
        })
    }
}

type Pending = (u32, Arc<IdRows>, Option<Arc<TermColumn>>);
/// `(row, value)` pairs of a column: one looked up, or a whole column.
pub(crate) type ColumnQuads = rayon::iter::Either<
    std::option::IntoIter<(TermId, TermId)>,
    std::vec::IntoIter<(TermId, TermId)>,
>;

thread_local! {
    static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// The number of the next table, over all threads (#7): two queries evaluated at the same
/// time never name the same table, so a view holding another query's tables can't answer a
/// column of its own query from them. Numbered per thread before, every thread's first table
/// was table 1. Wraps after 2^[`TABLE_BITS`] tables, skipping 0: a row id has no room for a
/// larger number (before #514 the numbers went on to 2^32, and from table 2^20 on its rows
/// were cut to another table's number and found no values).
static NEXT: AtomicU32 = AtomicU32::new(1);

/// The number of the next table: from [`NEXT`], in [`TABLE_BITS`] bits, never 0.
fn next_table() -> u32 {
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed) & ((1 << TABLE_BITS) - 1);
        if n != 0 {
            return n;
        }
    }
}

/// Runs `f` (a query's rewrite and evaluation); the tables registered in it are dropped when
/// the outermost scope on this thread ends (snapshots taken in it keep theirs).
pub fn table_scope<R>(f: impl FnOnce() -> R) -> R {
    struct Exit;
    impl Drop for Exit {
        fn drop(&mut self) {
            let depth = DEPTH.with(|d| {
                d.set(d.get() - 1);
                d.get()
            });
            if depth == 0 {
                PENDING.with_borrow_mut(Vec::clear);
            }
        }
    }
    DEPTH.with(|d| d.set(d.get() + 1));
    let _exit = Exit;
    f()
}

/// The tables registered on a thread, for what is evaluated later or on another one: a query's
/// services, and the threads they start.
#[derive(Clone, Default)]
pub struct HeldTables(Vec<Pending>);

impl HeldTables {
    /// The tables registered on this thread so far.
    pub fn of_thread() -> Self {
        Self(PENDING.with_borrow(Vec::clone))
    }

    /// Runs `f` in a [`table_scope`] in which these tables are registered too.
    pub fn scope<R>(&self, f: impl FnOnce() -> R) -> R {
        table_scope(|| {
            PENDING.with_borrow_mut(|pending| {
                for table in &self.0 {
                    if pending.iter().all(|(n, ..)| *n != table.0) {
                        pending.push(table.clone());
                    }
                }
            });
            f()
        })
    }
}

/// Whether `iri` is a column of a table of rows ([`register_table`]): its values are the
/// table's, not triples of the store.
pub fn is_table_column(iri: &str) -> bool {
    iri.starts_with(PREFIX)
}

/// Registers `rows` for the snapshots taken next on this thread, and returns the predicates
/// that read its columns, one per column. `None` outside a [`table_scope`] or for a table too
/// large to address.
pub fn register_table(rows: IdRows) -> Option<Vec<NamedNode>> {
    register(rows, None)
}

/// [`register_table`] with one more column, of `terms` (one per row), that each view taking
/// the table gives ids of its own (#1016): terms the store may not hold, such as computed
/// numbers. The predicate of that column comes last. `None` also when `terms` has another
/// number of rows than `rows`.
pub fn register_table_with_terms(rows: IdRows, terms: Vec<Term>) -> Option<Vec<NamedNode>> {
    if terms.len() != rows.len() {
        return None;
    }
    let (width, len) = (rows.width + 1, rows.len());
    let mut ids = Vec::with_capacity(len * width);
    for row in rows.ids.chunks_exact(rows.width.max(1)).take(len) {
        ids.extend_from_slice(row);
        ids.push(TermId(0));
    }
    let column = TermColumn {
        column: width - 1,
        values: terms,
    };
    register(IdRows { width, ids }, Some(Arc::new(column)))
}

fn register(rows: IdRows, terms: Option<Arc<TermColumn>>) -> Option<Vec<NamedNode>> {
    if DEPTH.with(Cell::get) == 0 || rows.len() as u64 >= 1 << ROW_BITS || rows.width > 0xffff {
        return None;
    }
    let n = next_table();
    let width = rows.width;
    PENDING.with_borrow_mut(|p| p.push((n, Arc::new(rows), terms)));
    Some(
        (0..width)
            .map(|c| NamedNode::new_unchecked(format!("{PREFIX}{n}:{c}")))
            .collect(),
    )
}

/// The tables registered on this thread, for a new view: it makes the ids of their terms
/// afresh.
pub(crate) fn pending() -> Tables {
    PENDING.with_borrow(|p| {
        p.iter()
            .map(|(n, rows, terms)| {
                let table = Table {
                    rows: Arc::clone(rows),
                    terms: terms.clone(),
                    made: OnceLock::new(),
                };
                (*n, table)
            })
            .collect()
    })
}

/// The table and column a predicate IRI reads, if it is one of `tables`.
pub(crate) fn column(tables: &Tables, iri: &str) -> Option<TermId> {
    let rest = iri.strip_prefix(PREFIX)?;
    let (n, c) = rest.split_once(':')?;
    let (n, c): (u32, u64) = (n.parse().ok()?, c.parse().ok()?);
    let (_, t) = tables.iter().find(|(m, _)| *m == n)?;
    (c < t.rows.width as u64).then(|| TermId::new(Kind::Column, (u64::from(n) << 16) | c))
}

fn table(tables: &Tables, n: u32) -> Option<&Table> {
    tables.iter().find(|(m, _)| *m == n).map(|(_, t)| t)
}

/// The rows of a column predicate (`Kind::Column`) as `(row, value)`, for `subject` (a row
/// id) and `object` bound or not.
pub(crate) fn quads(
    tables: &Tables,
    predicate: TermId,
    subject: Option<TermId>,
    object: Option<TermId>,
    ids: MakeIds<'_>,
) -> ColumnQuads {
    use rayon::iter::Either::{Left, Right};
    let (n, c) = (
        (predicate.payload() >> 16) as u32,
        (predicate.payload() & 0xffff) as usize,
    );
    let Some(t) = table(tables, n) else {
        return Left(None.into_iter());
    };
    let t = t.rows(ids);
    let row_id = |r: usize| TermId::new(Kind::Row, (u64::from(n) << ROW_BITS) | r as u64);
    let value = |r: usize| t.ids[r * t.width + c];
    // Id 0 (the default graph, never a value) is an unbound cell: the row has no triple.
    let wanted = |v: TermId| v != TermId(0) && object.is_none_or(|o| o == v);
    match subject {
        // One row looked up (the evaluator's nested loops): no allocation.
        Some(s) => {
            if s.kind() != Kind::Row || (s.payload() >> ROW_BITS) as u32 != n {
                return Left(None.into_iter());
            }
            let r = (s.payload() & ((1 << ROW_BITS) - 1)) as usize;
            Left(
                (r < t.len() && wanted(value(r)))
                    .then(|| (s, value(r)))
                    .into_iter(),
            )
        }
        None => Right(
            (0..t.len())
                .filter(|&r| wanted(value(r)))
                .map(|r| (row_id(r), value(r)))
                .collect::<Vec<_>>()
                .into_iter(),
        ),
    }
}

/// The rows of a pattern made only of one table's columns on one row variable, each column's
/// value in a variable of its own (`_:row <…:N:0> ?a . _:row <…:N:2> ?b`), as rows of `width`
/// columns (the row variable gets the row's id), or their number: a row whose cell is unbound
/// for one of the columns has no triple for it, so it is not a solution. `None` for other
/// patterns.
pub(crate) fn whole_rows(
    tables: &Tables,
    triples: &[crate::bgp::IdTriple],
    width: usize,
    count: bool,
    ids: MakeIds<'_>,
) -> Option<Result<IdRows, u64>> {
    let (n, t, row_var, cols) = shape(tables, triples, width)?;
    let t = t.rows(ids);
    let bound = |r: usize| {
        cols.iter()
            .all(|&(c, _)| t.ids[r * t.width + c] != TermId(0))
    };
    if count {
        return Some(Err((0..t.len()).filter(|&r| bound(r)).count() as u64));
    }
    let mut ids = Vec::with_capacity(t.len() * width);
    for r in (0..t.len()).filter(|&r| bound(r)) {
        let at = ids.len();
        ids.resize(at + width, TermId(0));
        ids[at + row_var] = TermId::new(Kind::Row, (u64::from(n) << ROW_BITS) | r as u64);
        for &(c, v) in &cols {
            ids[at + v] = t.ids[r * t.width + c];
        }
    }
    Some(Ok(IdRows { width, ids }))
}

/// Whether [`whole_rows`] answers this pattern.
pub(crate) fn is_whole_rows(
    tables: &Tables,
    triples: &[crate::bgp::IdTriple],
    width: usize,
) -> bool {
    shape(tables, triples, width).is_some()
}

/// The table, row variable and `(column, variable)` per triple of a [`whole_rows`] pattern.
#[allow(clippy::type_complexity)]
fn shape<'a>(
    tables: &'a Tables,
    triples: &[crate::bgp::IdTriple],
    width: usize,
) -> Option<(u32, &'a Table, usize, Vec<(usize, usize)>)> {
    use crate::bgp::IdSlot;
    let first = triples.first()?;
    let IdSlot::Var(row_var) = first.s else {
        return None;
    };
    let IdSlot::Const(p0) = first.p else {
        return None;
    };
    if p0.kind() != Kind::Column {
        return None;
    }
    let n = (p0.payload() >> 16) as u32;
    let t = table(tables, n)?;
    let mut cols: Vec<(usize, usize)> = Vec::with_capacity(triples.len());
    for tr in triples {
        let (IdSlot::Var(s), IdSlot::Const(p), IdSlot::Var(o)) = (tr.s, tr.p, tr.o) else {
            return None;
        };
        if s != row_var
            || o == row_var
            || p.kind() != Kind::Column
            || (p.payload() >> 16) as u32 != n
            || cols.iter().any(|&(_, v)| v == o)
            || o >= width
        {
            return None;
        }
        cols.push(((p.payload() & 0xffff) as usize, o));
    }
    (row_var < width).then_some((n, t, row_var, cols))
}

/// How many quads [`quads`] gives for a column predicate, the subject bound or not.
pub(crate) fn estimate(tables: &Tables, predicate: TermId, subject_bound: bool) -> usize {
    if subject_bound {
        return 1;
    }
    table(tables, (predicate.payload() >> 16) as u32).map_or(0, |t| t.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_terms(_: &[Term]) -> Vec<TermId> {
        unreachable!("no term column")
    }

    fn rows() -> IdRows {
        IdRows {
            width: 1,
            ids: vec![TermId::integer(7).expect("small")],
        }
    }

    /// Ids of rows and columns round-trip at the largest table number and row, and the
    /// numbers wrap within the bits a row id has (#514).
    #[test]
    fn table_ids_keep_the_largest_numbers() {
        let n = (1u64 << TABLE_BITS) - 1;
        let r = (1u64 << ROW_BITS) - 1;
        let row = TermId::new(Kind::Row, (n << ROW_BITS) | r);
        assert_eq!(row.kind(), Kind::Row);
        assert_eq!(row.payload() >> ROW_BITS, n);
        assert_eq!(row.payload() & ((1 << ROW_BITS) - 1), r);
        let col = TermId::new(Kind::Column, (n << 16) | 0xffff);
        assert_eq!(col.kind(), Kind::Column);
        assert_eq!(col.payload(), (n << 16) | 0xffff);
        assert_eq!(row.0 & 0xf, col.0 & 0xf);
        // Past the last number, the next is 1 again, never 0.
        NEXT.store((1 << TABLE_BITS) - 1, Ordering::Relaxed);
        assert_eq!(next_table(), (1 << TABLE_BITS) - 1);
        assert_eq!(next_table(), 1);
        // A table registered then still answers its rows.
        NEXT.store((1 << TABLE_BITS) - 1, Ordering::Relaxed);
        table_scope(|| {
            let p = register_table(rows()).expect("in a scope");
            let tables = pending();
            let column = column(&tables, p[0].as_str()).expect("a column");
            let found: Vec<_> = quads(&tables, column, None, None, &no_terms).collect();
            assert_eq!(found.len(), 1);
            let (row, value) = found[0];
            assert_eq!(value, TermId::integer(7).expect("small"));
            assert_eq!(
                quads(&tables, column, Some(row), None, &no_terms).count(),
                1
            );
        });
    }

    /// A column of terms gets the ids the view reading it makes, once per view, after the
    /// table's own columns (#1016).
    #[test]
    fn a_term_column_gets_the_ids_its_view_makes() {
        table_scope(|| {
            let rows = IdRows {
                width: 1,
                ids: vec![TermId::integer(1).expect("small"), TermId(0)],
            };
            let terms = vec![Term::from(oxigraph::model::Literal::from(0.5)); 2];
            assert!(register_table_with_terms(rows.clone(), terms[..1].to_vec()).is_none());
            let p = register_table_with_terms(rows, terms).expect("in a scope");
            assert_eq!(p.len(), 2);
            let tables = pending();
            let made = std::cell::Cell::new(0);
            let ids = |t: &[Term]| {
                made.set(made.get() + 1);
                vec![TermId::integer(9).expect("small"); t.len()]
            };
            let column = |i: usize| column(&tables, p[i].as_str()).expect("a column");
            let values = |c| {
                quads(&tables, c, None, None, &ids)
                    .map(|(_, v)| v)
                    .collect::<Vec<_>>()
            };
            // The first column's unbound cell has no value; the terms all have one.
            assert_eq!(values(column(0)), [TermId::integer(1).expect("small")]);
            assert_eq!(values(column(1)), [TermId::integer(9).expect("small"); 2]);
            assert_eq!(made.get(), 1);
            // Another view makes them again.
            let again = pending();
            let c = super::column(&again, p[1].as_str()).expect("a column");
            assert_eq!(quads(&again, c, None, None, &ids).count(), 2);
            assert_eq!(made.get(), 2);
        });
    }

    /// Two queries on two threads at the same time (two map facets, #7) get tables of their
    /// own numbers, and one's view reads no column of the other's.
    #[test]
    fn concurrent_queries_never_share_a_table_number() {
        let barrier = std::sync::Barrier::new(2);
        let names: Vec<(String, Tables)> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..2)
                .map(|_| {
                    scope.spawn(|| {
                        table_scope(|| {
                            barrier.wait();
                            let p = register_table(rows()).expect("in a scope");
                            barrier.wait();
                            (p[0].as_str().to_owned(), pending())
                        })
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let (a, b) = (&names[0], &names[1]);
        assert_ne!(a.0, b.0);
        assert!(column(&a.1, &a.0).is_some() && column(&b.1, &b.0).is_some());
        assert!(column(&a.1, &b.0).is_none() && column(&b.1, &a.0).is_none());
    }
}
