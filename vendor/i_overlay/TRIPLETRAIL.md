# i_overlay, patched for TripleTrail

Base: i_overlay 4.5.2

This is [i_overlay](https://crates.io/crates/i_overlay) 4.5.2 (MIT OR Apache-2.0, by Nail Sharipov
and contributors; used here under the MIT license, see `LICENSE-MIT`), used through
`[patch.crates-io]` in the workspace. It does the unions, intersections, differences and buffers of
the `geo` crate, whose version decides which major version this is. Every change is marked with a
`tripletrail:` comment. The integration tests and pictures of the release are left out.

Issue ent#317: the union of some borders.

- `src/split/solver_fragment.rs`: a place where two edges meet counts whatever column of the
  grid it was found in, and so does the end of an edge on the side of a column. Upstream has both
  corrections in 9.x.
- `src/core/extract.rs`: `check_closed` looks whether every outline is closed before it is walked
  along, and panics when one is not. The functions of `tripletrail-geo` turn that into an error.

Tests: `cargo test --manifest-path vendor/i_overlay/Cargo.toml --lib`.
