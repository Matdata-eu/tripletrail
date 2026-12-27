# oxrdfio, for TripleTrail

Base: oxrdfio 0.2.8

This is [oxrdfio](https://crates.io/crates/oxrdfio) 0.2.8, Oxigraph's parser and serializer of all RDF formats (MIT OR Apache-2.0, by Tpt; used here
under the MIT license, see `LICENSE-MIT`), built as `tripletrail-oxrdfio`. Its sources in `src/` are
unchanged. It is here because it asks for exact versions of crates that TripleTrail patches
(`oxjsonld`, `oxrdfxml`, `oxttl`). With its own name and theirs, a project that depends on `tripletrail` builds without
patches, and can have the published `oxrdfio` next to it (#1879, decision record 0018).

`Cargo.toml` names the copies in `vendor/` as its dependencies, and leaves out the tests, the
benchmarks and what only they need. `oxrdf`, `oxiri` and `oxsdatatypes` stay the published ones, so
that an RDF term is the same type in both.

To move to a newer oxrdfio: copy it over `src/`, take over the changes of its `Cargo.toml`, and move the
other Oxigraph crates in `vendor/` along: it names the exact version of each.
