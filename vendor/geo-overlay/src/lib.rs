//! The overlays of polygons and the buffers of [`geo`], on TripleTrail's copy of `i_overlay`: see
//! `TRIPLETRAIL.md`.

// tripletrail: this file is not geo's. The modules say `crate::` for what is `geo` here.
#[allow(unused_imports, reason = "what the modules and their tests use of geo")]
use geo::*;

pub mod bool_ops;
pub mod buffer;

pub use bool_ops::{BooleanOps, OpType, unary_union};
pub use buffer::Buffer;

/// Whether a buffer is the one that JTS makes, up to how the arcs are cut into edges.
#[cfg(test)]
fn check_buffer_test_case(actual: &Geometry, expected: &Geometry) -> Result<(), String> {
    let area = |g: &Geometry| match g {
        Geometry::Polygon(p) => MultiPolygon(vec![p.clone()]),
        Geometry::MultiPolygon(m) => m.clone(),
        other => panic!("not an area: {other:?}"),
    };
    let (actual, expected) = (area(actual), area(expected));
    let apart = actual.xor(&expected).unsigned_area();
    if apart <= 0.01 * expected.unsigned_area() {
        Ok(())
    } else {
        Err(format!("{apart} apart: {actual:?} and {expected:?}"))
    }
}
