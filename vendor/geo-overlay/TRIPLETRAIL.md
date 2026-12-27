# geo's overlays, for TripleTrail

Base: geo 0.33.1

These are the modules `bool_ops` and `buffer` of [geo](https://crates.io/crates/geo) 0.33.1 (MIT OR
Apache-2.0, by the GeoRust developers; used here under the MIT license, see `LICENSE-MIT`), the only
two that call `i_overlay`. They are built as the crate `tripletrail-geo-overlay` on
`vendor/i_overlay`, TripleTrail's copy, so that a project that depends on `tripletrail` gets that
copy without a patch line (#1879, decision record 0018). The rest of `geo`, and the geometry types,
come from the published crate.

What differs from geo, each marked with a `tripletrail:` comment:

- `src/lib.rs` is ours: it brings what the modules use of `geo` under `crate::`, so their paths stay.
- `src/buffer.rs`: the `match` over the kinds of geometry is written out.
- The tests on the files of JTS and of `geo-test-fixtures` are left out, because geo does not publish
  them. The other tests compare a buffer with that of JTS by the area between them.

`Cargo.toml` turns on `allow_multithreading` of `i_overlay`, as geo's default features do.

To move to a newer geo: copy the two modules again, apply the changes, see which version of
`i_overlay` it asks for, and run `cargo test --manifest-path vendor/geo-overlay/Cargo.toml --lib`
and the tests of `tripletrail-geo`.
