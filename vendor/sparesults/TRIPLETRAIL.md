# sparesults, patched for TripleTrail

Base: sparesults 0.3.5

This is [sparesults](https://crates.io/crates/sparesults) 0.3.5, Oxigraph's parser and
serializer of SPARQL query results (MIT OR Apache-2.0, by Tpt; used here under the MIT
license, see `LICENSE-MIT`), used through `[patch.crates-io]` in the workspace,
`python/Cargo.toml` and `fuzz/Cargo.toml`. Every change is marked with a `tripletrail:` comment.

It is vendored to move its XML results format from quick-xml 0.37 to 0.41 (#133), for the
same advisories as oxrdfxml (see `vendor/oxrdfxml/TRIPLETRAIL.md`). It parses the answers of
remote endpoints in `SERVICE`.

1. **Text is gathered across events** (`src/xml.rs`, `read_event` and `Text`): quick-xml 0.38
   and later report `&amp;` and character references as events of their own, so the text of
   a `<literal>`, `<uri>` or `<bnode>` is joined from its events before it is read. The
   `trim_text` option is gone; whitespace at the ends of the text is trimmed as it was, but
   not whitespace written as a character reference (`&#32;`).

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

`Cargo.toml` also asks for `thiserror` 2 (the version the rest of the workspace uses).

To move to a newer sparesults: as for oxrdfxml, and run the SPARQL query suites
(`tripletrail-testsuite --suite sparql10 --suite sparql11-query`), whose expected results are
XML.
