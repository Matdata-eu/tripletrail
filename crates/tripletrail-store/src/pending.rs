//! What a transaction changed so far, in two layers (#1563): a hash map for what goes quad by
//! quad, and a sorted list for the millions of changes of a large update, which takes 40
//! bytes a change where the map takes up to 82, and 123 while it grows.

use crate::changes::NetChanges;
use crate::index::{Pattern, QuadIndex};
use crate::segment::Key;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::sync::{Mutex, PoisonError};
use tripletrail_geo::sync::LockUnpoisoned;

/// The map goes into the list once it holds this many changes, or an eighth of the list's if
/// that is more: each time costs a pass over the list.
const MAP_MAX: usize = 1 << 20;

/// From this many quads on, an operation on whole graphs writes to the list directly.
const BULK_FROM: usize = 1 << 16;

/// The index of the last view is kept for the next one up to this many changes in all, as it
/// takes memory for each, and up to [`UNSEEN_MAX`] changes since.
const SEEN_MAX: usize = 1 << 18;
const UNSEEN_MAX: usize = 1 << 16;

#[cfg(test)]
thread_local! {
    /// [`MAP_MAX`] and [`BULK_FROM`] for the tests on this thread.
    static LIMITS_IN_TESTS: std::cell::Cell<(usize, usize)> =
        const { std::cell::Cell::new((MAP_MAX, BULK_FROM)) };
}

/// [`MAP_MAX`] and [`BULK_FROM`].
#[inline]
fn limits() -> (usize, usize) {
    #[cfg(test)]
    return LIMITS_IN_TESTS.with(std::cell::Cell::get);
    #[cfg(not(test))]
    (MAP_MAX, BULK_FROM)
}

/// The net changes of a transaction to the quads it started from, `base`: a quad added
/// (`true`) is not in `base`, one removed (`false`) is, and a change taken back is not here.
#[derive(Default)]
pub(crate) struct Pending {
    /// What differs from `list`: a change, or `None` for a quad of `list` that is as in `base`
    /// again.
    map: FxHashMap<Key, Option<bool>>,
    /// How many entries of `map` are `None`.
    undone: usize,
    /// Changes in SPOG order, each quad once: `1` added, `-1` removed. Empty for nearly every
    /// transaction.
    list: Vec<(Key, i64)>,
    /// The quads as the last view had them (#2441).
    seen: Mutex<Option<Seen>>,
}

/// The quads of a view of the transaction, and those that changed since, quad by quad.
struct Seen {
    index: QuadIndex,
    unseen: Vec<Key>,
}

impl Pending {
    /// `base` with the changes. An update of thousands of small operations asks for this once
    /// or twice for each, so the last one is kept and only what changed since is applied to
    /// it: applying every change each time took quadratic time (#2441).
    pub(crate) fn applied(&self, base: &QuadIndex) -> QuadIndex {
        let mut seen = self.seen.lock_unpoisoned();
        let index = match seen.take() {
            Some(Seen { mut index, unseen }) => {
                for q in unseen {
                    if self.get(&q).unwrap_or_else(|| base.contains(&q)) {
                        index.insert(q);
                    } else {
                        index.remove(q);
                    }
                }
                index
            }
            None => {
                let mut index = base.clone();
                for (q, present) in self.iter() {
                    if present {
                        index.insert(q);
                    } else {
                        index.remove(q);
                    }
                }
                index
            }
        };
        if self.len() <= SEEN_MAX {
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
        let slot = self.seen.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(seen) = slot {
            if seen.unseen.len() < UNSEEN_MAX {
                seen.unseen.push(q);
            } else {
                *slot = None;
            }
        }
    }

    /// The list is about to change: the next [`Self::applied`] starts from `base`.
    fn forget_seen(&mut self) {
        *self.seen.get_mut().unwrap_or_else(PoisonError::into_inner) = None;
    }

    pub(crate) fn len(&self) -> usize {
        self.list.len() + self.map.len() - 2 * self.undone
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The change of `q` in the list.
    #[inline]
    fn listed(&self, q: &Key) -> Option<bool> {
        if self.list.is_empty() {
            return None;
        }
        let at = self.list.binary_search_by(|(k, _)| k.cmp(q)).ok()?;
        Some(self.list[at].1 > 0)
    }

    /// Whether `q` was added or removed; `None`: it is as in `base`.
    #[inline]
    pub(crate) fn get(&self, q: &Key) -> Option<bool> {
        match self.map.get(q) {
            Some(change) => *change,
            None => self.listed(q),
        }
    }

    /// Every change, each quad once, in no particular order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (Key, bool)> + '_ {
        let listed = self
            .list
            .iter()
            .filter(|(q, _)| self.undone == 0 || !self.map.contains_key(q))
            .map(|&(q, sign)| (q, sign > 0));
        let mapped = self.map.iter().filter_map(|(q, c)| c.map(|c| (*q, c)));
        listed.chain(mapped)
    }

    /// Notes that `q`, which is not (`true`) or is (`false`) in the store as the transaction
    /// sees it, is added or removed.
    #[inline]
    pub(crate) fn change(&mut self, q: Key, added: bool) {
        self.unseen(q);
        match self.map.get(&q) {
            Some(Some(before)) => {
                debug_assert_ne!(*before, added);
                self.map.remove(&q);
            }
            // As in `base` again, and now as the list has it.
            Some(None) => {
                debug_assert_eq!(self.listed(&q), Some(added));
                self.map.remove(&q);
                self.undone -= 1;
            }
            None => match self.listed(&q) {
                Some(before) => {
                    debug_assert_ne!(before, added);
                    self.map.insert(q, None);
                    self.undone += 1;
                }
                None => {
                    self.map.insert(q, Some(added));
                }
            },
        }
        let most = limits().0;
        if self.map.len() > most && self.map.len() > self.list.len() / 8 {
            self.merge_map();
        }
    }

    /// Takes back the change of `q`, if there is one.
    pub(crate) fn undo(&mut self, q: Key) {
        if let Some(added) = self.get(&q) {
            self.change(q, !added);
        }
    }

    /// Moves the map's changes into the list.
    fn merge_map(&mut self) {
        if self.map.is_empty() {
            return;
        }
        if self.undone > 0 {
            let map = &self.map;
            self.list.retain(|(q, _)| !map.contains_key(q));
            self.undone = 0;
        }
        let mut new: Vec<(Key, i64)> = std::mem::take(&mut self.map)
            .into_iter()
            .filter_map(|(q, c)| c.map(|added| (q, if added { 1 } else { -1 })))
            .collect();
        new.par_sort_unstable();
        // From the back, so that the list grows in place.
        let mut from = self.list.len();
        self.list.resize(from + new.len(), ([0; 4], 0));
        let mut to = self.list.len();
        for change in new.into_iter().rev() {
            while from > 0 && self.list[from - 1].0 > change.0 {
                from -= 1;
                to -= 1;
                self.list[to] = self.list[from];
            }
            to -= 1;
            self.list[to] = change;
        }
        debug_assert!(self.list.is_sorted_by(|a, b| a.0 < b.0));
    }

    /// The changes as one list.
    pub(crate) fn finish(mut self) -> NetChanges {
        self.forget_seen();
        if self.list.is_empty() {
            return self.iter().collect();
        }
        self.merge_map();
        NetChanges::from_signed(self.list)
    }

    /// The quads of the graphs that `pattern` selects as the transaction sees them, read from
    /// `base` and the changes: a [`crate::Transaction::view`] would apply every change to a
    /// copy of the index first, which after a large insert took most of a `MOVE` (#1534).
    ///
    /// `None` when there are [`BULK_FROM`] or more: the operation then writes to the list. How
    /// many changes there are does not decide it, as each operation that writes to the list
    /// passes over all of it, and an update may drop thousands of small graphs.
    pub(crate) fn few_quads(&self, base: &QuadIndex, pattern: Pattern) -> Option<Vec<Key>> {
        let from = limits().1;
        if base.estimate(pattern) >= from {
            return None;
        }
        let stored = base.scan(pattern).filter(|q| self.get(q) != Some(false));
        let added = self
            .iter()
            .filter(|(q, added)| *added && selects(pattern, q))
            .map(|(q, _)| q);
        let quads: Vec<Key> = stored.chain(added).take(from).collect();
        (quads.len() < from).then_some(quads)
    }

    /// Whether `n` changes go into the list ([`BULK_FROM`]).
    pub(crate) fn takes_as_list(n: usize) -> bool {
        n >= limits().1
    }

    /// Adds to the end of the list, each as added, the quads of the graphs that `pattern`
    /// selects as the transaction sees them, and returns where they start. The list is only
    /// whole again after [`Self::settle`].
    pub(crate) fn append_graphs(&mut self, base: &QuadIndex, pattern: Pattern) -> usize {
        self.forget_seen();
        self.merge_map();
        let head = self.list.len();
        // Room for a `MOVE`, which removes these quads next, so that the list does not move
        // while it is large. Memory not written to is not taken from the system.
        self.list.reserve(2 * base.estimate(pattern));
        let gone = self.list.iter().any(|(q, s)| *s < 0 && selects(pattern, q));
        for q in base.scan(pattern) {
            if gone && find(&self.list[..head], &q) == Some(-1) {
                continue;
            }
            self.list.push((q, 1));
        }
        for i in 0..head {
            let (q, sign) = self.list[i];
            if sign > 0 && selects(pattern, &q) {
                self.list.push((q, 1));
            }
        }
        head
    }

    /// The quads that [`Self::append_graphs`] added.
    pub(crate) fn appended(&mut self, head: usize) -> &mut [(Key, i64)] {
        &mut self.list[head..]
    }

    /// Makes the quads from `head` on, which the transaction is asked to add, there already or
    /// not and maybe more than once, changes of the list.
    pub(crate) fn settle_added(&mut self, base: &QuadIndex, head: usize) {
        // Out: those in `base` that the transaction did not remove.
        let (listed, asked) = self.list.split_at_mut(head);
        asked.par_iter_mut().for_each(|(q, sign)| {
            if base.contains(q) && find(listed, q) != Some(-1) {
                *sign = 0;
            }
        });
        let mut at = 0;
        self.list.retain(|(_, sign)| {
            at += 1;
            at <= head || *sign != 0
        });
        self.settle();
    }

    /// Adds `changes` (each the opposite of what the transaction sees) to the list.
    pub(crate) fn extend(&mut self, changes: Vec<(Key, i64)>) {
        self.forget_seen();
        self.merge_map();
        if self.list.is_empty() {
            self.list = changes;
        } else {
            self.list.extend(changes);
        }
        self.settle();
    }

    /// Removes the quads of the graphs that `pattern` selects, as the transaction sees them,
    /// and returns how many those are.
    pub(crate) fn clear_graphs(&mut self, base: &QuadIndex, pattern: Pattern) -> usize {
        self.forget_seen();
        self.merge_map();
        let (mut added, mut gone) = (0, false);
        self.list.retain(|(q, sign)| {
            let selected = selects(pattern, q);
            gone |= selected && *sign < 0;
            added += usize::from(selected && *sign > 0);
            !selected || *sign < 0
        });
        let head = self.list.len();
        self.list.reserve(base.estimate(pattern));
        for q in base.scan(pattern) {
            if gone && find(&self.list[..head], &q).is_some() {
                continue;
            }
            self.list.push((q, -1));
        }
        let removed = self.list.len() - head;
        self.settle();
        added + removed
    }

    /// Sorts the list after changes were added to its end: a quad both added and removed is as
    /// in `base` again, one added twice is added once.
    fn settle(&mut self) {
        if !self.list.is_sorted_by(|a, b| a.0 <= b.0) {
            // In place: a merge of the two sorted parts would take half the list again.
            self.list.par_sort_unstable();
        }
        let (mut from, mut to) = (0, 0);
        while from < self.list.len() {
            let (q, first) = self.list[from];
            let mut last = first;
            from += 1;
            while from < self.list.len() && self.list[from].0 == q {
                last = self.list[from].1;
                from += 1;
            }
            // Sorted by sign too: the first and the last differ when the quad has both.
            if first == last {
                self.list[to] = (q, first);
                to += 1;
            }
        }
        self.list.truncate(to);
    }
}

/// The sign of `q` in a sorted part of the list.
fn find(list: &[(Key, i64)], q: &Key) -> Option<i64> {
    let at = list.binary_search_by(|(k, _)| k.cmp(q)).ok()?;
    Some(list[at].1)
}

/// Whether `q` is in a graph that `pattern` (of graphs only) selects.
fn selects(pattern: Pattern, q: &Key) -> bool {
    match pattern.g {
        Some(g) => q[3] == g,
        None => pattern.all_graphs || q[3] != 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn graphs(g: Option<u64>, all_graphs: bool) -> Pattern {
        Pattern {
            s: None,
            p: None,
            o: None,
            g,
            all_graphs,
        }
    }

    /// A small graph goes quad by quad, however many changes there are, and a large one in
    /// bulk, wherever its quads are.
    #[test]
    fn the_size_of_the_graph_decides_what_goes_in_bulk() {
        let quad = |i: u64, g: u64| [i + 1, 1, 1, g];
        let base = QuadIndex::from_quads((0..100).map(|i| quad(i, 1)).collect());
        let mut pending = Pending::default();
        for i in 0..BULK_FROM as u64 {
            pending.change(quad(i, 2), true);
        }
        pending.change(quad(0, 3), true);
        for listed in [false, true] {
            if listed {
                pending.merge_map();
            }
            assert!(pending.few_quads(&base, graphs(Some(1), false)).is_some());
            assert!(pending.few_quads(&base, graphs(Some(2), false)).is_none());
            assert!(pending.few_quads(&base, graphs(Some(3), false)).is_some());
            assert!(pending.few_quads(&base, graphs(None, true)).is_none());
        }
    }

    /// Random changes, quad by quad and by whole graphs, with the list used at different
    /// sizes: at each step the two layers hold the difference between the quads the
    /// transaction sees, kept as a plain set, and those it started from.
    #[test]
    fn two_layers_hold_the_net_changes() {
        let mut seed = 11u64;
        let mut next = move |n: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        let mut listed = 0;
        for round in 0..400 {
            LIMITS_IN_TESTS.with(|l| {
                l.set(match round % 4 {
                    0 => (MAP_MAX, BULK_FROM),
                    1 => (0, 0),
                    2 => (5, 20),
                    _ => (MAP_MAX, 0),
                });
            });
            let quad = {
                let size = 2 + round % 9;
                move |next: &mut dyn FnMut(u64) -> u64| {
                    [1 + next(size), 1 + next(3), 1 + next(size), next(4)]
                }
            };
            let before: BTreeSet<Key> = (0..next(150)).map(|_| quad(&mut next)).collect();
            let mut base = QuadIndex::from_quads(before.iter().copied().collect());
            let mut before = before;
            // Some of what it starts from is in the index's delta.
            for _ in 0..next(10) {
                let q = quad(&mut next);
                base.insert(q);
                before.insert(q);
            }
            let mut now = before.clone();
            let mut pending = Pending::default();
            for step in 0..60 {
                match next(20) {
                    0..=6 => {
                        let q = quad(&mut next);
                        if now.insert(q) {
                            pending.change(q, true);
                        }
                    }
                    7..=12 => {
                        let q = quad(&mut next);
                        if now.remove(&q) {
                            pending.change(q, false);
                        }
                    }
                    13 => {
                        let q = quad(&mut next);
                        pending.undo(q);
                        if before.contains(&q) {
                            now.insert(q);
                        } else {
                            now.remove(&q);
                        }
                    }
                    14 | 15 => {
                        let pattern = match next(6) {
                            4 => graphs(None, false),
                            5 => graphs(None, true),
                            g => graphs(Some(g), false),
                        };
                        let cleared: Vec<Key> = now
                            .iter()
                            .filter(|q| selects(pattern, q))
                            .copied()
                            .collect();
                        for q in &cleared {
                            now.remove(q);
                        }
                        if pending.few_quads(&base, pattern).is_none() {
                            assert_eq!(pending.clear_graphs(&base, pattern), cleared.len());
                        } else {
                            cleared.iter().for_each(|q| pending.change(*q, false));
                        }
                    }
                    16 | 17 => {
                        let pattern = match next(5) {
                            4 => graphs(None, true),
                            g => graphs(Some(g), false),
                        };
                        let to = next(4);
                        let read: Vec<Key> = now
                            .iter()
                            .filter(|q| selects(pattern, q))
                            .copied()
                            .collect();
                        let few = pending.few_quads(&base, pattern);
                        let bulk = few.is_none();
                        if let Some(mut few) = few {
                            few.sort_unstable();
                            assert_eq!(few, read);
                        }
                        if bulk {
                            let head = pending.append_graphs(&base, pattern);
                            assert_eq!(pending.appended(head).len(), read.len());
                            for (q, _) in pending.appended(head) {
                                q[3] = to;
                            }
                            pending.settle_added(&base, head);
                        }
                        for [s, p, o, _] in read {
                            if now.insert([s, p, o, to]) && !bulk {
                                pending.change([s, p, o, to], true);
                            }
                        }
                    }
                    _ => {
                        // What an entailment changes: each quad the opposite of what is there.
                        let quads: BTreeSet<Key> = (0..next(30)).map(|_| quad(&mut next)).collect();
                        let mut changes = Vec::new();
                        for q in quads {
                            let added = now.insert(q);
                            if !added {
                                now.remove(&q);
                            }
                            changes.push((q, if added { 1 } else { -1 }));
                        }
                        if Pending::takes_as_list(changes.len()) {
                            pending.extend(changes);
                        } else {
                            changes
                                .into_iter()
                                .for_each(|(q, sign)| pending.change(q, sign > 0));
                        }
                    }
                }
                let want: Vec<(Key, bool)> = before
                    .symmetric_difference(&now)
                    .map(|q| (*q, now.contains(q)))
                    .collect();
                let mut got: Vec<(Key, bool)> = pending.iter().collect();
                got.sort_unstable();
                assert_eq!(got, want, "round {round} step {step}");
                assert_eq!(pending.len(), want.len(), "round {round} step {step}");
                for q in before.iter().chain(&now) {
                    let want = (before.contains(q) != now.contains(q)).then(|| now.contains(q));
                    assert_eq!(pending.get(q), want, "round {round} step {step}");
                }
                // A view, taken now and then: the next one starts from it.
                if next(3) == 0 {
                    let view = pending.applied(&base);
                    let mut seen: Vec<Key> = view.scan(graphs(None, true)).collect();
                    seen.sort_unstable();
                    assert!(seen.iter().eq(&now), "round {round} step {step}");
                    assert_eq!(view.len(), now.len(), "round {round} step {step}");
                }
                assert!(pending.list.is_sorted_by(|a, b| a.0 < b.0));
                listed += usize::from(!pending.list.is_empty() && !pending.map.is_empty());
            }
            let mut got: Vec<(Key, bool)> = pending.finish().iter().collect();
            got.sort_unstable();
            let want: Vec<(Key, bool)> = before
                .symmetric_difference(&now)
                .map(|q| (*q, now.contains(q)))
                .collect();
            assert_eq!(got, want, "round {round}");
        }
        LIMITS_IN_TESTS.with(|l| l.set((MAP_MAX, BULK_FROM)));
        assert!(listed > 1000, "{listed}");
    }
}
