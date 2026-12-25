# oxrdfxml, patched for TripleTrail

Base: oxrdfxml 0.2.6

This is [oxrdfxml](https://crates.io/crates/oxrdfxml) 0.2.6, Oxigraph's RDF/XML parser and
serializer (MIT OR Apache-2.0, by Tpt; used here under the MIT license, see `LICENSE-MIT`),
used through `[patch.crates-io]` in the workspace, `python/Cargo.toml` and `fuzz/Cargo.toml`.
Every change is marked with a `tripletrail:` comment.

It was vendored to move it from quick-xml 0.37 to 0.41 (#133): 0.37 has two denial-of-service
advisories, RUSTSEC-2026-0194 (quadratic duplicate-attribute check) and RUSTSEC-2026-0195
(unbounded namespace declarations). 0.2.6 is on quick-xml 0.42 and gathers text across events
itself (#1444); these changes are what it still lacks:

1. **DOCTYPE entities are capped at 1 MiB** (`MAX_ENTITY_SIZE`, #133): an entity declared from
   others grew with each level, so a few lines of DOCTYPE could take all the memory. Upstream
   caps the nesting of entity references in attribute values only.

2. **Triple terms nest at most 128 levels deep** (`src/parser.rs`, `rdf:parseType="Triple"`):
   a deeper one is a syntax error, as in Oxigraph PR 2019 (see `vendor/oxttl/TRIPLETRAIL.md`).

3. **Language tags are written in the form of RFC 5646** (`src/serializer.rs`, with
   `oxttl::language`, #2073): `xml:lang="en-GB"`, not `en-gb`. The crate depends on the vendored
   oxttl for it.

`Cargo.toml` also asks for `thiserror` 2 (the version the rest of the workspace uses).

To move to a newer oxrdfxml: copy it over `src/`, apply the `tripletrail:` changes again (drop
this copy and the patch once a release has both), and run
`cargo test -p tripletrail --test xml_parsers` and the W3C RDF/XML suites
(`tripletrail-testsuite --suite rdf11-xml --suite rdf12-xml`).
