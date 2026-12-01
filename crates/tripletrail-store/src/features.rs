//! The feature table (#678, decision record 0011 decision 8): one row per feature and geometry
//! literal, for every `?f geo:hasGeometry ?g . ?g geo:asWKT ?wkt` and
//! `?f geo:hasDefaultGeometry ?g . ?g geo:asWKT ?wkt` pair, in any graph: the feature, the
//! literal, its box in the lon/lat frame (#522) and the tag of its source CRS. Sorted by
//! feature, then literal, so that the features of a class are found by merging one `?f a C`
//! range (sorted by subject) with it, whatever the class.
//!
//! It is derived from the quads, and saved with each checkpoint as `features.bin`, a file of
//! level 3 (decision record 0009 decision 3): a file that is missing, of another version, of
//! another transform stamp, or that fails its sum is built again from the quads, without a
//! word. In memory, a table is the rows read from that file (or built) plus the rows of the
//! features changed since, which replace theirs: a write costs the features it touched, not a
//! copy of the table.
//!
//! ```text
//! features.bin   "OXGSFEA1", transform stamp, rows, 0 (u64 each), then the rows: feature id,
//!                literal id (u64 each), frame box (4 x f32, NaN without one), CRS tag (u32),
//!                0 (u32), all little-endian
//! ```

use crate::TermId;
use crate::buf::{Buf, Pod};
use memmap2::Mmap;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

/// The file of a checkpoint that holds the table.
pub(crate) const FILE: &str = "features.bin";
/// Its first eight bytes.
pub(crate) const MAGIC: &[u8; 8] = b"OXGSFEA1";
/// The bytes before its rows: the magic, the transform stamp, the rows and a word kept zero.
pub(crate) const HEADER: usize = 32;

/// One row as it is saved and kept: 40 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Raw {
    pub(crate) feature: u64,
    pub(crate) geometry: u64,
    /// The frame box's corners as bits; NaN when the literal has none.
    frame: [u32; 4],
    crs: u32,
    zero: u32,
}

// SAFETY: integers only, laid out without padding (8 + 8 + 16 + 4 + 4 bytes, aligned to 8),
// and any bits are a valid value.
unsafe impl Pod for Raw {}
const _: () = assert!(std::mem::size_of::<Raw>() == 40);

/// The size of a row in the file.
pub(crate) const ROW: usize = std::mem::size_of::<Raw>();

impl Raw {
    pub(crate) fn new(feature: u64, geometry: u64, frame: Option<[f32; 4]>, crs: u8) -> Self {
        Self {
            feature,
            geometry,
            frame: frame.unwrap_or([f32::NAN; 4]).map(f32::to_bits),
            crs: u32::from(crs),
            zero: 0,
        }
    }

    /// The row as it is written, little-endian.
    pub(crate) fn to_bytes(self) -> [u8; ROW] {
        let mut b = [0; ROW];
        b[0..8].copy_from_slice(&self.feature.to_le_bytes());
        b[8..16].copy_from_slice(&self.geometry.to_le_bytes());
        for (i, c) in self.frame.iter().enumerate() {
            b[16 + 4 * i..20 + 4 * i].copy_from_slice(&c.to_le_bytes());
        }
        b[32..36].copy_from_slice(&self.crs.to_le_bytes());
        b
    }

    pub(crate) fn row(self) -> FeatureRow {
        let frame = self.frame.map(f32::from_bits);
        FeatureRow {
            feature: TermId(self.feature),
            geometry: TermId(self.geometry),
            frame: (!frame.iter().any(|c| c.is_nan())).then_some(frame),
            crs_tag: self.crs as u8,
        }
    }
}

/// A row of the feature table (see [`crate::Snapshot::class_features`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FeatureRow {
    /// The feature: the subject of `geo:hasGeometry` or `geo:hasDefaultGeometry`.
    pub feature: TermId,
    /// The geometry literal: the object of `geo:asWKT` of the feature's geometry.
    pub geometry: TermId,
    /// The literal's box in the lon/lat frame (#522), `[min lon, min lat, max lon, max lat]`
    /// rounded outward: its own box for a geographic CRS. `None` when its CRS has no
    /// transform to CRS84, or the transform fails.
    pub frame: Option<[f32; 4]>,
    /// The tag of the literal's CRS, as its binary record names it: 0 for CRS84, 1 for
    /// EPSG:4326, 2 for a CRS named by its IRI, 3 for an EPSG CRS outside the table of short
    /// tags, from 4 on that table's entries (see decision record 0007).
    pub crs_tag: u8,
}

impl FeatureRow {
    /// The literal's CRS, when its tag names it in full: CRS84, EPSG:4326 or an entry of the
    /// table of short tags. `None` for a CRS named by its IRI or an EPSG code outside the table.
    pub fn crs(&self) -> Option<tripletrail_geo::Crs> {
        match self.crs_tag {
            crate::geobin::CRS84 => Some(tripletrail_geo::Crs::Crs84),
            crate::geobin::EPSG4326 => Some(tripletrail_geo::Crs::Epsg4326),
            tag => crate::geobin::table_code(tag).map(crate::geobin::epsg_crs),
        }
    }

    /// The literal's own bounding box and CRS, from the row alone, when its CRS is geographic
    /// (then its frame box is its own box, rounded outward to `f32`): what a spatial join reads
    /// of a side's geometries (#679). `None` otherwise.
    pub fn geographic_box(&self) -> Option<(tripletrail_geo::Crs, [f64; 4])> {
        let crs = self.crs().filter(tripletrail_geo::Crs::is_geographic)?;
        Some((crs, self.frame?.map(f64::from)))
    }
}

/// The rows a table starts from: read from a checkpoint's file, or built.
pub(crate) struct Base {
    rows: Buf<Raw>,
    /// The mapped file and its sum, for a table read from one: checked on first use.
    file: Option<(Arc<Mmap>, (u64, u32))>,
    checked: OnceLock<bool>,
}

impl Base {
    /// The rows of a file mapped as `map`, whose sum must be `sum`.
    pub(crate) fn saved(rows: Buf<Raw>, map: Arc<Mmap>, sum: (u64, u32)) -> Self {
        Self {
            rows,
            file: Some((map, sum)),
            checked: OnceLock::new(),
        }
    }

    /// The same rows, known to have their sum: a file this store has just written.
    pub(crate) fn trusted(self) -> Self {
        let _ = self.checked.set(true);
        self
    }

    fn built(rows: Vec<Raw>) -> Self {
        Self {
            rows: rows.into(),
            file: None,
            checked: OnceLock::new(),
        }
    }

    /// Whether the rows can be used: built, or read from a file that has its sum.
    fn verified(&self) -> bool {
        *self.checked.get_or_init(|| match &self.file {
            None => true,
            Some((map, sum)) => crate::persist::sum_of(map) == *sum,
        })
    }
}

/// The feature table as of one [`crate::Store::generation`].
#[derive(Clone)]
pub(crate) struct Table {
    pub(crate) generation: u64,
    base: Arc<Base>,
    /// The rows of the features changed since `base`, which replace theirs there (none: the
    /// feature has no row any more).
    patch: Arc<BTreeMap<u64, Vec<Raw>>>,
}

/// Past this many changed features (and a sixteenth of the rows), a patched table is written
/// out whole again.
const PATCH_MAX: usize = 4096;

impl Table {
    /// The table read from a checkpoint's file: that of generation 0, the store as it opened.
    pub(crate) fn saved(base: Base) -> Self {
        Self {
            generation: 0,
            base: Arc::new(base),
            patch: Arc::default(),
        }
    }

    pub(crate) fn built(generation: u64, rows: Vec<Raw>) -> Self {
        Self {
            generation,
            base: Arc::new(Base::built(rows)),
            patch: Arc::default(),
        }
    }

    /// The same rows, as of `generation`.
    pub(crate) fn at(&self, generation: u64) -> Self {
        Self {
            generation,
            ..self.clone()
        }
    }

    /// Whether its rows can be used (see [`Base::verified`]): when not, the table is built
    /// again.
    pub(crate) fn verified(&self) -> bool {
        self.base.verified()
    }

    /// Calls `f` with each row, in order.
    pub(crate) fn for_each(&self, mut f: impl FnMut(&Raw)) {
        let base = &self.base.rows[..];
        let mut patch = self.patch.iter().peekable();
        let mut i = 0;
        loop {
            match (base.get(i), patch.peek()) {
                (b, Some(&(&feature, rows))) if b.is_none_or(|b| feature <= b.feature) => {
                    rows.iter().for_each(&mut f);
                    while base.get(i).is_some_and(|b| b.feature == feature) {
                        i += 1;
                    }
                    patch.next();
                }
                (Some(b), _) => {
                    f(b);
                    i += 1;
                }
                (None, _) => break,
            }
        }
    }

    pub(crate) fn len(&self) -> usize {
        let mut n = 0;
        self.for_each(|_| n += 1);
        n
    }

    /// Appends the rows of `feature` to `out`.
    pub(crate) fn rows_of(&self, feature: u64, out: &mut Vec<Raw>) {
        if let Some(rows) = self.patch.get(&feature) {
            out.extend_from_slice(rows);
            return;
        }
        let base = &self.base.rows[..];
        let from = base.partition_point(|r| r.feature < feature);
        out.extend(base[from..].iter().take_while(|r| r.feature == feature));
    }

    /// The table as of `generation`, with `changes`: the rows each feature has now. `None`
    /// when the table should be built again instead (its file is damaged, found when the
    /// changes are folded in).
    pub(crate) fn patched(&self, generation: u64, changes: Vec<(u64, Vec<Raw>)>) -> Option<Self> {
        let mut patch = (*self.patch).clone();
        patch.extend(changes);
        let table = Self {
            generation,
            base: Arc::clone(&self.base),
            patch: Arc::new(patch),
        };
        if table.patch.len() <= PATCH_MAX.max(self.base.rows.len() / 16) {
            return Some(table);
        }
        if !self.verified() {
            return None;
        }
        let mut rows = Vec::with_capacity(self.base.rows.len());
        table.for_each(|r| rows.push(*r));
        Some(Self::built(generation, rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(f: u64, g: u64) -> Raw {
        Raw::new(f, g, Some([1.0, 2.0, 3.0, 4.0]), 4)
    }

    fn all(t: &Table) -> Vec<(u64, u64)> {
        let mut v = Vec::new();
        t.for_each(|r| v.push((r.feature, r.geometry)));
        v
    }

    #[test]
    fn rows_round_trip() {
        let r = Raw::new(7, 9, None, 3).row();
        assert_eq!(
            (r.feature, r.geometry, r.frame, r.crs_tag),
            (TermId(7), TermId(9), None, 3)
        );
        let r = raw(1, 2).row();
        assert_eq!(r.frame, Some([1.0, 2.0, 3.0, 4.0]));
        let b = raw(1, 2).to_bytes();
        assert_eq!(&b[..8], &1u64.to_le_bytes());
        assert_eq!(&b[32..36], &4u32.to_le_bytes());
    }

    #[test]
    fn a_patch_replaces_the_rows_of_its_features() {
        let t = Table::built(0, vec![raw(1, 10), raw(3, 30), raw(3, 31), raw(5, 50)]);
        let t = t
            .patched(
                1,
                vec![
                    (0, vec![raw(0, 1)]),
                    (3, vec![raw(3, 32)]),
                    (5, vec![]),
                    (9, vec![raw(9, 90), raw(9, 91)]),
                ],
            )
            .unwrap();
        assert_eq!(t.generation, 1);
        assert_eq!(all(&t), [(0, 1), (1, 10), (3, 32), (9, 90), (9, 91)]);
        assert_eq!(t.len(), 5);
        let mut out = Vec::new();
        for f in [0, 1, 2, 3, 5, 9] {
            t.rows_of(f, &mut out);
        }
        let got: Vec<(u64, u64)> = out.iter().map(|r| (r.feature, r.geometry)).collect();
        assert_eq!(got, all(&t));
        // Folded into the rows once the patch is large.
        let many: Vec<(u64, Vec<Raw>)> = (100..100 + PATCH_MAX as u64 + 1)
            .map(|f| (f, vec![raw(f, f)]))
            .collect();
        let big = t.patched(2, many).unwrap();
        assert!(big.patch.is_empty());
        assert_eq!(big.len(), 5 + PATCH_MAX + 1);
    }
}
