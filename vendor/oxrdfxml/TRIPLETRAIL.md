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

4. **An XML literal is read in exclusive canonical form** (`LiteralNamespaces` in
   `src/parser.rs`, #2081): each element declares the namespaces its own name and attributes use,
   not every one the document around it declares. Attributes are sorted, and quotes in text stay
   as they are.

5. **Blank node labels are written as XML names** (`node_id` in `src/serializer.rs`, #2086), a
   different one for each label: `rdf:nodeID="03c2"` is not valid.

6. **What RDF/XML can't write is an error** (`check_triple` in `src/serializer.rs`, #2052): a
   predicate without an XML name at its end, or a literal with a character XML doesn't allow. A
   class without such a name is written as an `rdf:type` property.

7. **An unknown `rdf:parseType` is read as `Literal`** (#2272), as section 7.2.20 of RDF/XML
   says, with a warning on standard error for each value (10 at most), or to the handler of
   `set_warning_handler` (#2238). Upstream leaves the property out without a word.

8. **An XML literal may be empty** (#2251), and **`xml:lang=""` switches the language off**
   (#2259). Upstream refuses both.

9. **Elements nest at most 1,024 deep** (`MAX_ELEMENT_NESTING`, `parse_start_event` in
   `src/parser.rs`): each element is read with what those around it declare, so the time grew
   with the square of the depth.

10. **Names may not be written out to too much** (`written` in `src/parser.rs`): namespaces, base
    addresses, languages and entities are in a document once and in each name made from them again.
    They count each time, as in Turtle (`oxttl::written`), also where an XML literal declares them.

`Cargo.toml` also asks for `thiserror` 2 (the version the rest of the workspace uses).

To move to a newer oxrdfxml: copy it over `src/`, apply the `tripletrail:` changes again (drop
this copy and the patch once a release has them all), and run
`cargo test -p tripletrail --test xml_parsers` and the W3C RDF/XML suites
(`tripletrail-testsuite --suite rdf11-xml --suite rdf12-xml`).
