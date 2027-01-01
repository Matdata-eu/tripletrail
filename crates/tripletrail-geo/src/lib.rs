//! GeoSPARQL 1.1 (`geof:`) and PostGIS-style (`st:ST_*`) functions, registered on Oxigraph's
//! [`SparqlEvaluator`] through its custom function hook.
//!
//! Geometries are `geo:wktLiteral`s. Parsed geometries are cached by literal value so a
//! literal is parsed once per process rather than once per function call; this stands in for
//! the pre-parsed geometry store of the architecture until the own storage layer exists.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// What a library crate has to say goes through `tripletrail_geo::messages` (#2238).
#![cfg_attr(not(test), deny(clippy::print_stderr, clippy::print_stdout))]

mod accessor;
mod collections;
mod crs;
mod csg;
mod date_line;
mod dggs;
mod fast;
mod file_crs;
pub mod formats;
mod functions;
mod geosparql11;
mod gml;
mod grid;
mod hash;
mod hausdorff;
mod heights;
mod hull3d;
mod jena;
mod letters;
mod literal;
pub mod messages;
mod mixed;
pub mod mvt;
mod national;
mod offset;
mod ordinates;
mod overlay;
mod pipeline;
mod postgis;
mod postgis_3d;
mod postgis_p2;
mod postgis_processing;
mod postgis_shapes;
mod postgis_zm;
mod predicate;
pub mod rail;
mod segments;
mod setops;
pub mod sets;
mod simplify;
mod skeleton;
mod solid;
pub mod srs;
pub mod sync;
mod ticking;
mod triangles;
mod valid;
mod vertical;
mod voronoi;
mod wkt_out;
/// Cooperative cancellation, shared with the routing algorithms.
pub use accessor::Accessor;
pub use ticking::{Limits, limited};
pub use tripletrail_routing::cancel;

pub use crs::{
    Affected, NO_BD72_GEOMETRY, NO_BD72_GRID, TRANSFORM_VERSION, crs_arg, describe_transform_stamp,
    frame_box, ground_latitude, in_degrees, is_measured_on_the_ground,
    is_supported as is_supported_crs, metres_per_unit, most_units_per_metre, set_bd72_grid,
    stamp_is_current, transform, transform_geom, transform_stamp, transform_stamp_for,
    uses_bd72_grid,
};
pub use date_line::as_drawn;
pub use dggs::H3_LITERAL;
pub use file_crs::{crs_of_name, crs_of_prj};
pub use functions::{
    Func, FunctionTable, GEOF, ST, function, function_table, line_metres, register, register_with,
    register_with_source, strict_crs, with_strict_crs,
};
pub use geosparql11::{aggregate_functions, as_geojson, as_geojson_value};
pub use hash::{FastBuildHasher, SampledHasher};
pub use jena::{JENA_EARTH_RADIUS, metres_in_unit};
pub use literal::{
    Crs, GEOJSON_LITERAL, GML_LITERAL, Geom, GeometrySource, KML_LITERAL, PreparedCell, Surface,
    SurfaceKind, WKT_LITERAL, Zm, cache_enabled, clear_cache, geom_literal, is_geometry_datatype,
    parse_wkt_literal, parse_wkt_literal_uncached, set_cache_enabled, with_geometry_source,
    wkt_literal,
};
pub use mixed::{
    EmptyCall, MixedCrs, blocked_call, mixed_crs_notes, noting_mixed_crs, undecided_times,
    unknown_pattern_letter,
};
pub use postgis_processing::{wkb, wkb_literal};
pub use predicate::{GeomPredicate, geom_predicate};
pub use rail::RAIL;
