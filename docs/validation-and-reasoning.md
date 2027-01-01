# Validation and reasoning

TripleTrail checks data against SHACL shapes, runs SHACL-AF rules, and derives what RDFS and
OWL 2 RL entail. Each works from the command line on files or on an on-disk dataset, from
Rust and Python, in a [pipeline](server.md#pipelines), and in the
[Workbench](server.md#workbench), where shapes and rules are developed against sample data.

## SHACL validation

`engine.validate(&shapes_graph, data_graph, &mut sink)` validates a graph of the store against
the shapes of a named graph and gives the W3C validation report as triples, as they are made, so
a report with a million results is never held in memory; it returns `sh:conforms`.
`engine.validate_results` gives the results as values instead. There is one `sh:ValidationResult` per
failing constraint (per failing value node for constraints on each value), with `sh:focusNode`,
`sh:resultPath`, `sh:value`, `sh:sourceShape` (the property shape for property constraints),
`sh:sourceConstraintComponent`, `sh:resultSeverity` (the shape's `sh:severity`) and
`sh:resultMessage` (the shape's `sh:message`s, or those of the SPARQL constraint; for a
SPARQL-based result, each `{$var}` and `{?var}` is filled in from the solution and the
component's parameters, as SHACL 5.3.2 and 6.4 say: an IRI as the IRI, a literal as its
lexical form, an unbound variable left as written; solutions that make the same result, with
the same focus node, value, path and message, give it once, #91). Failures of
shapes reached through `sh:node`, `sh:not`, `sh:and`, `sh:or`, `sh:xone` or
`sh:qualifiedValueShape` are one result of that constraint, whose `sh:detail`s are the results
of the value node against the nested shapes it fails: the shape of `sh:node`, the members of
`sh:and`, `sh:or` and `sh:xone`, and the qualified shape when there are too few qualified values
(`sh:not` has none, as its shape conforms). Details nest as deep as the shapes, are not counted
as results, and stop at about 1,000 per focus node and targeted shape. The server's JSON results
(`/$/datasets/NAME/validate`) give them as `details`. SHACL-AF rules of the shapes graph run
first, in memory.

The value ranges (`sh:minInclusive` and the like) and `sh:lessThan` compare as the query engine's
`<` does: numbers, strings, booleans, dates, times and durations, and `xsd:gYear`,
`xsd:gYearMonth`, `xsd:gMonthDay`, `xsd:gMonth` and `xsd:gDay`, each with values of its own type
(#1765; SPARQL 1.1 defines no order for those five, and some other validators report them). Values
that can't be compared are a result. Integers and decimals are compared exactly, whatever their
number of digits; with an `xsd:float` or `xsd:double`, as numbers of that type.

`sh:pattern` takes the regular expressions of XPath, with `\i` and `\c`
for the characters of XML names and `[a-z-[aeiou]]` for a range without some. Back-references
(`(a)\1`) and Unicode blocks (`\p{IsGreek}`) aren't supported: the shapes are then refused, with
the pattern in the message.
A pattern may have 250,000 bytes, with `\i` and `\c` written out as the ranges they stand for, and
about 3,000 classes such as `\W` or `\p{L}`. The patterns of one shapes graph take 200 MB at most
when compiled.
SPARQL's `REGEX` and `REPLACE` read their patterns the same way, up to 10 MB when compiled:
`^\w{1,100}$` takes about 5 MB. A pattern past one of these limits is an error (`400`) that says
which. A pattern with a fault gives no value, as SPARQL has it. A match stops at the timeout, however
long the text.

A `LIMIT` or `OFFSET` in the SPARQL of a shape counts the rows of one focus node (#1860), in a
SPARQL-based constraint, a SPARQL validator and a rule: `ORDER BY ?value LIMIT 1` reports the
first value of every focus node that has one. A query runs for up to 4,096 focus nodes at once,
but a rule with a limit, and any query with a limit in a sub-select that returns `$this`, runs once
per focus node, which is slower on many of them.

The SHACL 1.2 list constraints (#725) check values that are RDF lists: `sh:minListLength` and
`sh:maxListLength` bound the number of members, `sh:uniqueMembers true` forbids a member twice,
and `sh:memberShape` checks every member against a node shape. Each gives one result per value
node that fails, with the list as `sh:value` (`sh:MinListLengthConstraintComponent`,
`sh:MaxListLengthConstraintComponent`, `sh:UniqueMembersConstraintComponent`,
`sh:MemberShapeConstraintComponent`). Only a well-formed list passes: `rdf:nil`, or a node with
exactly one `rdf:first` and one `rdf:rest` whose rest is a well-formed list, without a loop
(other properties of the list nodes are allowed). So a shapes graph can be checked against the
SHACL 1.2 draft's [SHACL-for-SHACL](https://www.w3.org/ns/shacl-shacl) shapes, which use them:
`tripletrail validate --data my-shapes.ttl --shapes shacl-shacl.ttl`.

```sh
tripletrail validate --data kg.ttl --shapes shapes.ttl --report report.ttl   # in memory
tripletrail validate --data kg.ttl more.ttl --shapes shapes.ttl              # several files after one option
tripletrail validate --location /data/tripletrail --dataset kg --shapes-graph https://example.com/shapes
```

The command exits with status 1 when the data does not conform (warnings and infos
included, as `sh:conforms` is defined; results of SHACL 1.2's `sh:Debug` and `sh:Trace`
severities leave it conforming); the report goes to standard output as Turtle without
`--report`. A graph given with `--shapes-graph`, `--data-graph` or `--lookup-graph` that the
dataset does not have is an error that names it, for `tripletrail infer` too (#1714); a file
given with `--shapes` or `--data` may be empty.

The last line on standard error counts what was checked: `conforms in 0.1 s: 3 shapes, 1,618
focus nodes, 0 results` (the shapes with a target, and the nodes their targets select, a node
once for each shape). Data also conforms when nothing was checked, so a warning says when the
shapes files hold no shape, when no shape has a target, or which shapes matched no data, such as
one that targets a class the data doesn't use (#1726). The exit status stays 0. In Python,
`engine.validate` raises a `ValueError` for a shapes graph or a data graph that does not exist.

Lookup data (#91), such as the vocabularies, code lists and ontologies that `sh:class`, paths
and SPARQL constraints read, can be read without being validated: `--lookup FILE` (repeatable;
loaded into the graph `urn:x-tripletrail:lookup`) with files, `--lookup-graph IRI` (repeatable)
with `--location`. The data and the lookups are then one data graph to the shapes, but focus
nodes come from the data only: class targets are the instances the data types (subclasses come
from both), `sh:targetSubjectsOf` and `sh:targetObjectsOf` the data's triples, SPARQL targets
the nodes the data has triples about, and `sh:targetNode` stays as written. In Rust,
`Engine::validate_report_with` and `Engine::validate_counted_with` take the lookup graphs;
lookups need a named data graph when the default graph is the union of the graphs.

As in SHACL 1.2, `sh:datatype`, `sh:nodeKind` and `sh:class` also take a list (#852): a value
conforms when it has one of the datatypes, is of one of the node kinds, or is an instance of
one of the classes, and fails with a single result otherwise.

As in SHACL 1.2, `sh:equals`, `sh:disjoint`, `sh:lessThan` and `sh:lessThanOrEquals` take any
property path as the other side, not only a property, and `sh:subsetOf` (#853), on node and
property shapes, requires each value node to be a value of its path from the focus node too
(one result per value node that is not).

The other SHACL 1.2 Core constraints are supported too (#854): `sh:rootClass` (each value is
an IRI that is one of the given classes or a SHACL subclass of one; one class or a list),
`sh:singleLine true` (no value is a literal with a line feed, vertical tab, form feed or
carriage return), `sh:someValue` (at least one value node conforms to the shape; one result
without `sh:value` otherwise) and `sh:uniqueValuesFor` (one property or a list: no other
target node of the shape has exactly the same values of them; the target nodes come from the
shape's own targets in the whole data graph, also when the shape is reached through `sh:node`
or only part of the data is validated, and a node without any of the values is unique).

A property shape's value nodes can also come from the shapes graph, as in SHACL 1.2 (#858):
`sh:values` adds its IRIs and literals to the nodes the path reaches, and `sh:defaultValue` is
the value node when there is no other (no value on the path and none from `sh:values`). Every
constraint of the shape then sees them, `sh:minCount` included. SHACL 1.2 Core defines only
constant node expressions here; a blank node value of either is ignored. In SHACL 1.0
`sh:defaultValue` did not take part in validation, so a shape that has it can now report what
it did not before.

SHACL 1.2's targets and shape typing work too (#856):

- `sh:targetWhere` takes a shape, and the nodes of the data graph that conform to it are the
  focus nodes. Only some nodes are tried when the shape bounds them: a node shape with
  `sh:class` (its instances), `sh:hasValue` or `sh:in` (those values); a property shape whose
  path is a predicate or `sh:inversePath` of one, with `sh:minCount` 1 or more or `sh:hasValue`
  (the subjects, or objects, of that predicate); or a node shape whose `sh:property`,
  `sh:node` or `sh:and` reaches one of these. Without such a condition every distinct subject
  and object of the data graph is tried: they are collected one predicate at a time into a set,
  which holds each node once (about the memory of the data's distinct terms, not of its
  triples), and each is checked against the shape. On a large store, give the shape a
  condition. Such a shape also makes validation read every predicate, so a pgRouting shape
  filter that uses it is dropped on any write.
- A node that names a shape with `sh:shape` in the data graph is a focus node of that shape.
- `sh:ShapeClass` is a node shape and a class at once: its instances in the data are its
  focus nodes, as for a node that is both `rdfs:Class` and `sh:NodeShape`.
- `sh:closed sh:ByTypes` closes a node over the properties of its types. Each `rdf:type` of the
  value node contributes the properties of the `sh:property` shapes of that class, of its
  superclasses (`rdfs:subClassOf`), of the shapes that target it with `sh:targetClass`, and of
  the shapes those reach through `sh:node`. `rdf:type` and `sh:ignoredProperties` are allowed
  too. A class is followed to its superclasses and targeting shapes only when the shapes graph
  declares it `rdfs:Class`, `owl:Class` or `sh:ShapeClass`; a class declared only in the data
  graph contributes just its own `sh:property` shapes, if any.

`tts:orderedPeriod true` (#313; `tts:` is `http://w3id.org/tripletrail/shapes#`) on a property
shape checks the temporal entities its path leads to, read as `tt:hasPeriod` reads them
([function matrix](function-matrix.md)): the value node, or each `time:hasTime` of it. There is
one result, with the entity as `sh:value`, for each interval whose earliest beginning
(`time:hasBeginning`, `dcat:startDate`, `schema:startDate`) is not before its latest end
(`time:hasEnd`, `dcat:endDate`, `schema:endDate`); an end written as a date, month or year
covers its whole span, and an end written as a date-time is the end itself. There is one
result for each two XSD writings of one instant (`time:inXSDDateTimeStamp`, `inXSDDateTime`,
`inXSDDate`, `inXSDgYearMonth`, `inXSDgYear`; the value node, its beginning or end) that have no
instant in common, with the first by property name as `sh:value` and both in the message. `tt:hasPeriod` gives
the first no period and the second its most precise writing, so without the check they drop out
of "valid at" queries unnoticed. The results' `sh:sourceConstraintComponent` is
`tts:OrderedPeriodConstraintComponent`; a `sh:message` on the shape replaces the default
messages. The checks are queries that use the `tt:` period functions, so they need the
TripleTrail engine, as every validation through the CLI, server and Python does; a node shape
ignores the parameter. When the data graph is the store's default graph and no rules infer
triples (#1032), the interval check reads the periods of its focus nodes through the query
engine, a batch of 4,096 at a time, so a few focus nodes read only their own periods: one
focus node of a 200,000-interval store takes about 40 ms with the command's start (it took
about 22 s before). On a named data graph, or with lookup graphs or rules, the checks run on
the validator's own SPARQL evaluator, and with more focus nodes than one batch each runs once
over the whole data graph, as `tt:hasPeriod` there reads the periods of all entities at once
either way. On 1.5 million generated validity intervals (7.2 million triples: dates on both
sides, a tenth open-ended), `tripletrail validate --data … --shapes …` with this one shape
takes 30 s on 4 cores, 25 s of it validating (4 min 50 s on the validator's own evaluator);
200,000 take 4.3 s (31 s).

For RDF 1.2 data (#855), `sh:reifierShape` on a property shape whose path is a property (or
the inverse of one) checks the reifiers of each statement it reads: every `?r` with
`?r rdf:reifies <<( focus p value )>>` (written `focus p value {| ... |}` or `~ ?r` in Turtle)
must conform to the shape, with one result per reifier that does not, the value as `sh:value`
and the reifier's own results as `sh:detail`s. With `sh:reificationRequired true` a value
without any reifier is a result too. `sh:nodeKind sh:TripleTerm` accepts triple terms (alone,
or in a list of kinds), and `sh:uniqueLang` treats a base direction as part of the language:
`"A"@ar--ltr` and `"A"@ar--rtl` may both be there, two `@ar--ltr` values may not.

As in SHACL 1.2 (#857), one constraint can have a severity or be deactivated on its own, by
an RDF 1.2 annotation of its triple: `sh:datatype xsd:integer {| sh:severity sh:Warning |}`
gives that constraint's results `sh:Warning` whatever the shape's `sh:severity`, and
`sh:property ex:AgeShape {| sh:deactivated true |}` leaves that one constraint out. A
constraint whose parameter has several values (two `sh:datatype`s on one shape, say) takes an
annotation only when it is on a shape (`sh:property`, `sh:node`, ...) or a `sh:sparql`
constraint, whose value tells them apart. The severities `sh:Debug` and `sh:Trace` are reported
like the others but leave `sh:conforms true` (and the server's `conforms`). In Rust,
`ReportWriter::with_conformance_disallows` sets the severities that make the data not
conform, and the report says which (`sh:conformanceDisallows`): `[sh:Violation]` lets data with
only warnings conform.

On the tripletrail store, validation reads the data by term ids (#711): focus nodes, paths,
`sh:class` (with its subclasses), `sh:hasValue`, `sh:in`, `sh:nodeKind`, `sh:minCount` and
`sh:maxCount`, `sh:equals`, `sh:disjoint`, `sh:subsetOf`, `sh:closed`, `sh:node`,
`sh:property`, `sh:not`, `sh:and`, `sh:or`, `sh:xone` and qualified shapes compare ids, and
`sh:datatype` does for IRIs, blank nodes, strings and the numbers and booleans stored in their
id. A value is decoded only for the constraints that read its text or value (ranges, lengths,
patterns, languages, other datatypes, lists, SPARQL) and for the results of a failing focus
node. Ids are the same term when equal, so the report is the same as read by terms. The ERA's
RINF shapes without their SPARQL constraints on the RINF data of Norway (1.7 million triples
with the ERA vocabulary and code lists, 408 shapes, 3 million focus node checks) validate in
1.3 s instead of 3.0 s (the median of five runs, the same report); with their SPARQL
constraints, which run as queries, in 10.4 s instead of 11.8 s. Data read with Oxigraph's
store, or with rules' inferred triples, is read by terms as before.

SPARQL-based constraints (`sh:sparql`) and the SPARQL validators of constraint components run on
the query engine, with the focus nodes bound (#1706), so a constraint takes about as long as its
query does on its own, in the default graph and in a named one. They run on the validator's own
SPARQL evaluator, which can be several times slower, when rules inferred triples, with lookup
graphs or a union default graph, for focus nodes that are blank nodes, for a query with `GRAPH`,
`SERVICE`, `LIMIT` or `OFFSET`, and once the store was written to after the validation began: a
validation reads one snapshot. The report is the same either way. One difference: a constraint
that itself uses a property function of the engine, such as `tt:hasPeriod`, finds matches on the
engine only. From Python,
`Engine.validate(shapes_graph, *, data_graph=None, report_graph=None)` returns a report with
`conforms`, `results` (dicts, ready for `pandas.DataFrame`) and `serialize()`.

For a non-conformance rate per shape, `--stats` (`statistics=True` in Python,
`Engine::validate_counted` in Rust) also counts the focus and value nodes each shape was
checked against, conforming shapes and targeted shapes with no focus nodes included. A shape
reached through `sh:property`, `sh:node`, `sh:and`, `sh:or`, ... counts the value nodes of
its parent, once per parent focus node, so `ttsh:focusNodes` counts a node reached from two
parents twice. `ttsh:distinctFocusNodes` counts each focus node once, however it was reached
and however many targets select it, and `ttsh:failingFocusNodes` the distinct focus nodes of
the results whose `sh:sourceShape` is the shape (those in `sh:detail`s included), so their
ratio is the shape's failure rate. Both are counted by a 64-bit hash of each node, 8 bytes a
node; two nodes count as one with a probability under one in a million below six million
nodes. The report gets one IRI node per shape (no blank nodes, for pipelines that
skolemise):

```turtle
[] a sh:ValidationReport ;
  ttsh:shapeStatistics <urn:tripletrail:shape-statistics:...:0> .
<urn:tripletrail:shape-statistics:...:0> ttsh:shape ex:PersonShape ;
  ttsh:shapeIri ex:PersonShape ;
  ttsh:validationMilliseconds 41.207 ;
  ttsh:focusNodes 1200 ; ttsh:valueNodes 1200 ;
  ttsh:distinctFocusNodes 1200 ; ttsh:failingFocusNodes 37 .
```

A targeted shape also gets `ttsh:validationMilliseconds` (#938), an `xsd:decimal`: the wall
time validation took on that shape, from finding its focus nodes to checking the last one,
with the shapes they reach through `sh:property`, `sh:node`, `sh:and`, ... and its SPARQL
constraints, but not the time spent writing its results. Shapes run one after the other, so
the times add up to about the whole validation (without the rules' inference); sort by it to
find the shapes to make faster. A shape reached only from other shapes has no time of its
own: it is in theirs. A validation of one focus node gives no times.

`ttsh:shapeIri` names the shape the same way in every run, to compare runs. A shape with an IRI
is its own IRI. A blank node shape, such as a property shape written inline as
`sh:property [ ... ]`, gets a new label every time the shapes are read, so it is named from the
nearest node that refers to it and has an IRI (its node shape), then `#` (or `-` when that IRI
already has a `#`) and 16 hexadecimal digits of a 64-bit FNV-1a hash of the shape's own triples
written out, nested blank nodes and lists in full and sorted:
`ex:PersonShape-3f9c0a7d51e2b864` for a property shape of `ex:PersonShape` whose IRI is
`http://example.com/shapes#PersonShape`. A blank node shape no IRI refers to is
`urn:x-tripletrail-shacl:shape:` and the digits. The name changes when the shape's own triples
change, and not when other shapes do. Two blank node shapes of the same node shape that say
exactly the same thing get the same name. In the report, `ttsh:shape` is the blank node the
results' `sh:sourceShape` names, and `ttsh:shapeIri` the stable name; the W3C part of the
report is unchanged. In Rust, `Shape::iri`, `ShapeCount::iri` and
`ValidationResult::source_shape_iri` hold it.

`ttsh:` is `http://w3id.org/tripletrail/shacl#`; in Python, `report.shape_counts` holds one dict
per shape (`shape`, `shape_iri`, `property`, `focus_nodes`, `value_nodes`,
`distinct_focus_nodes`, `failing_focus_nodes`, `validation_milliseconds`, `None` for a shape
that is not targeted); the server's JSON answer has `shapeIri`, `distinctFocusNodes`,
`failingFocusNodes` and `validationMilliseconds` (`null` for a shape that is not targeted).
In Rust it is `ShapeCount::validation_time`.

### Limits of a validation

A validation stops when its request does: at the timeout, with a `503`, or when its client
closes the connection. That holds for the SHACL service, `validate` and `infer`, the preview of
a shapes edit, the check of a record written over REST or GraphQL (nothing is written then),
the check of a write that shapes may refuse, and shapes that filter a route.

Shapes may refer to one another in any way, also
[to themselves](#shapes-that-refer-to-themselves). Many shapes that lead to the same nested one
don't make a validation much longer. The details of a result go 64 shapes deep, and past 4,096
property shapes explained for one focus node, the report leaves out results it already has. Two sizes are refused as shapes that do not compile (`422`), as they only occur
when paths or blank nodes share their parts many times over: a path of more than 10,000 steps,
and blank node shapes and node expressions of more than 1,000,000 parts in total.

### Shapes that refer to themselves

SHACL leaves the meaning of a recursive shape to the validator. Here a node conforms unless its
data shows that it doesn't:

```turtle
ex:Person a sh:NodeShape ; sh:targetClass ex:Person ;
  sh:property [ sh:path ex:name ; sh:minCount 1 ] ;
  sh:property [ sh:path ex:knows ; sh:node ex:Person ] .

ex:ann a ex:Person ; ex:name "Ann" ; ex:knows ex:bob .
ex:bob a ex:Person ; ex:name "Bob" ; ex:knows ex:ann .
```

Ann and Bob both conform. Without Bob's name both fail: Bob for the name, and Ann because she
knows him. Chains, lists and cycles are followed to their end, whatever their length, and the
answer doesn't depend on the order of the data or the shapes.

A shape may also refer to itself through a negation: `sh:not`, `sh:xone`,
`sh:qualifiedMaxCount`, or the siblings of `sh:qualifiedValueShapesDisjoint`. Then the data may
leave it open whether a node conforms, as with "a node that doesn't conform to this shape". Such
a node conforms: a violation is only reported when there is no doubt. Other validators may
decide otherwise.

### Compared with other validators

The results are compared with Apache Jena's on hundreds of random and hand-written shapes and data
([how](../crates/tripletrail/tests/shacl_jena/README.md)), and the ways to validate with each other:
the command line, the server, and a dataset that
[refuses writes](server.md#refusing-writes-that-break-the-shapes). They are the same but for these:

- [Shapes that refer to themselves](#shapes-that-refer-to-themselves): Jena stops when it comes back
  to a shape, and can miss a fault further on.
- `sh:closed` on a property shape judges the values of its path, as the specification has it. Jena
  judges the focus node.
- `sh:minLength` and `sh:maxLength` count characters. Jena counts some, such as emoji, as two.
- `sh:pattern` follows XPath: `$` is the very end of the text, `\d` is a digit of any script, and
  the flag `q` takes the pattern as plain text.
- Value ranges: `NaN` is in no range, a number with spaces around it is not a number, and a time
  without a time zone has no order with an equal one that has one. Durations of different kinds are
  compared when their order is certain: a day is less than a year.
- `sh:lessThanOrEquals` on two values that have no order, such as two IRIs, is a result also when
  they are the same.

### The report of a refused write

A server dataset can [refuse the writes that break its
shapes](server.md#refusing-writes-that-break-the-shapes). The report it answers has the
violations the write would have added. `ttsh:judgedNode` on a result is the node that the shape
was judged for, when that is not the result's `sh:focusNode`: a shape of a station that looks at
its location gives a result on the location, and the station is the judged node. A node that the
caller may not read is left out.

### Run summary and cell index

With `--stats`, the report also sums up the run, counted while the results are found rather
than read back from the report afterwards. On the report node, `ttsh:results` gives the number
of results (those in `sh:detail`s, which explain their parent, are not counted) and
`ttsh:failingFocusNodes` the distinct focus nodes with a result. Then comes one `ttsh:cell` per
rule, severity and constraint component that has results, the most results first. Each cell has
`ttsh:shapeIri`, `ttsh:severity`, `ttsh:component`, `ttsh:results`, `ttsh:failingFocusNodes`,
and `ttsh:sample` linking to its first three results in the report:

```turtle
[] a sh:ValidationReport ;
  ttsh:results 1 ; ttsh:failingFocusNodes 1 ;
  ttsh:cell <urn:tripletrail:cell:...:0> .
<urn:tripletrail:cell:...:0> ttsh:shapeIri ex:SectionShape-1928b564a0725f04 ;
  ttsh:severity sh:Warning ; ttsh:component sh:MaxInclusiveConstraintComponent ;
  ttsh:results 1 ; ttsh:failingFocusNodes 1 ; ttsh:sample _:result1 .
```

The cell properties are TripleTrail's own (`ttsh:severity`, not `sh:resultSeverity`), so a
query that counts `sh:resultSeverity` still counts results only. Each result costs a hash of
its cell and one of its focus node; each distinct focus node takes 8 bytes for the run and 8
for each cell it is in. With the ERA shapes on the SHACL benchmark's data, `--stats` with the
summary took 1.4% longer than without it on Germany (894,300 results: 308 against 304 s, the
mean of two runs each) and the same within noise on Norway (31,783 results, 16.6 against
16.5 s).

In Python, `report.summary` (with `statistics=True`) is a dict with `results`,
`failing_focus_nodes`, `by_severity` (severity IRI to results) and `cells` (each with
`shape_iri`, `severity`, `component`, `results`, `failing_focus_nodes`, and `samples`: dicts
with `focus_node`, `value` and `key`). The server's JSON answer has the same as `summary`
(`failingFocusNodes`, `bySeverity`, `shapeIri`, `focusNode`). In Rust, feed each result to
`Cells::add` and call `Cells::finish` for the `Summary`, or use `ReportWriter::with_cells`.

### Finding keys

To compare two runs, or the same data under two sets of shapes, each result has a finding key
(`ValidationResult::key` in Rust): a 128-bit FNV-1a hash of its focus node, path, value, source
shape (by its `ttsh:shapeIri`), constraint component and severity, written out (terms in
N-Triples, the path in SPARQL syntax, each followed by the byte `0xff`). FNV-1a is fixed by its
definition, so a key stored today matches the same result in a later run of a later build.
That holds for focus nodes and values that are IRIs or literals. A blank node is hashed by its
label: in the same store it keeps its label and its key, but data loaded again (or into another
store) gives its blank nodes new labels, so results on them get new keys.
Messages and `sh:detail`s are not part of it. The same result found twice (two parents of one
focus node) has one key. A comparison holds about 40 bytes per distinct result, and at most
`FINDING_KEYS_HELD` (4 million, about 160 MB) of them; past that it gives counts by shape only.
Proposal validation (`validation` on a shapes pull request, see [the server](server.md)) tells
new results from old ones by this key. Each result in Python's `report.results` and in the
server's JSON results has it as `key` (32 hexadecimal digits), next to `shape_iri`
(`shapeIri`).

## SHACL-AF rules

SHACL-AF rules (`sh:SPARQLRule` with `$this` pre-bound, `sh:TripleRule` with node
expressions, `sh:condition`, SPARQL targets) also run on their own:
`engine.infer(&shapes_graph, data_graph, into, max_passes)` runs them and returns the
inferred triples that are not in the data, written to the graph `into` if given. Rules are
stratified by the predicates they write and read: each runs after the rules that feed it
(otherwise in `sh:order`), a rule that no rule of its group feeds runs once, and a group of
rules that feed each other runs pass after pass until one infers nothing new, rerunning only
the rules whose inputs changed.

Only triples that are not already in the data are inferred. For an export built from what the
rules construct, `--all-constructed` (`InferOptions::include_existing` with
`engine.infer_with`, `include_existing=True` in Python) returns every triple the rules
construct, once, as TopBraid's `shaclinfer` does.

```sh
tripletrail infer --data kg.ttl --shapes rules.ttl --output inferred.nt          # in memory
tripletrail infer --location /data/tripletrail --dataset kg --shapes-graph https://example.com/rules \
  --into https://example.com/inferred
```

From Python: `Engine.infer(shapes_graph, *, data_graph=None, into=None, max_iterations=64,
include_existing=False, ordered=False)` returns the triples, or their number when written to
`into`.

## User-defined functions

SHACL-AF `sh:SPARQLFunction`s declare functions as data (#235). A shapes graph may hold
them; its constraints and rules can then call them by their IRIs, as can any query or update
on an engine or server given them:

```turtle
ex:kmToM a sh:SPARQLFunction ;
    sh:parameter [ sh:path ex:km ; sh:datatype xsd:decimal ] ;
    sh:returnType xsd:decimal ;
    sh:select "SELECT ($km * 1000 AS ?m) WHERE {}" .

ex:labelOf a sh:SPARQLFunction ;
    sh:prefixes ex:prefixes ;
    sh:parameter [ sh:path ex:node ] ;
    sh:select "SELECT ?l WHERE { $node rdfs:label ?l }" .
```

```sparql
SELECT ?s (ex:kmToM(?km) AS ?m) (ex:labelOf(?s) AS ?label) WHERE { ?s ex:km ?km }
```

- A parameter's variable is the local name of its `sh:path`. Arguments are given in
  `sh:order` (else in the order of the local names). Optional parameters (`sh:optional
  true`) come last and may be left out.
- A call runs the `sh:select` body with the parameters pre-bound to the arguments, as SHACL
  pre-binds `$this`, and gives the first row's value of the first selected variable (unbound
  when there is no row). An `sh:ask` body gives `true` or `false`. A call with too few or too
  many arguments is unbound. `sh:returnType` is not checked.
- The body reads the store's default graph (all graphs with a union default graph), not the
  calling query's `FROM`, and sees every committed write.
- A body that is one expression using only the parameters, `SELECT (expr AS ?r) WHERE {}`, is
  inlined into the calling query: the call costs what the expression costs. An inlined call
  sees an unbound argument as unbound (`BOUND($x)` is false), where a call that runs its
  body gets no value. Queries are inlined; updates run the body.
- Functions may call one another but not themselves, directly or through others: such a
  shapes graph is refused, as is a function without an IRI or without a body.
- A caller with access to only some graphs or rows (graph grants, row rules) can call only
  inlined functions: a body that reads the data would read all of it, so such a call is
  refused with 403, as `SERVICE` is.
- A body stops with its query (a timeout, say), and the query then fails with the timeout
  rather than giving an unbound value.

`tripletrail validate` and `tripletrail infer` load the functions of the shapes they are given.
`tripletrail serve --functions functions.ttl` (`TRIPLETRAIL_FUNCTIONS`, comma-separated) lets the
queries and updates of every dataset call the functions of those files. In Python,
`engine.with_functions(turtle, "ttl")` (or `path=`) returns an engine on the same store that
can call them; in Rust, `Engine::with_functions_from(triples)`.

JavaScript or WASM bodies (Jena's `js:`, GraphDB's `jsfn:`) are not supported.

## RDFS entailment

`engine.entail_rdfs(into)` makes the named graph `into` hold what the RDFS rules derive
from the other graphs, in one transaction, and returns how many triples it holds, and how
many came in and left. The rules are those of Jena's default RDFS reasoner:
- `rdfs:domain` and `rdfs:range` types (a literal object gets no type);
- `rdfs:subPropertyOf` (the triple is repeated with the super property) and its closure;
- `rdfs:subClassOf` types and its closure.

The axiomatic triples, `rdf:type rdfs:Resource` and the reflexive subclass and subproperty
triples are left out. The rules run to their fixpoint: derived triples are read by the rules
again, so schema written with RDFS itself works (the `rdfs.ttl` axioms such as
`rdf:type rdfs:range rdfs:Class`, or a subproperty of `rdfs:subClassOf`). Triples already in
the data are not repeated, and the graph `into` is not read as data. Run it again after the
data changes: triples no longer derived leave the graph. So does anything else in `into`:
give it a graph of its own (`tripletrail entail` prints how many triples left).

The inferred graph mixes what every graph implies. A caller allowed to read it sees
consequences of graphs it may not read (a type derived from a triple in a restricted graph,
say): with [access control](server.md#dataset-access-with-policies), grant the inferred graph only to callers who may read all
graphs. Callers under [row rules](enterprise.md#row-rules-and-entailment) that hide rows or
properties don't read it, whatever they are granted: they read the data as it is written. The
rules themselves go by the data and what is inferred from it.

On 5 million quads with a class tree of 1,000 classes it derives 14.5 million triples in 10 s
on 4 cores, most of it writing them; running it again with nothing changed takes 1.6 s.

**Kept up to date.** `engine.set_rdfs_entailment(Some(graph))` (or `tripletrail serve --rdfs kg`,
`--rdfs kg=GRAPH`) entails once, then every write brings the graph up to date in its own
commit, so a query never sees data without its entailment:
- added data derives from the added triples only;
- removed data goes by delete and rederive: what the removed triples led to is set aside, and
  what another triple still leads to comes back;
- a change of the schema (`rdfs:subClassOf`, `rdfs:subPropertyOf`, `rdfs:domain`,
  `rdfs:range`), a write into the inferred graph itself, and a load of more than 100,000
  triples entail again.

**What a write may lead to.** A write that leads to too much is refused, and leaves the data and
the inferred graph as they were (enterprise #295). This holds under RDFS and OWL 2 RL:
- At most 10 million triples may be inferred, plus 3 for each quad the dataset already holds
  (the inferred ones too) and 10 for each triple the write adds. Past that the server answers
  `422`.
- On a server, the entailment of a write of up to 100,000 triples may take as long as a query
  may (`--timeout`, or the dataset's timeout), and answers `503` after that. A shorter
  `?timeout=` doesn't shorten it. A larger load has the time it needs.
- A `PUT` that replaces data and a body of several files are written as one transaction, of any
  size, so a refusal leaves nothing half done. This holds more memory than a bulk load.
- Entailing the first time (`--rdfs`, `--owl-rl`, the admin API) has neither limit, and a replica
  takes what its leader took.

In Rust, such a write fails with `StoreError::EntailmentTooLarge` or
`StoreError::EntailmentStopped`; `store::entail::limit_writes` sets the time.

Moved to another graph, the old one is emptied. Stopped (`None`), the graph stays as it is,
as data that no longer follows writes.

**Reads during a write.** Writes to a dataset run one at a time, each with its entailment, on
half the cores (at least one; the split is fixed, also while no write runs); reads go on
meanwhile and answer from the last commit, with the entailment of that commit (#1036). The
server hands a write (an update, an RDF Patch, a Graph Store write, a REST API write) from its
`--threads` workers to write threads of its own, as many as the workers, where it waits in a
queue, so writes waiting for the one before them never hold every worker while reads queue. An entailment that changes 4,096 triples or more (the first one, a change
of the schema) is folded into the store at its commit rather than kept among the changes since
the last fold, which every read goes through. Users suite, small size (0.23 M triples), 1,000
users with 5 % writes, 4 cores with the load generator: point reads at p95 0.8 ms without
inference, 0.9 ms with RDFS (97 ms before) and 1.5 ms with OWL 2 RL (294 ms before).

On 1.5 million quads with 9.3 million entailed triples, an update of a few triples takes
about 1 ms more than without; inserting 10,000 triples 330 ms and deleting them 570 ms in all.

```sh
tripletrail entail --location /data/tripletrail --dataset kg --into urn:tripletrail:inferred
tripletrail entail --data ontology.ttl --data kg.ttl --output entailed.nt   # in memory
```

## OWL 2 RL

```sh
tripletrail entail --regime owl-rl --data ontology.ttl --data kg.ttl --output entailed.nt
tripletrail entail --regime owl-rl --location /data/tripletrail --dataset kg --into urn:tripletrail:inferred
```

`--regime owl-rl` (`engine.entail(into, Regime::OwlRl)`, or `reason: owl-rl` in a pipeline)
adds the OWL 2 RL rules to the RDFS rules: `owl:equivalentClass` and
`owl:equivalentProperty` (cax-eqc, prp-eqp, scm-eqc1, scm-eqp1), `owl:inverseOf` and
`owl:SymmetricProperty` (prp-inv, prp-symp), `owl:TransitiveProperty` (prp-trp), the value
restrictions `owl:hasValue`, `owl:someValuesFrom` and `owl:allValuesFrom` on an `owl:onProperty`
(cls-hv1/2, cls-svf1/2, cls-avf, scm-hv, scm-svf1/2, scm-avf1/2), `owl:intersectionOf` and
`owl:unionOf` (cls-int1/2, cls-uni, scm-int, scm-uni) and `owl:propertyChainAxiom` (prp-spo2).
`owl:sameAs` between resources (eq-sym, eq-trans, eq-rep-s/p/o; not eq-ref, as in Jena),
`owl:FunctionalProperty` and `owl:InverseFunctionalProperty` (prp-fp, prp-ifp, between
distinct resources as in Jena). Lists are read from the data. Inside the fixpoint the rules
read generalized triples (a property chain on a blank node gives a triple with a blank
predicate, which other rules read), but only RDF triples are written. Also: a maximum
(qualified) cardinality of 1 (cls-maxc2, cls-maxqc3/4), `owl:hasKey` (prp-key),
`owl:oneOf` (cls-oo), and classes or properties that are sub classes (properties) of each
other become equivalent (scm-eqc2, scm-eqp2). A class typed `owl:Class` is its own sub
class and equivalent, a sub class of `owl:Thing`, and `owl:Nothing` is a sub class of it
(scm-cls; owl:Thing and owl:Nothing count as classes when the data declares one), so its
members are typed `owl:Thing`; a property typed `owl:ObjectProperty` or
`owl:DatatypeProperty` is its own sub property and equivalent (scm-op, scm-dp). A property's
`rdfs:domain` and `rdfs:range` are written with those of its super properties and their
super classes (scm-dom1/2, scm-rng1/2), which Jena's RDFS rules leave out.

**Kept up to date.** `engine.set_entailment(Some(graph), Regime::OwlRl)` (or `tripletrail serve
--owl-rl kg`, `--owl-rl kg=GRAPH`, or `entailment=owl-rl` in the admin API) keeps the OWL 2 RL
entailment as `--rdfs` keeps the RDFS one:
- a write that only adds data is entailed from the added triples, round by round with the
  schema as it is;
- a removal, a write that adds schema (a schema property, a property typed symmetric,
  transitive, functional or inverse functional, a class or property declaration, a list
  cell), a write that adds `owl:sameAs` or leads to it (through a functional property or a
  key, say), a write about a resource in an `owl:sameAs` class, a write into the inferred
  graph and a load of more than 100,000 triples entail the whole dataset again.

OWL 2 RL has no delete and rederive here: on a large dataset, keep removals for batches.
Reads do not wait for such a removal: they answer from the commit before it (see Reads during
a write, above).
Entailing into the kept graph under the other regime is refused.

The W3C SPARQL 1.1 Entailment Regimes tests run in CI on the materialized entailment: 39 of
the 44 RDFS and OWL 2 RDF-Based tests pass; see [conformance](conformance.md) for the five
that differ (the reflexive RDFS rules rdfs6 and rdfs10 and eq-ref are left out, as in Jena,
and two need more than OWL 2 RL).

### Consistency

The OWL 2 RL rules that conclude `false` (cax-dw, cax-adc, cls-com, cls-nothing2,
cls-maxc1, cls-maxqc1/2, prp-irp, prp-asyp, prp-pdw, prp-adp, prp-npa1/2, eq-diff1-3) write
nothing. As with Jena's validity report, entailment goes on with inconsistent data, and the
contradictions are listed after it:

- `tripletrail entail --regime owl-rl` prints how many there are, and the first 20, to
  standard error, for example `cax-dw: <h1> <Station> <Track>` (the resource and the two
  disjoint classes it has).
- A pipeline `reason: owl-rl` step reports them as `results: {inconsistencies: N}`. With
  `fail_on_inconsistency: true` it fails on one, with the entailment written.
- `engine.inconsistencies(limit)` returns the count and the first `limit`.

The checks read all graphs as they are, so they see what entailment wrote (a type through a
sub class, an `owl:sameAs` from a functional property). A contradiction counts once, however
many forms owl:sameAs rewriting wrote of it, and a disjointness stated both ways is one.
Lists (`owl:members`, `owl:distinctMembers`) are read outside the entailment graph, as the
data wrote them.

The count stops at a million (`entail::CAP`): each contradiction is kept to count it once,
and one resource with every class of a list of 6,000 disjoint classes alone makes 18
million. Past the cap the CLI says "at least 1000000", the pipeline step reports
`inconsistencies_at_least: 1000000` in place of `inconsistencies`, and
`fail_on_inconsistency` still fails the step.

**Timeouts.** A pipeline `reason:` step with a `timeout` stops when it passes, also while the
derived triples are merged and noted for writing, and leaves the graph as it was. The write
that follows is not stopped: once begun it finishes (on 36 million derived triples, about
15 s), so a timeout that passes during it, or during the OWL 2 RL consistency checks after
it, fails the step with the entailment written, and the error says so.

## Tests and pipelines

Regression tests for shapes, rules and queries are folders of a workspace's `tests/`: an input,
a target and the expected output (see [Tests](server.md#tests)). `tripletrail test` runs them
in CI, and `--record` writes the expected output from what the target gives now:

```sh
tripletrail test my-workspace --junit results.xml   # exit status 1 when a test fails
```

A whole ETL (lift, load, updates, rules, a validation gate, export) is one `pipeline.yaml` (see
[Pipelines](server.md#pipelines)), run headless with a JSON report of each step:

```sh
tripletrail pipeline run pipeline.yaml --location /data/tripletrail --dataset kg -v date=2026-01-01 --report run.json
```
