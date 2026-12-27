# The TripleTrail store

`tripletrail-store` is the first part of the own storage layer from the architecture (decision D2 in
[architecture.md](architecture.md)). The engine, server and Python binding run on it by default,
since it was measured on real RINF data (below). Oxigraph's store is still
there: `Engine::new_oxigraph()` or `TRIPLETRAIL_STORE=oxigraph`, `tripletrail serve --store oxigraph` and
`Engine(store="oxigraph")` in Python.

## Design

- **Term ids.** Every term gets a 64-bit id. The low 4 bits are the kind (IRI, blank node,
  string, language string, other typed literal, geometry literal, integer, boolean, RDF 1.2
  triple term). The other
  60 bits are a dense dictionary ordinal, or the value itself for canonical `xsd:integer`
  (±2^58) and `xsd:boolean` literals. Dense ordinals let derived structures (spatial index,
  routing graphs) index plain arrays by id.
- **Exact terms.** Literals keep their lexical form. `"+7"^^xsd:integer` and `"1.5e0"^^xsd:double`
  are stored as written. Oxigraph stores them as `7` and `1.5`, so a triple pattern
  `{ ?s ex:x 7 }` matches `"+7"` there but not here. RDF says these are different terms, so here
  the pattern doesn't match. Comparisons by value (`FILTER(?x = 7)`) match in both.
- **Dictionary.** All keys sit back to back in one byte arena, with an end-offset array and a
  hash table of ordinals. That costs about 12 bytes per term on top of the key itself.
- **Quad indexes.** There are eight permutations (SPOG, POSG, OSPG, GSPO, GPOS, GOSP, PSOG,
  GPSO), so every triple pattern is one range scan. PSOG and GPSO hold the same quads as POSG
  and GPOS with the subject before the object: the joins on term ids read `?s <p> ?o` from them
  when they want it sorted by subject (a merge join on `?s`, the first triple of a subject
  star), so neither side of a subject star is sorted first (#168). Plain scans and the SPARQL
  evaluator read POSG / GPOS as before. Stores saved with six permutations build the other two
  from SPOG when they open, and save them at the next checkpoint. Each one is an immutable segment of sorted quads cut into
  blocks of at most 64 (#169). The first quad of each block is kept as is in the block index,
  which a lookup searches by binary search. A block stores each of the four columns on its own,
  bit-packed with a frame of reference: the column's smallest value in the block, then each
  value minus it in as many bits as the largest needs. Sorted quads share long prefixes, so the
  leading columns of a block take a few bits or none, and any quad of a block is read without
  decoding the ones before it. Segment files are format 4 (`OXGSSEG4`: the blocks first and the
  sizes last, so a segment is written front to back while it is built, #218); format 3 has the
  same blocks with the sizes first. Stores saved before #169 (varint-delta blocks of 16 or 32
  quads, formats 1 and 2) still open: their segments are converted to column blocks as they are
  read. Folding a delta into a segment copies the blocks it does not touch byte for byte and
  re-encodes only the others (#213). When every quad is in the default graph (graph 0), GSPO,
  GPOS, GOSP and GPSO hold the quads of SPOG, POSG, OSPG and PSOG in the same order with a
  constant graph column, so they read those segments' blocks with the columns in their own
  order and keep only their block index (#152): a load builds four permutations fewer, and a
  checkpoint saves each as a format 5 file (`OXGSSEG5`) of its block index, a 32nd of the
  segment's size. The first quad in a named graph makes them segments of their own again (the
  blocks they fold are re-encoded, not copied), and a checkpoint without named graphs, runs or
  delta goes back to the shared blocks. Writes go to a sorted delta of added and removed quads, kept in a
  persistent ordered set (`imbl::OrdSet`): a snapshot (an open iterator) keeps its version for
  a reference count, and a write next to it copies only the path it changes. Once the delta
  holds 65,536 quads it is folded into new segments. From 16.8 million quads, a fold writes the
  changes as a sorted run beside the segment instead, and a merge in the background folds the runs
  in once they hold a 64th of its quads. A change that undoes one of a run meanwhile (a graph
  added and deleted again) rewrites that run, not the segment: what changed since the merge began
  is worked out when it ends (#1576).
- **Counts.** Each segment keeps counts of its quads, built with it: how many there are, how
  many distinct values each key prefix has, and how many quads and distinct values each term
  kind has in the first column. It also keeps the same counts per value of the first column
  when that column has at most 4,096 values (the graph in GSPO / GPOS / GOSP, the predicate in
  POSG). `Snapshot::count_triples` answers `COUNT(*)`, `COUNT(DISTINCT ?s)` and the like over
  `?s ?p ?o`, also with `FILTER isLiteral / isIRI / isBlank` on one variable, from these counts.
  The engine replaces such a `GROUP` with a one-row `VALUES` block (#166). On BSBM 1M, the six
  Sparqloscope `number-of-*` queries drop from 77-218 ms to under 2 ms. The counts are saved
  in the checkpoint as `stats.bin`. Checkpoints written before they existed count on first
  use. A permutation with a delta not yet folded into its segment doesn't use them.
- **Fanouts for the planner.** Per predicate, the counts of POSG and PSOG also keep the sum of
  the squares of the quads per object and per subject. Divided by the predicate's quads, that
  is how many quads one subject or object has on average, weighted by how often values come
  up, as when a join binds it from the data: what the join-order estimator used to sample
  (256 quads and a range count for each) in every query (#210). It is read from the segment
  even while a delta exists, and sampled only for predicates the segment doesn't hold or when
  there are more than 4,096 predicates. On BSBM 1M, sampling took about two thirds of the
  server's CPU on the explore mix: the mix runs at 87k instead of 34k queries per hour, and
  query 5 gets a better join order (24 ms → 2.3 ms). The Sparqloscope means don't change
  (their queries are larger, so planning is a small share of them). `stats.bin` is format 2
  (`OXGSSTA2`); format 1 files are counted again on first use.
- **Counts on term ids.** Counts the stored counts can't answer are computed on term ids
  without building SPARQL solutions (#167): a basic graph pattern is joined in the store
  (merge, hash or index nested-loop joins, `Snapshot::count_ids`), and joins, `OPTIONAL`,
  `MINUS`, `UNION`, `FILTER (NOT) EXISTS`, transitive paths and filters over them run on tables of ids (`crates/tripletrail/src/idtree.rs`). A small left side passes its values to the right
  side, which then looks them up instead of scanning (`Snapshot::join_ids_from`). The
  pattern of an `EXISTS` may hold `FILTER`s and nested `EXISTS` too, when every value they
  read that the row binds is also bound by the pattern itself (for a filter inside an inner
  `{ }` group, by that group): the evaluator substitutes the
  row's values, which then gives the same rows as the join (#11; 133k orders, a count with
  `EXISTS { ?o ex:label ?l FILTER(?l = "item 5") }` 141 → 8 ms, a `NOT EXISTS` over a join
  with `STRSTARTS` 343 → 31 ms). A last `FILTER` of the pattern that reads a value only the
  row gives (`EXISTS { ?o ex:amount ?a FILTER(?a > ?q) }`) runs on the row's columns joined
  with the pattern's rows, numbered by row: a row is kept when one of its joined rows passes
  (or, under `NOT`, none does). A value the row leaves unbound is then unbound for the filter,
  or bound by the pattern, as substituted. This needs a variable that both bind in every row
  (133k orders, `EXISTS { ?o ex:totalAmount ?a FILTER(?a > 50 * ?q) }` 198 → 49 ms, its
  `NOT EXISTS` counted 139 → 23 ms). Other filters reading a value only the row gives are
  left to the evaluator. A shared
  variable that may be unbound on a side (`VALUES` with `UNDEF`, a value an `OPTIONAL` may not
  give) joins as SPARQL says: rows pair up where it is equal or unbound on one side, the hash
  on the variables both sides always bind and the rest checked per pair; with no such
  variable, at most 2^24 pairs are checked on ids, more go to the evaluator (#11; 133k
  orders: a `VALUES` with `UNDEF` 19 instead of 108 ms, a `MINUS` on a value an `OPTIONAL`
  gives 57 instead of 221 ms). Shapes whose result on ids isn't certain (`=` between
  different literals) are evaluated as usual. An `OPTIONAL { … FILTER(e) }` is counted on ids, and under `--executor ids` answered on ids, too (#11). When `e` reads only variables the right side always binds or the left side never binds, the filter is the right side's own and runs before the join. One that compares with a value from the left side runs on the joined rows, and a left row none of whose joined rows pass is kept alone, its right-side variables unbound (on 133k orders, `?o ex:qty ?q OPTIONAL { ?o ex:label ?l FILTER(?q > 50) }` 156 → 51 ms, its `COUNT(?l)` 110 → 20 ms). Filters on ids: `BOUND`, `!`,
  `&&`, `||` (with SPARQL's error rules), `sameTerm`, `=` and `!=` between variables, IRIs and
  literals (values of different literals are compared by the evaluator), `isIRI` /
  `isBlank` / `isLiteral` / `isNumeric`, `LANG(?v) = "x"`, `langMatches(LANG(?v), "x")` and
  `DATATYPE(?v) = <iri>` (`LANG` gives the form of RFC 5646, `en-GB`, so `"en-gb"` equals none,
  #2073); the last three decode each distinct literal once. `?v IN (…)` and
  `?v NOT IN (…)` over IRIs and literals look each row up in a hash set of the items' ids, and
  compare a literal by value only with the literal items of another kind (`1` and `1.0`):
  1,000 IRIs over 133k rows 933 → 16 ms, against 11 ms for the same list as `VALUES`. A chain
  `?v = 1 || ?v = 2 || …` of equalities with constants on one variable is read as that `IN`
  when the query is parsed (#1276), other branches kept beside it, so it is as fast. BSBM 1M:
  `filter-many-results` (`?s != ?o`) 26 → 5.5 ms, `filter-language-en` 7.8 → 2.0 ms. `GROUP BY` with counts is grouped on
  ids too and becomes a `VALUES` block of the keys and counts (at most 2^20 groups, IRI or
  literal keys). `MIN`, `MAX` and `SAMPLE` of a variable are taken per group on ids too (`MIN`, `MAX`
  and `COUNT` also of an expression of numbers and dates, as if `BIND` gave it, #2300), also
  without `GROUP BY`: IRIs and simple strings compared by their dictionary keys, integers and
  booleans by value. Decimals, doubles and floats, also mixed with integers, are compared
  with the evaluator's own order (`spareval::cmp_values_as_jena`: by value, then as written,
  as Jena: `"03"` before `3`), so a query over amounts or measures stays on ids (about as
  fast as the evaluator for the aggregate itself). Date-times and dates are compared by
  instant when a group's are all alike: all `xsd:dateTime` or all `xsd:date`, all with a
  time zone or all without; two writings of one instant (`Z` and `+01:00` an hour later)
  leave the group to the evaluator, whose pick depends on their order (133k orders, the
  first and last order date 489 → 5 ms, the last per customer 309 → 16 ms). Other values (blank
  nodes, language strings, other typed literals, mixed literal kinds) leave the group to the
  evaluator. `GROUP_CONCAT` of a variable (with `DISTINCT` and `SEPARATOR`) joins the
  group's values on ids into a simple literal, in order of their text (#11), or in the order of
  the rows over a sub-select with `ORDER BY`, as in Fuseki (#2575): a literal as it
  is written, an IRI's text or a blank node's label (#1794). Without the `ORDER BY`, SPARQL leaves
  the order open; the evaluator's follows its plan, so it can differ from the order of the text.
  A pattern that joins such a sub-select with something else is left to the evaluator. The text counts against the query's memory; a group with an
  unbound value, which has no answer (as in Fuseki), is left to the evaluator (133k orders, the labels per customer 155 → 60 ms). Under `ORDER BY` of counts with `LIMIT k`,
  only the first k groups are kept, before their other aggregates are computed. A `GROUP BY`
  over `BIND`s with few distinct inputs (`BIND(?q * 2 AS ?k) … GROUP BY ?k`) counts the rows
  per input first and computes the expression once per input, under `--executor ids` too
  (#11). There, when the kernels compute the expressions, it does so only with 16 rows or
  more an input; with fewer, the expression is computed on every row and grouped on ids
  (133k orders, `GROUP BY (HOURS(?t) AS ?h)` over 21,000 distinct date-times: 23 instead of
  68 ms). BSBM 1M:
  `group-by-complex-aggregate` 54 → 16 ms, `group-by-implicit-string-min` 11 → 4 ms.
  Inline integers, decimals, dates and date-times (#125) are read as values from their ids
  (`crates/tripletrail/src/idvalue.rs`, #170): `<`, `<=`, `>`, `>=` and `=` between them and
  numeric or date constants, `+ - *` and unary minus, `ABS`, `CEIL`, `FLOOR`, `ROUND`, `YEAR`,
  `MONTH`, `DAY`, `HOURS`, `MINUTES` and `SECONDS` (an `xsd:decimal` with the milliseconds
  an inline date-time keeps) in filters and `BIND`, and `SUM` of such expressions per group
  (an integer, or a decimal written as the evaluator writes it). `SUM` and `AVG` also take
  inline `xsd:double` values (#62), mixed with integers and decimals: the sum is then a
  double. The doubles are summed exactly and rounded once at the end, so the sum doesn't
  depend on the order of the rows; the integers and decimals of the group are summed exactly
  apart, and their total is rounded to a double before it is added, which can cost a last
  digit against the exact sum of all of them. Doubles the id doesn't hold (more than 16 digits, or an
  exponent form such as `1.5E2`, Turtle's short form) are read from their dictionary key, so
  they are summed the same way, and filters and `BIND` compute with them on ids too (#11). So
  are integers and decimals the id doesn't hold: `"+7"`, `"007"`, `".5"`, and `xsd:int`,
  `xsd:long` and the other types derived from `xsd:integer`, which the evaluator reads as
  integers. A cast of such a stored term (`xsd:decimal(?v)`) keeps its text, so it is left to
  the evaluator. An
  `INF`, a `NaN` or a double that is not valid leaves the group to the evaluator, which sums in
  row order. The evaluator, and Fuseki, round after each addition in row order, so the last
  digit can differ: ten times `0.1` sums to `1` here and to `0.9999999999999999` there. An
  `AVG` of integers and decimals only is the evaluator's decimal division of the exact sum by
  the count (`spareval::decimal_divide`, Jena's: exact, else 24 fraction digits; #11; 133k
  orders, `AVG` of an integer per customer 200 → 35 ms, over all orders 28 → 12 ms).
  `SUM(DISTINCT …)` and `AVG(DISTINCT …)` add each value once, told apart as the evaluator's
  terms are: by datatype and value, so `1`, `1.0` and `"1.0"^^xsd:double` are three values and
  `1` and `"01"^^xsd:integer` one (#11; 133k orders, `SUM(DISTINCT ?qty)` per customer
  164 → 25 ms, `AVG(DISTINCT ?qty)` 179 → 32 ms).
  Under `--executor ids`, `/` is computed too: a quotient of integers or decimals as the
  evaluator's (`spareval::decimal_divide`, Jena's), of doubles a double, by zero an error
  (`BIND(?q / 4 AS ?h) FILTER(?h > 20)` on 133k orders 191 → 33 ms).
  Comparisons and `+ - * /` take inline doubles too (#11), with integers and decimals turned
  into doubles as the evaluator turns them, and `-0` equal to `0`. So do `ABS`, `CEIL`,
  `FLOOR` and `ROUND` (halves up, `ROUND(-0.5)` is `-0`). `xsd:integer` and `xsd:decimal` of
  a number are cast as the evaluator casts: towards zero to an integer, and a double to the
  shortest decimal that reads back as it. `xsd:decimal` keeps the text of its argument, as
  Jena's: `7` of the integer 7, `1500.0` of the double 1500; a whole decimal argument (`3` or
  `3.0`) stays with the evaluator, and so does `xsd:double`, which keeps the text too.
  `xsd:float` of an integer or a decimal is computed too (#1326): the nearest float, as the
  evaluator casts, and `+ - * /` and comparisons of a float with a float, an integer or a
  decimal are computed in single precision, with a double in double precision (BSBM BI Q3's
  `xsd:float(?monthCount) / ?monthBeforeCount`). A float quotient by zero stays with the
  evaluator, and so do `SUM` and `AVG` of floats. `IF`
  and `COALESCE` are computed too: the condition of `IF` is a comparison of such values, `!`,
  `&&`, `||` (with SPARQL's errors) or `BOUND`, and only the branch taken is computed. Their
  branches may be numbers (inline ids) or any term the string kernels make
  (`IF(?q > 50, "big", "small")`); a cast to `xsd:decimal` in a branch keeps its text there
  too. Dictionary literals
  (`1.5E2`), a double result that is not finite, overflow, decimal products with more than 18
  fraction digits (they are exact on 256 bits otherwise), decimal quotients that don't end
  within 18 fraction digits (`1 / 3`: the evaluator's 24 digits are its own literal), dates
  against date-times or with and without a time zone, and unbound values give the expression
  back to the evaluator. On 133 k doubles: `FILTER(?a > 4000)` 60 → 15 ms,
  `FILTER(?a * 1.21 > 5000 && ?a < 9000)` 89 → 27 ms. On 300 k rows: `SUM(YEAR(?d))` 83 → 14 ms,
  `SUM(?int)` 24 → 8 ms, `FILTER(?decimal > 5000.5)` 670 → 10 ms. On 133 k orders of 10 k
  customers, `SUM` of a double per customer 170 → 50 ms, `AVG` 160 → 53 ms.
  Eager grouping before a filter is skipped when there are more than half as many distinct
  values as rows (it took 600 ms instead of 30 on 300 k distinct prices).
  IRIs and simple strings are compared by their string ranks (#171,
  `Snapshot::string_ranks`) under `MIN` and `MAX`, falling back to their dictionary keys
  for terms added since the ranks were built. `STRSTARTS(?v, "p")` and `REGEX(?v, "^p")`
  (no flags, no special character in `p`) are filters on ids: a simple string passes when
  its rank is in the range `Snapshot::string_prefix` finds by binary search; language
  strings and strings without a rank are read from the dictionary; other values are an
  error. On 300 k labels: `REGEX(?o, "^C")` count 52 → 6.5 ms, `MIN` of a string predicate
  16 → 6.4 ms. `serve` builds the ranks as a dataset opens (dictionaries of up to 16 million
  terms, 0.14 s for 460 k); otherwise the first query to need them starts building them in the background
  (one sort of the strings, about 80 ms for 250 k terms); `MIN` and `MAX` compare texts
  until they are ready (without waiting on the build), and build them in place only after
  2^18 text comparisons, or wait for them after 2^12 when another query started the build.
  `SUM` and `AVG` (without `DISTINCT`) of one group of more than 16,384 rows (an aggregate
  without `GROUP BY`) are summed in parts on several cores, the parts added up exactly:
  `SUM(DAY(?d))` over 93 k dates 7.6 → 4.1 ms on 4 cores.
  `SUM` and `AVG` of a condition (`SUM(?o > 0)`, `AVG(BOUND(?v))`) are answered on ids
  without evaluating it: a condition is a boolean, not a number, so the aggregate is
  unbound over any row and 0 over none, as in the evaluator.
- **Rows on term ids.** The same tables also answer parts of queries that return rows
  (`crates/tripletrail/src/rows.rs`): a part with a `MINUS` or a `FILTER` the tables handle is
  evaluated on ids when it gives at most two thirds as many rows as its triple patterns match.
  Its rows are registered as a result table and read back by the evaluator through virtual
  triples, with an `OPTIONAL` for cells that may be unbound. Plain joins and `OPTIONAL` are
  left to the evaluator, because reading rows back costs about as much as its own join. Parts
  under a `LIMIT` without an order are left to the evaluator too, because it can stop early.
  BSBM 1M, the Sparqloscope MINUS / EXISTS / UNION queries returning their rows instead of a
  count: geometric mean 70 → 39 ms (`minus-join-small-large` 55 → 2 ms,
  `exists-join-3-star-2` 84 → 17 ms).
  Transitive paths are in the tables too (#11): `?s <p>+ ?o`, `?s ^<p>+ ?o`, and `<p>*`
  with one end constant, are the pairs of a search over the predicate's edges on ids, each
  end once per start, as SPARQL's paths give them. The search starts from a constant end;
  else, joined with other patterns, from the values they give (the path comes after them in
  the join), backwards when they bind the object; else from every node with an edge. A few
  starts are searched by looking up their edges level by level, many by reading all the
  predicate's edges once. A part with a path joined with patterns outside it (a `VALUES`
  block, say) is left to the evaluator, which also starts from those values. On a tree of
  200,000 nodes (1.48 million pairs): `GROUP BY ?o` with `COUNT` over `?s <p>+ ?o`
  1.05 → 0.19 s, the path joined with a class and counted 1.61 → 0.05 s, and
  `?s ex:id "rare" . ?s <p>+ ?o` stays at about 1 ms. The step may be an alternative of
  predicates and their inverses too, `(ex:a|^ex:b)*` or `(ex:a|ex:b)+`: each level follows
  every predicate's edges. A search from a few starts that reaches most of the graph switches
  to reading all the edges once, a filter on the values the path starts from is applied
  before the path, and a closure whose rows from the first starts foretell more than the
  joined table can hold is left to the evaluator early (#11; 200,000 random nodes and
  300,000 edges: `(ex:a|^ex:b)*` from a constant 192 → 83 ms, `(ex:p|ex:q)+` between two
  variables 6.3 → 0.4 s, from 29 labelled starts with `FILTER(?l = "l3")` 5.4 → 1.7 s). A
  `*` or `?` between two free variables matches every node of the graph to itself as well
  (#721): the nodes, the subjects and objects of the graph's quads, are read from the
  subject- and object-sorted indexes side by side (a few quads of each value, then a seek
  past it) and are the starts, instead of the evaluator's read of every quad (3 million
  triples on 470,000 nodes and an 800-edge chain: `COUNT(*)` over `?a ex:next* ?b`
  3.2 s → 79 ms, `MIN(?b)` 3.3 s → 88 ms, `?a ex:next? ?b` 0.55 s → 70 ms). A path with the
  same variable at both ends, a zero-length path under a caller's row filter, or other path
  expressions are left to the evaluator.
  An alternative of predicates and their inverses, `?s ex:a|^ex:b ?o`, is the union of the
  predicates' pairs without duplicates, as the evaluator gives it; when every column's ids
  of two alternatives can't meet (an IRI and a literal object, say) no row is checked twice
  (#11; 133k orders, `?o ex:placedBy|ex:qty ?n` 175 → 85 ms, joined with a filter on another
  property 115 → 70 ms). The same reversed as a whole, `^(ex:a|^ex:b)`, is `^ex:a|ex:b`.
  Joined with other rows, such an alternative follows only the edges that meet them, not
  every edge of its predicates (#257; RINF France and Belgium, the parts of 542 sections of
  line out of 76,089 `era:hasPart` edges, a facet's count 24 → 4 ms).
  The parts of a join with a path are joined each through a variable it shares with those
  before it, where one does: triples that share no variable (`?f a ex:Section . ?t ex:speed
  ?v` beside `?t (ex:isPartOf|^ex:hasPart) ?f`) are taken as separate parts with the path
  between them, not joined first as the product of their rows (#257; RINF, one country, the
  map's facets of sections of line filtered on a rolled-up ETCS level 4.4 → 0.4 s, 151
  queries 17.8 → 1.9 s).
  `<p>?` and `^<p>?` from a constant end, or from the values a joined pattern gives an end,
  are each start and the nodes one edge away, once each (#11; 133k orders, under
  `--executor ids`, a count over orders with a quantity under 50 and `ex:placedBy?` 125 →
  42 ms, joined with the customers' names 134 → 68 ms). Between two free variables they
  are left to the evaluator, as `*` is. For `?` and `*`, a value another pattern gives an
  end matches itself only when it is a node of the graph read (a subject or an object
  there), as in the evaluator; a constant end always does.
  A negated property set, `?s !(ex:a|ex:b) ?o` or `^!(…)`, is the triples whose predicate is
  not in the set, one row per triple as the evaluator and Jena give it (also between two
  bound ends); joined with other patterns it looks the triples up from the values they give
  (#11; 133k orders, a count over all orders
  28 → 15 ms, joined with the customer and a filter, per customer 164 → 41 ms). A set with
  both kinds, `!(ex:a|^ex:b)`, and two constant ends are left to the evaluator.
  `ORDER BY ?a DESC(?b) ... LIMIT n` (with `OFFSET`, `DISTINCT` or `REDUCED`) over a pattern
  the tables cover is ordered on ids too: IRIs and simple strings by their string ranks
  (#171), integers and booleans by value, inline doubles, decimals, dates and date-times by
  the order key of their ids (#64), unbound values first, and only the first
  `OFFSET + LIMIT` rows are read back (the evaluator orders those few again). A column with
  blank nodes, other literals or two kinds of literals (an integer and a double, a string and
  a number, date-times with and without a time zone) is ordered on ids too (#11): its
  distinct terms are decoded and ranked once with the evaluator's own comparison
  (`spareval::cmp_terms`), and the rows are ordered by those ranks. Terms that are all
  integers (`xsd:int`, `xsd:long`, `"+7"`) or all decimals are ranked by their values as
  numbers instead (300 k `xsd:long` values, the ten largest 797 → 86 ms). When two different terms
  of such a column are equal to that comparison (`1` and `1.0`, `Z` and `+00:00`), the
  evaluator's sort decides their order, so the query is left to it, as are order
  expressions other than variables. On 133 k orders, `ORDER BY` of doubles and integers
  together takes 461 ms instead of 1.7 s, and `SELECT DISTINCT ?x` over every object
  ordered by `?x` with `LIMIT 10` 280 ms instead of 1.9 s. On 300 k labels, `ORDER BY ?label LIMIT 10`
  1.1 s → 11 ms, `SELECT DISTINCT ?t ... ORDER BY ?t LIMIT 10` 1.0 s → 12 ms. The top 50 of
  133 k double amounts 54 → 17 ms, and with a three-pattern join 319 → 34 ms.
- **Whole queries on term ids.** Under `--executor ids` (the default; #11, `crates/tripletrail/src/direct.rs`)
  a `SELECT` without a dataset of its own whose pattern the tables cover (as above) is answered
  from its table alone: the projection, `DISTINCT` and `REDUCED` on the ids of the projected
  columns, `ORDER BY` of variables as above, then `OFFSET` and `LIMIT`. The answer is an
  `IdSolutions`: each distinct term once (decoded in chunks on the query threads, each chunk
  under one lock of the dictionary) and the rows as numbers of those terms. It rides on the
  solution iterator as its attachment (`QuerySolutionIter::with_attachment`, a TripleTrail
  change to the vendored spareval), so the server writes JSON, CSV and TSV from it
  (`crates/tripletrail-server/src/id_results.rs`) and the result cache keeps it whole; any
  other reader iterates the solutions as usual. A `CONSTRUCT` whose pattern the tables cover
  (without a slice, which the evaluator stops early on) is built from the table the same way
  the evaluator builds it (`spareval`'s `ConstructIterator`): unbound parts, literal subjects
  and predicates that are not IRIs leave a triple out, blank nodes of the template are new for
  each solution, and a triple without blank nodes is given once (on 133k orders, copying two
  properties 500 → 210 ms, a join into a new property 280 → 120 ms; a blank node per row is
  on par). `GRAPH <g> { … }` evaluates its pattern on the quads of that graph, and
  `GRAPH ?g { … }` in each graph that holds quads (at most 256, one seek each to list them),
  each graph's rows with its name in `?g` (a pattern that binds `?g` itself keeps the rows
  where it is that name), unless the default graph is the union of the graphs; a graph the
  store doesn't know, and a zero-length path in a named graph, are left to the evaluator (on
  133k orders in 8 graphs, `GRAPH ?g { ?o ex:qty ?q }` 90 → 50 ms, one graph's join
  40 → 18 ms, counts and sums per graph 34 → 22 ms). `BIND` and `SELECT (expr AS ?v)` are a
  column of the table too (`idtree::Eval::extend`): a copy of a column, a constant, or a
  number the expression kernels above compute, as the literal the evaluator writes (decimals
  in Jena's form, doubles as `oxsdatatypes` writes them): a number the store inlines is made
  straight into its id, and any other value is given its id once; an error leaves the cell unbound. A `FILTER` on such a value is evaluated on the
  expression itself, under the `BIND` (`BIND(?a * ?q AS ?g) FILTER(?g > 400000)` on 133k
  orders 222 → 49 ms; a select expression over a join 197 → 59 ms). A computed double that
  doesn't fit an inline id gets one made up for the query, which doesn't order: an
  `ORDER BY` of a computed number is on ids while its ids are inline, and left to the
  evaluator when one isn't (133k orders, `BIND(?q * 3 AS ?x)` ordered by `DESC(?x)` with
  `LIMIT 10` 229 → 13 ms, by `YEAR(?d)` 291 → 18 ms). An order on a computed string is left
  to the evaluator. `STR`, `CONCAT`, `IRI`,
  `STRLANG`, `STRDT` and `REPLACE` (with a pattern and flags without variables, such as
  `STR(ex:)`, compiled once), `UCASE`, `LCASE`, `STRLEN`, `SUBSTR` (with an integer start
  and length), `STRBEFORE` and `STRAFTER` of
  columns, constants and such numbers are computed the same way (`idstring`), once per
  distinct value of the one or two columns they read, from 8,192 distinct values in chunks
  on the query threads, whose new strings are then given their ids under one lock. When nine
  in ten of the first 65,536 rows are distinct pairs (`STR(?s)` of every subject), every row
  is computed without indexing its pair, so a column of new strings costs no index entry a
  row (on 10 million rows, about 400 MB less). A term a
  writer commits while the query runs is not stored for the query's view, which holds no
  quad with it, so the query gives it one id made up for it (133k orders, `STR(?o)` of every order
  227 → 120 ms, as the evaluator's 115), with the evaluator's rules: `STR` of an
  IRI or a literal is a simple literal of its text, `CONCAT` keeps a language every part
  shares, `REPLACE`, `UCASE`, `LCASE` and `SUBSTR` keep the language (and direction) of their
  text, `STRBEFORE` and `STRAFTER` too when they find the second string (a language the first
  doesn't have is an error, no match a simple empty string), `STRLEN` counts characters, and
  `IRI` of an absolute IRI string
  without dot segments is that IRI. A direction-tagged string in `CONCAT` or
  `REPLACE`, a string `IRI` would resolve
  against a base, and `STRDT` to an XML Schema type other than `xsd:string` (whose lexical
  form the store would not keep) leave the query to the evaluator. `MD5`, `SHA1`, `SHA256`,
  `SHA384` and `SHA512` (the hex digest of a simple literal; a language-tagged string is an
  error) and `ENCODE_FOR_URI` are computed the same way (133k orders: `MD5(STR(?c))` 55
  instead of 160 ms; a digest of every row, minting an IRI from each order, 322 instead of
  347 ms, as the hashing itself dominates). The casts to `xsd:string`, `xsd:boolean`,
  `xsd:double`, `xsd:float`, `xsd:integer`, `xsd:dateTime`, `xsd:date` and `xsd:time` of a
  variable or of such a string call the evaluator's own cast code (`spareval::cast`), so they give its terms,
  `xsd:double`'s lexical form kept as Jena does included, and a date-time's date or time with
  its time zone (`"2024-01-01Z"^^xsd:date`) (133k orders: `xsd:integer(STR(?q))` 45 instead of 120 ms,
  `xsd:double(?amount)` 150 instead of 230 ms, `xsd:date(?placedAt)` 63 instead of 244 ms).
  `xsd:decimal` stays Jena's (the value kernels compute it of a number).
  `LANG` (`""` for a literal
  without a language), `DATATYPE` (decided from the kind of id for strings, integers,
  booleans, doubles and decimals; a type of XML Schema such as `xsd:byte`, which the evaluator
  may name otherwise, is left to it), `isIRI`, `isBlank` and `isLiteral` are computed the same
  way, an IRI or a blank node an error for the first two (133k orders: `DATATYPE` of a double
  70 instead of 130 ms, `isIRI` 43 instead of 78 ms). A condition on numbers and
  dates (`BIND(?q > 50 AS ?big)`, with `!`, `&&`, `||` and `BOUND`) is an `xsd:boolean` the
  same way, an error leaving the cell unbound (133k orders: 36 instead of 69 ms), and so are
  `STRSTARTS`, `STRENDS`, `CONTAINS` and `REGEX` of a variable or of a string these kernels
  compute, with constant arguments (`BIND(CONTAINS(?name, "7") AS ?b)`; an error for anything
  but a string literal; 133k orders under `--executor ids`, grouped by such a test of the
  customer's name 24 instead of 140 ms). Any other `BIND` expression of the values alone
  (`TZ`, `TIMEZONE`, date-time and duration arithmetic, `IN`, `sameTerm`, `LANGMATCHES`, the
  duration casts, a number the value kernels give up on, such as the double `?a / ?q`, and an
  `IF` or `COALESCE` with a part the term kernels don't decide, such as `IF(LANG(?l) = "en",
  …)` or a comparison of strings) is computed with the evaluator's own expression code
  (`spareval::expression_kernel`), each distinct pair of the ids it reads once, so it gives
  the evaluator's terms (133k orders: `IF(LANG(?l) = "", ?l, "x")` 103 → 43 ms, a
  `COALESCE` over an `IF` on `STRENDS` 262 → 94 ms). What depends on
  more than the values is left to the evaluator: `NOW`, `RAND`, `UUID`, `STRUUID`, `BNODE`,
  `IRI` (a base may resolve it), `EXISTS` and custom functions (TripleTrail's call their
  arguments as written). 133k orders under `--executor ids`: `TZ(?placedAt)` 53 instead of
  175 ms, `?placedAt + "P1D"^^xsd:dayTimeDuration` 67 instead of 275 ms, `?placedAt -
  "2024-01-01T00:00:00Z"^^xsd:dateTime` 75 instead of 236 ms, `?amount / ?qty` 115 instead of
  368 ms. A `FILTER` of such an expression, or a row of any filter the kernels give up on (a
  comparison of date-times with and without a zone), is decided the same way, by the effective
  boolean value the evaluator gives it (133k orders: `FILTER(?placedAt - "2024-01-01T00:00:00Z"^^xsd:dateTime
  > "P30D"^^xsd:dayTimeDuration)` 55 instead of 121 ms, a count with `FILTER(?amount / ?qty > 10)`
  10 instead of 126 ms). A string these kernels compute is
  also filtered on ids: `e = "text"` (false for an IRI, a blank node or a language-tagged string;
  a literal of another type is the evaluator's) and `STRSTARTS`, `STRENDS`, `CONTAINS` and
  `REGEX` of it with constant arguments (an error for anything but a string literal), each
  decided once per distinct value of the column it reads. A `BIND(STRAFTER(STR(?c), "…/c") AS
  ?n) FILTER(?n = "1033")` over 133k orders takes 13 instead of 71 ms. A filter on the effective
  boolean value of a column or of such an expression (`FILTER(?big)`, `FILTER(?q - 50)`,
  `FILTER(STRAFTER(…))`) is decided on ids as the evaluator decides it: a boolean, a number
  other than zero and NaN, or a non-empty simple string is true, any other term an error; a
  literal whose value only the evaluator reads (`"01"^^xsd:integer`) leaves the query to it
  (133k orders: `BIND(?q > 50 AS ?big) FILTER(?big)` 25 instead of 45 ms). `VALUES` is a table of the ids of
  its terms (`UNDEF` an unbound cell), and a sub-select's projection the columns it keeps, so
  the groups a count pass reads back from a table of ids are answered from that table. A
  sub-select's `DISTINCT`, `REDUCED`, order of variables and slice (under an order; a slice
  without one keeps the rows the evaluator chooses) are applied to its table as at the top
  of a query (`direct::sub_select`). A term the store doesn't hold (`2.5e0` when it holds
  `2.5`) gets an id made up for the query, which joins only itself; a filter that would have
  to compare it by value (`=`, `IN`, `isLiteral`, `DATATYPE`) leaves the query to the
  evaluator. Before any work, the plan checks that each `BIND` expression is one the kernels
  compute, so a query with `UCASE` doesn't run its patterns on ids first. An
  order on an expression the kernels compute (`ORDER BY DESC(?q * 3)`) orders a column of its
  values, computed as a `BIND` would be (133k orders, `LIMIT 10`: 117 → 15 ms). Rows with
  equal keys may come in another order than under `spareval`. A `LIMIT`
  without an order, other order expressions, columns the ids don't order, an expression the kernels
  don't compute (`UCASE`, a decimal quotient that doesn't end), and every other operator (`GROUP BY` beyond the count
  shortcuts, property paths outside the tables) leave the query to the evaluator, which then
  runs it as before.
- **Geometries.** Geometry literals (`geo:wktLiteral`, `geoJSONLiteral`, `gmlLiteral`,
  `kmlLiteral`, H3 cell lists) get their own term kind. They are parsed the first time
  something asks for them (`Snapshot::geometry(id)`, the spatial index) and then kept by term
  id, so a load doesn't pay for geometries no query looks at, such as schematic drawings.
- **SPARQL.** `Snapshot` implements `spareval::QueryableDataset`. Queries run on it through the
  same evaluator, custom functions and SERVICE handlers as on Oxigraph's store:
  `evaluator.parse_query(q)?.on_queryable_dataset(store.snapshot())`. Terms a query makes up
  (constants missing from the data, computed strings) get ids private to that query.
- **Transactions.** There is one writer at a time, and readers work on snapshots. A
  transaction sees its own writes, and its writes become visible together on commit.
- **Change sets.** `Store::transaction_with_changes` and `Store::update` return the quads a
  transaction added and removed. The engine uses them to keep routing networks that don't read
  the changed predicates and to patch the spatial index instead of rebuilding it.
  `Changes::generation` is the `Store::generation` the commit made.
- **Value columns and snapshots.** The engine's value columns (the range rewrite on numbers,
  #71, and on dates and date-times, #312, and the first values of `ORDER BY ?v LIMIT k`, #297)
  are per predicate, kind of value and graph (the default graph, or a named graph for
  `GRAPH <g>`, #533), built from a
  snapshot and kept with its generation (#328). A query takes its snapshot first and reads a
  column only for that generation, or for one whose commits in between left the predicate
  alone (`Store::touched_between`). Otherwise the column is built from the query's snapshot.
  A write that lands between a query's snapshot and its reading a column therefore never
  takes rows from its answer. A commit patches a column only if the column holds the
  generation just before it, or one whose commits since did not touch the predicate; else
  the column is dropped and built again on next use. The result tables the rewrites register
  after the snapshot is taken (a spatial join's pairs) are added to it before the count pass
  and the id executor read it (#363).
- **SPARQL Update.** `Store::update` runs a whole request as one transaction, with `WHERE`
  patterns evaluated by the caller's evaluator on the data as the earlier operations left it.
  Graphs exist as long as they hold quads: `CREATE GRAPH` records nothing. As on Fuseki,
  `CREATE` of a graph with data and `DROP` of one without succeed, and `CLEAR` of one without
  fails unless `SILENT`. `LOAD` is not run (nothing is fetched from an address): the engine
  refuses it, and with `SILENT` it does nothing.
- **On disk.** `Store::open(dir)` keeps the data in a directory as a numbered checkpoint
  (dictionary plus the eight segments) and a write-ahead log in N-Quads.
  - Every commit is in the log and synced before it returns. The sync happens after the
    writer lock is let go (group commit, #709): commits that queued meanwhile append to the
    log too, and one sync covers them all. A commit is visible to readers once applied, up
    to one sync before it returns. A write that fails is not there after a reopen: what the
    log has of a transaction that could not be written whole (a full disk) is taken out again
    at once, and the next one is written in its place. After a failed sync, the transactions
    that were not synced are taken out of the log, and the store refuses writes and
    checkpoints until it is reopened; until then its readers still see them. A bulk load whose
    checkpoint cannot be written is undone in memory too.
  - Bulk loads write a new checkpoint instead, except a load of at most 100,000 quads
    into a store that already holds data, which is logged like a transaction: posting a few
    triples to a large dataset does not rewrite it.
  - A checkpoint replaces the previous one by renaming a pointer file.
  - On open, a transaction cut short by a crash is dropped.
  - A store whose current log (`wal-n.log`) is missing is refused, in both modes, with an error
    that names the file: the log holds every write since the checkpoint. Put the file back, or
    restore a backup. To open the store without those writes, create an empty file with that name.
  - On open, the log is replayed from the file in batches of 262,144 changes, each applied
    before the next is read (#1562). A store of 5M quads with a 550 MB log of 10M changes
    opens under a 500 MB memory limit. Holding the whole log as decoded quads, it peaked at
    5.5 GB and was killed under a 1.5 GB limit. The batches cost time: that open takes about
    55 s rather than 42 s. Nothing on disk changes while the log replays, so an open that
    stops part way (a crash, a kill, a damaged line) replays the whole log again the next
    time: a store whose replay did not finish is never checkpointed. A read-write open then
    folds a log larger than 256 MB, which a crash or a kill can leave, into a new checkpoint,
    so that the next open does not replay it again.
  - The log is folded into a new checkpoint once it reaches 256 MB
    (`Store::set_checkpoint_log_size`). A commit is complete once it is in the log: if that
    checkpoint fails (a full disk, say), the commit still succeeds, the log is kept, and the
    next commit tries again. While the files of a large store are still checked after it
    opened (larger than 1 GiB, see below), no checkpoint is written: a log that grew past its size
    meanwhile is folded as soon as the check ends, and a store that closes waits for the check
    and folds it then, so the next open does not replay it (#1560).
  - Locks are taken without poisoning: a panic inside a transaction (caught by the server)
    leaves its writes out and the store usable.
  - A write looks up its terms in the dictionary and checks its quads in the segments in
    parallel (`Transaction::insert_all`, which `INSERT DATA` and `INSERT … WHERE` use, and
    `Transaction::remove_all`, which `DELETE DATA`, `DELETE … WHERE`, `CLEAR`, `DROP` and the
    Graph Store Protocol's `PUT` use, #966). On a
    store on disk this runs on a pool of more threads than cores (`TRIPLETRAIL_LOOKUP_THREADS`,
    by default 4 per core, 32 to 128): right after a store opens, each lookup can wait on a
    read of the disk, and the reads then wait side by side rather than one after another
    (#437).
  - When a store opens, a thread reads the dictionary's saved hash index into the page cache
    from front to back, so the first writes find most of their terms without a random read
    of the disk each (#437). This is skipped for an index larger than a quarter of the
    machine's memory (or of `--memory-limit`), and with `TRIPLETRAIL_PREFETCH=0`. The pages are
    shared and file-backed, so the kernel can drop them under memory pressure.
  - A checkpoint links the dictionary pieces and segments it did not change from the one
    before, so a file can stay in the version an older release wrote. `Store::store_info(dir)`
    (`tripletrail store info`) reads the tag each file of the current checkpoint starts with and
    compares it with what this build writes; `Store::upgrade(dir)` (`tripletrail store upgrade`,
    #516) brings a closed store to this build's formats in steps, each from checkpoint to
    checkpoint: when a file is older, the store is opened, its log replayed and a checkpoint
    written with every file new (nothing linked or copied from the old one); then one step per
    `FORMAT` the store is behind (`FORMAT_STEPS` in `upgrade.rs`; none yet), on the closed store
    with an empty log. A step makes its checkpoint current by renaming `CURRENT` only once the
    checkpoint is complete, so a crash leaves the store as it was before the step, and a second
    run starts the step again. `Store::upgrade_open` (`POST /$/datasets/{name}/upgrade`) runs the
    rewrite on an open store, as a checkpoint whose every file is new, while reads and writes
    go on; it refuses a plan with a `FORMAT` step, which needs the store closed. A `FORMAT`
    step's conversion writes the files of the new checkpoint, and `raise_format` syncs them all
    before it renames `CURRENT`. A `FORMAT` step marks its checkpoint with a `FORMAT` file of its
    own before the switch, and the store's `FORMAT` is written after it: a crash between the
    two leaves a store that reads as the new format. Disk use during an upgrade is at most the
    store plus one checkpoint: the old one is deleted once the new one is current, before the
    command returns.
  - A checkpoint larger than 1 GiB is mapped without being read, and its files are checked
    against their sums in the background (#436). The check pauses while the store is being
    written, rests after each read as long as the read took, and tells the kernel to drop the
    pages it read, so that it does not push the store's own pages out of memory (#437). It
    keeps the pages that were in memory before it started (#1058): a store just loaded or
    copied stays in the page cache, where dropping them made its first queries read the
    indexes from disk.
- **Memory counted.** `Store::memory_use()` gives roughly the heap bytes of the dictionary, the
  quads in memory (segments in a mapped checkpoint are files, not heap), the parsed geometries,
  the union default graph's copies and, once built, the string ranks (#392: 4 bytes per term
  and 4 more per IRI or string). `Engine::memory_use` adds the indexes and caches queries
  build, and the server the map's caches; `/$/stats` and the memory quota read the sum. On
  RINF Germany (11.7 M triples, served from disk, after the map's warm-up) it is 152.6 MiB
  against the 145.1 MiB heap heaptrack measures, 5 % over. Before #392 it was 110.7 MiB of
  146.0 MiB, 24 % under: the string ranks were not counted, and the full-text index's word
  lists were counted by their length rather than their capacity.
- **Saved and read-only datasets.** `Store::save_to(dir)` writes a store to a new directory
  (a checkpoint and an empty log, written to a temporary directory first and renamed into
  place). `Store::open_read_only(dir)` memory-maps the checkpoint files instead of reading
  them: the dictionary, the segments and the geometries are used where they lie in the page
  cache, a log left by a read-write run is replayed in memory, and nothing on disk changes.
  A directory that holds no store is an error, not an empty dataset.
  Every write answers `StoreError::ReadOnly`. `Store::mapped_size()` says how many bytes are
  mapped. A read-write open maps the same files (#218), so the data of a checkpoint stays in
  the page cache, which the kernel can drop, instead of on the heap. Headers are checked against the file sizes
  before anything is allocated. Dictionary files are format 3 (`OXGSDIC3`): the keys are
  padded to 8 bytes so the end offsets can be mapped in place (from format 2 on), and common
  numbers and dates have inline ids instead of keys (#125); formats 1 and 2 still open. A
  piece that may hold WKT literals in binary form (`--render-wkt`, #370) is format 4
  (`OXGSDIC4`), otherwise as format 3, so that a binary from before it refuses the store
  rather than misread those keys (#428). Since #152 such a piece is format 5 (`OXGSDIC5`): a
  compact key's geometry may be a packed record (first byte `0x80`, then the number of
  decimals, then the record with varint counts and each coordinate as the zigzag varint
  difference from the one before, in units of that many decimals), used when every coordinate
  has at most 9 decimals and reads back to the same bits. Formats 4 and 5 both open.
  IRIs keep their namespace once (#152): a namespace is an IRI's text up to one of its last 8
  `/` or `#`, at least 8 bytes long. A new IRI takes the longest namespace kept, else the
  longest that an earlier IRI had, which is then kept (in the checkpoint's `namespaces.bin`),
  so `…/way/1/geom/track` shares `…/way/` with `…/way/1`. Its key is a 0, the namespace's
  number (a varint) and the rest of the IRI. The key is hashed as the full IRI, so lookups,
  saved indexes and string ranks work as before; the first IRI of a namespace stays written
  in full. Which namespace an IRI gets depends on the order the IRIs come in, since a shorter
  namespace already kept wins over a longer one not kept yet; the answers do not. The
  namespaces are held on the heap, with a hash table of them. A piece that may hold such keys is format 6
  (`OXGSDIC6`), or 7 (`OXGSDIC7`) when it may also hold WKT in binary form, so a binary from
  before refuses it; earlier formats open and grow. Since #456 a geometry record names the
  CRSs of a fixed table (Belgian Lambert 72 and 2008, the UTM zones of Europe, Web Mercator and
  other national grids) in one byte and any other EPSG CRS by its code in five, instead of its
  IRI in full (a Lambert 72 point: 18 bytes instead of 65), and the large geometries of the
  table's CRSs get a saved box as CRS84's do. The pieces that may hold WKT in binary form are
  then format 8 (`OXGSDIC8`), or 9 (`OXGSDIC9`) with namespaces, and record the highest CRS
  tag their keys use, so a binary from before refuses them; the geometries files are format 4
  (`OXGSGEO4`), which older binaries leave, parsing the geometries from their keys again.
  Each geometry in a projected CRS with a transform to CRS84 also gets a box in the lon/lat
  index frame there, four `f32` rounded outward (#522, about 20 bytes per geometry), with the
  version of the transformations that made it; a build with another version computes them
  again. See [store formats](store-formats.md). `Store::dictionary_usage()` reads every
  key and counts keys and bytes by kind of term (`tripletrail disk-usage`, #152).
  `Store::dead_terms()` reads every quad once, with a bit per dictionary term, and then every
  key: the terms no quad uses any more, their key bytes and their saved geometries' bytes
  (`tripletrail disk-usage`'s last line, `deadTerms` in its JSON, #758). The dictionary only
  grows: a delete leaves the terms of the quads it removes.
- **Compaction.** `Store::compact(dir)` (`tripletrail store compact`, #759, decision record 0013)
  rewrites a closed store with only the terms its quads still use. Each live term gets as its new
  ordinal its **rank**: the number of live terms up to and including it. The rank is read from a
  bit per term and a count every 512 terms, so no map of every term is built, and the old
  ordinal of a new one is found from them again by a search. The keys keep their order and are
  streamed, skipping the dead ones, to a file in `runs/` that is mapped, not to the heap; the
  checkpoint writes them from there as one dictionary piece with its index. So besides the sort
  of the quads (bounded by the memory limit) the heap holds a bit per term. The saved
  geometries are read by their old ordinals and copied. A store whose files are of an older
  version is refused: the new checkpoint is in this build's formats, so compacting it would
  upgrade it with no restore point; `Store::upgrade` (`store upgrade`) first keeps one. The quads are renumbered and every
  permutation is sorted again by the bulk load's sorter, under the memory limit, because an
  id's kind is in its low bits and a smaller payload can change the order of two ids. The result
  is the next checkpoint, in the current format, written next to the current one; `CURRENT`
  names it only once it is complete, so a crash leaves the store as it was, and the unfinished
  checkpoint is removed at the next open. The log is folded in, as by any checkpoint.
  **Term ids change** across a compaction: nothing outside a checkpoint holds them, and the
  saved spatial index, keyed to its checkpoint, is built again for the new one. The namespaces
  of compact IRI keys are kept as they are. A store without dead terms is left as it is. After
  the churn of `examples/dict_churn.rs` (1M triples, 10 rounds each replacing a tenth, a third of
  the terms dead), `dict*.bin` falls from 124.5 MB to 71.2 MB and `geoms*.bin` from 20.0 MB to
  10.0 MB, as in a fresh load of the same quads (71.2 MB and 10.0 MB); the segments are 18 %
  larger than a fresh load's (22.0 MB against 18.7 MB), as the order of the ordinals differs.
  The compaction took 0.7 s (release build).
- **Online compaction.** `Store::compact_online` (#760, decision record 0013 §2 and §3) compacts
  an open store on disk while it serves; `Engine::compact` and `POST /$/compact/{ds}` run it.
  The store's data (dictionary, quads, geometries and what is derived from them by id) sits
  behind one `Arc`, and a `Snapshot` keeps the data it was taken from, so a query running across
  the compaction answers from the old data. The steps:
  1. fold the log, then build the compacted data as `store compact` does, from a snapshot, into
     `compact-<n>/` beside the checkpoint, without any lock;
  2. catch up by applying the transactions logged meanwhile, read from the log, until fewer than
     1,000 transactions and 8 MB are left (three rounds at most, else it gives up);
  3. the cutover. First, holding nothing back, wait for the reads running then to end
     (`Store::reading`, which the engine's queries and the server's dataset requests hold),
     10 s at most (`OnlineCompaction::drain`). Then hold new reads back while the last running
     ones end, and take the writer lock, 250 ms at most in all (`OnlineCompaction::hold`); past
     that, let them through and try again, four times at most (`holds`). The lock comes last
     because an update sent to the server is a read too, also while it waits for that lock: with
     the lock taken first, several clients that wrote without a pause made the cutover give up
     (#1616). Reads begun in a transaction, as the engine's own writes do, are waited for with
     the lock, when no other write can begin one. Once it has the lock and no read runs: apply the rest of the log, write the result
     as the next checkpoint (linking the scratch files), replace the data, bumping the
     generation and `Store::data_epoch`, and let reads through again.

  What waits: reads and writes of the
  dataset (queries, and the server's requests to it) wait for 250 ms at most for the last
  running ones, then for the rest of the cutover (applying at most 1,000 transactions or 8 MB
  of log, linking the checkpoint, the swap). Requests that read no dataset (`/$/ping`,
  `/$/ready`, `/$/metrics`, the web UI's files) never wait. A query running across the
  cutover is waited for, not stopped. For the log, followers and backups this is an ordinary
  checkpoint. It gives up, changing nothing, when writes outrun it, a bulk load or another
  checkpoint comes in between, reads still run after 10 s (a slow client reading a large
  answer, say) or after four holds, a write that is no read (a bulk load, say) holds the writer
  lock for as long, or the store closes. Regular checkpoints wait while it runs (unless
  the log passes four times its limit). A `compact-*` directory that `CURRENT` doesn't name
  is removed when the store opens, and a background merge of the replaced data is dropped.
  Work derived from the data by id is built again: the engine drops its spatial index,
  routing graphs, ranges and cached results at the swap, so the first queries after a
  compaction that use them are slower, as after a restart. The text and vector indexes start
  over when `Snapshot::data_epoch` changes. `touched_between` across the swap is `None`.
  The server runs it by itself once enough terms are dead (`serve --auto-compact`, see
  [the server](server.md#operations)); `Store::idle_for`, `Store::removed_quads`,
  `Store::dictionary_len` and `Store::checkpoint_size` are what it decides by, and
  `Compacted::cutover_millis` says how long writes waited.

  **Memory** (#888). Sorting the renumbered quads in memory builds every permutation at once,
  about three times their 32 bytes each: 2.5 GB more heap for RINF's eight countries (27
  million quads). `OnlineCompaction::sort_memory` bounds it: past a third of it in quads, they
  are sorted on disk in runs, as a bulk load past the memory limit (`runs/`, given back after),
  and the derived permutations share the same memory. The server gives each compaction a
  quarter of the dataset's `maxMemory` or of `--memory-limit`, the lower, or with neither a
  quarter of the machine's memory or of its cgroup limit (the default the map's facet indexes
  take too). On RINF's eight countries under `--memory-limit 2G` (512 MB for the
  compaction) it took 334 MB more heap and 16.5 s, against 2.5 GB in memory; without a limit
  on a 16 GB machine (4 GB for it) the quads are still sorted in memory. `store compact`, on
  a closed store, sorts under the memory limit as before.
- **Upgrades in place.** A dataset written by a release opens with every later release as it
  is. Its checkpoints carry its files over: a checkpoint links the dictionary pieces and
  segments it did not change, and adds the new terms of a write as a new dictionary piece
  (#519). In a dataset that keeps WKT in binary form (the default) that piece is in the format
  of the CRS tags (`OXGSDIC8`, or `OXGSDIC9` with namespaces, #456), whether or not it holds a
  geometry; otherwise it is in the dictionary's own version. After a write and a checkpoint,
  0.1.0's dataset still has its `dict.bin` of `OXGSDIC3`, with the new piece beside it. A
  checkpoint never writes a file in an older version, but it keeps the release's files it did
  not change as they are: the geometry files and dictionaries with geometry keys of releases
  before the CRS tags stay older until `tripletrail store upgrade` rewrites every file. A dataset of a newer `FORMAT` than this build
  reads is refused before anything in it changes, with "written by a newer TripleTrail", not
  as corrupt. This is tested on the files releases actually wrote (#431). Each release has a
  fixture in `crates/tripletrail-server/tests/upgrade/fixtures/<version>/`: about 6,500 triples
  of `input.trig`, with point and line geometries, a named graph and a named routing network,
  loaded and served once by that release's own binary. The fixture keeps that release's answers
  to `tests/upgrade/queries/*.rq`: triples per graph, a spatial filter, a route and a full-text
  search. `cargo test -p tripletrail-server --test upgrade_in_place` serves a copy of each with
  the current code, checks those answers and the `FORMAT` the release notes give, inserts and
  deletes, checks the writes after a restart, and the version of every file of the checkpoint
  after them (`store info`): no file it wrote is older, and the older ones are the release's. It also checks that `FORMAT` 99 is refused as
  newer. 0.1.0 wrote store format 1 with dictionary format 3, and 0.2.0 and 0.3.0 wrote store
  format 1 with dictionary format 7. Their geometry files (`OXGSGEO3`), and the dictionaries
  that hold geometry keys (`OXGSDIC5`, `OXGSDIC7`), are older than this build writes since the
  CRS tags (#456): the fixtures open and answer as they are, and `store upgrade` rewrites those
  files, which the same test checks. The full-text index has no files in these releases: it is
  built again at the first search, which the fixture's search checks.

  From 0.3.0 a fixture is written in two sessions (`tests/upgrade/writes.ru`): after the first
  checkpoint, new terms, a polygon of more than 64 bytes and removals of quads it holds, so the
  second checkpoint has a second dictionary piece (`dict-1.bin`) and a second geometry file
  with a saved box (`geoms-1.bin`). Runs of added and removed quads are kept only for
  permutations of 16M quads or more, so no fixture has them; the store's own tests cover them.
  The release workflow makes each release's fixture with its Linux binary and opens the pull
  request that adds it with its store format in `tests/upgrade/formats.tsv` (#518), and CI's
  `upgrade-fixtures` job fails on main while a release `vX.Y.Z` has none
  (`.github/scripts/upgrade-fixtures.sh`).

  The other way, the **Upgrade forward** workflow (`.github/scripts/upgrade-forward.sh`) has the
  latest release serve a dataset the current build wrote (a fixture made with it) and answer the
  same queries. It runs on pull requests that change `crates/tripletrail-store/` or the fixtures,
  and by hand. From 1.0, within one major version, it must pass: an older 1.x reads what a newer
  1.x writes ([store formats](store-formats.md)). Before 1.0 the release may refuse the dataset,
  but only as "written by a newer TripleTrail". On 2026-11-29, 0.2.0 read the dataset 0.3.0
  wrote and gave the same answers, and 0.1.0 refused it as written by a newer TripleTrail
  (dictionary format 7).
- **Formats.** Every file of a store, its tag, whether it is final for 1.x or changes before
  1.0, and how a later 1.x adds to it without a break: [store formats](store-formats.md).

## Benchmark

In [tripletrail-bench](https://github.com/Matdata-eu/tripletrail-bench), `cargo run --release -p tripletrail-bench --bin store -- 45 45 30` generates the synthetic
ERA-shaped network and loads it into both stores, each in its own process. It then runs the
same queries through the same evaluator, with geo functions registered, and keeps the best of
three runs. Both stores return the same number of rows for every query.

Run on 4 cores, 2026-11-04. The data is 132,300 net elements and 148,410 net relations
(1,419,660 triples).

| | Oxigraph (memory) | TripleTrail store | speed-up |
|---|---:|---:|---:|
| bulk load (N-Triples) | 9,776 ms | 1,965 ms | 5.0x |
| memory after load (RSS) | 546 MB | 303 MB | 1.8x less |
| count all triples | 211 ms | 111 ms | 1.9x |
| ERA micro edge query (network build input, 280,620 rows) | 3,365 ms | 2,558 ms | 1.3x |
| element → geometry → WKT join | 611 ms | 210 ms | 2.9x |
| numeric FILTER on lengths | 64 ms | 30 ms | 2.1x |
| relations with navigability None | 45 ms | 10 ms | 4.3x |
| GROUP BY navigability | 58 ms | 15 ms | 3.9x |
| `geof:sfIntersects` over every WKT (no index) | 311 ms | 144 ms | 2.2x |
| 2,000 single-element lookup queries | 909 ms | 304 ms | 3.0x |

On the 203k-triple default grid (`20 20 20`), load is 2.3x faster and memory 1.7x lower, and
queries run 1.4–4.2x faster.

The ERA edge query gains least. Most of its time goes to `CONCAT`/`STR` building vertex names
row by row, which costs the same on both stores. Changing the profile to emit term ids, so the
network builder needs no strings, is part of switching the engine over.

### Cheaper lookups

(History: this measured the varint-delta blocks used before #169; segments now use the
bit-packed column blocks described under [Design](#design), which read any quad of a block
directly.) A lookup with subject and predicate bound finds its block by binary search, then decodes the
block from its first quad up to the match. That decoding was most of a lookup. Three changes:
blocks of 16 quads instead of 32 (half the decoding per lookup), a decoder unrolled by the
column that changes, and scans that take one reference count instead of four and skip the
delta merge when there is no delta.

The 6-pattern star (`?r a era:NetRelation ; era:elementA ?a ; …`, 262,680 rows) on the 60x60
grid (2.5 M triples), in memory, best of five:

| | before | after |
|---|---:|---:|
| 1,313,400 subject+predicate lookups, by term id | 0.50 s | 0.22 s |
| star query through SPARQL | 1.11 s | 0.82 s |
| count all triples | 0.21 s | 0.16 s |
| quad indexes in memory | 132 MB | 155 MB |

On the `30 30 30` store benchmark (637k triples), the ERA edge query drops from 1,014 ms to
871 ms, the element → geometry → WKT join from 95 ms to 73 ms and counting all triples from
50 ms to 42 ms; memory after load goes from 120 MB to 125 MB.

## Real RINF data

In [tripletrail-bench](https://github.com/Matdata-eu/tripletrail-bench), `cargo run --release -p tripletrail-bench --bin rinf -- --backend tripletrail|oxigraph <files>` runs the
real-data benchmark (loading, routing on three ERA profiles, spatial queries) on either store,
both in memory, each in its own process. Every query line ends with a digest of its solutions
that does not depend on row order, so the two outputs can be compared line by line.

The data is the public `rinf-plus` repository of graph.data.era.europa.eu, exported on
2026-11-04 as N-Triples per named graph and predicate (61 graphs, 41,666,423 lines, 6.9 GB). Three
Lithuanian literals longer than 16 MB were dropped, because Oxigraph's parser refuses lines that
long. Run on 4 cores and 15 GB of RAM. Pairs are 100 (one country) or 200 (all of RINF) random
places. Route times are p50 over the pairs with a path, on a cached network.

| All of RINF (41.1 M triples) | Oxigraph (memory) | TripleTrail store | |
|---|---:|---:|---:|
| bulk load | 227.0 s | 121.6 s | 1.9x faster |
| memory after load (RSS, freed memory returned) | 12,762 MB | 3,619 MB | 3.5x less |
| peak memory during load | 12,988 MB | 11,580 MB | |
| count all triples | 6,911 ms | 3,158 ms | 2.2x |
| network build, micro topology (first routing query) | 802 ms | 362 ms | 2.2x |
| network build, micro with reversing | 897 ms | 554 ms | 1.6x |
| network build, sections of line (60 k vertices) | 1,198 ms | 431 ms | 2.8x |
| `pgr_dijkstra` query, micro with reversing | 2.9 ms | 2.2 ms | |
| `pgr_dijkstra` query, sections of line | 2.3 ms | 2.4 ms | |
| scan all 305 k `geo:asWKT` literals | 631 ms | 254 ms | 2.5x |
| parse all of them (`geof:isEmpty`) | 2,192 ms | 1,338 ms | 1.6x |
| first `sfIntersects` FILTER (builds the spatial index) | 2,688 ms | 2,223 ms | 1.2x |
| `SUM(geof:metricLength)` over 148 k line strings | 2,691 ms | 2,171 ms | 1.2x |
| `ST_LineLocatePoint` for 148 k line strings | 1,633 ms | 841 ms | 1.9x |
| `geof:distance` < 2 km FILTER | 166 ms | 65 ms | 2.6x |

The TripleTrail store holds 6.4 M terms (dictionary 2.1 GB) and 1.98 GB of quad indexes, and keeps
229 k parsed geometries.

| | Norway, Oxigraph | Norway, TripleTrail | Lithuania, Oxigraph | Lithuania, TripleTrail |
|---|---:|---:|---:|---:|
| triples | 1.59 M | 1.59 M | 0.42 M | 0.42 M |
| bulk load | 4.8 s | 2.1 s | 2.6 s | 9.7 s |
| memory after load | 664 MB | 245 MB | 714 MB | 1,567 MB |
| network build, micro with reversing | 416 ms | 282 ms | 247 ms | 209 ms |
| `pgr_dijkstra` query, micro with reversing | 2.7 ms | 2.6 ms | 1.2 ms | 0.8 ms |
| `ST_LineLocatePoint`, all line strings | 309 ms | 220 ms | 100 ms | 91 ms |

Lithuania is the TripleTrail store's weak spot. Its graph has 92 `era:digitalSchematicOverview`
literals of 6-16 MB each, schematic drawings as WKT (562 MB of the 670 MB file, 8.4 M line
strings). The TripleTrail store parses every geometry literal when it is loaded, so it keeps both
the text and about 0.9 GB of parsed geometry, and spends about 6 s parsing. Oxigraph's store only
keeps the text. No query of the benchmark touches these literals. (Measured before geometries
were parsed lazily; see below.)

### Same results

Both stores return the same rows for every query, with three differences that are expected:

- **Triple count.** All of RINF has 41,145,174 triples in the TripleTrail store and 41,145,150 in
  Oxigraph's. The 24 extra are `era:loadCapabilitySpeed` values written both as `"60"` and
  `"060"` (`xsd:integer`) on the same subject. They are different RDF terms, and Oxigraph merges
  them because it stores the value (see "Exact terms" above).
- **Equal-cost routes.** On sections of line, `pgr_dijkstra` and `pgr_bdDijkstra` pick another
  path for some pairs (all of RINF and Lithuania). Their costs are the same: the
  `pgr_dijkstraCost` digest and the rows per route match. With several shortest paths, the one
  found depends on the order the edge query returns edges, and that order differs between stores.
- **Float sums.** `SUM(geof:metricLength)` differs in the last digit (18848400.49426554 against
  18848400.494265575 m), because rows arrive in another order.

### Fixed while measuring

- Parsed WKT kept the vectors of the WKT parser, which are sized for coordinates with Z and M:
  a line string held about four times the memory its points need. Parsing now copies the
  coordinates into vectors of the right size. This also shrinks the parse cache used with
  Oxigraph's store. Lithuania on the TripleTrail store went from 3.6 GB to 1.6 GB.
- The TripleTrail store parsed geometries through the shared parse cache, which kept a second copy of
  every literal's text. It now parses without the cache, because it keeps the geometry itself.

### Decision

The TripleTrail store is the default (2026-11-04). On all of RINF it loads 1.9x faster, needs 3.5x less memory
once loaded, builds routing networks 1.6-2.8x faster, runs the spatial queries 1.2-2.6x faster,
and returns the same results. Route searches take the same time, since they run on the network,
not the store. Two things to fix next, neither of which blocks the switch:

- **Parse geometries lazily**, so data with large non-spatial WKT (the Lithuanian schematics)
  does not cost load time and memory up front. Done since: geometries are now parsed on first
  use (see below).
- **Stream the bulk load.** A load read its whole chunk and parsed every quad before
  interning them, so peak memory during a load (11.6 GB for all of RINF in 1 GB chunks) was three
  times what the store keeps afterwards. Done since: N-Triples and N-Quads are read and parsed
  64 MB at a time on every core, while one thread adds each block's terms to the dictionary,
  and the index permutations are built one after
  another in one buffer. Loading the generated 60x60 grid (2.5 M triples, 359 MB of N-Triples)
  with `tripletrail load` now peaks at 350 MB instead of 1,267 MB, and takes 3.7 s instead of 4.0 s.

Once a load's dictionary keys are in mapped files (past an eighth of `--memory-limit`), a term
seen before is read back from those files at random. The thread that adds the terms did those
reads one at a time, each one waiting for the disk alone, so a load of 5B triples on a network
volume ran 39 hours at about 560 reads a second with a third of a core busy (#232). Now the
terms of each block are first looked up on the lookup threads (`TRIPLETRAIL_LOOKUP_THREADS`),
as the quad loads already did, and the adding thread only adds the new ones. Those mapped files
are also read without readahead (`MADV_RANDOM`): each page fault read about 100 KB around the
key, mostly keys nothing asked for, and pushed the ones it needed out of a small page cache.
On 48.9M synthetic triples (6.7 GB of N-Triples) with `--memory-limit 256M` and the process's
memory capped at 1.2 GB, 4 cores, two runs each, with the same answers:

| | load | read from disk | major page faults |
|---|---:|---:|---:|
| before | 91 to 92 s | 38 GB | 0.35M |
| no readahead only | 98 to 109 s | 15 GB | 1.3 to 1.4M |
| lookups on the lookup threads only | 79 to 85 s | 49 to 51 GB | 0.46 to 0.49M |
| both (now) | 71 to 78 s | 15 to 16 GB | 1.5 to 1.6M |

Without readahead each page fault reads less, but there are about four times as many; only
with the lookups side by side does that pay. The passes that read those keys in order (the
checkpoint at the end of the load, a rebuild of the dictionary's table) turn readahead back on
for their length: without it the checkpoint of the load above took 15 to 23 s instead of 10.

The one thread that adds the terms to the dictionary also bounded a load held in memory. A
profile of a load of 20M synthetic RINF-like triples (`crates/tripletrail-store/benches/gen_load.py
2000000`, 2.5 GB of N-Triples; 4 cores) showed it busy 13 of the load's 20 s, a third of that
hashing keys and a sixth comparing them with the keys they matched, while each operational
point's subject came 9 times and the predicates, classes and countries on most lines (#419).
Now the parsing threads hash each key and give each block part's keys once, in the order the
part first has them; the adding thread looks up each key once a part, with the hash it was
given, and numbers the terms as it did before, so the store's files are byte for byte the same. That
thread is now busy 7.6 s instead of 13.1 s.
Median of three runs, `tripletrail load` of that file, before and after:

| | load | peak memory (RSS) |
|---|---:|---:|
| before | 20.7 s | 2,210 MB |
| after | 14.5 s | 2,293 MB |

The checkpoint at the end of such a load then wrote the dictionary's hash index (`dict.idx`,
12 bytes a key) by filling a mapped file at random. That took minutes, and under memory pressure
the system wrote its dirty pages back again and again: the 5B load ended in hours that only
wrote, with the store's size unchanged (#232). The index is now filled on the heap and
written in order, at most half of `--memory-limit` (4 GiB without one) at a time. A larger
index is built in windows of slots, each pass reading the piece's keys again. On 400M synthetic
triples (38.8 GB of N-Triples) with `--memory-limit 2560M` and the process's memory capped at
10 GB, 4 cores (the 5B run's ratios):

| | load | written in all |
|---|---:|---:|
| before (two runs) | 1,637 to 1,675 s | 85 to 99 GB |
| now | 1,413 s | 22 GB |

Before, the checkpoint wrote about 80 GB in five minutes, most of it while `dict.idx` (960 MB)
was the only file still being written. The store is 13.1 GB either way.

#### What `--memory-limit` bounds during a load (#241)

The limit bounds what grows with the data: the quads waiting to be sorted (half the limit),
the dictionary's keys on the heap (an eighth, then mapped files) and `dict.idx` while it is
filled (half, in windows). On top of that a load needs up to about 650 MB that does not grow
with the limit or the data: the text of the blocks in flight (64 MB each, about four at once,
one read, one parsed on every core, two waiting for the dictionary) with their parsed terms,
and the allocator's per-thread caches. **Size a machine or a cgroup at the limit plus 1 GB.**

The `tripletrail` binary's allocator (mimalloc) gave memory a load had freed back to the
system after 1 s, and a load frees and allocates its blocks and chunks faster than that.
It now does so after 100 ms (`MIMALLOC_PURGE_DELAY` overrides it). On 48.9M synthetic triples
(6.7 GB of N-Triples), 4 cores, best of three (peak anonymous memory and load time):

| | `--memory-limit 256M` | `--memory-limit 2560M` | 256M, memory capped at 1 GB |
|---|---:|---:|---:|
| before | 1,057 to 1,142 MB, 50.2 s | 3,169 to 3,403 MB, 48.2 s | killed after 40 s |
| now | 877 to 885 MB, 51.6 s | 2,883 to 2,933 MB, 50.1 s | 66.0 s |

At 2560M the peak is 1.13x the limit, at 256M 3.4x: there the fixed part above is most of it.
Smaller blocks under a small limit took that part down further (769 MB with a 32nd of the
limit a block), but cost 10 to 15% of the load time, so the blocks stay 64 MB.

#### Where a bulk load spends its time (#730)

A bulk load records the wall time of each of its steps and the process's peak memory
(`VmHWM`) at the end of each, and the time a thread was busy with each part of a step.
`tripletrail load` writes them as `load step` lines with `--verbose`, or when the file took 10 s
or more (as do the other commands that load files, such as `serve --load`), and
`Store::load_steps()` gives them to code. The parts:

| Part | What a thread does in it |
|---|---|
| `read/input` | reads the input's next 64 MB block, while the block before is parsed (N-Triples and N-Quads; other formats read as they parse) |
| `read/parse` | parses each block on every core and hashes each term's key (N-Triples and N-Quads; other formats: the rest of the parsing thread's time) |
| `read/look up` | looks the keys of a block up in the dictionary's mapped files, on the lookup threads (only once the dictionary is past an eighth of `--memory-limit`) |
| `read/add terms` | the one thread that numbers the terms: finds or adds each key in the dictionary's table |
| `read/ids and sorted runs` | writes each triple's ids to the sorter; past half of `--memory-limit`, sorts each full chunk and writes it out as a run |
| `read/dictionary to disk` | moves the dictionary's newest keys to mapped files, past an eighth of `--memory-limit` |
| `sort` (no parts) | sorts every permutation in memory, one after another |
| `sort/spog`, `sort/posg`... | past `--memory-limit`: merges the runs into SPOG, then sorts each other permutation from it, four at a time |
| `write/dict-0.bin`, `write/spog.seg`... | writes one file of the checkpoint (each on its own thread), and syncs it |
| `entail` | brings a kept RDFS or OWL 2 RL entailment up to date, before `write` |

The peak memory is the process's resident set, which counts the pages of mapped store files
too, so past `--memory-limit` it is above the limit.

Synthetic data shaped like osm2rdf's OpenStreetMap output (a type, one to five tags from small
vocabularies, a unique name on a fifth of the features, a geometry node with a unique WKT point
or line of 2 to 40 points, a timestamp and a version: 170 bytes a triple), loaded from a local
file with `tripletrail load`, 4 cores, 15 GB of memory, one run each (seconds; the parts are busy
times):

| | 12.5M | 25M | 50M | 25M, `--memory-limit 1G` | 50M, `--memory-limit 1G` |
|---|---:|---:|---:|---:|---:|
| load | 11.7 | 23.7 | 51.6 | 30.7 | 55.5 |
| read | 6.9 | 13.7 | 31.2 | 16.2 | 31.1 |
| read/parse | 5.7 | 11.1 | 25.7 | 13.7 | 26.1 |
| read/add terms | 3.1 | 6.2 | 13.7 | 5.9 | 10.6 |
| read/look up | 0 | 0 | 0 | 4.5 | 10.7 |
| read/ids and sorted runs | 0.5 | 1.2 | 2.6 | 2.1 | 4.1 |
| sort | 2.4 | 4.8 | 10.0 | 8.8 | 14.6 |
| write | 2.4 | 5.3 | 10.4 | 5.7 | 9.9 |
| write/dict.bin | 2.4 | 5.3 | 10.4 | 5.0 | 9.1 |
| peak RSS | 1.8 GB | 3.6 GB | 7.0 GB | 3.1 GB | 5.4 GB |

Up to 50M the load grows about linearly. Reading is 56 to 60% of it, mostly parsing on the 4
cores, while the one thread that adds the terms is busy for 40 to 45% of the step. Writing is
the dictionary's keys (`dict.bin`) alone, on one thread, while the other files take under
3 s together. Past the memory limit, the lookups of keys already in mapped files grow faster than
the data: 4.5 s at 25M, 10.7 s at 50M (#730). The cost of a lookup does not grow, though; the
number of lookups does (#774). They start only once the dictionary is past an eighth of the
limit, so twice the data gives more than twice the lookups: from 25M to 50M triples their number
grows 2.1 times and their time 2.4 times. With `--memory-limit 1G`, 3.9M keys are looked up at 12.5M triples, 9.1M at 25M and 19.4M at 50M,
and each compares 0.14 keys in the mapped files on average at every size. A lookup takes 0.55
µs of a lookup thread's time at 12.5M and 0.61 µs at 25M; the rest of the variation is the
lookup threads (32 or more) sharing the cores with the parse: with
`TRIPLETRAIL_LOOKUP_THREADS=4` the 25M load took 27.4 s instead of 30.0 s (two runs each), on
pages already cached. The threads stay many for a store on a network volume, whose reads wait
(#437).

Loading from a pipe (`mkfifo`, `head -n` into it) took about 4.5 times as long, with the parsing
thread waiting for its input: 25M triples in 103.6 s instead of 23.7 s, 83 s of it in
`read/input`. Each read of a pipe gives at most 64 KB, and `read_to_end` spent about 2 ms on the
block's spare room for each. Since #775 the loader reads into a block it zeroed once, and parses
each block while it reads the next, so the pipe's writer never waits for a parse. 25M short
triples (1.8 GB, 4 cores, two runs each): 16.4 and 17.4 s from the file, 17.2 and 17.9 s from a
named pipe, with `read/input` 1.2 s and 4.4 s (it overlaps the parsing now). The peak memory
grows by one block (64 MB).

### Streaming bulk load on all of RINF

All of RINF (61 files, 6.9 GB of N-Triples, 41,145,174 triples), TripleTrail store, 4 cores, one run
each. Every query's digest and row count is unchanged:

| | before, 1 GB chunks (8 loads) | after, 1 GB chunks | after, one load |
|---|---:|---:|---:|
| bulk load | 201.8 s | 143.0 s | 55.9 s |
| peak memory during load (RSS) | 10,979 MB | 5,354 MB | 3,962 MB |
| memory after load (RSS) | 2,600 MB | 2,614 MB | 2,616 MB |

Loading everything at once is 3.6x faster than before and peaks at 1.5x what the store keeps
afterwards, so the RINF benchmark now loads all files in one bulk load instead of 1 GB chunks.
The earlier "before" run on this machine took 122 s, so expect noise between runs.

### Lazy geometry parsing

Geometries are now parsed on first use. Same benchmark, TripleTrail store, before and after; every
query's digest and row count is unchanged:

| | Lithuania before | Lithuania after | Lithuania, Oxigraph | Norway before | Norway after |
|---|---:|---:|---:|---:|---:|
| bulk load | 9.7 s | 2.1 s | 2.6 s | 2.1 s | 2.0 s |
| memory after load (RSS) | 1,561 MB | 621 MB | 714 MB | 245 MB | 204 MB |
| first `sfIntersects` FILTER (builds the index) | 376 ms | 193 ms | 108 ms | 687 ms | 687 ms |

The first spatial query does not get slower: building the index already parsed every
`geo:asWKT` geometry. Lithuania now loads faster than on Oxigraph's store and needs less memory.

At the time of this measurement the TripleTrail store read its segments into memory on open.
Since #218 it memory-maps its checkpoint files, read-write stores included, and
`--memory-limit` loads data larger than memory.

### PSOG and GPSO (#168)

The two permutations sorted by predicate then subject. Measured 2026-11-08 on one cloud
container (4 cores), main and this change built and run back to back, Sparqloscope queries
over HTTP with the result cache off, best of 10 runs, all answers identical:

| | BSBM 1M (953k triples) | RINF 0076 (1.59M triples) |
|---|---:|---:|
| Sparqloscope geometric mean (102 queries) | 6.42 → 6.14 ms | 10.17 → 9.73 ms |
| join queries (10) | 3.27 → 3.09 ms | 7.61 → 5.93 ms |
| `join-3-star-largest-sum-of-join-sizes` | 11.2 → 9.2 ms | 35.6 → 18.7 ms |
| `join-2-largest-result` | 6.7 → 4.6 ms | 29.5 → 14.7 ms |
| EXISTS queries (10) | 8.74 → 7.06 ms | 29.9 → 22.8 ms |
| quad segments on disk | 43.1 → 57.6 MB (+34 %) | |
| store on disk (with dictionary) | 102.6 → 117.2 MB (+14 %) | 189.4 → 214.1 MB (+13 %) |
| bulk load | 1.17-1.24 → 1.22-1.26 s | 1.93-2.18 → 2.09-2.26 s |

The gain grows with the size of the joined predicates, since the sort it saves is n log n.
The OPTIONAL queries don't use the merge join and move within the noise of this container
(±30 % between runs).

## Not done yet

- The spatial index reads parsed geometries from the store, but the network builder still
  reads edges through SPARQL and strings. Building networks from term ids comes next.

