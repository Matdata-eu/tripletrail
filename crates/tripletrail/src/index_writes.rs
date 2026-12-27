//! What writes change in the spatial index: applied to the index that is kept, and queued for
//! one that is being built (#2434), so that a build that writes overtook is brought up to date
//! rather than thrown away.

use crate::{AS_WKT, SpatialIndex};
use oxigraph::model::{NamedNode, Term};
use std::sync::Arc;
use tripletrail_store::{Dataset, DatasetError, Kind, TermId};

/// The objects one write added (`true`) or removed that can touch the spatial index: geometry
/// literals and the objects of `geo:asWKT`.
pub(crate) enum IndexChanges {
    /// By predicate, as ids of the tripletrail store (#1595).
    Ids(Vec<(NamedNode, Vec<(bool, TermId)>)>),
    /// In order, as terms.
    Terms(Vec<(bool, NamedNode, Term)>),
}

impl IndexChanges {
    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Self::Ids(c) => c.is_empty(),
            Self::Terms(c) => c.is_empty(),
        }
    }

    /// Brings `index`, which holds the store before the write, up to date with it; `store` is
    /// the store after it.
    pub(crate) fn apply(
        &self,
        index: &mut Arc<SpatialIndex>,
        store: &Dataset,
    ) -> Result<(), DatasetError> {
        match (self, store) {
            (Self::Ids(changes), Dataset::TripleTrail(store)) => {
                let net = index.net_changes(changes);
                // Copied only for a change, when a query still reads it.
                if net.is_empty() {
                    Ok(())
                } else {
                    Arc::make_mut(index).apply_net(store, &net)
                }
            }
            (Self::Ids(_), Dataset::Oxigraph(_)) => Ok(()),
            (Self::Terms(changes), store) => {
                let changes = changes.iter().map(|(added, p, o)| (*added, p.as_ref(), o));
                Arc::make_mut(index).apply(store, changes)
            }
        }
    }

    /// How much of [`QUEUED`] it takes: a term is held with its text.
    fn weight(&self) -> usize {
        match self {
            Self::Ids(c) => c.iter().map(|(_, objects)| objects.len()).sum(),
            Self::Terms(c) => c.len() * 16,
        }
    }

    /// Whether it changes the count of `geo:asWKT` objects that are no geometry literals.
    fn counts_others(&self) -> bool {
        match self {
            Self::Ids(c) => c.iter().any(|(p, objects)| {
                p.as_ref() == AS_WKT && objects.iter().any(|(_, o)| o.kind() != Kind::Geometry)
            }),
            Self::Terms(c) => c.iter().any(|(_, p, o)| {
                p.as_ref() == AS_WKT && !crate::touches_index(oxigraph::model::vocab::rdf::TYPE, o)
            }),
        }
    }
}

/// Brings `index` up to date with these writes to `store`, some of which it may have already.
/// The count of `geo:asWKT` objects that are no geometry literals is not kept right.
pub(crate) fn catch_up(
    index: &mut Arc<SpatialIndex>,
    store: &Dataset,
    writes: &[IndexChanges],
) -> Result<(), DatasetError> {
    match store {
        // All as ids, so that what one write added and a later one removed is one change.
        Dataset::TripleTrail(store) => {
            let of_terms: Vec<(NamedNode, Vec<(bool, TermId)>)> = writes
                .iter()
                .flat_map(|w| match w {
                    IndexChanges::Terms(c) => c.as_slice(),
                    IndexChanges::Ids(_) => &[],
                })
                .filter_map(|(added, p, o)| {
                    Some((p.clone(), vec![(*added, store.term_id(o.as_ref())?)]))
                })
                .collect();
            let of_ids = writes.iter().flat_map(|w| match w {
                IndexChanges::Ids(c) => c.as_slice(),
                IndexChanges::Terms(_) => &[],
            });
            let net = index.net_changes_of_commits(of_ids.chain(&of_terms));
            if net.is_empty() {
                return Ok(());
            }
            Arc::make_mut(index).apply_net(store, &net)
        }
        Dataset::Oxigraph(_) => {
            let terms = writes.iter().flat_map(|w| match w {
                IndexChanges::Terms(c) => c.as_slice(),
                IndexChanges::Ids(_) => &[],
            });
            let terms = terms.map(|(added, p, o)| (*added, p.as_ref(), o));
            Arc::make_mut(index).apply(store, terms)
        }
    }
}

/// Changed objects queued at most while the index is built (a million ids take 16 MB): past
/// that the build is made again.
const QUEUED: usize = 1 << 20;
/// Changed objects applied at most while writes and queries wait for the index; more are
/// applied first while they go on.
const APPLIED_AT_ONCE: usize = 10_000;
/// Times that more than [`APPLIED_AT_ONCE`] are applied while writes go on, at most.
const ROUNDS: usize = 8;

/// The writes since a build of the spatial index began. Kept beside the index, under its lock.
pub(crate) struct Queue {
    changes: Vec<IndexChanges>,
    weight: usize,
    /// The store generation whose quads the index holds once the queue is applied; `u64::MAX`
    /// when that is not known.
    at: u64,
    /// The index was dropped, or the queue is full: the build is of no use.
    lost: bool,
    /// Whether the count of the other `geo:asWKT` objects is to be read again.
    others: bool,
}

/// What a build does with the queue: see [`Queue::next`].
pub(crate) enum Next {
    /// The index is up to date with the store generation given, after these last changes, to
    /// be applied before the index lock is given up.
    Last(Vec<IndexChanges>, u64),
    /// Apply these with the lock given up, then ask again.
    More(Vec<IndexChanges>),
    /// Build it again.
    Lost,
}

impl Queue {
    /// For a build that begins when the store is at generation `at`.
    pub(crate) fn new(at: Option<u64>) -> Self {
        Self {
            changes: Vec::new(),
            weight: 0,
            at: at.unwrap_or(u64::MAX),
            lost: false,
            others: false,
        }
    }

    pub(crate) fn push(&mut self, changes: IndexChanges) {
        self.weight += changes.weight();
        self.others |= changes.counts_others();
        if self.lost || self.weight > QUEUED {
            self.lose();
        } else {
            self.changes.push(changes);
        }
    }

    pub(crate) fn lose(&mut self) {
        self.lost = true;
        self.changes = Vec::new();
    }

    /// A commit has been queued, or changed nothing in the index: as `next_indexed_at` of the
    /// index that is kept. The build may have read a commit whose write reports it later.
    pub(crate) fn committed(&mut self, generation: Option<u64>) {
        self.at = match generation {
            Some(g) if self.at != u64::MAX && g <= self.at => self.at,
            Some(g) if self.at.checked_add(1) == Some(g) => g,
            _ => u64::MAX,
        };
    }

    /// What to do next, in the `round`th time (from 0) that the build asks.
    pub(crate) fn next(&mut self, round: usize) -> Next {
        if self.lost {
            return Next::Lost;
        }
        let weight = std::mem::take(&mut self.weight);
        let changes = std::mem::take(&mut self.changes);
        if weight <= APPLIED_AT_ONCE || round >= ROUNDS {
            Next::Last(changes, self.at)
        } else {
            Next::More(changes)
        }
    }

    /// Whether a write changed the count of the other `geo:asWKT` objects, which the build may
    /// have read before or after it.
    pub(crate) fn others_changed(&self) -> bool {
        self.others
    }
}
