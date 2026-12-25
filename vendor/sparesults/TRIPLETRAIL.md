# sparesults, patched for TripleTrail

Base: sparesults 0.3.6

This is [sparesults](https://crates.io/crates/sparesults) 0.3.6, Oxigraph's parser and
serializer of SPARQL query results (MIT OR Apache-2.0, by Tpt; used here under the MIT
license, see `LICENSE-MIT`), used through `[patch.crates-io]` in the workspace,
`python/Cargo.toml` and `fuzz/Cargo.toml`. Every change is marked with a `tripletrail:` comment.

It was vendored to move its XML results format from quick-xml 0.37 to 0.41 (#133), for the
same advisories as oxrdfxml (see `vendor/oxrdfxml/TRIPLETRAIL.md`). 0.3.6 is on quick-xml 0.42
itself (#1444); the changes below are what it still lacks. It parses the answers of
remote endpoints in `SERVICE`.

1. **Whitespace written as a character reference is kept** (`src/xml.rs`, `Text`): 0.3.6 gathers
   the text of a `<literal>`, `<uri>` or `<bnode>` from its text and entity reference events and
   trims whitespace at its ends after decoding them, so a `&#32;` that its own serializer writes
   to keep a literal's leading or trailing space was trimmed too. Only whitespace written as
   such is trimmed (#133).

2. **The CSV and TSV term writers are public** (`src/csv.rs`, `src/lib.rs`: `write_csv_term`,
   `write_tsv_term`, hidden from the docs), so that TripleTrail's server writes each distinct
   term of an answer kept as term ids once, byte for byte as the serializer would (#11).

3. **A CSV field is quoted whatever its term** (`src/csv.rs`, `write_csv_term`, #714): an IRI
   holding a comma, and a triple term with one in any part, is written as one quoted field,
   as literals were; upstream wrote IRIs as they are.

4. **Escaping copies the text between escapes** (`src/csv.rs`, `write_escaped_csv_string`,
   `write_tsv_quoted_str`, #722): the runs between the characters escaped are copied whole
   rather than a character at a time. The output is the same.

5. **Triple terms nest at most 128 levels deep** (`src/json.rs`, `src/xml.rs`, Oxigraph PR
   2019, see `vendor/oxttl/TRIPLETRAIL.md`): a deeper one in a JSON or XML answer is a syntax
   error. An XML `<triple>` must also have exactly one `<subject>`, `<predicate>` and
   `<object>`.

6. **A literal's text is kept whole** (`src/xml.rs`, `Text::take`, #1455): 0.3.6 trims
   whitespace at the ends of every element's text, so `<literal> a </literal>` from an
   endpoint that writes plain spaces read as `"a"`. A literal's text is now kept as it is,
   whitespace and all; the whitespace between elements, and at the ends of `<uri>`, `<bnode>`
   and `<boolean>`, is still dropped. Tests: `xml::tests` (run with
   `cargo test --manifest-path vendor/sparesults/Cargo.toml --lib`).

7. **Language tags are written in the form of RFC 5646** (`src/json.rs`, `src/xml.rs`, and TSV in
   `src/csv.rs`, with `oxttl::language`, #2073): `en-GB`, not `en-gb`. The crate depends on the
   vendored oxttl for it.

`Cargo.toml` also asks for `thiserror` 2 (the version the rest of the workspace uses).

To move to a newer sparesults: as for oxrdfxml, and run the SPARQL query suites
(`tripletrail-testsuite --suite sparql10 --suite sparql11-query`), whose expected results are
XML.
