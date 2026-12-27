# spargebra, patched for TripleTrail

Base: spargebra 0.4.9

This is [spargebra](https://crates.io/crates/spargebra) 0.4.9, Oxigraph's SPARQL parser
(MIT OR Apache-2.0, by Tpt; used here under the MIT license, see `LICENSE-MIT`), built as
`tripletrail-spargebra`, a name of its own (#1879), so that
sparopt and spareval (vendored too) use it as well. Every change is marked with a `tripletrail:`
comment. Besides those, `Cargo.toml` asks for `thiserror` 2 (the version the rest of the
workspace uses).

1. **`SELECT *` keeps the order of the pattern** (`src/parser.rs`, `src/algebra.rs`): the
   variables were sorted by name, so `SELECT * { ?s ?p ?o }` gave the columns `o, p, s`. They
   now come in the order they appear in the pattern, a `BIND` variable where the `BIND` is
   written, as Jena gives them (W3C csv01 to csv04).
2. **`TRUE` and `False` are booleans** (`src/parser.rs`, `BooleanLiteral`): keywords are
   case-insensitive, the boolean literals too (W3C case-insensitive-booleans).
3. **Longest token before `<`** (`src/parser.rs`, `RelationalExpression_inner`, `IRIREF_token`):
   `?x<?a&&?b>?y` holds the IRI `<?a&&?b>`, so it is rejected and no longer read as two
   comparisons (W3C syn-bad-26).
4. **A SELECT expression may use an earlier one** (`src/parser.rs`, `build_select`):
   `(COUNT(?v) AS ?n) (?n + 1 AS ?m)` (W3C sparql12 select-variable-reuse).
5. **CONSTRUCT, ASK and DESCRIBE may have GROUP BY** (`src/parser.rs`,
   `SelectionVariables::Implicit`): their implicit `*` gave the "SELECT * is not authorized
   with GROUP BY" error (W3C values-construct-group-by).
6. **Invalid queries are rejected** (`src/parser.rs`): nested aggregates such as
   `COUNT(COUNT(*))` (`new_aggregation`, W3C nested-aggregate-functions), and a literal or a
   triple term as the subject of a triple term in an expression (`ExprTripleTermSubject`, W3C
   tripleterm-subject-03 and -06).

7. **Constant arguments of custom aggregates** (`src/parser.rs`, `Aggregate`,
   `with_aggregate_arguments`): with a function and the aggregates that take arguments
   set, `ex:percentile(?x, 0.95)` parses as
   `ex:percentile(<function>(?x, 0.95))`, for TripleTrail's `tt:percentile` and `tt:topK`.
8. **A custom aggregate with `DISTINCT`** (`src/parser.rs`, `iriOrFunction`):
   `ex:agg(DISTINCT ?x)` was read as the IRI `ex:agg` followed by a syntax error.

9. **Bounded property paths** (#234; `src/algebra.rs`, `PropertyPathExpression::Bounded`;
   `src/parser.rs`, `PathElt`): `p{n}`, `p{n,m}`, `p{n,}` and `p{,m}`, as Jena reads them (from
   the SPARQL 1.1 drafts). `{0,1}`, `{0,}`, `{1,}` and `{1}` become `p?`, `p*`, `p+` and `p`;
   a maximum below the minimum is a syntax error. The suffix is one rule with the `?`, `*` and
   `+` operators, so a PEG choice between them does not backtrack.

10. **COPY, MOVE and ADD can be told apart** (#782; `src/parser.rs`, `copy_graph`;
    `src/lib.rs`, `COPY_VARIABLES`): the `INSERT … WHERE { ?s ?p ?o }` they become uses the
    variables `copy-s`, `copy-p` and `copy-o`, which no query can name, so TripleTrail can give
    these operations the stored default graph on a store whose default graph is the union, as
    Fuseki does, without changing an update a user wrote the same way. With a named graph as
    the source, the subject's variable also says whether the operation replaces its target and
    whether it is `SILENT` (#2077; `CopyFrom`), as both are lost otherwise.

11. **Syntax errors say what is wrong** (#465; `src/explain.rs`, `src/parser.rs`,
    `SparqlSyntaxErrorKind::Syntax`, `syntax_error`, `i`): after a failed parse, the query is
    read again with a small tokenizer to name an undeclared prefix, a triple pattern without its
    object, an unknown keyword, a string, IRI or `{` not closed, or a query sent as an update.
    Otherwise the message names the token the parser stopped at and the keywords it expected,
    without its character classes. The keyword rule `i` reports a mismatch where the keyword
    starts (`quiet!` and `expected!`), not where its length ends. The error keeps the form
    `error at LINE:COLUMN: message`.

12. **A variable of the SELECT that is not grouped is named** (#2059; `src/parser.rs`,
    `ParserState::mistake`, `unbound_variable`; `src/explain.rs`, `Mistake`): the message gives
    the variable, its position and the rule, and does the same for an `AS` variable that already
    has a value. A message of the grammar at the end of the text no longer starts with
    "unexpected end of the text".

13. **The variables in scope are kept while a group is read** (`src/parser.rs`,
    `GroupGraphPatternSub`, `in_scope_variables`, `build_select`): each `BIND` and `LATERAL`, and
    each variable of a `SELECT`, was checked by going through all those before it again.

14. **A prologue after every `;` of an update** (#2175; `src/parser.rs`, `Update`,
    `Update_next`): `PREFIX` and `BASE` may be declared again between the operations, as grammar
    rule 29 of SPARQL 1.1 has it, and go for the operations after them. An `Update` has one
    base IRI, that of its first prologue; `IRI(e)` after another `BASE` becomes
    `IRI(fn:resolve-uri(e, "base"))` (`src/lib.rs`, `RESOLVE_URI`; `ParserState::iri_call`).

15. **Names may not be written out to too much** (`src/parser.rs`, `ParserState::within_limit`,
    `count_triple`, `count_copies`, `Names`; `SparqlSyntaxErrorKind::TooLong`): a prefix or base
    address counts in each name made from it and in each `IRI(e)` that takes it (14.), and a
    subject, predicate, path or graph in each triple it is copied into. Past the limit of
    `oxttl::written` (a dependency for this alone) the parse ends with an error that says so.

16. **The size of a query is limited** (`src/limits.rs`; `src/parser.rs`, `ParserState::chain`,
    `SparqlSyntaxErrorKind::TooLarge`, `is_too_large`): how deep a text nests is checked before it
    is parsed, the members of a chain (`a + b + c`, `UNION`, the elements of a group) before a tree
    is made of them, and the nodes of the algebra at the end. Each operation of an update counts
    on its own, with a higher limit for all of them (#2441). The parser and all that reads its
    result are recursive, and only some of its callers checked this themselves.

17. **A query written out reads back as the same query** (`src/algebra.rs`, `write_chain`,
    `write_signed`): `+`, `-`, `*` and `/` are in brackets (`(a + b) * c` was written as
    `a + b * c`), and a chain (`a || b || c`, `UNION`, a path) has one pair, not one for each
    member, which the limit of 14 refused.

18. **`unescape_unicode_codepoints` is public**, for who looks for a name in the text of a query.

To move to a newer spargebra: copy the new release over `src/`, apply the `tripletrail:` changes
again, and run `cargo test -p tripletrail --test select_star --test sparql_syntax`.
