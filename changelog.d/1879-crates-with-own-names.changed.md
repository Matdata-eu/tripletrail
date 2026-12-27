- **Rust projects that take the `tripletrail` crate from Git** need no `[patch.crates-io]` lines any
  more, and can have the published `oxigraph` next to it. Remove those lines when you upgrade: Cargo
  finds no such packages at the new tag (#1879, see
  [the library](docs/library.md#add-it-to-your-project)).
