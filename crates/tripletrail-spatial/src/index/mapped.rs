//! [`Mapped`]: an array on the heap or in a memory-mapped `spatial-*.idx` (#491), so that an
//! index opened from its file stays in the page cache rather than on the heap.

use memmap2::Mmap;
use std::ops::Deref;
use std::sync::Arc;

/// Plain values a file region can be viewed as.
///
/// # Safety
///
/// Implementors are `#[repr(C)]` (or integers) with no padding, accept every bit pattern and
/// have no drop glue.
pub(crate) unsafe trait Pod: Copy + 'static {}

// SAFETY: integers have no padding and accept every bit pattern.
unsafe impl Pod for u8 {}
// SAFETY: as above.
unsafe impl Pod for u32 {}
// SAFETY: as above.
unsafe impl Pod for u64 {}

/// Values on the heap, or `len` values at byte `offset` of a read-only map.
pub(crate) enum Mapped<T: Pod> {
    Owned(Vec<T>),
    Map {
        map: Arc<Mmap>,
        offset: usize,
        len: usize,
    },
}

impl<T: Pod> Default for Mapped<T> {
    fn default() -> Self {
        Self::Owned(Vec::new())
    }
}

impl<T: Pod> From<Vec<T>> for Mapped<T> {
    fn from(v: Vec<T>) -> Self {
        Self::Owned(v)
    }
}

impl<T: Pod> Clone for Mapped<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Owned(v) => Self::Owned(v.clone()),
            Self::Map { map, offset, len } => Self::Map {
                map: Arc::clone(map),
                offset: *offset,
                len: *len,
            },
        }
    }
}

impl<T: Pod> Deref for Mapped<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        match self {
            Self::Owned(v) => v,
            Self::Map { map, offset, len } => {
                // SAFETY: `Mapped::view` checked that the range is inside the map and aligned
                // for `T`, and `T: Pod` accepts any bytes. The map is read-only and lives as
                // long as `self`.
                unsafe { std::slice::from_raw_parts(map.as_ptr().add(*offset).cast::<T>(), *len) }
            }
        }
    }
}

impl<T: Pod> Mapped<T> {
    /// A view of `len` values at byte `offset` of `map`; `None` when the region runs past the
    /// end of the file or is not aligned for `T`, or on a big-endian machine (the file is
    /// little-endian).
    pub(crate) fn view(map: &Arc<Mmap>, offset: usize, len: usize) -> Option<Self> {
        let end = offset.checked_add(len.checked_mul(size_of::<T>())?)?;
        let aligned = (map.as_ptr() as usize + offset).is_multiple_of(align_of::<T>());
        (end <= map.len() && aligned && cfg!(target_endian = "little")).then(|| Self::Map {
            map: Arc::clone(map),
            offset,
            len,
        })
    }

    /// Whether the values are on the heap.
    pub(crate) fn is_owned(&self) -> bool {
        matches!(self, Self::Owned(_))
    }

    /// The heap bytes the values take (none when mapped).
    pub(crate) fn heap_size(&self) -> usize {
        match self {
            Self::Owned(v) => v.capacity() * size_of::<T>(),
            Self::Map { .. } => 0,
        }
    }

    pub(crate) fn shrink_to_fit(&mut self) {
        if let Self::Owned(v) = self {
            v.shrink_to_fit();
        }
    }
}

/// The bytes of `values`, as the file holds them (little-endian).
pub(crate) fn bytes_of<T: Pod>(values: &[T]) -> &[u8] {
    // SAFETY: `T: Pod` has no padding, so every byte of the slice is initialised.
    unsafe {
        std::slice::from_raw_parts(values.as_ptr().cast::<u8>(), std::mem::size_of_val(values))
    }
}

/// Values from a saved index file (mapped, or on the heap when there is none), with those
/// appended since on the heap (#702): a slot added after the file was saved, or read from its
/// delta, does not copy the mapped ones onto the heap.
#[derive(Clone, Default)]
pub(crate) struct Appended<T: Pod> {
    base: Mapped<T>,
    tail: Vec<T>,
}

impl<T: Pod> From<Vec<T>> for Appended<T> {
    fn from(v: Vec<T>) -> Self {
        Self {
            base: Mapped::from(v),
            tail: Vec::new(),
        }
    }
}

impl<T: Pod> std::ops::Index<usize> for Appended<T> {
    type Output = T;

    fn index(&self, i: usize) -> &T {
        match i.checked_sub(self.base.len()) {
            None => &self.base[i],
            Some(t) => &self.tail[t],
        }
    }
}

impl<T: Pod> Appended<T> {
    /// `base` with `tail` after it.
    pub(crate) fn new(base: Mapped<T>, tail: Vec<T>) -> Self {
        Self { base, tail }
    }

    pub(crate) fn len(&self) -> usize {
        self.base.len() + self.tail.len()
    }

    /// The values before the appended ones.
    pub(crate) fn into_base(self) -> Mapped<T> {
        self.base
    }

    pub(crate) fn push(&mut self, v: T) {
        self.tail.push(v);
    }

    /// The values in two runs: those before the appended ones, then the appended ones.
    pub(crate) fn parts(&self) -> (&[T], &[T]) {
        (&self.base, &self.tail)
    }

    /// The values from `from` on.
    pub(crate) fn iter_from(&self, from: usize) -> impl Iterator<Item = T> + '_ {
        let base = self.base.get(from..).unwrap_or_default();
        let tail = &self.tail[from.saturating_sub(self.base.len()).min(self.tail.len())..];
        base.iter().chain(tail).copied()
    }

    /// Whether the values before the appended ones are mapped from a file.
    pub(crate) fn is_mapped(&self) -> bool {
        !self.base.is_owned()
    }

    pub(crate) fn heap_size(&self) -> usize {
        self.base.heap_size() + self.tail.capacity() * size_of::<T>()
    }

    pub(crate) fn shrink_to_fit(&mut self) {
        self.base.shrink_to_fit();
        self.tail.shrink_to_fit();
    }
}
