//! What the map, its vector tiles and the OGC API keep of one dataset (#584): one
//! [`MapState`] per dataset entry, made with it and dropped with it, so that deleting a
//! dataset frees its map caches with no call per cache. It holds the caches of `tiles.rs` so
//! far; those of the OGC API, the facet index, the feature list and the geometry boxes are
//! still process-wide statics keyed by dataset id, and move here one module at a time.

use crate::ogc::DataVersion;

pub(crate) struct MapState {
    /// The dataset entry's id, for the caches that have not moved here yet.
    id: u64,
    /// The caches of `tiles.rs`.
    pub(crate) tiles: crate::tiles::TileCaches,
    /// The slot of the dataset's facet index builds, one at a time (#771).
    pub(crate) facet_builds: crate::facet_index::BuildSlot,
}

impl MapState {
    pub(crate) fn new(id: u64) -> Self {
        Self {
            id,
            tiles: crate::tiles::TileCaches::default(),
            facet_builds: crate::facet_index::BuildSlot::default(),
        }
    }

    /// A warm-up of the data version `version` is over (done, failed or out of time): what is
    /// kept of the data before it goes (#511), in every cache.
    pub(crate) fn on_new_version(&self, version: DataVersion) {
        crate::facet_index::forget_older(self.id, version);
        self.tiles.forget_older(version);
    }

    /// The bytes the dataset's map caches hold (`mapCaches` in `/$/stats` and `/$/metrics`).
    pub(crate) fn bytes(&self) -> usize {
        self.tiles.bytes()
            + crate::tiles::features::bytes(self.id)
            + crate::facet_index::bytes(self.id)
            + crate::ogc::cache_bytes(self.id)
    }
}
