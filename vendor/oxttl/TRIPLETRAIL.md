# oxttl, patched for TripleTrail

Base: oxttl 0.2.6

This is [oxttl](https://crates.io/crates/oxttl) 0.2.6, Oxigraph's N-Triples, N-Quads, Turtle,
TriG and N3 parser and serializer (MIT OR Apache-2.0, by Tpt; used here under the MIT license,
see `LICENSE-MIT`), used through `[patch.crates-io]` in the workspace, `python/Cargo.toml` and
`fuzz/Cargo.toml`. Every change is marked with a `tripletrail:` comment.

It is vendored to take Oxigraph's "Limit triple term nesting to 128 in the parsers" (Oxigraph
PR 2019) before an oxttl release has it (0.2.6 does not).

1. **Triple terms nest at most 128 levels deep** (`src/lib.rs`: `MAX_NUMBER_OF_NESTED_TRIPLES`;
   `src/line_formats.rs` for N-Triples and N-Quads; `src/terse.rs`,
   `too_many_nested_triple_terms`, for Turtle and TriG): a deeper `<<( … )>>` is a syntax
   error, "Too many nested triple terms". Much deeper terms could overflow the stack when they
   were cloned, dropped or printed. The tests are upstream's (`nested_triple_term_limit` in
   `src/ntriples.rs`, `src/turtle.rs`, `src/trig.rs`).

2. **No escaped local names in the Turtle and TriG serializers** (`src/trig.rs`, `TurtleTerm`,
   #1397): a local name that would need a `\` escape (`/`, `%`, `#`, a final `.`...) is written
   as the full IRI, not as `era:habd\/a`. The test is `test_write_longest_prefix_without_escapes`
   in `src/trig.rs`; upstream's `test_write` expects `<http://example.com/p/o.>` where upstream
   writes `exl:o\.`.

3. **A byte order mark at the start of a document is skipped** (`src/toolkit/lexer.rs`,
   `skip_byte_order_mark`, #2079), as `riot` does. Files saved on Windows often start with one.
   Anywhere else it is still a syntax error. The test is `byte_order_mark` in
   `src/ntriples.rs`.

4. **Language tags are written in the form of RFC 5646** (`src/language.rs`, used by
   `src/ntriples.rs`, `src/nquads.rs` and `src/trig.rs`, #2073): `"colour"@en-GB`, as Jena
   does, where oxrdf keeps and prints `en-gb`. The module is public: the other vendored crates
   and TripleTrail's own writers use it. The terms themselves, and `Display`, stay as they are.

5. **Lists and blank nodes nest at most 65,536 levels deep** in Turtle and TriG
   (`src/terse.rs`, `MAX_NESTING`), and about so many in N3, formulas too (`src/n3.rs`): the parser keeps each level until it ends, so a small
   document of brackets took a hundred times its size. A long list is not deep.

6. **Names may not be written out to too much** (`src/written.rs`; `src/toolkit/parser.rs`,
   `src/lexer.rs`, `src/terse.rs`, `src/n3.rs`): a prefix or base address is in a document once and
   in each term made from it again, so a small document could take all the memory. Names of more
   than 256 bytes are counted as they are written out, and past 32 MiB and 16 times what is read
   of the document the parse ends with an error. A document parsed from a reader has no such limit,
   unless the parser is made in `written::limited`. The module is public: the other vendored parsers
   and TripleTrail's own readers count with it.

`Cargo.toml` also asks for `thiserror` 2 (the version the rest of the workspace uses).

To move to a newer oxttl: copy it over `src/` and apply the `tripletrail:` changes again (if
the release has the nesting limit, change 1 can go), and run `cargo test --features rdf-12`
here and the W3C Turtle suites (`tripletrail-testsuite --suite rdf12-turtle --suite
rdf12-n-triples`).
