# 11. Coming from Apache Jena Fuseki

TripleTrail serves datasets at the same URLs as [Fuseki](https://jena.apache.org/documentation/fuseki2/),
with the same admin API, so clients, scripts and tools written for Fuseki keep working when
only the server changes. This chapter moves a Fuseki dataset over and shows what maps to what.

## Move the data

1. Export the dataset from Fuseki, with every named graph, as N-Quads. Either over HTTP while
   Fuseki runs:

   ```sh
   curl -s http://fuseki:3030/kg/data -H 'Accept: application/n-quads' > kg.nq
   ```

   or from the TDB2 folder while it is stopped: `tdb2.tdbdump --loc /fuseki/databases/kg > kg.nq`.

2. Load it into a TripleTrail dataset on disk, with the same name so the URLs stay the same:

   ```sh
   tripletrail load --location /data/tripletrail --dataset kg kg.nq
   ```

3. Serve it on Fuseki's port, so clients need no change at all:

   ```sh
   tripletrail serve --location /data/tripletrail --dataset kg --bind 0.0.0.0:3030 \
     --update-token "$UPDATE_TOKEN" --admin-token "$ADMIN_TOKEN"
   ```

   On an address other machines reach, TripleTrail starts only when changes need a token:
   Fuseki's `--update` without a password has no counterpart. `--auth-config` instead of the
   tokens also limits who may read ([chapter 12](12-access-control.md)).

Large files load fastest this way, before the server starts. `--memory-limit 8G` sorts on disk
when a load would not fit in memory; give the load about 1 GB more than the limit, for the
text it reads and parses at a time.

## The same requests

Start the sample network as dataset `ds` and try a few requests a Fuseki client makes:

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl
```

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/ping'
curl -s http://localhost:7878/ds/sparql -H 'Accept: text/csv' \
  --data-urlencode 'query=SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }'
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:7878/ds/update \
  --data-urlencode 'update=INSERT DATA { <urn:example:a> <urn:example:b> 1 }'
curl -s 'http://localhost:7878/ds/data?default' -H 'Accept: application/n-triples' | wc -l
```

<!-- test: output -->
```text
ok
n
158
200
159
```

`output=text` gives the table that Fuseki shows, for a look from the command line:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/sparql -d output=text --data-urlencode \
  'query=SELECT ?s ?code { ?s <https://example.org/rail#code> ?code } ORDER BY ?code LIMIT 2'
```

<!-- test: output -->
```text
------------------------------------------
| s                              | code  |
==========================================
| <https://example.org/rail#ANT> | "ANT" |
| <https://example.org/rail#BXC> | "BXC" |
------------------------------------------
```

The dataset's own address (`/ds`) takes the Graph Store requests of `/ds/data` too, with Jena's
binary formats. So a Java application that opens `RDFConnectionFuseki` on that one address
queries, updates, loads, fetches and replaces data without a change.

Code that talks to Fuseki through SPARQLWrapper, rdflib or `requests` needs only the new base
URL, if that:

```python
from SPARQLWrapper import SPARQLWrapper, JSON

sparql = SPARQLWrapper("http://localhost:7878/ds/sparql")
sparql.setQuery("SELECT ?s WHERE { ?s a <https://example.org/rail#Station> } LIMIT 3")
sparql.setReturnFormat(JSON)
print(sparql.queryAndConvert())
```

As on Fuseki, `/ds/query` and `/ds/sparql` take queries only. Send updates to `/ds/update`, or to
the dataset itself, `/ds`:

<!-- test: run -->
```sh
curl -s -w '\n%{http_code}\n' http://localhost:7878/ds/sparql \
  --data-urlencode 'update=DELETE DATA { <urn:example:a> <urn:example:b> 1 }'
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:7878/ds \
  --data-urlencode 'update=DELETE DATA { <urn:example:a> <urn:example:b> 1 }'
```

<!-- test: output -->
```text
/ds/sparql takes queries only: send updates to /ds/update, or to /ds, which takes both
400
200
```

These addresses can change a dataset, when the caller may write and the dataset is not read-only:

| Address | What it writes |
|---|---|
| `/ds/update`, `/ds` | SPARQL updates |
| `/ds/data`, `/ds` | the Graph Store: `PUT`, `POST` and `DELETE` |
| `/ds/patch` | RDF Patch |
| `/ds/api/…`, `/ds/ogc/…`, `/ds/graphql` | records through the REST API, OGC API Features and GraphQL mutations |
| `/ds/import/…`, `/ds/data-shape` | the CSV import, and shapes kept in the data |
| `/repositories/ds/…` | the RDF4J API: `statements`, `transactions`, `rdf-graphs`, `namespaces` |
| `/$/…` | the admin API |

A proxy that offers queries only lets through `/ds/query` and `/ds/sparql`, and no other address.
To decide who may write on the server itself, see [chapter 12](12-access-control.md).

## What maps to what

| Fuseki | TripleTrail |
|---|---|
| `fuseki-server --loc=DB /kg` | `tripletrail serve --location DIR --dataset kg` |
| `tdb2.tdbloader` | `tripletrail load --location DIR --dataset kg files…` |
| `tdb2.tdbcompact --loc=DB` | `tripletrail store compact --location DIR --dataset kg` (below) |
| `/kg/query`, `/kg/sparql`, `/kg/update`, `/kg/data`, `/kg/get` | the same |
| `/$/ping`, `/$/datasets`, `/$/backup`, `/$/backups-list`, `/$/tasks`, `/$/stats`, `/$/server` | the same paths and keys |
| `/$/compact/kg`, `/$/sleep`, `/$/logs`, `/$/validate/…` | the same (below) |
| RDF Patch service `/kg/patch` | the same (below) |
| `/kg` for queries, updates and the Graph Store | the same; a `GET` without a query or a graph answers the service description, unless `Accept` names a format of quads (TriG, N-Quads, TriX, Thrift, Protobuf) |
| `output=text`, and an `Accept` that names no format the server writes | the same: a text table, and the default format |
| `DESCRIBE` reads the default graph and every named graph | the same; `FROM` and `FROM NAMED` limit it |
| `DROP GRAPH` of a missing graph and `CREATE GRAPH` of one with data succeed | the same |
| `callback=` (JSONP) | not available: use `--cors` |
| Java functions and property functions (Fuseki modules) | SHACL-AF functions (`sh:SPARQLFunction`, [chapter 6](06-validation-and-reasoning.md#your-own-functions)) |
| `tdb2:unionDefaultGraph true` | `--union-default-graph kg` |
| RDFS reasoner in the assembler | `--rdfs kg --union-default-graph kg` ([chapter 6](06-validation-and-reasoning.md#kept-up-to-date-on-a-server)): the inferred triples are kept in a named graph, so the default graph shows them only as part of the union, with your own named graphs |
| OWL reasoner in the assembler | `--owl-rl kg --union-default-graph kg` (OWL 2 RL) |
| `jena-text` with `text:query` | built in, nothing to configure (below) |
| SHACL service `/kg/shacl` | the same (below) |
| Shiro admin password | `--admin-token` |
| Shiro users and roles | `--auth-config` with users (`tripletrail import-shiro shiro.ini`), API keys and policies ([chapter 12](12-access-control.md)) |
| Rule files of the `GenericRuleReasoner` | SHACL-AF rules (`tripletrail import-jena-rules`, below) |
| Assembler file (`--config config.ttl`) | `--config tripletrail.yaml` (below; `tripletrail config import-fuseki` translates a `config.ttl`), command-line options or `TRIPLETRAIL_*` environment variables |

### Full-text search

Queries written for `jena-text` run unchanged; the index is built on the first search and kept
up to date with writes:

<!-- test: query -->
```sparql
PREFIX text: <http://jena.apache.org/text#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?station ?label WHERE {
  ?station text:query (rdfs:label "brussels") ; rdfs:label ?label .
}
ORDER BY ?label
```

<!-- test: output -->
```text
station,label
https://example.org/rail#BXC,Brussels-Central
https://example.org/rail#BXN,Brussels-North
https://example.org/rail#BXS,Brussels-South
```

Lucene's query syntax works too: `AND`, `NOT`, `+word` and `-word`, `"a phrase"` and a
trailing `*`. Case and accents don't matter, in the query or the data: `strasse` finds "Straße"
and `etude` finds "Étude" (see [what is folded](../full-text-search.md#what-is-indexed)). The `lang:` option keeps the literals in one language and matches the other
forms of its words (`"lang:en"` finds "stations" for `station`), and `highlight:` marks the
words matched in `?literal`:

<!-- test: query -->
```sparql
PREFIX text: <http://jena.apache.org/text#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?station ?shown WHERE {
  (?station ?score ?shown) text:query (rdfs:label "+brussels -north" "highlight:s:[ | e:]") .
}
ORDER BY ?shown
```

<!-- test: output -->
```text
station,shown
https://example.org/rail#BXC,[Brussels]-Central
https://example.org/rail#BXS,[Brussels]-South
```

The query string can come from the rest of the query, as in Jena: a `VALUES`, a `BIND` or a
triple pattern that binds it. Each string is searched on its own, with its own limit:

<!-- test: query -->
```sparql
PREFIX text: <http://jena.apache.org/text#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?q ?station WHERE {
  VALUES ?q { "central" "south" }
  ?station text:query (rdfs:label ?q) .
}
ORDER BY ?q ?station
```

<!-- test: output -->
```text
q,station
central,https://example.org/rail#ANT
central,https://example.org/rail#BXC
south,https://example.org/rail#BXS
```

The index covers `rdfs:label`, `rdfs:comment`, `skos:prefLabel`, `skos:altLabel` and the
Dublin Core titles and descriptions. The fields of your own `text:entityMap` become
`--text-properties DATASET=IRI`, once per property (or `text-properties:` in the dataset's entry
of a [configuration file](#a-configuration-file)); `tripletrail config import-fuseki` carries them
over. Here the stations' codes are indexed too:

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --text-properties ds=https://example.org/rail#code
```

<!-- test: query -->
```sparql
PREFIX text: <http://jena.apache.org/text#>
PREFIX ex: <https://example.org/rail#>
SELECT ?station WHERE {
  ?station text:query (ex:code "bxn") .
}
```

<!-- test: output -->
```text
station
https://example.org/rail#BXN
```

Without the option, that query answers 400: `ex:code` is not an indexed property.

TripleTrail's own `tt:search` ranks the matches with a score: see
[full-text search](../full-text-search.md).

Full-text queries written for Blazegraph (`bds:search`), Stardog (`textMatch` and
`SERVICE fts:textMatch`), Virtuoso (`bif:contains`), QLever (`textSearch:` and
`ql:contains-word`) and Jena's older `apf:textMatch` run on the same index too. They match
literals, so the resource comes from a triple that has the literal:

<!-- test: query -->
```sparql
PREFIX bds: <http://www.bigdata.com/rdf/search#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?station ?label WHERE {
  ?label bds:search "brussels central" ; bds:matchAllTerms true .
  ?station rdfs:label ?label .
}
```

<!-- test: output -->
```text
station,label
https://example.org/rail#BXC,Brussels-Central
```

Virtuoso's string has its own syntax: words side by side must all match, and `AND`, `OR`,
`AND NOT`, phrases in quotes and a quoted word ending in `*` work as in Virtuoso. Declare the
`bif:` prefix, which Virtuoso has built in:

<!-- test: query -->
```sparql
PREFIX bif: <bif:>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?station WHERE {
  ?label bif:contains "'brussels*' AND NOT central" .
  ?station rdfs:label ?label .
}
ORDER BY ?station
```

<!-- test: output -->
```text
station
https://example.org/rail#BXN
https://example.org/rail#BXS
```

Stardog's search service, with a score and a limit:

<!-- test: query -->
```sparql
PREFIX fts: <tag:stardog:api:search:>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?station WHERE {
  SERVICE fts:textMatch {
    [] fts:query "central" ; fts:result ?label ; fts:score ?score ; fts:limit 5 .
  }
  ?station rdfs:label ?label .
}
ORDER BY ?station
```

<!-- test: output -->
```text
station
https://example.org/rail#ANT
https://example.org/rail#BXC
```

GraphDB's Lucene, Elasticsearch, Solr and OpenSearch connectors find resources rather than
literals; whatever index is named, it is the same index:

<!-- test: query -->
```sparql
PREFIX luc: <http://www.ontotext.com/connectors/lucene#>
PREFIX luc-index: <http://www.ontotext.com/connectors/lucene/instance#>
SELECT ?station WHERE {
  ?search a luc-index:stations ;
      luc:query "brussels -central" ;
      luc:entities ?station .
}
ORDER BY ?station
```

<!-- test: output -->
```text
station
https://example.org/rail#BXN
https://example.org/rail#BXS
```

### Spatial search

Queries that use jena-geosparql's `spatial:` property functions (`nearby`, `withinCircle`,
`withinBox`, `intersectBox`, `north`, `south`, `east`, `west` and their `…Geom` forms) run
unchanged too, with no spatial index to set up. The stations within 5 km of Brussels-Central:

<!-- test: query -->
```sparql
PREFIX spatial: <http://jena.apache.org/spatial#>
PREFIX units: <http://www.opengis.net/def/uom/OGC/1.0/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?station ?label WHERE {
  ?station spatial:nearby (50.8456 4.3571 5 units:kilometre) ;
           rdfs:label ?label .
}
ORDER BY ?label
```

<!-- test: output -->
```text
station,label
https://example.org/rail#BXC,Brussels-Central
https://example.org/rail#BXN,Brussels-North
https://example.org/rail#BXS,Brussels-South
```

The arguments, units and limits are Jena's: see
[Jena's spatial search](../spatial.md#jenas-spatial-search-spatial).

### SHACL validation

Fuseki's SHACL service is at the same place: post shapes to `/ds/shacl` and get the validation
report back. `graph=` picks the data: `default` (the default), `union` for the named graphs
as one, or a graph's IRI; `target=` checks one node only. A long validation does not hold up
writes: it checks the data as it was when it started, and updates go on meanwhile.

<!-- test: file shapes/speed.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .

ex:SpeedShape a sh:NodeShape ;
  sh:targetClass ex:Section ;
  sh:property [ sh:path ex:maxSpeed ; sh:maxInclusive 250 ] .
```

<!-- test: run -->
```sh
curl -s -X POST 'http://localhost:7878/ds/shacl?graph=default' \
  -H 'Content-Type: text/turtle' --data-binary @shapes/speed.ttl \
  | grep -oE 'sh:(focusNode|value|conforms) [^ ;]+'
```

<!-- test: output -->
```text
sh:focusNode <https://example.org/rail#S07>
sh:value 300
sh:conforms false
```

The report is Turtle unless `Accept` asks for another RDF format. [Chapter
6](06-validation-and-reasoning.md) validates with the shapes kept in the dataset or a
workspace, with a JSON summary as well.

### Jena rules

`tripletrail import-jena-rules` turns a rule file of Jena's `GenericRuleReasoner` into SHACL-AF
rules, which `tripletrail infer` and a dataset's shapes run. Each rule becomes a node shape with a
SPARQL `CONSTRUCT`: the rule's body is the `WHERE`, with its builtins (`ge`, `notEqual`,
`noValue`, `sum`, `strConcat`, `makeTemp`, …) as `FILTER` and `BIND`, and its head is the
template.

<!-- test: file fast.rules -->
```text
@prefix ex: <https://example.org/rail#> .

# A section where trains run at 160 km/h or more.
[fast: (?s rdf:type ex:Section), (?s ex:maxSpeed ?v), ge(?v, 160)
    -> (?s rdf:type ex:FastSection)]
```

<!-- test: run -->
```sh
tripletrail import-jena-rules fast.rules > fast.ttl
tripletrail infer --data network.ttl --shapes fast.ttl --output fast.nt
cut -d' ' -f1 fast.nt | sort
```

<!-- test: output contains -->
```text
<https://example.org/rail#S03>
<https://example.org/rail#S04>
<https://example.org/rail#S05>
<https://example.org/rail#S07>
<https://example.org/rail#S08>
<https://example.org/rail#S09>
<https://example.org/rail#S10>
1 rule translated, 0 left out
```

Backward rules (`<-`) whose head is a triple infer the same triples, so they are translated as
forward rules. A rule that SPARQL can't say, such as one with a functor, a builtin in its head
or `table`, is left out: the command lists it, with the reason, on standard error and at the end
of the Turtle. `@include <RDFS>` is not read; `--rdfs` on the server or `tripletrail entail` gives
the RDFS inferences.

### Numbers as written

Jena keeps a number's text as it was loaded, and so does TripleTrail: `IF` and `COALESCE` give
back the term of the branch they pick, so `28.0e0` stays `28.0e0` and `07` stays `07`, even when
the other branch is computed:

<!-- test: query -->
```sparql
SELECT ?x WHERE {
  VALUES ?speed { 28.0e0 07 }
  BIND(IF(?speed > 10, ?speed, ?speed * 2) AS ?x)
}
```

<!-- test: output unordered -->
```text
x
28.0e0
14
```

### The default graph by name

As in Jena, `<urn:x-arq:DefaultGraph>` names the stored default graph: in `FROM`, `FROM NAMED`
and `GRAPH` of a query, in `default-graph-uri` and `named-graph-uri`, and in `USING`. With
`--union-default-graph`, it still reads the stored default graph alone, not the union. Here the
default graph holds the network and a timetable version, and a named graph holds a draft of the
next one:

<!-- test: file versions.trig -->
```trig
@prefix ex: <https://example.org/rail#> .
ex:timetable ex:version "2026" .
ex:draft { ex:timetable ex:version "2027" . }
```

<!-- test: serve -->
```sh
tripletrail serve --load network.ttl --load versions.trig --union-default-graph ds
```

The union holds both versions; `FROM <urn:x-arq:DefaultGraph>` reads the stored one:

<!-- test: query -->
```sparql
PREFIX ex: <https://example.org/rail#>
SELECT ?version FROM <urn:x-arq:DefaultGraph> WHERE { ex:timetable ex:version ?version }
```

<!-- test: output -->
```text
version
2026
```

With `FROM NAMED`, `GRAPH ?g` binds `?g` to that name:

<!-- test: query -->
```sparql
PREFIX ex: <https://example.org/rail#>
SELECT ?g ?version
FROM NAMED <urn:x-arq:DefaultGraph>
FROM NAMED ex:draft
WHERE { GRAPH ?g { ex:timetable ex:version ?version } }
ORDER BY ?version
```

<!-- test: output -->
```text
g,version
urn:x-arq:DefaultGraph,2026
https://example.org/rail#draft,2027
```

A `GRAPH ?g` without `FROM NAMED` lists the named graphs only, as in Jena. Queries that name it
are answered by the general evaluator, without the shortcuts that read the indexes directly.

## Without a server

Jena's command-line tools have counterparts that work on files, or on a dataset folder while
no server has it open:

| Jena | TripleTrail |
|---|---|
| `arq --data file.ttl --query q.rq` | `tripletrail query --data file.ttl --query q.rq` |
| `tdb2.tdbquery --loc DB` | `tripletrail query --location DIR --dataset kg --query …` |
| `tdb2.tdbupdate --loc DB` | `tripletrail update --location DIR --dataset kg --update …` |
| `tdb2.tdbdump --loc DB` | `tripletrail dump --location DIR --dataset kg` |
| `riot --output=nt file.ttl` | `tripletrail convert --to nt file.ttl` |
| `riot --validate`, `riot --count` | `tripletrail convert --validate`, `tripletrail convert --count` |

A query is given as text, as `@file`, or as the path of a `.rq` file. Rows come out as TSV and
graphs as Turtle, or as `--format` says (`csv`, `json`, `xml`; `nt`, `nq`, `trig`, …):

<!-- test: run -->
```sh
tripletrail query --data network.ttl --format csv \
  --query 'PREFIX ex: <https://example.org/rail#>
           SELECT ?code WHERE { ?s a ex:Station ; ex:code ?code } ORDER BY ?code LIMIT 3'
```

<!-- test: output contains -->
```text
code
ANT
BXC
BXN
```

An update on a dataset folder is kept there; `dump` writes it out as N-Quads, and `convert`
checks, counts or rewrites files as they stream, however large:

<!-- test: run -->
```sh
tripletrail load --location db --dataset kg network.ttl
tripletrail update --location db --dataset kg \
  --update 'PREFIX ex: <https://example.org/rail#> DELETE WHERE { ?s ex:maxSpeed ?v }'
tripletrail dump --location db --dataset kg --output kg.nq
tripletrail convert --count kg.nq
tripletrail convert network.ttl --output network.nt
tripletrail convert --validate network.nt
```

<!-- test: output contains -->
```text
158 quads before, 146 after
kg.nq: 146 triples
network.nt: valid, 158 triples
```

The commands also read gzipped files (`kg.nq.gz`, `network.ttl.gz`), so they read the backups of
Fuseki and of `tripletrail serve` as they are.

The server answers a CONSTRUCT, a DESCRIBE or a graph of the Graph Store in the format that
`Accept` or `?format=` names, Turtle without one. JSON-LD for a web developer:

<!-- test: run -->
```sh
curl -s http://localhost:7878/ds/query -H 'Accept: application/ld+json' \
  --data-urlencode 'query=CONSTRUCT { ?s ?p ?o } WHERE { VALUES (?s ?p) { (<https://example.org/rail#ANT> <https://example.org/rail#code>) } ?s ?p ?o }'
```

<!-- test: output -->
```text
[{"@id":"https://example.org/rail#ANT","https://example.org/rail#code":[{"@value":"ANT"}]}]
```

RDF/XML (`.rdf`) writes each predicate as an element, so it can't hold a predicate such as
`https://example.org/12`: the command or the server then says which one it is, instead of writing
a file that no tool reads.

A large file goes over the network faster gzipped. Send it with `Content-Encoding: gzip`, as to
Fuseki, and the server unpacks it:

<!-- test: run -->
```sh
echo '<https://example.org/rail#ANT> <https://example.org/rail#platforms> 24 .' | gzip > platforms.ttl.gz
curl -s -o /dev/null -w '%{http_code}\n' -X PUT -H 'Content-Type: text/turtle' \
  -H 'Content-Encoding: gzip' --data-binary @platforms.ttl.gz \
  'http://localhost:7878/ds/data?graph=https://example.org/platforms'
curl -s -o /dev/null -w '%{http_code}\n' -X DELETE \
  'http://localhost:7878/ds/data?graph=https://example.org/platforms'
```

<!-- test: output -->
```text
201
204
```

Jena's RDF/JSON (`.rj`, `application/rdf+json`), TriX (`.trix`, `application/trix`), RDF
Thrift (`.trdf`) and RDF Protobuf (`.prdf`) are read and written too, by these commands, by
`tripletrail load` and by the server's Graph Store and CONSTRUCT answers; SELECT answers come as
Thrift or Protobuf results when `Accept` asks for them:

<!-- test: run -->
```sh
tripletrail convert network.ttl --output network.rj
tripletrail convert --count network.rj
curl -s http://localhost:7878/ds/query -H 'Accept: application/rdf+json' \
  --data-urlencode 'query=CONSTRUCT { ?s ?p ?o } WHERE { ?s <https://example.org/rail#code> "ANT" ; ?p ?o }' \
  | sed -n 1,2p
```

<!-- test: output contains -->
```text
network.rj: 158 triples
{
  "https://example.org/rail#ANT": {
```

RDF4J's binary RDF (`.brf`, `application/x-binary-rdf`), which GraphDB exports too, is read and
written in the same places. The RDF4J API answers `/repositories/{id}/statements` in it, the
format that RDF4J's Java client asks for:

<!-- test: run -->
```sh
tripletrail convert network.ttl --output network.brf
tripletrail convert --count network.brf
curl -s http://localhost:7878/repositories/ds/statements \
  -H 'Accept: application/x-binary-rdf' -o export.brf
tripletrail convert --validate export.brf
```

<!-- test: output contains -->
```text
network.brf: 158 triples
```

`tripletrail update --data file.ttl --update … --output new.ttl` runs an update on files and
writes the result, without a dataset folder. Turtle and N-Triples hold one graph, so `dump`
asks for `--graph IRI` (or `--graph default`) when the dataset has named graphs.

### A configuration file

Where Fuseki starts from an assembler file, TripleTrail can start from a YAML file: its keys are
the options of `tripletrail serve` (`bind`, `location`, `timeout`, …), and `datasets` lists the
datasets with their settings:

<!-- test: file tripletrail.yaml -->
```yaml
load: network.ttl
timeout: 30
datasets:
  - name: kg
    union-default-graph: true
    aliases: [live]
```

<!-- test: serve -->
```sh
tripletrail serve --config tripletrail.yaml
```

The dataset answers at `/kg/…`, and at `/live/…` through its alias:

<!-- test: query live -->
```sparql
PREFIX ex: <https://example.org/rail#>
SELECT (COUNT(*) AS ?stations) WHERE { ?s a ex:Station }
```

<!-- test: output -->
```text
stations
10
```

A flag or a `TRIPLETRAIL_*` variable wins over the file, so one file can serve several
environments. A dataset takes `name`, and optionally `path` (a dataset directory to attach),
`read-only`, `union-default-graph`, `rdfs`, `owl-rl`, `aliases`, `text-properties`,
`examples`, `default-query`, `map-view` and `time-offset`; see
[the configuration file](../server.md#configuration-file).

A Fuseki `config.ttl` becomes such a file with `tripletrail config import-fuseki`. Given this
Fuseki configuration:

<!-- test: file config.ttl -->
```turtle
@prefix :       <#> .
@prefix fuseki: <http://jena.apache.org/fuseki#> .
@prefix ja:     <http://jena.hpl.hp.com/2005/11/Assembler#> .
@prefix tdb2:   <http://jena.apache.org/2016/tdb#> .

[] a fuseki:Server ;
   ja:context [ ja:cxtName "arq:queryTimeout" ; ja:cxtValue "30000" ] .

:service a fuseki:Service ;
    fuseki:name "kg" ;
    fuseki:endpoint [ fuseki:operation fuseki:query ; fuseki:name "sparql" ] ;
    fuseki:endpoint [ fuseki:operation fuseki:update ; fuseki:name "update" ] ;
    fuseki:endpoint [ fuseki:operation fuseki:query ; fuseki:name "ask-me" ] ;
    fuseki:dataset [ a tdb2:DatasetTDB2 ;
        tdb2:location "/fuseki/databases/kg" ;
        tdb2:unionDefaultGraph true ] .
```

<!-- test: run -->
```sh
tripletrail config import-fuseki config.ttl --output tripletrail.yaml
cat tripletrail.yaml
```

<!-- test: output -->
```text
# From a Fuseki configuration by tripletrail config import-fuseki.
timeout: 30
datasets:
  - name: kg
    # Fuseki's data in /fuseki/databases/kg: tdb2.tdbdump --loc /fuseki/databases/kg > kg.nq, then tripletrail load --location DIR --dataset kg kg.nq
    union-default-graph: true
# Not carried over:
#   - kg: the endpoint name "ask-me" (query); TripleTrail answers query at its standard names (/kg/query, /sparql, /update, /data, /get, /shacl)
1 setting(s) not carried over, listed at the end of the file
```

The services become datasets, with their union default graph, RDFS reasoner (`rdfs: true`),
OWL reasoner (approximated by `owl-rl: true`) and query timeout; a service with no update
endpoint is listed as read-only. The fields of a text index become the dataset's
`text-properties`. What the file can't say, such as endpoint names of your own or other context
settings, is listed at its end. The data itself moves with `tdb2.tdbdump` and `tripletrail load`.

### Compaction and syntax checks

Scripts that compact a TDB2 database from cron keep working: `POST /$/compact/kg` answers
with a task, as Fuseki does. TripleTrail folds its log by itself, and the task folds it now.
For a dataset on disk, it then drops the terms that deletes left in the dictionary, while the
dataset goes on answering. Unlike `tdb2.tdbcompact`, you don't need to stop the server: only
at the very end, while the new data is switched in, do writes and queries to the dataset
wait, usually for well under a second, and the first map or spatial queries afterwards
rebuild their indexes. It sorts the data again within a quarter of the dataset's `maxMemory`,
of `--memory-limit`, or of the machine's memory when neither is set; a larger dataset is
sorted on disk past that, so a compaction never takes more memory than that on top of what
the server holds.

You don't have to call it from cron at all: the server also compacts a dataset by itself
once a quarter of its terms are dead and they take 64 MB or more, preferably at a moment it is
not being written to. Set `--auto-compact-window 01:00-05:00` to keep that to the night, or
`--auto-compact false` to leave it to your script. `/$/stats/kg` shows the last count under
`deadTerms`.

The task in `/$/tasks` says how it ended: `"success": true`, with the number of terms it
dropped in its `message`, or `"success": false` when it gave up, with the reason. It then
changed nothing, and a script can ask again later.

A dataset that is written to all the time needs no cron job either. When it has had no minute
without writes for a day, the server compacts it beside the writes; with a window, half of the
window without such a minute is enough. `compactionWaits` in `/$/stats/kg` says what a dataset
that is due waits for, and until when at the latest. Very large updates that follow each other
without a pause can make a compaction give up. The server then tries again later. If it keeps
giving up, pause the writes for a while, or stop the server and run `tripletrail store compact`
(below).

The syntax checks the Fuseki UI calls are there too, under `/$/validate/` (`query`, `update`,
`data`, `iri` and `langtag`):

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' -X POST 'http://localhost:7878/$/compact/kg'
curl -s 'http://localhost:7878/$/validate/query' \
  --data-urlencode 'query=SELECT * { ?s ?p }' | grep -o '"parse-error-line":[0-9]*'
curl -s 'http://localhost:7878/$/validate/langtag?langtag=nl-BE' | grep -o '"valid":[a-z]*'
```

<!-- test: output -->
```text
202
"parse-error-line":1
"valid":true
```

Like TDB2, TripleTrail keeps the terms a delete leaves behind: a label replaced by another
stays in the dictionary. `tdb2.tdbcompact` drops them from a database no server has open, and
so does `tripletrail store compact`. It writes the dataset again with only the terms its data
still uses; the answers are the same, and a crash leaves the dataset as it was. Here on a copy
of the network loaded offline, whose station labels are deleted:

<!-- test: run -->
```sh
tripletrail load --location offline --dataset kg network.ttl
tripletrail update --location offline --dataset kg \
  --update 'DELETE WHERE { ?s <http://www.w3.org/2000/01/rdf-schema#label> ?label }'
tripletrail store compact --location offline --dataset kg | grep -o '[0-9]* of [0-9]* terms dropped'
```

<!-- test: output contains -->
```text
11 of 108 terms dropped
```

`tripletrail disk-usage` shows how many terms are dead before you run it. A dataset whose files
an older release wrote is refused: run `tripletrail store upgrade` first, which keeps a restore
point for `store rollback`, then compact it.

### RDF Patch

Fuseki's patch service is at `/kg/patch`. It takes an RDF Patch, the format `tripletrail diff
--format rdf-patch` writes, and applies it as one update, all of it or nothing:

<!-- test: file change.rdfp -->
```text
TX .
PA "ex" <https://example.org/rail#> .
A ex:station-new a ex:Station .
A ex:station-new ex:name "Nieuw station"@nl .
TC .
```

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:7878/kg/patch \
  -H 'Content-Type: application/rdf-patch' --data-binary @change.rdfp
curl -s http://localhost:7878/kg/sparql -H 'Accept: text/csv' \
  --data-urlencode 'query=SELECT (COUNT(*) AS ?stations) WHERE { ?s a <https://example.org/rail#Station> }'
```

<!-- test: output -->
```text
200
stations
11
```

### Custom functions

Fuseki adds functions and property functions with Java code. In TripleTrail a function is a
SPARQL query, declared with SHACL-AF as an `sh:SPARQLFunction` and called by its IRI in any
query; see [chapter 6](06-validation-and-reasoning.md#your-own-functions). Spatial, text and path functions that
Jena gives as property functions are built in.

## Small differences

Where the SPARQL standard and Fuseki differ, TripleTrail does as Fuseki does: an update is
answered `200`, a Graph Store `POST` without `?graph` adds to the default graph, and `NOW()`
is the server's local time with its offset. `MIN` and `MAX` over values of different kinds
pick the value Jena picks: plain strings come before numbers, and of equal numbers the one
written last in text order wins, so `MAX` of `3.0`, `3` and `3.0e0` is `3.0e0`:

<!-- test: run -->
```sh
curl -s http://localhost:7878/kg/sparql -H 'Accept: text/csv' \
  --data-urlencode 'query=SELECT (MIN(?v) AS ?min) (MAX(?v) AS ?max) WHERE { VALUES ?v { "3" 2.50 3.0 3 3.0e0 } }'
```

<!-- test: output -->
```text
min,max
3,3.0e0
```

A division of decimals or integers, and `AVG`, keep the digits Jena keeps: the exact quotient
when it ends, and otherwise 24 digits after the point, rounded half to even. Arithmetic on such
a quotient reads it at 18 digits after the point, the precision TripleTrail computes decimals at:

<!-- test: run -->
```sh
curl -s http://localhost:7878/kg/sparql -H 'Accept: text/csv' \
  --data-urlencode 'query=SELECT (2 / 3 AS ?third) (1 / 8 AS ?eighth) (AVG(?v) AS ?avg) WHERE { VALUES ?v { 1 1 2 } }'
```

<!-- test: output -->
```text
third,eighth,avg
0.666666666666666666666667,0.125,1.333333333333333333333333
```

A product of decimals is exact, as Jena's is, also when it has more than 18 digits after the
point:

<!-- test: run -->
```sh
curl -s http://localhost:7878/kg/sparql -H 'Accept: text/csv' \
  --data-urlencode 'query=SELECT (0.1234567891 * 0.123456789 AS ?product) WHERE {}'
```

<!-- test: output -->
```text
product
0.0152415787625361999
```

Casts and comparisons follow XSD as Jena and Oxigraph do: a cast from a string ignores
spaces at its ends, `false < true`, February 29 is a valid `xsd:gMonthDay`, and `IN ()` is
false without looking at its left side, even when that is an error. A number outside the range
of its type (`"300"^^xsd:byte`) is ill-typed, so arithmetic on it is an error, and only `INF`,
`-INF` and `NaN` spell the special doubles (`xsd:double("infinity")` is an error):

<!-- test: run -->
```sh
curl -s http://localhost:7878/kg/sparql -H 'Accept: text/csv' \
  --data-urlencode 'query=PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> SELECT (xsd:integer(" 12 ") AS ?int) (false < true AS ?less) (xsd:gMonthDay("--02-29") AS ?day) ((1/0) IN () AS ?in) ("300"^^xsd:byte + 0 AS ?byte) WHERE {}'
```

<!-- test: output -->
```text
int,less,day,in,byte
12,true,--02-29,false,
```

`GROUP_CONCAT` over a sub-select with `ORDER BY` joins the values in the order of its rows:

<!-- test: run -->
```sh
curl -s http://localhost:7878/kg/sparql -H 'Accept: text/csv' \
  --data-urlencode 'query=SELECT (GROUP_CONCAT(?stop; SEPARATOR=" > ") AS ?route) WHERE {
  { SELECT ?stop WHERE {
      VALUES (?km ?stop) { (30 "Leuven") (0 "Brussels") (75 "Liège") }
    } ORDER BY ?km }
}'
```

<!-- test: output -->
```text
route
Brussels > Leuven > Liège
```

Without the `ORDER BY`, the order is open, and TripleTrail mostly sorts the texts.

`ORDER BY` over dates and times with and without a timezone reads a value without one as UTC,
as Jena's F&O comparison does, where XSD would leave `2020-01-01T03:00:00` and
`2020-01-01T02:00:00+02:00` unordered; values at the same instant come in the order of their
text:

<!-- test: run -->
```sh
curl -s http://localhost:7878/kg/sparql -H 'Accept: text/csv' \
  --data-urlencode 'query=PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
SELECT ?v WHERE {
  VALUES ?v { "2020-01-01T03:00:00"^^xsd:dateTime "2020-01-01T02:00:00+02:00"^^xsd:dateTime
              "2020-01-01T00:00:00Z"^^xsd:dateTime "2020-01-01T00:00:00"^^xsd:dateTime }
} ORDER BY ?v'
```

<!-- test: output -->
```text
v
2020-01-01T00:00:00
2020-01-01T00:00:00Z
2020-01-01T02:00:00+02:00
2020-01-01T03:00:00
```

A `FILTER` is stricter, also in Jena: a time without a timezone and one with it that are less
than 14 hours apart have no order, so the comparison has no value and the row is left out,
whichever way it is written. This happens easily with local times and `NOW()`, which has a
timezone. `ADJUST` gives the times that have none a timezone, and leaves the instant of the others
as it is. `PT1H` is one hour east of UTC, and `PT0S` is UTC:

<!-- test: run -->
```sh
curl -s http://localhost:7878/kg/sparql -H 'Accept: text/csv' \
  --data-urlencode 'query=PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
SELECT ?t (?t > ?now AS ?plain) (ADJUST(?t, "PT1H"^^xsd:dayTimeDuration) > ?now AS ?adjusted) WHERE {
  VALUES ?now { "2026-12-26T06:00:00Z"^^xsd:dateTime }
  VALUES ?t { "2026-12-25T06:00:00"^^xsd:dateTime "2026-12-26T06:30:00"^^xsd:dateTime
              "2026-12-26T08:00:00"^^xsd:dateTime "2026-12-27T08:00:00"^^xsd:dateTime }
}'
```

<!-- test: output -->
```text
t,plain,adjusted
2026-12-25T06:00:00,false,false
2026-12-26T06:30:00,,false
2026-12-26T08:00:00,,true
2026-12-27T08:00:00,true,true
```

When a comparison has no value for this reason, the answer has a `TripleTrail-Warning` header, the
server's log has the same line, and the Query page shows it above the results.

Language tags come back as Fuseki gives them, in the usual form of RFC 5646, however the data
writes them: `en-GB`, `zh-Hant-TW`. `LANG()` gives that form too, so compare with `"en-GB"`, or
use `langMatches`, which ignores case:

<!-- test: run -->
```sh
curl -s http://localhost:7878/kg/sparql -H 'Accept: text/csv' \
  --data-urlencode 'query=SELECT (LANG(?v) AS ?lang) (LANG(?v) = "en-gb" AS ?lower) (langMatches(LANG(?v), "en-gb") AS ?matches) WHERE { VALUES ?v { "colour"@en-gb } }'
```

<!-- test: output -->
```text
lang,lower,matches
en-GB,false,true
```

Integers may be larger than 64 bits, a string with a language tag is true in a `FILTER` when it
is not empty, a comparison with `NaN` is false, and `SUBSTR` rounds its numbers:

<!-- test: run -->
```sh
curl -s http://localhost:7878/kg/sparql -H 'Accept: text/csv' \
  --data-urlencode 'query=PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
    SELECT ("18446744073709551615"^^xsd:unsignedLong + 1 AS ?next) (IF("x"@en, 1, 2) AS ?label)
           ("NaN"^^xsd:double < 1 AS ?nan) (SUBSTR("hello", 1.5, 2.6) AS ?part) WHERE {}'
```

<!-- test: output -->
```text
next,label,nan,part
18446744073709551616,1,false,ell
```

A few things differ on purpose:

- `LOAD <address>` is not run: the server fetches nothing for an update, and answers 400. As
  SPARQL has it, `LOAD SILENT` answers 200 all the same, and loads nothing, so change the
  scripts that use it. Fetch the file and send it to the Graph Store instead (`PUT` replaces the
  graph, `POST` adds to it), or load it with `tripletrail load`:

  ```sh
  curl -sL https://example.org/stations.ttl | curl -X PUT -H 'Content-Type: text/turtle' \
    --data-binary @- 'http://localhost:7878/kg/data?graph=https://example.org/stations'
  ```

- Typed literals keep the form they were loaded in (`"100.0"` stays `"100.0"`), while
  comparisons and arithmetic go by value.
- Integers are computed with up to 128 bits, so from -170141183460469231731687303715884105728
  to 170141183460469231731687303715884105727; Fuseki has no limit. A larger one is stored,
  returned and `isNumeric`, but arithmetic with it is an error and it sorts as text. A decimal
  goes up to about 1.7 × 10^20, and so does an integer that is divided or computed with a
  decimal.
- Without a property, `text:query` searches every indexed label property, not only
  `rdfs:label`, and scores are BM25 scores, not Lucene's.
- `SUM` and `AVG` of stored `xsd:double` values, however they are written (`"0.1"^^xsd:double`
  or Turtle's short form `1.0E-1`), are computed exactly and rounded once, so they don't
  depend on the order of the rows. Fuseki rounds after each addition, so its last
  digit can differ: ten payments of `0.1` sum to `0.9999999999999999` there, and to `1` here.

<!-- test: file payments.ttl -->
```turtle
@prefix ex: <https://example.org/pay#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:p0 ex:amount "0.1"^^xsd:double . ex:p1 ex:amount "0.1"^^xsd:double .
ex:p2 ex:amount "0.1"^^xsd:double . ex:p3 ex:amount "0.1"^^xsd:double .
ex:p4 ex:amount "0.1"^^xsd:double . ex:p5 ex:amount "0.1"^^xsd:double .
ex:p6 ex:amount 1.0E-1 . ex:p7 ex:amount 1.0E-1 .
ex:p8 ex:amount 1.0E-1 . ex:p9 ex:amount 1.0E-1 .
```

<!-- test: run -->
```sh
tripletrail query --data payments.ttl --format csv \
  --query 'PREFIX ex: <https://example.org/pay#>
           SELECT (SUM(?a) AS ?total) (AVG(?a) AS ?average) WHERE { ?p ex:amount ?a }'
```

<!-- test: output contains -->
```text
total,average
1,0.1
```

### Answers that differ from Fuseki

TripleTrail is compared with Apache Jena 6.4.0 on hundreds of random queries and updates, and on
every function with values of every kind. The answers are the same but for the ones here, where
Jena's depends on how the query is written, or is not what SPARQL says.

**The order of patterns with a path.** This is one that many queries meet: the classes of a thing
with their superclasses, when the class hierarchy is in a named graph of its own.

<!-- test: file classes.trig -->
```trig
@prefix ex: <https://example.org/rail#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:signal7 a ex:Signal .
ex:shed2 a ex:Shed .
ex:ontology { ex:Signal rdfs:subClassOf ex:Asset . }
```

<!-- test: run -->
```sh
tripletrail query --data classes.trig --format csv \
  --query 'PREFIX ex: <https://example.org/rail#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?thing ?class WHERE {
  ?thing a ?own .
  GRAPH ex:ontology { ?own rdfs:subClassOf* ?class }
} ORDER BY ?thing ?class'
```

<!-- test: output contains -->
```text
thing,class
https://example.org/rail#signal7,https://example.org/rail#Asset
https://example.org/rail#signal7,https://example.org/rail#Signal
```

`ex:Shed` is not in the ontology graph, so the path finds nothing for it. Fuseki also gives
`ex:shed2` with `ex:Shed`, but only when the patterns are in this order. With the `GRAPH` pattern
first, it gives the two rows above, too:

<!-- test: run -->
```sh
tripletrail query --data classes.trig --format csv \
  --query 'PREFIX ex: <https://example.org/rail#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?thing ?class WHERE {
  GRAPH ex:ontology { ?own rdfs:subClassOf* ?class }
  ?thing a ?own .
} ORDER BY ?thing ?class'
```

<!-- test: output contains -->
```text
thing,class
https://example.org/rail#signal7,https://example.org/rail#Asset
https://example.org/rail#signal7,https://example.org/rail#Signal
```

To have the class itself always, ask for it apart, and use `+` for the ones above it. This gives the
same answer on both servers:

<!-- test: run -->
```sh
tripletrail query --data classes.trig --format csv \
  --query 'PREFIX ex: <https://example.org/rail#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?thing ?class WHERE {
  { ?thing a ?class }
  UNION
  { ?thing a ?own . GRAPH ex:ontology { ?own rdfs:subClassOf+ ?class } }
} ORDER BY ?thing ?class'
```

<!-- test: output contains -->
```text
thing,class
https://example.org/rail#shed2,https://example.org/rail#Shed
https://example.org/rail#signal7,https://example.org/rail#Asset
https://example.org/rail#signal7,https://example.org/rail#Signal
```

**The others** are rare in real queries:

| Query | TripleTrail | Fuseki |
|---|---|---|
| `ex:a ex:p* ex:a`, and `ex:a` is in no triple | matches, as SPARQL has it | no match, but `ex:a ex:p* ?x` gives `ex:a` |
| `GRAPH ?g { ex:a ex:p* ?x }`, or with `?` | the named graphs that hold `ex:a`; all of them when none does | every named graph, also those where `ex:a` is only paired with itself |
| `WITH ex:new INSERT { … } WHERE { }`, and `ex:new` does not exist | inserts | inserts nothing, though a `WHERE` with only an `OPTIONAL` does on a TDB2 dataset |
| `?x IN ()` when `?x` has no value | false | an error |
| `"NaN"^^xsd:double > 1`, and `<=` or `>=` between two of `NaN` | false, as in XPath | true |
| `STR()` of a triple term or a blank node | no value | a text |
| `SUBSTR("hello", 0)` | `hello`: positions count from 1 | `hell` |
| `CEIL`, `FLOOR`, `ROUND` and `+` before an `xsd:int` | an `xsd:integer` | an `xsd:int` |
| `"a" + "b"` | an error: use `CONCAT` | `ab` |
| `YEAR()` to `SECONDS()` of a duration | an error | the part of the duration |
| `langMatches("en"@en, "en")` | an error: use `langMatches(LANG(?x), "en")` | true |
| `STRLANG("x", "not a tag")` | an error | a literal with that tag |
| `xsd:integer("7"@en)`, `xsd:integer("2024"^^xsd:gYear)` | an error | a number |
| `xsd:string()` of `01` or `1E20` | the value: `1`, `100000000000000000000` (`STR()` keeps the text) | the text |
| `"2024-04-30T24:00:00Z"^^xsd:dateTime` | the first moment of 1 May | 30 April, hour 24 |
| durations of different kinds, such as `"P1Y"` and `"PT90M"` | compared by their length | an error |

The full table, with backups, blue-green releases and the rest of the admin API, is in
[coming from Fuseki](../server.md#coming-from-fuseki).

Next: [access control](12-access-control.md).
