- **Rust projects that take the `tripletrail` crate from Git** no longer need a patch line for each of
  Oxigraph's crates, only the one for `i_overlay`, and can have the published `oxigraph` next to it.
  Remove the old lines when you upgrade: Cargo finds no such package at the new tag (#1879, see
  [the library](docs/library.md#add-it-to-your-project)).
