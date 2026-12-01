//! What the map, its vector tiles and the OGC API keep of one dataset (#584): one
//! [`MapState`] per dataset entry, made with it and dropped with it, so that deleting a
//! dataset frees its map caches with no call per cache. It holds the caches of `tiles.rs` and
//! of the OGC API (`ogc.rs`) so far; those of the facet index, the feature list and the
//! geometry boxes are still process-wide statics keyed by dataset id, and move here one module
//! at a time.

use crate::ogc::DataVersion;

pub(crate) struct MapState {
    /// The dataset entry's id, for the caches that have not moved here yet.
    id: u64,
    /// The caches of `tiles.rs`.
    pub(crate) tiles: crate::tiles::TileCaches,
    /// The caches of the OGC API (`ogc.rs`): collections, extents and counts.
    pub(crate) ogc: crate::ogc::OgcCaches,
}

impl MapState {
    pub(crate) fn new(id: u64) -> Self {
        Self {
            id,
            tiles: crate::tiles::TileCaches::default(),
            ogc: crate::ogc::OgcCaches::default(),
        }
    }

    /// A warm-up of the data version `version` is over (done, failed or out of time): what is
    /// kept of the data before it goes (#511), in every cache.
    pub(crate) fn on_new_version(&self, version: DataVersion) {
        crate::facet_index::forget_older(self.id, version);
        self.tiles.forget_older(version);
    }

    /// Drops the dataset's map caches until they hold at most `target` bytes, under its memory
    /// quota and before the engine's indexes (#583), cheapest to make again first: the kept
    /// tiles and facet counts, the kept feature lists, the facet indexes of limited views, then
    /// the default view's. Answers what went, by its name in the log. The OGC API's
    /// collections stay: every request reads them.
    pub(crate) fn shrink(&self, target: usize) -> Vec<&'static str> {
        let steps: [(&'static str, &dyn Fn()); 4] = [
            ("mapTiles", &|| self.tiles.clear()),
            ("mapFeatureLists", &|| {
                crate::tiles::features::forget(self.id)
            }),
            ("facetIndexesOfLimitedViews", &|| {
                crate::facet_index::forget_views(self.id, true);
            }),
            ("facetIndexes", &|| {
                crate::facet_index::forget_views(self.id, false);
            }),
        ];
        let mut dropped = Vec::new();
        for (name, step) in steps {
            let before = self.bytes();
            if before <= target {
                break;
            }
            step();
            if self.bytes() < before {
                dropped.push(name);
            }
        }
        dropped
    }

    /// The bytes the dataset's map caches hold (`mapCaches` in `/$/stats` and `/$/metrics`).
    pub(crate) fn bytes(&self) -> usize {
        self.tiles.bytes()
            + crate::tiles::features::bytes(self.id)
            + crate::facet_index::bytes(self.id)
            + self.ogc.bytes()
    }
}
