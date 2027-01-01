# 3. Load, change and keep data

The server of chapter 2 kept its data in memory. In this chapter you keep a dataset on disk,
add and change data while the server runs, organise it in named graphs, and get it back out.

## A dataset on disk

`--location` names a folder for datasets, and `--dataset` the dataset to serve from it. A big
file loads fastest before the server starts, with `tripletrail load`:

<!-- test: run -->
```sh
tripletrail load --location db --dataset rail network.ttl
```

Then serve it:

<!-- test: serve -->
```sh
tripletrail serve --location db --dataset rail
```

The dataset is now at `/rail/…` instead of `/ds/…`, and lives in `db/rail`. Stop the server
and start it again: the data is still there.

A dataset's name is part of its URL, so it takes letters, digits, `_`, `-` and `.` only, and
doesn't start with `.`. Any other name stops the command before it changes anything:

<!-- test: run fails -->
```sh
tripletrail load --location db --dataset rail/v1 network.ttl
```

<!-- test: output contains -->
```text
Error: --dataset: invalid dataset name "rail/v1"
```

<!-- test: query rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
SELECT (COUNT(?s) AS ?stations) WHERE { ?s a ex:Station }
```

<!-- test: output -->
```text
stations
10
```

`tripletrail load` must not run while a server has the dataset open. On a running server, upload
instead (below). A dataset that does not exist yet is created empty, so `tripletrail serve
--location db --dataset new` gives you an empty dataset to fill.

A load that cannot read a file stops with an error that names it, and leaves the dataset as it
was:

<!-- test: run fails -->
```sh
tripletrail load --location db --dataset stations missing.ttl
```

<!-- test: output contains -->
```text
Error: missing.ttl does not exist
```

The same goes for a JSON-LD file whose `@context` is a web address, as in most published JSON-LD.
TripleTrail makes no requests for a file it reads, so it does not fetch such a context:

<!-- test: file remote.jsonld -->
```json
{"@context": "https://schema.org/", "@id": "https://example.org/rail#S01", "name": "Brussels"}
```

<!-- test: run fails -->
```sh
tripletrail load --location db --dataset stations remote.jsonld
```

<!-- test: output contains -->
```text
Failed to load remote context https://schema.org/: TripleTrail does not fetch remote JSON-LD contexts.
```

Put the context itself in the file, in place of its address (`"@context": {"name":
"https://schema.org/name"}`), or convert the file to Turtle or N-Triples with a tool that fetches
contexts.

`tripletrail serve` says the same of an address it cannot listen on, such as a port another
program has: `Error: cannot listen on 127.0.0.1:7878: address already in use`.

A load that takes longer than a minute writes a line to standard error every minute, so that
you can follow it:

```text
loading planet.nt: reading, 1,204,331,870 triples, 223.4 of 932.0 GB read (24 %), 3600 s
```

The step is `reading` (parsing the file and adding its terms), `sorting` (building the indexes;
past `--memory-limit`, a sort on disk), `writing` (the dataset's files) or `entailing` (a kept
RDFS entailment). The triples are those read so far, duplicates included; they are counted as
each block of the file is taken in, so the count trails the bytes read a little. When the size
of the input is not known (a pipe), the line gives only the gigabytes read.

After a load of 10 seconds or more, or of any file with `--verbose`, it writes where the time
went: one line for each step, with the process's peak memory so far, and below each step its
parts, with the time a thread was busy with each. Load the same file into a second dataset to
see them:

<!-- test: run -->
```sh
tripletrail load --verbose --location db --dataset steps network.ttl
```

<!-- test: output contains -->
```text
load step read:
load step   read/parse:
load step sort:
load step write:
load step   write/spog.seg:
```

On a bigger file the lines look like this (50M triples, `--memory-limit 1G`, 4 cores; some
`write/` lines left out):

```text
loaded s50m.nt in 55.5 s
load step read: 31.1 s, peak RSS 4.0 GB
load step   read/look up: 10.7 s busy, peak RSS 4.0 GB
load step   read/add terms: 10.6 s busy, peak RSS 4.0 GB
load step   read/ids and sorted runs: 4.1 s busy, peak RSS 4.0 GB
load step   read/dictionary to disk: 1.0 s busy, peak RSS 4.0 GB
load step   read/input: 3.9 s busy, peak RSS 4.0 GB
load step   read/parse: 26.1 s busy, peak RSS 4.0 GB
load step sort: 14.6 s, peak RSS 5.4 GB
load step   sort/spog: 4.1 s busy, peak RSS 4.0 GB
load step   sort/posg: 9.0 s busy, peak RSS 5.4 GB
load step   sort/ospg: 9.2 s busy, peak RSS 5.4 GB
load step   sort/psog: 9.2 s busy, peak RSS 5.4 GB
load step write: 9.9 s, peak RSS 5.4 GB
load step   write/spog.seg: 0.4 s busy, peak RSS 5.4 GB
load step   write/dict.idx: 2.5 s busy, peak RSS 5.4 GB
load step   write/dict.bin: 9.1 s busy, peak RSS 5.4 GB
```

The other commands that load files on the way to their own work, such as `serve --load` and
`validate --data`, write these lines too for a file that took 10 seconds or more.

The parts of a step run side by side (parsing on every core while one thread adds the terms
to the dictionary, the files of the checkpoint each on its own thread), so their times add up
to more than the step's. The part that is busy for about as long as its step is the one that
holds the step up. A step that raised the peak memory shows a larger peak than the step before
it. [store.md](../store.md#where-a-bulk-load-spends-its-time-730) says what each part does.

### Open data published as a .rete file

Some open datasets are published as a single `.rete` file, the format of the
[rete](https://github.com/caviri/rete) project, which is read over HTTP range requests.
`tripletrail load` reads one as it reads N-Quads, without the `rete` command. Its named graphs
keep their names, and its default graph goes to the default graph, or to the named graph that
`--graph` gives. `social.rete`, from rete's examples, holds a small social graph:

<!-- test: run -->
```sh
tripletrail load --location db --dataset social social.rete
```

<!-- test: run -->
```sh
tripletrail query --location db --dataset social --query 'SELECT ?name WHERE { ?p <http://ex/name> ?name } ORDER BY ?name'
```

<!-- test: output contains -->
```text
"Alice"@en
"Bob"@en
```

`--from-graph IRI` loads only that named graph of the file, which keeps its name; the default
graph and the other named graphs are left out. `dataset.rete`, also from rete's examples, has a
default graph and the named graphs `http://ex/social` and `http://ex/profile`. Load only the
profiles:

<!-- test: run -->
```sh
tripletrail load --location db --dataset people --from-graph http://ex/profile dataset.rete
```

<!-- test: run -->
```sh
tripletrail query --location db --dataset people --query 'SELECT ?g (COUNT(*) AS ?n) WHERE { { GRAPH ?g { ?s ?p ?o } } UNION { ?s ?p ?o BIND("default" AS ?g) } } GROUP BY ?g'
```

<!-- test: output contains -->
```text
<http://ex/profile>	2
```

A graph that the file does not have stops the load with an error:

<!-- test: run fails -->
```sh
tripletrail load --location db --dataset people --from-graph http://ex/places dataset.rete
```

<!-- test: output contains -->
```text
the .rete file has no named graph <http://ex/places>
```

So does `--from-graph` on a file that is not a `.rete` file:

<!-- test: run fails -->
```sh
tripletrail load --location db --dataset people --from-graph http://ex/profile network.ttl
```

<!-- test: output contains -->
```text
--from-graph reads .rete files only, not network.ttl
```

`--graph` does not go with `--from-graph`: the graph keeps its own name. On a running server,
"Add data" takes a `.rete` file as it takes the other RDF files (below).

TripleTrail reads the `.rete` formats `0x07` and `0x08`. The format can still change before
rete 1.0. A file in another format, or one that uses derived IRIs, stops the load with a message
that names it. Convert such a file with `rete export data.rete --format nq > data.nq`, and load
the N-Quads instead.

## Add data while the server runs

The Graph Store Protocol reads and writes whole files of triples at `/rail/data`. Save two more
stations as `more-stations.ttl`:

<!-- test: file more-stations.ttl -->
```turtle
@prefix ex:   <https://example.org/rail#> .
@prefix geo:  <http://www.opengis.net/ont/geosparql#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

ex:BRG a ex:Station ; rdfs:label "Bruges" ; ex:code "BRG" ;
  geo:hasGeometry [ geo:asWKT "POINT(3.2170 51.1972)"^^geo:wktLiteral ] .
ex:CRL a ex:Station ; rdfs:label "Charleroi-Central" ; ex:code "CRL" ;
  geo:hasGeometry [ geo:asWKT "POINT(4.4386 50.4045)"^^geo:wktLiteral ] .
```

and `POST` it, which adds it to what is there (`PUT` would replace):

<!-- test: run -->
```sh
curl -s -X POST http://localhost:7878/rail/data -H 'Content-Type: text/turtle' --data-binary @more-stations.ttl
```

The **Datasets** page of the web UI does the same with **Add data** in a dataset's dialog: drop
or choose files, and **Add** loads the RDF ones into the graph you give. Other files (CSV,
JSON, XML, spreadsheets) open the **Import** page, which lifts them into RDF in their own
vocabulary first (see [chapter 7](07-lifting.md#import-a-file-in-the-web-ui)). A file with a
syntax error is refused as a whole, so nothing is half loaded; the error has the line, and
`tripletrail load` also names the file. A file with an RDF 1.2 triple term nested more than 128
levels deep (`<<( s p <<( s p … )>> )>>`) is refused too.

### Files with relative names

Some files name things by a part of an address, such as `#_B1`, and count on the reader to
know the rest. Models of electricity grids (CIM) are often written so. This one has two
switches and no address of its own:

<!-- test: file grid.rdf -->
```xml
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:ex="https://example.org/grid#">
  <ex:Switch rdf:ID="_B1"><ex:feeds rdf:resource="#_B2"/></ex:Switch>
  <ex:Switch rdf:ID="_B2"/>
</rdf:RDF>
```

Give the address with `--base`; without it the command says that the file needs one:

<!-- test: run -->
```sh
tripletrail query --data grid.rdf --base https://example.org/model --format csv \
  --query 'SELECT ?from ?to { ?from <https://example.org/grid#feeds> ?to }'
```

<!-- test: output contains -->
```
from,to
https://example.org/model#_B1,https://example.org/model#_B2
```

`load`, `update`, `validate`, `infer`, `entail`, `diff` and `convert` take `--base` too. Over
HTTP it is `?base=`: `PUT /rail/data?graph=…&base=https://example.org/model`. With the same base, two versions
of a file in two graphs have the same names, so they can be compared; without one, a named
graph's own IRI is the base. **Add data** in the web UI asks for the address when a file needs it.

## Named graphs

A dataset holds a default graph and any number of named graphs, each named by an IRI. They
keep data apart by source or version: a load of one source can be replaced without touching
the others. `?graph=` names the graph to write:

<!-- test: file timetable.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .

ex:IC1 a ex:Train ; ex:calls ex:BXS, ex:BXC, ex:BXN, ex:MEC, ex:ANT .
ex:IC2 a ex:Train ; ex:calls ex:BXS, ex:BXC, ex:BXN, ex:LV, ex:LG .
```

<!-- test: run -->
```sh
curl -s -X PUT 'http://localhost:7878/rail/data?graph=https://example.org/graph/timetable' \
  -H 'Content-Type: text/turtle' --data-binary @timetable.ttl
```

`GRAPH` in a query reads a named graph; without it a query reads the default graph:

<!-- test: query rail -->
```sparql
PREFIX ex:   <https://example.org/rail#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?train (COUNT(?station) AS ?calls) WHERE {
  GRAPH <https://example.org/graph/timetable> { ?train ex:calls ?station }
}
GROUP BY ?train
ORDER BY ?train
```

<!-- test: output -->
```text
train,calls
https://example.org/rail#IC1,5
https://example.org/rail#IC2,5
```

To query the default graph and every named graph as one, start the server with
`--union-default-graph rail`, as Fuseki's `unionDefaultGraph` does.

## Change data with SPARQL Update

`/rail/update` takes SPARQL updates. `INSERT DATA` adds triples:

<!-- test: update rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
INSERT DATA { ex:BRG ex:openedIn 1838 }
```

`DELETE … INSERT … WHERE` changes what a pattern finds. Raise the speed of every section of
line 25 to 200 km/h:

<!-- test: update rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
DELETE { ?s ex:maxSpeed ?old }
INSERT { ?s ex:maxSpeed 200 }
WHERE  { ?s ex:line "25" ; ex:maxSpeed ?old }
```

<!-- test: query rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
SELECT ?section ?speed WHERE { ?section ex:line "25" ; ex:maxSpeed ?speed }
ORDER BY ?section
```

<!-- test: output -->
```text
section,speed
https://example.org/rail#S03,200
https://example.org/rail#S04,200
```

On the Query page of the web UI, an update runs like a query: one that succeeds says
"Update done" and the time it took under the editor, and one that fails shows the server's error.
On a dataset that
[refuses writes that break its shapes](06-validation-and-reasoning.md#refuse-writes-that-break-the-shapes),
a refused update or upload shows a table of what it would break.

From the command line, send an update the same way as a query, as `update=`:

<!-- test: run -->
```sh
curl -s http://localhost:7878/rail/update --data-urlencode \
  'update=DELETE WHERE { GRAPH <https://example.org/graph/timetable> { ?s ?p ?o } }'
```

### Know whether an update changed anything

Every update that succeeds says what it changed in two headers, `TripleTrail-Added` and
`TripleTrail-Removed`. With `Accept: application/json`, the body says the same. The counts are
net, over the whole request: a triple removed and added again counts as neither, and one added
that was already there doesn't count.

This tells a guarded write whether its guard held. Correct the opening year of Bruges (BRG),
but only if it still reads 1838, the year added above. The first time, the guard holds, and one
triple is replaced:

<!-- test: run -->
```sh
curl -s http://localhost:7878/rail/update -H 'Accept: application/json' --data-urlencode \
  'update=PREFIX ex: <https://example.org/rail#>
DELETE { ex:BRG ex:openedIn 1838 } INSERT { ex:BRG ex:openedIn 1844 } WHERE { ex:BRG ex:openedIn 1838 }'
```

<!-- test: output -->
```text
{"added":1,"removed":1}
```

Sent again, the year no longer reads 1838, so the guard doesn't hold, and the answer says that
nothing changed:

<!-- test: run -->
```sh
curl -s http://localhost:7878/rail/update -H 'Accept: application/json' --data-urlencode \
  'update=PREFIX ex: <https://example.org/rail#>
DELETE { ex:BRG ex:openedIn 1838 } INSERT { ex:BRG ex:openedIn 1844 } WHERE { ex:BRG ex:openedIn 1838 }'
```

<!-- test: output -->
```text
{"added":0,"removed":0}
```

So several programs can change the same data without a lock: each writes with a guard on what
it read, for example a revision number, and tries again when the answer says nothing changed.
Without `Accept: application/json`, the body stays the page that Fuseki sends. Only a caller who
may read the whole dataset is told the counts (see [access control](12-access-control.md)).

## Keep queries in the dataset

A query you want to use again, or share with colleagues, can be saved in the dataset itself. On
the **Query** page, say once where saved queries go:

1. Open MatGUI's settings (the gear at the right end of its bar) and choose **Endpoints**. Add the
   dataset's address, `http://localhost:7878/rail/sparql`.
2. Under **Workspaces**, choose **Add new workspace**. Give it a label, keep the type **SPARQL**,
   pick the endpoint, and choose **Enter new workspace IRI** for an address of your own, such as
   `https://example.org/queries`. A colleague who does the same picks that IRI from the list.

From then on **Ctrl+S** (**Save as managed query**) asks for a name and saves the query. The
side panel's **Queries** lists what is in the workspace. Saving again keeps the earlier version,
which **History** in the query's menu shows.

The queries are triples in the dataset's default graph, so saving takes the right to write, and
everyone who reads the dataset can open them. They are no records: Search, Records, Explore, the
map and the generated APIs leave them out. An export of the dataset has them. This finds them:

<!-- test: query rail -->
```sparql
PREFIX yasgui: <https://matdata.eu/ns/yasgui#>
PREFIX rdfs:   <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?name WHERE { ?query a yasgui:ManagedQuery ; rdfs:label ?name } ORDER BY ?name
```

## Get the data out

A `GET` of `/rail/data` gives the whole dataset, with its graphs, as N-Quads or TriG
(`?graph=` for one graph, `?default` for the default graph):

<!-- test: run -->
```sh
curl -s http://localhost:7878/rail/data -H 'Accept: application/n-quads' > rail.nq
wc -l < rail.nq
```

<!-- test: output -->
```text
169
```

For copies you can restore, see [backups](13-production.md#backups).

## More than one dataset

Repeat `--dataset` to serve several, each at its own `/{name}/` URLs, or create one while the
server runs, from the **Datasets** page or the admin API:

<!-- test: run -->
```sh
curl -s -o /dev/null -X POST 'http://localhost:7878/$/datasets?name=scratch&type=mem'
curl -s http://localhost:7878/scratch/query -H 'Accept: text/csv' \
  --data-urlencode 'query=ASK { ?s ?p ?o }'
```

<!-- test: output -->
```text
_askResult
false
```

The new dataset is empty, so the `ASK` (does any triple exist?) answers `false`.

### Blank nodes belong to their file

A blank node label such as `_:p1` names a node within one file only, as on Fuseki: each
upload, and each file that `tripletrail load` reads, gets its own blank nodes. Save this as
`platform.ttl`:

<!-- test: file platform.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .

ex:BRG ex:platform _:p1 .
_:p1 ex:length 420 .
```

and post it twice to the new dataset:

<!-- test: run -->
```sh
for i in 1 2; do
  curl -s -X POST http://localhost:7878/scratch/data -H 'Content-Type: text/turtle' \
    --data-binary @platform.ttl
done
```

<!-- test: query scratch -->
```sparql
PREFIX ex: <https://example.org/rail#>
SELECT (COUNT(DISTINCT ?p) AS ?platforms) WHERE { ex:BRG ex:platform ?p . ?p ex:length 420 }
```

<!-- test: output -->
```text
platforms
2
```

Bruges now has two platforms: the second upload's `_:p1` is a new node. To add to a node
that is already stored, give it an IRI (`ex:BRG-1`), or keep its triples in one file.

`type=mem` keeps it in memory and `type=disk` in the `--location` folder. Once the server is
reachable by others, these requests need an admin token: see
[access control](12-access-control.md).

## Query another endpoint

`SERVICE` sends part of a query to another SPARQL endpoint, such as Wikidata's or another
TripleTrail's, and joins its answer with yours. It is off until `--service-allow` names the
endpoints a query may call. Here the other endpoint is a second dataset of the same server:

<!-- test: serve -->
```sh
tripletrail serve --location db --dataset rail --service-allow http://localhost:7878/depots/sparql
```

<!-- test: run -->
```sh
curl -s -o /dev/null -X POST 'http://localhost:7878/$/datasets?name=depots&type=mem'
curl -s -o /dev/null -X POST http://localhost:7878/depots/data -H 'Content-Type: text/turtle' --data-binary '
@prefix ex: <https://example.org/rail#> .
ex:ANT ex:depotTracks 14 .
ex:GNT ex:depotTracks 9 .'
```

The rail dataset can say where that endpoint is, and a query can take it from there:

<!-- test: update rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
INSERT DATA { ex:depots ex:endpoint <http://localhost:7878/depots/sparql> }
```

<!-- test: query rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?station ?tracks WHERE {
  ex:depots ex:endpoint ?endpoint .
  SERVICE ?endpoint { ?s ex:depotTracks ?tracks }
  ?s rdfs:label ?station .
} ORDER BY ?station
```

<!-- test: output -->
```text
station,tracks
Antwerp-Central,14
Ghent-Sint-Pieters,9
```

`SERVICE ?endpoint` calls the endpoint once for each endpoint the patterns before it find, as
Fuseki does; in an `OPTIONAL`, the rows it has no answer for stay. Name the full endpoint, as above,
when it is on the same server: of itself, a server calls only the query endpoints of its datasets,
without the caller's access rights, and only a few at once (`503` for the others).

A call that the server may not make is refused with a `403`, and the message says which rule blocked
it:

<!-- test: run -->
```sh
curl -s http://localhost:7878/rail/sparql \
  --data-urlencode 'query=SELECT * { SERVICE <https://example.org/sparql> { ?s ?p ?o } }'
```

<!-- test: output contains -->
```text
SERVICE <https://example.org/sparql> was blocked: this endpoint is not on the server's list of allowed endpoints (rule: not listed). An administrator can add it with --service-allow.
```

Only some calls run at once, by default a quarter of the server's `--threads`, so that a slow endpoint
doesn't hold up other queries. When too many run, a query gets a `503`, also with `SILENT`: try it again
shortly, or raise `--service-max-calls`.

`SERVICE SILENT` gives no rows when the call fails. When it was blocked, the answer's
`TripleTrail-Warning` header has the same message, and the Query page shows it above the results. See
[federated queries](../server.md#federated-queries) for the time and size limits.

## Find similar resources

Embedding vectors, computed outside TripleTrail by a language model from a description, say,
are stored as literals of the datatype `tt:vector`: a JSON array of numbers. `tt:cosine`,
`tt:dot` and `tt:l2` compare two of them, so a query can rank resources by how close their
vector is to another one:

<!-- test: update rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
INSERT DATA {
  ex:BRG ex:embedding "[0.9, 0.1, 0.2]"^^tt:vector .
  ex:ANT ex:embedding "[0.2, 0.9, 0.1]"^^tt:vector .
  ex:GNT ex:embedding "[0.8, 0.3, 0.1]"^^tt:vector .
}
```

<!-- test: query rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?station WHERE {
  ?station ex:embedding ?v
  BIND(tt:cosine(?v, "[1, 0, 0.1]"^^tt:vector) AS ?score)
} ORDER BY DESC(?score) LIMIT 2
```

<!-- test: output -->
```text
station
https://example.org/rail#BRG
https://example.org/rail#GNT
```

The query vector can also be a plain string in the same form, such as a parameter filled in
by an application. Vectors of different lengths give no score.

A misspelt name in the `tt:` namespace answers `400` with the nearest name TripleTrail
knows, rather than an empty answer or a server error:

<!-- test: run -->
```sh
curl -s -w ' %{http_code}\n' http://localhost:7878/rail/query --data-urlencode \
  'query=PREFIX tt: <http://w3id.org/tripletrail/fn#> SELECT ?x WHERE { BIND(tt:cosin("[1]", "[1]") AS ?x) }' \
  | grep -o 'did you mean tt:cosine?.*'
```

<!-- test: output -->
```text
did you mean tt:cosine? 400
```

A function TripleTrail does not know in another namespace is an error for each row, as in
Fuseki: the query answers `200`, the value stays unbound and a `FILTER` on it keeps no row.
The server's log says so once for each query, with the nearest name it knows
(`unknown function <…/geosparql/sfIntersect> evaluated as an error (its value unbound); did
you mean <…/geosparql/sfIntersects>?`):

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:7878/rail/query --data-urlencode \
  'query=PREFIX geof: <http://www.opengis.net/def/function/geosparql/> SELECT ?x WHERE { BIND(geof:sfIntersect("POINT(0 0)", "POINT(0 0)") AS ?x) }'
```

<!-- test: output -->
```text
200
```

On the tripletrail store this query reads a copy of the vectors kept in memory instead of
computing every cosine, and its answer stays exact: among 100,000 vectors it takes tens of
milliseconds, not seconds.

`tt:nearest` reads the same copy, and is the faster way for very many of them: past 20,000
vectors it follows a graph, approximate. It takes the property, the query vector, how many to
find and a variable for the score. The query vector can come from the data: these are the
two stations most like Bruges, Bruges itself first:

<!-- test: query rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
SELECT ?station WHERE {
  ex:BRG ex:embedding ?q .
  ?station tt:nearest (ex:embedding ?q 2 ?score)
} ORDER BY DESC(?score)
```

<!-- test: output -->
```text
station
https://example.org/rail#BRG
https://example.org/rail#GNT
```

With a few stations every vector is compared, so the answer is exact. Past 20,000 vectors of
one length, TripleTrail builds a graph of them in the background (HNSW) and then follows it:
a search compares a few thousand vectors instead of all of them, and finds nearly always, but
not always, the same ones. Rank with `tt:cosine` when you need the exact answer, or start the
server with `--vector-graph-min 0` to keep every `tt:nearest` exact. A dataset on disk keeps the
graph, so a restart does not build it again.

An application that hands a language model context (retrieval for GraphRAG) can ask for the
nearest resources with their descriptions, as JSON with each description in JSON-LD. It
gives a vector (`vector=[…]`, computed with the model of its choice) or a resource whose
vector to use:

<!-- test: run -->
```sh
curl -s -G http://localhost:7878/rail/search/similar \
  --data-urlencode property=https://example.org/rail#embedding \
  --data-urlencode iri=https://example.org/rail#BRG -d k=2 | grep -o '"iri":"[^"]*"'
```

<!-- test: output -->
```text
"iri":"https://example.org/rail#BRG"
"iri":"https://example.org/rail#GNT"
```

Each result also has its `score` and its `description`; `describe=false` leaves the
descriptions out. A real embedding has hundreds of numbers, too long for a URL behind most
proxies, so send the same parameters as a form, with `POST`:

<!-- test: run -->
```sh
curl -s http://localhost:7878/rail/search/similar \
  --data-urlencode property=https://example.org/rail#embedding \
  --data-urlencode 'vector=[1, 0, 0.1]' -d k=1 -d describe=false | grep -o '"iri":"[^"]*"'
```

<!-- test: output -->
```text
"iri":"https://example.org/rail#BRG"
```
 The web UI's Search page asks the same with a text, turned into a vector in
your browser by your own AI service: see [Search by meaning](10-maps-and-apis.md#search-by-meaning).

See [vector search](../vector-search.md) for the details.

## Valid on a day

Data that changes over time says from when to when a resource holds, and says it in many ways:
a date here, a date-time with a timezone there, a year, or no end at all. RINF, for one, gives
each section of line a validity with a beginning and an end, each an `xsd:date` or an
`xsd:dateTimeStamp`:

<!-- test: update rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
PREFIX time: <http://www.w3.org/2006/time#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
INSERT DATA {
  ex:SOL1 a ex:SectionOfLine ; ex:validity [
    time:hasBeginning [ time:inXSDDate "2022-12-11"^^xsd:date ] ;
    time:hasEnd [ time:inXSDDate "2026-12-12"^^xsd:date ] ] .
  ex:SOL2 a ex:SectionOfLine ; ex:validity [
    time:hasBeginning [ time:inXSDDateTimeStamp "2026-12-13T00:00:00Z"^^xsd:dateTimeStamp ] ] .
  ex:SOL3 a ex:SectionOfLine ; ex:validity [
    time:hasBeginning [ time:inXSDDate "2019-01-01"^^xsd:date ] ;
    time:hasEnd [ time:inXSDDate "2021-12-31"^^xsd:date ] ] .
}
```

SPARQL does not compare a date with a date-time, so asking which sections hold on a day takes
casts and `COALESCE` by hand. `tt:period` turns any of them into one value, a period from a
start to an end, and `tt:periodContains` tells whether a day (or an instant, or another
period) lies in it. A side left unbound is open, and a date as the end includes that day:

<!-- test: query rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
PREFIX time: <http://www.w3.org/2006/time#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
SELECT ?section ?period WHERE {
  ?section ex:validity ?v .
  OPTIONAL { ?v time:hasBeginning/(time:inXSDDate|time:inXSDDateTimeStamp) ?from }
  OPTIONAL { ?v time:hasEnd/(time:inXSDDate|time:inXSDDateTimeStamp) ?until }
  BIND(tt:period(?from, ?until) AS ?p)
  FILTER(tt:periodContains(?p, "2026-12-12"^^xsd:date) || tt:periodContains(?p, "2027-01-01"^^xsd:date))
  BIND(STR(?p) AS ?period)
} ORDER BY ?section
```

<!-- test: output -->
```text
section,period
https://example.org/rail#SOL1,2022-12-11T00:00:00Z/2026-12-13T00:00:00Z
https://example.org/rail#SOL2,2026-12-13T00:00:00Z/..
```

Writing out each way a beginning or an end may be given gets long, and it misses the ways you
did not think of. `tt:hasPeriod` reads them all: the period of an OWL-Time instant or interval,
whether its sides are dates, date-times, years, date-time descriptions or Unix times, or of a
DCAT period of time or a schema.org event (`dcat:startDate`, `schema:endDate`). It is a
property, so it can end a path:

<!-- test: query rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
SELECT ?section ?period WHERE {
  ?section ex:validity/tt:hasPeriod ?p .
  FILTER(tt:periodContains(?p, "2026-12-12"^^xsd:date) || tt:periodContains(?p, "2027-01-01"^^xsd:date))
  BIND(STR(?p) AS ?period)
} ORDER BY ?section
```

<!-- test: output -->
```text
section,period
https://example.org/rail#SOL1,2022-12-11T00:00:00Z/2026-12-13T00:00:00Z
https://example.org/rail#SOL2,2026-12-13T00:00:00Z/..
```

A period is written in UTC, `..` for an open side, as a literal of the datatype `tt:period`.
`tt:periodStart`, `tt:periodEnd` and `tt:periodDuration` give its parts, and Allen's thirteen
relations (`tt:periodBefore`, `tt:periodMeets`, `tt:periodOverlaps`, `tt:periodDuring` and the
others) and `tt:periodIntersects` compare two periods. A date or a date-time without a
timezone is read in UTC; when the data's dates are local days, as RINF's are, start the server
with `--time-offset +01:00` (or `--time-offset rail=+01:00` for one dataset) to read them at
that offset. See [the temporal functions](../function-matrix.md#d4-temporal-300).

### How long in all

The difference of two date-times is a duration, and durations add up. `SUM` and `AVG` give a
duration, `* 2` and `/ 2` too, and a duration divided by a duration gives a number. This is how
long each platform is in use, and in hours:

<!-- test: query rail -->
```sparql
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
SELECT ?platform (SUM(?end - ?start) AS ?inUse) (AVG(?end - ?start) AS ?average)
       (SUM(?end - ?start) / "PT1H"^^xsd:dayTimeDuration AS ?hours) WHERE {
  VALUES (?platform ?start ?end) {
    ("1" "2026-12-14T06:00:00Z"^^xsd:dateTime "2026-12-14T06:45:00Z"^^xsd:dateTime)
    ("1" "2026-12-14T08:00:00Z"^^xsd:dateTime "2026-12-14T09:30:00Z"^^xsd:dateTime)
    ("2" "2026-12-14T07:00:00Z"^^xsd:dateTime "2026-12-14T07:30:00Z"^^xsd:dateTime)
  }
} GROUP BY ?platform ORDER BY ?platform
```

<!-- test: output -->
```text
platform,inUse,average,hours
1,PT2H15M,PT1H7M30S,2.25
2,PT30M,PT30M,0.5
```

### Per week

Figures are often reported per ISO week. `tt:formatDate` writes a date by a pattern of letters, in
which `YYYY` is the year of the week and `ww` its number. Take that year and not `yyyy`: 1 January
2027 is a Friday in the last week of 2026.

<!-- test: query rail -->
```sparql
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
SELECT ?week (SUM(?n) AS ?passengers) WHERE {
  VALUES (?day ?n) {
    ("2026-12-27"^^xsd:date 120) ("2026-12-28"^^xsd:date 310)
    ("2027-01-01"^^xsd:date 90)  ("2027-01-04"^^xsd:date 405)
  }
  BIND(tt:formatDate(?day, "YYYY-'W'ww") AS ?week)
} GROUP BY ?week ORDER BY ?week
```

<!-- test: output -->
```text
week,passengers
2026-W52,120
2026-W53,400
2027-W01,405
```

The [function matrix](../function-matrix.md#d2-etl-helpers-233) lists the letters. A pattern
with another letter gives no value, and the answer's `TripleTrail-Warning` header, the server's log
and the Query page name the letter.

### Say once where validity is

Every query above names the path to the validity. The dataset's shapes can say it once for a
class, with `tts:validity`: a path (`sh:path`) to the temporal entity, or `tts:start` and
`tts:end` paths to the first and last day:

<!-- test: file validity.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .

ex:SectionValidity a sh:NodeShape ;
    sh:targetClass ex:SectionOfLine ;
    tts:validity [ sh:path ex:validity ] .
```

<!-- test: run -->
```sh
curl -s -X PUT 'http://localhost:7878/$/datasets/rail/shapes/files/validity.ttl' \
  --data-binary @validity.ttl > /dev/null
```

Then `tt:validAt` keeps the sections valid on a day (or at an instant), whatever the class
writes its validity with, and `tt:validDuring` those valid at some time in a period:

<!-- test: query rail -->
```sparql
PREFIX ex: <https://example.org/rail#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
SELECT ?section ?onTheDay ?thatYear WHERE {
  ?section a ex:SectionOfLine .
  BIND(EXISTS { ?section tt:validAt "2026-12-12"^^xsd:date } AS ?onTheDay)
  BIND(EXISTS { ?section tt:validDuring "2021-01-01/2021-12-31"^^tt:period } AS ?thatYear)
} ORDER BY ?section
```

<!-- test: output -->
```text
section,onTheDay,thatYear
https://example.org/rail#SOL1,true,false
https://example.org/rail#SOL2,false,false
https://example.org/rail#SOL3,false,true
```

`?section tt:validity ?p` gives the periods themselves, one row each when a section has several
(versions published as one resource: it is valid when any of them is). The map's time filter
keeps the features `tt:validDuring` does; the OGC API's `datetime` keeps those and, as its
standard asks, the features without a time. A
class the shapes say nothing of is valid in the period of each `time:hasTime` of it, from its
`dcat:startDate` or `schema:startDate` to its `dcat:endDate` or `schema:endDate`, and from its
`schema:validFrom` to its `schema:validThrough`. See [validity](../server.md#validity).

## What you learnt

- `tripletrail load` fills an on-disk dataset offline; `tripletrail serve --location DIR --dataset
  NAME` serves it.
- `POST`/`PUT` on `/{dataset}/data` upload files, `?graph=` into a named graph.
- `/{dataset}/update` takes SPARQL updates: `INSERT DATA`, `DELETE … INSERT … WHERE`.
- `SERVICE` queries another endpoint once `--service-allow` allows it.
- `tt:cosine` and `tt:nearest` rank resources by their `tt:vector` embeddings, and
  `/{dataset}/search/similar` gives the nearest with their descriptions.
- `tt:period` reads dates, date-times, years and open ends as one value, and
  `tt:periodContains` tells whether it holds on a day.
- `tt:formatDate` writes a date by a pattern, also as the year and the number of its ISO week.
- `?x tt:hasPeriod ?p` reads an OWL-Time instant or interval, however it is written, as that
  value.
- `tts:validity` in the dataset's shapes says where a class's validity is, and then
  `tt:validAt` and `tt:validDuring` keep what is valid on a day or in a period.
- `GET /{dataset}/data` exports everything.

Next: [spatial queries](04-spatial.md).
