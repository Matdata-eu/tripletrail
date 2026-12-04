//! What the map, its vector tiles and the OGC API keep of one dataset (#584): one
//! [`MapState`] per dataset entry, made with it and dropped with it, so that deleting a
//! dataset frees its map caches with no call per cache. It holds the caches of `tiles.rs`, of
//! the OGC API (`ogc.rs`), the facet indexes (`facet_index.rs`), the feature lists
//! (`tiles/features.rs`) and the boxes of line ways (`geometry_ways.rs`).

use crate::ogc::DataVersion;

#[derive(Default)]
pub(crate) struct MapState {
    /// The caches of `tiles.rs`.
    pub(crate) tiles: crate::tiles::TileCaches,
    /// The caches of the OGC API (`ogc.rs`): collections, extents and counts.
    pub(crate) ogc: crate::ogc::OgcCaches,
    /// The facet indexes of the collections, by view and data version.
    pub(crate) facets: crate::facet_index::FacetIndexes,
    /// The feature lists of `/tiles/features`, by view, data version and filters.
    pub(crate) features: crate::tiles::features::FeatureLists,
    /// The features of the map's text searches (`q=`), by view, data version and search (#935).
    pub(crate) matches: crate::tiles::matches::SearchMatches,
    /// The boxes of the collections' line ways (`geometry_ways.rs`), by view, store
    /// generation and way.
    pub(crate) boxes: crate::geometry_ways::SharedBoxes,
}

impl MapState {
    /// A warm-up of the data version `version` is over (done, failed or out of time): what is
    /// kept of the data before it goes (#511), in every cache.
    pub(crate) fn on_new_version(&self, version: DataVersion) {
        self.facets.forget_older(version);
        self.tiles.forget_older(version);
        self.matches.forget_older(version);
    }

    /// Drops the dataset's map caches until they hold at most `target` bytes, under its memory
    /// quota and before the engine's indexes (#583), cheapest to make again first: the kept
    /// tiles and facet counts, the kept text search matches (#935), the kept feature lists and
    /// items orders, the facet indexes of limited views, then the default view's. Answers what went, by its name in the log. The OGC API's
    /// collections stay: every request reads them.
    pub(crate) fn shrink(&self, target: usize) -> Vec<&'static str> {
        let steps: [(&'static str, &dyn Fn()); 6] = [
            ("mapTiles", &|| self.tiles.clear()),
            ("mapSearchMatches", &|| self.matches.forget()),
            ("mapFeatureLists", &|| self.features.forget()),
            ("ogcItemOrders", &|| self.ogc.forget_orders()),
            ("facetIndexesOfLimitedViews", &|| {
                self.facets.forget_views(true);
            }),
            ("facetIndexes", &|| {
                self.facets.forget_views(false);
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
            + self.matches.bytes()
            + self.features.bytes()
            + self.facets.bytes()
            + self.ogc.bytes()
    }
}
