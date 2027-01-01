# spareval, patched for TripleTrail

Base: spareval 0.2.10

This is [spareval](https://crates.io/crates/spareval) 0.2.10 (#1340, #1444), Oxigraph's SPARQL evaluator
(MIT OR Apache-2.0, by Tpt; used here under the MIT license, see `LICENSE-MIT`), built as
`tripletrail-spareval`, a name of its own (#1879). Every change
is marked with a `tripletrail:` comment. Besides those, `Cargo.toml` asks for `thiserror` 2 (the
version the rest of the workspace uses).

1. **Literals keep their datatype and lexical form** (issue #379, `src/dataset.rs`,
   `src/expression.rs`, `src/eval.rs`, `src/lib.rs`). spareval turned every literal into a
   typed value: `"5"^^xsd:long` became the integer 5, `"01"^^xsd:integer` the integer 1, and
   `xsd:dateTimeStamp` a `dateTime`. A literal computed from one (`STRDT`, a literal in the
   query, a custom function's result such as `xsd:long(...)`) was written back as
   `"5"^^xsd:integer`, and `STR`, `LANG` and `DATATYPE` of a stored literal gave the base type
   and the canonical form.
   - `ExpressionTerm::from_literal_as_written` keeps such a literal as an `OtherTypedLiteral`
     with its own datatype and lexical form. `STRDT`, literals in expressions and custom
     function results use it.
   - `STR`, `LANG` and `DATATYPE` of a variable read the stored literal that way, through the
     new context method `build_externalize_written_term`. Other expressions read variables by
     their value, as before, so sums, filters and sorts on stored `xsd:int` cost what they did.
   - `ExpressionTerm::value` gives the typed value where a value is needed: comparisons,
     arithmetic, the effective boolean value, casts and every function argument except those
     of `STR`, `LANG` and `DATATYPE` (`build_value_evaluator`, which parses a literal constant
     once).
   Fixes W3C dawg-str-1 and dawg-str-2.
2. **`MINUS` inside `GRAPH ?g` does not share the graph variable** (issue #427,
   `src/eval.rs`): sparopt's `Minus::graph_variable` (a TripleTrail change too) names it, and
   `are_compatible_and_not_disjointed_except` requires both rows to agree on it without
   counting it as shared. Before, `GRAPH ?g { ?a :p :o MINUS { ?b :p :o OPTIONAL { ?a :q ?z } } }`
   removed every row, because each pair of rows had the bound `?g` in common.
3. **`GROUP_CONCAT` gives a simple literal** (`src/eval.rs`), also when every value has the
   same language tag, as the W3C tests agg-groupconcat-04 and 06 and Jena have it. Upstream
   kept the common tag.
4. **`=` and `!=` on dates and times follow their order** (`src/expression.rs`,
   `temporal_equals`). A value with a timezone and one without that are less than 14 hours
   apart compare as indeterminate, so `=` and `!=` are errors (W3C open-world date-2).
   Upstream's `==` gave `false`, so `!=` was true.
5. **A `+` or `*` path keeps its ends per start term** (`src/eval.rs`, `PathMemo`). A path
   joined to the rows of another pattern is evaluated once per row: `?s rdf:type/rdfs:subClassOf+
   ?o` walked the class hierarchy once per `rdf:type` triple (95,522 times for 104 classes on
   BSBM 1M). A path with a closure now keeps the ends it found per start (or, bound the other
   way, per end) term and graph for the rest of that evaluation, up to 2^20 terms in all, so it
   walks once per class. An evaluation that gives an error, or more ends than may still be
   kept, streams as before and is not kept. Where starts rarely repeat (a path in `EXISTS` per
   subject), keeping them only costs: after 1,024 lookups the memo is given up on unless a
   quarter of them found their start kept.
6. **Cross joins stop when the query is cancelled** (issue #467, `src/eval.rs`,
   `CartesianProductJoinIterator`, `HashJoinIterator`). The cancellation token was only
   checked when a quad is read, and a cross join reads none while it combines its sides, so a
   timeout did not stop `?a ?b ?c . ?d ?e ?f . ?g ?h ?i`. The cross join now makes the rows
   of a probe tuple one at a time (in upstream's order) instead of buffering all of them,
   checks the token every 4,096 rows, and the hash join checks it per probe tuple. Once
   cancelled, both give the error once and then end, as consumers that collect errors (a
   `COUNT`, a join's build side) keep pulling.

7. **Custom functions are shared, and read their query's cancellation from the call** (#186,
   `src/lib.rs`, `src/eval.rs`, `src/expression.rs`). The function registry of an evaluator
   is behind an `Arc`, so cloning an evaluator, and each execution, no longer copies a
   thousand functions. A custom function runs with its query's cancellation token set for
   the call: [`custom_function_call_cancelled`] says whether it was cancelled, so functions
   registered once for every query (TripleTrail's geo functions) still stop with a timeout.

8. **An expression left without a value by a cancellation fails the query** (#235,
   `src/eval.rs`, `Filter` and `Extend`). A custom function whose own work was cancelled (a
   user-defined function whose body hit the timeout) can only return no value. When a `BIND`
   or `FILTER` expression has no value and the query's token is cancelled, the query now
   ends with the cancellation error instead of leaving the variable unbound or dropping the
   row.

9. **Bounded property paths** (#234, `src/eval.rs`, `PropertyPath::Bounded`, `bounded_walk`):
   the ends of the walks of `min` to `max` steps, each end once. The walk keeps every node of
   each level up to `min` steps (a node may be an end at several lengths), then goes on
   breadth first with a visited set up to `max`; `{0,m}` matches zero steps as `p*` does.

10. **A default graph that merges several graphs holds each triple once** (#778, #799,
   `src/eval.rs`, `internal_quads_for_pattern`): the union of all graphs and `FROM` with
   several graphs read each graph, so a triple stored in two of them was matched twice, and
   counts, joins and paths over it were too high on Oxigraph's store (`--store oxigraph`).
   A triple is now kept from one graph only, checked with a lookup and no set of the triples
   seen: for the union, the graph a lookup of the triple reports first (no lookup when there
   are no named graphs); for `FROM`, the first listed graph that holds it. The TripleTrail store
   merges the graphs itself (#376) and reads them as one default graph, so it does not take
   this branch.
11. **A zero-length path matches a term that is in no triple** (#814, `src/eval.rs`,
   `zero_length_or`): `<x> :p* ?o` gave no row when `<x>` is no subject or object of the
   graph; it now gives `?o = <x>`, as SPARQL's zero-length path, Jena and the TripleTrail store
   (which rewrites such patterns itself, `crates/tripletrail/src/zero_length.rs`) do, and
   `<x> :p* <x>` and `<x> :p? <x>` hold. Only for a constant of the pattern
   (`PathEvaluator::constant_end`): a value bound by the rest of the query is matched only
   when it is a node, as W3C `values_and_path` asks. Paths of one step or more from such a
   term still match nothing. Inside `GRAPH ?g` it is unchanged: the graphs enumerated are those that
   hold the term.
12. **Solutions can carry another form of themselves** (#11, `src/model.rs`,
   `QuerySolutionIter::with_attachment` and `attachment`): the id executor attaches its table
   of term ids, from which the server writes SPARQL JSON, CSV and TSV without a `Term` per
   cell. The iterator still gives every solution, so any other reader is unaffected.
13. **`REPLACE` reads its replacement string as Jena does** (#726, `src/expression.rs`,
   `regex_replace`): Java's `Matcher.appendReplacement` rules (`$1x` is group 1 then `x`, `\$` a
   dollar, `\\` a backslash, an invalid replacement an error) instead of the regex crate's. The id
   kernel (`crates/tripletrail/src/idstring.rs`) calls the same function.
14. **A function it does not know can be an error for each row** (#897, `src/eval.rs`,
   `set_unknown_function_handler`; `src/expression.rs`, `ExpressionEvaluatorContext::unknown_function`):
   once a handler is set, a call of a custom function the evaluator does not know evaluates to an
   error (unbound), as in Jena, instead of failing the query with `UnsupportedCustomFunction`;
   the handler hears of each such name once per query, with the names the evaluator knows.
   Contexts other than the evaluator's (the id kernels') still fail, so their callers fall back.
15. **A cancellation token can have a parent** (#878, `src/eval.rs`, `CancellationToken::child`):
   a child token is cancelled when it or any token it came from is, so the queries of one
   request each keep their own time limit and all stop when the request does.
   A token holds two `Arc`s (#2605): the flags, and what one query shares (`QueryState`). Every
   lookup copies the token, so put a new field in one of those instead of in an `Arc` of its own.
16. **`NOW()` is read on its first call** (#971, `src/eval.rs`, `SimpleEvaluator::now`): the
   local time (whose time zone costs a file read) was read for every query; it is now read when
   a query first calls `NOW()`, and every call of that query still gets the same value.
17. **`COUNT(expr)` skips the rows its expression fails on** (#1271, `src/eval.rs`,
   `AccumulatorWrapper::CountExpression` and `CountDistinctExpression`): an error in one row made
   the whole count an error (unbound); now that row is not counted and the others are, as in
   Jena and Oxigraph, with or without `DISTINCT`. The internal-term path (`CountInternal`) already
   did this.
18. **Casts, comparisons and derived integers follow XSD as Jena and Oxigraph 0.5.14 do** (#1272):
   - a cast from a string reads it after whitespace collapse (`src/expression.rs`, `xsd_trim`):
     `xsd:integer(" 12 ")` is 12;
   - a cast to `xsd:double` or `xsd:float` takes only XSD's lexical forms (`is_double_lexical`):
     `INF`, `+INF`, `-INF` and `NaN`, not Rust's `inf`, `infinity` or `nan`;
   - `--02-29` casts to `xsd:gMonthDay` (`february_29`), kept as written, as oxsdatatypes 0.2.4
     refused it (0.2.5, used since #1444, takes it too);
   - booleans compare, `false < true` (`partial_cmp_literals`);
   - an integer outside the range of its derived type (`"300"^^xsd:byte`) is ill-typed, with no
     numeric value (`src/dataset.rs`, `in_derived_integer_range`, also used by the id executor).
19. **`GROUP_CONCAT` takes every value, not only strings** (#1794, `src/eval.rs`,
   `GroupConcatAccumulator`): a literal gives its lexical form as stored (`01`, `1.0`), an IRI its
   text and a blank node `_:label`, as Jena 5.6 and 6.4 do; one number made the whole aggregate an
   error. An unbound value or an error still does, as in Jena.
20. **`DESCRIBE` reads the named graphs too** (#2075, `src/eval.rs`, `quads_to_describe`): the
   triples of the resource in every graph of the query's dataset, each once, as Jena does. It
   read the default graph only. `FROM` and `FROM NAMED` still decide which graphs those are.
21. **An alternative path keeps its duplicates** (#2071, `src/eval.rs`): `p|q` is the union of its
   sides (SPARQL 1.1, 18.4), so a pair both join is two solutions, also inside `GRAPH`, in a
   sequence and in `!(p|^q)`. It was deduplicated. With both ends bound, `closed_count_in_graph`
   counts the solutions. `*`, `+`, `?` and `{n,m}` over an alternative still give a pair once,
   and `GRAPH ?g { :a :p+ :b }` gives each graph once, however many first steps lead there.
22. **`LANG` gives the form of RFC 5646** (`src/expression.rs`, `Function::Lang`, with
   `oxttl::language`, #2073): `"en-GB"` for a literal the data has as `en-gb`, as Jena does.
23. **Integers of up to 128 bits** (#2072, `src/dataset.rs`, `ExpressionTerm::BigIntegerLiteral`,
   made by `ExpressionTerm::integer`; `src/expression.rs`, `integer_operation`,
   `cmp_big_integers`, `NumericBinaryOperands::BigInteger`; `src/eval.rs`, `Exact`): an integer
   outside 64 bits had no value, and a sum or product that left 64 bits was an error. Integers
   beyond 128 bits are `isNumeric` (`is_big_integer`) and nothing more.
24. **Tagged strings, `NaN` and `SUBSTR` as Jena** (#2074): a string with a language tag has the
   boolean value of a plain one (`effective_boolean_value`, and
   `boolean_value_of_term` for a dataset that has none for it, as Oxigraph's store; the W3C's proposed test `not-not`
   expects an error there, and is a known failure), `<`, `>`, `<=` and `>=` of numbers
   with `NaN` are false (`compare`), and `SUBSTR` rounds numbers that are not integers as
   `fn:substring` does (`substring_rounded`).
25. **A longest computed value, and long texts under the memory limit** (`src/eval.rs`,
   `CancellationToken::fits` and `keep`, `Refusing`; `src/expression.rs`, `fits`,
   `regex_replace_within`; `src/kernel.rs`, `LONGEST_TEXT`): `CONCAT`, `REPLACE` and
   `ENCODE_FOR_URI` ask before they make a text, and custom functions through
   `custom_function_value_fits`. A value past the limit ends the query with `ValueTooLong`,
   whatever the expression around it does. A text of 1 KiB or more that a `BIND` computes
   counts against the memory limit until the query ends. The kernels of the id executor give
   up past 1 MiB (their functions return `None` then), and the evaluator computes the rows.
26. **An error is not the end of the rows** (#2342, `src/eval.rs`): `OFFSET` skips rows only, and
   passes the first error on; it skipped a timeout or the memory limit too, and the query then had
   no rows. An error in the pattern of an `EXISTS` ends the query (`CancellationToken::fail`,
   given out by `Refusing`), where it counted as a row, and so does any error of the right side
   of a `MINUS`, where only the limits did.
27. **Undecided times are told** (#2241): `set_undecided_times_handler` (`src/eval.rs`) sets a
   function that hears of a comparison or a difference of two dates or times without a value
   because only one has a timezone (`compare`, `temporal_equals` and the subtraction in
   `src/expression.rs`). The values do not change.
28. **No lookups per row that read more than the hash join** (#2231, in `src/eval.rs`): a join on
   a key and a variable made by `BIND` looked its triple patterns up for each row (#494), also
   when the variable's value is shared by thousands of rows and the key by a few. It asks
   `sparopt::hash_join_is_cheaper` first.
29. **What a custom aggregate keeps counts against the memory limit** (`src/lib.rs`,
   `AggregateFunctionAccumulator::held_bytes`; `src/eval.rs`, `CustomAccumulator`): an
   accumulator says how much it holds, 0 unless it is written to, and the growth after each
   value counts as the values of the built-in aggregates do. The triples a `CONSTRUCT`
   remembers to leave out repeated ones take a quarter of the limit at most
   (`ConstructIterator::emitted_bytes`).
30. **A `SERVICE` call that ended with its query did not fail** (`src/eval.rs`): the query ends as
   cancelled, also with `SILENT`, which stands for a call that failed.
31. **What a custom function may hold** (enterprise #288, `src/eval.rs`):
   `custom_function_call_memory` tells a function how much of its query's memory limit is left,
   and `custom_function_call_holds_too_much` ends the query with `MemoryLimit` for it.
   The last step of a custom aggregate is such a call too. A stopped query makes no more
   calls, and `VALUES` asks whether to stop each time it is read.
32. **Durations add up** (#2221, `src/duration.rs`): `SUM` and `AVG` of durations
   (`SumAccumulator`, `AvgAccumulator`), a duration times or divided by a number, and a duration
   divided by a duration (`Multiply` and `Divide` in `src/expression.rs`), as XPath and XQuery
   Functions 3.1 has them. They were errors.
33. **A literal in a triple term is kept as written** (#2576, `src/dataset.rs`, `src/eval.rs`,
    `src/expression.rs`): it was read as a value, so `<<( :a :len 1.50 )>>` became
    `<<( :a :len 1.5 )>>` and matched nothing. `=`, `<` and `ORDER BY` read the value of the
    object.
34. **Zero-length paths as in Jena** (#2577, `src/eval.rs`): none in a graph that the dataset
    doesn't have, and in an `EXISTS` a variable that the row outside binds
    (`SimpleEvaluator::outer`) is a constant end.
35. **Patterns are XPath's** (#2562, #2567, `src/pattern.rs`): `compile_pattern` turns what
   `REGEX`, `REPLACE` and `sh:pattern` write otherwise than Rust's `regex` into its syntax:
   `\i`, `\c`, `[a-z-[b]]`, `&&` within brackets, and `#` and spaces with the flag `x`. The id
   executor and the SHACL validator use it too. The library's size limit counts only what a
   pattern is compiled to, so the length of the pattern written out and the characters that
   ignoring case goes through have limits here; a pattern that is kept counts against the query's
   memory, and those that take long stop with the query. What ignoring case goes through is
   counted from the pattern as `regex-syntax`, the library's own parser, reads it, and what classes
   such as `\w` take is estimated before it does. All patterns of requests, shapes and options go
   through this file. A match that may take long (`src/matching.rs`) is read with the lazy automaton
   of `regex-automata`, the library within `regex`, in steps that look at the query's token.
   What that automaton can't read goes through the states of the same library's NFA here.
36. **What a service holds counts on its query's total** (`src/eval.rs`): `CallingQuery` gives the
   total of the query that calls a service or a function on this thread, and a query that these
   make counts on it too.
37. **A `SERVICE` that was refused fails, also with `SILENT`** (`src/service.rs`, `src/eval.rs`): a
   handler whose error has a `ServiceRefused` among its sources did not make the call for now, and
   an empty solution would read as its answer.

The fixes of spareval 0.2.10 (#1340) were here already: casts from strings collapse their
whitespace and booleans compare (both above, #1272), and `ORDER BY` was a total order that `<`
agrees with (#78, #148: by kind as Jena orders, numbers by exact value, durations as seconds),
where 0.2.10 brings its own (`LiteralSortKey`). `tests/upstream_0_2_10.rs` checks both, the
order on numbers of every type, booleans, date-times with and without a timezone, dates,
times and durations.

To move to a newer spareval: copy the new release over `src/`, apply the `tripletrail:` changes
again, and run `cargo test -p tripletrail --test derived_datatypes`.
