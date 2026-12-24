//! The net changes of one commit: one list, from the write-ahead log to [`crate::Changes`]
//! (#1563).

use crate::segment::Key;

/// The quads a commit adds and removes, each once, as `[s, p, o, g]` in no particular order:
/// an added quad is not in the store before the commit, a removed one is. A commit of
/// millions of quads holds this list once: the log, the commit and [`crate::Changes`] pass it
/// on, and a large fold works in it (see [`crate::index::QuadIndex::fold_in`]).
#[derive(Default)]
pub(crate) struct NetChanges(Vec<(Key, i64)>);

impl NetChanges {
    /// `quads`, all added.
    pub(crate) fn added(quads: Vec<Key>) -> Self {
        Self(quads.into_iter().map(|q| (q, 1)).collect())
    }

    /// `changes`, each quad once: `1` for an added one, `-1` for a removed one.
    pub(crate) fn from_signed(changes: Vec<(Key, i64)>) -> Self {
        Self(changes)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The changes: `true` for an added quad, `false` for a removed one.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (Key, bool)> + '_ {
        self.0.iter().map(|&(q, sign)| (q, sign > 0))
    }

    /// How many quads are added.
    pub(crate) fn count_added(&self) -> usize {
        self.0.iter().filter(|(_, sign)| *sign > 0).count()
    }

    /// The changes as the folds take them: `1` for an added quad, `-1` for a removed one.
    pub(crate) fn signed(&self) -> &[(Key, i64)] {
        &self.0
    }

    /// [`Self::signed`], for a fold that sorts and permutes the list in place, and leaves the
    /// same changes in it in another order.
    pub(crate) fn signed_mut(&mut self) -> &mut [(Key, i64)] {
        &mut self.0
    }
}

impl FromIterator<(Key, bool)> for NetChanges {
    fn from_iter<I: IntoIterator<Item = (Key, bool)>>(changes: I) -> Self {
        Self(
            changes
                .into_iter()
                .map(|(q, added)| (q, if added { 1 } else { -1 }))
                .collect(),
        )
    }
}
