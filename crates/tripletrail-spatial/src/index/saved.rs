//! The spatial index saved beside a checkpoint (#491, decision record 0011 decision 7):
//! `spatial.idx`, mapped at open so that a server answers its first spatial query without
//! reading every geometry's box again, and keeps the packed trees in the page cache rather
//! than on the heap.
//!
//! The file is little-endian, every part starting on a multiple of 8 bytes:
//!
//! - `OXGSSPX1`, then nine `u64`: the transform stamp ([`tripletrail_geo::TRANSFORM_VERSION`]),
//!   a hash of the [`IndexedPredicates`], the two words of the checkpoint key the store gives
//!   (its generation and timeline), the `geo:asWKT` objects that are not geometry literals,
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
//! Any mismatch (another stamp, predicate set or checkpoint, a short file, a failed sum)
//! leaves the file unused: the index is built again, as when there is none. The file is a
//! derived one (level 3 of `docs/store-formats.md`): its layout can change in any release,
//! with a new magic.

use super::mapped::{Mapped, Pod, bytes_of};
use super::tree::{NodeBox, Tree};
use super::{CACHE_CHUNK, Entry, IndexStats, IndexedPredicates, OWN, Slots, SpatialIndex, Tested};
use memmap2::Mmap;
use oxigraph::model::Term;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tripletrail_store::{Dataset, TermId};

/// The file's name in a checkpoint directory.
pub const FILE: &str = "spatial.idx";

const MAGIC: &[u8; 8] = b"OXGSSPX1";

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

    fn name(&mut self, s: &str) -> io::Result<()> {
        self.u64(s.len() as u64)?;
        self.bytes(s.as_bytes())
    }
}

impl SpatialIndex {
    /// Writes the index to `path` (through a temporary file beside it, renamed into place)
    /// for the checkpoint `key`, so that [`SpatialIndex::open_saved`] can map it. Only an index
    /// whose every slot has a term id of the store can be saved (one built on the tripletrail
    /// store); `Ok(false)` otherwise, and on a big-endian machine.
    pub fn save(&self, path: &Path, key: [u64; 2]) -> io::Result<bool> {
        let ids: &[u64] = &self.slots.ids;
        if !matches!(self.store, Dataset::TripleTrail(_))
            || cfg!(target_endian = "big")
            || ids.contains(&TermId::DEFAULT_GRAPH.0)
        {
            return Ok(false);
        }
        let Dataset::TripleTrail(store) = &self.store else {
            return Ok(false);
        };
        // The literals left out, by id: each must be in the store.
        let mut unindexed = Vec::with_capacity(self.unindexed.len());
        for l in &self.unindexed {
            match store.term_id(l.as_ref().into()) {
                Some(id) => unindexed.push(id.0),
                None => return Ok(false),
            }
        }
        // The trees packed afresh when they changed since their packing.
        let mut trees: Vec<(&str, std::borrow::Cow<'_, Tree>)> =
            vec![("", std::borrow::Cow::Borrowed(&self.frame))];
        trees.extend(
            self.projected
                .iter()
                .map(|(iri, t)| (iri.as_str(), std::borrow::Cow::Borrowed(t))),
        );
        for (_, t) in &mut trees {
            if t.changed() {
                *t =
                    std::borrow::Cow::Owned(Tree::bulk_load(t.clone().into_owned().into_entries()));
            }
        }
        let tmp = path.with_extension("idx.tmp");
        let written = (|| {
            let mut out = Out {
                w: BufWriter::new(File::create(&tmp)?),
                crc: crc32fast::Hasher::new(),
                len: 0,
            };
            out.bytes(MAGIC)?;
            for v in [
                u64::from(tripletrail_geo::TRANSFORM_VERSION),
                predicates_hash(&self.predicates),
                key[0],
                key[1],
                self.non_literals as u64,
                self.stats.skipped as u64,
                ids.len() as u64,
                unindexed.len() as u64,
                trees.len() as u64,
            ] {
                out.u64(v)?;
            }
            out.values(ids)?;
            out.values::<u8>(&self.slots.tags)?;
            out.values(&unindexed)?;
            out.u64(self.crss.len() as u64)?;
            for c in &self.crss {
                out.name(c)?;
            }
            let mut counts = self.counts.clone();
            counts.resize(self.crss.len() + 1, 0);
            out.values(&counts.iter().map(|&c| c as u64).collect::<Vec<u64>>())?;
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
            out.w.write_all(&sum.to_le_bytes())?;
            let file = out.w.into_inner().map_err(io::IntoInnerError::into_error)?;
            file.sync_all()
        })();
        if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(true)
    }

    /// The index saved at `path` for the checkpoint `key` and these predicates, mapped, on
    /// `store` (the tripletrail store that checkpoint opened): `None` when there is no such
    /// file, or it was saved for another checkpoint, predicate set or transform version, or
    /// does not read whole.
    pub fn open_saved(
        path: &Path,
        store: &Dataset,
        predicates: IndexedPredicates,
        key: [u64; 2],
    ) -> Option<Self> {
        let start = Instant::now();
        let Dataset::TripleTrail(s) = store else {
            return None;
        };
        let file = File::open(path).ok()?;
        // SAFETY: the file is written once, through a rename, and never changed in place; a
        // checkpoint directory is removed only once no reader of its generation is left.
        let map = Arc::new(unsafe { Mmap::map(&file) }.ok()?);
        let body = map.len().checked_sub(8)?;
        if map.get(..8)? != MAGIC || body % 8 != 0 {
            return None;
        }
        let sum = u64::from_le_bytes(map[body..].try_into().ok()?);
        if u64::from(crc32fast::hash(&map[..body])) != sum {
            return None;
        }
        let mut at = 8;
        let mut word = || -> Option<u64> {
            let v = u64::from_le_bytes(map.get(at..at + 8)?.try_into().ok()?);
            at += 8;
            Some(v)
        };
        let header: Vec<u64> = (0..9).map(|_| word()).collect::<Option<_>>()?;
        if header[0] != u64::from(tripletrail_geo::TRANSFORM_VERSION)
            || header[1] != predicates_hash(&predicates)
            || [header[2], header[3]] != key
        {
            return None;
        }
        let (non_literals, skipped) = (header[4] as usize, header[5] as usize);
        let (n, n_unindexed, n_trees) = (
            usize::try_from(header[6]).ok()?,
            usize::try_from(header[7]).ok()?,
            usize::try_from(header[8]).ok()?,
        );
        let mut reader = Reader { map: &map, at };
        let ids = reader.values::<u64>(n)?;
        let tags = reader.values::<u8>(n)?;
        let unindexed_ids = reader.values::<u64>(n_unindexed)?;
        let n_crss = usize::try_from(reader.u64()?).ok()?;
        let crss: Vec<String> = (0..n_crss).map(|_| reader.name()).collect::<Option<_>>()?;
        let counts: Vec<usize> = reader
            .values::<u64>(n_crss + 1)?
            .iter()
            .map(|&c| usize::try_from(c).ok())
            .collect::<Option<_>>()?;
        let mut frame = None;
        let mut projected = Vec::new();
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
            let tree = Tree::from_packed(entries, levels)?;
            if name.is_empty() {
                frame = Some(tree);
            } else {
                projected.push((name, tree));
            }
        }
        if reader.at != body || tags.iter().any(|&t| t != OWN && usize::from(t) > n_crss) {
            return None;
        }
        let mut unindexed = Vec::with_capacity(n_unindexed);
        for &id in unindexed_ids.iter() {
            match s.dictionary_term(TermId(id))? {
                Term::Literal(l) => unindexed.push(l),
                _ => return None,
            }
        }
        let frame = frame?;
        let geometries = frame.size() + projected.iter().map(|(_, t)| t.size()).sum::<usize>();
        let mut cache = Vec::new();
        cache.resize_with(n.div_ceil(CACHE_CHUNK), OnceLock::new);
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
        })
    }

    /// Whether the index's packed trees and slots are mapped from a saved file.
    pub fn is_mapped(&self) -> bool {
        !self.slots.ids.is_owned()
    }
}

/// Reads the parts of a mapped `spatial.idx` in order.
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

    fn name(&mut self) -> Option<String> {
        let len = usize::try_from(self.u64()?).ok()?;
        let bytes = self.map.get(self.at..self.at.checked_add(len)?)?;
        let s = std::str::from_utf8(bytes).ok()?.to_owned();
        self.at = (self.at + len).next_multiple_of(8);
        Some(s)
    }
}
