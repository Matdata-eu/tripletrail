//! Spatial index and spatial FILTER rewriting.
//!
//! [`SpatialIndex`] is an R-tree over every distinct `geo:asWKT` literal in the store, with the
//! parsed geometry kept next to its bounding box. [`rewrite_query`] finds FILTERs that test a
//! store geometry against a constant one (`geof:sfIntersects(?wkt, "POLYGON(...)"^^geo:wktLiteral)`,
//! `geof:distance(?wkt, ...) < 500`, ...) and adds a `VALUES ?wkt { ... }` with the geometries
//! that pass the test, found through the index. The FILTER stays in place, so results are the
//! same as without the rewrite; the evaluator just no longer calls the function on every row.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// What a library crate has to say goes through `tripletrail_geo::messages` (#2238).
#![cfg_attr(not(test), deny(clippy::print_stderr, clippy::print_stdout))]

mod cost;
mod graphs;
mod index;
mod rewrite;
mod sweep;

pub use index::{
    IndexStats, IndexedPredicates, SAVED_KEY_FILE, SavedIndex, SpatialIndex, saved_file_of,
    saved_transform_stamp,
};
pub use rewrite::{
    BUILT_IN_SERVICES, Bounded, Decision, GEOMETRY_BYTES, IdSide, Knn, RewriteStats, SideGeometry,
    SpatialContext, binds_through, box_of, expression_variables, is_sub_select, knn, rewrite_query,
    rewrite_update,
};
