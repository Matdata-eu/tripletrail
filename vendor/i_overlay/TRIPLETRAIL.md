# i_overlay, patched for TripleTrail

Base: i_overlay 4.5.2

This is [i_overlay](https://crates.io/crates/i_overlay) 4.5.2 (MIT OR Apache-2.0, by Nail Sharipov
and contributors; used here under the MIT license, see `LICENSE-MIT`), built as
`tripletrail-i_overlay`, a name of its own (#1879). It does the unions, intersections, differences and
buffers: `vendor/geo-overlay`, a copy of the two modules of `geo` that need it, calls it. The version
of `geo` decides which major version this is. Every change is marked with a
`tripletrail:` comment. The integration tests and pictures of the release are left out.

Issue ent#317: the union of some borders.

- `src/split/solver_fragment.rs`: a place where two edges meet counts whatever column of the
  grid it was found in, and so does the end of an edge on the side of a column. Upstream has both
  corrections in 9.x.
- `src/core/extract.rs`: `check_closed` looks whether every outline is closed before it is walked
  along, and panics when one is not. The functions of `tripletrail-geo` turn that into an error.

Issue ent#321: an overlay stops with its caller.

- `src/watch.rs` (new): the caller sets a watch, which the long loops ask, with the memory that the
  overlay holds. Without one nothing changes. The calls are in `src/split/`, `src/build/sweep.rs`
  and `src/core/extract.rs`.
- `src/split/solver_fragment.rs`: edges that pass many columns of the grid are split with the tree,
  since their parts in all columns take far more memory than the edges.
- `src/split/grid_layout.rs`: how high an edge is in a column is divided, not counted up to.

Tests: `crates/tripletrail-geo/tests/buffers_in_limits.rs`, and here `cargo test --manifest-path vendor/i_overlay/Cargo.toml --lib`.
