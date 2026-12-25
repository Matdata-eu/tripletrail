//! A check of every write before its commit (#1659): the one place that sees them all.

use crate::{SMALL_LOAD, Snapshot, StoreError, TermId, Transaction};
use tripletrail_geo::sync::RwLockUnpoisoned;

/// A write that is about to be committed, as a [`WriteCheck`] sees it: with the changes of the
/// entailment the store keeps, if any.
pub struct CheckedWrite<'a> {
    txn: &'a Transaction<'a>,
}

impl<'a> CheckedWrite<'a> {
    /// The data without the write.
    pub fn before(&self) -> Snapshot {
        self.txn.base_view()
    }

    /// The data with the write.
    pub fn after(&self) -> Snapshot {
        self.txn.view()
    }

    /// Each quad the write adds (`true`) or removes (`false`), once. Its terms are those of
    /// [`CheckedWrite::after`].
    pub fn changes(&self) -> impl Iterator<Item = ([TermId; 4], bool)> + 'a {
        self.txn
            .pending
            .iter()
            .map(|(q, added)| (q.map(TermId), added))
    }
}

/// Lets a write pass or refuses it, with [`StoreError::Refused`]. It runs on the thread that
/// writes and holds the writer lock, so it must not write to the store.
pub type WriteCheck = std::sync::Arc<
    dyn Fn(&CheckedWrite<'_>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> + Send + Sync,
>;

impl crate::Store {
    /// Has every later write pass `check` before it is committed, or none (`None`). A write
    /// it refuses changes nothing. Bulk loads are checked too, as transactions; one of more
    /// than 100,000 quads is refused ([`StoreError::LoadNotChecked`]), since it would rebuild the
    /// indexes. Not checked: what a follower applies of its leader's log
    /// ([`crate::Store::transaction_from_leader`]), the replay of the log when the store
    /// opens, and a [`crate::Store::fork`]'s writes. The check is not kept with the store's files.
    pub fn set_write_check(&self, check: Option<WriteCheck>) {
        *self.inner.write_check.write_unpoisoned() = check;
    }

    /// Whether writes are checked ([`crate::Store::set_write_check`]).
    pub fn checks_writes(&self) -> bool {
        self.inner.write_check.read_unpoisoned().is_some()
    }

    /// The most quads a bulk load may have while writes are checked.
    pub const LARGEST_CHECKED_LOAD: usize = SMALL_LOAD;

    /// Runs the check, if there is one, on what `txn` changes.
    pub(crate) fn check_write(&self, txn: &Transaction<'_>) -> Result<(), StoreError> {
        let check = self.inner.write_check.read_unpoisoned().clone();
        match check {
            Some(check) if !txn.pending.is_empty() => {
                check(&CheckedWrite { txn }).map_err(StoreError::Refused)
            }
            _ => Ok(()),
        }
    }
}
