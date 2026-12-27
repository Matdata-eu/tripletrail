# 6. Check and enrich data: validation and reasoning

Data from many sources has gaps and mistakes. In this chapter you check the sample network
against rules written in [SHACL](https://www.w3.org/TR/shacl/), derive new facts from it with
SHACL rules, and let TripleTrail add what an RDFS schema implies.

All three work on files from the command line, on a dataset on disk, in a
[pipeline](../server.md#pipelines) and in the [Workbench](../server.md#workbench).

## Validate with SHACL shapes

A shape says what data of a class must look like. Save this as `shapes.ttl`: every section has
exactly one station at each end and says whether it is electrified, and a speed above
250 km/h is worth a warning:

<!-- test: file shapes.ttl -->
```turtle
@prefix ex:  <https://example.org/rail#> .
@prefix sh:  <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

ex:SectionShape a sh:NodeShape ;
  sh:targetClass ex:Section ;
  sh:property [ sh:path ex:from ; sh:class ex:Station ; sh:minCount 1 ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:to ; sh:class ex:Station ; sh:minCount 1 ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:electrified ; sh:datatype xsd:boolean ; sh:minCount 1 ] ;
  sh:property [ sh:path ex:maxSpeed ; sh:datatype xsd:integer ; sh:maxInclusive 250 ;
                sh:severity sh:Warning ; sh:message "Above 250 km/h: check the speed" ] .
```

Validate the network against it:

<!-- test: run fails -->
```sh
tripletrail validate --data network.ttl --shapes shapes.ttl
```

The report is the W3C validation report, in Turtle. It has one result, the high-speed line:

<!-- test: output contains -->
```text
sh:focusNode <https://example.org/rail#S07> ;
sh:resultPath <https://example.org/rail#maxSpeed> ;
sh:value 300 ;
sh:resultSeverity sh:Warning ;
sh:resultMessage "Above 250 km/h: check the speed" .
sh:conforms false .
does not conform in
```

Data in several files goes after one `--data`, and so do shapes after `--shapes`; the files are
read as one set. A new line can name a station that only the network's file has:

<!-- test: file new-line.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .

ex:S99 a ex:Section ; ex:from ex:MEC ; ex:to ex:BXS ; ex:electrified true ; ex:maxSpeed 320 .
```

<!-- test: run fails -->
```sh
tripletrail validate --data network.ttl new-line.ttl --shapes shapes.ttl
```

<!-- test: output contains -->
```text
sh:focusNode <https://example.org/rail#S07> ;
sh:focusNode <https://example.org/rail#S99> ;
sh:resultPath <https://example.org/rail#maxSpeed> ;
sh:conforms false .
```

`tripletrail validate` exits with status 1 when the data does not conform (a warning counts), so
a script or CI job can stop on it. `--report report.ttl` writes the report to a file.

Data also conforms when nothing was checked. The command warns of that, for example when a data
file is given as the shapes:

<!-- test: run -->
```sh
tripletrail validate --data network.ttl --shapes network.ttl
```

<!-- test: output contains -->
```text
warning: network.ttl: no shapes found, so nothing was checked
```

It also names the shapes that matched no data, such as one for a class that was renamed.

`--stats` adds, for each shape, how many nodes it checked, how many distinct focus nodes it
had and how many of those have a result, so `ttsh:failingFocusNodes` divided by
`ttsh:distinctFocusNodes` is the share of the network that fails the shape. Here 1 of the 12
sections is too fast:

<!-- test: run fails -->
```sh
tripletrail validate --data network.ttl --shapes shapes.ttl --stats
```

<!-- test: output contains -->
```text
ttsh:distinctFocusNodes 12 ;
ttsh:failingFocusNodes 1 .
```

Each shape's statistics also name it with `ttsh:shapeIri`, the same in every run, so that you
can compare one run with the next. The property shapes above are written inline, as blank
nodes, so TripleTrail names each from its node shape and a hash of what it says. The speed
rule is:

<!-- test: run fails -->
```sh
tripletrail validate --data network.ttl --shapes shapes.ttl --stats
```

<!-- test: output contains -->
```text
ttsh:shapeIri <https://example.org/rail#SectionShape-1928b564a0725f04> ;
```

The name changes only when that property shape changes.

A shape that a target selects, as `ex:SectionShape` here, also gets the milliseconds it took,
its property shapes included, so that on a large graph you can sort the shapes by time and
start with the slowest:

<!-- test: run fails -->
```sh
tripletrail validate --data network.ttl --shapes shapes.ttl --stats
```

<!-- test: output contains -->
```text
ttsh:validationMilliseconds
```

The report also sums the run up: how many results and failing focus nodes it has in all, and one
`ttsh:cell` for each rule, severity and constraint component with results, which links to its
first results as `ttsh:sample`. Here there is one cell, the speed warning:

<!-- test: run fails -->
```sh
tripletrail validate --data network.ttl --shapes shapes.ttl --stats
```

<!-- test: output contains -->
```text
ttsh:severity sh:Warning ;
ttsh:component sh:MaxInclusiveConstraintComponent ;
ttsh:results 1 ;
```

To validate a dataset on disk instead of files, give its location and the named graph that
holds the shapes: `tripletrail validate --location db --dataset rail --shapes-graph
https://example.org/graph/shapes`. When the dataset does not have that graph, the command stops
with an error that names it. A running server validates too:
`/$/datasets/rail/validate?shapes=<graph>` answers the results as JSON, or a `404` that names the
graph when the dataset does not have it.

### One of several datatypes, kinds or classes

`sh:datatype`, `sh:nodeKind` and `sh:class` also take a list, as SHACL 1.2 allows: a value then
needs only one of them. Save this as `names.ttl`, shapes and data in one file: a station's name
is a plain or a language-tagged string, and it is run by a company or an agency:

<!-- test: file names.ttl -->
```turtle
@prefix ex:  <https://example.org/rail#> .
@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
@prefix sh:  <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

ex:StationShape a sh:NodeShape ;
  sh:targetClass ex:Station ;
  sh:property [ sh:path ex:name ; sh:datatype ( xsd:string rdf:langString ) ] ;
  sh:property [ sh:path ex:operator ; sh:class ( ex:Company ex:Agency ) ] .

ex:Brussels a ex:Station ; ex:name "Bruxelles-Midi"@fr, "Brussel-Zuid"@nl ;
  ex:operator ex:NMBS .
ex:Antwerp a ex:Station ; ex:name 42 ; ex:operator ex:Infrabel .
ex:NMBS a ex:Company .
ex:Infrabel a ex:Agency .
```

<!-- test: run fails -->
```sh
tripletrail validate --data names.ttl --shapes names.ttl
```

Both operators pass, one as a company and one as an agency, and the only result is the name
that is a number:

<!-- test: output contains -->
```text
sh:focusNode <https://example.org/rail#Antwerp> ;
sh:resultPath <https://example.org/rail#name> ;
sh:value 42 ;
sh:sourceConstraintComponent sh:DatatypeConstraintComponent ;
```

### Why a nested shape fails

A shape can hand a value to another shape with `sh:node` (or to several with `sh:and`, `sh:or`
and `sh:xone`). The result then says that the value fails the other shape, and its
`sh:detail`s say why. Save this as `nested.ttl`: a station's location must be a point with a
latitude and a longitude:

<!-- test: file nested.ttl -->
```turtle
@prefix ex:  <https://example.org/rail#> .
@prefix sh:  <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

ex:StationShape a sh:NodeShape ;
  sh:targetClass ex:Station ;
  sh:property [ sh:path ex:location ; sh:node ex:PointShape ] .

ex:PointShape a sh:NodeShape ;
  sh:property [ sh:path ex:lat ; sh:datatype xsd:decimal ; sh:minCount 1 ] ;
  sh:property [ sh:path ex:long ; sh:datatype xsd:decimal ; sh:minCount 1 ] .
```

and this as `stations.ttl`, a station whose point has its latitude as text and no longitude:

<!-- test: file stations.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .

ex:Gent a ex:Station ; ex:location ex:GentPoint .
ex:GentPoint ex:lat "51.03" .
```

<!-- test: run fails -->
```sh
tripletrail validate --data stations.ttl --shapes nested.ttl
```

The report has one result for the station, with a detail for each thing wrong with the point:

<!-- test: output contains -->
```text
sh:focusNode <https://example.org/rail#Gent> ;
sh:sourceConstraintComponent sh:NodeConstraintComponent ;
sh:focusNode <https://example.org/rail#GentPoint> ;
sh:value "51.03" ;
sh:sourceConstraintComponent sh:DatatypeConstraintComponent ;
sh:sourceConstraintComponent sh:MinCountConstraintComponent ;
does not conform in
```

Details nest as deep as the shapes do. They are not counted as results of their own, and a
focus node's results have about 1,000 details at most.

### Check lists

An RDF list keeps its members in order, as the stops of a route. SHACL 1.2's list constraints
check them: `sh:minListLength` and `sh:maxListLength` count the members, `sh:uniqueMembers true`
forbids repeats, and `sh:memberShape` checks every member against a shape. Save as
`route-shapes.ttl`:

<!-- test: file route-shapes.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .

ex:RouteShape a sh:NodeShape ;
  sh:targetClass ex:Route ;
  sh:property [
    sh:path ex:stops ;
    sh:minCount 1 ;
    sh:minListLength 2 ;
    sh:uniqueMembers true ;
    sh:memberShape [ sh:nodeKind sh:IRI ] ] .
```

and this as `routes.ttl`: one good route, one that stops at Gent twice, and one with a single
stop written as text:

<!-- test: file routes.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .

ex:R1 a ex:Route ; ex:stops ( ex:Gent ex:Brugge ex:Oostende ) .
ex:R2 a ex:Route ; ex:stops ( ex:Gent ex:Brugge ex:Gent ) .
ex:R3 a ex:Route ; ex:stops ( "Gent" ) .
```

<!-- test: run fails -->
```sh
tripletrail validate --data routes.ttl --shapes route-shapes.ttl
```

<!-- test: output contains -->
```text
sh:focusNode <https://example.org/rail#R2> ;
sh:sourceConstraintComponent sh:UniqueMembersConstraintComponent ;
sh:focusNode <https://example.org/rail#R3> ;
sh:sourceConstraintComponent sh:MinListLengthConstraintComponent ;
sh:sourceConstraintComponent sh:MemberShapeConstraintComponent ;
does not conform in
```

The result's `sh:value` is the list itself. A value that is not a well-formed list (a node
without `rdf:first` or `rdf:rest`, with two of either, or a list that loops) fails every list
constraint, whatever its bounds.

### Compare values with another path

`sh:equals`, `sh:disjoint`, `sh:lessThan` and `sh:lessThanOrEquals` compare a property's values
with the values of another path from the same focus node, and SHACL 1.2's `sh:subsetOf` checks
that each value is also one of them. The other path can be a property or, as in SHACL 1.2, any
path. Save as `train-shapes.ttl`: a train calls only at stations of its line:

<!-- test: file train-shapes.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .

ex:TrainShape a sh:NodeShape ;
  sh:targetClass ex:Train ;
  sh:property [
    sh:path ex:callsAt ;
    sh:subsetOf ( ex:line ex:station ) ] .
```

and this as `trains.ttl`, with one train that calls at a station off its line:

<!-- test: file trains.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .

ex:L50 ex:station ex:Gent , ex:Brugge , ex:Oostende .
ex:IC1 a ex:Train ; ex:line ex:L50 ; ex:callsAt ex:Gent , ex:Brugge .
ex:IC2 a ex:Train ; ex:line ex:L50 ; ex:callsAt ex:Gent , ex:Kortrijk .
```

<!-- test: run fails -->
```sh
tripletrail validate --data trains.ttl --shapes train-shapes.ttl
```

<!-- test: output contains -->
```text
sh:focusNode <https://example.org/rail#IC2> ;
sh:sourceConstraintComponent sh:SubsetOfConstraintComponent ;
sh:value <https://example.org/rail#Kortrijk> ;
does not conform in
```

Each value that is not on the other path is one result. `sh:subsetOf` on a node shape checks
the focus node itself.

### Unique keys, root classes and single lines

SHACL 1.2 adds a few constraints that need a query or a SPARQL constraint in SHACL 1.0.
`sh:uniqueValuesFor` makes one property, or a combination of them, a key among the shape's
targets; `sh:singleLine true` forbids line breaks in a name; `sh:rootClass` keeps a value
within a class hierarchy; and `sh:someValue` asks for at least one value of a kind. Save as
`station-shapes.ttl`:

<!-- test: file station-shapes.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .

ex:StationShape a sh:NodeShape ;
  sh:targetClass ex:Station ;
  sh:uniqueValuesFor ex:code ;
  sh:property [ sh:path ex:name ; sh:singleLine true ] ;
  sh:property [ sh:path ex:kind ; sh:rootClass ex:StationKind ] ;
  sh:property [ sh:path ex:platform ; sh:someValue [ sh:class ex:AccessiblePlatform ] ] .
```

and this as `stations-1-2.ttl`, where Gent and Brugge share a code, Brugge's name has a line
break, its kind is not a kind of station, and Oostende has no accessible platform:

<!-- test: file stations-1-2.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

ex:Junction rdfs:subClassOf ex:StationKind .
ex:Gent a ex:Station ; ex:code "FGSP" ; ex:name "Gent-Sint-Pieters" ; ex:kind ex:Junction ;
  ex:platform ex:G1 .
ex:G1 a ex:AccessiblePlatform .
ex:Brugge a ex:Station ; ex:code "FGSP" ; ex:name "Brugge\nstation" ; ex:kind ex:Track ;
  ex:platform ex:B1 .
ex:B1 a ex:AccessiblePlatform .
ex:Oostende a ex:Station ; ex:code "FOST" ; ex:name "Oostende" ; ex:kind ex:StationKind ;
  ex:platform ex:O1 .
```

<!-- test: run fails -->
```sh
tripletrail validate --data stations-1-2.ttl --shapes station-shapes.ttl
```

<!-- test: output contains -->
```text
sh:sourceConstraintComponent sh:UniqueValuesForConstraintComponent ;
sh:sourceConstraintComponent sh:SingleLineConstraintComponent ;
sh:value <https://example.org/rail#Track> ;
sh:sourceConstraintComponent sh:RootClassConstraintComponent ;
sh:focusNode <https://example.org/rail#Oostende> ;
sh:sourceConstraintComponent sh:SomeValueConstraintComponent ;
does not conform in
```

`sh:uniqueValuesFor` gives a result for both Gent and Brugge, without `sh:value`. A node
without the key's values is not compared, so add `sh:minCount 1` on the key's property when
every station needs a code.

### Check statements about statements

RDF 1.2 lets data say where a statement comes from by naming a reifier of it. Turtle's
annotation syntax writes that after the statement: `{| ex:source ex:Timetable2026 |}`.
`sh:reifierShape` checks those reifiers, and `sh:reificationRequired true` asks for at least
one. Save as `speed-shapes.ttl`, which asks every line speed to name its source:

<!-- test: file speed-shapes.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .

ex:SpeedShape a sh:NodeShape ;
  sh:targetSubjectsOf ex:maxSpeed ;
  sh:property [
    sh:path ex:maxSpeed ;
    sh:reificationRequired true ;
    sh:reifierShape [ sh:property [ sh:path ex:source ; sh:minCount 1 ] ] ] .
```

and this as `speeds.ttl`, where the second section's speed has no source:

<!-- test: file speeds.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .

ex:S40 ex:maxSpeed 120 {| ex:source ex:Timetable2026 |} .
ex:S41 ex:maxSpeed 160 .
```

<!-- test: run fails -->
```sh
tripletrail validate --data speeds.ttl --shapes speed-shapes.ttl
```

<!-- test: output contains -->
```text
sh:focusNode <https://example.org/rail#S41> ;
sh:sourceConstraintComponent sh:ReifierShapeConstraintComponent ;
```

A reifier that exists but lacks a source is a result too, with the reifier's own result as a
detail. `sh:nodeKind sh:TripleTerm` checks that a value is a triple term, as the object of
`rdf:reifies` should be.


### Shapes as classes, closed by type, and targets by condition

SHACL 1.2 also lets a class be its own shape, and close a node over the properties its types
declare. A `sh:ShapeClass` is a class and a node shape at once, so its instances are checked
against it. With `sh:closed sh:ByTypes`, a node may only use `rdf:type` and the properties
declared for its types, their superclasses and the shapes that target them. `sh:targetWhere`
picks the focus nodes by a shape instead of a class: here, the stations that have a platform.
Save as `typed-shapes.ttl`:

<!-- test: file typed-shapes.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .

ex:Stop a sh:ShapeClass ;
  sh:property [ sh:path ex:name ; sh:minCount 1 ] ;
  sh:closed sh:ByTypes .
ex:Station a sh:ShapeClass ;
  rdfs:subClassOf ex:Stop ;
  sh:property [ sh:path ex:platform ] ;
  sh:closed sh:ByTypes .

ex:PlatformsNumbered a sh:NodeShape ;
  sh:targetWhere [ sh:class ex:Station ;
                   sh:property [ sh:path ex:platform ; sh:minCount 1 ] ] ;
  sh:property [ sh:path ex:platform ; sh:datatype <http://www.w3.org/2001/XMLSchema#integer> ] .
```

and this as `stops.ttl`, where a halt (a stop, not a station) has a platform, a station has
no name, and another station's platform is not a number. Which nodes are instances of a class
is read from the data, so the data says that a station is a stop:

<!-- test: file stops.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

ex:Station rdfs:subClassOf ex:Stop .
ex:Hansbeke a ex:Stop ; ex:name "Hansbeke" ; ex:platform 1 .
ex:Aalter a ex:Station ; ex:platform 1 , 2 .
ex:Brugge a ex:Station ; ex:name "Brugge" ; ex:platform "A" .
```

<!-- test: run fails -->
```sh
tripletrail validate --data stops.ttl --shapes typed-shapes.ttl
```

<!-- test: output contains -->
```text
sh:focusNode <https://example.org/rail#Hansbeke> ;
sh:sourceConstraintComponent sh:ClosedConstraintComponent ;
sh:focusNode <https://example.org/rail#Aalter> ;
sh:sourceConstraintComponent sh:MinCountConstraintComponent ;
sh:value "A" ;
does not conform in
```

Hansbeke may not have a platform, because only `ex:Station` declares it. Aalter is a stop
through `rdfs:subClassOf`, so it needs a name, and it may use `ex:name` because `ex:Stop`, the
superclass, declares it. Brugge is a target of `ex:PlatformsNumbered`
because it has a platform. A node in the data can also name the shape it should conform to
with `sh:shape`.

### A severity for one constraint

A shape's `sh:severity` holds for all its constraints. To make one of them a warning, annotate
its triple, and to switch one off, annotate it with `sh:deactivated true`. Save as
`platform-shapes.ttl`: a platform's length must be a whole number, but a decimal is only a
warning, and the check on its name is off for now:

<!-- test: file platform-shapes.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

ex:PlatformShape a sh:NodeShape ;
  sh:targetClass ex:Platform ;
  sh:property [ sh:path ex:length ; sh:minCount 1 ;
                sh:datatype xsd:integer {| sh:severity sh:Warning |} ] ;
  sh:property ex:NameShape {| sh:deactivated true |} .

ex:NameShape sh:path ex:name ; sh:minCount 1 .
```

and this as `platforms.ttl`:

<!-- test: file platforms.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .

ex:P1 a ex:Platform ; ex:length 220.5 .
ex:P2 a ex:Platform .
```

<!-- test: run fails -->
```sh
tripletrail validate --data platforms.ttl --shapes platform-shapes.ttl
```

<!-- test: output contains -->
```text
sh:resultSeverity sh:Warning .
sh:sourceConstraintComponent sh:MinCountConstraintComponent ;
sh:resultSeverity sh:Violation .
does not conform in
```

P1's decimal length is a warning, P2's missing length a violation, and neither platform's
missing name is reported. A result of severity `sh:Debug` or `sh:Trace` is reported too, but
leaves the data conforming.


### Values the shapes graph supplies

A property shape can give values that the data leaves out. `sh:defaultValue` stands in when a
node has no value at all, and `sh:values` adds a value to every node, next to the ones in the
data. Save as `speed-shapes.ttl`: a line without a speed limit counts as 160 km/h, which is
above what the shape allows, and every line also has the speed of the network's oldest
signalling, which must be a number:

<!-- test: file speed-shapes.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .

ex:LineShape a sh:NodeShape ;
  sh:targetClass ex:Line ;
  sh:property [ sh:path ex:maxSpeed ; sh:defaultValue 160 ; sh:maxInclusive 140 ] ;
  sh:property [ sh:path ex:signalSpeed ; sh:values 40 ; sh:datatype <http://www.w3.org/2001/XMLSchema#integer> ] .
```

and this as `lines.ttl`:

<!-- test: file lines.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .

ex:L50 a ex:Line ; ex:maxSpeed 120 ; ex:signalSpeed 90 .
ex:L36 a ex:Line ; ex:signalSpeed "fast" .
```

<!-- test: run fails -->
```sh
tripletrail validate --data lines.ttl --shapes speed-shapes.ttl
```

<!-- test: output contains -->
```text
sh:value 160 ;
sh:value "fast" ;
does not conform in
```

L36 has no speed limit, so its value node is the default 160, which is too high; its signal
speed "fast" is not a number. L50 conforms: its own speed limit replaces the default, and the
added signal speed 40 is a number like its 90.

### Rules in SPARQL, with messages that name the problem

When a rule is easier to write as a query, a `sh:sparql` constraint runs a `SELECT` for each
focus node, with `$this` bound to it; each row it returns is a result. Its `sh:message` can
name what the row found: `{$this}` and `{?var}` are filled in from the row. Save as
`loops.ttl`: a section must not lead back to itself:

<!-- test: file loops.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .

ex:NoLoops a sh:NodeShape ;
  sh:targetSubjectsOf ex:next ;
  sh:sparql [
    sh:message "{$this} ({?name}) leads back to itself" ;
    sh:select """
      SELECT $this ?name WHERE {
        $this <https://example.org/rail#next> $this .
        OPTIONAL { $this <https://example.org/rail#name> ?name }
      }""" ] .
```

and this as `links.ttl`, with one section that does:

<!-- test: file links.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .

ex:S20 ex:name "Gent - Brugge" ; ex:next ex:S20 .
ex:S21 ex:name "Brugge - Oostende" ; ex:next ex:S22 .
```

<!-- test: run fails -->
```sh
tripletrail validate --data links.ttl --shapes loops.ttl
```

<!-- test: output contains -->
```text
sh:resultMessage "https://example.org/rail#S20 (Gent - Brugge) leads back to itself" .
```

A variable the row leaves unbound stays as written. The parameters of a constraint component
you declare yourself fill in the same way, as `{$min}` for its `ex:min` parameter. Rows that
would make the same result (the same focus node, value, path and message), as a query that
joins through several paths returns, give it once.

### Periods that cannot be read

A validity written with OWL-Time can be wrong in ways no datatype check sees: an end before
its beginning, or one instant written twice (as a date and as a date-time) with values that do
not agree. Such a period has no value for `tt:hasPeriod`, so the entity silently drops out of
every "valid at" query. `tts:orderedPeriod true` on a property shape finds them. Save as
`validity-shapes.ttl`:

<!-- test: file validity-shapes.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .

ex:ValidityShape a sh:NodeShape ;
  sh:targetSubjectsOf ex:validity ;
  sh:property [ sh:path ex:validity ; tts:orderedPeriod true ] .
```

and this as `validities.ttl`, where one section ends before it begins and another's start is
written as two different days:

<!-- test: file validities.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix time: <http://www.w3.org/2006/time#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

ex:S30 ex:validity [
  time:hasBeginning [ time:inXSDDate "2024-01-01"^^xsd:date ] ;
  time:hasEnd [ time:inXSDDate "2030-12-31"^^xsd:date ] ] .
ex:S31 ex:validity [
  time:hasBeginning [ time:inXSDDate "2026-01-01"^^xsd:date ] ;
  time:hasEnd [ time:inXSDDate "2025-12-31"^^xsd:date ] ] .
ex:S32 ex:validity [
  time:hasBeginning [ time:inXSDDate "2024-03-02"^^xsd:date ;
                      time:inXSDDateTimeStamp "2024-03-01T00:00:00Z"^^xsd:dateTimeStamp ] ] .
```

<!-- test: run fails -->
```sh
tripletrail validate --data validities.ttl --shapes validity-shapes.ttl
```

<!-- test: output contains -->
```text
sh:resultMessage "The period begins at 2026-01-01T00:00:00Z, not before its end, which runs until 2026-01-01T00:00:00Z" .
sh:resultMessage "The writings 2024-03-02 and 2024-03-01T00:00:00Z of one instant have no instant in common" .
sh:sourceConstraintComponent <http://w3id.org/tripletrail/shapes#OrderedPeriodConstraintComponent> ;
```

A day as the end covers that whole day, so S31's end runs until the start of 2026-01-01. A beginning
on the same day as the end is fine; a date-time end is the end itself, so an interval from and
to the same instant is reported. The writings are compared as `time:inXSDDateTimeStamp`,
`inXSDDateTime`, `inXSDDate`, `inXSDgYearMonth` and `inXSDgYear`: a date and a date-time on
that day agree.

### Read vocabularies without checking them

Shapes often read more than the data: `sh:class` looks up the class of a value, and a SPARQL
constraint may read a code list. Loading that vocabulary with `--data` validates it too, and its
own resources then show up in the report. Give it with `--lookup` instead: it is read, but only
the `--data` files give focus nodes. Save this as `track-shapes.ttl`: a track's kind must be a
track kind, and labels must be in English, Dutch or French:

<!-- test: file track-shapes.ttl -->
```turtle
@prefix ex:   <https://example.org/rail#> .
@prefix sh:   <http://www.w3.org/ns/shacl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

ex:TrackShape a sh:NodeShape ;
  sh:targetClass ex:Track ;
  sh:property [ sh:path ex:kind ; sh:class ex:TrackKind ] .

ex:LabelShape a sh:NodeShape ;
  sh:targetSubjectsOf rdfs:label ;
  sh:property [ sh:path rdfs:label ; sh:languageIn ( "en" "nl" "fr" ) ] .
```

this as `tracks.ttl`, two tracks, one of an unknown kind:

<!-- test: file tracks.ttl -->
```turtle
@prefix ex:   <https://example.org/rail#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

ex:T1 a ex:Track ; rdfs:label "Spoor 1"@nl ; ex:kind ex:Main .
ex:T2 a ex:Track ; rdfs:label "Spoor 2"@nl ; ex:kind ex:Unknown .
```

and this as `kinds.ttl`, a vocabulary from elsewhere, labelled in German:

<!-- test: file kinds.ttl -->
```turtle
@prefix ex:   <https://example.org/rail#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

ex:Main a ex:TrackKind ; rdfs:label "Hauptgleis"@de .
```

With both as data, the report has two results: T2, and the vocabulary's German label. (The
`||` counts them when the data does not conform.)

<!-- test: run -->
```sh
tripletrail validate --data tracks.ttl --data kinds.ttl --shapes track-shapes.ttl --report all.ttl 2>/dev/null ||
  grep -c sh:focusNode all.ttl
```

<!-- test: output -->
```text
2
```

With the vocabulary as a lookup, T1 still finds the class of its kind there, and only T2 fails:

<!-- test: run fails -->
```sh
tripletrail validate --data tracks.ttl --lookup kinds.ttl --shapes track-shapes.ttl
```

<!-- test: output contains -->
```text
sh:focusNode <https://example.org/rail#T2> ;
does not conform in
```

It is the only result:

<!-- test: run -->
```sh
tripletrail validate --data tracks.ttl --lookup kinds.ttl --shapes track-shapes.ttl --report data.ttl 2>/dev/null ||
  grep -c sh:focusNode data.ttl
```

<!-- test: output -->
```text
1
```

On a dataset on disk, `--lookup-graph <graph>` (repeatable) reads named graphs the same way,
with `--data-graph` the graph to validate.

### Refuse writes that break the shapes

On a server, shapes report on the data and let every write pass. A dataset can also refuse the
writes that break them. Start a server with the network, on a folder where it can keep the
dataset's settings, and give the dataset the shapes of this chapter's start:

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --location server-data
```

<!-- test: run -->
```sh
curl -s -X PUT --data-binary @shapes.ttl \
  'http://localhost:7878/$/datasets/ds/shapes/files/network.ttl' > /dev/null
curl -s -X POST 'http://localhost:7878/$/datasets/ds/on-violation?onViolation=refuse'
```

<!-- test: output -->
```text
{"dataset":"ds","onViolation":"refuse","slowShapes":[]}
```

A section without its stations is now refused with status 422, and the answer says what it
lacks. `Accept: text/turtle` asks for a SHACL report; without it the answer is JSON:

<!-- test: run -->
```sh
curl -s -w '%{http_code}\n' -H 'Accept: text/turtle' \
  --data-urlencode 'update=PREFIX ex: <https://example.org/rail#>
    INSERT DATA { ex:S50 a ex:Section ; ex:electrified true }' \
  http://localhost:7878/ds/update
```

<!-- test: output contains -->
```text
sh:conforms false
https://example.org/rail#S50
https://example.org/rail#from
https://example.org/rail#to
422
```

A complete section is accepted. Its speed is only worth a warning, and warnings never refuse a
write:

<!-- test: update -->
```sparql
PREFIX ex: <https://example.org/rail#>
INSERT DATA { ex:S50 a ex:Section ; ex:from ex:MEC ; ex:to ex:BXS ; ex:electrified true ; ex:maxSpeed 320 }
```

The [REST API](10-maps-and-apis.md#the-rest-api) names the record, the key and the value. Here a
section loses one of its ends:

<!-- test: run -->
```sh
curl -s -X PATCH \
  http://localhost:7878/ds/api/v1/Section/https%3A%2F%2Fexample.org%2Frail%23S50 \
  -H 'Content-Type: application/json' -d '{"to": null}' \
  | grep -o '"key":"[^"]*"\|"focusNode":"[^"]*"\|"constraint":"[^"]*"\|"status":[0-9]*'
```

<!-- test: output -->
```text
"constraint":"sh:minCount"
"focusNode":"https://example.org/rail#S50"
"key":"to"
"status":422
```

Violations that the data already has don't stop you: only a write that adds one is refused. A
load of more than 100,000 triples can't be checked this way and gets a 413; the
[reference](../server.md#refusing-writes-that-break-the-shapes) says how to load it, and what a
caller sees who may not read all the data. `onViolation=flag` lets every write pass again.

In the web UI, open the dataset on the **Datasets** page and choose **Write checks**. When you pick
**Refuse it**, the page says how many violations the data has now, before you save. After that,
the Query page, an upload and the [Records page](10-maps-and-apis.md#edit-a-record) show a
refused write as a table or at the fields: the resource, the property, the value and what is
wrong with it. What you typed stays, so you can repair it and save again.

## Derive facts with SHACL rules

SHACL rules ([SHACL-AF](https://www.w3.org/TR/shacl-af/)) add triples. A SPARQL rule runs a
`CONSTRUCT` for each focus node of its shape, with `$this` bound to it. Save as `rules.ttl`:
each section makes the stations at its ends neighbours, and a section of at least 250 km/h is
a high-speed section:

<!-- test: file rules.ttl -->
```turtle
@prefix ex:  <https://example.org/rail#> .
@prefix sh:  <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

ex:prefixes sh:declare [ sh:prefix "ex" ; sh:namespace "https://example.org/rail#"^^xsd:anyURI ] .

ex:SectionRules a sh:NodeShape ;
  sh:targetClass ex:Section ;
  sh:rule [ a sh:SPARQLRule ; sh:prefixes ex:prefixes ; sh:construct """
      CONSTRUCT { ?a ex:neighbour ?b . ?b ex:neighbour ?a . }
      WHERE { $this ex:from ?a ; ex:to ?b . }""" ] ;
  sh:rule [ a sh:SPARQLRule ; sh:prefixes ex:prefixes ; sh:construct """
      CONSTRUCT { $this a ex:HighSpeedSection . }
      WHERE { $this ex:maxSpeed ?speed . FILTER(?speed >= 250) }""" ] .
```

Run them and write what they infer to a file:

<!-- test: run -->
```sh
tripletrail infer --data network.ttl --shapes rules.ttl --output inferred.nt
grep HighSpeedSection inferred.nt
```

<!-- test: output contains -->
```text
inferred 25 triples
<https://example.org/rail#S07> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <https://example.org/rail#HighSpeedSection> .
```

Rules run until they infer nothing new, so a rule can build on what another one inferred. Only
new triples are written; on a dataset on disk, `--into GRAPH` writes them to a named graph.
`tripletrail validate` runs the rules of the shapes file first, so constraints can check what
the rules derive.

## Let a schema do the work: RDFS

An RDFS schema says how classes and properties relate. Save it as `schema.ttl`: stations and
sections are network elements, a high-speed section is a section, and what `ex:from` and
`ex:to` point to is a station:

<!-- test: file schema.ttl -->
```turtle
@prefix ex:   <https://example.org/rail#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

ex:Station rdfs:subClassOf ex:NetworkElement .
ex:Section rdfs:subClassOf ex:NetworkElement .
ex:HighSpeedSection rdfs:subClassOf ex:Section .
ex:from rdfs:range ex:Station .
ex:to   rdfs:range ex:Station .
```

`tripletrail entail` writes what the schema implies for the data, here that every station and
section is also a network element:

<!-- test: run -->
```sh
tripletrail entail --data schema.ttl --data network.ttl --output entailed.nt
```

<!-- test: output contains -->
```text
entailed 23 triples
```

### Kept up to date on a server

A server can keep the entailment current as the data changes, as Fuseki's RDFS reasoner does.
`--rdfs ds` keeps it in the named graph `urn:tripletrail:inferred`, and
`--union-default-graph ds` lets queries read it together with the data:

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --load schema.ttl --rdfs ds --union-default-graph ds
```

<!-- test: query -->
```sparql
PREFIX ex: <https://example.org/rail#>
SELECT (COUNT(?element) AS ?elements) WHERE { ?element a ex:NetworkElement }
```

<!-- test: output -->
```text
elements
22
```

Add a high-speed section to a new station, and the types follow at once:

<!-- test: update -->
```sparql
PREFIX ex: <https://example.org/rail#>
INSERT DATA { ex:S13 a ex:HighSpeedSection ; ex:from ex:LV ; ex:to ex:BRU }
```

<!-- test: query -->
```sparql
PREFIX ex: <https://example.org/rail#>
SELECT ?type WHERE { ex:BRU a ?type }
ORDER BY ?type
```

<!-- test: output -->
```text
type
https://example.org/rail#NetworkElement
https://example.org/rail#Station
```

To ask for the nearest class only, write `sesame:directType`, as in RDF4J and GraphDB:

<!-- test: query -->
```sparql
PREFIX ex: <https://example.org/rail#>
PREFIX sesame: <http://www.openrdf.org/schema/sesame#>
SELECT ?type WHERE { ex:BRU sesame:directType ?type }
```

<!-- test: output -->
```text
type
https://example.org/rail#Station
```

`?child sesame:directSubClassOf ex:NetworkElement` gives the classes one level down, for a class
tree, and `sesame:directSubPropertyOf` does the same for properties. They also work on a
dataset without inference, where they follow the `rdfs:subClassOf` links as they are written.

`--owl-rl ds` does the same as `--rdfs ds` with the OWL 2 RL rules (equivalent classes, inverse and transitive
properties, `owl:sameAs` and more), and `tripletrail entail --regime owl-rl` runs them once.

A write that leads to more than some 10 million new triples, or whose reasoning takes longer than
`--timeout`, is refused and changes nothing. The
[reference](../validation-and-reasoning.md#rdfs-entailment) has the exact limits.

## Your own functions

A calculation you need in many queries can be written once, as data, and called by its name.
SHACL-AF's `sh:SPARQLFunction` declares one: its parameters, and a query that gives its value.
Save the travel time of chapter 5 as `functions.ttl`:

<!-- test: file functions.ttl -->
```turtle
@prefix ex:  <https://example.org/rail#> .
@prefix sh:  <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

ex:minutes a sh:SPARQLFunction ;
  sh:parameter [ sh:path ex:km ; sh:order 1 ] ,
               [ sh:path ex:speed ; sh:order 2 ] ;
  sh:returnType xsd:decimal ;
  sh:select "SELECT (60 * $km / $speed AS ?minutes) WHERE {}" .
```

`--functions` lets every query and update on the server call it:

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --functions functions.ttl
```

<!-- test: query -->
```sparql
PREFIX ex: <https://example.org/rail#>
SELECT ?section (ROUND(ex:minutes(?km, ?speed)) AS ?minutes) WHERE {
  ?section ex:from ex:LV ; ex:lengthKm ?km ; ex:maxSpeed ?speed .
}
ORDER BY ?section
```

<!-- test: output -->
```text
section,minutes
https://example.org/rail#S07,13.0
```

A parameter is named by the local name of its `sh:path` (`$km`, `$speed`). A body that is one
expression, like this one, costs no more than writing the expression in the query; a body
can also read the data, such as `SELECT ?name WHERE { $station rdfs:label ?name }`. Functions
in a shapes file can be called by its shapes and rules too, with `tripletrail validate` and
`tripletrail infer`.

## What you learnt

- `tripletrail validate` checks data against SHACL shapes and exits with status 1 when it does not
  conform.
- `tripletrail infer` runs SHACL rules until they infer nothing new.
- `tripletrail entail` and `serve --rdfs` (or `--owl-rl`) add what an RDFS or OWL schema implies,
  once or kept up to date.
- A `sh:sparql` constraint's `sh:message` names what each row found, with `{$this}` and
  `{?var}`.
- `sh:SPARQLFunction`s are functions you write as data; `serve --functions` makes them callable.

[Validation and reasoning](../validation-and-reasoning.md) has every option, the rest of
[user-defined functions](../validation-and-reasoning.md#user-defined-functions) and the OWL 2 RL
rules supported.

Next: [turn files into RDF](07-lifting.md).
