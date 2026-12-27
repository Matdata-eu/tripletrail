//! What a transaction changed so far, and the quads as it sees them.

use crate::index::QuadIndex;
use crate::segment::Key;
use rustc_hash::FxHashMap;
use std::sync::Mutex;
use tripletrail_geo::sync::LockUnpoisoned;

/// The index of the last view is kept for the next one up to this many changes in all, as it
/// takes memory for each, and up to [`UNSEEN_MAX`] changes since.
const SEEN_MAX: usize = 1 << 18;
const UNSEEN_MAX: usize = 1 << 16;

/// The net changes of a transaction to the quads it started from: added (`true`) or removed.
/// Read as the map it is; changed with [`Self::insert`] and [`Self::remove`] only.
#[derive(Default)]
pub(crate) struct Pending {
    map: FxHashMap<Key, bool>,
    /// The quads as the last view had them (#2441).
    seen: Mutex<Option<Seen>>,
}

/// The quads of a view of the transaction, and those that changed since.
struct Seen {
    index: QuadIndex,
    unseen: Vec<Key>,
}

impl std::ops::Deref for Pending {
    type Target = FxHashMap<Key, bool>;

    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl Pending {
    #[inline]
    pub(crate) fn insert(&mut self, q: Key, added: bool) -> Option<bool> {
        self.unseen(q);
        self.map.insert(q, added)
    }

    #[inline]
    pub(crate) fn remove(&mut self, q: &Key) -> Option<bool> {
        self.unseen(*q);
        self.map.remove(q)
    }

    pub(crate) fn into_map(self) -> FxHashMap<Key, bool> {
        self.map
    }

    /// `base` with the changes. An update of thousands of small operations asks for this once
    /// or twice for each, so the last one is kept and only what changed since is applied to
    /// it: applying every change each time took quadratic time (#2441).
    pub(crate) fn applied(&self, base: &QuadIndex) -> QuadIndex {
        let mut seen = self.seen.lock_unpoisoned();
        let set = |index: &mut QuadIndex, q: Key, present: bool| {
            if present {
                index.insert(q);
            } else {
                index.remove(q);
            }
        };
        let index = match seen.take() {
            Some(Seen { mut index, unseen }) => {
                for q in unseen {
                    let change = self.map.get(&q).copied();
                    set(&mut index, q, change.unwrap_or_else(|| base.contains(&q)));
                }
                index
            }
            None => {
                let mut index = base.clone();
                for (&q, &present) in &self.map {
                    set(&mut index, q, present);
                }
                index
            }
        };
        if self.map.len() <= SEEN_MAX {
            *seen = Some(Seen {
                index: index.clone(),
                unseen: Vec::new(),
            });
        }
        index
    }

    /// Notes for the next [`Self::applied`] that `q` changes.
    #[inline]
    fn unseen(&mut self, q: Key) {
        let slot = self
            .seen
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(seen) = slot {
            if seen.unseen.len() < UNSEEN_MAX {
                seen.unseen.push(q);
            } else {
                *slot = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Pattern;
    use std::collections::BTreeSet;

    /// Views taken now and then between random changes hold what the transaction sees.
    #[test]
    fn a_view_after_another_holds_the_changes_between_them() {
        let mut seed = 7u64;
        let mut next = move |n: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        let all = Pattern {
            s: None,
            p: None,
            o: None,
            g: None,
            all_graphs: true,
        };
        for round in 0..200 {
            let before: BTreeSet<Key> = (0..next(60))
                .map(|_| [1 + next(6), 1 + next(3), 1 + next(6), next(3)])
                .collect();
            let base = QuadIndex::from_quads(before.iter().copied().collect());
            let mut now = before.clone();
            let mut pending = Pending::default();
            for step in 0..80 {
                let q = [1 + next(6), 1 + next(3), 1 + next(6), next(3)];
                // As a transaction does: a change taken back is no change.
                let added = !now.remove(&q) && now.insert(q);
                if added == before.contains(&q) {
                    pending.remove(&q);
                } else {
                    pending.insert(q, added);
                }
                if next(4) == 0 {
                    let view = pending.applied(&base);
                    let mut seen: Vec<Key> = view.scan(all).collect();
                    seen.sort_unstable();
                    assert!(seen.iter().eq(&now), "round {round} step {step}");
                    assert_eq!(view.len(), now.len(), "round {round} step {step}");
                }
            }
        }
    }
}
