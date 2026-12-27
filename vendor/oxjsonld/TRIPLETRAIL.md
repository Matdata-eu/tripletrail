# oxjsonld, patched for TripleTrail

Base: oxjsonld 0.2.8

This is [oxjsonld](https://crates.io/crates/oxjsonld) 0.2.8, Oxigraph's JSON-LD parser and
serializer (MIT OR Apache-2.0, by Tpt; used here under the MIT license, see `LICENSE-MIT`),
used through `[patch.crates-io]` in the workspace, `python/Cargo.toml` and `fuzz/Cargo.toml`.
Every change is marked with a `tripletrail:` comment. The first four keep what a document can
take in bounds:

1. **Objects and arrays nest at most 128 levels deep** (`MAX_NESTING`, `parse_event` in
   `src/to_rdf.rs`), as in TriX and RDF/JSON. A deeper document is a syntax error.

2. **Objects in an object are not buffered again** (`Buffered` in `src/buffer.rs`,
   `convert_object` and `convert_value` in `src/expansion.rs`, `replay` in `src/to_rdf.rs`): the
   parser keeps the events of an object until it has seen all of its keys, and did so for each
   object in it once more, so an event was copied once per level. Now the outermost object keeps
   them, and the objects in it are read from there, in time that follows the size of the
   document. Other buffers give their memory back while they are read (`Replay`).

3. **A parse can be stopped** (`set_stop_check` in `src/buffer.rs`): the object at the root is
   converted in one step, once it is read, so the reader of the quads could not stop it. It asks
   every 1,024 events and after each `@context`, and then ends with an error.

4. **Names may not be written out to too much** (`Written` in `src/context.rs`,
   `src/expansion.rs` and `src/to_rdf.rs`): a vocabulary, base address, prefix, type or language of
   the context counts each time it is written out, as in Turtle (`oxttl::written`, a dependency for
   this alone).

5. **A graph container takes a set or a list** (`convert_event` in `src/to_rdf.rs`): `@set` or
   `@list` as the value of a term with `"@container": "@graph"` was a panic, and so it was in
   `@included` when lenient. The nodes in it are read as those of an array.

6. **`["@type", "@set"]` is a container** (`ALLOWED_CONTAINER_MAPPINGS` in `src/context.rs`): its
   entry was not in the sorted order in which it is looked up, so it was refused. In both forms of
   a type container an object may have an `@id` (`ObjectStart` in `src/expansion.rs`): the type
   that the container gives counted as a `@type` written after it.

`Cargo.toml` also asks for `thiserror` 2 (the version the rest of the workspace uses).

To move to a newer oxjsonld: copy it over `src/`, apply the `tripletrail:` changes again, and run
`cargo test --manifest-path vendor/oxjsonld/Cargo.toml --lib`, `tripletrail`'s `json_ld_nested`
and `json_ld_containers` tests, and the server's `nested_input` test.
