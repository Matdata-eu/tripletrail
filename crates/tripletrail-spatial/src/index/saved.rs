//! The spatial index saved beside a checkpoint (#491, decision record 0011 decision 7):
//! `spatial-<generation>-<timeline>.idx` in the store's directory, mapped at open so that a server answers its first spatial query without
//! reading every geometry's box again, and keeps the packed trees in the page cache rather
//! than on the heap.
//!
//! The file is little-endian, every part starting on a multiple of 8 bytes:
//!
//! - `OXGSSPX1`, then nine `u64`: the transform stamp ([`tripletrail_geo::transform_stamp`]),
//!   a hash of the [`IndexedPredicates`], the two words of the checkpoint key the store gave
//!   when the file was written (its generation and timeline: the file's origin), the `geo:asWKT` objects that are not geometry literals,
//!   the literals left out, then the counts of slots, of literals left out with a term id,
//!   and of trees.
//! - The slots' term ids (`u64` each), then their source CRS tags (a byte each).
//! - The term ids of the literals left out (invalid or empty geometries).
//! - The projected CRSs of the frame tree's tags, each a `u64` length and its IRI, and the
//!   frame tree's entries by tag (`u64` each, one more than the CRSs).
//! - The trees, each named by its space (an empty name for the lon/lat frame, else the CRS
//!   IRI): a `u64` length and the name, the counts of entries and of levels, the length of
//!   each level, the entries (20 bytes each: the box as four `f32`, then the slot) and the
//!   node boxes of each level (four `f32` each).
//! - A CRC-32 of everything before it, as a `u64`.
//!
//! The trees are written as they are packed in memory. The changes since their packing (and
//! the slots added since the file) go to a delta file beside it (#702, decision record 0011's
//! amendment): `spatial-<generation>-<timeline>.<n>.dlt`, named by the full file's origin and a
//! number counting up from 1. It is little-endian and aligned the same way:
//!
//! - `OXGSSPD1`, then fourteen `u64`: the transform stamp, the predicates hash, the full file's
//!   origin (two words), the key of the checkpoint it was written for (two words), its number,
//!   the slot counts of the full file and of the delta's index, the `geo:asWKT` objects that
//!   are not geometry literals, the literals left out, then the counts of literals left out
//!   with a term id, of projected CRSs and of trees.
//! - The term ids of the slots after the full file's, then their source CRS tags.
//! - The term ids of the literals left out, the projected CRSs and the frame tree's entries by
//!   tag, all in full (they replace the full file's).
//! - Each tree of the index by name, as in the full file: the counts of slots removed from its
//!   packed entries and of entries added, then those slots (`u32` each) and entries.
//! - A CRC-32 of everything before it, as a `u64`.
//!
//! A delta holds every change since its full file (it is cumulative, never one of a chain), so
//! an open reads the full file and at most one delta. A save writes a delta while every tree
//! still has the packing the full file holds; once a tree packs itself again (its changes past
//! an eighth of its entries, see [`Tree`]), the save writes a full file.
//!
//! In the checkpoint's directory, `spatial.key` says which files hold the index of that
//! checkpoint: `OXGSSPK2`, the full file's origin, the checkpoint's key, the delta's number (0
//! for none) and a CRC-32 of those five words, each a `u64`. A checkpoint whose index did not
//! change since the last save writes only its own `spatial.key`, naming the same files (see
//! [`SpatialIndex::link_saved`]). A delta is written, synced and renamed into place, then the
//! key naming it, and only then are the older deltas of its full file removed; a full save
//! removes the other index files of the store once its key is written. A key naming a delta
//! that is gone (an older checkpoint's) is a mismatch.
//!
//! Any mismatch (another stamp, predicate set or checkpoint, a short file, a failed sum)
//! leaves the files unused: the index is built again, as when there are none. The files are
//! derived ones (level 3 of `docs/store-formats.md`): their layout can change in any release,
//! with a new magic.

use super::mapped::{Appended, Mapped, Pod, bytes_of};
use super::tree::{NodeBox, Tree};
use super::{CACHE_CHUNK, Entry, IndexStats, IndexedPredicates, OWN, Slots, SpatialIndex, Tested};
use memmap2::Mmap;
use oxigraph::model::Term;
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tripletrail_store::{Dataset, TermId};

/// The name of the file in a checkpoint's directory that names the index file of that
/// checkpoint (in the store's directory, see [`file_of`]).
pub const KEY_FILE: &str = "spatial.key";

/// The index file of origin `origin` (the key of the checkpoint it was first written for) in
/// the store directory of the checkpoint directory `dir`.
pub fn file_of(dir: &Path, origin: [u64; 2]) -> Option<std::path::PathBuf> {
    Some(
        dir.parent()?
            .join(format!("spatial-{:016x}-{:016x}.idx", origin[0], origin[1])),
    )
}

/// The delta file `n` of the index file of origin `origin` (see [`file_of`]).
fn delta_of(dir: &Path, origin: [u64; 2], n: u64) -> Option<std::path::PathBuf> {
    Some(dir.parent()?.join(format!(
        "spatial-{:016x}-{:016x}.{n}.dlt",
        origin[0], origin[1]
    )))
}

const MAGIC: &[u8; 8] = b"OXGSSPX1";
const DELTA_MAGIC: &[u8; 8] = b"OXGSSPD1";
const KEY_MAGIC: &[u8; 8] = b"OXGSSPK2";

/// The files a save of an index left, for the next save of the same engine (#702): the full
/// file (by its origin), its delta (by number, 0 for none), and the slots and tree packings
/// the full file holds, so that the next save can write a delta against it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedIndex {
    origin: [u64; 2],
    delta: u64,
    slots: usize,
    /// The trees by name (empty for the lon/lat frame), with their [`Tree::packing`].
    trees: Vec<(String, u64)>,
}

impl SavedIndex {
    /// The key of the checkpoint the full file was first written for.
    pub fn origin(&self) -> [u64; 2] {
        self.origin
    }

    /// The number of the delta file, 0 when there is none.
    pub fn delta(&self) -> u64 {
        self.delta
    }
}

/// Writes `bytes` to `path` through a temporary file beside it, synced and renamed into place.
fn write_whole(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let written = (|| {
        let mut w = BufWriter::new(File::create(&tmp)?);
        write(&mut w)?;
        let file = w.into_inner().map_err(io::IntoInnerError::into_error)?;
        file.sync_all()
    })();
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Writes `dir/spatial.key`: the index file there of origin `origin`, with its delta `delta`
/// (0: none), holds checkpoint `key`.
fn write_key(dir: &Path, origin: [u64; 2], key: [u64; 2], delta: u64) -> io::Result<()> {
    let mut bytes = KEY_MAGIC.to_vec();
    for v in [origin[0], origin[1], key[0], key[1], delta] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    let sum = u64::from(crc32fast::hash(&bytes));
    bytes.extend_from_slice(&sum.to_le_bytes());
    write_whole(&dir.join(KEY_FILE), |w| w.write_all(&bytes))
}

/// The transform stamp the spatial index saved for the checkpoint in `dir` was built with
/// (#523, [`tripletrail_geo::transform_stamp_for`]), if there is one, and whether the index
/// (with its delta, if any) is current for this build ([`tripletrail_geo::stamp_is_current`]).
pub fn saved_transform_stamp(dir: &Path) -> Option<(u64, bool)> {
    let (origin, _, delta) = read_key(dir)?;
    let map = map_whole(&file_of(dir, origin)?, MAGIC)?;
    let mut reader = Reader { map: &map, at: 8 };
    let header: Vec<u64> = (0..9).map(|_| reader.u64()).collect::<Option<_>>()?;
    let stamp = header[0];
    let mut current = tripletrail_geo::stamp_is_current(stamp, |affected| {
        let mut reader = Reader {
            map: &map,
            at: reader.at,
        };
        let n = usize::try_from(header[6]).ok();
        let n_unindexed = usize::try_from(header[7]).ok();
        let crss = n.zip(n_unindexed).and_then(|(n, n_unindexed)| {
            reader.values::<u64>(n)?;
            reader.values::<u8>(n)?;
            reader.values::<u64>(n_unindexed)?;
            reader.crss()
        });
        crss.is_none_or(|(crss, _)| holds(&crss, affected))
    });
    if current && delta > 0 {
        current = delta_of(dir, origin, delta)
            .and_then(|path| map_whole(&path, DELTA_MAGIC))
            .is_some_and(|map| {
                let mut reader = Reader { map: &map, at: 8 };
                let Some(header) = (0..14).map(|_| reader.u64()).collect::<Option<Vec<_>>>() else {
                    return false;
                };
                tripletrail_geo::stamp_is_current(header[0], |affected| {
                    let mut reader = Reader {
                        map: &map,
                        at: reader.at,
                    };
                    let total = usize::try_from(header[8])
                        .ok()
                        .and_then(|t| t.checked_sub(usize::try_from(header[7]).ok()?));
                    let n_unindexed = usize::try_from(header[11]).ok();
                    let crss = total.zip(n_unindexed).and_then(|(total, n_unindexed)| {
                        reader.values::<u64>(total)?;
                        reader.values::<u8>(total)?;
                        reader.values::<u64>(n_unindexed)?;
                        reader.crss()
                    });
                    crss.is_none_or(|(crss, _)| holds(&crss, affected))
                })
            });
    }
    Some((stamp, current))
}

/// Says that the saved spatial index was built with the transformations of `stamp`, not
/// current for this build, and is built again (#523).
fn note_stale(stamp: u64) {
    tripletrail_geo::messages::info(format_args!(
        "tripletrail-spatial: the saved spatial index was built with the transformations of \
         {}, this build has {}: building it again",
        tripletrail_geo::describe_transform_stamp(stamp),
        tripletrail_geo::describe_transform_stamp(tripletrail_geo::transform_stamp())
    ));
}

/// Whether one of the projected CRSs `crss` of an index is among the `affected` (#1033): its
/// frame boxes then depend on the transformations they were derived with.
fn holds(crss: &[String], affected: tripletrail_geo::Affected) -> bool {
    crss.iter()
        .any(|iri| affected.includes(&tripletrail_geo::Crs::from_iri(iri)))
}

/// The origin, checkpoint key and delta number `dir/spatial.key` holds, if it reads whole.
fn read_key(dir: &Path) -> Option<([u64; 2], [u64; 2], u64)> {
    let bytes = std::fs::read(dir.join(KEY_FILE)).ok()?;
    if bytes.len() != 56 || &bytes[..8] != KEY_MAGIC {
        return None;
    }
    let word = |i: usize| {
        let mut word = [0; 8];
        word.copy_from_slice(&bytes[8 * i..8 * i + 8]);
        u64::from_le_bytes(word)
    };
    (u64::from(crc32fast::hash(&bytes[..48])) == word(6))
        .then(|| ([word(1), word(2)], [word(3), word(4)], word(5)))
}

/// Removes the store's index files (`spatial-*` ending in `.idx`, `.dlt` or either with
/// `.tmp`) that `keep` does not accept. One still mapped stays readable until unmapped; where
/// it cannot be removed (Windows), a later save tries again.
fn remove_index_files(dir: &Path, keep: impl Fn(&Path) -> bool) {
    let Some(store_dir) = dir.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(store_dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let ours = [".idx", ".idx.tmp", ".dlt", ".dlt.tmp"]
            .iter()
            .any(|end| name.ends_with(end));
        if name.starts_with("spatial-") && ours && !keep(&e.path()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// A hash of the predicates an index holds, so that a file saved for others is not used.
fn predicates_hash(p: &IndexedPredicates) -> u64 {
    let sorted = |s: &std::collections::HashSet<String>| {
        let mut v: Vec<&str> = s.iter().map(String::as_str).collect();
        v.sort_unstable();
        v.join("\n")
    };
    let text = format!(
        "only:{}\nexcept:{}",
        p.only.as_ref().map_or_else(|| "*".to_owned(), sorted),
        sorted(&p.except)
    );
    u64::from(crc32fast::hash(text.as_bytes()))
}

/// Writes `bytes` and pads them to a multiple of 8, adding them to the sum.
struct Out<W: Write> {
    w: W,
    crc: crc32fast::Hasher,
    len: usize,
}

impl<W: Write> Out<W> {
    fn bytes(&mut self, b: &[u8]) -> io::Result<()> {
        self.w.write_all(b)?;
        self.crc.update(b);
        self.len += b.len();
        let pad = self.len.next_multiple_of(8) - self.len;
        if pad > 0 {
            let zeros = [0u8; 8];
            self.w.write_all(&zeros[..pad])?;
            self.crc.update(&zeros[..pad]);
            self.len += pad;
        }
        Ok(())
    }

    fn u64(&mut self, v: u64) -> io::Result<()> {
        self.bytes(&v.to_le_bytes())
    }

    fn values<T: Pod>(&mut self, v: &[T]) -> io::Result<()> {
        self.bytes(bytes_of(v))
    }

    /// Two runs of values as one array: `first`, then `second`, padded once.
    fn values_in_two<T: Pod>(&mut self, (first, second): (&[T], &[T])) -> io::Result<()> {
        let first = bytes_of(first);
        self.w.write_all(first)?;
        self.crc.update(first);
        self.len += first.len();
        self.bytes(bytes_of(second))
    }

    fn name(&mut self, s: &str) -> io::Result<()> {
        self.u64(s.len() as u64)?;
        self.bytes(s.as_bytes())
    }
}

impl SpatialIndex {
    /// The trees by name (empty for the lon/lat frame, first).
    fn named_trees(&self) -> Vec<(&str, &Tree)> {
        let mut trees: Vec<(&str, &Tree)> = vec![("", &self.frame)];
        trees.extend(self.projected.iter().map(|(iri, t)| (iri.as_str(), t)));
        trees
    }

    /// Whether a delta against `last` can hold the index (#702): its full file and delta are
    /// still there, every tree of that file still has the packing it holds, a tree added
    /// since has no packed part, and no slot is gone.
    fn fits(&self, dir: &Path, last: &SavedIndex) -> bool {
        let trees = self.named_trees();
        self.slots.ids.len() >= last.slots
            && last.trees.iter().all(|(name, packing)| {
                trees
                    .iter()
                    .any(|(n, t)| n == name && t.packing() == *packing)
            })
            && trees
                .iter()
                .all(|(name, t)| t.packing() == 0 || last.trees.iter().any(|(n, _)| n == name))
            && file_of(dir, last.origin).is_some_and(|f| f.is_file())
            && (last.delta == 0
                || delta_of(dir, last.origin, last.delta).is_some_and(|f| f.is_file()))
    }

    /// Writes the index to `dir` (a checkpoint's directory) for the checkpoint `key`, each file
    /// through a temporary one beside it, so that [`SpatialIndex::open_saved`] can map it.
    /// `last`: what the engine's previous save of this index left (see [`SavedIndex`]); when the
    /// index still fits it, only a delta is written, holding the changes since its full file
    /// (#702). Only an index whose every slot has a term id of the store can be saved (one
    /// built on the tripletrail store); `Ok(None)` otherwise, and on a big-endian machine.
    /// Takes about the time to write the files: call it off the store's locks.
    pub fn save(
        &self,
        dir: &Path,
        key: [u64; 2],
        last: Option<&SavedIndex>,
    ) -> io::Result<Option<SavedIndex>> {
        let Dataset::TripleTrail(store) = &self.store else {
            return Ok(None);
        };
        let last = last.filter(|last| self.fits(dir, last));
        // A slot without a term id cannot be saved. Those of the full file were checked when
        // it was written: a delta checks only the slots after them.
        if cfg!(target_endian = "big")
            || self
                .slots
                .ids
                .iter_from(last.map_or(0, |l| l.slots))
                .any(|id| id == TermId::DEFAULT_GRAPH.0)
        {
            return Ok(None);
        }
        // The literals left out, by id: each must be in the store.
        let mut unindexed = Vec::with_capacity(self.unindexed.len());
        for l in &self.unindexed {
            match store.term_id(l.as_ref().into()) {
                Some(id) => unindexed.push(id.0),
                None => return Ok(None),
            }
        }
        if let Some(last) = last {
            let n = last.delta + 1;
            let Some(delta) = delta_of(dir, last.origin, n) else {
                return Ok(None);
            };
            self.write_delta(&delta, last, key, n, &unindexed)?;
            write_key(dir, last.origin, key, n)?;
            // The older deltas of the same full file go once the key names the new one.
            remove_index_files(dir, |p| {
                p == delta
                    || !p.file_name().is_some_and(|f| {
                        f.to_string_lossy().starts_with(&format!(
                            "spatial-{:016x}-{:016x}.",
                            last.origin[0], last.origin[1]
                        )) && f.to_string_lossy().contains(".dlt")
                    })
            });
            return Ok(Some(SavedIndex {
                delta: n,
                ..last.clone()
            }));
        }
        let Some(file) = file_of(dir, key) else {
            return Ok(None);
        };
        // A key file left from before goes first: until the new one is written, the index
        // file does not count.
        match std::fs::remove_file(dir.join(KEY_FILE)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let trees = self.named_trees();
        write_whole(&file, |w| {
            let mut out = Out {
                w,
                crc: crc32fast::Hasher::new(),
                len: 0,
            };
            out.bytes(MAGIC)?;
            for v in [
                tripletrail_geo::transform_stamp_for(holds(
                    &self.crss,
                    tripletrail_geo::Affected::Bd72Grid,
                )),
                predicates_hash(&self.predicates),
                key[0],
                key[1],
                self.non_literals as u64,
                self.stats.skipped as u64,
                self.slots.ids.len() as u64,
                unindexed.len() as u64,
                trees.len() as u64,
            ] {
                out.u64(v)?;
            }
            // The mapped slots and those added since, without copying them (#702).
            out.values_in_two(self.slots.ids.parts())?;
            out.values_in_two(self.slots.tags.parts())?;
            out.values(&unindexed)?;
            self.write_crss(&mut out)?;
            // Each tree's packed part as it is in memory: its changes since go to the delta,
            // so that the next save can write a delta against this file.
            for (name, tree) in &trees {
                out.name(name)?;
                let (entries, levels) = tree.packed_parts();
                out.u64(entries.len() as u64)?;
                out.u64(levels.len() as u64)?;
                out.values(&levels.iter().map(|l| l.len() as u64).collect::<Vec<u64>>())?;
                out.values(entries)?;
                for l in levels {
                    out.values::<NodeBox>(l)?;
                }
            }
            let sum = u64::from(out.crc.clone().finalize());
            out.w.write_all(&sum.to_le_bytes())
        })?;
        let mut saved = SavedIndex {
            origin: key,
            delta: 0,
            slots: self.slots.ids.len(),
            trees: trees
                .iter()
                .filter(|(_, t)| t.packing() != 0)
                .map(|(n, t)| ((*n).to_owned(), t.packing()))
                .collect(),
        };
        if trees.iter().any(|(_, t)| t.changed()) {
            let Some(delta) = delta_of(dir, key, 1) else {
                return Ok(None);
            };
            self.write_delta(&delta, &saved, key, 1, &unindexed)?;
            saved.delta = 1;
        }
        write_key(dir, key, key, saved.delta)?;
        // The store's other index files are of checkpoints before this one.
        let delta = delta_of(dir, key, saved.delta);
        remove_index_files(dir, |p| {
            p == file || (saved.delta > 0 && delta.as_deref() == Some(p))
        });
        Ok(Some(saved))
    }

    /// Writes the projected CRSs and the frame tree's entries by tag.
    fn write_crss<W: Write>(&self, out: &mut Out<W>) -> io::Result<()> {
        out.u64(self.crss.len() as u64)?;
        for c in &self.crss {
            out.name(c)?;
        }
        let mut counts = self.counts.clone();
        counts.resize(self.crss.len() + 1, 0);
        out.values(&counts.iter().map(|&c| c as u64).collect::<Vec<u64>>())
    }

    /// Writes the delta `n` of the full file `base` to `path`, for the checkpoint `key`.
    fn write_delta(
        &self,
        path: &Path,
        base: &SavedIndex,
        key: [u64; 2],
        n: u64,
        unindexed: &[u64],
    ) -> io::Result<()> {
        let trees = self.named_trees();
        write_whole(path, |w| {
            let mut out = Out {
                w,
                crc: crc32fast::Hasher::new(),
                len: 0,
            };
            out.bytes(DELTA_MAGIC)?;
            for v in [
                tripletrail_geo::transform_stamp_for(holds(
                    &self.crss,
                    tripletrail_geo::Affected::Bd72Grid,
                )),
                predicates_hash(&self.predicates),
                base.origin[0],
                base.origin[1],
                key[0],
                key[1],
                n,
                base.slots as u64,
                self.slots.ids.len() as u64,
                self.non_literals as u64,
                self.stats.skipped as u64,
                unindexed.len() as u64,
                self.crss.len() as u64,
                trees.len() as u64,
            ] {
                out.u64(v)?;
            }
            out.values(&self.slots.ids.iter_from(base.slots).collect::<Vec<u64>>())?;
            out.values(&self.slots.tags.iter_from(base.slots).collect::<Vec<u8>>())?;
            out.values(unindexed)?;
            self.write_crss(&mut out)?;
            for (name, tree) in &trees {
                let (added, removed) = tree.patches();
                let mut removed: Vec<u32> = removed.iter().copied().collect();
                removed.sort_unstable();
                let added: Vec<Entry> = added.copied().collect();
                out.name(name)?;
                out.u64(removed.len() as u64)?;
                out.u64(added.len() as u64)?;
                out.values(&removed)?;
                out.values(&added)?;
            }
            let sum = u64::from(out.crc.clone().finalize());
            out.w.write_all(&sum.to_le_bytes())
        })
    }

    /// What the files the index was opened from are (see [`SpatialIndex::open_saved`]): the
    /// engine's next save of it writes a delta against them.
    pub fn saved(&self) -> Option<&SavedIndex> {
        self.opened.as_ref()
    }

    /// Makes the files `saved` (see [`SpatialIndex::save`]) the ones of the checkpoint `key`
    /// in `dir`, without writing them again, by writing only `dir`'s `spatial.key`: for an
    /// index that did not change since it was saved. `Ok(false)` when they are gone: then save
    /// the index.
    pub fn link_saved(dir: &Path, saved: &SavedIndex, key: [u64; 2]) -> io::Result<bool> {
        let there = |f: Option<std::path::PathBuf>| f.is_some_and(|f| f.is_file());
        if !there(file_of(dir, saved.origin))
            || (saved.delta > 0 && !there(delta_of(dir, saved.origin, saved.delta)))
        {
            return Ok(false);
        }
        write_key(dir, saved.origin, key, saved.delta)?;
        Ok(true)
    }

    /// The index saved in `dir` (a checkpoint's directory) for the checkpoint `key` and these
    /// predicates, mapped, on `store` (the tripletrail store that checkpoint opened), with the
    /// changes of its delta, if any, on the heap: `None` when there is no such file, or it was
    /// saved for another checkpoint, predicate set or transform version, or does not read
    /// whole.
    pub fn open_saved(
        dir: &Path,
        store: &Dataset,
        predicates: IndexedPredicates,
        key: [u64; 2],
    ) -> Option<Self> {
        let start = Instant::now();
        let Dataset::TripleTrail(s) = store else {
            return None;
        };
        let (origin, saved_for, delta) = read_key(dir)?;
        if saved_for != key {
            return None;
        }
        let map = map_whole(&file_of(dir, origin)?, MAGIC)?;
        let body = map.len() - 8;
        let mut reader = Reader { map: &map, at: 8 };
        let header: Vec<u64> = (0..9).map(|_| reader.u64()).collect::<Option<_>>()?;
        if header[1] != predicates_hash(&predicates) || [header[2], header[3]] != origin {
            return None;
        }
        let (mut non_literals, mut skipped) = (header[4] as usize, header[5] as usize);
        let (n, n_unindexed, n_trees) = (
            usize::try_from(header[6]).ok()?,
            usize::try_from(header[7]).ok()?,
            usize::try_from(header[8]).ok()?,
        );
        let ids = reader.values::<u64>(n)?;
        let tags = reader.values::<u8>(n)?;
        let mut unindexed_ids = reader.values::<u64>(n_unindexed)?.to_vec();
        let (mut crss, mut counts) = reader.crss()?;
        // Built with other transformations (#523), unless none it holds changed (#1033).
        if !tripletrail_geo::stamp_is_current(header[0], |a| holds(&crss, a)) {
            note_stale(header[0]);
            return None;
        }
        let mut trees: Vec<(String, Tree)> = Vec::with_capacity(n_trees);
        for _ in 0..n_trees {
            let name = reader.name()?;
            let n_entries = usize::try_from(reader.u64()?).ok()?;
            let n_levels = usize::try_from(reader.u64()?).ok()?;
            let lens = reader.values::<u64>(n_levels)?;
            let entries = reader.values::<Entry>(n_entries)?;
            let levels = lens
                .iter()
                .map(|&l| reader.values::<NodeBox>(usize::try_from(l).ok()?))
                .collect::<Option<Vec<_>>>()?;
            if entries.iter().any(|e| e.slot as usize >= n) {
                return None;
            }
            trees.push((name, Tree::from_packed(entries, levels)?));
        }
        if reader.at != body
            || tags
                .iter()
                .any(|&t| t != OWN && usize::from(t) > crss.len())
        {
            return None;
        }
        let opened = SavedIndex {
            origin,
            delta,
            slots: n,
            trees: trees
                .iter()
                .map(|(n, t)| (n.clone(), t.packing()))
                .collect(),
        };
        let (mut ids, mut tags) = (
            Appended::new(ids, Vec::new()),
            Appended::new(tags, Vec::new()),
        );
        if delta > 0 {
            let map = map_whole(&delta_of(dir, origin, delta)?, DELTA_MAGIC)?;
            let body = map.len() - 8;
            let mut reader = Reader { map: &map, at: 8 };
            let header: Vec<u64> = (0..14).map(|_| reader.u64()).collect::<Option<_>>()?;
            if header[1] != predicates_hash(&predicates)
                || [header[2], header[3]] != origin
                || header[6] != delta
                || header[7] != n as u64
            {
                return None;
            }
            let total = usize::try_from(header[8]).ok()?.checked_sub(n)?;
            (non_literals, skipped) = (header[9] as usize, header[10] as usize);
            let n_unindexed = usize::try_from(header[11]).ok()?;
            let n_trees = usize::try_from(header[13]).ok()?;
            let new_ids = reader.values::<u64>(total)?.to_vec();
            let new_tags = reader.values::<u8>(total)?.to_vec();
            unindexed_ids = reader.values::<u64>(n_unindexed)?.to_vec();
            let (all_crss, all_counts) = reader.crss()?;
            if all_crss.len() as u64 != header[12] || !all_crss.starts_with(&crss) {
                return None;
            }
            if !tripletrail_geo::stamp_is_current(header[0], |a| holds(&all_crss, a)) {
                note_stale(header[0]);
                return None;
            }
            (crss, counts) = (all_crss, all_counts);
            if new_tags
                .iter()
                .any(|&t| t != OWN && usize::from(t) > crss.len())
            {
                return None;
            }
            let all = n + total;
            let mut patched: Vec<(String, Tree)> = Vec::with_capacity(n_trees);
            for _ in 0..n_trees {
                let name = reader.name()?;
                let n_removed = usize::try_from(reader.u64()?).ok()?;
                let n_added = usize::try_from(reader.u64()?).ok()?;
                let removed: HashSet<u32> =
                    reader.values::<u32>(n_removed)?.iter().copied().collect();
                let added = reader.values::<Entry>(n_added)?.to_vec();
                if removed.iter().any(|&r| r as usize >= n)
                    || added.iter().any(|e| e.slot as usize >= all)
                {
                    return None;
                }
                let base = match trees.iter().position(|(t, _)| *t == name) {
                    Some(i) => trees.swap_remove(i).1,
                    None if removed.is_empty() => Tree::new(),
                    None => return None,
                };
                patched.push((name, base.with_patches(added, removed)));
            }
            // Every tree of the full file is in its delta.
            if reader.at != body || !trees.is_empty() {
                return None;
            }
            trees = patched;
            ids = Appended::new(ids.into_base(), new_ids);
            tags = Appended::new(tags.into_base(), new_tags);
        }
        let mut unindexed = Vec::with_capacity(unindexed_ids.len());
        for &id in &unindexed_ids {
            match s.dictionary_term(TermId(id))? {
                Term::Literal(l) => unindexed.push(l),
                _ => return None,
            }
        }
        let i = trees.iter().position(|(name, _)| name.is_empty())?;
        let frame = trees.remove(i).1;
        let projected = trees;
        let geometries = frame.size() + projected.iter().map(|(_, t)| t.size()).sum::<usize>();
        let mut cache = Vec::new();
        cache.resize_with(ids.len().div_ceil(CACHE_CHUNK), OnceLock::new);
        Some(Self {
            frame,
            projected,
            crss,
            counts,
            unindexed,
            non_literals,
            predicates,
            slots: Slots {
                ids,
                tags,
                cache,
                literal_bytes: super::Bytes::default(),
            },
            store: store.clone(),
            stats: IndexStats {
                geometries,
                skipped,
                build: start.elapsed(),
            },
            histograms: OnceLock::new(),
            tested: Tested::default(),
            opened: Some(opened),
        })
    }

    /// Whether the index's packed trees and slots are mapped from a saved file.
    pub fn is_mapped(&self) -> bool {
        self.slots.ids.is_mapped()
    }
}

/// `path` mapped, when it starts with `magic`, is a whole number of words and its last word
/// is the CRC-32 of the rest.
fn map_whole(path: &Path, magic: &[u8; 8]) -> Option<Arc<Mmap>> {
    let file = File::open(path).ok()?;
    // SAFETY: the file is written once, through a rename, and never changed in place; it is
    // only removed (unlinked), which leaves a mapping readable.
    let map = Arc::new(unsafe { Mmap::map(&file) }.ok()?);
    let body = map.len().checked_sub(8)?;
    if map.get(..8)? != magic || body % 8 != 0 {
        return None;
    }
    let sum = u64::from_le_bytes(map[body..].try_into().ok()?);
    (u64::from(crc32fast::hash(&map[..body])) == sum).then_some(map)
}

/// Reads the parts of a mapped `spatial-*.idx` in order.
struct Reader<'m> {
    map: &'m Arc<Mmap>,
    at: usize,
}

impl Reader<'_> {
    fn u64(&mut self) -> Option<u64> {
        let v = u64::from_le_bytes(self.map.get(self.at..self.at + 8)?.try_into().ok()?);
        self.at += 8;
        Some(v)
    }

    fn values<T: Pod>(&mut self, len: usize) -> Option<Mapped<T>> {
        let v = Mapped::view(self.map, self.at, len)?;
        self.at = self
            .at
            .checked_add(len.checked_mul(size_of::<T>())?)?
            .next_multiple_of(8);
        Some(v)
    }

    /// The projected CRSs and the frame tree's entries by tag.
    fn crss(&mut self) -> Option<(Vec<String>, Vec<usize>)> {
        let n = usize::try_from(self.u64()?).ok()?;
        let crss: Vec<String> = (0..n).map(|_| self.name()).collect::<Option<_>>()?;
        let counts = self
            .values::<u64>(n + 1)?
            .iter()
            .map(|&c| usize::try_from(c).ok())
            .collect::<Option<_>>()?;
        Some((crss, counts))
    }

    fn name(&mut self) -> Option<String> {
        let len = usize::try_from(self.u64()?).ok()?;
        let bytes = self.map.get(self.at..self.at.checked_add(len)?)?;
        let s = std::str::from_utf8(bytes).ok()?.to_owned();
        self.at = (self.at + len).next_multiple_of(8);
        Some(s)
    }
}
