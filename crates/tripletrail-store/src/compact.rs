//! `tripletrail store compact` (#759, decision record 0013 §1 and §4): a closed store
//! rewritten with only the terms its quads still use.
//!
//! The dictionary only grows: a term a delete leaves unused keeps its key, and a WKT literal
//! its saved geometry. Compaction writes the next checkpoint from the live terms alone,
//! numbered by **rank**: a live term's new ordinal is the number of live terms up to and
//! including it, so the order of the keys is kept and the dictionary is copied in one pass,
//! key by key, skipping the dead ones. The quads are renumbered and sorted again into every
//! permutation by the bulk load's sorter (an id's kind is in its low bits, so a smaller
//! payload can change the order of two ids), under the memory limit.
//!
//! The result is a checkpoint of the current format, written next to the current one as any
//! checkpoint: until `CURRENT` names it, the store is as it was, and a crash leaves the old
//! checkpoint whole (the unfinished one is removed at the next open, as any stale one).
//! The log is folded in, as by any checkpoint. Term ids are not stable across a compaction
//! (DR 0013, I4): nothing outside a checkpoint holds them, and caches keyed to a checkpoint,
//! such as the saved spatial index, are built again for the new one.

use crate::dict::Dictionary;
use crate::index::{QuadIndex, Sorter};
use crate::persist;
use crate::restore;
use crate::segment::Key;
use crate::{Store, StoreError, TermId};
use std::path::Path;
use std::sync::Arc;
use tripletrail_geo::sync::{LockUnpoisoned, RwLockUnpoisoned};

/// What [`Store::compact`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compacted {
    /// Terms in the dictionary before.
    pub terms_before: u64,
    /// Terms kept: those some quad uses.
    pub terms_after: u64,
    /// The quads, the same before and after.
    pub quads: u64,
    /// Bytes of the current checkpoint before (its files, the log not included).
    pub bytes_before: u64,
    /// Bytes of the new checkpoint.
    pub bytes_after: u64,
}

impl Compacted {
    /// Terms dropped.
    pub fn dropped(&self) -> u64 {
        self.terms_before - self.terms_after
    }
}

/// The new ordinal of each live old one: a bit per old ordinal and, every 512 ordinals, the
/// live ones before (a `u32` per 64 bytes of bits, rather than a map of every term).
struct Ranks {
    bits: Vec<u64>,
    /// `before[b]`: live ordinals below `b * 512`.
    before: Vec<u32>,
}

const BLOCK_WORDS: usize = 8;

impl Ranks {
    fn new(bits: Vec<u64>) -> Self {
        let mut before = Vec::with_capacity(bits.len() / BLOCK_WORDS + 1);
        let mut count = 0u32;
        for block in bits.chunks(BLOCK_WORDS) {
            before.push(count);
            count += block.iter().map(|w| w.count_ones()).sum::<u32>();
        }
        Self { bits, before }
    }

    fn is_live(&self, o: usize) -> bool {
        self.bits[o / 64] & 1 << (o % 64) != 0
    }

    /// The new ordinal of the live ordinal `o`: the live ordinals up to and including it
    /// (ordinal 0 is never live, so the first live one becomes 1).
    fn rank(&self, o: usize) -> u64 {
        let word = o / 64;
        let block = word / BLOCK_WORDS;
        let mut n = u64::from(self.before[block]);
        for w in &self.bits[block * BLOCK_WORDS..word] {
            n += u64::from(w.count_ones());
        }
        let mask = if o % 64 == 63 {
            u64::MAX
        } else {
            (1u64 << (o % 64 + 1)) - 1
        };
        n + u64::from((self.bits[word] & mask).count_ones())
    }

    /// The live ordinal whose new ordinal is `n` (1 for the first live one): the inverse of
    /// [`Ranks::rank`], found by a binary search over the blocks and a scan of one.
    fn select(&self, n: u64) -> usize {
        let n = n as u32;
        // The last block with fewer live ordinals before it than `n`.
        let block = self.before.partition_point(|&b| b < n) - 1;
        let mut left = n - self.before[block];
        let mut word = block * BLOCK_WORDS;
        loop {
            let ones = self.bits[word].count_ones();
            if left <= ones {
                break;
            }
            left -= ones;
            word += 1;
        }
        let mut w = self.bits[word];
        for _ in 1..left {
            w &= w - 1;
        }
        word * 64 + w.trailing_zeros() as usize
    }

    /// `id` renumbered: a dictionary id by the rank of its ordinal, any other as it is.
    fn id(&self, id: u64) -> u64 {
        let t = TermId(id);
        if !t.is_dictionary() {
            return id;
        }
        TermId::new(t.kind(), self.rank(t.payload() as usize)).0
    }
}

/// Bytes of the files in `dir`.
fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

impl Store {
    /// Rewrites the closed store in `dir` with only the terms its quads still use (#759): the
    /// next checkpoint holds the live terms, renumbered, and the space of the dead ones is
    /// given back. The store's answers are the same. Refused while another process has the
    /// store open, while an upgrade waits for `store rollback` or `store upgrade --finish`,
    /// and for a store whose files are of an older version (`store upgrade` first). The keys
    /// kept are written to a file as they are read, not held on the heap. A store without dead terms is left as it is.
    pub fn compact(
        dir: impl AsRef<Path>,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Compacted, StoreError> {
        let dir = dir.as_ref();
        if !dir.join("CURRENT").is_file() && !dir.join("FORMAT").is_file() {
            return Err(StoreError::Unsupported(format!(
                "{} is not a TripleTrail store (no FORMAT or CURRENT file)",
                dir.display()
            )));
        }
        restore::check_no_rollback(dir)?;
        // Its checkpoint is written in the formats of this build: an older store would be
        // upgraded with no restore point, which `store upgrade` keeps.
        if !Store::store_info(dir)?.up_to_date() {
            return Err(StoreError::Unsupported(format!(
                "{} is not up to date with this TripleTrail: run tripletrail store upgrade first (it keeps a restore point), then store compact",
                dir.display()
            )));
        }
        let store = Store::open(dir)?;
        store.compact_closed(progress)
    }

    /// [`Store::compact`] of this store, opened for it alone: it cannot be used afterwards
    /// (its writer is closed), as its data in memory is that of the old checkpoint.
    fn compact_closed(self, progress: &mut dyn FnMut(&str)) -> Result<Compacted, StoreError> {
        let inner = &self.inner;
        // Nothing but this may write any more: background merges stop first.
        inner
            .closed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        loop {
            let threads = std::mem::take(&mut *inner.merge_threads.lock_unpoisoned());
            if threads.is_empty() {
                break;
            }
            for thread in threads {
                let _ = thread.join();
            }
        }
        let mut writer = self.lock_writer()?;
        let Some(disk) = writer.as_mut() else {
            return Err(StoreError::Unsupported(
                "only a store on disk can be compacted".into(),
            ));
        };
        self.wait_verified()?;
        let (old_dir, _) = persist::generation_paths(disk.dir(), disk.generation());
        let bytes_before = dir_bytes(&old_dir);
        let mut quads = inner.quads.read_unpoisoned().clone();
        quads.spill = Some(Arc::clone(&disk.spill));
        quads.compact();
        let dict = inner.dict.read_unpoisoned();
        let terms = dict.len();
        progress(&format!("reading the quads of {terms} terms"));
        let mut bits = vec![0u64; terms / 64 + 1];
        let mut count = 0u64;
        for q in quads.iter() {
            count += 1;
            for id in q {
                let t = TermId(id);
                if t.is_dictionary() {
                    let o = t.payload() as usize;
                    if o <= terms {
                        bits[o / 64] |= 1 << (o % 64);
                    }
                }
            }
        }
        let ranks = Ranks::new(bits);
        let live = if terms == 0 { 0 } else { ranks.rank(terms) };
        let mut report = Compacted {
            terms_before: terms as u64,
            terms_after: live,
            quads: count,
            bytes_before,
            bytes_after: bytes_before,
        };
        if live == terms as u64 {
            progress("no dead terms: the store is left as it is");
            drop(dict);
            writer.take();
            return Ok(report);
        }
        progress(&format!(
            "keeping {live} of {terms} terms, renumbering {count} quads"
        ));
        let kept: Dictionary = dict.keep(
            (1..=terms).filter(|&o| ranks.is_live(o)).map(|o| o as u32),
            &disk.spill,
        )?;
        let mut sorter = Sorter::new(Some(Arc::clone(&disk.spill)));
        for q in quads.iter() {
            let k: Key = q.map(|id| ranks.id(id));
            sorter.push(k);
        }
        drop(quads);
        let mut index = QuadIndex::from_sorter(sorter, None, None);
        index.spill = Some(Arc::clone(&disk.spill));
        index.compact();
        progress("writing the new checkpoint");
        {
            // The geometries of the kept terms, read by their old ordinals.
            let encode = |o: u32, out: &mut Vec<u8>| {
                inner.encode_geometry(&dict, ranks.select(u64::from(o)) as u32, out)
            };
            disk.checkpoint(&kept, &index, &encode, self.render_wkt(), true)?;
        }
        let (new_dir, _) = persist::generation_paths(disk.dir(), disk.generation());
        report.bytes_after = dir_bytes(&new_dir);
        let (store_dir, generation) = (disk.dir().to_owned(), disk.generation());
        drop(dict);
        // The data in memory is the old checkpoint's: the writer goes, so nothing more is
        // written from it.
        writer.take();
        drop(writer);
        drop(self);
        persist::remove_stale_now(&store_dir, generation);
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_count_the_live_ordinals_up_to_each() {
        let live = [1usize, 2, 63, 64, 65, 511, 512, 513, 1000, 4095];
        let mut bits = vec![0u64; 4096 / 64 + 1];
        for &o in &live {
            bits[o / 64] |= 1 << (o % 64);
        }
        let ranks = Ranks::new(bits);
        for (i, &o) in live.iter().enumerate() {
            assert!(ranks.is_live(o));
            assert_eq!(ranks.rank(o), i as u64 + 1, "{o}");
            assert_eq!(ranks.select(i as u64 + 1), o, "{o}");
        }
        assert!(!ranks.is_live(3));
    }
}
