# Running the TripleTrail server

`tripletrail serve` replaces Fuseki for TripleTrail deployments: SPARQL 1.1 Protocol and Graph Store
Protocol endpoints with Fuseki's URL layout, a Fuseki-compatible admin API under `/$/`, aliases
for blue-green dataset releases, read-only memory-mapped datasets, backups, statistics, and a web
UI. Almost every option is also an environment variable (`tripletrail serve --help` lists them;
`--load` and the `--fx-*` options have none).

## Quick start

```sh
docker run -p 7878:7878 -v tripletrail-data:/data \
  -e TRIPLETRAIL_UPDATE_TOKEN=change-me -e TRIPLETRAIL_ADMIN_TOKEN=change-me-too \
  ghcr.io/matdata-eu/tripletrail
# or, with the tripletrail command installed (see the README):
tripletrail serve --location /data/tripletrail --admin-token "$TOKEN"
```

Open <http://localhost:7878/> for the web UI. Without `--dataset` or `--attach` the server
serves one dataset named `ds`.

A dataset or alias name is up to 200 letters, digits, `_`, `-` and `.`, and does not start
with `.`, so that it is one path segment that no reserved path (`/$/`, `/~/`) takes. The same
check applies whichever way the name comes (#1333): the admin API answers 400, and `serve`
(`--dataset`, `--attach`, `--alias`, `--pack` or the configuration file) and `load --dataset`
stop with a message naming the option, and the file when the name came from it:
`Error: --alias (from tripletrail.yaml or the environment): invalid dataset name "~": …`.

The image is published for linux/amd64 and linux/arm64. Each one carries an SBOM and a
provenance attestation, and is signed with cosign, keyless, by the workflow that built it
(images published before signing began are not). This checks one and reads its SBOM:

```sh
cosign verify ghcr.io/matdata-eu/tripletrail:<tag> \
  --certificate-identity-regexp '^https://github.com/Matdata-eu/tripletrail/.github/workflows/docker.yml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
docker buildx imagetools inspect ghcr.io/matdata-eu/tripletrail:<tag> --format '{{ json .SBOM }}'
```

The release binaries are signed the same way by `release.yml` (see [Check a
download](guide/01-install.md#check-a-download)). The Helm chart is not published: [install it
from a checkout](../deploy/helm/tripletrail/README.md) of a release.

A version tag (`v1.2.3`) publishes `1.2.3`, `1.2` and `latest`. Every merge to `main` publishes `main` and
`sha-<commit>`: the next release as it stands, for trying new features, not for production. Another image can copy the
command out of it: the binary is `/usr/local/bin/tripletrail` (glibc 2.36 or newer), and
`/usr/share/doc/tripletrail` holds `LICENSE`, `NOTICE` and `THIRD_PARTY_LICENSES.md` to copy
with it (see [Ship the command in another image](guide/13-production.md#ship-the-command-in-another-image)).

## Endpoints

Every dataset `{ds}` has these endpoints, at the same paths as on Fuseki, so clients written
for Fuseki or oxigraph-server work unchanged:

- `/{ds}/query` and `/{ds}/sparql`: `GET ?query=`, `POST` form or `application/sparql-query`.
  They take queries only, as on Fuseki: an update is answered 400 as a form and 415 as
  `application/sparql-update`, and the message names `/{ds}/update`. Results as JSON
  (default), XML, CSV, TSV, a text table (`text/plain`, with the columns measured on the first
  1,000 rows) or GeoParquet by `Accept` (or `?format=json|xml|csv|tsv|text|parquet`; `output=`
  is the same parameter);
  CONSTRUCT/DESCRIBE as
  Turtle (default), N-Triples, N-Quads, TriG, RDF/XML, JSON-LD, RDF/JSON (`application/rdf+json`), TriX
  (`application/trix`), RDF Thrift (`application/rdf+thrift`), RDF Protobuf
  (`application/rdf+protobuf`) or RDF4J's binary RDF (`application/x-binary-rdf`), by `Accept` or
  `?format=turtle|nt|nq|trig|rdfxml|jsonld|rdfjson|trix|thrift|protobuf|brf`. An `Accept` that names
  only types the server does not write gets the default format, as on Fuseki; with `*/*;q=0` in
  it, and for an unknown `?format=`, the answer is 406. An ASK as CSV is Fuseki's `_askResult`
  header and the value. `DESCRIBE` gives the triples of the resource in the default graph and in
  every named graph that the caller may read, each once; `FROM` and `FROM NAMED` limit it to
  their graphs. RDF/XML writes a
  predicate as an element, so data with a predicate that does not end in an XML name (such as
  `http://example.com/12`) answers 406 with that predicate, or is cut off when part of the
  answer is already sent. JSON-LD is
  `application/ld+json`: `application/json` asks for a SELECT's results only. SELECT results also
  come as Jena's Thrift (`application/sparql-results+thrift`) and Protobuf (`application/sparql-results+protobuf`),
  or `?format=thrift|protobuf`; an unbound value is `UNDEF`. A syntax error, or a wrong
  parameter of one of TripleTrail's own services (`path:`, `pgr:`, `window:`, `st:`), is answered
  400 with the reason. A syntax error gives its line and column and names the mistake where it
  can: an undeclared prefix, a triple pattern without its object, an unknown keyword, a string,
  IRI or `{` not closed, a variable of the `SELECT` that is neither in the `GROUP BY` nor in an
  aggregate, an update sent as a query (`error at 1:22: unknown prefix foo: in
  foo:bar; declare it with PREFIX foo: <…>`). Otherwise it names the token the parser stopped
  at and the keywords it expected there.
- `/{ds}/update`: `POST` form or `application/sparql-update`. `/{ds}` takes queries and updates.
  `/{ds}` also takes the Graph Store requests of `/{ds}/data` (below), as on Fuseki, whose Java
  client sends everything there: a `POST` of RDF, `PUT`, `DELETE`, and a `GET` with `?default` or
  `?graph=`. A `GET` of `/{ds}` alone is the service description, unless `Accept` names a format
  of quads first (TriG, N-Quads, TriX, RDF Thrift, RDF Protobuf or binary RDF): that fetches the dataset.
  An update that succeeds answers 200 with Fuseki's page. It says what it changed in the headers
  `TripleTrail-Added` and `TripleTrail-Removed`, the quads added and removed (#1521). With `Accept:
  application/json`, the body is `{"added": n, "removed": m}` instead of the page. The counts are
  net, over all the operations of the request, as in the [audit log](enterprise.md#audit-log): a
  quad removed and added again is neither, and one added that was there already is not counted. The
  quads that a [kept entailment](validation-and-reasoning.md#rdfs-entailment) (`--rdfs`, `--owl-rl`)
  adds or removes because of the update are counted too, since they change in the same transaction.
  They cost nothing measurable: the transaction already holds them. A caller who may not read the
  whole dataset gets no headers and `{}`: one who reads some graphs only, appends only, or is under
  row rules. Otherwise a 0 would tell them that a quad they cannot read is there. A dataset on
  Oxigraph's store does not report counts either.
- Values for variables (#1522): a parameter `$name` of a query or an update, in the query string
  or the form (`POST` of `application/sparql-query` or `-update` takes it in the query string),
  binds `?name` to one term in N-Triples syntax: an IRI `<…>` or a literal (`"Ann"`,
  `"42"^^<http://www.w3.org/2001/XMLSchema#integer>`, `"Gare"@fr`). This is how a client
  passes a user's text into a query without writing it into the query: the term is parsed,
  never pasted, so quotes, backslashes, line breaks or `}` in it stay inside the literal. The
  variable is replaced by its value wherever the query reads it, selected or not (`SELECT
  (COUNT(*) AS ?n) WHERE { ?s ex:name ?name }` with `$name="Ann"`), and a selected one
  returns it; a sub-select that does not select it has its own `?name`. In an update the
  value goes into the `DELETE`/`INSERT` templates and the `WHERE`, before graph access is
  checked, so `GRAPH ?g` in a template with `$g=<…>` writes that graph only if the caller may.
  RDF4J and GraphDB take the same parameters; on the [RDF4J API](#rdf4j-rest-api) the value also
  reaches such a sub-select, as it does there. A `400` names the parameter when its variable
  is not in the query or update (a sub-select's own does not count), when the query binds it
  itself (`BIND … AS ?name`), when it is given twice, or when its value is not one IRI or
  literal (a blank node is refused: its label means nothing to the server). `/{ds}/explain`,
  `/{ds}/why-empty` and RDF Patch take none.
- `/{ds}/data`: Graph Store Protocol. `?graph=<iri>` or `?default` for one graph, nothing for
  the whole dataset (N-Quads/TriG/JSON-LD/TriX/Thrift/Protobuf/binary RDF). Besides Oxigraph's formats it reads
  and writes Jena's RDF/JSON (`application/rdf+json`, one graph), TriX (`application/trix`),
  RDF Thrift (`application/rdf+thrift`) and RDF Protobuf (`application/rdf+protobuf`), and
  RDF4J's binary RDF (`application/x-binary-rdf`), the
  last four for a graph or the dataset, by `Content-Type`, `Accept` or
  `?format=rdfjson|trix|thrift|protobuf|brf`. Such a document is read whole before it is loaded.
  Relative IRIs in a body are resolved against `?base=<iri>` (#2254), else against the IRI of
  the graph it goes to; without either a body that has them is answered `400`.
  A JSON-LD document must hold its `@context`: one that names a remote context (`"@context":
  "https://schema.org/"`) is answered `400` with the context's address, as TripleTrail does not
  fetch it (#1768). Put the context in the document, or convert it to Turtle or N-Triples first.
  The same holds for every other place that reads JSON-LD, such as `tripletrail load` and
  `convert`.
  Jena's binary formats are read in every form Jena writes (prefix names, the value forms of
  numbers, repeated terms) and written in full terms, one row a triple as it comes: triple
  rows for the default graph, quad rows for a named one. TriX is written as it comes too, a
  `<graph>` each time the graph changes. RDF/JSON groups by subject, so it is built in memory
  and holds at most 1,000,000 triples; a larger graph asks for another format. Decimals in
  Jena's binary formats are read with a scale of at most 1,000 digits. `GET`, `PUT` (replace), `POST` (append; bulk load, the
  fastest way to write millions of triples), `DELETE`. `/{ds}/get` is read only. An upload is
  parsed in full before anything is written, so a body with a syntax error is answered with
  400 and changes nothing (`PUT` does not empty the graph). A triple term nested more than 128
  levels deep is such an error, in every format (in Thrift, Protobuf and binary RDF, more than 64), and so
  are other values nested deeper than the parser of the format goes: 128 levels in JSON-LD,
  1,024 elements in RDF/XML, and 65,536 lists or blank nodes in Turtle and TriG.
  A name longer than 256 bytes counts each time it is written out in full, from a prefix, a base
  address, a JSON-LD context or a subject given once (and so does a value that binary RDF gives
  once and refers to): past 32 MiB and 16 times the size of the
  body, the body is refused with 400 too. The same holds for the text of a query or an update.
  Files that you load yourself (`tripletrail load`, `query --data`, `serve --load`, a restore) have
  no such limit, except RDF/JSON and TriX files, which are read whole: write one that is refused as
  Turtle or N-Triples.
  A request that runs longer than its timeout, or whose client leaves, stops while its body is
  parsed too. `--max-upload` (bytes) caps its size.
  It may be gzipped, sent with `Content-Encoding: gzip` (see **Body limits** below).
  An upload of up to 100,000 quads is one transaction: a `PUT` replaces the graph at once
  (readers never see it empty), and the spatial index and cached counts are updated rather
  than rebuilt. So is a `PUT` of up to 1,000,000 quads that replaces a graph holding quads on
  the tripletrail store (#508): only the quads it changes are written, so the map's warm-up
  after it re-reads only the features they touch. Replacing one of RINF's countries (676,000
  quads) with one triple more takes 2.4 s instead of 3.3 s bulk-loaded, and the server holds
  828 MB at its peak instead of 616 MB (the graph's old and new quads). A larger upload, or a
  larger one into a new or empty graph (where a bulk load of 676,000 quads takes 1.7 s and
  355 MB, against 2.3 s and 557 MB as one transaction), or one on Oxigraph's store, is
  bulk-loaded. Each upload's blank nodes are its own, as on
  Fuseki: `_:b1` in two uploads (or in two parts of a multipart upload) is two blank nodes.
- A `GET` of `/{ds}/query`, `/{ds}/sparql`, `/{ds}/update` or `/{ds}` without a query or
  update returns the [SPARQL 1.1 Service Description](https://www.w3.org/TR/sparql11-service-description/)
  (Turtle by default, or any RDF format by `Accept`): the languages, result and input
  formats, every extension function and aggregate the engine registers, the built-in SERVICEs
  (`pgr`, `st`, `path`, `window`: each an `sd:Service` of its own that supports SPARQL 1.1
  Query), and the named graphs. SPARQL Update is among the languages of `/{ds}/update` and
  `/{ds}` only, and not when the dataset is read-only. It passes the W3C Service Description tests. It is generated from the engine's registries, so new
  functions appear without anyone writing them down. A browser (`Accept: text/html`) is sent
  to the UI.
- `/.well-known/void` (every dataset) and `/{ds}/void`: [VoID](https://www.w3.org/TR/void/)
  descriptions with the dataset's size, distinct subjects, properties and objects, a class
  partition (instances per class), a property partition (triples, distinct subjects and
  objects per property) and one subset per graph. The numbers come from the counts kept with
  the indexes and are computed once per version of the data (a few ms at 1M triples); while
  writes not yet folded into the indexes are under 1 % of the store they are left out.
  MatGUI reads these for its dataset overview and its class and property autocompletion.
- `/{ds}/examples`: the dataset's example queries and default query text as JSON,
  `{"examples": [{"title", "query"}], "defaultQuery"}` (`defaultQuery` is null without
  `--default-query`), for anyone who may read the dataset. The Query page reads it; see
  [Branding](#branding).
- `/.well-known/dcat`: a [DCAT-AP](https://semiceu.github.io/DCAT-AP/) catalog for data
  portals (data.europa.eu and others harvest DCAT). The catalog `<{origin}/#catalog>` lists
  each dataset as a `dcat:Dataset` (the node of its VoID description), with two
  distributions, its SPARQL endpoint (`/{ds}/void#sparql`) and an N-Quads dump
  (`/{ds}/void#dump`, downloaded from `/{ds}/get?format=nquads`), and its
  endpoint as a `dcat:DataService` (`dcat:endpointURL`, `dct:conformsTo` SPARQL 1.1
  Protocol). `--catalog FILE` (`TRIPLETRAIL_CATALOG`) adds what the server cannot know: a
  Turtle file whose relative IRIs resolve against the server's URL, `<#catalog>` for the
  catalog and `<kg/void#dataset>` for the dataset `kg` (an alias stands for the dataset it
  names). A title or description given there replaces the generated one; without them the
  catalog and each dataset still get both, as DCAT-AP requires. What the file says about a
  distribution (`<kg/void#dump> dct:license …`) or the endpoint (`<kg/sparql>`) is served
  with its dataset. Only what the catalog and the datasets the caller may list lead to is
  served, and no IRI under a dataset it may not list (`/{ds}/…`), so a hidden dataset's
  record never shows. A `Host` that gives no IRI is `400`. The file is checked when the server starts.
  Its titles and descriptions also show on the web UI's Datasets page and in `/$/datasets`.
- `/{ds}/explain`: evaluates a query and returns its plan with row counts and timings per
  operator, and what the spatial rewrite did, as JSON.
- `/{ds}/why-empty`: says why a query (`query`, as `/{ds}/query` takes it) has no results
  (#724), as JSON: `{"hasResults": false, "hints": [{"kind", "pattern", "message",
  "suggestion", "examples"}]}`. Each triple pattern is tried again on its own, then the
  patterns of a group joined one by one (at most 16), then each `&&` condition of a `FILTER`
  or `HAVING` whose patterns have rows, as small probe queries with a `LIMIT`. The kinds:
  `predicate-unknown` (with the nearest predicate in the data: the same local name in another
  namespace or case, or at most two edits away), `predicate-other-graph` (only in named
  graphs the query doesn't read), `literal-type` and `literal-language` (the same text with
  another datatype or language tag), `object-not-found` (with the predicate's values),
  `swapped` (subject and object), `join-empty` (the shared variables, with the kinds of
  values on each side) and `filter-never-true`. A routing call (`SERVICE
  <http://w3id.org/tripletrail/pgr>`) without rows says why itself (#2235): `edges-empty` (its
  edges query gives none, and that query is then tried like the rest), `start-not-in-network`,
  `end-not-in-network` and `via-not-in-network` (a vertex that is not the `?source` or `?target`
  of any edge, with a few that are), and `no-way-between` (both are in the network). The probes run as the caller's queries do,
  with its graph grants and row rules and the query timeout (`503` past it), so the hints never name what the
  caller may not read. A query to `/{ds}/query` runs none of this. `hasResults` is true, with
  no hints, when the query does have results.
- `POST /{ds}/shacl`: validates the dataset against shapes in the body, as Fuseki's SHACL
  service does (see [SHACL service](#shacl-service)).

### Query hints

When the planner picks a bad plan, `#pragma tt.…` comment lines in a query or update change
how that request runs (#238). Other engines read them as comments.

| Hint | Effect |
|---|---|
| `#pragma tt.optimizer off` (or `tt.join-order fixed`) | Join the patterns in the written order: no join reordering, and no planning of `EXISTS` patterns. |
| `#pragma tt.spatial-rewrite off` | Evaluate GeoSPARQL filters and joins as written, without the spatial index. |
| `#pragma tt.range-rewrite off` | Evaluate numeric, date and date-time range `FILTER`s without the range index. |
| `#pragma tt.id-rewrites off` | Evaluate counts and rows without the shortcuts on term ids. These shortcuts order their own joins, so a `COUNT` keeps its order under `tt.optimizer off` unless this hint is given too. A request with more than 30 `REGEX` and `REPLACE` runs as with this hint. |
| `#pragma tt.equality-rewrite off` | Evaluate a `FILTER(?a = ?b)` between parts of the pattern that share no variable as written, testing every pair of their rows, instead of joining the parts on the values' key. |
| `#pragma tt.result-cache off` | The result cache neither answers nor keeps the query. |
| `#pragma tt.executor ids` (or `spareval`) | Which executor answers the query, over `--executor`: `ids` answers a `SELECT` or `CONSTRUCT` whose pattern runs on term ids straight from the id tables; `spareval` hands it to the evaluator. `/{ds}/explain` says which one did under `executor`. |
| `#pragma tt.timeout 30s` | The request's timeout (`500ms`, `2m`, or seconds), like `?timeout=`, which wins when both are given. Never more than the server's or the dataset's timeout. |

The answers stay the same; only the work done changes. A query with one of the first six
hints, or `tt.executor`, is neither answered from nor kept in the result cache, so timing it
measures the work.
Hints are read from comments only: a `#pragma` line inside a string literal is data. An unknown `tt.` hint, or a bad
value, is answered with 400. Another engine's `#pragma` lines are ignored. `/{ds}/explain`
lists the hints in force under `hints`. `--log-requests` and the slow query log write them
with the request (`hints`), so you can find the queries the planner gets wrong.

Blazegraph's query hints, written as triples in `hint:` (`<http://www.bigdata.com/queryHints#>`)
as Wikidata queries do, are taken out of the query before it runs, so they never match data.
`hint:Query hint:optimizer "None"` (also on `hint:Group`, `hint:SubQuery` or `hint:Prior`) is
`#pragma tt.optimizer off`; the other hints (`hint:runFirst`, `hint:analytic`, …) are ignored.
They are taken out everywhere in the query, `EXISTS` included, except inside `SERVICE`: the
other endpoint gets them. So a triple pattern with a `hint:` subject and predicate never
matches stored triples.
Virtuoso's `DEFINE` clauses before the prologue are taken out as well: `DEFINE
sql:select-option "order"` is `#pragma tt.optimizer off`. An `input:` one (`input:inference`,
`input:default-graph-uri`) would change the answers, so it is answered with 400; the others
are ignored.

With one dataset, the paths work without `/{ds}` too. Under `/{ds}` there are also
[OGC API Features](#ogc-api--features) (`/{ds}/ogc`), [vector tiles](#vector-tiles), a [REST API](#rest-api-json-ld) (`/{ds}/api`), [GraphQL](#graphql) (`/{ds}/graphql`),
[describe pages](#describe-pages) (`/{ds}/describe`), the [RDF4J REST API](#rdf4j-rest-api), and
with `--mcp` an [MCP endpoint](#mcp) for AI agents (`/{ds}/mcp`).

### Main options

A command that fails prints one line, `Error: ` and what failed, to standard error and exits with
status 1. The line names the file or address: `Error: missing.ttl does not exist`,
`Error: cannot listen on 127.0.0.1:7878: address already in use`. A `--location` that is itself a
store of Oxigraph or pyoxigraph is refused, and left as it is.

```sh
tripletrail serve --dataset kg --timeout 600                                  # in memory
tripletrail serve --location /data/tripletrail --dataset kg --dataset rinf      # on disk, two datasets
tripletrail load --location /data/tripletrail --dataset kg kg.nt                 # bulk load offline
# Oxigraph's store instead, on disk in RocksDB (build with --features rocksdb):
tripletrail serve --store oxigraph --location /data/tripletrail --dataset kg
```

- `--timeout` (seconds) cancels queries and updates that run longer, with a 503; a request
  can ask for a shorter one with `?timeout=`, never a longer one. It also bounds what a write of
  up to 100,000 triples leads to in a
  [kept entailment](validation-and-reasoning.md#rdfs-entailment). Query, update and form bodies
  over `--max-body` (16 MiB by default) are answered with 413. Cancellation is checked at each
  store access, while the spatial rewrite plans the query, in the routing algorithms, in the
  sub-selects of the built-in services (`pgr`, `st`, `window`, `path`) and in long-running geo
  functions.
- On Linux, a query also stops when its client closes the connection, whichever path it came by
  (SPARQL, explain, RDF4J, REST, GraphQL, search, MCP), also while its answer is being sent. So
  does an update, as long as it has not started to commit: it then writes nothing, and once it
  commits, it finishes. Connections are looked at four times a second. Behind a reverse proxy
  the server sees only the proxy's connection: nginx and Caddy close it when their client
  leaves, but a query whose proxy keeps it open runs on until `--timeout`, so set one. A client
  that closes only its sending side while it waits is taken for one that left, and gets a 503
  if it still reads: keep the connection open both ways until the answer is in.
  On other systems than Linux only `--timeout` stops a query.
- Once the datasets are open, `serve` builds each one's string ranks (the order of its IRIs
  and strings, which `MIN`, `MAX` and `ORDER BY` on the id executor read; 8 bytes a term, for
  dictionaries of up to 16 million terms; logged as `{ds}: string ranks of N terms in S s`,
  0.14 s for 460,000 terms), then the range indexes of the default graph's properties whose
  objects are mostly numbers, dates or date-times, with up to a million distinct values each
  (#1327; the value-ordered columns that range `FILTER`s and `ORDER BY … LIMIT` read; logged
  as `{ds}: range indexes: N built in S s`, 0.76 s for 3 columns of 4 million offers, after
  which the first such query takes 3 ms instead of 50 to 400 ms; they take at most half the facet indexes' budget, an eighth of the dataset's
  `maxMemory` or of `--memory-limit` (the lower; with neither, of the machine's memory), and
  the columns past it are left to the first query that needs them, logged as
  `…, N left to the first query that needs them (past M MB of memory)`, #1331), and then makes its map in the background, one dataset
  after the other (#92): the map's collections (the profile of the data) and the unfiltered
  facet counts of each, the boxes of the lines a collection draws between two features
  (`tts:lineBetween`, below), then the map search's full-text index (7 s on RINF's eight
  countries), kept in the caches that requests read, so the first visitor does not wait for
  them. The unfiltered counts stay until the next write to the dataset, whatever the
  result cache (`--result-cache-mb`) lets go meanwhile. Each facet query gets the dataset's timeout, as a map request does, and a
  dataset's warm-up at most five minutes in all: the collections left then are made by the
  first request that needs them. The log says `{ds}: map ready: N collections and their facets
  in S s`, or which collections ran out of time, with the facets that failed (a computed facet
  that times out). Then, in five more minutes of their own, it counts each named graph's
  facets as `graph=IRI` asks for them (#478), when the dataset has at most 32 named graphs,
  and keeps them as the unfiltered ones; the log line ends `, and in each of its N named
  graphs`, or says how many it had time for. On RINF's eight countries (14 named graphs, 4
  cores) that took 115 s, and the facets of all 31 collections for one country then answer
  in 10 to 13 ms instead of 4 to 9 s. Before the graphs, it keeps in memory, per collection,
  each feature's values of its facets and the CRS84 box around its geometries (#483), so that
  the facets of a new `bbox` are counted from them rather than with a query per facet: the
  features whose box lies inside the box are in it, those whose box crosses its edge are tested
  on their geometries (`geof:sfIntersects`, kept in memory too, but for features of one point,
  #501), and the counts are made in memory, four collections at a time. On RINF's eight countries this takes the warm-up from about 4 to 6.5
  minutes and the server's memory after it from 1.35 GB (before #478) to 2.3 GB, and the facets
  of all 31 collections in a new box from 1.1 to 6.8 s to 43 to 95 ms (over 40 random boxes,
  38 ms at the median and 52 ms at p95).
  A box the facet index answers no longer counts the whole collection's features and those
  without a geometry, two queries over the collection that its answer does not show (#887).
  An `area` given as a geometry (WKT or an IRI, not `layer:`) is answered from the index the
  same way (#879): the features whose boxes meet the area's box (widened by `dist`) are
  candidates, and the relation is tested on their geometries in memory, as its SPARQL tests it.
  The tests end at the request's timeout with `503`, as the query does.
  The facets of RINF's operational points in a polygon took 4 ms instead of 3.4 s, and those of
  its running tracks within 2 km of a point 10 ms instead of 8.9 s. Under the other filters
  (`q`, a facet's), the features without a geometry, which the facet queries leave out by name,
  are read once for the data version, not for each request: `q=brussel` on the running tracks
  took 23 ms instead of 1.6 s. A
  collection whose geometries are not all in CRS84 gets no boxes in its index, so its box
  filters and tiles take a query each; the `map ready` line then ends `; no boxes in the facet
  index of C (geometries not all in CRS84)`.
  The collections a first screen of the whole network
  draws (`tts:minZoom` 5 or lower, or none) get their index first, lowest zoom first, before
  any facet is counted (#870), so that their tiles leave the query path earlier. The warm-up
  starts no new one of these after a minute (shapes with no `tts:minZoom` put every
  collection here), and the time they take is added to the five minutes of the counts. The log
  then says
  `{ds}: map tiles up to zoom 5 drawn from facet indexes: N of M collections ready in S s`,
  ending `, the others after the facet counts` when the minute ran out before all of them.
  N counts those a tile request indexed meanwhile. The others follow after the counts, lowest
  `tts:minZoom` first. A collection whose facet index
  the five minutes ran out before, or ran out while reading its boxes, is indexed right after,
  in the background, one
  collection at a time and each in at most ten minutes (#643); the log line then ends `; out
  of time for the facet index of C, which is made in the background`, and logs
  `{ds}: facet index of C made in S s` when it is. A tile that finds a collection without its
  index (the warm-up was skipped or cut short) starts the same, once per data version. Until
  then the collection's tiles are read with a query each: on all of RINF (101 graphs), the
  tunnels' tiles, whose geometry is up to three links away, took 2 to 8 s each, empty or not,
  and several GB of memory when asked for together.
  A dataset makes one facet index at a time (#771), whoever makes it: the warm-up, the
  background, or a facet request that found none. Each build reads every feature of its
  collection, so a cold server asked for the facets of 31 collections at once made 31 at
  once and grew by gigabytes; now the others wait, each until its own timeout (a request
  that runs out of time is counted without the index, a background build waits up to its
  ten minutes). The builds' queries are under `--query-memory`, as before.
  The facet indexes of a dataset, with the build running, hold at most a quarter of its
  `maxMemory` or of `--memory-limit`, the lower (#809, #796); with neither, a quarter of the
  machine's memory or of the process's cgroup limit (a container's), the lower (#863). A
  build counts what it holds as it reads (each feature's IRI and values, each distinct
  geometry and its WKT once, however many features share it, roughly) and stops once the indexes kept and it would pass that,
  with the log line `{ds}: The facet index of C needs more than N MB the map's facet indexes
  have left (…)`; the warm-up's line lists it under `facets that failed`. That collection is
  then counted and drawn with queries, as one the warm-up had no time for, and its index is
  not tried again until the budget grows. The estimate leaves out the queries' own working
  memory, so the process's heap can pass it for the time of a build. On OSM Europe (1B
  triples, `--memory-limit 32G`, a 64 GB machine) the indexes of the buildings, roads and
  land use held about 40 GB of heap, which took the page cache the store's files need, and the
  short queries became 2 to 5 times slower (#809); on 11.7M triples of OSM Norway (2.3M
  features), the warm-up's peak heap is 5.5 GB without a limit and 1.5 GB with
  `--memory-limit 2G`, where the land use's index (3.7 GB counted) is left out.
  A collection whose facets or boxes run out of time, or whose geometries are in another
  CRS, keeps being counted with queries. After a load, an update or a change of the shapes, it makes the map again
  once the dataset has kept still for 30 s (#258), and logs `{ds}: after a change, map ready:
  …`, so the first visitor after a nightly load does not wait for the facet counts either
  (on RINF's eight countries, 0.13 s instead of 68 s for the facets of all 31 collections).
  Until then (#438), a request for unfiltered facets is answered the counts of the data before
  the write, with `"stale": true`, and starts the map's warm-up again at once in the
  background; the request after it ends is answered the new counts. One warm-up of a
  dataset runs at a time, whichever started it (#476). Counts with a computed facet that
  timed out are kept too, with its error, as it would time out again on the same data, until
  the collection's facet index is ready: that has its values (#2193). So is
  a new `bbox` alone (#501): each collection keeps its facet index of the data before the write
  until the warm-up has made the new one, and a box is answered from it with `"stale": true`
  (on RINF's eight countries, after a `PUT` of one country's graph: 12 to 37 ms for the
  facets of all 31 collections in a new box, instead of 0.8 to 4 s for the 5 minutes of the
  warm-up). Other filters (a facet's value, `q`, several at once) are tested on the data as it
  is, and the facets they do not narrow are counted over the features they keep in that index
  (#559), with `"stale": true`: a feature the write added is in `features`, but not yet in
  those facets' counts. On RINF's eight countries after a `PUT` of one country's graph, the
  facets of `running-track` filtered by a country take 2.8 s instead of 8.3 s (0.4 s once
  warm): what is left is the filter's own query on the new data, beside the warm-up. The warm-up after a write first brings each index up to date from the one before
  it (#508), before it makes the collections again. The store remembers the quads its last
  64 commits of up to 65,536 quads each added or removed. The warm-up follows each facet's
  pattern, a computed one (`tts:select`) and its `EXISTS` included, and the geometry's ways
  from the feature, and re-reads only the features from which the pattern reaches the end
  of a written quad that hangs off it: for a section of line whose check reads its tracks'
  speeds, the section of a track whose speed changed. A box is answered from the new index
  without `stale` as soon as it is made, its values labelled from the data as it is. When a warm-up
  is over, done, failed or out of its time, what is kept of the data before it is dropped
  (#511): a collection it could not count or index is then counted on the data as it is on
  each request (slow, but current), not answered stale until the next write, and the indexes
  of collections the shapes no longer have give their memory back. On RINF's eight
  countries, after a `PUT` of one country's graph with one triple more or with 1,000 of its
  triples removed, a new box's facets are fresh within 6 s instead of 5 minutes. A facet is
  read again whole when its pattern cannot be followed: a variable that two ways reach (a
  cycle, or one bound in two `OPTIONAL`s), a path that repeats (`*`, `+`), a variable
  predicate, a subquery or `SERVICE`. An index is made whole instead after a bulk load, a
  commit of more quads, a write of a blank node or of `rdfs:subClassOf` and the like, or when
  half of the features changed. Other filtered counts are always counted on the data
  as it is. All this is for callers without row rules or hidden properties. For those who have
  them, counts, features, collections, queryables and styles are made for the data after the
  write, as their rules apply to it, while they wait: they never get `"stale": true`.
  `--no-warm-up`
  (`TRIPLETRAIL_NO_WARM_UP`) leaves all of them to the first query or map request that needs them. A dataset that is not on
  TripleTrail's store keeps no such caches and is skipped.
- `--cors <origin>` (repeatable) allows cross-origin requests from those origins, `--cors`
  alone from every origin. Pages may send `Authorization`, `Content-Type`, `Accept`, `X-API-Key` and
  `TripleTrail-Min-Version`, and
  read `X-Result-Incomplete`, `X-Cache`, `X-Truncated`, `Server`, `TripleTrail-Violations`,
  `TripleTrail-Warning`, `TripleTrail-Version`, `TripleTrail-Replicas` and
  `TripleTrail-Tile-Version` from answers. Every answer
  carries `Server: TripleTrail/<version>`, which names the engine so that query tools can
  recognise it: MatGUI's Explain view (from 6.15.0) and YASGUI's explain plugin (from 1.1.0)
  then ask `/{ds}/explain` for the plan.
- `--union-default-graph kg,build` (or `*`, `TRIPLETRAIL_UNION_DEFAULT_GRAPH`;
  `unionDefaultGraph=true` when creating a dataset over the admin API) makes the default graph
  of queries and updates the union of all graphs, as Fuseki's `tdb2:unionDefaultGraph`: rules
  without `USING` read every source graph. Inserts without `GRAPH` still go to the real default
  graph, and `FROM` / `USING` keep their own dataset, also for the `st:`, `window`, `path` and
  `pgr` services. Without them these services read the union too, including the `tt:edgeQuery` of a named network stored in a
  named graph (#861). `COPY`, `MOVE` and `ADD DEFAULT TO <g>`
  take the stored default graph, not the union, as Fuseki does. `COPY`, `MOVE` or `ADD` of a
  named graph that does not exist (one without triples) answers 400 and changes nothing; with
  `SILENT` it does nothing, so the target keeps its triples, as on Fuseki. `DROP` of a graph
  that does not exist and `CREATE` of one with triples do nothing, with or without `SILENT`, so
  `DROP GRAPH <g> ; INSERT DATA …` works on its first run; `CLEAR` of a missing graph answers 400. As in Jena,
  `<urn:x-arq:DefaultGraph>` names the stored default graph, with or without the union (#706): in
  `FROM`, `FROM NAMED` and `GRAPH` of a query (where `GRAPH ?g` binds `?g` to it when
  `FROM NAMED` names it, and otherwise lists only the named graphs), in `default-graph-uri` and
  `named-graph-uri`, in an update's `USING`, and in a policy's `sg:readGraph`, which a caller
  needs to read it by that name. A `GRAPH ?g` bound to it by `VALUES` or `BIND` reads it too,
  but not a name computed at run time (`IRI(…)`). Queries that name it are answered by the
  general evaluator, without the id-level shortcuts below; on the Oxigraph store (`--store oxigraph`) it is an
  ordinary graph name. Queries on the union
  keep the id-level shortcuts (counts from the indexes, joins on ids): on a store with named
  graphs they read every graph and skip the copies of a triple in later graphs (#808). The
  copies are found by one scan of the store, made by the first query whose triple patterns
  match at least an eighth of the quads, and then kept up to date by each write from the
  subjects it changed. Lookups and other queries without groups, `MINUS`, `FILTER` or `ORDER
  BY` never wait for them. Until they are found, and past 4 million copies, queries on the
  union go to the generic evaluator, which is correct but can be several times slower. The
  copies count in the dataset's memory as `unionCopies`.
- `--update-token <token>` makes writes (updates, and `POST`/`PUT`/`DELETE` on `/{ds}/data`)
  need `Authorization: Bearer <token>` (or the admin token); queries stay open.
- `--open` (`TRIPLETRAIL_OPEN`) serves an address other machines reach although writes or
  admin calls need no token, with one warning naming what is open. Without it, such a server
  refuses to start; see [running it in production](#running-it-in-production).
- `--network-cache-mb` (2048 by default, 0 for no limit) caps the memory of routing networks
  built from inline edge sub-selects, and of the filtered graphs of every network
  (`tt:constraint`, `tt:shapes`, `tt:vehicle`); past it the least recently used are dropped.
  Named networks (`tt:network`) are always kept; their filtered graphs are not.
- `--result-cache-mb` (256 by default, 0 turns it off) keeps the results of repeated `SELECT`
  and `ASK` queries per dataset, answered again without evaluating until the next write. The
  `X-Cache` response header says `HIT`, `MISS` (evaluated, kept if it fits in a quarter of
  the budget) or `BYPASS` (not cached: `RAND`, `NOW`, `UUID`, `STRUUID`, `BNODE`, a `SERVICE`
  other than TripleTrail's own, a user-defined function that is not inlined,
  `CONSTRUCT`/`DESCRIBE`, or Oxigraph's store). In the library,
  `Engine::set_result_cache` (off by default).
- `--executor` (`TRIPLETRAIL_EXECUTOR`, `ids` by default) picks what answers a `SELECT`
  or `CONSTRUCT` whose pattern runs on term ids (#11). `ids` answers it straight from the id tables (triple
  patterns, joins, `OPTIONAL` (with a filter inside, also on values of the left side), `MINUS`, `UNION` (after a `VALUES` block or other parts, each branch, its joins and paths included, is looked up from their rows, #746, #987), `FILTER (NOT) EXISTS` (also with filters and nested `EXISTS` inside, and a filter on values of the outer row), the filters on ids (with the effective boolean value of a column, `FILTER(?ok)`),
  `BIND` and `SELECT (expr AS ?v)` of copies, constants, arithmetic with division, `ABS`, `CEIL`, `FLOOR`, `ROUND`, casts to `xsd:integer`, `xsd:decimal`, `xsd:string`, `xsd:boolean`, `xsd:double`, `xsd:float`, `xsd:dateTime`, `xsd:date` and `xsd:time`, `IF`, `COALESCE`, `STR`, `CONCAT`, `IRI`, `STRLANG`, `STRDT`, `REPLACE`, `UCASE`, `LCASE`, `STRLEN`, `SUBSTR`, `STRBEFORE`, `STRAFTER`, `LANG`, `DATATYPE`, `isIRI`, `isBlank`, `isLiteral`, `MD5`, `SHA1`, `SHA256`, `SHA384`, `SHA512` and `ENCODE_FOR_URI`, `geof:dimension`, `geof:geometryType`, `geof:isEmpty`, `geof:metricLength` and `geof:metricArea` of a variable, on the store's parsed geometries (#1692), any other expression of the values alone (`TZ`, date-time and duration arithmetic, `IF` on a language, …) with the evaluator's own code, also as filters (not `NOW`, `RAND`, `UUID`, `STRUUID`, `BNODE`, `IRI`, `EXISTS` or other custom functions), filters comparing or testing such strings, and conditions and string tests (`STRSTARTS`, `STRENDS`, `CONTAINS`, `REGEX` with constant arguments) as booleans (the full list and its limits are in [the store](store.md)), `VALUES`, `GRAPH` with an IRI or a variable (also under `--union-default-graph`, where it reads the named graph's own triples, #437), sub-selects (with `DISTINCT`, an order and a slice), the `GROUP BY` counts and sums kept as ids, `ORDER BY` of variables (also of numbers a `BIND` computes) and of the expressions the kernels compute, `DISTINCT`, `REDUCED`, `OFFSET` and `LIMIT` with an order), decoding
  only the terms of the answer, each once, on the query threads; anything else still goes to
  the evaluator. SPARQL JSON, CSV and TSV answers are written from the ids: each distinct term
  is written once and copied into the rows where it occurs (the bytes are those of the usual
  writers); other formats, and a `--max-rows` budget, get the solutions as terms. The result
  cache keeps such an answer as it is. On 133k orders, a three-pattern join returning every
  row took 333 ms as CSV and takes 88 ms (JSON 402 → 119 ms), and an `OPTIONAL` 180 → 15 ms. The answers are the same, and the test suites agree under both.
  `ids` is the default since the benchmark of tripletrail#11 (Trainmarks, BSBM, Sparqloscope: the
  same answers, none more than 10 % slower, Trainmarks CONSTRUCT 2.3× and BSBM BI query 2 3× faster);
  `spareval` hands every query to the evaluator, as before. A query picks its own with
  `#pragma tt.executor`. In the
  library, `Engine::set_default_executor_ids`.
  What changes for an operator under `ids`: an answer is held whole before its first byte is
  written, so a query that times out while it is being written answers 503 instead of a body
  cut short, and the first byte of a large answer comes later (0.4 s instead of 2 ms for
  180 MB of CSV), the whole answer 3 to 5 times sooner. Its memory counts against
  `--query-memory` (below) like the id joins'. An answer without an `ORDER BY` of more than
  about 8 million cells (rows times variables) streams from the evaluator instead, as under
  `spareval`; the patterns of triples that give its rows (alone, or under a `UNION`, `BIND`
  or `FILTER`, #234) are counted first when they may give that many, so it is never built
  (100 million rows of a two-pattern join: 126 MB instead of 2.1 GB at the peak, three at
  once 132 MB instead of 5 GB; 98 million rows under a `UNION` 77 MB instead of 1.9 GB, under
  a `BIND` 96 MB instead of 1.8 GB, with the first byte after 14 to 44 ms instead of 0.5 to
  0.9 s). A `FILTER` is counted as the ids would run it (`FILTER(?s = ?x)` joins fewer rows
  and stays on ids); over a large join it is handed over too, which for a filter keeping a
  few rows is also faster (0.85 s instead of 1.5 s for 1% of 100 million rows), but the
  evaluator holds the join's rows as well (1.4 GB instead of 2.0 GB). An ordered answer, or one under other
  patterns (an `OPTIONAL`, a sub-select), is built first before it is handed over. A server
  with many concurrent exports sets `--query-memory`, which keeps such answers flat (at
  `64MB`). A parallel join on ids now stays within that budget: its parts take at most half,
  so that their copy into one table fits in the rest (it took up to twice the budget).
- `--memory-limit` (`TRIPLETRAIL_MEMORY_LIMIT`, e.g. `32G`; also on `tripletrail load`) is the
  memory a bulk load (`--load`, or a Graph Store upload) may use to sort its quads. A larger
  load sorts them on disk, under the dataset's directory, and writes the indexes straight to
  files, so a dataset larger than memory can be loaded. Without it everything is sorted in
  memory. A load needs about 650 MB on top of the limit (the blocks of text in flight, the
  allocator's caches): size a machine or a cgroup at the limit plus 1 GB (#241, see
  [store.md](store.md#what---memory-limit-bounds-during-a-load-241)). `serve` also keeps the
  map's facet indexes of each dataset within a quarter of it (#809, see the map's warm-up
  above).
- `tripletrail load` writes a progress line to standard error every minute while a file loads
  (#232): the store's step (`reading`, `sorting`, `writing`, `entailing`), the triples read so
  far, and how much of the file has been read. `Store::load_progress()` gives the same step
  and count to code that loads through the store.
- With `--verbose`, or for a file that took 10 s or more, `tripletrail load` writes a `load step` line for each step of the
  load (`read`, `sort`, `write`, `entail`) with its wall time and the process's peak memory so
  far, each followed by the time its parts kept a thread busy (`read/parse`,
  `read/add terms`, `sort/posg`, `write/dict-0.bin`...) (#730). The other commands that load
  files (`serve --load`, `validate --data`, ...) write them for a file that took 10 s or
  more (#898). Its last line says how many quads the dataset has.
  `Store::load_steps()` gives them to code that loads through the store. See
  [store.md](store.md#where-a-bulk-load-spends-its-time-730).
- `tripletrail load` (and every command that loads files: `serve --load`, `query --data`,
  `validate --data`, ...) reads a `.rete` file (#505), the single-file RDF format of the
  [rete](https://github.com/caviri/rete) project, by its `.rete` extension or by its `RETE`
  magic when the extension says nothing. It is read as N-Quads would be: the default graph's
  SPO tiles and the named graphs' SPOG tiles, with their terms from the front-coded dictionary,
  which is read one chunk at a time and kept in a cache of 256 MB, so memory does not grow
  with the file. The progress line counts the gigabytes of those tiles read, out of all of
  them, and the `load step` lines are as for any file. A malformed file stops the load with
  `malformed .rete file: …`; no block of more than 16 MB is read or decompressed. Named
  graphs keep their names; `--graph` names the graph the default graph goes to, and
  `load --from-graph IRI` loads only that named graph, with its name (so `--graph` does not
  go with it). A file without that graph stops the load with `the .rete file has no named
  graph <IRI>`, and `--from-graph` on another format is an error. A Graph Store upload
  (`POST` or `PUT /{ds}/data`, alone or as a part of a form) is read as a `.rete` file when
  it starts with the magic, whatever its `Content-Type` (`application/octet-stream` will do).
  It is read in memory: the file within `--max-upload`, and its N-Quads text, which can be
  many times its size, within 32 times `--max-upload` and 1 GiB at most, for all the `.rete`
  parts of a form together; a longer text is answered with 413 (load such a file with
  `tripletrail load`). The web UI's "Add data" sends `.rete` files that way. Formats `0x07` and
  `0x08` are read. Another format, or an `0x08` file with derived IRIs, is refused with a
  message that names it and suggests `rete export --format nq`.
- `tripletrail load` makes a new dataset that keeps a WKT literal only in binary form when
  its text can be written back from the geometry exactly (#152, from #370's `--render-wkt`):
  about the size of the text less on disk, and coordinates with at most 9 decimals are kept as
  fixed-point differences, 2 or 3 bytes each instead of 8 (an OpenStreetMap extract of Norway:
  178 MB instead of 731 MB), the same text in results, about 2 µs more per WKT literal a result writes out,
  spatial work unchanged. `--keep-wkt-text` keeps every text, for a new dataset or to turn it
  off on an existing one; `--render-wkt` turns it on for a dataset made before it was the
  default. Without either flag an existing dataset keeps its setting, which stays with the
  dataset (a `render-wkt` file). Loading WKT that no style writes back exactly (numbers with
  17 significant digits, a CRS IRI written another way) takes a little longer than with
  `--keep-wkt-text`, for the check: Geographica's corine and linkedgeodata, 2.5 s instead of
  2.1 s. On-disk datasets the server creates (`POST /$/datasets` with
  `type=disk`, `serve --location` with a new name) and other storages keep the WKT text, as
  before.
- `--strict-crs` (`TRIPLETRAIL_STRICT_CRS`) makes a `geof:` test or distance between
  geometries in different CRSs an error, as before 0.4.0. Without it the second geometry is
  transformed into the first's CRS (#525; see [spatial.md](spatial.md)).
- `--bd72-grid FILE` (`TRIPLETRAIL_BD72_GRID`) is the BD72 → ETRS89 grid (EPSG:8369) that
  Belgian Lambert 72 (EPSG:31370) converts through, good to about 1 cm (#527), in place of the
  copy built in (PROJ-data's `be_ign_bd72lb72_etrs89lb08.tif`, CC BY 4.0, #1033): NGI's NTv2
  file `bd72lb72_etrs89lb08.gsb` or that GeoTIFF. `none` uses the 7-parameter datum shift
  instead, 10 to 30 cm off. The server does not start with a file that is not that grid (see
  [spatial.md](spatial.md)).
- Each connection takes three file descriptors and a thread of its own while it stays open
  (#1035). A connection that sends nothing for `--keep-alive-timeout` seconds
  (`TRIPLETRAIL_KEEP_ALIVE_TIMEOUT`, 60 by default; 0 keeps it open until the client closes
  it), between requests or in the middle of one, is closed and gives its thread back (#1037).
  An answer that takes longer is still sent whole, and the connection closes after it. The same
  time bounds a client that is slow within a request: a body that brings less than 240 bytes a
  second over it is given up with a `408`, and a connection whose client takes nothing of its
  answer for that long is closed. An upload or a download over a slow line goes on for as long
  as it moves (and as `--timeout` lets its query run). With `0`, neither is bounded: leave that
  to a proxy in front (nginx's `client_body_timeout` and `send_timeout`). A request line and
  its headers may be 1 MiB together; more is refused with a `431`. A body in chunks
  (`Transfer-Encoding: chunked`) that is cut or not valid is refused with a `400`, and the
  connection ends. On
  Linux the server closes an idle connection without an answer; on other systems it may
  answer `408 Request Timeout` first. Clients and proxies that keep connections open
  reconnect, as they do after any server's keep-alive timeout; set their idle timeout below
  this one to avoid retrying a request on a connection the server just closed. At start the
  server raises its soft open-file limit (`ulimit -n`) to the hard limit and logs `open file
  limit: N`; raise the hard limit (systemd's `LimitNOFILE`, Docker's `--ulimit nofile`) for
  many connections at once. When a connection cannot be set up, for example with no descriptor
  or thread left, it is closed and the server goes on accepting others, and stderr says `dropped N connection(s) that could not be set up:
  …` at most once a minute.
- Memory per connection: each open connection's thread takes about 35 KB once it has
  answered a request, next to its three file descriptors. On Linux the threads that read
  connections take their memory from a small pool without transparent huge pages, while the
  threads that answer requests keep the server's allocator (mimalloc) with them (#1051). With
  huge pages for every thread, a connection took about 490 KB, as the allocator put each
  thread's first allocations in a 2 MiB huge page. In a local 4-core container, 1,000 idle
  connections now take 79 MB against 531 MB before, and 6,000 take 245 MB against 2.97 GB.
  On the spatial benchmark's large dataset and BSBM (median of 6 runs), each query's warm
  median time and each load stayed within 11% of before, inside the spread between runs; 1,000
  users sending point reads and writes without pause got as many answers per second as before
  (median of 3 runs). `MIMALLOC_ALLOW_THP=0` in the server's environment still turns huge
  pages off for the whole process, but it no longer saves memory per connection and makes
  routing 13 to 22% slower (#1045), so leave it unset. `--keep-alive-timeout` (above) bounds
  how many connections the server holds.
- `--threads` (`TRIPLETRAIL_THREADS`; by default as many as cores, and at least 8, so that a
  long request on a small machine doesn't hold up the others) is the number of worker threads
  that answer requests, and also
  the number of write threads that the requests taking a dataset's writer lock are handed to,
  where they wait in a queue (#1036): a SPARQL update (to `…/update`, or to the
  dataset with `Content-Type: application/sparql-update`), an RDF Patch, a Graph Store write
  (`…/data`) and a REST API write. Writes to a dataset wait for one another, and a few slow
  ones (with a kept entailment, say) would otherwise hold every worker while reads queue
  behind them. However many writes wait, they hold no more than `--threads` threads; other
  requests, POSTs that only read included, run on the workers. Neither do slow reads hold up
  the writes: when every worker is busy, writes still go to their threads, and `/$/ping`,
  `/$/ready`, `/$/role/{name}` and the replicas' requests (`/$/replication/…`) are answered on
  threads of their own. A thread that mostly waits for its client, to send the body or to take
  the answer, does not count: within a few tenths of a second another stands in for it. There
  are up to 64 stand-ins for the workers and 64 for the write threads, and 1,024 more of each
  for threads that wait for a body, as long as the bodies being waited for hold less than
  256 MiB together. However many bodies arrive at once, no more than `--threads` and 64
  requests of each kind are worked on. Each of those threads holds the
  update it is waiting with in memory, a few times the size of its text.
  `--query-threads` (`TRIPLETRAIL_QUERY_THREADS`, 0 by default: as many as cores) is the size
  of the pool that large joins (the sorted joins of a basic graph pattern too), `OPTIONAL`,
  `MINUS`, `EXISTS`, `FILTER`, `GROUP BY` and the aggregates of its groups run on, for one
  query, and so do spatial joins, the passes that parse or test geometries, the geometry
  measures and the aggregates of them (#728), and the layers of a busy map tile (#922); the queries share it, and 1 keeps each query on
  its own thread. A query starts no threads of its own: its thread works, and the pool's
  threads help when they are free, so queries at once share the cores instead of each taking
  them all. The answers, and their order, are the same with any number. Building the
  spatial index (at start, or after a bulk load) is the store's work and uses every core. The SHACL rules of an `infer`
  step run on as many threads at once (#891); 1 runs them one at a time.
- `--functions functions.ttl` (repeatable; `TRIPLETRAIL_FUNCTIONS`, comma-separated) loads
  SHACL-AF `sh:SPARQLFunction`s that the queries and updates of every dataset can call by their
  IRIs; see [user-defined functions](validation-and-reasoning.md#user-defined-functions).
- `--vector-graph-min N` (`TRIPLETRAIL_VECTOR_GRAPH_MIN`, 20,000 by default) is how many
  vectors of one length `tt:nearest` compares one by one, exactly. Past it, it builds a graph
  of them (HNSW) in the background, on half the cores, and searches that: fast, but
  approximate. `0` keeps every search exact. See [vector search](vector-search.md#exact-then-approximate).
- `--time-offset [NAME=]OFFSET` (`TRIPLETRAIL_TIME_OFFSET`, comma-separated; repeatable) is
  the offset, `Z` or `±hh:mm` up to 14:00, at which the temporal functions (`tt:period` and the
  rest, see [D.4](function-matrix.md#d4-temporal-300)) read a date or date-time without a
  timezone, in place of UTC: `--time-offset rinf=+01:00` reads RINF's local days as Brussels
  winter days. A bare offset is every dataset's; a dataset's own wins. A value with its own
  timezone, and a call that gives one (`tt:period(?d, "+02:00")`), keep theirs.
- `--schema-tools` (`TRIPLETRAIL_SCHEMA_TOOLS`) lets the Import page turn an uploaded XML
  Schema, JSON Schema, OpenAPI document or ASN.1 module into OWL, SHACL and SKOS with the
  optional Python tools on the server's `PATH` (`xsd2rdf`, `jsonschema2rdf`, `openapi2rdf`,
  `asn2rdf`; see [schema files](rml.md#schema-files) and
  [the import API](#importing-files)). Off by default. A tool runs in a subprocess of its own
  with an emptied environment (only `PATH`, `HOME`, `LANG`, `LC_*`, `TMPDIR`, `TZ` and
  `SOURCE_DATE_EPOCH` are kept), in a temporary folder, without downloading what a schema
  imports, for at most 120 seconds.
- The spatial index is built in the background at start, and again after a write that drops
  it (a bulk load, say), rather than on the first spatial query. What other writes change
  meanwhile is added to the index before it is used (#2434). A background build that fails,
  or that such loads kept overtaking, is tried again after 1 s, then 2, 4, … up to every 60 s, with
  a `spatial index build failed` or `not kept` line on standard error, until the index is
  kept (#1082). `/$/ready` answers 200 once every dataset is open and its index built (503
  before), and `/$/status` gives the state per dataset. An index that a write brings up to
  date is still built, so writes of geometries don't make a server unready; a bulk load does,
  until the index is built again.
- With `--location`, routing networks and their contraction hierarchies are kept in
  `<location>/<dataset>.networks`, so a restart does not rebuild them, and so are the graphs
  of `tt:nearest` (in `vectors/`, see [vector search](vector-search.md#exact-then-approximate)).


## Dataset directories

A dataset directory is what `tripletrail load`, the Python package's `Engine.save(path)`,
`Engine::save(dir)` and the snapshot endpoint write: a checkpoint of the TripleTrail store and an
empty write-ahead log. The same directory opens in two modes.

- **Read-write** (`--attach kg=/data/kg`, or `mode=read-write`): one server writes the
  directory. Writes go to its log and later to new checkpoints.
- **Read-only** (`--attach kg=/data/kg:ro`, `--read-only`, or `mode=read-only`): nothing on
  disk changes, so several processes can serve the same directory: updates and uploads answer
  405. This is the mode for published releases (a RINF version, a knowledge graph build).

A directory whose current log (`wal-n.log`) is missing does not open in either mode: the writes
since the last checkpoint were in that file, and the error names it. Put the file back, or restore
a backup. To go on without those writes, create an empty file with that name.

In both modes the checkpoint files are memory-mapped, not read into the heap. The pages are
shared with the page cache and with every process that maps the same files, are read on first
touch, and can be dropped by the kernel under memory pressure.

Build a release once, offline, and publish it as a directory:

```python
import tripletrail
engine = tripletrail.Engine()
engine.load(path="network.nt")
engine.save("/data/network_20261107")        # fails if the directory exists and is not empty
tripletrail.Engine.open_read_only("/data/network_20261107")   # what the server does with :ro
```

### Upgrading TripleTrail

A store keeps its format in the `FORMAT` file of its directory (`1`; a directory without one,
from before the file, is format 1 too, and gets the file the next time it opens read-write).
The format goes up only when an older TripleTrail would misread the files or the write-ahead log
of a newer one.

- **Newer TripleTrail, older store:** `serve` upgrades each read-write dataset that `store info`
  (below) would list steps for as it opens it, before it serves it (#517): it keeps a restore
  point, then runs the steps of `store upgrade`, with `upgrade:` lines on standard error. A
  crash or a kill meanwhile leaves a dataset that opens, and the next start finishes the
  upgrade. `--upgrade refuse` (`TRIPLETRAIL_UPGRADE`, or `upgrade:` in the configuration file)
  stops the server instead, naming `tripletrail store upgrade`, and changes nothing;
  `--upgrade manual` opens such a dataset as it is. Read-only datasets, and the other commands
  (`load`, `query`, …), always open a dataset as it is. A store with geometries from before
  0.4.0 has such steps: its dictionary and geometry files are older, and the upgrade writes its
  geometries with the short CRS tags of #456, smaller on disk. 0.3.1 and earlier refuse the
  upgraded store; `tripletrail store rollback` makes the restore point current again for them
  (see below).
- **A dataset opened as it is** reads files of older versions. A checkpoint writes the files it
  changes and links the others as they are, and the new terms of a write go into a new
  dictionary piece. In a dataset that keeps WKT in binary form (the default) that piece is in
  the format of #456 (`OXGSDIC8` or `OXGSDIC9`), geometries or not, so from the first
  checkpoint that adds a term 0.3.1 and earlier refuse the store, and it has no restore point:
  keep a backup from before to go back. Otherwise the piece is in the version of the store's
  dictionary (a store of 0.1.0 keeps dictionary format 3).
- **Older TripleTrail, newer store:** refused before anything is read, replayed or cut, in both
  modes, with `… is in format 2, written by a newer TripleTrail: this one (0.x) reads up to
  format 1. Open it with a newer tripletrail (it was not changed)`. A single store file of a newer
  version (its magic number, such as `OXGSSEG5`) is refused with the same message instead of
  "corrupt store file". To go back, `tripletrail store rollback` (below) with the newer binary,
  or restore a store backup taken before the upgrade.
- **A damaged log:** a dataset whose log has a line that can't be read does not open, and the error
  names the file, the line and what is wrong with it: `corrupt store file …/wal-3.log, line 812: …`.
  The log is text, one change a line, so the commits after that line are not lost. Stop the
  server, copy the dataset's directory, then correct the line in the log, or take it out with the
  change it held, and start again. A line that starts with `C` ends a commit: leave it.
- **Backups and replicas:** store backups and bases carry their `FORMAT` file. A restore or
  copy of a newer TripleTrail's backup is refused the same way, before its logs are read, and so
  is a base copied from a leader of a newer format. A replica that already has its copy stops
  applying the log of a leader upgraded to a newer format (each log read gives the leader's
  format in `X-TripleTrail-Store-Format`), and shows the same message as its error in
  `/$/replication`, until it is upgraded too. So upgrade the replicas before the leader.

`tripletrail store info --location DIR [--dataset ds] [--json]` (#516) shows a dataset's
`FORMAT` and this build's, the tag of every file of its current checkpoint (`OXGSDIC7`,
`OXGSSEG4`, …) with `current`, or `older` when this build reads it but writes a newer version,
the bytes of its log, and `up to date` or the steps an upgrade would run with the bytes each
writes. It reads the start of each file and changes nothing.
`tripletrail store upgrade --location DIR [--dataset ds] [--dry-run]` runs those steps on a
dataset no server has open: when a file is older, it writes the checkpoint again with every
file new; then, for a store whose `FORMAT` is behind this build's, one step per format (none
yet: every store is of format 1). Each step writes the next checkpoint and switches `CURRENT`
(then `FORMAT`) last, so a crash leaves the dataset as it was before the step, and running the
command again finishes it. It prints a line as each step starts and ends, and needs room for
one more checkpoint. `--dry-run` prints the steps and changes nothing. A dataset a server has
open is refused by both commands (stop the server, or run them on a copy of the folder).
On a running server, `GET /$/datasets/{name}/upgrade` answers what `store info --json` prints,
and `POST /$/datasets/{name}/upgrade` runs the rewrite as an `Upgrade` task while the dataset
stays in use (`?dry=true` answers the plan); a plan with a store format step answers `409`,
as that step needs the dataset closed. A
release that raises the store format brings its step to `store upgrade`, with its release
notes.

**Restore points** (#517). Before an upgrade changes anything (at `serve`, `store upgrade` or
the admin task), the dataset's current checkpoint and log are hard-linked into
`pre-upgrade-<version>/` in its directory, `<version>` being the TripleTrail that upgrades it,
with an `UPGRADE` file that says which checkpoint it holds and, once the upgrade is done, the
checkpoint after it. Links take almost no disk until later checkpoints replace the files; where
the file system has no hard links, the files are copied, which takes as much disk again as the
checkpoint and its log. A read replica's copy is upgraded as it opens too, and keeps following
its leader. `store info` shows the restore point
and the bytes only it holds (`restorePoint` in `--json` and `GET /$/datasets/{name}/upgrade`).
There is one at most: the next upgrade replaces it, and
`tripletrail store upgrade --finish --location DIR [--dataset ds]` removes it (also while a
server has the dataset open). An upgrade a crash stopped keeps its restore point, which holds
the dataset as it was before that upgrade.

`tripletrail store rollback --location DIR [--dataset ds] [--force]`, on a dataset no server has
open, makes the restore point current again (and uses it up: a rollback runs once), so that the
release that wrote it opens the dataset: its checkpoint, log and `FORMAT` come back, and every later checkpoint and log goes. It
says what that drops: the transactions in the logs since the upgrade, and the checkpoints
written since the upgrade's own (with whatever they folded in, bulk loads too); when that is
anything, it refuses and changes nothing unless `--force`. The dataset starts a new timeline
(its `TIMELINE` file is removed), so that the dropped writes' logs never mix with its own in a
`--wal-archive` or on a follower: take a new base backup, and seed replicas again. The
rollback writes a `ROLLBACK` file first and removes it last; a crash in between leaves a dataset
that every TripleTrail from this one on refuses to open until `store rollback` runs again and
finishes. The steps of an upgrade, and of a rollback from a store backup, are in
[upgrading and rolling back](guide/13-production.md#upgrading-and-rolling-back); what a release
may change is in the [compatibility and deprecation policy](compatibility.md).

## Releasing a new version without downtime

```sh
T="Authorization: Bearer $TOKEN"
# 1. Attach the new version next to the old one.
curl -H "$T" -X POST "http://srv:7878/\$/datasets?name=network_20261107&location=/data/network_20261107&mode=read-only"
# 2. Point the stable name at it. New requests go to the new version at once; requests
#    already running finish on the old one. release=true detaches the old one once idle.
curl -H "$T" -X POST "http://srv:7878/\$/datasets/network/swap?to=network_20261107&release=true"
# Roll back: swap to the previous version (GET /$/datasets/network shows it as "previous").
curl -H "$T" -X POST "http://srv:7878/\$/datasets/network/swap?to=network_20261106"
# Or, once there is no going back: also remove the old version's directory when it is idle.
curl -H "$T" -X POST "http://srv:7878/\$/datasets/network/swap?to=network_20261108&release=true&delete-files=true"
```

`delete-files=true` on a swap goes with `release=true` only (a `400` otherwise): it removes the
old target's directory once its running requests have finished, by the rules of
`DELETE /$/datasets/{name}?delete-files=true`, so that each release does not leave one behind.
Only a dataset directory is removed. An old target in memory is detached, and nothing is removed.
An old target that another alias still points at is refused with a `409` naming that alias, and
nothing changes, as `DELETE` refuses an aliased dataset.
The old version can no longer be swapped back to, so keep a backup if you may want to roll back.

A released version leaves `GET /$/datasets` at once, before it is idle: its running requests still
read its directory, and the server may still write a last checkpoint of a writable one. So don't
remove or move the directory yourself when the name leaves the list. Use `delete-files=true`, or
`DELETE /$/datasets/{name}`, which answers once the server is done with the directory.

Clients always query `/network/sparql`. The alias is created with
`POST /$/datasets?name=network&alias-of=network_20261106`, or `--alias network=network_20261106` at start.

### Datasets and aliases kept across restarts

A server with `--location` keeps what the admin API set up in `<location>/.datasets.json`
(#1570), so that it serves the same datasets and aliases after a restart:

- **What is kept:** every dataset on disk that `POST /$/datasets` made (`type=disk`, also with
  `from=`) or attached (`location=`), with its mode, its directory when that is not
  `<location>/<name>`, `unionDefaultGraph` and the kept entailment, and every alias with its
  target and `previous`. `generatedShapes` stays in the dataset's shapes folder. The names of the
  start flags' datasets that were removed with their files are kept under `removed`.
- **What is not kept:**
  - datasets in memory;
  - the datasets of `--dataset`, `--attach`, `--follow` and the configuration file, which those
    flags bring back themselves.
  - A server without `--location` keeps nothing. Its `POST /$/datasets` answer carries
    `"kept": false` and a `keptNote` that says why, as it does for a dataset in memory.
- **At start:**
  1. The start flags' datasets open first.
  2. Then the file's datasets open. A start flag wins for a name it gives.
  3. Then the file's aliases are set. `--alias` only sets an alias that the file doesn't know,
     so a restart keeps the last swap and logs `kept NAME -> TARGET` when the flag says
     otherwise. Once any admin change has written the file, it knows every alias, also one
     that only `--alias` set: editing `--alias` then no longer moves it. Move it with a swap,
     or `DELETE` the alias so that `--alias` sets it again at the next start.
  4. A kept entailment is entailed again into the graph the file names, as `--rdfs` does.
  - A dataset of `--dataset` or `--attach` that the admin API removed with its files (a swap with
    `release=true&delete-files=true`, or `DELETE …?delete-files=true`) is not made again, though the
    flags still name it (#1818). The log says so, and its `--load`, `--pack` and `--alias` are left
    out too. `POST /$/datasets` makes a dataset of that name again. So does a store in its
    directory, such as one that `tripletrail load` made since. A dataset only detached, its
    files kept, comes back with its flag.
  - A dataset whose directory is gone, or an alias whose target isn't served, is left out with
    a warning. The start goes on. It stays in the file, so a restart once the directory is
    back serves it again; `DELETE /$/datasets/{name}` takes it out of the file.
  - The file is read before the server takes requests, so a change made while the datasets
    are still opening keeps the others.
  - A name that the start flags or the file give is not free while its dataset is still
    being opened: a request that would create a dataset or an alias under it, point an alias
    at it, or remove it answers `503` with `Retry-After`. So does any other request for it: a
    query, an update, the Graph Store Protocol, the APIs under `/{ds}/`, the RDF4J API, and
    `/$/datasets/{name}`. A name that the server doesn't know answers `404` all along.
    `/$/ready` says when all are open. A replica (`--follow`) counts as being opened until it
    has its first copy, so its name answers `503` for as long as its leader can't be reached.
  - The paths without a dataset name (`/query`, `/update`), which work while there is only one
    dataset, count the datasets still being opened too.
  - A file that doesn't parse, or one from a later format version, stops the start with its
    path.
- **Writes:** the file is written whole after every change through the admin API (create,
  attach, detach, alias, swap, entailment). It goes to a temporary file that is renamed over it,
  so a crash leaves the old file or the new one. If the write fails, the request answers 500,
  and the change holds only until the server restarts.
- **Removals:** a dataset or alias removed through the admin API stays removed. One that a start
  flag names comes back.
- **Format:** JSON with `"version": 1` and `writtenBy`. Readers ignore fields they don't know.

## Admin API

All under `/$/`. Requests that change something (`POST`, `PUT`, `DELETE`) need
`Authorization: Bearer <token>` when `--admin-token` is set. Without a token, anyone who reaches
the server can attach and detach datasets, so set one outside a private network. Parameters go
in the query string or in a form body, as with Fuseki.

Writes to the datasets themselves (SPARQL updates, `POST`/`PUT`/`DELETE` on `/{ds}/data`) need
`Authorization: Bearer <token>` when `--update-token` (`TRIPLETRAIL_UPDATE_TOKEN`) is set; the
admin token is accepted there too. Queries need no token.

| Request | Does |
|---|---|
| `GET /$/ping` | `ok`: the process answers |
| `GET /$/role/{name}` | 200 `leader` when the server takes writes to the dataset; 503 `follower` (a read replica), `read-only` or `lease-expired` (a leader past its lease's deadline); open without a token, for load balancers ([promotion](#read-replicas)) |
| `GET /$/ready` | 200 when every dataset is open and its spatial index built; 503 while starting, building or stopping. While the datasets open, a request for one that isn't open yet answers 503 with `Retry-After`, not 404. Per dataset: `spatial_index`, and for the TripleTrail store `files` (the check of its files: `checking`, `verified`, `damaged` or `stopped`) with `damaged_file`. A damaged dataset does not hold readiness back; it is listed under `damaged`. With `--auth-config`, a dataset is named only to a caller who may see it (without a key when `anonymous` allows it, else with a key that reads it, or one of the monitor or admin group); the answer to others has `hidden` instead, how many datasets it leaves out, and how many of those are being copied or are damaged. The status is the same for everyone, and credentials that are not accepted are no error here. `?report` answers 200 either way with the same body, for pages that show the state (the web UI's status dot) |
| `GET /$/status` | readiness per dataset |
| `GET /$/server` | version, uptime, settings, datasets, who may change datasets (`changes`: `auth-config`, the callers its configuration lets, `admin-token`, or `open`, anyone), and figures the server keeps anyway: `requestsInFlight`, `threads`, `slowQueryMs`, `residentBytes` (the process's resident memory, Linux), `memoryLimit` (`--memory-limit`), `freeDiskBytes` (free space where the datasets live); with an audit log (Enterprise), `auditLog`: whether it is `required`, whether it is `writable` now, and the entries `lost` since the start; for an administrator (Enterprise), `license`: what `GET /$/license` answers |
| `GET /$/datasets` | datasets and aliases, with Fuseki's `ds.name`, `ds.state`, `ds.services` and ours (mode, location, aliases...), and the `title` and `description` the `--catalog` file gives them (on the name, or the alias that names it), which the Datasets page shows |
| `GET /$/datasets/{name}` | one of them, with triple and graph counts |
| `GET /$/datasets/{name}/profile` | what the dataset contains, for generated shapes and the map: see [Dataset profile](#dataset-profile) |
| `GET /$/datasets/{name}/shapes` | the SHACL shapes a reader reads (`reader=`, `profile=`): see [Shapes](#shapes) |
| `GET /$/datasets/{name}/shapes/files`, `GET`/`PUT`/`DELETE …/shapes/files/{file}` | the dataset's own shape set, file by file: see [A dataset's own shapes](#a-datasets-own-shapes) |
| `PUT /$/datasets/{name}/shapes/files` | the whole set as its next version: `{"files": {name: text}, "source": {…}}`, checked as one set (the Workbench's **Promote shapes…**) |
| `POST /$/datasets/{name}/shapes/customise`, `…/validate`, `…/rollback?version=N` | start the set from the generated shapes, check a file, go back to a kept version |
| `GET /$/datasets/{name}/shapes/outline`, `POST …/shapes/edit` | the shapes editor's view of the layers and its changes to reader settings: see [The shapes editor](#the-shapes-editor) |
| `GET /$/datasets/{name}/shapes/diagram` | every node shape as a class diagram, as JSON or Mermaid: see [The shapes editor](#the-shapes-editor) |
| `GET`/`POST /$/datasets/{name}/shapes/sparql` | a SPARQL query over the shapes: see [Querying the shapes](#querying-the-shapes) |
| `GET /$/datasets/{name}/shapes/history` | the record of the shapes' changes, newest first: see [The shapes history](#the-shapes-history) |
| `POST /$/datasets` | `name` (or Fuseki's `dbName`) and one of: `location` + `mode` (attach a directory), `type=mem` or `type=disk` (new empty dataset; `disk` goes to `<location>/<name>`), `alias-of` (an alias), plus `from=<backup file>` to restore into a new dataset (a cut-off or damaged file answers `422` and leaves no dataset behind); `unionDefaultGraph=true`; `entailment=rdfs` or `entailment=owl-rl` (with `entailmentGraph=`, default `urn:tripletrail:inferred`) keeps the RDFS or OWL 2 RL entailment up to date with every write, like `--rdfs` and `--owl-rl`; `generatedShapes=false` shows only the classes that have a shape (see below; needs a disk dataset or `--location`) |
| `DELETE /$/datasets/{name}` | detach once its running requests finish; `delete-files=true` also removes its directory (only a dataset directory); refused while an alias points at it unless `force=true` |
| `POST /$/datasets/{alias}/swap?to=` | point an alias elsewhere; `release=true` detaches the old target when idle, and `delete-files=true` with it also removes the old target's directory, as `DELETE` does (#1571; without `release=true`, a `400`) |
| `POST /$/datasets/{name}/snapshot?location=` | save the dataset as a new dataset directory |
| `POST /$/datasets/{name}/entailment?entailment=rdfs\|owl-rl\|none` | start keeping the RDFS or OWL 2 RL entailment (entailing once; `entailmentGraph=` as above) or stop. A graph that holds triples (and is not the one kept now) is refused with 409, because entailing replaces its content; give `replace=true` to replace it, as after a restart when it holds the old entailment. Moving it to another graph empties the old one. Stopping leaves the graph as it is, as data that no longer follows writes (`DROP GRAPH` it if it should go). A dataset on disk made or attached through `POST /$/datasets` keeps the setting across restarts ([in `.datasets.json`](#datasets-and-aliases-kept-across-restarts)); for a dataset of the start flags, give `--rdfs` or `--owl-rl` to keep it. The answer has a `warning` when callers under [row rules](enterprise.md#row-rules-and-entailment) could read the graph on another server, or now that it is no longer kept |
| `POST /$/datasets/{name}/generated-shapes?generatedShapes=true\|false` | show every class in the data (`true`, the default) or only the classes that a node shape of the dataset's pack, own set or data targets (`false`; #1481): the generated node shapes of the others are hidden from every reader, as if each were named with `tts:hidesGenerated`. A declared class keeps what its generated shape found (geometry, value lists, counts); SPARQL and the data are unchanged. Readers see the change at their next request. Kept in the dataset's shapes folder (`settings.json`), so a restart, a copy, a snapshot and a store backup (`kind=store`) with its restore keep it, as they keep the own shapes (an N-Quads backup holds the data only); `GET /$/datasets/{name}` shows it as `generatedShapes`, and the `TripleTrail-Shapes` header of `…/shapes` adds `generatedShapes=false` |
| `POST /$/datasets/{name}/empty-collections?emptyCollections=true\|false` | list every collection of the [OGC API](#ogc-api--features) (`true`, the default) or leave out those without a feature (`false`; #2198). Kept in the dataset's shapes folder (`settings.json`), as `generatedShapes` is, so it needs a disk dataset or `--location` (`409` otherwise); `GET /$/datasets/{name}` shows it as `emptyCollections`. Needs the admin token, or the dataset's admins |
| `POST /$/datasets/{name}/on-violation?onViolation=refuse\|flag` | refuse the writes that add a violation of the dataset's shapes, or let them pass (`flag`, the default): see [Refusing writes that break the shapes](#refusing-writes-that-break-the-shapes) (#1660) |
| `POST /$/backup/{name}` | write `<name>_<date>_<time>.nq.gz` to the backup directory in the background; 202 with a task id. The backup holds exactly what was committed when it started. With `kind=store`, write `<name>_<date>_<time>.store` instead: a copy of the dataset's store (see below) |
| `GET /$/backups-list` | backup files, each with its kind (`nquads` or `store`), dataset, time and size |
| `POST /$/backups/{file}/verify` | check a backup in the background; 202 with a task id, whose `quads` is what the backup holds |
| `POST /$/digest/{name}` | compute the SHA-256 of the dataset's RDFC-1.0 canonical N-Quads in the background; 202 with a task id, whose `sha256` is the digest once it finishes. Isomorphic datasets (the same up to blank node labels) have the same digest; see [canonicalization](canonicalization.md). It holds the dataset in memory, so one digest or diff runs at a time (409 otherwise). Needs the admin token, or the dataset's admins |
| `POST /$/diff/{name}?to={other}` | compare two datasets (two releases) in the background; 202 with a task id, whose `diff` holds the digests and sizes of both, and the added and removed quads in all and per graph, predicate and class of the subject, as `tripletrail diff` prints them. Needs the admin token, or admin of both datasets |
| `GET /$/datasets/{name}/upgrade` | the versions of the dataset's store files against those this build writes, the steps an upgrade would run, and the restore point of the last upgrade (`restorePoint`, #517): what `tripletrail store info --json` prints (#516). `409` for a dataset in memory or in Oxigraph's store. Needs the admin token, or the dataset's admins |
| `POST /$/datasets/{name}/upgrade[?dry=true]` | rewrite the files of older versions of the dataset's store in a new checkpoint, in the background, while the dataset keeps answering and taking writes, keeping a restore point first: 202 with a task id, whose `store` is what `store info` says afterwards (#516). `dry=true` answers the plan and changes nothing. A plan with a store format step, or a read-only dataset, answers `409`: run `tripletrail store upgrade` with the server stopped. Needs the admin token, or the dataset's admins |
| `GET /$/tasks`, `GET /$/tasks/{id}` | background tasks and how they ended |
| `GET /$/stats`, `GET /$/stats/{name}` | requests (Fuseki's keys), queries, updates, uploads, failures, triples, graphs, size on disk, memory-mapped bytes, last write, last swap, result cache hits and misses (`resultCache`), the last count of dead terms (`deadTerms`) and the dictionary's compactions (`compactions`, and what the next one waits for, `compactionWaits`, see [Operations](#operations)) |

### Refusing writes that break the shapes

A dataset's shapes report on its data and don't stop a write. With `onViolation=refuse`
(#1660) a write that adds a violation is refused as a whole, and nothing of it is written:

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" \
  'http://localhost:7878/$/datasets/ds/on-violation?onViolation=refuse'
```

Setting it needs the right to change the dataset's shapes: its admins or the admin token. The
setting is kept in the dataset's shapes folder (`settings.json`), like `generatedShapes`, so a
restart, a copy, a snapshot and a store backup keep it, and after a
[swap](#releasing-a-new-version-without-downtime) the new dataset has it with the shapes.
`GET /$/datasets/{name}` shows it as `onViolation`. A dataset in memory needs a server with
`--location` to keep it in (`409` without).

**What is checked**

- **Shapes:** the dataset's [pack](#shape-packs), the [shapes in its data](#shapes-in-the-data)
  and its [own set](#a-datasets-own-shapes). Generated shapes never refuse a write: they
  describe the data as it is. A change of the shapes holds from the next write on. Whoever may
  write shapes in the data can change what is refused, so limit who writes to that graph.
- **Data:** the default graph, or all graphs with `unionDefaultGraph`.
- **Severity:** only `sh:Violation`, the default. A warning or an info never refuses a write.
- **Only what the write adds:** a violation that was there before is no reason to refuse, so
  the setting can go on over data with errors, and a write that repairs one of two is accepted.
  Setting it doesn't validate the data: [validate](#shacl-service) first to know its state.
- **The whole write:** an update of several operations, a patch or a load is judged by what it
  leaves, so an operation may break a shape that a later one repairs.
- A write that changes the shapes in the data is judged by the shapes as they were before it.
  One that leaves them impossible to read is refused, as no later write could be checked.

**What is refused:** SPARQL Update, [RDF Patch](#endpoints) and the Graph Store Protocol answer

| Status | When |
|---|---|
| `422` | the write adds a violation, or leaves the shapes impossible to read |
| `413` | a load of more than 100,000 triples, which can't be checked in one request. Load it into a new dataset, validate that and swap the alias, or set `onViolation=flag` for the load |
| `503` | the check took longer than the request's time limit, or needed more than the [query memory](#running-it-in-production) |

The `422` is `application/problem+json`. It lists at most 100 violations; `resultCount` counts
them all:

```json
{ "type": "about:blank", "title": "The write breaks the shapes of the dataset", "status": 422,
  "detail": "Nothing was written: …", "resultCount": 1, "truncated": false,
  "errors": [ { "focusNode": { "type": "uri", "value": "http://example.com/cat" },
                "resultPath": "<http://example.com/name>",
                "shapeIri": "http://example.com/PersonShape-3f9c0a7d51e2b864",
                "sourceConstraintComponent": { "type": "uri", "value": "http://www.w3.org/ns/shacl#MinCountConstraintComponent" },
                "message": "A person has a name",
                "messages": [ "A person has a name" ] } ] }
```

`judgedNode` is the node the write affected, when it is not the focus node itself. `message` is
the one of `messages` for the request's `Accept-Language` (#1662). With an RDF type first in
`Accept`, such as `text/turtle`, the answer is a SHACL report instead; `text/plain`, which query
editors send with an update, asks for no report.

The check reads all the data, whatever the caller may read. A caller who may not read
everything gets a violation's nodes and values only where the write itself named them or where
they may read them; otherwise the violation has its shape and message alone. That a write is
refused still tells something: with a shape that keeps emails unique, a caller who may add a
person learns that an email is taken, though not by whom.

**What it costs:** a write checks only the nodes it can affect. Shapes with `sh:sparql` can make
it check many more, and [rules](validation-and-reasoning.md#shacl-af-rules) run before and after
a write that changes what they read. The answer to setting `refuse` names those shapes as
`slowShapes`, each with a `reason`: `sparql` or `rules`. Shapes that can't be read are a `409`,
and the setting stays as it was.

**What else writes**

- The [RDF4J API](#rdf4j-rest-api) answers `409` with the SHACL report in the type that RDF4J's
  own client reads (#1661), for statements and for the commit of a transaction.
- The [REST API](#rest-api-json-ld), its batches and CSV import, OGC API Features and
  [GraphQL](#graphql) refuse the same writes, and name the record, the key and the value in the
  form of their other errors (#625).
- Running a [lift](#importing-files) answers as an update does (#1662). Pipelines and the
  server's own jobs write through the same check, so nothing passes it, but they give a plain
  message instead of the list of violations.
- A [replica](#read-replicas) that is promoted refuses no write until you give it the pack, the
  own shapes and the setting: it copies the leader's data only.
- A [pipeline](#pipelines) step with `clear: true` fails on such a dataset before it empties the
  graph, because the data that follows could be refused.
- `tripletrail load`, `pipeline run` and other commands on the dataset's directory don't check.
  [Validate](#shacl-service) after them.

### Dataset profile

`GET /$/datasets/{name}/profile` describes what a dataset contains, as JSON: the start of
generated SHACL shapes and of the readers that work from them (map, describe pages, OGC API
Features), (#137). For each class, most
instances first:

- `instances`, from the index counts, and `sampled`: the instances read for the rest;
- `label`, `superclasses` (`rdfs:subClassOf`) and `labelProperties`, the label properties its
  instances use (`skos:prefLabel`, `rdfs:label`, `schema:name`, `dct:title`…);
- `properties`, most used first: on how many sampled instances (`instances`), how many values,
  `minCount` and `maxCount` per instance (`minCount` 0 when some have none), `maxCountAll`
  (the most on any instance of the whole class, when known; see below), how many IRIs,
  blank nodes and literals, the `datatypes`, `languages` and target `classes` of the values,
  `distinctValues` for a code list (at most 20 values, each used twice on average in the
  sample; with `distinctValuesAll: true` when they are those of every instance, see below), and
  `inferred: true` when every value read is only in the graph of the dataset's kept entailment
  (`--rdfs`, `--owl-rl`);
- `geometries`: the property paths by which instances reach a geometry literal (direct
  `geo:asWKT`, `geo:hasGeometry/geo:asWKT`, or up to four links such as
  `era:netReference/geo:hasGeometry/geo:asWKT`), with the datatype, how many of the
  path-searched instances reach one, and the geometry types (`POINT`, `LINESTRING`…).

`sample` (default 200 instances per class), `path_sample` (default 20, the instances whose
links are followed for geometry paths) and `classes` (default 500) bound the work, and at
most 4,096 links are read per node, so the counts on a node with more (a hub) are a lower
bound. A profile costs about the same on large data as on small: 0.15 s for one country's
RINF graph (1.2 million triples, 40 classes). It runs under the dataset's query timeout
(`timeout=` asks for less) and answers `503` when that runs out, as a query does. It is kept
until the data changes. A caller sees the profile of a dataset they may read.
Describe pages (`/{ds}/describe` and the Linked Data pages) do not wait for a new profile
after a write (#1539): they answer with the one kept from before it, at once, and one new
profile is made in the background once the dataset has had no write for 2 seconds (or after
20 seconds of writes that never stop), under the dataset's query timeout from when it starts;
the pages after it show what the write added. A dataset closed or deleted meanwhile is let go
within a fifth of a second. On a
43-million-triple dataset written to every 10 seconds, describe pages had taken 10 to 16
seconds each, rebuilding the profile, against about 1 second without writes. This endpoint,
the shapes endpoint and the readers that keep what they make per data version (the map, the
REST, Search and GraphQL APIs) still use the profile of the data as it is, and so does a
caller under row rules.

### Shapes

`GET /$/datasets/{name}/shapes` answers the SHACL shapes the readers of a dataset work from
(validation, the map, describe pages, search, OGC API Features, the REST and GraphQL APIs, the
AI assistant), in Turtle or another RDF format (`Accept`, or `format=`). A dataset without
[shapes of its own](#a-datasets-own-shapes) is read with shapes generated from its
[profile](#dataset-profile), and the answer says so in `TripleTrail-Shapes: generated`, with the
data version in `TripleTrail-Data-Generation`. The profile parameters (`sample`, `path_sample`,
`classes`, `timeout`) apply.

`shape=` with a node shape's IRI answers that shape alone: its triples, those of its property
shapes (`sh:property`) and of the blank nodes they hold, with `reader=` and `profile=` applied as
for the whole set. A shape that is not there is a 404, and a value that is not an IRI a 400. The
Shapes page's **Turtle** tab reads it.

The generated set has a node shape per class, but for SHACL's own (see below) (`urn:tripletrail:shape:` and the class IRI,
percent-encoded, so a customised set can override it by IRI) with:

- per property a property shape: `sh:path`, `sh:name` (the property's label, else its local
  name), `sh:nodeKind`, `sh:datatype` or `sh:class` when the values agree (numbers of several
  datatypes, such as `12` and `3.5` in Turtle, give SHACL 1.2's list, `sh:datatype ( xsd:integer
  xsd:decimal )`, and every reader takes the property as a number, #1715; `xsd:date` beside
  `xsd:dateTime` gives `sh:datatype ( xsd:date xsd:dateTime )`, and every reader takes the
  property as a date, #1839; so do `xsd:gYear` and `xsd:gYearMonth` beside those or each other,
  for dates known only to the year or the month, #2056; a datatype that a written shape of the
  class or of a superclass declares for the property goes before all of these for every reader,
  so one wrong value does not turn a column of numbers into text, #2243; what such a shape
  says of the resources a property links to, its `sh:node`, `sh:class` and `sh:nodeKind`, does
  too, but for a class found that is below the one it names, #2411), `sh:in` for a code
  list, with the codes of every instance, also in a class larger than the sample (#2421; on
  Oxigraph for classes of up to 100,000: past that the property is still a facet of values,
  without `sh:in`; five code lists of a million records cost about 0.3 s more), and
  `sh:minCount`/`sh:maxCount` as seen, only when every instance was read (a sample
  says nothing about the others). In a class larger than the sample, a property with one value
  on every sampled instance gets `sh:maxCount 1` when no instance has two (#1293), so its key
  is single in the APIs and sortable on the Records page: on the tripletrail store this is one
  read of the property's quads as ids, sorted by subject (a class of a million records with
  five such keys costs about 70 ms more), or, for a property with more than four quads per
  instance (a label shared with larger classes), a lookup per instance; it counts every graph
  (under row rules, what the caller may read); on Oxigraph each instance is read, for classes
  of up to 100,000;
- reader annotations in the `tts:` vocabulary (`http://w3id.org/tripletrail/shapes#`,
  [`crates/tripletrail/src/shapes/tts.ttl`](../crates/tripletrail/src/shapes/tts.ttl)): `tts:key` (a short name
  for APIs), `tts:labelPath`, `tts:labelStrip` (never generated: a regular expression, Rust
  `regex` syntax, whose matches the map takes out of every label it shows: facet values,
  search results and the features it lists; the patterns of all the sets apply, and the
  style's `metadata` gives them to the Map page as `tripletrail:labelStrip`; the page reads
  them as a JavaScript `RegExp`, so keep to what both read the same, as inline flags such as
  `(?i)` or `\z` are not: then the page strips nothing while the server does), `tts:searchable`, `tts:iriTemplate` (never generated: the IRI of a new
  record, see [writes](#rest-api-json-ld)), `tts:geometry` (each path to a geometry with
  its types), map `tts:color` and `tts:minZoom`, `tts:mergeBelow` (never generated: the zoom below which a
  map tile sends one feature per pixel of those smaller than one, 13 without it), `tts:facet` (`tts:Facet-Values` for a code
  list, `tts:Facet-Range` for numbers and dates, `tts:Facet-Text` for other strings), `tts:time` (never generated: the OGC API's
  `datetime` filter; see [validity](#validity)), `tts:validity` (never generated: where a
  class's validity is, see [validity](#validity)), `tts:drawOrder` (never generated: where the map draws the class), `tts:colorClasses`
  with `tts:upTo` (never generated: a range facet's classes on the map), `tts:colorBy` (never
  generated: a facet's place at the top of the map's "Colour by", lowest first), map views
  (`tts:MapView`, never generated: a named lens on the map with `tts:key`, `rdfs:label`,
  `rdfs:comment`, `sh:order`, the classes it shows, `tts:showsClass`, the filters it sets,
  `tts:filter [ tts:key ; sh:in ( … ) ]` or `sh:minInclusive`/`sh:maxInclusive` on a range
  facet, the facet it colours by, `tts:colorFacet`, and the facets its filter panel lists
  first, `tts:listsFacets ( key … )`), computed facets (`tts:select`, never
  generated: a SPARQL group pattern, full IRIs, that binds `?value` for the feature `$this` in
  place of the facet's path; it is joined where the feature is bound, its other variables
  renamed apart, and the map reads it; the OGC API's items carry it by default (#356), but it is
  no property shape: not under `properties=*`, nor a filter there) and
  `sh:group` for describe pages. A link's `sh:class` is a class that all the values read have; of
  several, the most specific by `rdfs:subClassOf` in the data, then the one with the most
  instances, then the first by IRI (#1729). `tts:inferred true` marks a property whose every value
  follows from other triples under a kept entailment (#1773): such a property gets its key and its
  name after the others, so the data's own keep theirs, and is `creator (dct, derived)` where its
  name is taken (#2057). A class
  without a geometry is `tts:hiddenFrom` the map and OGC API Features. Two kinds of classes
  with a geometry are hidden from the map only (#139), as it would draw their features twice:
  GeoSPARQL and Simple Features classes (`geo:Geometry`, `sf:Point`…), whose instances are
  other features' geometries, and umbrella classes, whose every read instance also has
  another type, and whose other types are all narrower (classes with fewer instances) (RINF's
  `era:InfrastructureElement` over operational points, tracks and sections). The sample of the
  first instances tells first; when it says yes, the profile reads every instance's types to
  confirm, as the instances outside the sample may have no other type.
  A GeoSPARQL or Simple Features class is hidden from OGC API Features, Search and the REST and GraphQL APIs (#2065) too when each of
  its instances is another resource's geometry (the object of `geo:hasGeometry`,
  `geo:hasDefaultGeometry`, `geo:defaultGeometry`, `geo:hasCentroid` or `geo:hasBoundingBox`, #1815); features typed `geo:Geometry` themselves, with a WKT of their own, keep their
  collection.
  The vocabularies' own classes are not records (#1499): SHACL's classes (`sh:NodeShape`,
  `sh:PropertyShape`, SHACL-AF's rules and functions: shapes held in the data) get no
  generated shape, and the classes of OWL, RDF and RDFS (`owl:Class`, `owl:ObjectProperty`,
  `owl:NamedIndividual`, `rdfs:Class`, `rdf:Property`…: an ontology in the data) are
  `tts:hiddenFrom` every reader but `search`, `describe` and `validation`. Their triples stay
  data, for SPARQL and the describe pages. The queries that people save on the Query page
  (`https://matdata.eu/ns/yasgui#Workspace`, `WorkspaceFolder`, `ManagedQuery` and
  `ManagedQueryVersion`, with the `sd:Service` that names their endpoint) get no generated shape
  either (#2295).

`reader=` (`validation`, `map`, `describe`, `search`, `ogc-features`, `rest-api`, `graphql`,
`ai`, `forms`) answers that reader's projection: shapes it is `tts:hiddenFrom`, or not `tts:onlyFor`,
left out, deactivated shapes (`sh:deactivated true`) left out, a data-quality facet added to
each node shape for the map when a pack or the own set names a named graph holding a stored
SHACL validation report with `tts:qualityReport` (key `quality`, a `tts:select` facet: the
worst `sh:resultSeverity` of the report's results whose `sh:focusNode` is the feature; with
several `tts:qualityReport` graphs, one per validated graph for instance, of all their results
(#562),
`violation`, `warning` or `info`, else `ok`; a shape with a facet of that key keeps its own)
(#92), the generated node shapes left
out when a pack or the dataset's own set names the reader with `tts:hidesGenerated` (on a
`tts:ShapeSet` node of its own, such as `<urn:my:set> a tts:ShapeSet ; tts:hidesGenerated
tts:Reader-Map`: the map shows only the set's classes; a generated shape stays when a node
shape of the set targets its class, whatever that shape's IRI, or overrides it by its IRI), or
from every reader when the dataset shows only the classes with shapes (`generatedShapes=false`,
#1481) (#92), the node shapes of a pack or own set that says `tts:mostSpecificOnly true`
about itself marked with it (#448; see the collections below), the facets of parts rolled up to their parent for the map (a node shape
with `tts:rollsUpTo [ sh:path P ; sh:class C ]` gives each node shape that targets `C` its
facets that the parent has no facet of that key for, read through `( [ sh:inversePath P ]
path )`, `tts:onlyFor tts:Reader-Map`, with `tts:rolledUpFrom` naming the part's shape: a
parent matches a filter when one of its parts does, counts once per value of its parts, and is
coloured by its parts' highest number; `tts:select` facets and those hidden from the map stay
with the part; when two parts have a facet of the same key, the part whose shape's IRI sorts
first gives it, on every start (#503); `import-atlas` writes it for RINF Atlas's running tracks
and tracks to the section of line) (#248), and, for all readers but
validation, the property shapes of the superclasses' node shapes added to each node shape that
has none for that path (or key). A generated property shape is not lent: a class's own ones are the
properties its instances use, and the superclass's are of its other classes (#1773, #2252). A superclass's node shape hidden from the reader still lends its
property shapes: an abstract `ex:AssetShape` `tts:hiddenFrom tts:Reader-Map` gives no asset
layer, and the signal layer still has its owner facet. A property shape hidden from the reader
itself is not lent (`import-atlas --hidden-from` hides the facets as well as the node shape, so
the map's track facets do not reach the describe pages of sidings). `profile=` (IRIs, repeated or comma-separated) keeps only the node
shapes `tts:inProfile` one of them, and those in no profile, which are in all. A node shape
with only `tts:inProfile` (and SHACL) puts its class's shape in the profile and keeps its
generated geometry, properties and ids (`Station`, as without it) (#1419). So does a node shape
that only says something about its class, such as `tts:labelPath`, `tts:color` or `tts:key`,
without `sh:property`, `tts:geometry`, `tts:onlyFor` or `tts:refines`: it changes the shape
below of its class (#2252). A class whose own shapes give no `tts:labelPath` takes that of the
nearest superclass that has one in a written shape (#2253): a model that names every object with
one property of its top class says so once, for the Records grid, Explore, Search, the map's
search, and the REST and GraphQL labels. One written for the readers, with its own `tts:geometry` or facets,
replaces the generated shape as any other does.

<a id="profiles-on-the-readers"></a>The readers take `profile=` too (#1367): `/{ds}/search/…`,
the describe pages (`/{ds}/describe` and the Linked Data pages) and the map's `/{ds}/tiles/…`
(`style.json`, tiles, `facets`, `features`, `search`, `iris`) lay out what they show
with the shapes of the profiles asked for, and the links they make (to describe pages, from
search results and from a describe page to other resources) keep `profile=`, as they keep
`preview=`. A profile the shapes neither declare (`a tts:Profile`) nor name (`tts:inProfile`)
is `400 Unknown profile <iri>` (the shapes in the data count as far as the caller may read
their graphs (#1922); with `preview=`, a profile the preview's files declare is known
too), and so is a profile that is not an IRI. A profile chooses
shapes only: it never hides data that SPARQL gives the same caller, and never shows what the
caller may not read. What the server keeps from the shapes (a search's classes and their
properties, and its class counts) is kept per profile. The map's collections of a profile that read
the same as the dataset's own (the same features, properties, facets and map settings: a node
shape that the profile leaves out changes none of them) are served by the dataset's own
indexes and kept tiles, narrowed to the profile's (#1406), as fast as the dataset's own map.
When one reads otherwise (in a set with `tts:mostSpecificOnly`, a class's collection leaves
out the instances of a subclass's collection only while that one is shown), the
profile's collections are kept apart from the dataset's own and, like a preview's, nothing
drawn from them is kept: its tiles are drawn with queries (on 250,000 features, a z8 tile took
441 ms against 2 ms, and a layer's facets 30 to 51 ms against under 4 ms). `style.json`'s tile
URL carries `profile=`. A preview's tiles (`/{ds}/tiles/preview/{id}/…`) take no `profile=`: they draw all of the
preview's shapes. The **Search** and **Records** pages do not take `profile=` from their link yet. The **Map** and
**Explore** pages take `profile=` in their link and pass it on to these and to the describe
pages they link to.

#### Validity

A node shape of a pack or of the dataset's own set says where the validity of its classes'
instances is with `tts:validity` (#302), never generated:

```turtle
ex:SectionValidity a sh:NodeShape ; sh:targetClass era:SectionOfLine ;
    tts:validity [ sh:path era:validity ] .           # the path to the temporal entity
ex:WorkValidity a sh:NodeShape ; sh:targetClass ex:Work ;
    tts:validity [ tts:start ex:from ; tts:end ex:to ] .  # the first and last day
```

Its value is a predicate or a node with `sh:path` (any SHACL path) leading to the instance's
temporal entity, read as `tt:hasPeriod` reads it (an OWL-Time instant or interval, however it
is written, a DCAT period of time, a schema.org event, or what `time:hasTime` leads to), or
leading to a date, a date-time or a `tt:period` value; or a node with `tts:start` and/or
`tts:end` paths to the dates or date-times from and until which the instance is valid (a date
end covers its day; a missing side or value leaves that side open). A node shape without
`tts:validity` whose property shapes carry `tts:time` marks says the same with them
(`tts:Time-Start`, `tts:Time-End`, or `tts:Time-Instant`, the path to the temporal value). The
classes are the shape's `sh:targetClass`es (and the shape itself when it is a class), and
their subclasses.

The dataset's queries read it, through three property functions (`tt:` is
`http://w3id.org/tripletrail/fn#`):

- `?x tt:validity ?p`: each period `?x` is valid in, a `tt:period`, one row each when it has
  several (versions published as one resource);
- `?x tt:validAt ?t`: `?x` is valid at some instant of `?t` (a date: that day, at the dataset's
  `--time-offset`; a date-time: that instant);
- `?x tt:validDuring ?p`: `?x` is valid at some instant of the period (`"2026-01-01/.."^^tt:period`).

An entity of no declared class is valid in the period of each `time:hasTime` of it, from its
`dcat:startDate` or `schema:startDate` to its `dcat:endDate` or `schema:endDate`, and from its
`schema:validFrom` to its `schema:validThrough`; one of a declared class only by its
declaration. An entity with none of these is never valid at a time. With `?x a C` in the same
group, and `C` declared, only `C`'s declaration is read. For a collection with `tts:validity` or `tts:time`, the map's
`datetime=2026-11-26` keeps the features that `tt:validAt "2026-11-26"^^xsd:date` does. The OGC
API's items keep those and the features without a time, as [its standard
asks](#ogc-api--features). The
declarations are read again when the pack, the own set or the [shapes in the
data](#shapes-in-the-data) change; outside the server,
`Engine::set_validity` takes them (`tripletrail::validity::declarations` reads a shapes graph).

#### Querying the shapes

`GET` or `POST /$/datasets/{name}/shapes/sparql` (`query=`, a form, or an
`application/sparql-query` body) runs a SPARQL query over the shapes, answered as a query on
the dataset is (formats, `timeout`, `max-rows`). The default graph holds what `GET …/shapes`
answers for the same `reader=` and `profile=`; the named graph `urn:tripletrail:shapes:generated`
holds the generated layer, `urn:tripletrail:shapes:pack` the installed
[shape pack](#shape-packs) (with `tts:pack` and `tts:packVersion` on
`<urn:tripletrail:shapes:pack>`), `urn:tripletrail:shapes:local` the dataset's own set (with its
`tts:version` on `<urn:tripletrail:shapes:local>`), `urn:tripletrail:shapes:data` the
[shapes the data holds](#shapes-in-the-data), and `http://w3id.org/tripletrail/shapes` the
vocabulary, for the readers' labels. `TripleTrail-Shapes` names the set in use. A query reads
only: a `POST` needs no admin rights.

#### The shapes history

Every write of a dataset's shapes records what changed (#1347), in the shapes folder's
`history/`, one Turtle file per write, kept with the store (copies and snapshots carry it) and
never pruned. `…/shapes/sparql` reads it as the named graph `urn:tripletrail:shapes:history`,
for a query that names that graph or reads graphs by a variable (`GRAPH ?g`, `FROM NAMED`);
the records are read once and kept, so a later query reads only those written since.
A write is a `prov:Activity` (`urn:tripletrail:shapes:change:N`) with:

- `prov:endedAtTime`, `tts:sequence` (N), `tts:changeKind`: `files` (`PUT …/shapes/files`),
  `file` (one file put or deleted), `customise`, `edit`, `rollback` (with `tts:restored`, the
  version it brought back), `git` (a pull) or `pack` (installed, or removed);
- `prov:wasAssociatedWith`, the agent of the caller (its API key or sign-in), when known;
- `rdfs:comment`, the note: `note` in the JSON body of `PUT …/shapes/files`, `…/shapes/edit`
  and `PUT …/shapes/pack`, or `note=` on the other writes;
- `prov:generated` the version made (`urn:tripletrail:shapes:version:N`, a `prov:Entity` that
  `prov:wasRevisionOf` the one before, which the activity `prov:used`), or the pack installed
  (`urn:tripletrail:shapes:pack:NAME@VERSION`); a removed pack is `prov:invalidated`.

Each changed shape is a `tts:ShapeChange` that `prov:wasGeneratedBy` the activity, with
`tts:change`, `tts:shape` for a shape with an IRI, and `tts:of` and `tts:path` for a property
shape (its node shape, and its `sh:path` in SPARQL's syntax). A property shape without an IRI
has only these two; one with an IRI has them when its node shape names it with `sh:property`,
or when its IRI is a generated one (`urn:tripletrail:shape:CLASS:PROPERTY`, as a refined copy
of a generated property shape has). A shape
`added` or `removed` carries its Turtle in `tts:newValue` or `tts:oldValue`. A changed field
names the predicate in `tts:field`: a field with one value before and after is `changed` from
`tts:oldValue` to `tts:newValue` (either may be missing), one with more values has each value
`added` or `removed`, and a list or a nested node is compared and kept as its Turtle. The own
set is compared with the version before it, a pack with the one it replaces; the generated
shapes follow the data and are not recorded. One write keeps at most 10,000 changes, and is
marked `tts:truncated true` past that. A write that changes nothing is recorded with no
changes. The history starts with the first write after an upgrade from a release without it.

`GET /$/datasets/{name}/shapes/history` answers the same records as JSON, newest first, for
those who may read `…/shapes/files`: `{"changes": [...], "more": true|false}`. Each change has
`seq`, `at`, `by` and `note` (null when not known), `kind`, `version` and `from` (the own set's
version made, and the one before), or `pack` (`NAME@VERSION`, with `removed: true` for a
removal), `restored` for a rollback, `truncated` past 10,000 changes, and `shapes`: one entry
per shape, with `shape` (its IRI) or `of` and `path` (a property shape without an IRI), and
`change`. A shape `added` or `removed` has its `turtle`; a `changed` one lists its `fields`,
each with `field` (the predicate), `change` (`changed`, `added` or `removed`), and `old` and
`new` (an IRI or a literal's value) where there is one. `shape=` keeps the changes of one shape
and its property shapes, `limit=` (50, at most 500) caps the answer, and `before=` a `seq` gives
the changes before it: pass the last `seq` of a page to get the next one. The answer is read from
the records parsed once per shapes folder, so asking it per shape stays cheap. The Shapes page
shows it on a shape's **History** tab and, for the whole set, as **Saved changes** on Changes,
where **Save** also sends a `note`.

#### Shapes in the data

SHACL shapes that the data itself holds (a model delivered with its shapes, or the shapes our
[schema tools](rml.md#schema-files) write) are read in place, as a layer of their own (#1482): no
import or copy step. Their node shapes (typed `sh:NodeShape`, or the subject of
`sh:targetClass` or `sh:property`) are read from the default graph and every named graph,
whatever `unionDefaultGraph` says, with what they reach through blank nodes, RDF lists and the
objects of `sh:property`, `sh:node`, `sh:qualifiedValueShape`, `sh:and`, `sh:or`, `sh:xone`
and `sh:not`, and of `sh:sparql` and `sh:target`; the prefixes that `sh:prefixes` takes from
another node, such as an ontology, come along with their `sh:declare` (#1723). A shape in
several graphs is their union. The layers are overlaid as generated
< [pack](#shape-packs) < **data** < [own set](#a-datasets-own-shapes), with the rules below for
the own set: the data's model goes over a generic pack, and what the Shapes page writes still
wins over both.

- A write that changes a shape changes what the readers read at their next request: the layer
  is kept per store generation, like the [profile](#dataset-profile). A write is flagged against
  the shapes as they were before it, so a load that brings shapes and data together is not
  checked against its own shapes (validate the dataset after it).
- A caller reads the shapes of the graphs they may read (graph and row rules, as the profile):
  the classes a hidden graph's shapes target fall back to their generated shapes.
- At most 5,000 node shapes are read, the first by IRI; `TripleTrail-Shapes` then adds
  `dataShapes=N; cut=5000`, and otherwise `dataShapes=N` whenever the data holds shapes.
- With [only the classes with shapes](#admin-api) shown (`generatedShapes=false`), a class
  that a data shape targets counts as declared, so a dataset can run on the shapes in its data
  alone.
- The Shapes page lists them under **From the data**, each with the graphs that hold it. A
  change saved on the page goes to the shape's graph, through `/{ds}/data-shape` below, or to
  the own set, over the data's shape, when that is chosen on the shape's **Properties** tab.
- `…/shapes/sparql` holds the layer in the named graph `urn:tripletrail:shapes:data`, and
  [validity](#validity) declarations (`tts:validity`, `tts:time`) in the data's shapes apply.

`/{ds}/data-shape?shape=IRI` changes one of these node shapes where it is (#1512). It is a
write of the dataset, so [graph access](#dataset-access-with-policies), quotas and the audit log
apply; the dataset's own set is not touched.

- `GET` answers `{"shape", "graphs", "editable", "reason"?, "shared", "etag"}`, with the `ETag`: the
  graphs that hold the shape (`null` is the default graph), whether the caller may change it
  and, when not, why, and the property shapes that other shapes share
  (`[{"path", "with": [IRI]}]`). Only the graphs the caller may read count; a shape in none of
  them is a 404. Without `shape`, it answers all of them as `{"shapes": [...]}`.
- `PATCH` with `{"changes": [{"shape", "path"?, "setting" or "constraint", "value", "lang"?}]}`,
  as `POST …/shapes/edit` takes them and all of this shape, writes what they change to the
  shape's graph in one commit and answers `{"shape", "graph", "removed", "added"}`, the numbers
  of triples. The readers use the changed shape at their next request. Every other triple of
  the shape stays, those the editor doesn't show too.
- `"properties": [{"shape", "path", "datatype" | "class" | "node", "name"?, "lang"?}]`, beside
  `changes` or alone, adds property shapes to the shape in the same commit (#1647), before the
  changes, which can then set what they hold. A path the shape has a property shape for already
  is a 409. Property shapes are not deleted here.
- `If-Match` with the `ETag` refuses the change (412) when the shape changed since it was read.
- A 409 names what can't be changed here: a shape in several graphs, a property shape that
  another shape has too (the change would be the other shape's as well), or a path the shape
  has no property shape for in that graph. A caller who may not write the graph gets a 403, as
  does one who may only add to it when the change takes something away. A value the shapes
  vocabulary refuses is a 422.

There are no versions and no rollback for these shapes, unlike the own set's: to go back, write
the old values again. The tripletrail store only.

#### A dataset's own shapes

A dataset can have a shape set of its own: a folder of Turtle files, one per node shape, so
it reads and diffs well. Its node shapes go on top of the generated ones, replacing those with
the same IRI with their property shapes (a generated shape's IRI is `urn:tripletrail:shape:` and
the percent-encoded class IRI), and those whose class one of its node shapes written for the
readers targets (one with an `tts:` annotation, such as `tts:geometry`, and without
`tts:onlyFor`), whatever its IRI; a plain SHACL constraint shape adds to the generated one. A
shape whose only `tts:` annotation is `tts:inProfile` refines the generated one as `tts:refines
true` does (#1419): its class keeps its geometry and properties, and shows in its profiles.
Such a plain shape (only SHACL, RDF and RDFS on it and its property shapes, so not written for
a reader) is no class of its own for the readers when its classes have another node shape: its
property shapes and node-level constraints join each of those, so the REST and GraphQL APIs,
the search and the record forms list the class once, require what it requires, and check a
write against it (#658); validation applies it through its own target. The `sh:name` and
`sh:description` it gives a property are those of the property in each of its classes, in place
of the generated ones (#1736); a name that a class's own shape gives stays. So are the settings
(`tts:`, a unit) that a change on the Shapes page or a refining shape of the same IRI adds to a
plain shape, for every class it targets: it stays no class of its own (#1778). A shape written
for the readers that targets several classes counts for each of them (#1916): one that refines
changes the shape of each class, which keeps its own key, name and properties, and one that
replaces them is a class per target, under the class's local name rather than the shape's
`tts:key` and name, unless a class has a shape of its own. A replacing shape without `tts:instances`
takes the generated shape's count. A shape with the same IRI and `tts:refines true` changes the
shape below instead of replacing it: what it says about the node shape replaces the lower
values of those predicates, each of its property shapes replaces the lower one with the same
`sh:path`, and the rest of the lower shape stays, including property shapes for paths the
data gains later. A refining shape replaces no shape by its class: when no lower shape has its
IRI, it refines the lower shapes for its class in the same way (so an edit of a generated
shape still applies once a pack replaces it), and with none it stays as it is. The Shapes page
writes such shapes. The generated shapes of the other
classes stay, so a class that appears later in the data is still read. A shape is left out with `sh:deactivated true`.
The answer of `GET …/shapes` then says `TripleTrail-Shapes: local; version=N`, and the set's node
`urn:tripletrail:shapes:local` carries `tts:version`.

- `POST /$/datasets/{name}/shapes/customise` writes the generated shapes as the dataset's set,
  one file per class (named by its `tts:key`) and `_set.ttl` for the class hierarchy. The
  generated property shapes come without their profile (`sh:in`, `sh:minCount`,
  `sh:maxCount`): the readers keep taking it from the data, and only what you add is checked
  on writes (#1196). `409`
  when the dataset has a set already; `force=true` starts it again (as a new version).
- `GET …/shapes/files` lists the files of the current version, the version and the kept
  versions; `GET …/shapes/files/{file}` answers one file.
- `PUT …/shapes/files/{file}` (Turtle in the body) adds or replaces a file, `DELETE` removes
  one. Each change makes a new version, kept only when the whole set is valid: else `422`
  with the errors, each naming its file or shape.
- `POST …/shapes/validate` checks the set, or with `file=` the set with the body as that file
  (on an in-memory dataset without `--location` too, against an empty set),
  and answers `{"valid": …, "errors": […]}` without keeping anything.
- `POST …/shapes/rollback?version=N` makes a kept version current again, as a new version.

#### The shapes editor

The UI's **Shapes** page (`/$/ui/shapes/{name}`, #145) reads and changes the shapes through
two requests:

- `GET …/shapes/outline` gives every node shape of the layers together (generated < pack <
  data < own), with `iri`, `classes`, `layer` (`generated`, `pack`, `data` or `own`),
  `overrides` (an own, data or pack shape that replaces a lower one), `refines` (it changes
  the lower one, with `tts:refines`), `file` (the own file that holds it), `graphs` (the graphs
  of the data that hold a [data shape](#shapes-in-the-data), `null` for the default graph),
  `instances`, its
  settings, and `properties`: each property shape's `path`, `iri`, `class` (its `sh:class`) or
  `datatype`, and settings, in `sh:order`.
  Settings are `name`, `description`, `label` and `key` (text; with several languages also
  `nameByLanguage` and the like), `order`, `group`, `viewer` (IRIs), `hidden`
  (`dash:hidden`), `deactivated`, `hiddenFrom` and `onlyFor` (lists of readers), and
  `profiles` (the IRIs of its `tts:inProfile`, node shapes only), `color`, `minZoom`,
  `mergeBelow` and `drawOrder` (the map's `tts:` settings of a node shape), `iriTemplate`
  (`tts:iriTemplate`, the IRI of a new record) and `searchable` (`tts:searchable`, `true` or
  `false`, both written) of a node shape (#1098), `labelPath` (`tts:labelPath`, the IRI of one
  of the shape's property paths) and `validity` (`tts:validity`: `{"start", "end"}`, each a
  property path's IRI or `null` for an open side, written as a node with `tts:start` and
  `tts:end`; a side left out keeps what it is, a path written in Turtle included; or
  `{"path"}`, one path to a period or date) of a node shape (#1168), `facet` and `time` (IRIs of `tts:facet` and
  `tts:time`), `colorBy` (a whole number, `tts:colorBy`) and `orderedPeriod`
  (`tts:orderedPeriod`) of a property shape, and its `colorClasses` (#1168:
  `[{"upTo", "label"}]`, 2 to 8 classes low to high, each `upTo` a number above the one before
  and the last without one, written as an RDF list of nodes with `tts:upTo` and `rdfs:label`;
  `null` removes the list with its cells; otherwise `400`, naming the class). `iriTemplate`, `searchable`, `mergeBelow`, `labelPath` and `validity`
  with a `path`, or `colorBy`, `orderedPeriod` and `colorClasses` without one, answer `400`. An `iriTemplate` is
  checked before it is kept: each `{name}` is `uuid` or a key of the shape's records (as the
  REST API names them, over the shapes of its class it refines), and the braces close; else
  `400`, `edit: iriTemplate …: {name} is no key of the shape: use {uuid} or one of …`. A
  `labelPath` or `validity` path that no property shape of the shape (or of a shape of its class
  below) has answers `400`; a side kept is not checked again. A setting the API can't give, such
  as a sequence or inverse path, reads as `null` and is named in the row's `settingsInTurtle`
  (`labelPath`, `validity`, `validity.start`, `validity.end`, `colorClasses`). Each node shape and property shape also has its `constraints`,
  the SHACL Core constraints it holds, in the forms `…/shapes/edit` takes them (#1136). A
  constraint set in a way those forms cannot give (an inline shape, a list with inline
  members, several values) has no value there and is named in `inTurtle` instead (#1137): the
  Shapes page shows it read-only, to be changed in the Turtle. A property only the generated
  shape has names in `profiled` the constraints it found in the data (`in`, `minCount`,
  `maxCount`): a change to that property copies it into the own file without them, unless the
  change sets one of them itself, and the readers keep taking them from the generated shape,
  made again from the data, where the own property says none (#1186). The
  answer also gives
  `source`, `version`, `versions`, `bound` (the repository, when the set comes from git),
  `editable`, `settings` and `constraints` (the names the edit API takes), and `profiles`: each profile the shapes declare (`a tts:Profile`) or name, with
  its `iri`, `label` (`skos:prefLabel` or `rdfs:label`) and the number of node `shapes` in it, and
  `groups` (#1137): each property group the shapes declare (`a sh:PropertyGroup`) or put a
  property shape in, in `sh:order`, with its `iri`, `label` and `labelByLanguage` (its
  `rdfs:label`s; for TripleTrail's own `tts:Group-Attributes` and `tts:Group-Links`, the
  vocabulary's), `order` and the number of property shapes in it (`properties`), and `set`
  (#1168): the own set's `labelStrip`, `mostSpecificOnly`, `hidesGenerated` and
  `qualityReport`, as the edit takes them (`{}` before it has an own file). It works without `--location` too, read-only.
- `GET …/shapes/form` gives the fields of the page's forms, for a node shape (`node`) and a
  property shape (`property`), read from the editor shapes the server ships
  (`src/shapes/editor.ttl`: SHACL with `dash:editor`). Each field has its `setting`, `label`,
  `description`, `editor` (the `dash:` editor's local name, such as `TextFieldWithLangEditor`
  or `EnumSelectEditor`), `multiple`, and when they apply `datatype`, `pattern`, `min`, `max`,
  the values to choose from (`in`: `{value, label}`) or the `class` whose instances are
  offered (`sh:PropertyGroup`, `tts:Profile`). `nodeConstraints` and `propertyConstraints`
  are the fields of the SHACL Core constraints, each with its `constraint` (the name the edit
  API takes) in place of `setting`, its `form` (how the value is written: `iri`, `count`,
  `term`, `terms`, `iris`, `langs`, `flag`, `pattern`, `flags`, `nodeKind`, `severity` or
  `text`), and its help text as `description`. A value to choose from can carry a
  `description` too: `datatype` offers the XSD and GeoSPARQL literal types (`geo:wktLiteral`…),
  each with a line on what it holds. The Shapes page builds its **Constraints** block and
  **+ Constraint** menu from these fields alone.
  The web UI draws these, and the record forms, with one renderer, the ES module
  `/$/ui/core/forms.js` (#41; it was the classic script `/$/ui/forms.js`, which now answers
  404). Import it (`import * as Forms from "/$/ui/core/forms.js"`); the admin pages also find
  it as `window.TripleTrailForms`, which `/$/ui/admin/modules.js` sets before they run. Editors and viewers are looked up by the local name of a field's
  `dash:editor` or `dash:viewer` (`BooleanSelectEditor`, `EnumSelectEditor`, `TextAreaEditor`,
  `TextAreaWithLangEditor`, `TextFieldEditor`, `DatePickerEditor`, `DateTimePickerEditor`,
  `URIEditor`; `LiteralViewer`, `URIViewer`, `LabelViewer`, `ImageViewer`), else chosen by the
  field's values, and a page may register its own with `registerEditor` and `registerViewer`.
  Values come from the data, so the viewers link only `http` and `https` IRIs and show any
  other IRI (`urn:`, `javascript:`…) as text; `ImageViewer` shows only web images, fetched
  without a referrer, so their host does not learn which record shows them.
- `GET …/shapes/diagram` (#1106) gives the node shapes of the outline as a class diagram,
  the one the page's **Diagram** draws: `{"shapes": [{"iri", "name", "classes", "layer",
  "instances", "parents", "attributes", "links"}]}`. `parents` are the shapes of the classes
  just above the shape's classes (`rdfs:subClassOf` in the data or the shapes, nearest only); an attribute is
  `{"path", "name", "kind", "multiplicity"}`, with `kind` the local name of its datatype, class
  or node kind; a link is a property shape whose values are another shape's (its `sh:node`, or
  its `sh:class` targeted by a shape drawn), `{"path", "name", "target", "multiplicity"}`. The
  multiplicity is `1`, `0..1`, `1..*`, `2..5`… from `sh:minCount` and `sh:maxCount`.
  `layer=own,pack,generated` (a comma list) keeps those layers' shapes, and `format=mermaid`
  answers the diagram as a Mermaid `classDiagram` (`text/vnd.mermaid`), one class per shape
  named after it (a name used twice gets `_2`), `<|--` for a parent and `-->` for a link,
  labelled with the property's name and its multiplicity. Another `format` answers `400`.
- `POST …/shapes/edit` with `{"changes": [{"shape", "path"?, "setting", "value", "lang"?}]}`
  changes settings in the own set and keeps it as its next version (`{"version", "changed"}`).
  `path` picks the property shape of that `sh:path` (none: the node shape itself); `value:
  null`, `""` or `false` removes the setting; a text replaces the values of its `lang` only;
  `hiddenFrom` and `onlyFor` take a list of reader names, `profiles` a list of IRIs.
  `"set": {...}` (#1168) sets the own set's settings, for all of its shapes, on its
  `tts:ShapeSet` node (in `_set.ttl` when no own file has one): `labelStrip` (a regular
  expression or a list), `mostSpecificOnly` (`true` or `false`), `hidesGenerated` (reader
  names) and `qualityReport` (graph IRIs). A key left out stays as it is; `null`, `false`, `""`
  or `[]` removes it, from every own file that says it. A pattern that is no regular
  expression, an unknown reader or a key the set has not answers `400`.
  A change with `constraint` in place of `setting` sets a SHACL Core constraint (#1136),
  named by the local name of its predicate, and `value: null` (or `""`, `[]`, `false`)
  removes it:
  - on a property shape (with `path`): `class`, `datatype`, `equals`, `disjoint`,
    `lessThan`, `lessThanOrEquals`, `node`, `qualifiedValueShape` and `not` take an IRI;
    `minCount`, `maxCount`, `minLength`, `maxLength`, `qualifiedMinCount` and
    `qualifiedMaxCount` a whole number of 0 or more; `nodeKind` one of `IRI`, `BlankNode`,
    `Literal`, `BlankNodeOrIRI`, `BlankNodeOrLiteral`, `IRIOrLiteral`; `pattern` a regular
    expression and `flags` its flags (`s`, `m`, `i`, `x`, `q`); `uniqueLang` and
    `qualifiedValueShapesDisjoint` `true`; `languageIn` a list of language tags; `and`, `or`
    and `xone` a list of shape IRIs; `minInclusive`, `minExclusive`, `maxInclusive`,
    `maxExclusive` and `hasValue` a value, and `in` a list of values. A value is a number, a
    boolean or a text (a literal of that type), `{"iri"}`, or `{"value", "datatype"?, "lang"?}`.
    A range bound (#1304) is written in the property's `sh:datatype` (its own shape's, else
    the one below, such as the generated shape's) and must be a value of it (XSD's numbers,
    dates, times, `gYear`, `duration` and `boolean` are checked); without one it must be a
    number or a date, typed as one. Anything else answers `400` naming the constraint, with
    or without `dry=true`. The Shapes page checks a bound with a dry edit before it goes in
    the draft, and shows the `400` under its box.
  - on a node shape or a property shape: `severity` (`Violation`, `Warning`, `Info`, `Debug`
    or `Trace`) and `message` (a text, replacing those of its `lang` only);
  - on a node shape (without `path`): `closed` (`true`) and `ignoredProperties` (a list of
    IRIs).

  The body can also make and delete shapes (#1229), before its `changes`, which can then set
  what they hold: `"shapes": [{"iri", "targetClass"?, "name"?, "lang"?}]` makes a node shape
  (`a sh:NodeShape`, its `sh:targetClass` and `sh:name`) in a new file named after it, and
  `{"iri", "delete": true}` deletes a node shape of the own set with its property shapes (a file
  left empty goes, and the answer names it in `removed`). `"properties": [{"shape", "path",
  "datatype" | "class" | "node", "name"?, "lang"?}]` adds a property shape (`sh:path`, at most
  one of `sh:datatype`, `sh:class` or `sh:node`, and `sh:name`) to a node shape, a generated or
  pack shape getting a refining shape first, and `{"shape", "path", "delete": true}` deletes one
  of the own set. A shape or property that exists already answers `409`, and so does deleting
  one that comes from the generated shapes or the pack, also when the own set refines it (hide it
  from the readers instead); a `lang` that is no language tag answers `400`, and one
  that is nowhere answers `404`.

  Lists are written as RDF lists, and a removed list goes with its cells. A value of the wrong
  form, or a constraint on the wrong kind of shape, answers `400` naming the constraint. The body
  can also hold `"profiles": [{"iri", "label"}]`, profiles to declare (`a tts:Profile ;
  skos:prefLabel`) in the own file that declares profiles, or a new `profiles.ttl`; with
  them, `changes` may be empty. `"groups": [{"iri", "label"?, "lang"?, "order"?}]` makes,
  renames and orders property groups (#1137): `a sh:PropertyGroup`, the `rdfs:label` of `lang`
  (none: without a language) and `sh:order` replaced, a key left out unchanged and `null`
  removing it, in the own file that declares the group, else the one that declares groups, else
  a new `groups.ttl`. A group of a lower layer (or TripleTrail's own) is copied there first, and
  a group declared in a higher layer takes its label and order from there, by predicate. A shape that is not in the own set
  yet (generated, or from the pack) gets a file of its own first, holding a shape that refines
  it (`tts:refines true`, below) with the changed settings and property shapes only, so the
  rest, and properties the data gains later, still come from below. The changed files are rewritten from their triples, so their comments and
  layout are not kept. The whole set is checked before it is kept (`422` otherwise); an
  unknown shape or path answers `404`, an unknown setting or a wrong value `400`. With
  `dry=true` (or `1`, or empty; `false` and `0` make the change, other values are `400`)
  nothing is written and the answer gives the changed `files` as text, also for a
  set bound to git or a dataset attached read-only, whose other changes answer `409`; with
  `all=true` as well, `files` holds every file of the set as it would be, which the page's
  **Map** preview on its Changes page sends to `POST /{ds}/tiles/preview`.

  With `dry=true&validate=true` (#1165) the dry edit is also validated, and nothing is saved:
  the dataset's data is validated with the validation reader's shapes as they are and as the
  changes would make them, and the answer is `{"changed", "validation"}`, `changed` naming the
  files the edit changes and `validation` as for a [proposal](#proposed-shape-changes-tripletrail-enterprise)
  (`status`, `before`, `after`, `new`, `gone`, `newByShape`, `goneByShape`, `newResults`,
  `goneResults`, `ms`, or `compared: false` and `moreByShape`). `validate=true` without
  `dry=true` answers `400`. A body with no `changes`, `profiles` or `groups` (`{}`) validates
  the shapes as they are, once (#1166): `current` is `true`, `changed` empty, and every
  result comes as a new one (`before` 0, `after` the results now). `violations` says how many of
  the `after` results are of severity `sh:Violation` (#1662). What is validated:
  - `shape=<IRI>` validates one node shape, before and after: the other node shapes keep only
    what that one refers to (`sh:node`, `sh:and`…), without targets. A shape in neither set
    answers `404`.
  - `graph=<IRI>` (repeatable, `default` for the default graph) chooses the data, else the
    default graph (with `--union-default-graph`, all graphs). One graph is validated where it
    is, without a copy. Several graphs are validated as one: their union is made in a copy
    (by term id, sharing the store's quads, when the default graph is among them; otherwise
    as a copy of their quads). An unknown graph answers `404`. The generated shapes are made from
    the graphs that are validated (#2027), so a value in another graph is not missing to them.
  - `inferred=true` adds the graph that keeps the dataset's RDFS or OWL 2 RL entailment
    (`POST /$/datasets/{name}/entailment`, `--rdfs`, `--owl-rl`: see [Admin API](#admin-api)), so targets reach subclasses' instances; without one kept, `400`.
    SHACL rules (`sh:rule`) run during validation either way.

  The preview is a read of the dataset under the caller's limits: it ends at the query time
  limit (`timeout`, at most the dataset's), with `status: "failed"` and its `error`, and counts
  results as a proposal does. In memory, a union of graphs (several `graph=`, or
  `inferred=true`) is copied only when the quads it copies fit the budget the facet indexes
  have, a quarter of the dataset's `maxMemory` or of the server's `--memory-limit` (the lower;
  with neither, of the machine's memory), at 200 bytes a quad. On the tripletrail store, with
  the default graph among them, the default graph is shared, not copied, and does not count:
  only the named graphs added to it do. Past it the preview is `failed`, with
  an `error` that names the number of quads, before anything is copied. One graph is never
  copied. Changing shapes needs a dataset admin, who reads all of the
  dataset's data, so no row rules apply to it; other callers get `403` before anything is read.
  One preview runs at a time on a dataset (`503` for the next).

The check parses every file and then checks the `tts:` annotations: terms the vocabulary
defines, readers that are readers, colours `#rrggbb`, zooms from 0 to 24, keys used once
among the node shapes and once among a node shape's property shapes, one `sh:path` per
property shape, IRIs as targets, and computed facets' patterns (`tts:select`): inlined as
the map runs them (variables renamed, after `?f a <class> .`), they parse, balance their
braces, bind `?value` and call no `SERVICE` but TripleTrail's own (`st:`, window, `pgr`,
path). File names are letters, digits, `_`, `-` and `.`, ending in
`.ttl`.

The set is kept in the store directory's `shapes` folder (for an in-memory dataset, under the
server's `--location`, in `.shapes/{name}`; without one, `409`): `v1`, `v2`… with `CURRENT`
naming the current one. The last 10 versions are kept. Changing the set needs the server's
admin rights or, with access control, the dataset's admins; a dataset attached read-only
has its shapes read, not changed (`409`).

The shapes go with the data: a snapshot and a store backup (`kind=store`) copy the folder
into the copy, so a restore, or attaching the copy, brings them back (an N-Quads backup holds
the data only). A swap gives the alias's new target the old target's shapes when it has none
of its own. Detaching an in-memory dataset removes its shapes; a disk dataset's stay in its
directory, removed with it by `delete-files=true`.

#### Shape packs

A shape pack is a set of shapes written once for a domain (a data standard such as RINF, a
company's model) and installed on each dataset that holds such data. It is a layer between
the generated shapes and the dataset's own set (#148): its node shapes replace the generated
ones as an own set does (by IRI, or by the class a shape written for the readers targets),
and the dataset's own set goes on top of both. So a dataset follows the pack, and a file of
its own set overrides the pack for that class only. The answer of `GET …/shapes` then starts
`TripleTrail-Shapes` with `pack NAME@VERSION`: `pack rail@1.0`, or
`pack rail@1.0; local; version=3` with an own set.

```bash
curl -X PUT -H "Authorization: Bearer $ADMIN" http://localhost:7878/$/datasets/rinf/shapes/pack \
  -d '{"name": "rail", "version": "1.0", "files": {"Station.ttl": "@prefix sh: …"},
       "source": {"repository": "https://github.com/acme/rail-shapes.git"}}'
```

- `PUT /$/datasets/{name}/shapes/pack` installs a pack, in place of the one installed:
  `name` and `version` (letters, digits, `_`, `-`, `.` and `+`), `files` (file name to
  Turtle, at least one) and, optionally, `source` (`repository` becomes the pack's
  `tts:source`). The files are checked as an own set's are (`422` with the errors); nothing
  changes when they fail. It answers `{"name", "version", "files", "replaced"}`, `replaced`
  naming the pack it replaced. A new version of a pack keeps the dataset's own set.
- `PUT …/shapes/pack` with `{"git": {"url", "tag", "path", "user", "tokenFile"}}` in place of
  `files` reads the pack from a tag of a git repository (or `ref`: a branch, `HEAD` or a full
  ref; not both): the `.ttl` files under `path`, fetched and checked as a
  [git binding's](#shapes-from-a-git-repository) are (the same URL, token and
  `--git-fetch-mb` rules; `502` when the fetch fails). The pack is named after the
  repository (`rail-shapes` for `…/rail-shapes.git`) and versioned by the tag, or by the
  commit's first 12 digits for another ref, unless `name` and `version` are given; its
  `source` is the repository, ref, path and commit, the commit also as `tts:commit` on
  `<urn:tripletrail:shapes:pack>`. Unlike a binding, a pack from git is read once: install the
  next tag to upgrade. As a binding does, it names files and URLs of the server (`tokenFile`,
  `file://`), so with access control it needs the group `tripletrail:admin` (`403` for a
  dataset's admins, who install a pack's `files`).
- `GET …/shapes/pack` answers `{"installed", "name", "version", "source", "files"}`, each
  file with its `name` and `bytes`.
- `DELETE …/shapes/pack` removes the pack (`404` when there is none); the generated shapes
  are read again where the own set has no shape.
- `PUT …/shapes/pack?dry=true`, with either body, checks the release before it is installed
  and keeps nothing (the same rights; a pack from git is fetched). `dry` is `true`, `1` or
  empty, or `false` or `0` for an install; any other value is `400`, as for `…/shapes/edit`. It answers `200` with a
  report: `valid` and `errors` (each naming its layer, `pack:` or `own set:`; with errors the
  rest is left out); `name`, `version` and `replaces` (the installed pack, or `null`);
  `added`, `removed` and `changed`, the IRIs of the named node shapes the release adds, drops
  and changes against the installed one (a shape with its property shapes, compared
  canonically); `overrides`, the own set's shapes that meet a shape of the release
  (`{"shape", "packShape", "how"}`, `how` being `iri`, `refines` or `class`, as the layers
  above apply them); `orphaned`, the own shapes that met a shape of the installed release and
  meet none of the new one, and so would stand alone after the upgrade (`packShape` the
  installed one's); and `noData`, the release's node shapes whose `sh:targetClass` has no
  instance in any graph of the dataset (`{"shape", "class"}`; a check that runs out of the
  query timeout counts as found).
- `tripletrail serve --pack DIR` installs the pack in a folder as the datasets open: on the first
  `--dataset`, or `--pack NAME=DIR` on another `--dataset` or `--attach` (repeatable; not a
  `--follow` replica, which has [no shapes of its own](#read-replicas) until it is promoted). The folder holds the pack's `.ttl`
  files and, optionally, `pack.json` with its `name`, `version` and `source` (as in a `PUT`);
  without one the pack is named after the folder, version `local`, and one that cannot be
  read is an error. A release already installed (the same
  name, version, source and files) is left as it is, so a restart changes nothing; another replaces
  the installed one as a `PUT` does, keeping the own set. A pack that does not check, or a
  dataset that is in memory without `--location` or read-only, stops the server from starting.
- `tripletrail shapes check --pack DIR` makes the same check without a server, on folders of
  `.ttl` files: `--installed DIR` (the release installed now), `--own DIR` (the own set) and
  the data as `--data FILE…` or `--location DIR [--dataset NAME]` (without either, `noData`
  is `null`). It prints the report as text, or as the JSON above with `--json`, and exits
  with status 1 when a set has errors, and with `--strict` also when an override would stand
  alone.
- `tripletrail shapes import-atlas FOLDER --out DIR` writes the shapes of
  [RINF Atlas](https://rinf-atlas.matdata.eu) (SHACL node shapes with `atlas:` annotations,
  the `.ttl` files of `FOLDER`) as a shape set, one file per node shape, to start a pack from.
  `atlas:key`, `color`, `minZoom`, `drawOrder` and `labelPath` become the `tts:` terms of the
  same name; every node shape gets the `tts:labelStrip` of RINF's validity period
  (` (from YYYY-MM-DD until YYYY-MM-DD)` at the end of a label), which RINF Atlas takes out of
  its labels too; `atlas:geometryPath` (each branch of an alternative) and `atlas:geometryFrom P`
  (each geometry path of the set behind `P`) become one `tts:geometry`, an
  `sh:alternativePath` when there are several, so a feature with a geometry on two branches
  has both (RINF Atlas takes the first); then, as RINF Atlas derives a geometry round after
  round, a way for each of two more rounds, behind `P` and one (two) more
  `atlas:geometryFrom` links of the set, for the features the ways before gave none (a
  detector takes its track's section's); `atlas:lineBetween ( A B )` becomes a last way
  with `tts:lineBetween`, each end every geometry path of the set behind `A` or `B`, for the
  features without a geometry of their own; `atlas:enabled false` becomes `sh:deactivated`;
  facets of kind `terms` and `boolean`, `range` and `text` get `tts:facet`
  `tts:Facet-Values`, `-Range` and `-Text`, `link` facets none, with `atlas:facet` as `tts:key`
  and the label as `sh:name`; `atlas:colorClasses` become `tts:colorClasses`, a facet's
  `atlas:unit` (a QUDT unit's local name) `qudt:hasUnit`, and a node shape's `atlas:order` its
  `sh:order` (its place in the map's legend), and a facet's `atlas:colorBy` `tts:colorBy`; the
  facets of an `atlas:shared` shape go to every node shape. The views in the folder's `views/`
  become `tts:MapView`s (`view-{key}.ttl`): `atlas:viewClass` names the class of the node
  shape with that key (`tts:showsClass`), `atlas:filter` becomes `tts:filter` and an
  `atlas:colorBy` naming a facet or check `tts:colorFacet` (one on a facet none of the
  view's classes has is counted, as the map leaves it out). A view's facets
  (`sh:property [ atlas:facet ; sh:order ]`) become `tts:listsFacets`, by their order, after the
  facet of its group picker (`atlas:groupBy`), when some class of the set has them. A view's requirement checks
  (`atlas:check`) become computed facets (`tts:select`, `tts:onlyFor tts:Reader-Map`) of the
  classes it checks (`atlas:checkClass`): `atlas:Meets`, `atlas:DoesNotMeet`, or
  `atlas:whenMissing` (default `atlas:NoData`) for a feature without a compared value, none
  where `atlas:appliesWhen` does not hold, with `atlas:impliedValue` and `atlas:termValue`
  as in RINF Atlas, and the summary (`atlas:summaryCheck`, the worst result) when there are
  several. The section class (`atlas:checkSection`) gets each as the best result of its
  parts, the checked features that take their geometry from it (`atlas:geometryFrom`).
  The set hides the generated shapes from the map (`_set.ttl`: `<urn:tripletrail:rinf-atlas:set>
  a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map ; tts:mostSpecificOnly true`), so the map shows the atlas's classes
  and not every class with a geometry (on RINF, 31 layers instead of 45 with `NetPointReference`
  and `Point`); not with `--hidden-from map` (#446). It also files each instance under its
  most specific class, as the atlas does (`tts:mostSpecificOnly`, #448): on RINF, a track typed
  with a more specific track class is in that collection only. Record facets (`atlas:kind "record"`, one
  object per value of the path with the fields of `atlas:field`) are not carried over, as a
  TripleTrail facet holds single values: standard error names each, `not carried over: record
  facet KEY of CLASS (fields …)`, for RINF Atlas to keep. What else TripleTrail has no reader
  for (`atlas:geometry`, the group pickers and listed facets of views, the vehicle
  compatibility rules) is left out and counted on standard error. The same folder gives the
  same files again, byte for byte (#560): the lists built from several values follow their
  text, not the order a parse gives them. `--hidden-from READER` (repeatable) adds `tts:hiddenFrom` to the node shapes and their property shapes, for a pack
  with other shapes for that reader (a subclass's shape for that reader inherits none of them), and
  `--prefix` starts each file name.

`customise` starts the own set from what is read without one: the generated shapes with the
pack's on top. Each file it writes then holds a copy of the pack's shape, which overrides
later versions of the pack; remove the files of the classes you do not change to keep
following the pack for those. The pack is kept in the shapes folder's `pack` subfolder, with
`pack.json` naming it (a pack from git keeps its fetched objects in `.pack-git`, not copied,
and removed with the pack). A new pack is written aside and moved in place; a server that
stops halfway keeps the old pack, put back when it is next read. The pack goes with the data
as an own set does (snapshots, store backups, swaps). Installing and removing need the same rights as changing the own set; a read-only
dataset answers `409`. A dataset bound to a git repository can have a pack too: the
repository gives the own set.

#### Shapes from a git repository

A dataset's set can come from a git repository instead, the way a team keeps its shapes:
the repository is the master, and the server pulls from it. The server fetches the ref (only
its last commit), reads the `.ttl` files under the path (subfolders included, read as one
set), checks them as above and saves them as the next version, naming the commit. A commit
that fails the check leaves the shapes as they were; the error is kept for
`GET …/shapes/git`. `GET …/shapes` then says
`TripleTrail-Shapes: git; version=N; commit=<hash>`, and `urn:tripletrail:shapes:local` carries the
repository URL as `tts:source` and the commit as `tts:commit`.

```bash
curl -X PUT -H "Authorization: Bearer $ADMIN" http://localhost:7878/$/datasets/rinf/shapes/git \
  -d '{"url": "https://github.com/acme/rail-shapes.git", "ref": "main", "path": "shapes",
       "tokenFile": "/run/secrets/shapes-token", "webhookSecretFile": "/run/secrets/hook",
       "poll": 600}'
```

- `PUT …/shapes/git` binds the dataset (and takes the forge settings of proposals, below). `url` is `https://`, `http://`, `file://` or `ssh://`;
  `ref` a branch, `HEAD` (the default) or a full ref (`refs/tags/v2`); `path` a folder (the
  root by default). `tokenFile` is a file on the server with a token, sent over https as the
  password (`user`, default `x-access-token`; GitLab takes any); an http(s) URL with a user or
  password in it is refused (`400`), so a token never shows up in the binding or the shapes. `poll` pulls every that many
  seconds. The binding is kept only when its first pull gives a valid set: else `422` (the set
  fails the check) or `502` (the fetch fails), and nothing changes, the last pull of a binding
  in place included. A pull is "unchanged" only for the same repository, ref, path and commit. Binding names files and
  URLs of the server, so it needs the server's admin rights, also with access control.
- `GET …/shapes/git` shows the binding (without the server's paths) and the last pull: when,
  its commit and version, or its error.
- `POST …/shapes/pull` pulls now: `{"commit", "version", "changed"}`, `422` when the commit
  fails the check, `502` when the fetch fails. It is open to the dataset's admins, and to push
  webhooks signed with the binding's `webhookSecretFile`: GitHub's `X-Hub-Signature-256`
  (send the payload as `application/json`) or GitLab's `X-Gitlab-Token`.
- `DELETE …/shapes/git` unbinds the dataset; its set stays, editable again.

While bound, the files, customise and rollback requests answer `409`. The server also pulls
each bound dataset when it first sees it (at start, or when it is attached). The fetched
objects are kept in the shapes folder's `.git` (not copied with the shapes); `file://` and
`ssh://` repositories need the `git` and `ssh` programs, `https://` none. https servers are
checked against the Mozilla root certificates. `--git-fetch-mb` (`TRIPLETRAIL_GIT_FETCH_MB`, 256
by default, 0 for no limit) caps a pull: a fetch that adds more than that many MiB to the
`.git` folder is stopped and its pack dropped, and the `.ttl` files read from the commit may
take that many MiB together, at most 10,000 files. Either answers `502` naming the limit.
Workspace pulls get the same fetch cap, and read within the workspace's own caps. The feature
`git` of the server crate (on by default) builds this in.

The pull records where each file is in the repository (`files` of the version's source), for
proposals.

#### Proposed shape changes (TripleTrail Enterprise)

On a bound set, the shapes editor's changes can be proposed as a pull request on the
repository (#145, licence feature `review`): the server commits the changed files onto the
commit it last pulled, on a new branch, through GitHub's or GitLab's REST API (no git push),
and opens a pull request (a merge request on GitLab) against the bound branch (the
repository's default branch for `HEAD`). The repository's review decides; when the request is
merged, the push webhook pulls the new commit as for any push, so publishing is the merge.
Proposing needs the right to change the dataset's shapes (its admins, or the admin token),
or a place in the dataset's `shapeEditors` (see [dataset access](#dataset-access-with-policies)): shape
editors propose, dry-run and refresh proposals, and change nothing else on the server; the
proposal records who proposed it (`by`).

```bash
curl -X POST -H "Authorization: Bearer $ADMIN" -H 'Content-Type: application/json' \
  http://localhost:7878/$/datasets/rinf/shapes/proposals \
  -d '{"title": "Stations in English", "description": "For the public map.",
       "changes": [{"shape": "https://example.org/pack/rail#Station", "setting": "name",
                    "value": "Railway station", "lang": "en"}]}'
```

- `POST …/shapes/proposals` takes the body of `…/shapes/edit` (`changes`, `profiles`) with a
  `title` (at most 200 characters) and a `description`. The changes are checked as an edit is;
  a changed file keeps its path in the repository, a new one goes under the binding's `path`.
  `201` with the proposal: `proposal` (its number), `title`, `by` (the caller's agent, `admin`
  for the admin token), `at`, `forge`, `branch` (`tripletrail/{dataset}-shapes-{n}`), `base`,
  `commit` (the pulled commit it starts from), `files`, `number` and `url` of the pull request,
  and `status` (`open`). `400` without a title or when nothing changes, `403` without a licence
  that covers `review`, `409` when the set is not bound or not yet pulled, is bound to a tag
  (a pull request needs a branch), was pulled before the paths were recorded (pull again: an
  unchanged pull records them), or the binding has no token, `502` when the forge refuses (its
  answer, cut to 300 characters). A proposal the forge refused is kept with `status`
  `failed` and its `error`, so the next one takes the next number and branch (the failed
  one's branch may be left on the repository).
- Each proposal says what it changes (`effects`), and so does its pull request's description:
  for each reader (`readers`: `map`, `describe`, `search`, `validation`…) the node shapes it
  would read that it did not (`added`), no longer read (`removed`), and those it reads
  differently (`changed`: `settings` when the node shape's own settings change, and
  `rowsAdded`, `rowsRemoved`, `rowsChanged`: its property shapes by `tts:key` or `rd:key` as
  it is, else by the path written as N-Triples terms, `<http://example.com/x>`, blank nodes
  written out); and for each profile (`profiles`) the node shapes that join it or leave it.
  Readers and profiles without a change are left out. The pull request's description puts
  readers with the same effect on one line, names the first 10 shapes, rows and files of each
  list and counts the rest, writes names as inline code without backticks or control
  characters (cut to 200 characters), and keeps the effects under 30,000 characters and the
  proposal's description under 20,000; the whole `effects` stay in the proposal. `POST …/shapes/proposals?dry=true` answers the
  same without asking the forge: `files` (`path`, `new`, `text`) and `effects`, `200`.
- Once the pull request is open, the server validates all of the dataset's default graph
  with the validation reader's shapes as they are and as proposed, in the background, and
  keeps the result as the proposal's `validation`. Both sets are checked on one snapshot of the
  store, so they see the same data; writes go on meanwhile (the check does not hold the
  store's dictionary lock) and are not seen by it; with `--union-default-graph`, the default graph is the
  union of the dataset's graphs and is copied once, whole, for the check. One validation runs
  at a time on the server, at most an hour; the others wait. `validation` has `status`
  (`queued`, `running`, `done`, `failed` with an `error`, or `interrupted` when the server
  stopped before it was done), `before` and `after` (how many results each set gives), and
  `new` and `gone`: results told apart by their
  [finding key](validation-and-reasoning.md#finding-keys) (focus node, path, value, source
  shape by its stable IRI, constraint component and severity). A listed result also has its `messages`
  (#2026), each a `text` and, when it has one, a `language`. In the answer, a blank source
  shape is written out, IRIs are as they are and other terms as in N-Triples. The rows by shape
  give a shape without an IRI a `label` too, its node shape and its name or path ("Section › Maximum speed", #1741). With them come `newByShape` (the 20 shapes with the most new results) and
  `newResults` (the first 20), `goneByShape` and `goneResults` (the same for gone results,
  of which the first 10,000 are kept to list), and `ms`. Results are counted as they are found, some 40 bytes
  for each distinct one (about 75 MB for 3 million results on 1 million nodes); past 4 million
  distinct results, `compared` is `false` and `moreByShape` gives the shapes with more results
  than before (`before`, `after`) in place of `new`, `gone` and the lists.
- The validation is posted on the pull request as a comment (if posting fails, `comment` says
  why): the counts and the new results by shape. The new results themselves (focus nodes and
  values, which are data) are listed there only when the binding has `reviewResults: true`:
  who may read the repository need not be who may read the data. The proposal on the server
  keeps them either way. `validate=false` skips the validation; a dry run validates at once
  only with `validate=true`, within the request's time limit (`timeout`, and the dataset's
  limits), answers it as `validation`, and gets `503` while a background validation runs.
- `GET …/shapes/proposals` lists them, newest first (the last 100 are kept in the shapes
  folder's `.proposals.json`, not copied with the shapes), with `licensed` and `bound`.
  `GET …/shapes/proposals?refresh=true` first asks the forge about the pull requests of the
  20 newest `open` proposals: a merged one gets `status` `merged`, a closed one `closed`
  (GitLab's `locked` too), and each gets `checked` (when), or `statusError` when the forge
  could not say (its status stays). A plain list does not call the forge. A refresh spends
  the server's review token, so it is a change: it needs the right to change the dataset's
  shapes (its admins, or the admin token) or a place in its `shapeEditors`, and the audit log records it. It is bounded: a
  proposal checked in the last minute is not asked again, one refresh runs at a time for a
  dataset (another caller meanwhile gets the list as it stands), and each question waits at
  most 10 seconds, all of them at most 30. `403` without a licence that covers `review`,
  `409` when the set is not bound or the binding has no token.
  The Shapes page refreshes when its **Proposals** list is opened.
- The binding says which forge: `forge` (`github` or `gitlab`; read from the URL for
  `github.com` and hosts named `gitlab…`), `api` (by default `https://api.github.com`,
  `https://{host}/api/v3` for GitHub Enterprise, `https://{host}/api/v4` for GitLab), `project`
  (`owner/repo`, or the GitLab project's path; by default the URL's path) and
  `reviewTokenFile`, a file on the server with a token that may push branches and open pull
  requests (by default the `tokenFile`, which pulls may use read-only). The token is sent only
  over https, or plain http to this machine; an `api` that is neither is refused (`400`), and
  `reviewResults` (`true` or `false`, by default `false`) says whether the pull request's
  comment lists new validation results.

The build without the feature `enterprise` (or `git`) answers `501`.

### Workbench workspaces

A workspace (#400) is a sandbox of the workbench for developing shapes, rules, queries and
pipelines on a copy of some data. It is a folder of files and a scratch store built from them;
it never writes to a dataset.

```
data/      RDF (.ttl, .nt, .nq, .trig, .rdf, .jsonld, .n3, optionally .gz): the default graph
shapes/    SHACL shapes: graph <urn:tripletrail:workspace:shapes>
rules/     SHACL-AF rules: graph <urn:tripletrail:workspace:rules>
queries/   updates/   lift/   tests/   pipeline.yaml   README.md
```

```sh
# Make one, with files
curl -X POST http://localhost:7878/$/workspaces -H 'Content-Type: application/json' \
  -d '{"name": "track shapes", "files": {"shapes/track.ttl": "…"}}'
# Copy 500 tracks of rinf and what they point to, two hops out, to data/sample-rinf.nt
curl -X POST http://localhost:7878/$/workspaces/$ID/sample -H 'Content-Type: application/json' \
  -d '{"dataset": "rinf", "classes": ["http://data.europa.eu/949/Track"], "instances": 500, "hops": 2}'
# Query everything
curl http://localhost:7878/$/workspaces/$ID/sparql --data-urlencode 'query=SELECT …'
```

- `GET /$/workspaces` lists the caller's workspaces; `POST` makes one (`name`, `lifetime`
  `scratch` or `saved`, `files` as `{path: text}`), `201` with its `id` and `Location`.
- `GET /$/workspaces/{id}`: its files with their sizes and triples (and `sampled` for a file a
  sample wrote, through edits, until it is deleted or a pull writes over it), when it expires, and the graphs. `POST` (or `PATCH`) with `name` or `lifetime` changes them; `DELETE` deletes it.
- `GET`, `PUT` and `DELETE /$/workspaces/{id}/files/{path}`: one file. An RDF file that does not
  parse is refused with `400` and the parser's message, starting with the file's path.
- `POST /$/workspaces/{id}/sample`: `dataset`, `classes` (IRIs), `instances` per class (default
  100), `hops` (default 2: the instances' triples and those of the nodes they point to),
  `perNode` (most triples read per node, default 200) and `file` (default
  `data/sample-<dataset>.nt`, replaced if there; not `.gz`). It reads every graph of the dataset and
  follows outgoing triples only, takes a turn on the dataset like a query and stops at its
  timeout (`503`). It answers how many instances, nodes and triples it took, and
  `"truncated": true` when it stopped at the workspace's triple cap.
- `POST /$/workspaces/{id}/check` with `{"path": …, "text": …}` checks a file as the server
  would read it, without writing it (#409): RDF syntax, shapes and rules that compile (in
  `shapes/`, `rules/`, or a test's `shapes.ttl` or `rules.ttl`), a query (`.rq`) or update
  (`.ru`) that parses, YAML and JSON. It answers `{path, valid, errors}`; a path a workspace
  can't hold is `400`. Other files are text and pass.
- `/$/workspaces/{id}/sparql`, `/query`, `/explain`: the SPARQL Protocol on the scratch store.
  It holds what the files hold, so updates answer `405`: change the files instead (an
  overlay's store takes them, see below).
- `POST /$/workspaces/{id}/overlay` with `dataset` makes the workspace an **overlay** of a
  dataset (#406): its scratch store becomes the dataset's quads as they are now, read only,
  with the files of `data/`, `shapes/` and `rules/` on top, and its own changes kept apart.
  Updates (to `…/update`, or to `…/sparql` in any form, from callers who may change the
  workspace), validation,
  inference and the pipeline (whose first step starts from the dataset) work on the whole
  dataset; the dataset is never written, and its writers are not held up. Nothing is copied:
  the overlay shares the dataset's sorted segments and keeps its changes in runs beside them
  (its memory grows with its changes, not with the dataset), and a dataset kept on disk shares
  its memory-mapped files. The dataset must be in a TripleTrail store (`400` otherwise) that the
  caller may read. Taking a dataset again drops the changes.
  - `GET …/overlay`: the dataset, when it was taken (`at`), its `quads`, and about how many
    quads changed (`changes`, an upper bound; `null` until the store is first used).
  - `GET …/overlay/patch?format=rdf-patch|added|removed`: the changes, as an RDF Patch
    (`TX`, `D` rows, `A` rows, `TC`; the default) or the `added` or `removed` quads as N-Quads,
    for an explicit, reviewed apply to the dataset. The graphs of `shapes/` and `rules/` are
    left out; quads of `data/` files are changes like any other.
  - `DELETE …/overlay/changes` drops the changes (back to the dataset as taken);
    `DELETE …/overlay` makes it a plain workspace again.
  - Up to `--workspace-max-overlay-changes` (10,000,000) changed quads: past it, updates
    answer `413` until the changes are dropped; queries go on. A pipeline's store may hold the
    dataset's quads plus as many, and keeps snapshots of steps up to the dataset's quads plus
    `--workspace-max-triples`.
  - The changes are in memory only: after a restart the overlay answers `409` until the
    dataset is taken again or the overlay dropped. A changed file of `shapes/` or `rules/` is
    loaded again in place, keeping the changes; a changed file of `data/` starts the overlay
    over from the dataset as taken. Pipeline exports reach the store once the changes are
    dropped. An idle overlay keeps its store (the plain ones drop it after 15 minutes), and
    it keeps the dataset's segments it reads, also those a later write of the dataset
    replaced, for as long as the overlay exists: a saved overlay holds them until it is
    deleted or detached. The patch is written while it is sent.
- `POST /$/workspaces/{id}/pull` with `url`, `ref` (default `HEAD`) and `path` (a folder of the
  repository, default its root), each the last pull's when left out: fetches the ref (shallow,
  as a dataset's shapes are pulled) and writes the files under the path that a workspace holds
  over the workspace's (the repository is the master; files only in the workspace stay). The
  caps are checked and every RDF file parsed before anything is written. It answers the
  commit and the files it changed; `GET …/{id}` shows the last pull under `git`. Only an admin
  may pull (`403` otherwise), as the server fetches the URL; `502` when the fetch fails. The
  fetched repository is kept in the workspace's folder, beside its files and outside its
  byte cap.
- `GET /$/workspaces/{id}/history` (`?since=N`: only the runs after run N): what clients other
  than the workbench ran against the workspace (queries and updates, also on a pipeline step's
  store, validations, inferences, tests, pipeline runs and completed steps), newest first, with
  `last`, the newest run's number. Each run has its `op`, `client` (the `X-TripleTrail-Client`
  header, which the Python client sends as `python`, or the `User-Agent` product, such as
  `curl`), `text`, `params`, `status`, `ms` and a `summary`. A validation's or inference's JSON
  answer (up to 8 MB) is kept: `GET …/history/{N}` gives it under `result`. `DELETE …/history`
  clears it. The history keeps the last 100 runs, in memory only; the workbench's own requests
  (`X-TripleTrail-Client: workbench` or `ui`) are not in it.

A scratch workspace unused for `--workspace-ttl-hours` (24 by default) is deleted; a saved one
is kept until deleted. Workspaces are kept in `--workspace-dir` (default
`<location>/.workspaces`, or a temporary folder without `--location`), so they outlive a
restart; the scratch store is built again from the files when next used, and dropped after
15 minutes unused. Caps: `--workspace-max` workspaces (100) on the server,
`--workspace-max-per-caller` (10) per caller, `--workspace-max-triples` (1,000,000) in one
workspace's files, `--workspace-max-mb` (256) of files in one workspace, files of at most
`--max-body` bytes (also once a `.gz` is unpacked), 1,000 files; over a cap is `413` or
`429`. `--no-workspaces` turns them off. Without `--workspace-dir` or `--location`, the
temporary folder is made private to the server's user and removed when the server stops.

With access control, a workspace belongs to the agent that made it: other callers do not see
it (`404`), admins do. Anonymous callers cannot make workspaces, and a sample only reads a
dataset the caller may read. Without it, changes need the update or admin token when the
server has one; reading and querying do not.

#### Validation and inference

`POST` (or `GET`) `/$/workspaces/{id}/validate` and `…/infer` run SHACL and SHACL-AF on the
scratch store (#401):

- `…/infer` runs the rules of `rules/` (or of `shapes/` when `rules/` has none, or with
  `shapes=shapes`) on the data. JSON: `count`, `triples` (the first 10,000, `limit=` for more,
  `truncated` when some are left out; subject, predicate, object as in SPARQL JSON results),
  `runs` (what each rule did in each pass: focus nodes, constructed,
  new, ms). `max_iterations=N` caps the passes, `single_pass=true` runs one,
  `include_existing=true` also gives the constructed triples already in the data.
  `provenance=true` adds, for each triple in the same order, where it came from, and `rules`
  (each rule's `type`, `construct` or `subject`/`predicate`/`object`, `order`):

  ```json
  {"kind": "rule", "rule": "<http://example.com/labelRule>", "shape": {…}, "focus": {…},
   "group": 1, "pass": 1, "bindings": {"this": {…}, "n": {…}}}
  ```

  `bindings` is the solution of a `sh:SPARQLRule`'s pattern that made the triple (empty for a
  triple rule). With provenance, SPARQL rules run as SELECT queries whose solutions fill in
  their templates, with the same shortcuts as without it (later passes only on what the
  last pass inferred, and, for `tripletrail infer`, the queries on the store itself): the same
  triples, in about the same time. `tripletrail infer --provenance FILE` writes the same, one
  JSON line per triple.

  `plan=true` adds `plan`, which says why the rules run in the order they do. The rules are split into groups that
  run one after the other. A group repeats until nothing new is inferred when one of its rules
  reads what a rule of the same group writes (`recursive`); otherwise it runs once. A rule
  runs in a later group than every rule whose output it reads, whatever their `sh:order`,
  and a rule that reads a predicate only under a negation (`FILTER NOT EXISTS`, `MINUS`)
  runs after every rule that writes it, as rules in the same group would see a half-written
  graph. Only `sh:order` orders the rules within a group.

  ```json
  {"rules": [{"rule": "<http://example.com/step>", "shape": {…}, "order": 2,
              "reads": ["http://example.com/next", "http://example.com/reach"],
              "writes": ["http://example.com/reach"]}, …],
   "groups": [{"group": 1, "rules": [1], "recursive": false}, …],
   "edges": [{"from": 1, "to": 2, "through": ["http://example.com/reach"], "positive": false}, …]}
  ```

  `rules` are in the order of `runs`, and `groups` and `edges` name them by their index.
  An edge says that rule `to` reads what rule `from` writes, `through` those predicates
  (the `rdf:type` IRI and the class, space-separated, for a class); `positive` is false
  when `to` reads them only under a negation. `reads` or `writes` is `null` when TripleTrail
  cannot tell what a rule reads or writes (a variable predicate, say): such a rule is taken
  to read (write) everything, and has no edges of its own. At most 10,000 edges are listed
  (`truncated` when more are left out): rules that share predicates make an edge for each
  pair.
- `…/reason?regime=rdfs|owl-rl` (#407) gives what RDFS (Jena's default rules) or OWL 2 RL
  entails from the workspace's data, its shapes and rules left out, as the pipeline's
  `reason` step and `tripletrail entail` do. JSON: `count`, `predicates` and `classes` (how
  many entailed triples each has, most first), `triples` (the first 10,000, `limit=` for
  more, `truncated`), `ms`, and under OWL 2 RL `inconsistencies`: `count`, `atLeast` and the
  `first` 1,000 (`rule`, such as `cax-dw`, and the `terms` it found contradicting each
  other). RDF by `Accept` (or `format=turtle`): the entailed triples. The request keeps to the
  server's timeout (`timeout=` for less) and to `--query-memory`, counted as 300 bytes for each
  entailed triple, with at most 10 million triples and 3 for each triple of the workspace: past
  either it answers `503`. As JSON, `limit=` lists no more triples than that memory holds.
  `…/reason/why?regime=…&subject=…&predicate=…&object=…` (N-Triples terms) gives the
  derivation of a triple, down to asserted triples:

  ```json
  {"regime": "rdfs", "entailed": true, "derivation": {"subject": {…}, "predicate": {…}, "object": {…},
    "rule": "rdfs9", "premises": [{…, "rule": null, "premises": []}, …]}}
  ```

  `rule` is Jena's name for an RDFS rule (`rdfs9`) or the OWL 2 RL name (`cax-sco`, also
  for the RDFS rules under OWL 2 RL), `null` for an asserted triple. The entailment keeps
  no trace of which triples made which, so the derivation is searched for afterwards, from
  the triple back to the data, and the shallowest one found is given. `derivation` is
  `null` when the triple is not entailed (`entailed` is then `false`) or no derivation is found (a few corner cases of
  OWL 2 RL, such as triples about a schema property used as data), and also when the search
  goes beyond its bounds: 20,000 triples, and the first 256 entries of each index lookup.
  The entailment keeps to the same timeout and memory as `…/reason` does. The
  search keeps to the timeout too, or to 10 s when the server has none; past it the answer is
  `503`.
- `…/validate` checks the data, plus what the rules of `rules/` infer (`rules=false` for the
  data alone), against `shapes/`. JSON: `conforms`, `resultCount`, `results` (the first
  10,000, `limit=` for more: `focusNode`, `resultPath` as a SPARQL path, `value`,
  `sourceShape`, `shapeIri` (its stable IRI), `sourceConstraintComponent`, `severity`,
  `messages`, `key` (the [finding key](validation-and-reasoning.md#finding-keys), 32
  hexadecimal digits), and for a failure of `sh:node`, `sh:and`, `sh:or`, `sh:xone` or `sh:qualifiedValueShape` its `details`: the
  value node's results against the nested shapes, as `sh:detail` gives them), `shapes` (focus and
  value nodes each shape was checked against, and for a targeted shape
  `validationMilliseconds`, the time it took), `summary` (the run's
  [summary and cell index](validation-and-reasoning.md#run-summary-and-cell-index):
  `results`, `failingFocusNodes`, `bySeverity`, and `cells` with `shapeIri`, `severity`,
  `component`, `results`, `failingFocusNodes` and `samples`) and `coverage`: `untargetedClasses`, the
  classes with instances that no shape targets, directly or through a superclass, and
  `emptyShapes`, the node shapes that matched no focus node.
- Both answer RDF by `Accept` (or `format=turtle`…): the W3C validation report with shape
  statistics, or the inferred triples (all of them). Shapes that do not compile answer `422`
  with the reason; a run longer than the timeout (`timeout=` seconds, within the server's
  limits) answers `503`. On a workspace, one timeout covers the rules and the validation after
  them, and the parameters may also come as a form body.

The same requests on a dataset, reading only: `/$/datasets/{name}/validate?shapes=<graph>` and
`…/infer?shapes=<graph>`, with `graph=<iri>` for a data graph other than the default one, all
parameters in the URL. A shapes or data graph that the dataset does not have is a `404` that
names it (#1709), so that a misspelt name does not read as valid data. A graph is missing when it
holds no triples, because the store keeps no empty graphs; only a dataset on Oxigraph's store can
have one (`CREATE GRAPH`), which is validated as it is. Both requests need read access to the
whole dataset: for a caller limited to some graphs the dataset itself is a `404`, whatever graph
the request names. They take a turn on the dataset like a query (its concurrency limit and queue,
then `429`), run under its query timeout, count in its statistics and never write to it;
provenance is for workspaces.

#### Tests

A workspace's `tests/` holds regression tests for its shapes, rules and queries (#403). A test
is a folder with an input, one target and the expected output, found by its file names:

| | Files |
|---|---|
| input | `input.ttl`, `.nt`, `.trig` or `.nq` (none: an empty store) |
| target | `query.rq`; `update.ru`, or `updates/*.ru` run in name order; `rules.ttl` (SHACL-AF rules); `shapes.ttl` |
| expected | `expected.ttl`, `.nt`, `.trig` or `.nq`: a graph, compared up to blank node renaming; `expected.srj`, `.srx`, `.tsv` or `.csv`: a SELECT's rows (or an ASK's boolean), in any order; for shapes, `violations.yaml` or none (the data must conform) |

What is compared: the triples a CONSTRUCT or DESCRIBE gives, the store (every graph) after the
updates, the triples the rules infer (not those already in the input), or the validation
results. `expected.csv` compares the cells as text, as CSV has no types; the other result
formats compare terms. An optional `test.yaml` names other files or folders, relative to the
test (inside the workspace, on the server), and options:

```yaml
input: input                # a file or a folder of RDF files; also a list
rules: ../../rules          # the workspace's own rules
shapes: ../../shapes        # with rules too, the rules run first and the shapes see what they infer
query: ../../queries/tracks.rq
expected: tracks.srj
ordered: true               # rows must come in this order
output: all                 # rules: the data plus what they infer, instead of only the inferred
max_iterations: 1           # rules: passes at most
prefixes: {ex: "http://example.com/"}
violations:                 # or a count: `violations: 3`
  - focus: ex:track1        # every field is optional; prefixes of the input, shapes and rules count
    shape: ex:TrackShape    # a blank property shape matches by its node shape
    component: MinCount     # sh:MinCountConstraintComponent, its local name, or without the suffix
    path: ex:length
    severity: Warning       # sh:Violation, sh:Warning or sh:Info, or the local name
```

The listed violations must each match a different result, and every result must be listed; a
count only checks the number. `tripletrail test [DIR]` runs the tests of a workspace folder, of a
`tests/` folder, or one test, prints each with what is missing (`-`) and unexpected (`+`), and
exits with status 1 when one fails: for CI. `--junit FILE` also writes a JUnit report, and
`--timeout` (300 s) bounds each test. `--record` writes what each test gives as its expected
output (`expected.nt` or `.nq`, `expected.srj`, `violations.yaml`, replacing the expected files
there are) instead of checking it: to start a test or to accept a change.

On the server, `GET /$/workspaces/{id}/tests` lists the tests and `POST` runs them (all, or
`?test=NAME`, or `{"tests": [...]}`), answering for each `name`, `kind`, `passed`, `error`,
`missing` and `unexpected` (the first 50 of each), their counts and `ms`. Each test runs
under the server's query timeout (`timeout=` seconds; 300 s when the server sets none), stops
past `maxRows` rows, triples or validation results (100,000 when the server sets none), and may
load at most `--workspace-max-mb` of files, unpacked. `POST …/tests?record=true&test=NAME`
records, which needs the token a change of the files needs; what it writes must fit in the room
the workspace has left, counted again for each test.

#### Pipelines

A pipeline is an ETL as ordered steps in a `pipeline.yaml` (#404). Each step is a map with one
kind key naming its files (a file, a folder, or a list), relative to the `pipeline.yaml`:

| kind | runs |
|---|---|
| `lift` | Facade-X CONSTRUCT queries and RML / R2RML / YARRRML mappings, as `tripletrail lift`; their triples go into the step's graph. `base:` is the folder their relative file locations resolve against (the pipeline's folder by default), `jobs:` how many run at the same time. `for_each:` lifts once per file it names (a folder, or a pattern with `*` and `?` in its last part, such as `tms/*.xml`), in name order, with the file's path bound to the variable `as:` (`file`: `?_file` in the queries), its name to `?_file_name` and its name without extension to `?_file_stem`. `then:` lists SPARQL updates (`.ru` files or folders) run on what each lift gave, on its own in the default graph of a store of its own, before it goes into the step's graph: e.g. to drop the M ordinate of WKT literals |
| `load` | RDF files (`.gz` too) into the step's graph |
| `update` | a SPARQL update, or a folder of `.ru` files in name order |
| `infer` | SHACL-AF rules on `data:` (the default graph if omitted); what they infer goes into the step's graph (`data` if omitted). `max_passes:` (64), `all_constructed: true` to also write the constructed triples that were already there. `ordered: true` runs each rule once, in `sh:order` and then by rule IRI, each seeing what the rules before it inferred: one pass, no fixpoint, as a list of `INSERT`s run in that order (rail KG's rule stages) |
| `reason` | `reason: rdfs` (or `owl-rl`, which adds owl:equivalentClass/Property, inverseOf, SymmetricProperty, TransitiveProperty, the value restrictions, intersections, unions, property chains, owl:sameAs, (inverse) functional properties, a maximum cardinality of 1, owl:hasKey and owl:oneOf; see `tripletrail entail --regime`): what Jena's default RDFS rules derive from the other graphs (domain, range, subproperty and subclass, with their closures; see `tripletrail entail`), written to the step's graph (`urn:tripletrail:inferred` if omitted), replacing what it held. In a workspace, the step fails when it would infer more triples than the run may hold, or than fit `--query-memory`. An `owl-rl` step reports the contradictions it finds, and fails on one with `fail_on_inconsistency: true` (see [Consistency](validation-and-reasoning.md#consistency)) |
| `validate` | a gate: validates `data:` against the shapes and stops the pipeline when results of `fail_on:` (`violation`, the default; `warning`, `info`, or `never`) or worse remain. `report:` writes the validation report |
| `export` | the step's graph, or a CONSTRUCT `query:` (the path of a `.rq` file, or the query itself: a value with a `{` is the query), to a file (format from its extension). Without either, the default graph; a `.nq` or `.trig` file without a graph gets every graph |
| `publish` | a new on-disk dataset folder where it says (serve it with `tripletrail serve --attach NAME=DIR`, or publish to `LOCATION/NAME` for `--location LOCATION`; a server already serving it keeps the old data until it is restarted): `graphs:` lists the graphs it gets (IRIs; one ending in `*` stands for every graph starting with the rest; `default` is the default graph; all of them if omitted), `merge: true` puts them all into its default graph instead of under their names. It is written beside the folder and swapped in when complete, replacing the dataset there; a folder that holds other files, and the store the pipeline runs on, are refused. `tripletrail pipeline run` only |
| `python` | `module:function`, called as `function(base_url, dataset, **kwargs)`, or a `.py` script run with `args:`, against the dataset served for the step (see below). `path:` lists the folders of the modules (the pipeline's folder by default), `kwargs:` the keyword arguments, `dataset:` the dataset's name (`ds`) |

Every step may also have `name` (its number and kind by default), `graph` (the graph it writes or
exports; an update names its own), `clear: true` (drop `graph` before the step, so running it
again replaces what it wrote; refused on a dataset that
[refuses writes](#refusing-writes-that-break-the-shapes)), `variables:` (a map of name to value that this step binds over the
parameters, with `${name}` in a value being a parameter's value) and `timeout` (seconds, after which the
step stops and fails, whatever it is at). `parameters:` gives defaults for
parameters, which `-v name=value` overrides; they bind as for `tripletrail lift`: `?_name` is the
literal value, `?_name_iri` the IRI, `?_name_number` the number, in lift queries, updates and
export queries, and `${name}` in a python step's `args` and `kwargs`. `union_default_graph: true`
at the top makes the default graph of queries, updates and rules the union of all graphs while
the pipeline runs, as Fuseki's `unionDefaultGraph` (the shapes a step loads stay out of it).
`datasets: [metadata]` at the top declares more datasets, empty and in memory for the run, that
python steps reach on the same loopback server as `{base_url}/metadata/update` and so on: for
scripts that also write to another Fuseki dataset, such as an ETL's lineage in `/metadata`.
Only `tripletrail pipeline run` serves them; a Workbench python step reaches only its own store.

A python step serves the dataset on a loopback port for as long as it runs, as Fuseki does:
`{base_url}/{dataset}/sparql` (and `/query`) for queries, `/update` for updates (form or
`application/sparql-update`), `/data` for the Graph Store Protocol. So code written for Fuseki
with `requests` or SPARQLWrapper runs unchanged, given the base URL and dataset name it already
takes. The endpoint has no token: anyone on the machine may use it while the step runs. A
script gets the same in its environment: `TRIPLETRAIL_BASE_URL`, `TRIPLETRAIL_DATASET`,
`TRIPLETRAIL_ENDPOINT` (the two joined), `TRIPLETRAIL_GRAPH` (the step's graph, or empty) and
`TRIPLETRAIL_PARAMETERS` (JSON). It runs in the pipeline's folder; its output goes to standard
error, and the end of it into the step's `error` when it fails (a non-zero exit status or an
exception). `--python` (or `TRIPLETRAIL_PYTHON`) is the interpreter, `python3` by default. The
step's timeout stops the interpreter.

A server does not run python steps. In a workspace, a run stops at one with the status
`waiting` and serves the store the step works on (what the step before it left, with `graph`
dropped when `clear`) as a Fuseki dataset named by the step's number under
`/$/workspaces/{id}/pipeline`: `…/pipeline/{N}/sparql`, `/query`, `/update` and `/data`,
read-write for whoever may change the workspace (the stores after other steps are read-only;
past four times the workspace's triple limit only `DELETE …/data?graph=` is taken). The step's code runs from a notebook
against it, as `function(base_url, dataset)`; `POST …/pipeline/{N}/complete` then takes what it
left as the step's result, and the next run goes on from the step after it. In Python,
`ws.run_step(N, function)` does both, and `ws.step_endpoint(N)` gives `(base_url, dataset)`;
the Pipeline tab shows the code to run and a **Complete step** button.

```yaml
name: network-etl
parameters:
  date: 2026-01-01
steps:
  - lift: 01-lift/
    base: /data/tabular/
  - load: codes.ttl
    graph: http://example.com/codes
  - name: post-process
    update: 03-post-process/
    timeout: 3600
  - infer: rules/
  - name: track-geometry
    python: src2.trase:run_track_geometry
    path: dags/
    graph: https://example.com/_graph_track_geometry
    clear: true
  - name: derived-15
    infer: rules/derived/15/
    ordered: true
    all_constructed: true
    graph: https://example.com/_graph_derived_15
    clear: true
  - name: lift-tms
    lift: 01-lift/tms/
    for_each: /data/tabular/tms/*.xml
    then: 02-fix/drop-wkt-m.ru
    graph: https://example.com/_graph_lift_tms
    clear: true
    variables:
      system: TMS
  - validate: shapes/era/
    report: out/era-report.ttl
  - export: out/kg.nt
  - publish: /data/published/kg
    graphs: ["https://example.com/_graph_*"]
    merge: true
```

`tripletrail pipeline run pipeline.yaml --location DIR --dataset NAME` runs it on an on-disk
dataset (without `--location`, an empty dataset in memory: for a pipeline that exports what it
makes), from Airflow, CI or cron. `--from` and `--to` (a step's number or name) run part of it,
on what earlier runs left in the dataset. It prints each step as it goes on standard error and
writes a JSON report to `--report FILE` (standard output by default): per step its `status`
(`ok`, `failed`, `stopped` by its gate, or `skipped` after one of those), `seconds`,
`peakMemory` (bytes, Linux), `quadsBefore` and `quadsAfter`, its `files` with their times
(and triples, for lift), `triples` inferred or exported, for validate the `results` by severity,
its `warnings` if there are any (a list of sentences: a lifted file whose coordinate system is not
known, or a graph to validate (`data:`) that does not exist, as an earlier step may have had nothing
to put there; the pipeline goes on), and for infer its `rules`: each rule run in order with its `pass`, `seconds`,
`focusNodes`, `constructed` and `new` triples, to find the slow ones. It stops at the first step that fails or whose gate stops it, and then exits with
status 1. `peakMemory` is the process's, so it is the step's only when nothing else runs in
it. An export or a validation report is written as `NAME.partial` and renamed when
done, so a failed step leaves the last good file in place. A lift step spools its triples to
an N-Triples file before loading them: in `--location` (in the system's temporary folder
without it), so it needs room for them there, about the size of what it lifts as N-Triples.

`tripletrail pipeline export pipeline.yaml --to airflow --location DIR` writes an Airflow DAG (2
or 3) whose tasks run the steps one by one with `tripletrail pipeline run --from N --to N` on the
dataset in `DIR` (`--one-task`: one task for all); the pipeline's parameters become the DAG's
params, given to each task with `-v`. `--to python` writes a script that runs the steps in
process with `tripletrail.Engine` (on `Engine(DIR)` with `--location`, else in memory): files are
read when it runs, except updates and queries that use parameters, which are bound when it is
made (`-v name=value` over the defaults) and written into it; lift steps run `tripletrail lift`,
and the script stops at a python step, which needs a served dataset, at a lift with `for_each` or
`then`, and at a publish of some graphs. `-o FILE` writes to a file.
`GET /$/workspaces/{id}/pipeline/export?to=airflow|python` (`one_task=true`, `location=`,
`dataset=`) gives the same for a workspace.

In a workspace, `GET /$/workspaces/{id}/pipeline` gives the steps of its `pipeline.yaml` with
what their last run did (`report`, as above; `diff`: `added`, `removed`, `predicates` and
`classes` with their counts, and samples; `changed` when the step's files changed since it ran;
`outdated` for it and the steps after it), or `error` when the file does not parse. `POST` with
`{"from": STEP, "to": STEP, "values": {...}}` (a step by number or name; `from` defaults to the
first step not run, failed or changed, `to` to the last) runs them and answers the same. While a
run goes on, `GET` answers at once with the steps as they were before it and `"running": true`,
a second `POST` answers `409`, and so do blame and the queries of the steps' stores. Each
step runs on a copy of the store the step before it left, which is kept (a snapshot) while it
holds at most `--workspace-max-triples` quads, so a step runs again from its input; without a
snapshot the run starts at the latest step before it that has one. `…/pipeline/{N}/query` (and
`/sparql`) queries the store after step N, read only. `GET …/pipeline/blame?subject=&predicate=&object=`
(N-Triples terms) answers which steps of the last run added or removed that triple, in any graph:
`events`, each with `step`, `name`, `kind`, `change` (`added` or `removed`) and `file` (the
step's only file, or for a load, update or lift step of several files the one that made the
change, found by running the step again file by file on its input; none for rules), and
`present`, whether it is there after the last step checked (`checkedSteps`: steps whose store is
not kept are not checked). A run needs the token a change of the
files needs, as exports and reports are written into the workspace. Each step runs under the
server's query timeout (300 s when it sets none); the store may hold at most four times
`--workspace-max-triples` quads after a step, files are read and written only inside the
workspace, what the steps write must fit in the room the workspace has left, and lift steps read
only the workspace's files and the [databases that the administrator
named](#live-database-tables). Snapshots are kept in memory until the server restarts.

### Backups

Backups are written to `--backup-dir` (`TRIPLETRAIL_BACKUP_DIR`), by default `<location>/backups`;
a server with neither has no backup directory, and the backup requests answer 400.

A backup is gzipped N-Quads by default: portable, readable by any RDF tool, and restored by
parsing it. `kind=store` writes a copy of the dataset's store instead: a checkpoint and an
empty log, the same directory `snapshot` writes. Writing it does not serialize anything, and
restoring it parses nothing: `POST /$/datasets?name=…&type=disk&from=<name>.store` copies its
files into the new dataset's directory and opens it (`type=mem` loads its quads). Writes to
the dataset wait while a store backup is written, and the backup holds what was committed when
it started.

`POST /$/backups/{file}/verify` checks a backup without restoring it. A store backup is
opened read-only, which checks every checkpoint file against its checksum; an N-Quads backup
is read through. The task fails on a damaged backup and otherwise reports its quads.

`--backup-keep N` (`TRIPLETRAIL_BACKUP_KEEP`) keeps the N newest backups of each dataset: when a
backup succeeds, older ones of the same dataset, of either kind, are deleted. Without it,
backups are kept until removed. Backups of a dataset are found by their names
(`<dataset>_<date>_<time>…`), so other files in the backup directory are never deleted.

#### Restoring to a point in time

Each commit in a dataset's write-ahead log carries its time, and a checkpoint retires the log
it folds in. `--wal-archive DIR` (`TRIPLETRAIL_WAL_ARCHIVE`) keeps those logs instead, in
`DIR/<dataset>/<timeline>` (a hard link when `DIR` is on the same file system, a copy
otherwise). The timeline is a random id each store directory gets when it is created, so a
dataset deleted and created again, or restored, under the same name never mixes its logs
with an earlier one's. A store
backup records where it starts in the chain of logs, so with the archive it is a base from
which any later moment can be restored:

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" \
  "http://localhost:7878/$/datasets?name=kg-before&type=disk&from=kg_2026-11-10_080000.store&until=2026-11-10T09:15:00Z"
```

`until` is an RFC 3339 time, or `latest` for every write logged. The new dataset gets the
backup's checkpoint with the transactions committed up to that time replayed onto it: from the
archive, and then from the current log of the backed-up dataset when it is attached. The archive
and the backed-up dataset are only read. A time before the backup was taken is refused with
`409`, and so is a chain of logs with a gap (a log missing while a later one exists). A bulk load larger than 100,000 quads, or into an
empty store, is written to a checkpoint instead of the log, so it cannot be replayed: a restore
to a time after one stops with `409`; take a new store backup after such loads. With
`--backup-keep`, the archive is pruned with the backups: after a backup, the archived logs of
the dataset that none of its kept store backups needs are deleted (in each timeline, the logs
older than its oldest kept backup, and every log of a timeline with no kept backup). Without
`--backup-keep`, archived logs are kept until removed. A store backup moved out of the backup
directory is not counted: keep the logs it needs elsewhere too. With only N-Quads backups
kept, no backup can use the archive, so every backup empties the dataset's archive.

### Read replicas

A read replica serves queries on a copy of a dataset of another server, its leader, and keeps
the copy up to date by applying each transaction the leader commits, in the leader's order
(#217). It answers reads only: updates and uploads to it answer `405`.

The replica applies all the transactions of one read of the log in one commit, so it keeps up
with a busy leader: with 4,600 small inserts a second on the leader, a write is visible on
the replica within 5 ms (p95).

```sh
# The leader: an ordinary server with on-disk datasets and an admin token.
tripletrail serve --location /data --dataset kg --admin-token "$TOKEN"
# A replica of its dataset kg, served as kg too.
tripletrail serve --location /replica --follow kg=http://leader:7878/kg --follow-token "$TOKEN"
```

`--follow NAME=URL` (`TRIPLETRAIL_FOLLOW`, comma-separated) names the dataset the replica
serves and the leader's dataset URL; `--follow-token` (`TRIPLETRAIL_FOLLOW_TOKEN`) is the
leader's admin token, or an API key of its `tripletrail:admin` group with `--auth-config` (one
limited to `datasets` that cover the dataset is enough). The
replica first copies a base backup of the dataset into `--location` (`NAME.r1`); the dataset
is served once it is in place, and `/$/ready` answers `503` (listing it under `copying`) until
then. While the leader cannot be reached or has no such dataset yet (both started together,
say), the replica retries, waiting longer each time up to 30 s (1 s when `--follow` gives several
URLs, as in a failover cluster, so a replica finds a new leader at once), and serves its other datasets
meanwhile. It then reads the
leader's write-ahead log from where the base starts, waiting up to `--follow-wait` seconds
(10) for a new commit per request, and applies each transaction in a commit of its own. Where
it is in the leader's log is kept in `NAME.replica`, so a restart goes on from there. A
transaction applied again after a crash changes nothing.

A read of the log asks for 16 MiB at most. The replica collects a longer transaction, over as
many reads as it takes, in `NAME.replica-log` in its `--location`, then applies it from there in
one commit and deletes the file: leave room there for the largest transaction the leader
commits. Queries see nothing of it until that commit, and a replica stopped before it reads
the transaction again from its start. A read is given up when the leader sends nothing for
`--follow-wait` and 5 seconds more, not for taking long over a slow link.

**What a replica takes over.** It copies the dataset's data, and nothing of how the leader is
configured: not its `--auth-config` and policies, nor its `--limits`. It enforces only its own, so
give it the same files when the leader has them:

```sh
tripletrail serve --location /replica --follow kg=http://leader:7878/kg --follow-token "$TOKEN" \
  --auth-config auth.json --limits limits.json
```

Policies are named by dataset, so when the replica serves the dataset under another name, name
that one in its copy of the file. A change to the leader's files does not reach the replica: change
both. The leader's answers say who may read the dataset there (`X-TripleTrail-Readers`: `anyone`,
`signed-in` for every caller with credentials, or `policies`). When the replica lets more
people read than that, it says so in its log as it starts to follow, and still serves the copy.
It compares only these three: that both have policies does not tell that they are the same.

Nor does it copy the leader's [shape pack](#shape-packs) and [own shapes](#a-datasets-own-shapes);
only [shapes in the data](#shapes-in-the-data) arrive, as data. So the Map, Search, Records and the REST API of a
replica use the generated shapes. The shapes of a replica can't be changed (`409`): after a
promotion, put the pack and the own set on the new leader, with `PUT …/shapes/pack` and
`PUT …/shapes/files`, from files that you keep apart from the leader (its `GET …/shapes/files` lists
the own set's, and `GET …/shapes/files/{file}` gives one). A replica logs a warning when it
starts to follow a leader that has a pack or own shapes, and when a dataset without them is
promoted, by hand or by `--failover`.

`/$/status` and `GET /$/datasets/{name}` show a `replica` object for a followed dataset:
`state` (`copying`, `following`, `error`, or `stopped` once the dataset served under the name
is no longer the copy, as after it was replaced through the admin API; the last two with
`error`), the leader's timeline,
`generation` and `offset` in its log, `behindBytes` (null while the replica does not know it:
until its first read of a log, and while it reads one that a checkpoint retired),
`collectedBytes` (of a transaction longer than one read, so far; 0 otherwise), `lagSeconds` (0 when the replica has
everything the leader has on disk, otherwise the seconds since it last had), `applied`
transactions, `bases` copied and `lastCommit` (the leader's time of the last transaction
applied, in milliseconds since 1970). Both lag figures are as of the replica's last read
of the leader's log, so for up to `--follow-wait` after a leader commit they can still read
0.

The replica copies a new base, serving the old copy until the new one is in place, when:

- the leader's dataset is another one: deleted and created again, or restored (`409`);
- the log it needs is gone (`410`). A checkpoint retires the log it folds in, every 256 MB
  of log and when a dataset is detached or the server stops. `--keep-logs N`
  (`TRIPLETRAIL_KEEP_LOGS`, default 1) on the leader keeps the N newest retired logs in each
  dataset's directory, so a replica that was behind reads them to their end; logs in the
  `--wal-archive` are read too;
- the leader bulk loaded data: a load of more than 100,000 quads, or into an empty store,
  goes into a checkpoint, not the log.

The leader serves replicas through three admin endpoints (`GET`, admin token or
`tripletrail:admin` only): `/$/replication/{name}` gives the dataset's timeline, the generation
of its log and its length on disk; `/$/replication/{name}/log?timeline=…&generation=…&offset=…`
gives the log's bytes from `offset` (only what is synced, `X-TripleTrail-Log-End`,
`X-TripleTrail-Log-Retired` and `X-TripleTrail-Store-Format` headers; `max=` bytes, `wait=` milliseconds up to 30 s); and
`/$/replication/{name}/base` sends a store backup as a tar archive (written next to the
backups first, deleted once sent; writes to the dataset wait while it is written, as for a
store backup).

To read your own writes from a replica, take the `TripleTrail-Version` header of the leader's
answer to a write (`timeline:generation:length`: where its log stands once the write is on
disk) and send it back as `TripleTrail-Min-Version` with the read. The replica holds the request
until it has applied the leader's log that far, for up to 10 s, then answers `503`. The wait
counts under the dataset's `maxConcurrent`, and at most half of the server's `--threads` wait
at once (over all its replicas): past that, and for a version of another timeline (the leader's dataset was
replaced), the replica answers `503` at once. Datasets that are not replicas ignore the
header. The [JavaScript client](library.md#javascript-client) (`minVersion`) and the
[Python package](../python/README.md#a-server-workspaces-and-datasets) (`min_version`) send it for
you (#2099), and with `--cors` a page may read and send both headers.

**Synchronous replicas.** With `--sync-replicas N` (`TRIPLETRAIL_SYNC_REPLICAS`, default 0) on the
leader, a write to an on-disk dataset answers only once N replicas hold it, so losing the leader
loses no write it answered. A replica holds a write once it has applied it and saved its
position: it then asks for the log from past it, which is how the leader knows. Each replica
names itself in its reads of the log (`follower=…`). The answer carries `TripleTrail-Replicas`: how
many hold the write. If fewer than N do within `--sync-timeout` seconds (`TRIPLETRAIL_SYNC_TIMEOUT`,
default 10), the write answers anyway (it is on the leader's disk), and the dataset's writes stop
waiting: each answers at once, its `TripleTrail-Replicas` saying how many replicas hold it (often
0), so a replica that is down costs one timeout, not one per write. Once N replicas hold the last
write that answered that way, writes wait for them again. The leader logs both changes
(availability over safety while a replica is down). A write waits for its replicas on a thread
of its own, not on one of the `--threads` workers, and the replicas' reads of the log do not
wait for a worker either, so neither waiting writers nor slow queries hold them up. On one machine, a single-triple write with one synchronous replica took
1.9 ms (p50) instead of 0.7 ms.

`GET /$/replication/{name}` (admin) shows the leader's view under `sync`: `syncReplicas` (N),
`waiting` (false while writes answer without waiting), and the `followers` it has heard from in
the last 10 minutes, each with its `timeline`, `generation`, `offset` and `secondsAgo`.

A replica's read of the log that waits for a commit is woken by the next write the leader
answers, so an idle replica sees a write within a few milliseconds.

**Promotion.** `POST /$/replication/{name}/promote` (admin) on a replica makes it the leader of
the dataset: it stops reading its leader's log, takes writes from then on (from the server's
`--update-token` callers, as for any read-write dataset), and serves its own log to replicas.
Its copy has had a timeline of its own since it was opened, so the old leader's versions do not
apply to it. The copy's `HISTORY` file notes the promotion: the old leader's timeline
(`parent`), the position on it the copy held (`generation`, `offset`), and where the copy's own
log stood (`fromGeneration`, `fromLength`); a base taken of it carries the file on. The answer
gives the new position and that entry (`promotion`). The replica's position file says it was
promoted, so a start serves it as a leader, with or without its `--follow` (each `NAME.replica`
under `--location` marked promoted); no default `ds` is created then, and a `--dataset` of the
same name is refused. Promoting a dataset that is no replica answers `409`. If writing the
promotion down fails (`500`), the replica goes on following. Promote the replica that is
furthest along (`generation` and `offset` in its status): with `--sync-replicas 1` and two
replicas, only one may hold the last answered write. The old leader must not take writes
again: stop it before promoting, and start it as a replica of the new leader with a fresh
`--location` (the same goes for turning a promoted server back into a replica).

**Fencing after promotion (#778).** Every leader has an epoch, a number that never goes back:
0 for a dataset never promoted. A promotion raises it above every epoch the copy has seen, and
keeps it in an `EPOCH` file in the copy's directory and in the `HISTORY` entry (`epoch`); the
answer of the promote gives it too. `/$/replication/{name}`, its `/log` and its `/base` say the
epoch in `X-TripleTrail-Epoch` (and the first in its body, `epoch`). A replica keeps the highest
epoch it has seen in its `NAME.replica` (and its status, `epoch`), and does not read from a
leader with a lower one: its status gives the error `… is a leader of epoch 0, lower than epoch 1
that this follower has seen: an old leader, not read from`, and it tries its other URLs. So once
a replica has read from the promoted leader, an old leader that comes back cannot get a write
held by it. Replicas that have not seen the new leader yet, and the old leader's own clients,
still reach the old leader: stop it all the same. A store backup does not hold the `EPOCH`
file: a leader restored from one is at epoch 0, and replicas that have seen a higher epoch refuse
it. Copy the `EPOCH` file into the restored directory, or start those replicas with a fresh
`--location`.

A leader can also hold a lease (with [`--failover`](#automatic-failover), or `Handle::fence` in
Rust): it then takes writes only before its
deadline, the time it sent its last renew that the backend took, plus the lease's time to live,
minus a margin (by default 6 s, renewed every 2 s, with a margin of 1 s). Past the deadline its
writes answer `503`, `/$/role/{name}` answers `503 lease-expired`, and reads go on (they may be
stale: another server may take writes by then). A write is acknowledged only if the deadline has
not passed when it would answer: its wait for `--sync-replicas` ends at the deadline, and a write
answered after it gets `503` (it is on the leader's disk, but not acknowledged). Without a lease,
nothing of this applies.

A replica may be given several URLs: `--follow rail=http://leader:7878/rail,http://standby:7878/rail`
(a bare URL after `NAME=URL` adds to it, as does the same NAME again). It reads from the first;
when that one fails, or answers `409` (another timeline), it asks each URL for
`/$/replication/{name}`, which also gives `role` (`leader`, or `follower` for a replica) and
`history`, and goes on with a leader on its own timeline, or with one whose history has a
promotion (or a chain of them) from its timeline at its very position: it then reads that
leader's log from where the promotion started it, without a new base. A replica behind or ahead
of the replica promoted copies a new base from the leader promoted from its timeline. A replica
gives up on a read 5 s after its `--follow-wait`, so a leader whose machine is gone (no
connection refused) costs that long. With several URLs, a base is copied only from one whose
`role` is `leader`.

`GET /$/role/{name}`, open like `/$/ready`, is for load balancers: `200 leader` when this
server takes writes to the dataset, `503 follower` for a replica, `503 read-only` for a dataset
served read-only, `503 lease-expired` for a leader past its lease's deadline, `404` for none.

A replica does not keep RDFS or OWL 2 RL entailment of its own: the leader's entailed
triples come with its transactions.

### Automatic failover

With `--failover` (#779), the servers of a cluster elect the leader themselves and keep it in
etcd, or in a Kubernetes `Lease` (#780): when the leader goes away, a replica takes over within
a few seconds, and no write that was acknowledged is lost. Every member runs with the same
options but its own `--node-url`; `--follow` lists the other members:

```sh
tripletrail serve --location /data --dataset rail --node-url http://a:7878 \
  --follow rail=http://b:7878/rail,http://c:7878/rail --follow-token "$ADMIN_TOKEN" \
  --admin-token "$ADMIN_TOKEN" --sync-replicas 1 --failover http://etcd:2379
tripletrail serve --location /data --node-url http://b:7878 \
  --follow rail=http://a:7878/rail,http://c:7878/rail --follow-token "$ADMIN_TOKEN" \
  --admin-token "$ADMIN_TOKEN" --sync-replicas 1 --failover http://etcd:2379
# c likewise, with --node-url http://c:7878 and the URLs of a and b
```

| Option | Does |
|---|---|
| `--failover URL` | where the members keep the lease of each `--follow` dataset (`TRIPLETRAIL_FAILOVER`): etcd's client URL (comma-separated for several), under `/tripletrail/failover/NAME/DATASET/`; or `kubernetes`, a `Lease` named `NAME-DATASET` in the pod's namespace ([Kubernetes](#the-lease-in-kubernetes)) |
| `--failover-name NAME` | the cluster's name (default `tripletrail`; `TRIPLETRAIL_FAILOVER_NAME`), so that several clusters share one etcd or one namespace |
| `--node-url URL` | this server's own URL as the other members reach it (`http://a:7878`; `TRIPLETRAIL_NODE_URL`) |

- **The members.** A member's list is its `--node-url` and its `--follow` URLs, which must be
  the same on every member. `--follow` may list the member's own URL too (`{node-url}/NAME`): a
  member skips it, so that every member can be given the same `--follow` (#780).
  `/$/replication/{name}` gives it under `failover` (`members`, and `membersHash`). A member
  that finds a member with another list refuses to start, or, when it finds it later, stops
  running for leader and says why in `failover.error`.
- **Starting.** A member takes no writes to a `--follow` dataset (`503`) until it is in that
  dataset's cluster: a write taken with no lease would be one the other members do not know of.
- **The first leader.** A new cluster starts with the dataset on one member: `--dataset rail`
  beside its `--follow rail=…` (only under `--failover`). The others copy it once that member
  holds the lease. Every member may be started with `--dataset rail` (the pods of a StatefulSet
  share one environment): one is elected, and the others, whose copies are new and empty, follow
  it as an old leader does. A leader takes no writes (`503`, and `/$/role` answers `503
  lease-expired`) until it holds the lease, and its log and base answer `503` meanwhile.
  Each member keeps its command from then on: one that has rejoined as a follower, or was
  elected later, starts from its own copy, and the log says that `--dataset` is passed over.
- **The lease.** The leader keeps a key in etcd, bound to an etcd lease of 6 s that it renews
  every 2 s, and takes writes only before its deadline (see the fencing above). The epoch is
  kept in etcd too, and never goes back. When the leader stops, it gives the lease up at once.
  When it dies, etcd lets the key go after the time to live.
- **The election.** Each member looks at the lease every 2 s. When the lease is free, a replica
  runs for leader only if it reaches at least `members - N` members, itself included
  (`N` = `--sync-replicas`), and none of them is further along. Further along means holding
  the data of a newer leader (the epoch of the leader whose log or base it last applied,
  `appliedEpoch` in `/$/replication/{name}`; a promoted leader's is its own), or of the same
  leader further on its timeline. An epoch a replica has only seen (in a `409`, while it copies
  a new base) does not count. It then takes the lease at an epoch above every one any of them
  has seen, and is
  promoted as by hand (its `HISTORY` notes it). The other replicas move to it, as after a
  promotion. A replica that reaches fewer members does not run: the cluster stays without a
  leader (reads only) until enough are back, rather than lose a write only an unreachable
  member holds. Example: with three members and `--sync-replicas 1`, a replica takes over when
  it reaches one other member.
- **An old leader comes back as a follower (#781).** A member that serves the dataset without
  the lease (an old leader, started again with the same command, or one that was cut off) and
  finds another member holding it at a higher epoch takes no writes and follows that member,
  the holder's URL first. The dataset is served read-only first, and its store then refuses
  every write but the new leader's log (after a write still running has committed), so no
  write lands past the position it follows from. It goes on from its own data: from the end of its log, on its own
  timeline. When the holder was promoted from that very position (its `HISTORY` says so), it
  reads the holder's log from there, without a new base. When it holds writes past the point
  the holder was promoted from (taken, but held by no replica, so never acknowledged), it
  copies a new base into a directory of its own (`NAME.r1`), and its old directory is deleted
  a minute later: nothing of its timeline past the promotion is kept. Its `NAME.replica` file
  under `--location` then says where it follows from, and a start with the same command line
  follows the dataset rather than serving its `--dataset` (it logs `rejoined the cluster as a
  follower earlier, so followed rather than served as a --dataset`). Its log says
  `another member holds the lease at epoch 2, above this server's 1: rejoining as a follower
  of …`, and `/$/replication/{name}` gives `role` `follower` and `failover.state`
  `following`. A member serving its dataset from a directory outside `--location` (attached
  through the admin API) cannot follow from its own data: it stays fenced and logs why.
- **No acknowledged write lost.** `--failover` needs `--sync-replicas 1` or more, and a write
  never stops waiting for its replicas: one that fewer than `--sync-replicas` replicas hold
  within `--sync-timeout` answers `503` (it is on the leader's disk, but not acknowledged),
  every time, rather than answering at once as without `--failover`. Writes cost one replica's
  round trip more.
- `/$/replication/{name}` gives the member's view under `failover`: its `node`, `state`
  (`leader`, `following`, `waiting for a quorum`, `behind another member`, `fenced`,
  `no copy yet`), the lease's `holder` and any `error`. An elected member's `state` is
  `leader` by the time its `role` is (#1125). A promotion by hand answers `409` under
  `--failover`.

TripleTrail reaches etcd without authentication or client certificates for now (`--failover`
takes URLs only): keep etcd on a private network that only the members reach.

#### The lease in Kubernetes

With `--failover kubernetes` (#780), the members keep the lease in a `coordination.k8s.io/v1`
`Lease` named `NAME-DATASET` (`--failover-name`, which must then be a valid Kubernetes name, as
must the dataset's) in the namespace of their pod. They reach the API server as their pod's
service account (the token and CA under `/var/run/secrets/kubernetes.io/serviceaccount/`, the
token read again for each call), directly and never through `--outbound-proxy`.

- `spec.holderIdentity` is the leader's URL of the dataset, `spec.leaseDurationSeconds` the
  time to live (6 s), and **`spec.leaseTransitions` the epoch**: raised on every acquire, also
  when the same member takes the lease again, and never lowered (a `Lease` deleted and made
  again goes on from the members' own epochs). Every change is a compare-and-swap on the
  `Lease`'s `resourceVersion`.
- Kubernetes does not let a lease run out: a member judges it by its own clock, as Kubernetes'
  own leader election does. A lease whose `resourceVersion` has not changed for its time to live
  since the member first saw it has run out. The members' wall clocks do not matter; a member
  that just started waits one time to live before it takes a lease someone holds. A leader that
  stops clears `holderIdentity`, and the lease is free at once.
- While it holds the lease, the leader labels its own pod `tripletrail.eu/leader-DATASET:
  "true"` (the pod named by `POD_NAME`, or its host name), and takes the label off once it no
  longer does, also at start after a crash. A `Service` that selects the label reaches the
  leader. A member cut off from the API server keeps a stale label until it reaches it again,
  but it takes no writes past its lease's deadline: a write it gets answers `503`.
- The service account needs `create` on `leases`, `get` and `update` on its `Lease`s, and
  `patch` on the members' pods. The [Helm
  chart](../deploy/helm/tripletrail/README.md#automatic-failover) sets this up, with a
  StatefulSet of three members.
- Outside a pod, `--failover kubernetes+http://127.0.0.1:8001/NAMESPACE` reaches the API through
  `kubectl proxy`, which adds the credentials (the tests use it, against a kind cluster).

The guide's [high availability](guide/14-high-availability.md) chapter sets up a cluster of three
with Docker Compose, and on Kubernetes with the Helm chart.

## Running it in production

Without tokens or `--auth-config`, `tripletrail serve` has no authentication on its SPARQL and
Graph Store endpoints: anyone who can reach the port can query, update and delete. It binds to
`127.0.0.1` by default (`--bind 0.0.0.0:7878` to listen on every interface; the Docker image
does).

On any address other than loopback, the server is secure by default (#401). It refuses to
start, with exit status 2 and an error naming what would be open, while writes or admin calls
need no credential: without `--auth-config`, it needs both `--update-token` and
`--admin-token` there (an empty token counts as none), or `--open` to serve it open for
changes anyway, which starts with one warning. With both tokens and no `--auth-config` it
starts with the note `reads are public; use --auth-config to limit who may read`. Loopback
addresses (`127.0.0.1`, `localhost`, `::1`) start as before. Tokens set only in a `--config`
file count like the options; `open: true` there is `--open`.

- To serve other machines, put it behind a reverse proxy that authenticates (and terminates
  TLS), bind it to a private network only, or turn on [HTTPS](#https) and
  [authentication](#authentication) in the server itself.
- Set `--update-token` (and `--admin-token` for `/$/`) whenever the port is reachable by
  anyone who should only query. A browser sends a form `POST` to `/{ds}/update` from any web
  page without asking first, so without a token any page a user opens can change the data.
- Prefer `--cors https://your.app` over `--cors` alone, which answers every origin.
- Changes sent from a browser by a page of another site are refused (403), whatever the
  caller signs in with (a browser sends saved passwords and cookies along with a form posted
  from anywhere). A change is taken when the browser says it comes from the server's own
  pages (`Sec-Fetch-Site: same-origin`), when its `Origin` is the server's own (its `Host`,
  `X-Forwarded-Host` or an exact `--allowed-host` name, of any scheme and port; `*` and
  `.domain` entries do not count) or one listed with `--cors`, and from clients
  that send neither header (curl, scripts, agents). With `--cors` for every origin, a script's
  change is taken but a form body (`application/x-www-form-urlencoded`, `multipart/form-data`,
  `text/plain`), which a browser sends with credentials without asking first, is not. A query
  sent as a form to `/{ds}/query` or `/{ds}/sparql`, as SPARQL editors on other sites do, changes
  nothing and is answered there as the same `GET` is; a form that holds an `update` is refused
  (#2223).
- Without `--auth-config`, the server answers only for its own host names, against DNS
  rebinding (a page of another site giving its own name the server's address): IP addresses,
  `localhost` and names under `.localhost`, and those of `--allowed-host`
  (`TRIPLETRAIL_ALLOWED_HOST`, repeatable or comma-separated: `kg.example.org`, `.example.org`
  for it and every name under it, `*` for any). Other names get 403. When no
  `--allowed-host` is given, a server listening beyond loopback answers every name, and warns
  at start. With `--auth-config`, every name is answered.
- Set `--timeout` so a single query cannot hold a worker for long; queries, updates, routing
  functions and long geo functions stop at the deadline with a 503. The time a client takes to
  send its request or to read its answer has a limit of its own, `--keep-alive-timeout`: keep
  it above 0, or set the client timeouts of the proxy in front.
- Every answer carries `X-Content-Type-Options: nosniff`. Every HTML page carries
  `Referrer-Policy: strict-origin-when-cross-origin` and a `Content-Security-Policy`. Other
  sites, such as the map's tile server, see only the server's origin, never a page's path or
  query; OpenStreetMap's tile servers block requests that carry no `Referer` at all (#1091).
  The `Content-Security-Policy` means a value from the data
  never runs as script on the server's origin, even if a page's escaping slipped. This covers
  the describe, Linked Data and OGC API pages and the update's answer. The policy allows script
  only from the server itself and never inline. It allows styles inline, images from anywhere
  (pictures the data links to), the describe map's tiles from the `--map-tiles` host, and
  MapLibre's workers from `blob:`:

  ```text
  default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src * data: blob:;
  connect-src 'self' https://*.tile.example.org; worker-src 'self' blob:; object-src 'none';
  frame-ancestors 'self'; base-uri 'self'; form-action 'self'
  ```

  The web UI and the tools app keep their own policies. A link on a page built from
  data is a link only for an `http` or `https` IRI.

## Authentication

`--auth-config FILE` (`TRIPLETRAIL_AUTH_CONFIG`) says who may call, with the identity model and
the configuration of [sparql-guard](https://matdata-eu.github.io/sparql-guard/guide/authentication):
a sparql-guard configuration file works as is (its `auth` object is read, the rest ignored), and
so does a file holding only that object. `${NAME}` in a string is replaced by the environment
variable; an unset one stops the server from starting.

```json
{
  "auth": {
    "apiKeys": [
      { "sha256": "9cca4fb4…", "agent": "https://example.org/people/jan", "groups": ["tripletrail:writer"] },
      { "sha256": "51f2c0e8…", "agent": "urn:example:rinf-portal", "datasets": ["rinf"], "expires": "2027-06-30" },
      { "sha256": "e1d70a3b…", "agent": "urn:example:net-builder", "datasets": ["net*"] }
    ],
    "users": [
      { "name": "jan", "password": "$pbkdf2-sha256$600000$…", "groups": ["tripletrail:writer"] }
    ],
    "trustedHeaders": {
      "agent": "x-forwarded-user", "groups": "x-forwarded-groups",
      "agentPrefix": "https://example.org/people/", "trustedProxies": ["10.0.0.0/8"]
    },
    "anonymous": false
  }
}
```

The methods are tried in order, as in sparql-guard:

1. **Single sign-on tokens** (TripleTrail Enterprise): with `oidc` configured, a
   `Authorization: Bearer` value that is a JWT is checked as a token of an OIDC identity
   provider, as described in [single sign-on](#single-sign-on-oidc). Other bearer values
   go on to the API keys.
1. **API keys**, sent as `Authorization: Bearer <key>` or `X-API-Key: <key>`. Only the SHA-256
   hash is stored: `tripletrail hash-key` prints it (it reads the key from standard input when not
   given). Several keys may share an agent, for rotation. A key that matches nothing, or has
   expired, is a 401, never a fall-through to anonymous. After 10 unknown keys in a minute, the
   next unknown ones from that address get 429 for the rest of that minute. A key that is
   known always works, because many callers can share an address. So make keys long and random
   (`openssl rand -hex 32`): the limit does not stand between a guess and a short key.
   [Behind a proxy](#behind-a-reverse-proxy), list it, so that each client is counted by its
   own address. TripleTrail adds `datasets` (the datasets the key
   may use: others are 403, also through their Linked Data IRIs; a name ending in `*` covers
   every dataset whose name starts with the rest, #1535. Under `/$/` the key gets the dataset
   list and, for the datasets it administers, their admin routes, tasks and backups, and no
   server-wide pages; it reads the figures (`/$/stats`) and limits (`/$/limits/{name}`) of the
   datasets it may read, #2102), `expires` and `label`. `expires` is a date-time, or a date: the
   key works through that day, until midnight UTC. A date that does not exist (`2027-02-30`)
   stops the server from starting (#2066).
2. **Users with passwords**, sent with HTTP Basic (`Authorization: Basic`, as Fuseki's Shiro
   users sign in; a TripleTrail addition to sparql-guard). The file holds a hash of each
   password: `$pbkdf2-sha256$ROUNDS$SALT$HASH` (PBKDF2-HMAC-SHA256, passlib's form), which
   `tripletrail hash-password` prints with 600,000 rounds, or Shiro's
   `$shiro1$SHA-256$ROUNDS$SALT$HASH` (also SHA-512). A password in the clear stops the server
   from starting. `tripletrail import-shiro shiro.ini` prints a Fuseki `shiro.ini`'s `[users]` as
   `users` entries (roles become groups, `admin` becomes `tripletrail:admin`, passwords in the
   clear are hashed). A user has `name` (no `:`), `password`, `groups`, and optionally
   `agent` (by default `urn:sparql-guard:user:` and the name), `datasets` and `expires`, as
   keys have. A wrong password, an unknown user or an expired one is a 401, never a
   fall-through. After 10 wrong passwords in a minute, every password from that address gets
   429 for the rest of that minute, the right one too, so that no answer tells which guess was
   right. Unknown keys do not count towards it, and keys keep working. A checked password is
   remembered for 15 minutes (by a keyed hash, in memory), so clients that send it with every
   request do not pay for the slow hash each time. With users, a 401 also carries
   `WWW-Authenticate: Basic`, so browsers and curl ask for them. Without users, a Basic
   header is ignored, as before. With users, it is checked against them first, before
   trusted headers (as an API key is): behind a proxy that forwards its own Basic header
   (nginx `auth_basic`, oauth2-proxy `--pass-basic-auth`) and sets the user headers, don't
   configure users, or have the proxy drop the header (`proxy_set_header Authorization ""`).
   Passwords travel with every
   request: serve over [HTTPS](#https); the server warns at start when users sign in over
   plain HTTP on an address other than loopback.
3. **Trusted headers**, set by an authenticating reverse proxy (oauth2-proxy, an ingress with
   external auth, …). A user that is not an IRI is URL-encoded and appended to `agentPrefix`
   (default `urn:sparql-guard:user:`); groups are comma-separated. The headers are believed
   only from the addresses or CIDR ranges in `trustedProxies` (a TripleTrail addition). Without
   it they are believed only from loopback (a proxy in the same pod or host), and then never
   grant the server's own groups `tripletrail:writer` and `tripletrail:admin`: list the proxy to let
   its groups write or administer. (sparql-guard believes the headers from anyone; TripleTrail is
   stricter because here groups grant writes.)
4. **Anonymous**, when `anonymous` is true: no agent and no groups.

Without policies, the groups decide what a caller may do: every identified caller (anonymous
included, when allowed) may read, the groups `tripletrail:writer` and `tripletrail:admin` may write,
and `tripletrail:admin` may change things under `/$/`. A request with no identity is 401 (with
`WWW-Authenticate: Bearer`, and `Basic` when there are users), an identity that is not enough is 403. `/$/ping`, `/$/role/{name}` and `/$/ready`
stay open for health checks; [security](security.md#a-caller-on-the-network-without-credentials)
lists what they tell. The web UI's own pages and files (`/$/ui/`, and `/~/` with the tools
app) hold no data and answer without credentials too, so that a browser can open them and give its
key; `/` leads a browser there. `--update-token` and `--admin-token` keep working as two built-in
keys (agent `urn:tripletrail:admin`, groups `tripletrail:writer` and `tripletrail:admin`).

### Behind a reverse proxy

A reverse proxy or a Kubernetes ingress makes every request come from its own address. List it
in `auth.trustedProxies` (addresses or CIDR ranges), and the server takes the last address in
`X-Forwarded-For`, which is the one the proxy added, as the client's:

```json
{ "auth": { "anonymous": true, "trustedProxies": ["10.244.0.0/16"], "apiKeys": [ … ] } }
```

- Unknown keys and wrong passwords are counted per client, anonymous callers have their own
  limits (`callers` in [`--limits`](#operations)), and the audit log names the client. Without
  the list, everyone behind the proxy counts as one client. The server says so once in its log
  when that makes it answer 429.
- These proxies are believed about the client's address and nothing else. A proxy that also
  signs users in goes in `trustedHeaders.trustedProxies` instead (see above), which covers
  both. Don't list a proxy there that does not strip the user and group headers clients send:
  anyone could then name themselves.
- With several proxies in a row, the last address is that of the one before the last. Have the
  outer proxies' addresses resolved by the inner one (`real_ip` in nginx,
  `use-forwarded-headers` in ingress-nginx).
- Let the proxy speak HTTP/1.1 to the server (`proxy_http_version 1.1` in nginx, which may
  speak HTTP/1.0 otherwise). A client of HTTP/1.0 gets an answer of 64 MiB at most, and only once
  it is whole; a larger one is refused with a 503.

### Single sign-on (OIDC)

TripleTrail Enterprise ([enterprise](enterprise.md#single-sign-on)) takes the access tokens of an
OpenID Connect identity provider (Keycloak, Microsoft Entra ID, Okta, Auth0, …), so callers
sign in with the organisation's accounts instead of keys. A client (a script, an ETL job, an
app behind the provider's sign-in) sends the token as `Authorization: Bearer <token>`. The
`oidc` object of `auth` lists the issuers trusted:

```json
{
  "auth": {
    "oidc": {
      "issuers": [
        {
          "issuer": "https://login.example.org/realms/rail",
          "audience": "tripletrail",
          "agent": "https://example.org/people/{preferred_username}",
          "groups": ["groups", "realm_access.roles"],
          "groupNames": { "rail-editors": "tripletrail:writer", "rail-admins": "tripletrail:admin" }
        },
        {
          "issuer": "https://login.microsoftonline.com/<tenant-id>/v2.0",
          "audience": ["api://tripletrail", "<application-id>"],
          "agent": "urn:example:entra:{oid}",
          "groups": "roles"
        }
      ]
    }
  }
}
```

| Key | Meaning |
|---|---|
| `issuer` | The provider's issuer, exactly as the tokens' `iss` claim has it. |
| `audience` | One or more audiences: a token is taken only when its `aud` names one of them, so tokens the provider made for other applications are refused. |
| `jwksUri` | Where the signing keys are. By default they are found through `{issuer}/.well-known/openid-configuration`. |
| `agent` | The caller's agent IRI, from claims: `{name}` is replaced by the claim's value, percent-encoded. Default `urn:sparql-guard:user:{sub}`. A token without a claim it names is refused. |
| `groups` | The claims that hold the caller's groups (a string or an array of strings), one or more; a dot reaches into an object (`realm_access.roles`). |
| `groupNames` | Renames groups. The server's own groups (`tripletrail:writer`, `tripletrail:admin`, …) are given only through it: a group named `tripletrail:…` in the token itself is ignored, so whoever can name groups at the provider cannot make themselves an admin here by accident. |
| `clockSkew` | Seconds of clock difference allowed for `exp`, `nbf` and `iat` (default 60). |

A token is taken when its issuer is listed, its signature checks out against the issuer's
keys (RS256/384/512, PS256/384/512, ES256/384 or EdDSA; `none` and the shared-secret `HS…`
algorithms are refused), it has not expired (`exp` is required) and is already valid, and its
audience is listed. Anything else is a 401 with `WWW-Authenticate: Bearer` and the reason,
never a fall-through to anonymous, and counts towards the same 429 as unknown keys. The keys
are fetched when first needed and kept for an hour; a token signed with a key not known yet
fetches them again, so the provider can rotate its keys. The provider is asked at most
once a minute per issuer, by one request while the others go on with the keys at hand, and
when it cannot be reached the keys fetched before stay in use, so signed-in callers are not
refused while it is down. The issuer
and key addresses must be `https` (or `http` on loopback, for tests).

The caller's agent and groups are then used as those of a key: policies name them with
`sg:agent` and `sg:group`. Tokens need a licence that covers `sso`: without one (or after its
grace period) a token is a 401 that says so, while keys and passwords keep working. In the
open build, a configuration with `oidc` stops the server from starting.

#### Signing in with a browser

An issuer with a `browser` object lets people sign in to the web UI: register TripleTrail at the
provider as a web application (Keycloak: a client with *Standard flow*; Entra ID: an app
registration with a *Web* redirect URI) with the redirect URI
`https://<your server>/$/sso/callback`, and give its client:

```json
"browser": {
  "name": "Example Rail",
  "clientId": "tripletrail-ui",
  "clientSecret": "${TRIPLETRAIL_OIDC_SECRET}",
  "redirectUri": "https://tripletrail.example.org/$/sso/callback",
  "scopes": "openid profile email",
  "sessionHours": 8
}
```

| Key | Meaning |
|---|---|
| `name` | The name on the sign-in button. |
| `clientId` | The client id at the provider; the ID tokens' audience. |
| `clientSecret` | The client secret of a confidential client (best from the environment, `${…}`). Leave it out for a public client: the code is always protected with PKCE. |
| `redirectUri` | This server's public URL, ending in `/$/sso/callback`, exactly as registered: `https` (`http` only on this machine, for tests). Its origin is the server's public origin (below). |
| `scopes` | The scopes asked for (default `openid profile email`); `openid` is needed. |
| `sessionHours` | How long a session lasts (default 8, at most 720). |
| `signOutAtProvider` | `true`: **Sign out** also [signs the browser out at the provider](#signing-out-at-the-provider-too) (default `false`). |

A browser that opens the web UI without credentials (and without `anonymous`) is sent to
`/$/sso/login`, then to the provider; the provider sends it back to `/$/sso/callback`, where
the server exchanges the code at the provider's token endpoint itself (with the PKCE verifier
and the client secret), checks the ID token (signature, issuer, audience `clientId`, expiry and
the nonce of this sign-in), and opens a session. The claims of the ID token give the agent and
groups, as a token's do: have the provider put the group claim in ID tokens. A sign-in's
`state` works once and for 10 minutes, and only in the browser that started it: `/$/sso/login`
gives that browser a cookie, `tripletrail_sso_flow` (`HttpOnly`, path `/$/sso`, 10 minutes), which
the callback needs back, so someone else's sign-in cannot be finished in your browser (login
CSRF). The address a sign-in returns to is always a path on this server. One address may have
20 sign-ins under way; past that its oldest is forgotten.

The browser holds only the session's id, in the cookie `tripletrail_session` (`HttpOnly`,
`SameSite=Lax`, `Secure` when the redirect URI is https); the server keeps a hash of it. A
session is used like a key: the web UI's requests carry it by themselves. A change with a
session (any request but GET and HEAD) must come from the server's own pages: its `Origin`
must be the redirect URI's origin (or, without `Origin`, `Sec-Fetch-Site: same-origin`),
otherwise it is a 403, so another site's page cannot make a signed-in browser change things.
A session that ended or is unknown (sessions live in memory: a restart signs everyone out;
changing other parts of the configuration does not) is a 401, and the web UI signs in again.
A token or key sent in `Authorization` wins over the cookie.

| Endpoint | |
|---|---|
| `GET /$/sso` | The sign-in choices (`signIn`: `name`, `issuer`, `login`) and who is signed in (`signedIn`: `agent`, `groups`, `groupClaims` (the claim each group came from), `issuer`, `ends`, or `null`). Without browser sign-in, and in the open edition, `{"signIn": [], "signedIn": null}`; the other paths are then `404`. |
| `GET /$/sso/login?issuer=N&return=PATH` | Starts a sign-in with issuer `N` (by default the first with a `browser`), coming back to `PATH`. |
| `GET /$/sso/callback` | Where the provider sends the browser back. |
| `POST /$/sso/logout` | Ends the session (from the server's own pages) and clears the cookie: `204`. With `signOutAtProvider`, `200` and `{"signOutAtProvider": URL}`: the page sends the browser there, and it comes back to `PATH` (`?return=PATH`, a path on this server). |
| `GET /$/sso/signed-out?state=S` | Where the provider sends the browser after signing it out: on to the `PATH` of that sign-out, once, or to the web UI. |

These answer without credentials. Signing in needs a licence that covers `sso` (`403`
otherwise), and so does using a session. In the web UI, the key button shows who is signed
in, with **Sign out**, or the buttons to sign in. A sign-in that names no `return` (or one that
is not a path on this server) comes back to the web UI the server has: `/$/ui/`, or with
`--ui tools` the tools app at `/~/` (the server's root sends the browser on to it).

The tools app at `/~/` signs in the same way: a browser that opens one of its pages without
credentials (and without `anonymous`) is sent to sign in and comes back to that page. Its
`/~/config.json` names the sign-ins (`signIn`: `name`, `login`), where to sign out (`signOut`)
whether the browser is signed in with a session (`session`), and whether the server reads
without credentials (`anonymous`). The app's **Sign in** offers them beside a key, goes through
the provider at once when there is one and no key is in use, and **Sign out** ends the session.
Without `anonymous`, Sign out then goes to the signed-out page, `/~/?signed-out&return=PATH`,
rather than load the page again (the provider may still know the browser and would sign it in
at once): that page answers without sending the browser to sign in, shows no data, and offers
**Sign in**, back to `PATH`. When a session ends while a page is open, the next data
call that answers 401 sends the browser through the sign-in again, back to the same page. One
public origin serves both: the session cookie is the server's (`SameSite=Lax`, path `/`).

#### Signing out at the provider too

**Sign out** ends the session here. The provider still knows the browser, so the next **Sign
in**, by anyone at that browser, can go through without a password. On shared computers, set
`"signOutAtProvider": true` in `browser` (enterprise#202): **Sign out** in the web UI and in the
tools app then also signs the browser out at the provider, which asks for the password at the
next sign-in. It is off by default for two reasons:

- the provider has to know the address it sends the browser back to:
  `https://<your server>/$/sso/signed-out`, which is `redirectUri` with `signed-out` in place of
  `callback`. Register it first, or the provider shows an error page after signing out;
- it signs the person out of the provider, and so of their other applications there too.

This is OpenID Connect's
[RP-initiated logout](https://openid.net/specs/openid-connect-rpinitiated-1_0.html). The provider
offers it when its discovery document names an `end_session_endpoint`; when it does not, or
cannot be reached, signing out ends the session here only, and the log says so once at start (not
when the option is turned on in a running server). The server keeps the session's ID token in memory to sign out with (`id_token_hint`), until the
session ends; one longer than 4 KiB is left out, and the provider may then ask the person to
confirm. The provider is not told which page the browser goes back to: the server keeps that,
for 10 minutes, and it is always one of its own. Changing the option signs everyone out here
once.

#### Setting up Keycloak

This setup is tested against Keycloak 26. In the realm that holds your people (`rail` here):

1. **A client for scripts and apps.** Create a client, such as `tripletrail-cli`, with *Client
   authentication* on. A person's script uses *Direct access grants*, and a job with no person
   behind it uses *Service accounts roles*. Its tokens are what callers send as `Bearer`.
2. **The audience.** By default, Keycloak's access tokens name only `account` as their
   audience. In the client's dedicated scope, add a mapper *By configuration → Audience* with
   *Included Custom Audience* `tripletrail` and *Add to access token* on. Then set
   `"audience": "tripletrail"`. Tokens Keycloak makes for the realm's other clients do not
   name it, so they are refused (`The token is not for this server (audience)`).
3. **Groups.** Add a mapper *Group Membership* with *Token Claim Name* `groups` and *Full group
   path* off. Turn on *Add to ID token* too, for the browser sign-in. Realm roles are already in
   `realm_access.roles`, and the roles of a client are in
   `resource_access.<client>.roles`. Name the claims you use in `groups`, such as
   `["groups", "realm_access.roles"]`.
4. **The browser sign-in** (optional). Create a second client, such as `tripletrail-ui`, with
   *Client authentication* and *Standard flow* on. Its *Valid redirect URIs* is your
   `redirectUri`, and its client id and secret go in `browser`. Give it the group mapper of
   step 3 as well. Keycloak checks the PKCE code challenge if you set *Proof Key for Code
   Exchange Code Challenge Method* to `S256`, and TripleTrail always sends one. For
   [`signOutAtProvider`](#signing-out-at-the-provider-too), add
   `https://<your server>/$/sso/signed-out` to *Valid post logout redirect URIs*.

The issuer is `https://<keycloak>/realms/<realm>`. The keys are found through its discovery
document, so `jwksUri` is not needed. For an agent IRI that survives renaming a person, use
`{sub}` rather than `{preferred_username}`: Keycloak's `sub` is the user's id, which does not
change.

```json
{
  "issuer": "https://login.example.org/realms/rail",
  "audience": "tripletrail",
  "agent": "https://example.org/people/{preferred_username}",
  "groups": ["groups", "realm_access.roles"],
  "groupNames": { "rail-editors": "tripletrail:writer", "rail-admins": "tripletrail:admin" },
  "browser": {
    "name": "Example Rail",
    "clientId": "tripletrail-ui",
    "clientSecret": "${TRIPLETRAIL_OIDC_SECRET}",
    "redirectUri": "https://tripletrail.example.org/$/sso/callback"
  }
}
```

#### Setting up Microsoft Entra ID

In the Entra admin center, under *App registrations*:

1. **Register TripleTrail.** Create an app registration, such as `TripleTrail`, for accounts
   in this organisational directory only. Under *Expose an API*, set the *Application ID URI*
   (`api://tripletrail`, or the default `api://<application-id>`) and add a scope, such as
   `access_as_user`. Scripts ask for that scope. A job with no person behind it uses the client
   credentials flow with the scope `api://tripletrail/.default`.
2. **Version 2 tokens.** In the app's *Manifest*, set `"requestedAccessTokenVersion": 2`
   (`accessTokenAcceptedVersion` in the older manifest). Otherwise Entra issues version 1 tokens
   for the API, whose issuer is `https://sts.windows.net/<tenant-id>/` and not the issuer
   below. In version 2 tokens, `aud` is the application id. List both forms in `audience`, as
   the example below does.
3. **Groups or roles.** Either:
   - define *App roles* (such as `Rail.Editor`) and assign people, groups or applications to
     them under *Enterprise applications*. They arrive in `roles`, by name. This is the
     simpler way, and the only one for applications.
   - or, under *Token configuration*, add a *groups claim* (security groups). Groups then
     arrive in `groups` as object ids (GUIDs), which `groupNames` renames. A person in more than
     200 groups gets no `groups` claim at all (Entra sends a link to Microsoft Graph instead,
     which TripleTrail does not follow), so assign the groups to the application and choose
     *Groups assigned to the application*, or use app roles.
4. **The browser sign-in** (optional). Under *Authentication*, add the *Web* platform with your
   `redirectUri`. Under *Certificates & secrets*, add a client secret for `clientSecret`. The
   `clientId` is the application id. App roles and the groups claim are in ID tokens too. For
   [`signOutAtProvider`](#signing-out-at-the-provider-too), add
   `https://<your server>/$/sso/signed-out` as a second redirect URI of the *Web* platform. That
   option is tested against Keycloak, not yet against Entra ID.

The issuer is `https://login.microsoftonline.com/<tenant-id>/v2.0`. Use `{oid}` for the agent:
`oid` is the person's (or application's) object id, the same in every application of the
tenant, while `sub` differs from one application to the next.

```json
{
  "issuer": "https://login.microsoftonline.com/<tenant-id>/v2.0",
  "audience": ["api://tripletrail", "<application-id>"],
  "agent": "urn:example:entra:{oid}",
  "groups": ["roles", "groups"],
  "groupNames": {
    "Rail.Editor": "tripletrail:writer",
    "5f0c6a1e-0000-0000-0000-000000000000": "rail-planning"
  },
  "browser": {
    "name": "Example Rail (Entra ID)",
    "clientId": "<application-id>",
    "clientSecret": "${TRIPLETRAIL_OIDC_SECRET}",
    "redirectUri": "https://tripletrail.example.org/$/sso/callback"
  }
}
```

When a token is refused, its reason says which check failed, and an admin can send it to the
explain endpoint, `GET /$/access/datasets/{ds}/explain` with the header
`X-TripleTrail-Explain-Token` ([dataset access](#dataset-access-with-policies)), to see the
agent and groups it gives and the claim behind each group.

### Dataset access with policies

Who may read and write each dataset is written as
[sparql-guard policies](https://matdata-eu.github.io/sparql-guard/reference/policy-language), in
Turtle or TriG files named in the same configuration file (paths relative to it):

```json
{
  "auth": { "anonymous": true, "apiKeys": [ … ] },
  "datasets": {
    "rinf": { "policies": ["rinf.ttl"] },
    "network": { "policies": ["network.ttl"], "admins": ["network-admins"] }
  }
}
```

```turtle
@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
@prefix ex: <https://example.org/policies/> .

# rinf.ttl: RINF is open data
ex:RinfPublic a sg:Policy ; sg:agent sg:Anyone ; sg:readAllGraphs true .

# network.ttl: everyone signed in reads, the asset team writes
ex:NetworkReaders a sg:Policy ; sg:agent sg:AuthenticatedAgent ; sg:readAllGraphs true .
ex:NetworkWriters a sg:Policy ; sg:group "network-assets" ; sg:writeAllGraphs true .
```

- A policy applies to its `sg:agent`s (an IRI, `sg:Anyone` including anonymous callers, or
  `sg:AuthenticatedAgent`) and `sg:group`s. The grants of all policies that apply add up.
- `sg:readAllGraphs true` lets the caller query the dataset and read it over the Graph Store
  Protocol and Linked Data. `sg:writeAllGraphs true` (a write term proposed for the
  sparql-guard spec) also lets it update the dataset, over SPARQL Update and the Graph Store
  Protocol; writers read too.
- A top-level `policies` (as in a sparql-guard configuration) applies to every dataset without
  its own. Once any policies are configured, a dataset without policies is closed: only admins
  reach it. Policies named under an alias (its own name, not a pattern that covers it) apply to
  the alias whatever it points to, so a swap does not change who may read.
- The groups `tripletrail:writer` (write everywhere) and `tripletrail:admin` (everything) still apply.
  `datasets.<name>.admins` lists agents or groups that may detach, back up, compact, upgrade
  and swap that dataset, and create a dataset of that name; snapshots to a server path,
  opening a directory of the server and everything server-wide stay with `tripletrail:admin`.
- A key or user in `tripletrail:admin` with `datasets` of its own administers those datasets only,
  as if it were in their `admins`. It can also follow them as a replica (`--follow-token`), but
  not promote one. The access pages, `/$/server`, `/$/metrics`, changes of `/$/limits`,
  running a request as someone else ("view as") and everything else server-wide need an admin
  without `datasets`.
- A key of `datasets` that ends in `*` is a name pattern (#1535): `net*` covers every dataset
  whose name starts with `net`, and an alias that points to one of them. A dataset's own entry wins, then the longest
  pattern that covers it, then the top-level `policies`; a `*` anywhere else stops the server
  from starting. A pattern's `policies`, `admins` and `shapeEditors` apply to every dataset it
  covers. A pattern is a plain prefix: `net*` also covers `network-of-someone-else`, so
  prefer `net-*` and give the alias `net` an exact entry with the same admins when other
  names on the server start with `net`. A pattern, here and in the `datasets` of a key or user,
  counts for an alias by the dataset it points to: an alias `net` of `geo-1` gives the rights
  that the caller has on `geo-1`. An alias with an entry of its own counts by that entry and by
  the dataset: its admins need both, and a key or user in `tripletrail:admin` whose `datasets`
  names only the alias reads through it, but does not write or administer. So an application on a shared server can build into a
  fresh dataset, swap its alias and drop the old one, and nothing of anyone else's:

  ```json
  {
    "auth": { "apiKeys": [
      { "sha256": "…", "agent": "urn:example:net-builder", "groups": ["net-builders"], "datasets": ["net*"] }
    ] },
    "datasets": { "net*": { "admins": ["net-builders"] } }
  }
  ```

  Its admins create `net-2` (`POST /$/datasets?name=net-2`, a restore only from a backup of a
  dataset in the pattern, an alias only of one), swap `net` to it (the alias and its new
  target must both be theirs) and detach `net-1`; `geo-1` answers 403 to all of that.
  `/$/tasks` and `/$/backups-list` show them their own datasets' tasks and backups. The
  `--admin-token` stays server-wide; keys and users for a pattern are made under `/$/access`.
  `datasets.<name>.shapeEditors` lists agents or groups that may propose changes to the
  dataset's shapes as pull requests (TripleTrail Enterprise, see
  [proposed shape changes](#proposed-shape-changes-tripletrail-enterprise)) without being its
  admins; the forge's review decides who approves.
- `/$/datasets` and `/$/stats` list only the datasets the caller may read, and
  `/.well-known/void` describes only those. `/$/server`, `/$/metrics`, `/$/status` and
  `/$/limits` name every dataset, so with policies they need `tripletrail:admin` or
  `tripletrail:monitor` (give the Prometheus scraper a key in that group). These two groups
  also see every dataset in `/$/stats` (#1808): counts and sizes, not the data. With policies,
  `/$/tasks` and `/$/backups-list` show anyone else only the tasks and backups of the datasets
  they administer (#1535).
- `sg:readGraph <g>` (repeatable) lets the caller read only those graphs of the dataset (#201);
  `<urn:x-arq:DefaultGraph>` names the store's default graph, as in Fuseki. Grants of several
  policies add up, and `sg:readAllGraphs` of any of them lifts the limit. A query then sees the
  union of the readable graphs as its default graph and the readable named graphs as its named
  graphs; `FROM`, `FROM NAMED` and `default-graph-uri` / `named-graph-uri` only narrow that.
  Other graphs look empty: `GRAPH ?g` does not list them, and the Graph Store Protocol answers
  404 for them (the default graph, unless granted, is empty). The limit is applied to the
  dataset the engine evaluates on, so property paths, `GRAPH ?g` and the result cache keep to it
  too. Such a caller gets the query endpoint, Graph Store `GET`, describe and Linked Data, and
  the service description, all keeping to those graphs (#203): describe and Linked Data
  describe a resource from the readable graphs only and answer 404 for one that is only in
  others (not 403, which would tell it exists), and their `ETag` differs between callers with
  other grants and is a hash of the description itself, not of the store's write generation,
  so a write to other graphs does not change it; such a caller's query answers carry no
  `X-Cache` header, which would also tell that a write happened; the service description lists only the readable named graphs, and gives no
  size for the default graph. Spatial filters and joins go through a view of the spatial index
  that holds only the geometries of the readable graphs: it is made on the first spatial
  query of a set of grants (a lookup per indexed geometry) and kept, for up to eight sets of
  grants, until the next write. Nearest-neighbour shortcuts, counts from statistics and the
  range index are left out for such callers. Explain evaluates the query on the readable
  graphs and answers its row count alone (`{"rows":N,"restricted":true}`): the plan and the
  spatial rewrite's counters are chosen from what the whole store holds, so they would tell
  whether other graphs hold a guessed triple. `/{ds}/void`
  gives only the subsets of the readable graphs, without the counts, classes, properties and
  vocabularies of the whole dataset. OGC API Features and the vector tiles list only the
  collections with a feature in the readable graphs, and read features, extents and tiles
  from those graphs only; tiles and extents are cached per set of grants. Their collections,
  property schemas (`/queryables`), filter parameters and `/api` come from shapes generated
  from the readable graphs only (`Engine::dataset_profile_in`), with the dataset's own shapes
  over them, so they name no class or property that is only in other graphs. That profile
  is made at the first such request after a write, and kept for up to 16 sets of grants.
  The RDF4J API answers such a caller its reads (queries, `statements`, `contexts`, `size`,
  `namespaces`) from the readable graphs, and refuses its writes and transactions (403). The
  dataset listings (`/$/datasets`, `/.well-known/void`, the RDF4J `repositories`) name the
  dataset, without its counts or its place on disk (read-only in RDF4J's, described from the readable graphs in
  VoID). A workspace sample of the dataset takes the readable graphs only; an overlay,
  which would share every graph, is refused (403). Of the services, the `st:` (PostGIS
  set-returning functions), window, path search and pgRouting (`pgr:`) services may be
  called: their sub-selects read the same readable graphs as the query, narrowed by its
  `FROM`; path search follows only the edges of those graphs (a `path:graph` outside them has
  no edges), and a routing network is built from them and cached apart for each set of
  graphs. `tt:shapes`, `tt:vehicle`, `tt:compatibilityShapes` and `tt:shaclRules`, which
  check shapes on the store itself, are refused (#203). An update may call the same services:
  their sub-selects read the graphs of its `WHERE` (the readable named graphs, or its `USING`
  narrowed to them), and the operations of one update that call one must read the same
  graphs. Under row rules (#202) queries may call them too, and an update no `SERVICE` at all. Any
  other `SERVICE`, one called inside another, and `SERVICE` in an explain are refused: with 403 and the rule `limited access` when it calls another server
  ([federated queries](#federated-queries)), also with `SILENT`, else with 400. The
  dataset's admin reads (profile, shapes, validate, infer, stats) still answer 404
  for it.
- `sg:writeGraph <g>` (a write term proposed for the sparql-guard spec) lets the caller write
  those graphs, and read them. An update is checked before it runs, and refused as a whole
  (403, nothing applied) if it may change another graph: `INSERT DATA`, `DELETE DATA`, the
  templates of `DELETE`/`INSERT` (with `WITH`), `CREATE`, `CLEAR` and `DROP` must name
  writable graphs. A template with `GRAPH ?g`, and `CLEAR`/`DROP` of `NAMED` or `ALL`, are refused,
  since what they change is not known beforehand. The `WHERE` of an update by a caller that
  reads only some graphs reads those graphs only: `USING` and `WITH` are narrowed to them, and
  without either it reads the union of the readable named graphs, never the stored default
  graph. So for a caller that may write only the default graph, `DELETE WHERE { <s> ?p ?o }`
  matches nothing and deletes nothing (200); use `DELETE DATA` there. A `WHERE` that names a
  graph the caller may not read sees it empty, so `COPY <unreadable> TO <mine>` answers that the
  graph does not exist, as for one that doesn't, and leaves `<mine>` as it is. `COPY DEFAULT TO <mine>` reads the caller's default graph (the union of the graphs it
  reads) as it was before the request, so `<mine>` ends up holding all of it, its own triples
  included. Over the Graph Store Protocol such a caller writes one writable graph, named with
  `?graph=` (or `?default` with `<urn:x-arq:DefaultGraph>`); a TriG or N-Quads body that names
  any other graph is refused (403, nothing applied). Other services, the RDF4J API included, do not take its writes (403); they still answer its reads.
- `sg:appendAllGraphs true` and `sg:appendGraph <g>` (write terms proposed for the
  sparql-guard spec, #1520) let the caller add to the dataset or those graphs, and never remove
  or replace what is there. They grant no reading: a caller that adds and reads gets
  `sg:readAllGraphs` or `sg:readGraph` too, and one that only adds reads nothing (its `WHERE`
  sees an empty dataset). Over SPARQL Update, `INSERT DATA`, `INSERT … WHERE`, `CREATE` and `ADD`
  are allowed; an update with `DELETE DATA`, a `DELETE` template (`DELETE WHERE`,
  `DELETE`/`INSERT`), `CLEAR`, `DROP`, `COPY` or `MOVE` of a graph the caller may only add to,
  or a `GRAPH ?g` delete template, is refused as a whole (403, nothing applied), even when it
  would match nothing. Over the Graph Store Protocol such a caller may `POST` (201 for a new
  graph only if it may read the graph, else 204); `PUT` and `DELETE` answer 403. Over the REST
  API ([REST](#rest-api-json-ld)) it may create records and add values; a write that removes or
  replaces a value answers 403. The RDF4J API and `/{ds}/import` refuse its writes, and answer its reads. Grants
  add up: `sg:writeGraph <wip>` with `sg:appendGraph <log>` deletes in `<wip>` and only adds to
  `<log>`; `sg:writeAllGraphs` includes appending.
- Every write route checks a write against these grants before it runs. The store checks
  again when the request commits: an added quad in a graph the caller may not write
  or add to, or a removed one in a graph it may not remove from, refuses the whole commit
  (403, nothing written), whichever route made it. A bulk load by such a caller is refused
  whole. Callers that may write the whole dataset are not checked, at no cost.
- Row rules (#202, **TripleTrail Enterprise**, #818; see [enterprise](enterprise.md#row-level-policies)): `sg:visibleIf <shape>` hides the targets of the shape that do not conform
  to it, as subject and (unless `sg:hideReferences false`) as object; `sg:hideProperties
  <shape>` hides the predicates of the shape's `sh:property` paths on its targets, or
  everywhere when it has none; `sg:editableIf <shape>` (a proposed term, TripleTrail only for
  now) hides nothing but lets a writer change only the targets of the shape that conform to
  it: every resource an update, Graph Store or RDF4J write changes must conform before and
  after (so a writer cannot claim a resource, nor give one away), else 403 and nothing
  changes. `sg:requestingAgent` in `sh:hasValue`, `sh:in` or
  `sh:targetNode` stands for the caller (`urn:sparql-guard:anonymous` when anonymous). An
  RDF 1.2 triple term whose triple the rules hide is hidden too, with every triple that names
  it (`rdf:reifies`, annotations), and under rules that hide anything a nested triple term
  (one whose object is a triple term) is hidden whole, as in sparql-guard. The
  shapes are in the same policy files. Rules of every policy that applies are added up (deny
  wins); visibility is judged over the graphs the caller may read, not over a query's own
  dataset. Callers from whom the rules hide anything do not read the graph of a kept entailment
  (see [row rules and entailment](enterprise.md#row-rules-and-entailment)).
  A literal target (of `sh:targetObjectsOf`) is a value, not a resource, and is
  never hidden. Admins of the server or the dataset see everything.

  They are enforced inside the store: every quad scan of the caller's query drops what the
  rules hide, so joins, `OPTIONAL`, `MINUS`, `EXISTS`, aggregates and `*`/`+` paths (allowed
  whatever `sg:allowTransitivePaths` says) see only the visible rows. The hidden set is
  computed once per store version, rules and graphs (and agent, for shapes that use
  `sg:requestingAgent`), and shared. After a write it is brought up to date by judging again
  only the resources the write touched (2 to 4 ms instead of 440 ms for rules on 200,000
  resources), when every shape is local: its targets and checks read only the focus node's
  own quads and the quads along its property paths (single predicates or sequences of up to
  four, with `sh:class` on the values counting as one more step; no `sh:node` on values, no
  other kind of path, no `sh:qualifiedValueShape`, `sh:closed` or SPARQL constraints) and the
  write did not change `rdfs:subClassOf`. The nodes that reach a touched resource along those
  paths are judged again with it (enterprise #7: a write under 20 shapes, one of them on
  `ex:vendor/ex:country`, went from 6 to 7.5 s to 4 to 47 ms on 200,000 offers). Otherwise,
  after bulk loads or writes of more than 65,536 quads, and when more than 65,536 resources
  would be judged again, the rules are compiled anew. An "own records" shape, one that names
  `sg:requestingAgent` only as the `sh:hasValue` of its own property shapes (`sh:property [
  sh:path ex:owner ; sh:hasValue sg:requestingAgent ]`), is not judged again for every agent:
  its targets, and those that fail the rest of the shape, are worked out once per store version
  and shared, as a bitmap, by every agent's filter, which only lists the agent's own records
  (enterprise #7: with 1,000 agents on 200,000 offers, a first query as a new agent went from
  200 to 250 ms to 3 to 6 ms, and the server from 1.5 GB to 160 MB). A hidden set is
  computed once however many requests need it at the same time: the others wait for it
  (enterprise #110). After a write, a read under row rules waits up to 25 ms for the hidden set
  of the new version; when its compute takes longer, the read is answered from the previous
  version of the data, with that version's hidden set, while the new one is computed once in
  the background: the read starts the compute of its own rules at once, so a caller sees the
  write after about one compute of its own rules, however many other rule sets are computed
  after the same write, and after about two while writes keep coming (one such compute per
  rule set runs at a time, and one more follows when the data moved on meanwhile). Such a read does not see the write yet, and never sees what its rules
  hide. What the server keeps for such callers (the map's counts, collections, class lists) is
  kept for the version it was read from, and used for that version alone.
  A caller writing under row rules reads its own write: its hidden set is ready when the write
  returns. When the server attaches a dataset or reads its access configuration again, it
  starts computing the hidden sets of the anonymous caller and of each group of a policy with
  row rules (for shapes that do not use `sg:requestingAgent`), so that their first reads do not
  wait for it. Full-text search (`tt:search`, `text:query`, the map search) reads
  an index of the visible labels alone, ranked as on a store holding only them (#203; see
  [full-text search](full-text-search.md#access-control)). The built-in services (`st:`, the window service, path search and `pgr`)
  read the same view: their sub-selects, the edges path search follows and the networks routing
  builds hold only the visible rows, and the networks are cached apart per rules. `tt:shapes`,
  `tt:vehicle`, `tt:compatibilityShapes` and `tt:shaclRules`, which read the store
  directly, are refused, as are other services and a service called inside another (400). The
  query cache is not used. Compiling the rules stops with the query's timeout. Such a caller may
  also read RDF descriptions (`describe`, Linked Data; a hidden resource is not found, 404)
  and the Graph Store Protocol (`GET`; a named graph with nothing visible is not found), from
  one view of the store judged as a whole, and the RDF4J API's reads (queries, `statements`,
  `size`, `contexts`; its writes answer 403), and OGC API Features and vector tiles: the
  collections, queryables, extents, items and tiles come from the view, with the shapes
  generated from it, so a hidden class or property is no collection or queryable. Spatial
  filters and joins use a view of the spatial index holding only the geometries the view
  shows, kept per store version and rules. The HTML describe page and its view model read
  the same view, and `explain` gives the row count alone (`{"rows":N,"restricted":true}`), as
  for a caller who reads only some graphs. A caller with row rules who may write sends SPARQL
  updates (`INSERT DATA`, `DELETE DATA`, `DELETE`/`INSERT … WHERE`; other operations such as
  `CLEAR` or `COPY` answer 403) under the same rules: the `WHERE` matches only the
  visible rows, deleting a quad the caller cannot see changes nothing, and adding a quad about
  a hidden resource, pointing to one, or with a hidden property is refused (403), as is an
  update that leaves a resource it touched hidden from the caller (so a new resource must be
  visible once written; only the resources an update changes are judged, so a small update
  stays fast on a large store). Adding a hidden quad that is there already is refused too, so the
  answer does not tell whether it exists; that a 403 names a hidden resource (where an unused
  IRI would be accepted) is known and accepted. A refused update changes nothing. Graph Store
  Protocol writes (`PUT`, `POST`, `DELETE`) work the same way: they name one graph (`?graph=` or
  `?default`, else 403), `PUT` and `DELETE` remove only the quads the caller sees of it (hidden
  ones stay), and a graph with nothing visible in it is absent (`DELETE` answers 404, a write to
  it 201). The RDF4J API's statement writes (`POST`/`PUT`/`DELETE` of `statements`, updates)
  and transactions do too (`PUT` removes only what the caller sees; reads in a transaction
  read the caller's view), for a caller who may write the whole dataset. Namespace changes,
  bulk loads, the service description and the admin reads answer 403 for now, and dataset
  listings show the dataset without counts or graphs. The Access page
  changes the graph access of a policy with row rules and keeps its rules, and its **Row rules**
  section lists, adds and changes them (see
  [the guide](guide/12-access-control.md#rows-hidden-from-some-callers)).

  `GET /$/access/datasets/{ds}/explain?agent=&groups=` (server admins) explains a caller's
  access (`agent` an IRI or `anonymous`, the default; `groups` separated by commas): whether
  it reads and writes the dataset, whether it may only add (`append`, #1520), the graphs it
  may read, write or add to (`appendableGraphs`, `null` when it may add to all) when only
  some, the IRIs of
  the policies that apply and the row rules in force. With `resource=<iri>` it tells whether
  the caller sees that resource, which `sg:visibleIf` shapes hide it, which of its properties
  `sg:hideProperties` hides and which `sg:editableIf` shapes keep it from being changed (each
  rule judged on its own), whether it is the subject of any quad (`exists`) and of one in a
  graph the caller may read (`readable`); `editable` is about the graphs the caller may write
  when only some. With `query=` it lists the query's triple patterns with how many matches
  each has and how many the caller sees (`restricted` when fewer); patterns inside `FILTER
  EXISTS`/`NOT EXISTS` and property paths are not listed.
  In TripleTrail Enterprise, a [single sign-on](#single-sign-on-oidc) token sent in the header
  `X-TripleTrail-Explain-Token` (never in the URL, where it would end up in logs) takes the place
  of `agent` and `groups`: the answer is for the token's bearer, and `token` has its `issuer`
  and `groupClaims`, the claim each group came from (`{"group": "tripletrail:writer", "claim":
  "roles"}`). A token the server would refuse is a 422 with the reason.

  The shapes may only use the SHACL subset of the sparql-guard spec (targets, paths, value
  type, cardinality, value range, string, `sh:equals`, `sh:disjoint`, logical and shape-based
  constraints, `sh:in`, `sh:hasValue`, `sh:deactivated`, and descriptive terms); anything else
  (`sh:sparql`, `sh:closed`, `sh:lessThan`, …), a recursive shape, a `sg:hideProperties` path
  that is not a plain IRI, or a shape that is not in the files makes the file fail to load,
  rather than show more than it says. That holds for the shape of a rule and for each shape it
  refers to (`sh:node`, `sh:property`, `sh:not`, `sh:and`, `sh:or`, `sh:xone`), and the error names
  the missing one. A property shape needs a `sh:path`, and a `sg:hideProperties` shape at least one
  `sh:property` of its own: those of shapes it refers to are not hidden, so it may not refer to
  any. Unknown `sg:` terms and policies without an agent or group are refused as well.

The file and its policy files are checked for changes every second and reloaded without a restart; a file that no
longer parses keeps the previous configuration and the error goes to standard error. Without
`--auth-config` nothing changes: reads are open and the two tokens guard writes and admin.

### The access admin API

Server admins (`tripletrail:admin`, not limited to `datasets`) read and change who may do what
under `/$/access` (#205),
the API the access pages use:

- `GET /$/access`: for each dataset, its policies (as JSON: `id`, `agents`, `groups`,
  `readAllGraphs`, `writeAllGraphs`, `appendAllGraphs`, `readGraphs`, `writeGraphs`,
  `appendGraphs`, and the row rules
  `rowRules`, `[{"rule": "sg:visibleIf", "shape": IRI}]`, with `hideReferences`), the files they come from,
  whether it has policies of its own, whether they can be edited (Turtle files only) and whether
  it is closed (policies are on and none apply to it); the API keys (label, agent, groups,
  datasets, expiry, and the first 8 hex digits of the hash as an id, never the hash); the
  users (name, agent, groups, datasets, expiry; never the password hash); the
  groups in use, with how many keys and users are in them and which policies name them; anonymous access and the
  trusted headers.
- `GET /$/access/datasets/{name}/graphs`: the named graphs, with their triple counts and a
  label (`dct:title` or `rdfs:label` of the graph, in any graph), for the graph access matrix.
- `PUT /$/access/datasets/{name}/policies` with a policy as JSON writes it into the dataset's
  Turtle policy file (the file that holds it, or the first one), and
  `DELETE /$/access/datasets/{name}/policies?id=IRI` removes it. Only the statements about that
  policy are rewritten: comments, other policies and the policy's own triples outside `sg:`
  (a label) stay. A dataset without policies of its own first gets `policies/{name}.ttl` next
  to the configuration file, starting as a copy of the default policies, and the configuration
  names it (the JSON file is written again, with its keys sorted). An edit that would not load
  puts every file back and answers 422. The change applies at once. A policy's `rowRules`
  (TripleTrail Enterprise) are written as given; a body without the key keeps those the file
  has, so an older client never drops them. A policy whose rule names a shape written in place
  (a blank node) is left to its file (422).
- Row rule shapes (enterprise#8, TripleTrail Enterprise): `GET /$/access/datasets/{name}/shapes`
  lists the node shapes of the dataset's policy files, each as Turtle with the policies whose
  rules use it (`usedBy`) and the row rule builder's fields for it (`form`, enterprise#119:
  `{target, conditions, anyOf, properties}`, the conditions as `{path, op, value, valueKind}`,
  where `valueKind` is `iri`, `literal`, `date`, `dateTime`, or `string` for text that reads as
  a number or boolean, such as `"25"` (#901), and `anyOf` as one list of conditions per `sh:or`; `null` for a shape the builder could not
  write back as it is, such as one with a label, `sh:minCount 2` or a language-tagged value),
  the policy terms only TripleTrail enforces, not the sparql-guard proxy (`nativeTerms`,
  enterprise#120: `[{term, label, reason}]`, the write terms `sg:editableIf`, `sg:writeAllGraphs`,
  `sg:writeGraph`, `sg:appendAllGraphs` and `sg:appendGraph`, kept in `crates/tripletrail-server/ui/native-terms.json`, which the Access
  page marks "TripleTrail only"), and the classes of the data with their instances (at most 200); with
  `?class=IRI` also that class's properties, most used first, with a sample value, whether
  values are IRIs or literals (`kind`), and the datatype of the literals when they all have the
  same one (`datatype`, #901), and with `&property=IRI` too the property's `values` on them
  (`[{value, uses}]`, at most 50, most used first, without text that has a language). Without `class`, each shape also has its
  `label` and `classes`, and the answer lists the dataset's own shapes (`datasetShapes`,
  enterprise#330: those of its pack, its data and its own set, not the generated ones), each as
  `{shape, label, classes, refused}`, where `refused` gives by kind of rule (`visibleIf`,
  `editableIf`, `hideProperties`) why it cannot have the shape; `datasetShapesError` says why they cannot be
  read. A rule uses a copy of such a shape: `?copy=IRI&id=IRI` answers the dataset's shape `copy`
  as the policy shape `id`, `{id, copyOf, turtle, withoutValue}`, to preview and `PUT` as any other. The copy has
  what the shape refers to written in place, a `prov:wasDerivedFrom` to its source, and no names,
  messages or display settings; `withoutValue` names the properties that a resource may lack and
  still conform. It is 404 for no such shape, and 422 for one that cannot be copied (deactivated, without
  conditions, with `tts:orderedPeriod` or a constraint component of its own, named by the data with `sh:shape`, referring to itself or to a shape that is not there, or over 2,000 triples). The
  listing gives a copy's `copyOf`, `{shape, state}`: `same`, `changed` (with both versions as Turtle, `was`
  and `turtle`, and `withoutValue` and `refused` of the new one), `gone`, or `unknown` with the `error`.
  A change of the source never changes a rule. `PUT …/shapes` with `{"id", "turtle"}` writes a shape: the
  Turtle may use the file's prefixes and must describe only that shape and its blank nodes,
  and is written again from its triples (`sh:` and `sg:` prefixes are added when missing).
  `DELETE …/shapes?id=IRI` removes one; a shape a rule still uses cannot be removed (422,
  naming the policy). These calls write shapes only: an id the file types as `sg:Policy`, and
  Turtle with a predicate or a type from the `sg:` vocabulary, are refused (422), as is
  removing anything that is not a `sh:NodeShape` of the file. Changing a file that has row rules needs a licence that covers `row-policies`.
- `POST /$/access/datasets/{name}/preview` (TripleTrail Enterprise) shows what a change would
  hide from a caller before it is saved. The body: `agent` and `groups` (as explain takes
  them), and the change, `shapes` (`[{"id", "turtle"}]`) and `policy` (as `PUT …/policies`
  takes it), applied to a copy of the policy file in memory. The answer has the row rules
  now (`rowRulesNow`) and after (`rowRulesAfter`), and for each class (at most 200) its
  `instances` and how many the caller sees now and after (`visibleNow`, `visibleAfter`). For
  the first 20 classes it judges up to 100 instances one by one: `hidden` and `visible` give
  up to three examples each, and `sampledEditable` how many of the `sampled` the caller could
  change. The graphs the caller may read are those in force: the preview is about row rules.
  The shapes listing and the preview run under the dataset's query timeout (`--timeout`, or
  the dataset's limits); when it is up they answer 503 with "The operation took longer than
  its timeout".
- `POST /$/access/keys` with `{"agent": IRI, "label", "groups", "datasets", "expires"}` (all
  but `agent` optional, as in `auth.apiKeys`) creates an API key: a random `mg_…` key that the
  answer (201, `{"id", "key"}`) shows once. Only its SHA-256 hash goes into the configuration's
  `apiKeys`. An `expires` in the past is a 400. A group that no policy, no `admins` or
  `shapeEditors` list and no part of the server names, and a dataset that is not there, do not
  stop the key, as they may come later: the answer then has `warnings`, a list with a sentence
  for each such name (`"No policy names the group planers yet"`). `DELETE /$/access/keys/{id}` revokes the key with
  that id; 409 for a built-in token (`--admin-token`, `--update-token`) or an id that is the start
  of several hashes. Two more are a 409 (#2103): the last key that gives `tripletrail:admin` without a limit to `datasets`, when no
  user with a password and no `--admin-token` gives it either, and the key of the request itself,
  unless `?confirm=self` is there. An admin who signed in through a proxy or an identity provider
  may revoke the last key. The overview shows when each key was last used since the server
  started (`lastUsed`), and which one the request is signed in with (`own`).
- `PUT /$/access/anonymous` with `{"anonymous": true}` or `false` turns anonymous access on or
  off.

Every change made through `/$/access` is kept: the configuration file and the policy files
it names are saved as a version in `.access-history/` next to the configuration (with the
configuration's file permissions, as they hold the key hashes), with the time, the admin's
agent and what changed. The first change first keeps the files as they were found. The last
100 versions are kept. `GET /$/access/history` lists them, `GET /$/access/history/{n}` gives
one with the files of the version before it, and `POST /$/access/history/{n}/restore` puts
the files back as they were then. A restore keeps the current `apiKeys`, so it never brings
back a revoked key or takes away a new one; policy files that the access pages made after
that version are removed (they stay in the history). The restore is a new version, so it can
be undone too. Before every change and restore, files changed by hand (or by another tool)
since the last version are kept first, as a version "Changed outside the access pages", so a
restore never drops them without a trace. `GET /$/access/history/{n}` also gives the files as
they are now (`current`), so a page can show what a restore would change; key hashes in it
are cut to the 8 hex digits the overview shows.

With **TripleTrail Enterprise**, `"review": true` in the `auth` object (#207) puts four eyes on
these changes: a policy written or removed, anonymous access turned on or off, a restore, and
a key whose groups include `tripletrail:admin` are not made but proposed. The answer is `202`
with the proposal (`proposal` number, `status` `pending`, `by`, `time`, `description` and
the `change` itself); a policy that cannot be read is refused at once (400). `GET
/$/access/proposals` lists them, newest first (pending ones and the last 100 decided). `POST
/$/access/proposals/{n}/approve`, by another admin than the one who proposed it (403
otherwise, for a caller without an agent, and for the built-in `--admin-token`, a shared
secret that stands for nobody, which also cannot propose), makes the change then, onto the files as they
are, and answers what the change answers (a new key, shown once, to the approver) with the
proposal, now `approved` with `decidedBy` and `decided`; when the change no longer applies, it
fails as it would have and stays pending. `POST …/reject`, by any admin (the proposer can
withdraw), drops it. A decided proposal answers 409. The access history records the change as
the approver's, with "(proposal N by AGENT, approved)". Revoking a key and keys without
`tripletrail:admin` are not held back: neither lets one admin do more alone. The proposals are
kept in `.access-history/proposals.json`. A dataset that is neither attached nor configured
is refused when proposed (404). With `X-TripleTrail-View-As`, every change under `/$/access`
(made, proposed, approved or rejected) answers 403: changes are made under the admin's own
name, and the audit log names the admin who sent a view-as request, with `viewAs` (agent and
groups) for whom they viewed as. The Access page of the web UI lists the pending
proposals with Approve and Reject buttons. Like the audit log, review does not depend on the
licence, and the open build refuses a configuration with `review`. It covers changes made
through `/$/access`; whoever can edit the files on the server is not held back by it.

A server admin can run a request as someone else, to check what they see ("view as"): the
header `X-TripleTrail-View-As` names an agent IRI (or `anonymous`) and
`X-TripleTrail-View-As-Groups` that caller's groups, separated by commas. The request then has
exactly that caller's access, and none of the admin's own (so `/$/` admin pages answer 403).
A caller outside `tripletrail:admin`, or limited to `datasets`, sending the header gets 403.

Once one dataset has policies, every dataset without any is closed to all but admins: give
each dataset its policies before opening one to the public.

The UI's **Access** page (`/$/ui/access`) is built on this API: an overview of the datasets
(with a warning for the closed ones, and each one's `admins`), the API keys (create one, shown once, or revoke one), the password users (changed in the configuration file) and the groups, an anonymous access switch, and per dataset a graph
access matrix. Its rows are the graphs (with "All graphs" and the default graph), its columns
the policies, one per group or agent (a new column makes a policy
`urn:tripletrail:access:{dataset}:{name}`), and each cell is none, read, add only, read and
add only, or write. "Grant many
graphs at once" sets a column for every graph whose IRI starts with a prefix; the grants are
written one `sg:readGraph`, `sg:appendGraph` or `sg:writeGraph` per graph, so the file stays plain sparql-guard. "View
as someone else" opens the query page as an agent with groups (or anonymously), with a banner
saying whose view it is until you stop it; it lasts for the browser tab. The map, the
graph explorer, Records, Search and the top bar's search box show that caller's view too, and
Records and Search offer no change meanwhile (#2629); describe pages, opened
as plain links, still show your own. The **History**
table lists every change, shows what it changed as a line diff, and restores an earlier
version.

## Operations

- **Readiness and health**: `/$/ready` for load balancers and Kubernetes readiness probes,
  `/$/ping` for liveness. The Docker image has a `HEALTHCHECK` (`tripletrail health`, no curl
  needed).
- **Shutdown**: on SIGTERM (or Ctrl-C) the server stops taking requests and closes its port at
  once (#878), so a server started in its place can listen while the old one finishes, `/$/ready` answers
  503, running requests get `--shutdown-grace` seconds (30 by default) to finish, and read-write
  datasets written to since their last checkpoint are checkpointed, so the next start replays
  no log (a dataset that was not written to keeps its checkpoint as it is). A dataset whose
  files are still being checked (see damaged store files below) is checkpointed once the check
  ends, which the shutdown waits for. Read replicas
  (`--follow`) finish the read of the leader's log they are applying, then apply no other and
  copy no new base, so nothing writes into their folders once the server has stopped.
- **Damaged store files**: a store whose checkpoint is larger than 1 GiB opens without reading
  its files and checks them against their checksums in the background. The check pauses while
  the dataset is being written and reads at most about half as fast as the disk can, so it can
  take a while on a large store (on a billion triples, tens of minutes). `/$/ready`, the dataset
  description and `/$/stats` (`fileCheck`, `damagedFile`) show the check. If a file is damaged,
  the dataset still answers queries, but updates and uploads answer 503 and name the file.
  Restore the dataset from a backup.
- **Compacting the dictionary by itself** (#760): deletes leave terms in a dataset's
  dictionary that no quad uses any more. For a read-write dataset on disk, the server counts
  them at an idle moment (no write for a minute), at first and then again once a delete
  happened and the dictionary grew by 5 % or 5 % of the quads were removed. When at least
  `--auto-compact-share` percent of the terms are dead (25 by default)
  and they take at least `--auto-compact-bytes` (64M by default), it compacts the dataset
  online, as `POST /$/compact/{ds}` does: a `Compact` task in `/$/tasks`, and a line in the
  log. `--auto-compact-window 01:00-05:00` lets it start only inside that window of the day,
  in the server's local time. One compaction runs on the server at a time, and none starts
  while one long write or a bulk load of the dataset runs. It is skipped,
  and logged, when the disk has less free space than 1.2 times the compacted checkpoint
  (the current one less what the dead terms take); it is tried again ten minutes later, as
  after a compaction that gave up (its task then ends with `"success": false` and the
  reason). From the third in a row that gives up, the wait doubles each time, up to a day.
  `--auto-compact false` turns it off.
  A dataset that is written to all the time (#1628) is counted and compacted beside its
  writes once it has had no idle moment for a day since the server started. With a window, half
  of the window without an idle moment is enough; the window limits the compaction, not the
  count, which may run beside the writes at another time. Updates go on meanwhile; only the switch to
  the new data at the end holds them up. The compaction may
  give up while very large updates (thousands of subjects each) follow each other without a
  pause. If it keeps giving up, pause the writes while it runs, or stop the server and
  run `tripletrail store compact`.
  While a dataset is due for a count or a compaction that has not started, `compactionWaits` in
  `/$/stats/{name}` says why: `for`, a `message`, and `until`, when that ends at the latest
  (`null` where not known). `for` is `idle` (an idle moment), `window` (the window to open),
  `disk` (free space), `retry` (the last one gave up or failed), `writer` (a long write or a
  bulk load) or `turn` (another dataset's compaction). It is `null` when nothing is due, and
  when the automatic compaction is off. `/$/stats/{name}` also
  shows the last count (`deadTerms`: `terms`, `dead`, `share`, `bytes`, `counted`) and the
  compactions (`compactions`: `runs`, `gaveUp`, `skipped`, `bytesFreed`). A compaction,
  automatic or asked for, sorts the data within a quarter of the dataset's `maxMemory` or of
  `--memory-limit`, the lower, or of the machine's memory (or cgroup limit) with neither, and
  on disk past it (#888, see [the store](store.md)). Read replicas and
  in-memory datasets are never compacted. In the configuration file the options are
  `auto-compact`, `auto-compact-share`, `auto-compact-bytes` and `auto-compact-window`.
- **Request log**: `--log-requests` (on in the Docker image) writes one JSON line per request
  to standard output: time, method, path, dataset, status, milliseconds and a hash of the query
  text (not the text itself).
- **Metrics**: `/$/metrics` in the Prometheus text format, for a scrape job:
  `tripletrail_requests_total` (by dataset, operation and status),
  `tripletrail_request_duration_seconds` (a histogram per dataset and operation, body included),
  `tripletrail_timeouts_total` (queries and updates stopped by their timeout),
  `tripletrail_budget_trips_total` (by dataset and `budget`: `memory` for a query stopped by
  `--query-memory`, `rows` for one refused past `max-rows`, `partial` for one cut there with
  `partial=true`; #189), `tripletrail_triples`, `tripletrail_graphs`, `tripletrail_mapped_bytes`,
  `tripletrail_spatial_index_ready`, the result cache's hits, misses and bytes,
  `tripletrail_requests_in_flight`, `tripletrail_uptime_seconds`, `process_resident_memory_bytes`
  (Linux) and `tripletrail_build_info`. For each writable on-disk tripletrail store, by dataset:
  `tripletrail_wal_bytes` and `tripletrail_wal_generation` (the write-ahead log being written, as
  far as it is synced; writable stores), `tripletrail_commits_total`,
  `tripletrail_commit_seconds_total` (until durable) and `tripletrail_slow_commits_total` (a
  second or more, each also logged, with where its time went and how many of the eight index
  permutations it rewrote in full, and why), `tripletrail_checkpoints_total`,
  `tripletrail_checkpoint_seconds_total` and `tripletrail_last_checkpoint_seconds`, `tripletrail_runs`
  (sorted runs not merged yet) and `tripletrail_merge_running`, the dictionary's compactions
  (#760): `tripletrail_compactions_total`, `tripletrail_compactions_given_up_total`,
  `tripletrail_compactions_skipped_total` (for want of free disk),
  `tripletrail_compaction_freed_bytes_total`, `tripletrail_compaction_seconds_total`,
  `tripletrail_compaction_last_cutover_seconds` (how long writes waited at the last one) and
  `tripletrail_dead_terms_ratio` (at the last count), and `tripletrail_file_check` (1 on
  the `state` label of the check of its files: `checking`, `verified`, `damaged` or
  `stopped`). The counts start when the server opens the store. For [read
  replicas](#read-replicas): `tripletrail_replica_following` (0 while copying a base or failing),
  `tripletrail_replica_lag_seconds`, `tripletrail_replica_behind_bytes`,
  `tripletrail_replica_applied_total` and `tripletrail_replica_bases_total` on a replica, and on a
  leader `tripletrail_replication_followers` (replicas heard from in the last 10 minutes) and,
  with `--sync-replicas`, `tripletrail_sync_replicas_waiting` (0 while writes answer without
  waiting). It needs no token, like the other `GET`s under `/$/`.
  ```yaml
  scrape_configs:
    - job_name: tripletrail
      metrics_path: /$/metrics
      static_configs: [{ targets: ["tripletrail:7878"] }]
  ```
  A Grafana dashboard for these is in `deploy/grafana/tripletrail.json` (import it under
  Dashboards → New → Import and pick the Prometheus data source): uptime, quads and graphs,
  requests and errors per second by operation and status, query and update latency (p50,
  p95, p99), timeouts, requests running, queued and rejected by the limits file, the result
  cache's hit ratio, mapped and resident memory, the spatial index, commits (and slow ones),
  commit time, the write-ahead log, checkpoints, runs and merges, damaged files, replica lag
  and bytes behind, and a leader's replicas and sync state. A test checks that every metric and
  label it reads is one the server exports.
- **Slow query log**: `--slow-query-ms 2000` writes each query or update that took at least
  that long to standard error, as a JSON line with its full text, dataset, status,
  milliseconds and query hash (the hash of the request log, to match the two). Off by
  default, since query text can hold data. A map (`/{ds}/tiles/…`), OGC API
  (`/{ds}/ogc/…`), REST (`/{ds}/api/…`), GraphQL (`/{ds}/graphql`) or search (`/{ds}/search/…`)
  request that took that long writes a `slow_request` line instead (#885): its `method`,
  `path`, `params` (the query string's parameters; one given more than once has a list),
  `dataset`, `status`, `ms`, and `steps`, where its time went, in the order the steps ended:
  - `query`: each query the request ran inside, with its `ms` and `query_hash`. Its text only
    with `--slow-query-texts` (`TRIPLETRAIL_SLOW_QUERY_TEXTS`), since the queries hold the
    request's filters. Past 50 steps, the further queries are one `query` step with `n`.
  - `count facets` and `measure` (`/tiles/facets/…`), `facet index` (facets read from a
    collection's facet index), `facet index build` (an index the request had to make or
    bring up to date), `draw from index` (a tile drawn and encoded from the index) and
    `encode` (a tile layer drawn from a query's rows). A step that ran more than once has its
    times summed and `n`. A step's time includes the queries it ran, listed before it.

  ```json
  {"time":"2026-12-04T20:59:35.364Z","event":"slow_request","dataset":"ds","method":"GET","path":"/ds/tiles/facets/Station","params":{"q":"brussels"},"status":200,"ms":4.16,"steps":[{"step":"query","ms":1.32,"query_hash":"aed8518b2311ff07"},{"step":"query","ms":1.66,"query_hash":"f1733c103edc1c9f"},{"step":"count facets","ms":3.66}]}
  ```
- **Audit log** (TripleTrail Enterprise, #207): `--audit-log FILE` (`TRIPLETRAIL_AUDIT_LOG`)
  needs a licence that covers `audit` to start a new log (a missing or empty file, or one that
  holds only a line cut off); a log that is already running goes on without one (enterprise
  #228, see [TripleTrail Enterprise](enterprise.md#audit-log)). It
  appends a JSON line for each request that changes something and for each refused attempt
  at one: SPARQL updates, Graph Store Protocol and RDF4J writes, loads, and every change under
  `/$/` (datasets, backups, access policies and keys, shapes, workspaces, sign-out).
  Queries and other reads of a dataset are logged only with `--audit-reads`
  (`TRIPLETRAIL_AUDIT_READS`), as `query` and `read` events (a read refused before its kind is
  known is a `read` too). A line has `seq`, `time`, `event` (`update`,
  `upload`, `admin`, or `change` for a change refused before its kind is known; `start` when
  the server starts, with `licence`: the `id`, `kid`, `customer`, `expires` and `standing` of
  the licence the server runs under, or `null`; older logs have none), `method`, `path` (without the query string, which can hold an
  update's text; `graph` is kept), `dataset`, `status`, `outcome` (`done`, `refused` for
  401, 403 and 429, `failed`), `agent`, `groups` and `auth` (`apiKey`, `password`,
  `trustedHeaders`, `oidc`, `session`, `anonymous`; no `auth` and a null agent when the
  caller was not identified), `client` (the address, behind a trusted proxy the forwarded
  one), `app` (the client program as its `X-TripleTrail-Client` header names it, such as
  `tools` from the tools app: a hint, not proof; left out without one), `bytes` (the request body), `textHash` (of an update's text, as in the request
  log: the text itself is not kept), `ms`, and `hash`. A write that changed quads has
  `graphs`, what it did to each graph (`{"graph": IRI or null for the default graph,
  "added": N, "removed": N}`, net: a quad removed and inserted again is neither; at most 100,
  `moreGraphs` counts the rest) and the totals `added` and `removed`. They count the
  request's own writes on the tripletrail store: SPARQL updates and Graph Store Protocol
  writes of up to 100,000 quads, or 1,000,000 for a `PUT` that replaces a graph holding quads.
  A bulk load (a larger upload, a dataset made `from` a
  file or a backup) and a write to another store are not counted: the line has
  `"uncounted": true` instead. A line with neither wrote no quads (an update that changed
  nothing; an admin call that holds no data, or removes a whole dataset, which its `path`
  says). A change of access under `/$/access` has `change`: which key, policy, row rule or
  version, and what it gives (see [TripleTrail Enterprise](enterprise.md#audit-log)).

  `hash` is the SHA-256 (hex) of the previous line's `hash` (64 zeros before the first), a
  newline, and the line without `hash` as canonical JSON (keys sorted, no spaces), so a line
  that is removed, changed or moved breaks the chain. `tripletrail audit verify FILE` checks it:
  it prints each problem by line number and exits 1, or prints the number of lines, the
  starts and the last hash and exits 0 (3 when entries are missing that could not be written,
  see below). Kept elsewhere from time to time, the last hash also
  shows lines cut from the end. `tripletrail audit report FILE` sums the log up by agent and
  then dataset: the changes done, refused and failed, the reads, the quads added and removed
  per graph, the bulk loads not counted, how the agent signed in (`auth`) and from which
  addresses, first and last time seen; agents without one are `anonymous`, admin calls
  without a dataset `-`. `--since` and `--until` (times in UTC as the log writes them, such
  as `2026-11-15T10:00:00Z`, or prefixes such as `2026-11-15`; another offset is refused;
  `until` is exclusive), `--agent` and `--dataset` narrow it, `--json` prints it as JSON. A
  change whose line named only its first 100 graphs is counted in `partialGraphs`: the
  per-graph sums leave out the rest, the totals do not. It checks the chain first: when it is
  not whole, the report says so and the command exits 1. A line is written and
  flushed before the answer is sent. A
  restart goes on with the chain; a last line cut off by a crash is ended, and the `start`
  that follows has `"cutBefore": true`, which `verify` accepts. Rotate the file by moving it
  away while the server is stopped (a new file starts a new chain), or keep it and ship it
  with a log collector. `--audit-syslog udp://HOST[:PORT]` or `tcp://HOST[:PORT]`
  (`TRIPLETRAIL_AUDIT_SYSLOG`, port 514 by default) also sends each line, as it is written, to a
  syslog collector or SIEM: one RFC 5424 message per line (facility 13, log audit; severity
  notice, or warning for `refused` and `failed`; APP-NAME `tripletrail`, MSGID the `event`, the
  line's JSON as the message; over TCP framed by octet counting, RFC 6587). Over UDP a line
  too long for a datagram (over 65,000 bytes, such as an update that touched a hundred graphs
  with long names) goes cut: its fields without `graphs`, long strings shortened, and
  `"cut": true`; its `seq` and `hash` find it in the file. Over TCP the connection is checked
  before each line, so a line sent while a collector closes it can still be lost uncounted,
  but not the first line after it went. Lines are sent
  from a queue of 10,000 by a thread of their own, so a slow collector never holds a request
  up; when the queue is full or the collector cannot be reached, lines are dropped (for a
  second after a failure, then it is tried again) and counted in
  `tripletrail_audit_syslog_dropped_total` on `/$/metrics`; the file has them. The log
  is written whatever the licence says: a lapsed licence never
  leaves a gap.

  While the file cannot be written (its disk is full, say), changes go on by default and their
  entries are lost. Each one is a line on stderr (`AUDIT LOG NOT WRITTEN`) and counts in
  `tripletrail_audit_log_failures_total` on `/$/metrics`, `tripletrail_audit_log_writable` is 0
  until a line can be written again, and `GET /$/server` has
  `"auditLog": {"required": false, "writable": false, "lost": 29}`. The next line that can be
  written has `lost`, how many entries are missing before it, and `lostSince`, the time of the
  first; both are under its `hash`. `audit verify` then prints
  `line 12: 29 entries are missing before it, between … and …` and exits 3, and `audit report`
  warns. Entries lost just before the server stops, with no line written after them, are on
  stderr only.

  With `--audit-required` (`TRIPLETRAIL_AUDIT_REQUIRED`) the server refuses changes with a 503
  instead, while the log cannot be written; reads go on. It keeps 1 MiB of the log's disk in a
  file beside it (`FILE.reserve`) and gives that up when the disk is full, so that the changes
  already let through still get their lines. Changes go on by themselves once there is room
  for the reserve again (looked for at most once a second); when entries were
  lost meanwhile (the reserve was used up), a `resume` line comes first and has `lost`. The server does not
  start when it cannot make the reserve.
- **Traces**: `--otlp-endpoint http://collector:4318` (or the standard
  `OTEL_EXPORTER_OTLP_ENDPOINT`) sends an OpenTelemetry trace of each request to an OTLP
  collector, over HTTP with JSON: the base URL gets `/v1/traces`, a URL that ends in it is
  used as it is. The OpenTelemetry Collector, Jaeger, Grafana Tempo and the vendors' agents
  take it on port 4318. Each request is a SERVER span named after its method and route
  (`GET /{dataset}/query`, `POST /$/datasets`), with `http.request.method`, `url.path`,
  `http.route`, `http.response.status_code`, `db.namespace` (the dataset),
  `db.operation.name` (`query`, `update`, `read`, `upload`) and `tripletrail.query_hash` (the
  hash of the request log; never the query text). Its child spans are the steps:
  `sparql.prepare` (parsing and planning, and for a result cached by `--result-cache-mb` the
  lookup), `sparql.evaluate` (the rows evaluated before the answer starts), `sparql.update`,
  and `http.send` (the answer sent; a streamed result evaluates its later rows while it is
  sent, so they count here). A step that fails has status ERROR with its message; the
  request's span has it only for a 5xx, as OpenTelemetry's HTTP conventions say. A request
  with a W3C `traceparent` joins the caller's trace and follows its sampled flag; others are
  traced at `--otlp-sample` (`TRIPLETRAIL_OTLP_SAMPLE`, 1 by default: all). `--otlp-headers`
  (`OTEL_EXPORTER_OTLP_HEADERS`, `key=value,…`) are sent with each export (a hosted
  collector's API key), and `--otlp-service-name` (`OTEL_SERVICE_NAME`, `tripletrail`) names
  the service. Spans go in batches of up to 512 from a thread of their own, at least every 2
  seconds; up to 4,096 wait, and more are dropped rather than slow the requests down. A
  collector that cannot be reached is logged once. At shutdown the queue is sent first (5
  seconds at most). Without an endpoint, nothing is traced and a request pays one check. The
  spans are written by TripleTrail itself (no OpenTelemetry SDK); build without the `otel`
  feature to leave them out.
- **Timeouts**: `--timeout` seconds for every query and update; `?timeout=` on a request
  can ask for less, never for more. The time a query's answer takes to send counts too, for a
  `CONSTRUCT` as for a `SELECT`: an answer cut by the timeout ends without the last chunk of its
  body, which HTTP clients report as an error. Take a whole graph with `GET /{dataset}/data`,
  which has no timeout.
- **Query memory**: `--query-memory` (`TRIPLETRAIL_QUERY_MEMORY`, e.g. `256M`) bounds the
  memory of one query's intermediate rows, also those of the sub-selects in a built-in
  service. Joins on term ids that would pass it are
  evaluated row by row instead: slower, but in little memory and cancelled at the timeout.
  A side of a spatial join on term ids is the exception: it is joined in parts of its
  features instead (#340), as row by row it would run far past the timeout. Such a join
  holds the rows and boxes of the side estimated smaller, which must fit in half of the
  limit, reads the other side in parts of a quarter of it, sweeps each part against the
  first, and keeps the pairs' rows: when the three would pass the limit, the query fails
  with 503 like a hash join (#811), as soon as it has found the first pairs too many (#1688).
  Beyond the limit it holds, while it reads a part, the values of the part's key (8 bytes
  each), the geometries of the candidates it tests, parsed (#811), and the pairs of the part
  being joined (16 bytes each).
  A side may hold a sub-select among its triples (`{ SELECT DISTINCT ?x { … } }`): it is
  evaluated on its own, and its rows join as term ids. A side of another shape (a `UNION`, an
  `OPTIONAL`), or a sub-select far smaller than the other side, gives the join's pairs as a
  `VALUES` block. When that block, counted four times, would pass the limit, the join is made
  on term ids where that is possible, else the query fails with 503 (#1688).
  A test against a constant geometry (`geof:sfIntersects(?w, "POLYGON(…)")`) puts its index
  candidates in the query as a `VALUES` block of their literals. When that block, about four
  times its literals' text on its way to the evaluator, would pass the limit (#1551), the
  candidates join as a table of their term ids instead, 8 bytes each (#1556). Only when the
  store gives no ids, or the ids alone pass half the limit, is the test left to the `FILTER`,
  which tests the rows one by one. The answer is the same either way.
  Measured on a European rail network at `64M`, 8 concurrent map queries over a large box
  (48k candidate geometries each) took 1.8 GB above the server's idle memory before #1551,
  and 185 MB now. A single such query takes 1.9 s instead of 3.0 s without a limit.
  A hash join of the evaluator whose held rows would pass it fails the query with 503
  ("needs more memory than its limit"), and so do the rows `ORDER BY` sorts, the rows
  `DISTINCT` has seen, the groups of `GROUP BY` in the evaluator and the nodes a property
  path (`+`, `*`) reaches. A `GROUP BY` answered from the id tables (such as a plain
  `COUNT(*)` per key) whose groups would pass it goes to the evaluator, which fails it the
  same way. The values an aggregate keeps count too: the text of `GROUP_CONCAT` and the
  values a `DISTINCT` aggregate (`COUNT(DISTINCT …)`) has seen, and a count of a
  property path (`COUNT(*) { ?a :p+ ?b }`) whose edges would pass the limit goes to the
  evaluator. So do the values and geometries that TripleTrail's own aggregates keep, such as
  `tt:median`, `tt:mode` (each different value once) or `st:ST_UnionAgg`; a box
  (`st:ST_Extent`, `geof:aggBoundingBox`) keeps no geometry.
  Answers that are made whole before they are sent count what they hold as well, on their
  own: the rows of a GeoParquet file, and the triples of a `CONSTRUCT` as RDF/JSON. The other
  formats go out row by row. In a SHACL validation the triples that rules make and the
  solutions of SPARQL constraints count together, and an inference counts the triples of its
  rules. The report of a validation counts on its own, as the text that is sent: one that does
  not fit fails with 503, and is never cut short. With JSON, `limit=` lists fewer results and
  still counts them all. An `ORDER BY` under a `LIMIT`
  holds only about twice the rows the `LIMIT` and `OFFSET` read (#874). These parts of the
  evaluator count as one total per query (#874): a `DISTINCT` under an `ORDER BY` holds its
  rows in both and fails where either alone would fit, and an operator's rows stop counting
  once it is done with them. What a built-in service (`pgr`, `path`, `window`, `st`) holds
  counts in the same total: the rows it collects from its sub-selects, what its function works
  with, and the rows of its answer until the query has read them. The calls of one query share
  the limit that way (without the option, the functions of `pgr` stop at 1 GB). A join on ids
  has the limit to itself. Texts of 1 KiB or more that a query computes in a `BIND` or
  `SELECT` expression count in the query's total,
  each different text once, until the query ends. One value (a string, an IRI or a geometry's
  text) may take a quarter of the limit, at least 16 MiB and at most 256 MiB, and 256 MiB
  without a limit: a query that computes a longer one fails with 400 ("computes a value longer
  than the limit"), also when a `COALESCE` would replace it. One call of a
  geometry function or aggregate (`geof:`, `st:`) may hold what is left of the limit, and at most 1 GiB: a
  call that needs more, such as the union of thousands of polygons that all overlap, fails the
  query with 503, and every call stops at the query's timeout. Without the option,
  id joins take up to 1 GB and the evaluator has no limit, as
  before. On a shared server with many concurrent queries, a lower value caps what each
  query takes before its timeout. Raise it for ETL queries with
  large joins. Measured on a 6-way cross join on 20 triples: 1.1 GB peak by default, 300 MB
  at `256M`, 103 MB at `64M` (77 MB at start). On four subqueries joined on a key with 7
  values over 1,000 subjects (#476): 2.4 GB at the timeout by default, and a 503 after
  0.26 s at 245 MB with `256M`. The limit counts the rows' allocations, so actual memory is
  close to it.
  A query may take more than the limit for a moment before it is refused: leave the server some
  hundreds of MB to spare.
  A dataset's `queryMemory` limit (below) applies to its queries only, to both kinds of
  join, and a SPARQL query may ask for less with `query-memory=` (e.g. `16MB`) in its URL or
  form body, never for more; `query-memory=0` (or any size under one byte) answers 400. Each
  query keeps the lower of the server's and its own limit. On 200 subjects, a three-way id
  join with a filter took 412 MB without a limit and 104 MB at `64MiB`, 4 times slower.
  The queries the server runs itself for a request hold the dataset's `queryMemory` too:
  those of the map (tiles, facets, `/tiles/features`), the OGC API, REST and search (#771).
  A map or OGC API request has a limit for all of its queries together: `queryMemory`, else
  `--query-memory`, else 1 GiB, or a quarter of the dataset's `maxMemory` when that is less.
  Each of its queries gets half of it, for its id joins and its evaluator, shared by the
  queries the request runs at once (up to 4 collections of a tile, up to 5 facets of a
  collection). Before, each of them had the whole limit: a tile of 31 collections with a
  text filter read on 4 threads, id joins and evaluator apart, could hold eight times
  `--query-memory`. Past its share a query fails, and the request answers `503`, except for
  the facets of several collections (#994): a collection whose share was too small is counted
  again alone, with the request's whole limit, once the others are done, and one that is still
  too large (or runs past the request's timeout then) is marked rather than failing the rest
  (see `uncounted` under the facets of several collections). The facet
  indexes of the map, kept for every request, are made under `--query-memory` alone.
- **Lookup joins**: `--lookup-joins` (`TRIPLETRAIL_LOOKUP_JOINS`, on by default; `--lookup-joins
  false` turns it off, and `true`/`false`, `1`/`0`, `yes`/`no` and `on`/`off` are accepted; an
  empty variable counts as not set, and the other commands such as `infer` and `lift` read the
  variable too) is a safety net for plans that join on no key, or on a key with few
  distinct values, while the other side could be looked up: when one side of such a join is a
  basic graph pattern and the rows of the other side bind one of its variables that is not a
  key (typically an IRI made by `BIND`, which the planner cannot use as a key since it may be
  unbound), the pattern is
  evaluated once per row with that row's values instead of building a product. Rows that
  bind none of these variables are joined as before. Answers are the same; row order may
  differ. On the synthetic rail KG reproductions, an `OPTIONAL` on a `BIND`-made IRI (#484) took
  20.5 s and now takes 8 ms, and a join on a `BIND`-made IRI and a weak literal key (#486)
  took 23.5 s and now takes 92 ms.
- **Row budget**: `--max-rows N` caps how many rows (solutions, or triples of a
  `CONSTRUCT`/`DESCRIBE`) one query answers. A larger result is refused with 413 before any
  row is sent; `partial=true` on the request answers the first N rows instead, with an
  `X-Result-Incomplete: max-rows=N` header. A request can ask for fewer with `max-rows=`,
  never for more. With a budget the rows are read before the answer starts (to know whether
  there are more), so keep it to what a client can take in one response; without one, rows
  stream as before.
- **Body limits**: `--max-body` bytes (16 MiB by default) for a query, update or form body,
  and `--max-upload` bytes for a Graph Store upload (no limit by default); larger bodies get
  413. An upload is parsed in full before the graph changes, so a body with an error leaves
  the data as it was.
- **Size of a query**: a query, or one operation of an update, may have 10,000 patterns and
  expressions; a larger one gets 400. The values of `VALUES`, constants in an `IN` list, the
  triples of `INSERT DATA` and `DELETE DATA`, and the templates of `INSERT` and `DELETE` don't
  count, so use `VALUES` or `IN` instead of many `UNION` or `||`. The operations of one update
  may have 500,000 together, for example 80,000 times a small `DELETE … INSERT … WHERE`
  (#2441). Brackets may nest 1,000 deep.
- **Gzipped bodies**: any request may send its body gzipped, with `Content-Encoding: gzip`, as
  Fuseki takes it (#2080). The limits above hold for what it unpacks to. Without
  `--max-upload`, a gzipped upload may unpack to 256 MiB, or to 100 times its own size if that is
  more. Another `Content-Encoding` (`deflate`, `br`, `zstd`) answers 415.
- **Per-dataset limits**: `--limits FILE` (`TRIPLETRAIL_LIMITS`) sets limits per dataset, so
  one busy dataset cannot take the whole server. The JSON file has a `default` entry and one
  per dataset name under `datasets`; a dataset's entry overrides `default`, and what neither
  sets comes from `--timeout`, `--max-rows` and `--max-upload`. The file is read again when it
  changes (an invalid file keeps the previous limits and logs why).
  ```json
  {
    "default": { "maxConcurrent": 3, "maxQueued": 4, "queueTimeout": 10 },
    "datasets": {
      "network": { "maxConcurrent": 2, "timeout": 30, "maxTimeout": 600, "maxRows": 100000 },
      "rinf": { "maxUpload": 1073741824 }
    }
  }
  ```
  - `maxConcurrent`: requests the dataset answers at once (queries, updates, Graph Store,
    RDF4J and Linked Data requests alike). Keep it below `--threads` so the other datasets
    always find a free worker.
  - `maxQueued` (0 by default) and `queueTimeout` (10 s): a request over `maxConcurrent` waits
    for a turn while fewer than `maxQueued` others wait, for at most `queueTimeout` seconds. A
    waiting request holds a worker thread. Otherwise the answer is `429 Too Many Requests`
    with `Retry-After: 1`.
  - `timeout`: the timeout of a request that asks for none; `maxTimeout`: the most a request
    may ask for with `?timeout=` (the dataset's `timeout` when not set). Setting either
    replaces `--timeout` for the dataset.
  - `maxRows` and `maxUpload`: as `--max-rows` and `--max-upload`, for this dataset; `maxUpload` also takes a size such as `"64MiB"`.
  - `queryMemory`: the memory one query of this dataset may hold in its joins, as a size such
    as `"256MiB"` (see **Query memory** above). A request's `query-memory=` may ask for less.
    A map or OGC API request's queries hold it together (#771).
  - `maxDisk` and `maxMemory`: quotas, in bytes or as a size such as `"10GB"` or `"512MiB"`
    (KB, MB, GB and TB are powers of 1000; KiB, MiB, GiB and TiB of 1024). `maxDisk` is the
    size of the dataset's directory (on-disk datasets); `maxMemory` is the heap held by its
    dictionary, quad index, parsed geometries, spatial and full-text indexes (with their
    views for callers who see some graphs only), range indexes, result cache and cached
    routing networks (TripleTrail's store only; memory-mapped checkpoint files are not
    counted). The sizes are estimates, and an index is counted once it is built: the first
    geometry a query reads also allocates a 6 MB table of parsed geometries.

    A read can take a dataset over its memory quota: the first `tt:search`, spatial query
    or numeric range FILTER builds an index that stays. The next write that finds the
    dataset over its memory quota first drops the map's caches of it (#583), which the map
    makes again on request, in this order until it is under: the kept tiles, facet counts
    and labels, the kept text searches of the map (#935), the kept feature lists, the facet
    indexes of callers who see some graphs or rows, then the facet index of the full view. The facet indexes never hold more than a
    quarter of `maxMemory` (#796): a collection whose index would pass it is counted and drawn
    with queries. Then go the readers' caches (#1445): the GraphQL schemas, the REST API's
    collections, the Search page's class counts and the shapes history read so far, made
    again on the next request. Only
    then go the indexes and caches
    queries built (#18), largest first: the full-text, spatial, vector and range indexes
    and the result cache, with their views for callers who see some graphs. The next query
    or map request that needs one builds it again, slower that once. The OGC API's
    collections stay. The data, its
    dictionary, the parsed geometries and the routing networks (which have a budget of
    their own) stay. Each time, the log says what was dropped, and `quotaEvictions` in
    `/$/stats/{name}` and `tripletrail_dataset_quota_evictions_total` in `/$/metrics`
    count it. On 470,000 triples with 150,000 geometries, labels and numbers, the store
    took 57 MB and the full-text, spatial (with its parsed geometries) and range indexes
    another 28, 31 and 19 MB: about twice the data with all three, so size `maxMemory`
    for the data plus the indexes your queries use, or they will be built again and again.
    `memory` in `/$/stats/{name}` shows the parts. When the data alone is over the quota,
    writes stay refused until data is removed or the quota is raised. While a dataset is at
    or over a quota, writes that may add data
    (uploads, `PUT`, updates with `INSERT` or `CREATE`, RDF4J `ADD` and commits)
    are answered with `507 Insufficient Storage`. Reads, Graph Store `DELETE`, and updates
    that only remove data (`DELETE DATA`, `DELETE WHERE`, `DELETE` without `INSERT`, `CLEAR`,
    `DROP`) still work, so the dataset can be brought back under. A write is checked before
    it starts: the one that crosses a quota completes. The terms of removed data stay in the
    dictionary, so deleting data frees less memory than it held. A full disk under the server
    is a `507` too: nothing of the write is kept.

  A limit isolates worker threads, not cores: to keep other datasets fast during a flood,
  the `maxConcurrent` of the heavy datasets together should stay below the server's cores.
  On a 4-core machine, a flood on a dataset with `maxConcurrent: 1` left the p95 of light
  queries on another within about 20% of idle; with `maxConcurrent: 2` it doubled.

  The limits can be read and changed over the admin API (admin token or `tripletrail:admin`;
  reading also allows `tripletrail:monitor`). Changes are written to the file and apply at once:

  - `GET /$/limits`: the file. `PUT /$/limits` replaces it with the JSON body.
  - `GET /$/limits/{name}`: the dataset's entry as written (`written`) and as applied
    (`applied`), and whether there is a file to write it to (`editable`, false without
    `--limits`). `PUT /$/limits/{name}` sets its entry; `DELETE /$/limits/{name}` removes it.

  An invalid file or entry is refused with 400 and changes nothing. Without `--limits`,
  the others answer 409.

  The dialog of a dataset on the web UI's Datasets page has a **Limits** section that reads
  and sets the dataset's entry through these (#18): each field the entry's value, the applied
  value greyed when it has none, and the dataset's memory and disk use next to its quotas.
  **Save limits** puts the entry (a refused value is shown and changes nothing), **Use the
  defaults** deletes it. Without `--limits` it says how to get one.

  `/$/stats/{name}` shows each dataset's limits as applied (`limits`), its `running` and
  `queued` requests, the totals `queuedTotal`, `rejectedBusy` and `rejectedQuota`, and its
  `memoryBytes` and `sizeOnDisk`. `memory` splits `memoryBytes` by part: `dictionary`,
  `quads`, `geometries`, `spatialIndex`, `textIndex`, `vectorIndexes` (the copies of
  vectors that `tt:nearest` keeps), `rangeIndexes`, `resultCache`,
  `routingNetworks`, `unionCopies`, `stringRanks` (the order of the IRIs and strings that
  `MIN`, `MAX` and `ORDER BY` read) and `mapCaches` (the map's and the OGC API's collections,
  tiles, facet counts and labels of the dataset, #392, and its facet index: each feature's
  facet values, box and drawn geometry, with the grid that finds them in a window, #573,
  #598), and `readerCaches` (what the REST API, GraphQL and Search keep of the dataset: the
  collections its shapes give each reader and caller, the GraphQL schemas made of them, the
  Search page's class counts and the shapes history read so far, #1445). The facet indexes of at most 8 limited views (callers under row policies or graph
  grants, each with a copy of its own) are kept per dataset, the one used least recently
  going first (#583); the full view's is not counted. A memory quota counts all of them; over
  it, the map's caches are dropped first, then the readers' caches, then the indexes and caches the engine can build
  again (above). `/$/metrics` has `tripletrail_dataset_requests_running`,
  `tripletrail_dataset_requests_queued`, `tripletrail_dataset_requests_rejected_total`,
  `tripletrail_dataset_writes_rejected_quota_total`, and `tripletrail_dataset_memory_bytes` with
  the same parts as a `part` label.

  The same file limits callers across all datasets under `callers`:
  ```json
  {
    "callers": {
      "default": { "maxConcurrent": 16, "requestsPerMinute": 1200 },
      "anonymous": { "maxConcurrent": 12, "requestsPerMinute": 600, "burst": 100 },
      "agents": { "https://example.org/people/etl": { "maxConcurrent": 8 } },
      "groups": { "partners": { "requestsPerMinute": 1200 } }
    }
  }
  ```
  - `maxConcurrent`: requests at once; one more gets 429 at once (no queue).
  - `requestsPerMinute` and `burst`: a token bucket that holds `burst` requests (a tenth of the
    rate by default) and refills at the rate. An empty bucket gives 429 with `Retry-After` set
    to the seconds until the next token.
  - `agents` entries apply to one agent IRI (from [Authentication](#authentication)), `groups`
    entries to all members of the group together, `anonymous` to each client address
    without an identity (without `--auth-config`, every caller), and `default` to each
    caller that no `agents` or `anonymous` entry names. A request must pass its own entry and
    those of each of its groups. Behind a reverse proxy listed in the auth configuration's
    `trustedProxies`, an anonymous caller's address is the last `X-Forwarded-For` address;
    behind any other proxy, anonymous callers share the proxy's address.
  - Every request counts, those of the web UI's pages for data included, but not the files of
    the web UIs (`GET` of `/$/ui/…` and `/~/…`: pages, scripts, styles, `config.json`; #1805),
    nor `/$/ping`, `/$/ready` and `/$/role/{name}`. A browser sends the requests of a page
    together: opening the Map or the Search page makes 15 to 25, map tiles and facets, so a
    lower `burst` or `maxConcurrent` than in the example leaves gaps in them. Lower ones fit a
    server whose anonymous callers use the API only. `/$/metrics` counts the refusals as
    `tripletrail_caller_requests_rejected_total` by `reason` (`rate` or `concurrency`).

### Memory allocator

The `tripletrail` binary (and the Docker image) uses [mimalloc](https://github.com/microsoft/mimalloc)
rather than the system's allocator (#934). An `INSERT … WHERE` evaluates its `WHERE` on one thread
and writes the triples on another, and glibc's allocator slows down when one thread frees what
another allocated: an update writing 7.4M triples took 46 s with it and takes 12 s with mimalloc.
SHACL rules (`tripletrail infer`) on a 12.5M-quad railway knowledge graph run about 13 % faster too. Peak memory is the same for
updates and loads; `infer` peaks about 10 % higher. A build without the default `mimalloc` feature
(`cargo build -p tripletrail-server --no-default-features --features …`) keeps the system allocator.

### HTTPS

`--tls-cert` (the certificate chain, PEM) and `--tls-key` (its private key: PKCS#8, PKCS#1
or SEC1 PEM) make the server speak HTTPS on its `--bind` address; `TRIPLETRAIL_TLS_CERT` and
`TRIPLETRAIL_TLS_KEY` do the same. With them:

- Plain HTTP on that address gets no answer. TLS 1.2 and 1.3 are offered, with ALPN
  `http/1.1`.
- The server's own URLs (service descriptions, VoID, linked-data pages) are `https`.
- Caller limits, failed-key counting and `trustedProxies` see the client's own address.
- A renewed certificate is taken without a restart: the files are looked at, at most once a
  second, when a connection arrives, and are read again when either changed, or at once on
  `SIGHUP`. Connections already open keep the old certificate. While the new files are
  invalid (a key written before its certificate, say), the old certificate stays in use and
  the log says why.

```sh
tripletrail serve --location /data --dataset kg \
  --tls-cert /etc/letsencrypt/live/kg.example.org/fullchain.pem \
  --tls-key /etc/letsencrypt/live/kg.example.org/privkey.pem
```

`tripletrail health` (the Docker image's `HEALTHCHECK`) uses HTTPS when `TRIPLETRAIL_TLS_CERT` is
set, or for an `https://` `--url`. It does not verify the certificate, because it only asks
whether the server is ready. Kubernetes `httpGet` probes need `scheme: HTTPS`.

Behind a reverse proxy or an Ingress that ends TLS itself, leave these out. A build without
the default `tls` feature has no TLS support.

### Under a path (`--base-path`)

Behind a reverse proxy that serves the server under a path of another site, such as `/tt/`,
`--base-path /tt` (`TRIPLETRAIL_BASE_PATH`) tells the server the path (#588). The proxy takes
the path off before it passes a request on (nginx: `location /tt/ { proxy_pass
http://127.0.0.1:7878/; }`), so the server's routes stay the same. The server puts the path in
front of:

- the root paths in the attributes of its HTML pages (`href`, `src`, `action`, `data-…`): the
  describe pages, the web UI and the tools app;
- a `Location` header that starts at the root, and the root paths a `Link` header names;
- the URLs in its answers: the OGC API's and the tiles' links and style, the REST API's and
  search's links, the service description's and VoID's endpoints, RDF4J's repository and
  transaction URLs.

Each HTML page loads `/$/ui/base.js` first (with the path), which puts the path in front of
the root paths the web UI's scripts ask for: `fetch`, `XMLHttpRequest`, `EventSource`, the
address bar, `window.open`, and the `href`, `src` and `action` of the elements they add, but
not in front of `/cdn-cgi/`, which a CDN such as Cloudflare answers at the root of the site. IRIs
keep to the server's own URL: a base IRI for relative IRIs and Linked Data's `--base-iri` are
not changed. The path is letters, digits and `-_.~`, in segments; `/tt`, `tt` and `/tt/` are
the same. Without the option, nothing changes.

### Outbound proxy

The server's own outbound calls connect directly unless `--outbound-proxy` is set (#141).
Without it, `HTTPS_PROXY` and the other proxy variables are ignored. With it, every one of
these calls goes through the proxy, and `--outbound-ca` changes the roots they trust:

- single sign-on: the OIDC discovery documents, the signing keys (JWKS) and the token
  endpoint,
- OTLP traces (`--otlp-endpoint`),
- replication from a leader (`--follow`),
- shapes from git, and shape reviews on a forge.

`SERVICE` calls to remote SPARQL endpoints (`--service-allow`) are not covered: they still
connect directly.

| Option (environment variable) | Means |
|---|---|
| `--outbound-proxy env\|URL` (`TRIPLETRAIL_OUTBOUND_PROXY`) | `env` reads the proxy URL from `HTTPS_PROXY`, then `ALL_PROXY`, then `HTTP_PROXY`, in upper and then lower case. Otherwise give the URL: `http://proxy.corp:8080`, `https://` for TLS to the proxy, or `http://user:pass@proxy:8080`, with the user name and password %-escaped. A URL without a scheme is `http://`. `off` is the same as leaving it out. |
| `--outbound-no-proxy LIST` (`TRIPLETRAIL_OUTBOUND_NO_PROXY`) | The hosts that go direct, separated by commas. Without it, `env` takes `NO_PROXY` / `no_proxy`. |
| `--outbound-proxy-password PASSWORD` (`TRIPLETRAIL_OUTBOUND_PROXY_PASSWORD`) | The proxy's Basic password, replacing any in the URL. The URL must name the user. |
| `--outbound-proxy-password-file FILE` (`TRIPLETRAIL_OUTBOUND_PROXY_PASSWORD_FILE`) | The same, from the first line of a file. |
| `--outbound-ca FILE\|DIR` (`TRIPLETRAIL_OUTBOUND_CA`) | Also trust these CA certificates for outbound HTTPS (#433): a PEM file (any number of certificates), a DER file (one), or a directory, whose `.pem`, `.crt`, `.cer` and `.der` files are read in name order. May be given more than once; comma-separated in the variable. Works with or without `--outbound-proxy`. |
| `--outbound-ca-system` (`TRIPLETRAIL_OUTBOUND_CA_SYSTEM`) | Also trust the operating system's trust store (on Linux the file or directory `SSL_CERT_FILE` / `SSL_CERT_DIR` name, or the distribution's). |

**How the proxy is used**

- With an `http://` or `https://` proxy, every target, `https://` and `http://`, goes through an
  HTTP `CONNECT` tunnel. TLS to an `https://` target runs inside the tunnel, so it is still
  checked against the target's certificate.
- When the proxy URL has credentials, the `CONNECT` request carries `Proxy-Authorization: Basic`.
- A `socks5h://` proxy is handed the target's host name, and a `socks5://` proxy the address
  the server resolved it to. A user name and password in the URL sign in (RFC 1929), and
  without them no authentication is offered. The default port is 1080.

**Trusted roots.** Outbound HTTPS trusts Mozilla's root certificates (webpki) and nothing else,
whatever the operating system trusts. A TLS-inspecting proxy signs each site again with its
own CA, so calls through it fail with `UnknownIssuer` until that CA is added with
`--outbound-ca`. `--outbound-ca-system` adds the system's store instead or as well. Mozilla's
roots always stay. Each certificate of a file is checked as a root at start: one that webpki
rejects (for example `BadEncoding`), a file without a certificate, or a directory without a
certificate file stops the server, with the setting and the file named. The start-up log
counts the roots by source: `outbound TLS roots: 112 from Mozilla, 1 from /etc/corp/ca.pem (…)`.

**The bypass list.** The list is matched by TripleTrail itself, on the host and port of each
request's URL:

| Entry | Matches |
|---|---|
| `corp.local`, `.corp.local`, `*.corp.local` | that host and all its subdomains |
| `*` | every host |
| `192.168.1.7`, `2001:db8::1` | that address, written as an IP in the URL |
| `10.0.0.0/8`, `fd00::/8` | addresses in that range, written as an IP in the URL |
| any of these with `:port`, IPv6 as `[2001:db8::1]:8443` | only that port |

- `localhost`, its subdomains, 127.0.0.0/8 and `::1` always go direct.
- Host names are not resolved to match a CIDR range.
- A redirect follows the first request's choice.
- An entry that is none of these stops the server at start.

**What the server reports**

- At start, the log says once which proxy is active and what bypasses it, for example `outbound proxy: http://svc:***@proxy.corp:8080 …; bypassed: localhost, 127.0.0.0/8, ::1, .corp.local`.
- The password is never shown: not in the log, not in errors, not in `--help`, where the environment variable's value is hidden.
- A call that fails at the proxy names the proxy (without the password) and the host asked for. Such a call fails when the proxy:
  - cannot be reached,
  - refuses the tunnel, or
  - answers 407 (credentials missing or wrong).
- The error also suggests checking the proxy's address and credentials, or adding the host to `--outbound-no-proxy`.

**Not supported**

- NTLM or Kerberos (Negotiate) proxy authentication, and proxy auto-config (PAC or WPAD). Run a local helper proxy such as `px` or `cntlm`, which does the Windows sign-in, and point `--outbound-proxy` at it.
- SOCKS4, and SOCKS5's GSS-API authentication.

### Kubernetes

The Helm chart in [`deploy/helm/tripletrail`](../deploy/helm/tripletrail/README.md) sets this up:

- datasets on a persistent volume;
- the admin token and auth config from Secrets, and the limits file from a ConfigMap;
- probes, an optional Ingress and a ServiceMonitor;
- `helm test`;
- with `failover.enabled`, a cluster of three members with [automatic
  failover](#the-lease-in-kubernetes) instead of one server (#780).

By hand, the essentials are:

```yaml
containers:
  - name: tripletrail
    image: ghcr.io/matdata-eu/tripletrail:main
    env:
      - { name: TRIPLETRAIL_ATTACH, value: "network_20261107=/data/network_20261107:ro" }
      - { name: TRIPLETRAIL_ALIASES, value: "network=network_20261107" }
      - name: TRIPLETRAIL_ADMIN_TOKEN
        valueFrom: { secretKeyRef: { name: tripletrail, key: admin-token } }
      # Listening on every interface, it starts only when writes need a token too.
      - name: TRIPLETRAIL_UPDATE_TOKEN
        valueFrom: { secretKeyRef: { name: tripletrail, key: update-token } }
    ports: [{ containerPort: 7878 }]
    readinessProbe: { httpGet: { path: /$/ready, port: 7878 }, periodSeconds: 5 }
    livenessProbe: { httpGet: { path: /$/ping, port: 7878 }, periodSeconds: 15 }
    volumeMounts: [{ name: data, mountPath: /data }]
terminationGracePeriodSeconds: 45
```

## Web UI

`/$/ui/` (and `/`, which redirects there) has these pages, each over the full width of the
window. An IRI shown on a page (a feature on the map, a node on Explore, a search result, a
shape, a dataset's endpoint) has a button after it that copies it. **Share** in the top bar
copies a link that opens the same view: the page's own link, which holds what it shows, and on
the Query page MatGUI's tab as `?query=…&tabTitle=…&outputFormat=…` (never its request headers,
which hold the admin token or a "view as"). Opening such a link adds the query as a tab and
then takes it out of the address bar.

The top bar has a tab per page. Tabs that don't fit the window go, last first, into a **More**
menu at the end of the row, whose button carries the current page's name when that page is in
it (#549). At 760 px wide and less the tabs take a row of their own that scrolls sideways.

The query editor, the map and the other libraries of the pages are at
`/$/ui/assets/{version}-{digest}/vendor/…`, which a browser keeps for a year: a new version has new
addresses, so it is asked for at once after an upgrade (#2430).

- **Datasets**: totals, every dataset and alias with its mode and readiness, and per dataset
  its statistics, back up, snapshot, detach, **Add data** and, for an alias, swap and roll
  back. **Write checks** (#1662) sets what happens to a write that breaks the shapes
  ([`onViolation`](#refusing-writes-that-break-the-shapes)), and says how many violations the
  data has before it starts to refuse. **Add data** takes any files (#275): RDF loads through the Graph Store Protocol, with
  progress (an `.xml` file is RDF when it holds `rdf:RDF`); each other file, or one set to
  *Lift with Facade-X*, opens on the **Import** page with its lift drafted, one after the other. **New dataset** (#1480)
  first asks what you want to do, in four tiles: *Start empty*, *Restore a backup*, *Open a
  directory* (a dataset directory already on the server, served read-only or read-write; nothing
  is copied) or *Add an alias*. It then shows only the fields it needs, a sentence that says what
  will happen (for example "Creates an empty, read-write dataset scratch, on disk in
  /srv/tt/scratch, kept after a restart.") and a button named after it (Create dataset, Restore,
  Open, Add alias). What the server cannot offer is greyed out with the reason: *On disk* without
  `--location`, *Restore a backup* while there are no backups (with a link to Tasks & backups),
  or, on a server with no backup directory (neither `--location` nor `--backup-dir`), with how to
  start it to make backups (#1501; the dialog then does not ask `/$/backups-list`),
  *Add an alias* while there is no dataset. Picking a backup suggests the name
  `<dataset>_restored`. The dialog sends the same `POST /$/datasets` parameters as before.
- **Query**: [MatGUI](https://github.com/Matdata-eu/Matgui) on the chosen dataset, with its
  table, map, chart and graph views, and **Explain**, which shows TripleTrail's plan with row counts,
  timings and the spatial and range decisions. MatGUI's own **Explain** tab of the results asks
  `/{ds}/explain` too, as it recognises the server by its `Server` header (its Engine list
  reads "Detect (TripleTrail)"), and draws the plan as a tree of steps with their rows and times.
  An update that succeeds shows "Update done" with the time it took and the server's message, as
  text and not as the HTML that other clients get, as from Fuseki; one that fails shows the
  server's error. Queries can be saved in a dataset, as triples of its default graph
  (see [the guide](guide/03-data.md#keep-queries-in-the-dataset)).
- **Map** (`/$/ui/map/{ds}`): the dataset's features on a map, a layer per collection (see
  [Vector tiles](#vector-tiles); without `{ds}` it opens the dataset shown last, else
  `--default-dataset`, else the first whose map has a collection, and a dataset without one
  links to those that have, #1115), with a layer list, facets to filter each collection with
  their counts, and the features under a click. Each layer's count in the list is the
  `features` of `/{ds}/tiles/facets?collection=…` for all layers at once, under the filters,
  the area and the time shown (#464), with its `unlocated` shown apart under the layer. Its
  Overview (#1214) asks the same request with the map's view as `bbox`, and lists each layer
  shown with its count, its facets' values with their counts and its ranges, each under its own
  filter too (`filtered=true`, #2423); its downloads page
  through `/{ds}/ogc/collections/{id}/items` (`limit=10000`, `bbox`, the filters as CQL2) and
  write one GeoJSON FeatureCollection or CSV in the browser, at most 50,000 features (the CSV's
  `id` is the feature's IRI, the GeoJSON's the id of the OGC API, #1635); a layer
  whose request fails is left out and named (#1282). A feature's describe page opens in a panel
  beside the map (at once when the click hit one feature), and its links to other resources
  open there too. On a narrow screen the panel is a sheet over the lower part of the map. It takes
  the focus, and Escape closes it and gives the focus back. The page's link holds the view, so it can be shared: the position in its
  hash (`#zoom/lat/lon`), the hidden layers as `hide=id,id`, the feature open beside the map as
  `feature=IRI` and the filters as the tiles take them (`{collection}.{key}=value`, `.min`,
  `.max`) in its query. A collection's filter panel
  opens its features in the OGC API (*OGC API*) and copies their GeoJSON link for a GIS
  (*Copy GIS link*), with the filters as CQL2 (`IN`, `>=`, `<=`), and a drawn area as
  `S_INTERSECTS`, `S_WITHIN`, … on `geometry`; outside the area (no geometry meets it), a
  circle, corridor, feature or other layer as the area stays `area=`. *Colour by* draws a collection in a colour
  per value of one of its values facets (its 10 most frequent values under the filters, the
  others grey), or per class of a range of numbers (the shape's `tts:colorClasses`, else five
  of equal width on round numbers, blue to red), with a key that counts the features of each
  class under the filters; the link keeps it as
  `color.{collection}={key}`. A range facet's numbers show with their unit (`qudt:hasUnit`).
  The search box finds the map's features by the words of their labels; a result goes on the
  map (its layer shown) and opens its page beside it.
- **Records** (`/$/ui/records/{ds}?class=…&iri=…`, with `of=…` when the open record is of another
  class than the grid's, #1500; without it the record's class is found from its types): a class's records in a grid over the full
  width, beside a rail of the classes (`/{ds}/search/classes`, in its order; without `class=`
  the page opens on the first with a count) that collapses to icons (kept in
  `localStorage` as `tripletrail-records-rail`); the grid pages, sorts and filters on the server
  (`/{ds}/search/results`, see [The search builder](#the-search-builder)). On a window wider
  than 1,400 px the top bar's dataset picker picks the dataset; on a narrower one the rail has
  its own. Above the grid: the class and its count, **Edit cells**, a **⋯** menu (Download
  CSV through `f=csv`, Import CSV (#1494: three steps, File, Columns and Review, the review a
  `POST /{ds}/api/import?dry=true` run on entering it; rows that need a fix are left out of the
  file sent when skipped, and **Show them in the grid** sets the model's `ids`), Add a column (#1487: a property shape on the class's `shape`,
  written with `…/shapes/edit` `properties` and, for one value per record, a `maxCount` 1
  change, then the classes read again), Open as SPARQL, Fit columns to the page, Fit to content (how the columns start, #1379), the
  columns shown and *Pages instead of scrolling*) and **+ New**; under it a search box (the model's `q`) and filters as chips
  (#1261), each a `where` condition on any key of the class, its label, geometry and object keys
  and keys past the columns included (#1486): `eq`, `ne`, `gt`, `ge`, `lt`, `le`, `between`
  (numbers), `true`, `false` (booleans), `on`, `from`, `until`, `before`, `after` (dates), `contains`, `is`,
  `starts` (text; references take `contains`), and `exists`, `missing` (every kind, the only
  ones for geometry and object keys). The link keeps them as `q=` and one `f=key op value` per
  chip; a chip that does not fit its key is dropped. The grid loads `limit=100` blocks (`offset`) as
  it scrolls, up to 20,000 records, with a footer of what is loaded (#1263); with *Pages
  instead of scrolling* (kept in `localStorage` as `tripletrail-records-paging`) it pages,
  25 to 500 a page. The grid reads values as text (#1262): the
  first column, headed by the class's name, gives a record without a label by its IRI's
  local name (monospace, the IRI as tooltip); references show as chips with the linked
  record's label, booleans as *Yes* or *No*, and numbers right-aligned with their `unit`; the
  drawer's form does the same, and the CSV keeps the raw values. A record opens in a
  drawer over the grid's right side (#1260), a dialog labelled by its name, which leaves the
  grid's columns as they are: ↑/↓ to the previous and next record of the grid as filtered and
  sorted (loading the next block or page when needed), its name, class and IRI, **Edit**, **Map** and **Open in** (Describe,
  Explore, Open as SPARQL), and the tabs **Details** (a small map of its WKT geometries and the
  form from `/{ds}/describe?format=view&reader=forms`), **Linked from** (that view's `incoming`)
  and **Triples** (`SELECT ?property ?value WHERE { <iri> ?property ?value }` through
  `/{ds}/query`, at most 1,000). Esc or × closes it, and on 760 px and less it covers the page.
  `field=` with `iri=` opens the record's edit form at that key (#1157). The form is headed
  *Edit* and the record's name (its label, else the end of its IRI), with the IRI under it, and
  a reference box shows the record it holds by that name, its IRI as the box's title (#1420).
- **Explore** (`/$/ui/explore/{ds}?iri=…`): the graph around a resource, drawn as nodes and
  links. Without `iri=` (`/$/ui/explore/{ds}`) it starts from a search box with type-ahead
  (`/{ds}/search/labels`, results grouped by class; a full IRI is offered as itself) and a chip
  per class with its count, largest first, from `/{ds}/search/classes` (the shapes' names,
  counts kept per data version, so no live `COUNT` on a large dataset); a chip lists 50 of its
  instances and narrows the search to it (#1108). Under the graph a legend gives each class
  drawn (by a node's most specific class by `rdfs:subClassOf`, else the first by IRI, as on its
  describe page, #2037) its colour and count: a click highlights its nodes, *×* hides
  it (`hideClasses`). Clicking a node opens its links: up to 8 per predicate and direction are drawn, the
  rest stay in a group box (`has (9,950 more)`) that shows 50 more at each click. A node's
  small groups come in one query with their labels and classes; its new neighbours are placed
  around it and settle, while the nodes already drawn stay where they are. A shared link
  reopens its nodes a level at a time, six side by side. The panel
  beside the graph has the selected node's values, its links with how many are shown, and
  *Collapse*, *Pin* (drag a node to pin it too), *Hide*, *Open page* (its describe page: the tools app's Describe tool
  in the same tab, #1502, or the server's describe page in a new tab in the admin UI) and
  *Start here*. *Filter* hides predicates and classes. At most 1,500 nodes are drawn. A blank
  node is named by its label, or else by the link to it with its class or its geometry's WKT
  type (`hasGeometry · Point`). *SVG* saves the picture, and *CONSTRUCT* the query that gives
  the links shown (`explore.rq`), a blank node's links as a pattern of their own (`?b1`).
  *To query* (#1110) opens the links shown as a `SELECT DISTINCT … LIMIT 100` in a new tab of
  the Query page: each node a variable named after its label (ASCII letters, digits and `_`,
  `_2` and on for a name taken), each link a triple pattern; a node's panel can keep its IRI
  instead (*Keep this IRI in To query*) or add its classes as `rdf:type` patterns (*Add its
  class in To query*). It is off while no link is shown. The link holds the start (`iri`), the opened nodes (`open`), the opened
  groups (`groups`, `node|in or out|predicate|pages`) and what is hidden (`hide`,
  `hidePredicates`, `hideClasses`), so it can be shared. The Map page's detail panel and the
  Search page's results link to it. *Path from here*, then another node or an IRI (*Find*), adds
  the shortest path between them: TripleTrail's [path search](routing.md#path-search), at most 8
  links followed either way, over every link between IRIs but `rdf:type` and the hidden
  predicates, searched on the indexes from both ends (#819). The path is drawn highlighted and kept in the link as `paths=from|to` (at most 10
  reopened); *Clear paths* removes the paths. *Find nearest…* (#1346) finds the nodes nearest to
  the selected one that meet a condition (a class, a link they have, words for full-text search,
  or a pattern over `?target`): at most 50, at most 8 links away, over every link but
  `rdf:type` and the hidden predicates, only some links, or all but some. It runs the path
  search's [`path:nearest`](routing.md#path-search) with the condition as a sub-select of
  `?target` alone, before the `SERVICE`; the words option is offered when the dataset's store
  has full-text search. The matches are listed with their distance and drawn with their paths,
  highlighted. *Open as SPARQL* opens the query on the Query page. The link keeps the search
  (`nearest=` and its fields as JSON) and runs it again; *Clear paths* removes it.
  *Map* opens a map beside the graph (`map=1` in the link), over the dataset's base map (that of
  its map style, without its own layers). It shows the shown nodes that have a geometry
  (`geo:asWKT`, or `geo:hasGeometry/geo:asWKT`, the first of each, as `geof:asGeoJSON`) in
  their graph colours. Selecting a node selects it on the map, and a click on a feature selects
  its node. The map fits what is shown until it is moved.
- **Shapes** (`/$/ui/shapes/{dataset}?shape={IRI}`): the dataset's node shapes by class, with their layer,
  and a table of each one's property shapes to change what the readers read (names per
  language, order, groups, keys, hidden, hidden from, deactivated); the Turtle of an own file
  with live checks; the kept versions with rollback. See
  [The shapes editor](#the-shapes-editor).
- **Import** (`/$/ui/import/{ds}`): drop a file (CSV, JSON, GeoJSON, XML, YAML, a spreadsheet, HTML,
  Markdown, an archive...), see it as Facade-X triples and the kinds of records in it, change
  the source namespace, the *Coordinate system* of a file with coordinates (#1761) and the column each kind's IRIs come from (each drafts the query again, unless you edited it: the page then asks, #2414), edit the
  drafted `CONSTRUCT`, preview the triples it makes and add them to a named graph. *Save as lift
  query* writes the query into a Workbench workspace (a new one, or one of the caller's) as
  `lift/{file}.rq` reading `lift/{file}`, the file beside it, and a `lift` step into the graph
  (with `clear: true`) at the end of its `pipeline.yaml`, so the pipeline lifts a new version of
  the file the same way. *Download query* saves the query as a lift query that reads the file by
  its name. A file larger than the import takes is drafted from its first MiB when it is made
  of lines (CSV, TSV, JSON lines), to save or download the query and lift the whole file with
  `tripletrail lift` or a pipeline; *Add to the graph* is then off. See
  [Importing files](#importing-files).
- **Workbench** (`/$/ui/workbench/{workspace}/{file}`): develop shapes, rules and queries in a
  [workspace](#workbench-workspaces), described below.
- **Access** (`/$/ui/access`): API keys, users, groups, dataset admins, anonymous access and who may read and write
  each dataset and graph, with a history of the changes (see
  [The access admin API](#the-access-admin-api)). It needs `--auth-config`.
- **Tasks & backups**: background tasks, and backups with restore.
- **Server**: version, uptime, memory in use against `--memory-limit`, free disk, requests now
  and per minute, result cache hits, a row per dataset (triples, size on disk and in memory,
  requests per minute, cache hits, spatial index, last write, last backup) and the settings; for
  an administrator of an Enterprise server also the licence (see
  [the licence](enterprise.md#checking-a-licence)). It
  refreshes every 10 seconds while shown, from `GET /$/server`, `GET /$/stats` and
  `GET /$/backups-list`.

### Workbench

The Workbench lists your workspaces and starts new ones, empty or from an example (validation,
triple rules, SPARQL rules, conditions and order, a fixpoint, rules before validation). In a
workspace:

- **Files** of `data/`, `shapes/`, `rules/`, `queries/`, `updates/` and `tests/`, with upload, new
  and delete. **Sample…** copies instances of some classes of a dataset, and what they point to,
  into `data/` (the dataset's profile suggests classes).
- **Editor** (CodeMirror 6) for Turtle, SPARQL and YAML. A file is saved as you type; the server
  parses RDF files, and a syntax error is marked on its line and keeps the file unsaved. Prefixes,
  the classes and properties of the scratch store, the names used in the workspace and SHACL terms
  complete; snippets add constraints and rules. Hovering an IRI shows its label and counts, with a
  link to describe it. **Ctrl+Enter** runs the open tab, **Ctrl+S** saves, and **Run while typing**
  runs it after each save in workspaces up to 50,000 triples.
- **Query** runs the open file of `queries/` (or `updates/`, on the scratch store) with a table of
  the results, **Explain**, and **Open in MatGUI**, which opens the Query page on the workspace.
- **Validate** runs `…/validate`: results grouped by shape (a blank property shape by its node
  shape and path), then constraint, then focus node, with counts, a severity filter, and what is
  new or fixed since the last run; the shapes checked with their focus and value nodes; coverage;
  and the Turtle report. Shapes that do not compile show the reason and mark the shape in its file.
  A focus node opens its describe panel with the triples the result is about highlighted.
- **Rules** runs `…/infer` with provenance, to a fixpoint or a single pass: the inferred triples
  with their rule, focus node and pass, or the rules with their passes, focus nodes, constructed
  and new triples and time, or the strata: the groups in the order they run, each saying
  whether it repeats to a fixpoint and in how many passes, with each rule's `sh:order`, what it
  writes and which rules it reads from, through which predicates, and whether only under a
  negation (which orders the groups but never makes one repeat). **Try in Query** turns a SPARQL rule into a query (`$this` as `?this`).
  Downloads: the inferred triples as Turtle, or the data and inferred triples as N-Triples.
- **Reason** runs `…/reason` under RDFS or OWL 2 RL: the entailed triples, how many by class
  and by predicate, and under OWL 2 RL the inconsistencies. **why?** on a triple shows its
  derivation tree: each step names its rule (with what the rule says) and its premises,
  down to asserted triples. **why?** on a `cax-dw` inconsistency shows how the resource
  came to be in both disjoint classes.
- **Tests** runs the workspace's [tests](#tests): each passes or fails with what is missing
  and unexpected, can be run on its own, and **Accept output** makes what it gives now its
  expected output. **Save as test…** on the Query, Validate and Rules tabs makes one from what
  the tab runs: a copy of the data files as its input, the query (or `../../shapes` and
  `../../rules`, or `../../rules` and the passes) as its target, and the output it gives now as
  expected.
- **Pipeline** runs the workspace's [`pipeline.yaml`](#pipelines) step by step: **Run** runs the
  steps not run yet or changed since (from the first such step), **Run to here** up to a step,
  **Run this step** one step again from what the step before it left, and **Run all** from the
  first. Each step shows its time, the quads after it, the triples added and removed by predicate
  and by class with samples, validation results and errors; a step whose files changed since it
  ran, and those after it, are marked. **Query after** runs the Query tab on the store as the step
  left it. The pipeline's parameters can be set for a run. **Airflow DAG** and **Python script**
  give the pipeline as code (see `tripletrail pipeline export`).
- **Copy as Python** on the Query, Validate and Rules tabs copies the `tripletrail.Engine` code
  that does what the tab does on the workspace's folders, for a notebook or a production script
  (and how to `tripletrail.connect` to the workspace instead).
- **Promote shapes…** makes the Turtle files of `shapes/` a dataset's own shapes: the next
  version of its set (`PUT /$/datasets/{name}/shapes/files`, an admin's), which keeps the one
  before for a rollback and names the workspace as its source.
- **Pull…** writes the files of a folder of a git repository over the workspace's (see
  `…/pull`; an admin's).
- **Overlay…** makes the workspace an overlay of a whole dataset (see `…/overlay`): updates
  run in the Query tab, the pipeline and validation then work on the dataset as it is, and
  the dataset stays as it was. A chip in the bar shows the dataset and about how many quads
  changed; its dialog downloads the changes as an RDF Patch, drops them, or detaches.
- **Share link…** gives a link that holds the workspace's files themselves (deflated, in the
  URL's hash, which no server sees; up to 64 KB): opening it on the same server makes a new
  scratch workspace with a copy. Files a sample of a dataset wrote are left out (edited or not),
  and so are compressed and large files. Other files are not checked: a file made from sampled
  data, by a pipeline export or by hand, goes in the link like any other.
- **History** lists what other clients ran against the workspace (the Python client, a notebook,
  curl; see `…/history`), refreshed every 5 seconds, with a count of new runs on its tab. Opening
  a run shows it where the workbench shows its own: a query or update as a file of `queries/` or
  `updates/` (`history-N.rq`), the query run again on the store it ran on; a validation's report;
  an inference's triples, with why? on each (when the client asked for provenance, as
  `ws.infer(provenance=True)` does; otherwise the rules run again); the tests; the pipeline.
- **AI** (#146, #409) asks a model of the user's choice for shape changes, rules, queries,
  updates and tests in plain words, and explains validation results and why? answers. The
  connection is the one MatGUI's assistant on the Query page keeps in the browser (the
  `tripletrail-ui_ai` entry of local storage), so one key serves both. It is set with **Key and
  model…**: an OpenAI-compatible base URL, key and model (OpenAI, Anthropic, Mistral, Scaleway,
  Groq, OpenRouter, or Ollama or LM Studio on the user's computer). Requests go from the browser
  to that service only, as `…/chat/completions` with tools. The model gets a system prompt with
  the `tts:` vocabulary (`/$/ui/tts.ttl`), where each kind of file goes, and the workspace's
  file names. Its tools read
  through the server under the user's token:
  - `get_profile`: [Dataset profile](#dataset-profile).
  - `get_dataset_shapes`: `…/shapes`, or one class's node shape with its property shapes through
    `…/shapes/sparql`; with `profile`, those of a [profile](#shapes) (`profile=`).
  - `set_profile`: puts a class's node shape in a profile or takes it out. It reads the
    profiles the shape is in and those the shapes name (`tts:inProfile`, `tts:Profile`), and
    answers the profiles before and after with the shape in use changed to them, for the model
    to propose as a file; it writes nothing. A shape in no profile is in all, so taking one out
    of a profile puts it in the others that are named, and is refused when there are none.
  - `list_files` and `read_file` of the workspace.
  - `check_shapes`: `POST …/shapes/validate?file=`.
  - `check_file`: [`POST /$/workspaces/{id}/check`](#workbench-workspaces), for any file it proposes.
  - Only with **may query the data**: `run_sparql` on the dataset's endpoint, 50 rows at most
    (asked with `max-rows=51`, so a large result is not downloaded); `run_query` on the
    workspace's own store (`…/query`, 50 rows or triples); and `run_tests`, the saved tests
    (`POST …/tests`, without `record`), with the first 10 missing and unexpected results of
    each.

  **explain** beside a validation result, and **Explain with AI** in the why? panel of an
  inferred triple, ask the model in the tab, with the result (focus node, path, value, shape
  and the node shape a blank property shape belongs to, constraint, severity, messages) or the
  rule, focus node and bindings as JSON.

  An answer's files (a `File: path` line and a fenced block) show as a diff against the
  workspace's file, with **Apply**. A file may go in `shapes/` or `rules/` (`.ttl`), `queries/`
  (`.rq`), `updates/` (`.ru`) or a test's folder `tests/NAME/`; a bare name goes to the folder of
  its kind, and any other path (`data/`, `pipeline.yaml`, `..`) is shown as text only. **Apply**
  writes the file into the workspace and opens it in the editor, staying on the AI tab
  (Ctrl+Z takes it back). The assistant writes nothing itself; a dataset changes only through **Promote shapes…**.
  **Preview on map**, beside **Apply** and in the tab's bar, posts the workspace's `shapes/`
  files (with the proposed one in place of its namesake) to
  [`/{ds}/tiles/preview`](#previews-of-proposed-shapes) and opens the Map page on the preview
  (`/$/ui/map/{ds}?preview=ID`), under a banner that says it is not saved.

  `/$/ui/workbench?configure={name}` (the **Configure with AI** link of the Map page)
  makes a workspace "Configure {name}" holding a copy of the dataset's own shape files
  (`GET …/shapes/files`, none when it has no `--location`), and opens it on the AI tab with that
  dataset picked (`?ai={name}` on a workspace link does the same). Promote replaces the whole set,
  so the copy keeps the shapes the assistant does not touch.
- **why?** on any triple (inferred, in query results, in a describe panel) shows where it came
  from: the rule, its shape, the focus node, the pass and the bindings of a SPARQL rule's
  solution, or that it is in the data. Once the pipeline has run, it also shows which steps
  added or removed the triple and from which file (blame).

The Workbench never writes to a dataset. CodeMirror 6 and Tabulator 6.3.1 (both MIT) are built in;
`crates/tripletrail-server/ui/vendor/codemirror/src/build.sh` rebuilds the CodeMirror bundle from its
pinned versions.

A short tour opens on the first visit to the Datasets page, not over a page a link opened (Import,
Records, Explore, Query) nor over a dataset's dialog, and again from the **?** button. It
covers the Query page too, so MatGUI's own tour ("How MatGUI works") does not open there by
itself (#899): it is in MatGUI's help menu; **About** has credits,
feedback links and **What's new**, the release notes from `crates/tripletrail-server/ui/whats-new.json`
(add an entry with every release: a test checks that the newest one is the crate's version). A
returning browser gets a dot on About when a release it has not seen is out.

The admin token (an API key, on a server with `--auth-config`) is asked for when a change needs
it, or when the server shows nothing without one, and kept in the browser's local storage. A page
that opens shows what the caller may read (#1806): the **Datasets** page lists the datasets of
`/$/datasets` and leaves out the figures of `/$/stats` and `/$/server` to a caller they are
refused to, such as the admins of some datasets only, and the **Server** page says which key it
needs.
MatGUI 6.19.0 (MIT) is built into the binary, so the UI works without internet access;
`--matgui-url https://cdn.jsdelivr.net/npm/@matdata/yasgui@6.19.0/build/` loads it from a CDN
instead. `--ui` chooses the web UIs (below); `--ui none`, or `--no-ui`, turns them off.

### The tools app at `/~/`

`--ui` (`TRIPLETRAIL_UI`) chooses which web UIs the server offers (#1334): `admin` is the
admin UI at `/$/ui/`, `tools` the tools app at `/~/`, `admin,tools` both (the default, #46)
and `none` neither. `--no-ui` is the same as `--ui none` and cannot be given with `--ui`. `/` goes
to the admin UI when it is served, else to the tools app; so does a browser that opens a
dataset's endpoint.

The tools app is for the people who read the data: the tools of the admin UI, without its
admin pages and without the admin token. Its pages are one page that the server answers
`GET` and `HEAD` for (other methods: 405):

| Path | What |
|---|---|
| `/~/` | Start page: a dataset picker (a native select of the datasets the caller may read) and a search box (`/{ds}/search/labels`), whose results link to Describe, Explore and Map. With no dataset to read it says so. |
| `/~/{ds}` | Redirects to `/~/{ds}/search`. |
| `/~/{ds}/search` | The Search page. |
| `/~/{ds}/map` | The Map page (`?feature=` selects one). |
| `/~/{ds}/explore?iri=` | The Explore page. |
| `/~/{ds}/describe?iri=` | The resource's describe page (`/{ds}/describe?iri=`) under the app's header, with links to open it in Explore, Map and Query; a link followed in it changes the address, and a resource's own IRI (below) opens in the whole window. |
| `/~/{ds}/query` | MatGUI on the dataset; its tabs are kept apart from the admin UI's (`tripletrail-tools`). The results' **Geo** tab offers the Map page's base maps (`basemaps` of `--tools-config`, else `--map-tiles` and `--map-basemap`) and none, not MatGUI's own list, whose hosts the app's CSP does not allow (#1439). |
| `/~/{ds}/api` | The API page (#1489): the dataset's REST API in Swagger UI over `/{ds}/api/openapi.json`, as in the admin UI (see [the REST API](#rest-api-json-ld)). Its requests, **Try it out**'s included, carry the app's key and the dataset's `profile`. |

The header names the tools and holds the dataset picker; links between the tools stay in the
app, and the admin UI is linked when the server serves it. A dataset that does not exist, one
the caller may not read, a tool that does not exist and a deeper path all answer 404 with the
same "Not found, or not for you" page, which names nothing that was asked.

`/~/` is matched before the datasets and the Linked Data lookup. A `--base-iri` whose IRIs can
start with `/~/` on this server (its path is `/`, `/~` or below `/~/`) loses those IRIs to the
app, and the server warns at start. With the tools app, the describe pages' **Open in map** and
**Explore** open it (in the whole window, also from the app's frame); without it, the admin
UI's pages.

With `--ui tools`, nothing under `/$/ui/` answers but the brand's public files and
`/$/ui/config.json` (#262).

The app asks for nothing under `/$/` but the sign-in (`/$/sso/`, #1335):

| Path | What | Caching |
|---|---|---|
| `/~/assets/{version}-{digest}/…` | The app's files of this build: `core/` and `tools/` (ES modules), `app.css`, `icon.svg`, the describe pages' `describe.js` and `describe-map.js`, and `vendor/` (MapLibre, MatGUI). `{digest}` is the start of the files' SHA-256, so a build that changed them has new paths, also under the same version; `/~/config.json` names the path (`assets`). Another build's path answers 404. | `public, max-age=31536000, immutable` |
| `/~/base.js` | The base path's script (`--base-path`), which the app's page loads first. | `no-cache` |
| `/~/brand/{favicon,logo,logo-dark,custom.css}` | The brand's files, as under `/$/ui/brand/`. | `no-cache` |
| `/~/config.json` | The datasets the app lists that the caller may read (`name`, `alias`, `target`, `mode`, `tools`, `alone`, `profile`), the one it opens on (`default`), the site's `title`, `footer` and `links` (`site`), the map's `basemaps` when `--tools-config` names them, the server's own (`--map-tiles`, `--map-basemap`) as `serverBasemaps`, the version, the config's own version (`api`, 1), the files' path (`assets`) and whether the admin UI is served (`admin`). With browser sign-in (Enterprise), also `signIn`, `signOut` and `session` (see [signing in with a browser](#signing-in-with-a-browser)). | `private, no-cache` |
| The pages | As above, with an `ETag`: a request with `If-None-Match` gets 304. | `no-cache` |

With the tools app on, the describe pages load their scripts and the brand's files from these
paths too. The pages, files and config hold no data, so they answer without credentials: a
request without them, or with ones that are not accepted, is answered as for a caller who may
read nothing (no datasets in the config, and the "not found" page for every dataset), never
401. The data the tools then ask for (`/{ds}/…`) asks for credentials as it always does. Every
page of the app sends:

- `Content-Security-Policy`: `default-src 'self'`, with scripts only from the server (no inline
  script) and from MatGUI's host with `--matgui-url`; inline styles; images and fetches also
  from the hosts of `--map-tiles` and `--map-basemap`, and images from the brand's hosts;
  MapLibre's workers from `blob:`; frames of the server only, and framed only by it and the
  origins of `--frame-ancestors`.
- `X-Content-Type-Options: nosniff` and `Referrer-Policy: same-origin`.

With `--base-iri`, a resource's IRI opened as HTML (no suffix, no query string) answers with
the app's page at that address, `200`, on the resource's describe tool (#43): the address stays
the IRI, the answer keeps `Vary: Accept` and the `Link` headers to the other formats, and its
policy is the app's. A resource that is not there keeps its `404`, `--see-other` keeps its
`303` to the `.html` document, and `?format=html`, the `.html` document and
`/{ds}/describe?iri=` stay the bare describe page (with its own `Content-Security-Policy`,
framed only by the server), which the app shows in its frame.

The tools app's Search page searches by meaning too: it finds the vector properties in
`/{ds}/search/vectors` (#1354), not in the profile under `/$/`. Its AI services are the ones
set up in the admin UI's Workbench in the same browser; an IRI needs none.

**Sign-in (#44).** The tools read anonymously where the auth configuration allows it. The
app's **Sign in** opens "Sign in with a key", and so does a 401 on a data call, a key the
config did not accept (`signedIn` false in `/~/config.json`), or a config with nothing to read
without a key. While the server refuses keys from the address for a while (too many unknown
ones), `/~/config.json` answers 429 to a request with a key, and the dialog says to try later. The key is checked against `/~/config.json` (`signedIn`), kept in
`sessionStorage` (`tripletrail-tools-key`, never the admin UI's token key), and sent as
`Authorization: Bearer` only with requests to this server's origin; MatGUI sends no credentials
to an endpoint of another origin. Signed in, the page loads again at the same address (a page
load carries no key, so the app checks the dataset against its own list), MatGUI keeps no tabs
or history, and the describe tool asks for the description with the key and shows it from that
answer. The page in its frame asks with the key too, through the app and only for this server
(#1360): the RDF tab's other formats, its **Download** (fetched with the key and saved from
that answer) and a base map of this server's own. **Sign out** forgets the key. Every request of the app carries
`X-TripleTrail-Client: tools`, a hint for logs and not proof of anything: the describe tool asks
for the page with it, signed in or not, and shows it from the answer (#1431), except from a
static bundle on another origin, whose frame asks for the page itself. The app has no admin
token prompt and no "view as". Single sign-on for the tools app is in the enterprise edition.

**Accessibility (#46).** The tools app is checked against WCAG 2.1 AA in both themes by the
browser tests (`ui-tests/a11y.mjs`: names, labels, ids, contrast, visible focus, language; and
axe-core's WCAG 2.0 and 2.1 A and AA rules). The admin UI's Server and Records pages and
the OGC API's items as HTML pass the same rules of axe-core (#1820).
The Map page's side panel has **Features in view**: the features drawn in view (up to 50,
by label, with their layer), asked again when the map settles at another view, each opening
the detail panel. The Explore graph is an SVG `role="group"` of node buttons (each named by
its label and classes), with **The graph as a list** beside it: the nodes shown and their
links in and out. The app overrides MatGUI's colours that fall short of 4.5:1 (muted text,
the dark theme's text on filled buttons, the light editor's brackets and types).

**Static bundle (#47).** `tripletrail tools-bundle DIR [--endpoint URL] [--base-path PATH]`
writes the tools app as files: `index.html` and `404.html` (the same page, for a static host's
deep links), `boot.js`, `config.json` (`endpoint`, `version`, `api`) and the files under
`assets/{version}-{digest}/`, MatGUI unpacked. The release attaches them as
`tripletrail-tools-<version>.tar.gz` (no endpoint, at the root of a site). `boot.js` takes the
place of `base.js`: the app's pages (`/~/…`) are the bundle's paths under `--base-path`, and
`/~/config.json` and every data path go to `endpoint` (empty: the bundle's own site), by
`fetch`, `XMLHttpRequest`, `EventSource`, MapLibre's requests and the links and frames the
scripts add. A key signed in with goes to that server's origin. The server's `/~/config.json`
says `api` (now 1), raised when a change would break an older bundle; a bundle whose
`api` differs, or whose server does not answer (the endpoint, `--ui tools`, `--cors`), says
so at the top of the page. In the app, the Map page has no dataset picker of its own (the
header's is the one), and the describe tool's **Open in** row (Explore, Map, Query) stands for
the describe page's own **Open in map** and **Explore**, which it leaves out in its frame (named `tools-describe`, which the page reads
also from the server's origin under a bundle, #1418).
The describe tool shows the server's page in its frame (allow the
site with `--frame-ancestors`); links followed in it stay in the frame, and the address does
not follow them. The CORS preflight allows `X-TripleTrail-Client`, the app's request header.

**Embedding (#47).** `--frame-ancestors ORIGIN[,ORIGIN…]` (`TRIPLETRAIL_FRAME_ANCESTORS`) names
the other sites that may show the tools app and the describe pages in a frame: their
`Content-Security-Policy` says `frame-ancestors 'self'` and those origins. An origin is
`http(s)://host[:port]`, and its host may start with `*.` for its subdomains; anything else
(a path, a keyword, another scheme) stops the server at start. With `?embed=1` the app hides
its header, footer and banner, keeps `embed=1` on every address it goes to (another page, such
as an admin page, opens in a new tab), reads anonymously (no key is read, sent or asked for, and
MatGUI keeps no tabs) and shows a request refused for want of a key as a message.

#### Configuring the tools app

`--tools-config FILE` (`TRIPLETRAIL_TOOLS_CONFIG`, or `tools-config:` in the configuration
file) is a YAML file of what the tools app shows (#45). Every key is optional:

| Key | What |
|---|---|
| `title` | The app's name in its header and title, over `--site-name`: one line, at most 80 characters. |
| `logo` | The header's logo, an `http(s)` URL, over `--site-logo` (and `--site-logo-dark`); `/~/brand/logo` redirects to it, and its origin is in the pages' `img-src`. |
| `accent` | The accent colour, `#rrggbb`, over `--site-color`, with the same contrast check. |
| `footer` | A line of text at the start of the footer, at most 200 characters. |
| `links` | The footer's links, `{label, url}` with an `http(s)` URL, in place of `--site-link`. |
| `datasets` | The datasets the app lists, in order: a name, or `{name, tools}` with some of `search`, `map`, `explore`, `describe`, `query`, `api` and `graphql` (all of them when `tools` is left out), `alone: true` for a dataset with an app of its own, and `profile` (below). Without `datasets`, every dataset with every tool. |
| `default` | The dataset the app opens on, over `--default-dataset`: one of `datasets`. |
| `profile` | The shapes profile the tools read every dataset with, an absolute IRI (#1401). A dataset's own `profile` wins over it. |
| `basemaps` | The map's base maps, `{title, tiles, attribution, maxzoom}` (an XYZ `http(s)` template with `{z}`, `{x}` and `{y}`; `attribution` is text; `maxzoom` 0 to 24, 19 by default), in place of `--map-tiles` and `--map-basemap`, for the Map page and the Query page's **Geo** tab; their origins are in the pages' `img-src` and `connect-src`. |

The server does not start when the file has an unknown key or a value that is not as above:
values are text or checked URLs, never HTML. A dataset the app does not list, or a tool it
leaves out, answers `/~/{ds}/…` with the same "not found" page as a dataset that does not
exist, and is not in `/~/config.json`; `/~/{ds}` opens the dataset's first tool. The dataset's
describe pages (`/{ds}/describe`) have no **Open in map** or **Explore** button for a tool it leaves out,
so they can be published without the app: list the dataset with neither `map` nor `explore`. This is
presentation, not access control: the dataset's own endpoints (`/{ds}/…`) answer as before. The
admin UI and the describe pages keep the server's branding.

A dataset with `alone: true` (#1376) has an app of its own at `/~/{ds}/…`: its pages show the
dataset's name in place of the dataset picker, and their header, logo and "not found" page lead
only to that dataset's tools. The shared app leaves it out: `/~/config.json` lists it with
`"alone": true`, the app's pickers and start page do not offer it, and `default` cannot name it
(nor does the shared app open on a `--default-dataset` that is one). It is reached only by its own link. This
is presentation, not access control either: anyone with the address opens it.

With a `profile` (#1401), every request the tools make to the dataset's readers
(`/{ds}/search/…`, `/{ds}/describe`, `/{ds}/tiles/…` and `/{ds}/ogc/…`, from Search, the Map,
Describe and Explore) carries `profile=` with it, so they read only the node shapes in that
profile and those in none. Its other services, such as SPARQL, are asked without it. The server checks only
that it is an absolute IRI as it starts; whether the dataset's shapes declare it is checked on
each request, and an unknown one is the readers' 400, which the tools show as an error. A
profile changes what the tools show, never what a caller may read.

### Importing files

The Import page's API. The file is kept in the server's memory, never written to its disk, and
read as [Facade-X](facade-x.md) only by the queries sent for it. Every request needs the right
to read and write the whole dataset (the update or admin token, or a policy that grants
reading and writing every graph): callers whose policies give them only some graphs, or rows
under row rules, are answered 403, as a mapping's `WHERE` could read past them. A read-only
dataset answers 405.

- `GET /{ds}/import`: `{"maxBytes", "kept", "schemaTools"}`, the largest file it takes
  (`--max-body`, at most 256 MiB), how many files it keeps, and whether the server runs the
  schema tools (`--schema-tools`).
- `POST /{ds}/import?name=NAME[&file=ENTRY][&options=…][&geometry=guess][&decimal=comma|point][&namespace=IRI]`: the file as the body. `NAME`
  (ASCII letters, digits, `.`, `-`, `_`; other names are refused) chooses the format as a file name does; `options` are
  Facade-X options (by default `csv.headers=true` for `.csv` and `.tsv`, with the separator the
  first row has most of outside quotes when it isn't the usual one: `csv.delimiter=;`, `%09` for
  a tab, or `%2C` for commas in a `.tsv`, #1733, and `charset=windows-1252` when the file is not
  in UTF-8, #2051;
  `spreadsheet.headers=true,spreadsheet.align-headers=true,spreadsheet.typed-dates=true,spreadsheet.typed-numbers=true,spreadsheet.evaluate-formulas=true`
  for `.xlsx`, `.xlsm`, `.xlsb`, `.xls` and `.ods`: the first row of each sheet names its columns,
  #2028, dates and times keep their type, without a time zone, #2216, whole numbers are
  `xsd:integer`, #2415, and a formula gives the value saved in the file, #2413;
  `media-type=application/xml` for `.xsd`, `media-type=text/plain` for `.asn`, `geo=true` for
  `.geojson` and for a `.json` that is GeoJSON, #1761); options that name
  another source (`location`, `from-archive`, `content`, `table`, `sql`...) are refused.
  Without `options`, a CSV file with coordinates also gets `geo.x` and `geo.y`, or `geo.wkt`: of
  columns named `lat` and `lon`, `wkt` or `geometry`, or `x` and `y` (and the like, also in Dutch
  and German), when all values in the first 200 rows are numbers in degrees, or WKT. With
  `options`, `geometry=guess` does the same if they name no `geo.` option.
  `decimal` is the decimal sign of a CSV file's numbers (#2100). Without it, that is the comma when
  the cells are separated by `;` or tabs and a column has numbers such as `23,689` and no other
  text; between commas `1,234` may be a thousand, so the comma has to be asked for, and `warnings`
  names the columns with numbers that are no thousand (`1,5`). The drafted
  lift then casts such columns to numbers (`xsd:decimal(REPLACE(STR(…), ",", "."))`), except a
  column that also has numbers with a point, which stays text. When one of its numbers has both
  (`1.234,56`) and every point is between groups of three digits, the points are left out and
  the column is read too (#2279).
  Of an archive, `file` names the file in it to read. Without it, a zip or tar with Shapefiles
  is read as its first `.shp`, and another archive gives the names of its files (as one with
  Shapefiles does with the option `archive.matches`, `media-type` or `triplifier`). A `.shp`,
  `.shx` or `.dbf` on its own is a 422 that says to send them in one zip.
  Answers 201 with `id`, `name`, `bytes`, `options`, `file` (the file read in an archive, else
  `null`), `shapefiles` (the `.shp` files in it), `location` (`upload:NAME`), `tree` (the
  first records, about 300 triples as N-Triples), `triples`, `truncated`, `namespace`, `whole`,
  `kinds`, `warnings` (sentences on what to know about the file though it was read, such as a
  coordinate system that is [not known](facade-x.md#coordinate-systems), the columns of a CSV
  file whose numbers have a decimal comma, and whether they are read as numbers or stay text, and
  what the drafted lift does not keep), `decimal` (`comma` or `point` for a CSV file, else `null`),
  `coordinates` (the
  coordinates found in a CSV file, else `null`: `{"options", "columns", "needsCrs"}`, the options
  that read them, and whether they are no degrees and need `geo.crs` with those), `schema`, `schemaTool` (`xsd`, `jsonschema`, `openapi` or `asn1` when the file is itself a schema the
  [schema tools](rml.md#schema-files) read, else `null`) and `query`, the drafted lift (below). A file that cannot be read is answered 422.
  The lift is drafted from the first records of the file: at most 1,000 rows of a table, items
  of an array or elements of one name, fewer when they are large (`sampled` in each of the
  `kinds`). `whole` is false when the file has more. A comment in the query then says so: a key
  that only a later record has is not in the draft.
  The types of the values and the key columns come from the whole file. Reading it ends at
  `--timeout`, when the client leaves, or past the memory of a query (`--query-memory`), and
  answers 503. The server reads two files at once for this. A third waits a moment for its turn,
  and then gets a 503 with `Retry-After`. The same holds for `/draft` below.
- `POST /{ds}/import/{id}/draft`: `{"namespace": IRI, "keys": {KIND: COLUMN or null}}` as the
  body; the lift drafted again (`{"namespace", "whole", "kinds", "warnings", "query"}`), in another namespace or
  with other key columns (`null`: none). A kind left out of `keys` gets the one found.
- `POST /{ds}/import/{id}/preview`: a `CONSTRUCT` as the body; answers its triples (Turtle by
  default, any format `/{ds}/query` gives by `Accept`) and writes nothing.
- `POST /{ds}/import/{id}/run?graph=IRI`: adds the triples of the `CONSTRUCT` (without `FROM`)
  to the graph, in one update, and answers `{"after", "before", "graph"}`: the graph's size
  before and after. `graph=default` (or `?default`) is the default graph (#2209), which the
  Records, Search, Explore and Map pages and the REST and OGC APIs read. The upload's answer has
  `namedGraphs`, whether the dataset has any, and `unionDefaultGraph`, whether its default graph is
  all of them: the Import page offers the default graph first when both are false.
  Adding leaves the values that the graph has. With `&replace=true` the file's values come in their
  place (#2416), in the same single update: for each resource and property in the file, the values
  that the graph had go. A value with a language replaces only those in its language. `rdf:type` and
  `prov:wasDerivedFrom` are always added to. A nested object without an IRI goes with the link to it
  when nothing else links to it. Resources and properties that the file does not have, or leaves
  empty, stay as they are. Needs a dataset in the tripletrail store (400 otherwise).
- `POST /{ds}/import/{id}/compare?graph=IRI`: the same `CONSTRUCT`, writing nothing. It answers
  `{"complete", "differing", "existing", "graph", "replaces", "unnamed"}`: how many records of the
  file (resources it gives a class) the graph has already, how many of its values would come beside
  another one, and how many properties lead to nested objects without an IRI, which can't be
  compared. `replaces` is whether `replace=true` can be used. It compares for at most 10 seconds,
  and of a CSV file at most the first 4 MiB: `complete` is false when the file is longer than that,
  and the counts are then of its first part.
- `POST /{ds}/import/{id}/schema`: `{"kind", "namespace", "write"}` as the body, all optional.
  Runs the schema tool of `kind` (from `schemaTool` by default) on the file, as
  `tripletrail schema KIND` does, in a temporary folder, without downloading what a schema
  imports, for at most 120 seconds (or `timeout`). It answers `kind`, `tool`, `namespace` (the
  upload's by default), `counts` (`ontology`, `shapes`, `skos`, `provenance` triples),
  `schemes`, `warnings`, and the `ontology`, `shapes` and `skos` as Turtle. With
  `"write": true`, it also replaces the source's schema graphs: `{namespace}schema/owl`,
  `…/shapes`, `…/skos` and `…/provenance`, listed in `graphs`. Only when the server was started
  with `--schema-tools` (403 otherwise). A tool that is not installed answers 501 with how to
  install it, a schema it cannot read 422, and a run over its time 503.
- `DELETE /{ds}/import/{id}`: forgets the file (204).

The drafted lift (#275) is the file in its own vocabulary, mechanically: nothing is
interpreted, and nothing is dropped but empty values (interpreting it is the uplift's work).
From the first records of the file's Facade-X graph it finds the kinds of records: the
rows of a table (named after the file, or in a workbook with several sheets after the sheet),
the XML elements of one name, in any namespace, the objects under one JSON or YAML key, and the document itself when it has keys. Each kind becomes a class, each
column, key or attribute a property, and records in records links under the key or element
name that holds them. A feature's geometry (Shapefile, KML, GPX, GeoJSON), or that of a CSV row with
coordinates, becomes `geo:hasGeometry` with its `geo:asWKT`, named `{record}/geometry`. GeoJSON
features are one kind, named after the file: their `properties` are properties of the feature, and the
collection is a record (`Collection`) only when it has members other than `name`, `crs` and
`bbox`. A property that has the name of a member of the feature itself, such as `id`, keeps it,
and the member becomes `feature_id`. All are named in `namespace` (`https://data.example.org/src/{file}/`
when none is given; one that ends in neither `/` nor `#` gets a `/`), the odd name
percent-encoded. Values the file gives only as text (CSV cells, XML attributes) are typed by
what those of the column in the whole file look like: `xsd:integer`, `xsd:decimal`,
`xsd:double`, `xsd:boolean`, `xsd:date` or `xsd:dateTime`; JSON keeps its own types. A column gets
the type that most of its values look like, if it takes more than half of them, and a value it does
not take, such as `NA` among numbers, keeps its text (#2049). A column with numbers that start
with a zero (`007`) holds codes, and stays text. `kept` in each of the
`kinds` counts those, as `{"column", "datatype", "values"}`, and so does a comment in the query. A
record's IRI is `{namespace}{kind}/{key}` from its key column (`fx:entity`): one on every
record of the whole file, with a value of its own each, and named as an id is (`id`, `code`, `key`,
`…id`, `…code`), unless `keys` says otherwise. When a column that `keys` names has values that
repeat, or records without one, `warnings` says how many (#2046): records with the same value become
one, and a row without one is `{namespace}{kind}/row/{number}`. Without a key column, the number of the row or of the GeoJSON feature, the namespace's
`{file}` for the document, or the record's blank node. Every record gets
`prov:wasDerivedFrom <{namespace}{NAME}>`. `kinds` lists them, each with `name`, `class`,
`records` (`rows`, `elements`, `objects`, `features` or `document`), `sampled`, `columns` (those that can
name a record), `key`, `geometry` (whether its records have one) and `kept`. `schema` is the schema the file names, for generating an ontology and
shapes from it: `{"kind": "xsd", "location"}` for `xsi:schemaLocation` or
`xsi:noNamespaceSchemaLocation`, `{"kind": "json-schema", "location"}` for `"$schema"`,
`{"kind": "openapi"}` for an OpenAPI or Swagger document, else `null`.

An array becomes the values of one property, so `warnings` also names the arrays that lose
something (#2048): those inside an array, which the draft leaves out, and those that hold a value
more than once, which lose the repeat and the order. It says so too when the file has more than 20
kinds of records, or a kind more than 60 columns, and when no records were found at all. Rows of a
sheet without any cell are no records.

The queries may read only the upload: `location=upload:NAME`, or `location=NAME` of its own
name (so a lift query that names the file runs as it is), and `from-archive` of it. Other
locations are refused. A file is forgotten an hour after it was last used, and the server keeps
at most 16 files and 256 MiB, forgetting the least recently used first; then a request for it
answers 404.

The page's **Draft with AI** (#20) asks the user's AI service (the Workbench's connection, see
[the AI tab](#workbench)) for the `CONSTRUCT`, from the upload's `tree`, the query on the page
and an optional request. The model's tools are `preview` (the endpoint above, answering the
number of triples and the first 40, or the error) and `get_shapes` (`GET
/$/datasets/{ds}/shapes`, or one class's node shape with its property shapes through
`…/shapes/sparql`). The page takes the last fenced query of the answer, keeps the previous
one for **Back to the previous query**, and previews it. Requests go from the browser to the
AI service only; the server only answers the previews and the shapes, under the user's token.

### Branding

These options give the pages an operator's name and look (#262). Each is also an environment
variable and a key of the `--config` file. Values are plain text, files or checked `http(s)`
URLs, never HTML.

| Option | Environment variable | What it sets |
|---|---|---|
| `--site-name NAME` | `TRIPLETRAIL_SITE_NAME` | The web UI's tab titles (`Query · NAME`) and top bar, the map export's caption and citation, and the DCAT catalog's `dct:title` when `--catalog` gives none. At most 80 characters on one line. Default: TripleTrail ("TripleTrail server" in the top bar). |
| `--site-favicon FILE\|URL` | `TRIPLETRAIL_SITE_FAVICON` | The pages' icon, served at `/$/ui/brand/favicon`. |
| `--site-logo FILE\|URL` | `TRIPLETRAIL_SITE_LOGO` | The top bar's logo in place of TripleTrail's mark, 28 px high at its own width (at most 200 px), served at `/$/ui/brand/logo`. |
| `--site-logo-dark FILE\|URL` | `TRIPLETRAIL_SITE_LOGO_DARK` | The logo in the dark theme, at `/$/ui/brand/logo-dark`. |
| `--site-color #RRGGBB` | `TRIPLETRAIL_SITE_COLOR` | The accent colour of buttons, links, tabs and MatGUI (its `--yasgui-brand*` variables), with darker and lighter shades derived for each theme. White text must read on it: a contrast under 4.5:1 (WCAG AA) stops the server with an error. |
| `--banner TEXT` | `TRIPLETRAIL_BANNER` | One line of plain text (at most 200 characters) over every page of the web UI, such as "Public read-only demo: data is reset nightly". A viewer may dismiss it for the browser session, until its text changes. Never on the API. |
| `--banner-level info\|warning` | `TRIPLETRAIL_BANNER_LEVEL` | The banner in the accent colour's light shade (`info`, the default) or in amber (`warning`). |
| `--banner-link URL` | `TRIPLETRAIL_BANNER_LINK` | Where the banner's text links to. |
| `--site-link "LABEL\|URL"` | `TRIPLETRAIL_SITE_LINKS` (one per line) | A link in the footer of the web UI and of the OGC API and describe pages, such as Privacy, Terms, Imprint or Contact. Repeatable. The label is plain text of at most 40 characters. |
| `--support-url URL` | `TRIPLETRAIL_SUPPORT_URL` | Where the About dialog's "Found a bug, missing a feature or have a question?" points, in place of TripleTrail's GitHub issues. |
| `--docs-url URL` | `TRIPLETRAIL_DOCS_URL` | Where the web UI's documentation links point: the top bar's Documentation link, About, and the guide links of the Access, Tasks and Backups pages (#1222). An http(s) URL or a path on this server (`/docs`) of a site whose home page is the user guide, with its chapters under `guide/` (the Documentation link opens the chapter that shows the page it is on, and About the site's home); `https://docs.tripletrail.eu` by default, or this server's own copy with `--docs-dir`. |
| `--docs-dir DIR` | `TRIPLETRAIL_DOCS_DIR` | Serves the user guide at `/$/docs/` from this folder, for a server without internet access (#2064): the folder unpacked from the release's `tripletrail-docs-VERSION.tar.gz`. The web UI's documentation links then open it, unless `--docs-url` says otherwise. The pages load nothing from another host, and need no credentials, as they hold no data: put nothing else in the folder. The server does not start when the folder has no `index.html`. |
| `--contact-email ADDRESS` | `TRIPLETRAIL_CONTACT_EMAIL` | Shown in the About dialog, and each dataset's `dcat:contactPoint` in the DCAT catalog (a `vcard:Kind` with `vcard:hasEmail`, named by `--site-name`) when `--catalog` gives none. |
| `--ui-home PAGE` | `TRIPLETRAIL_UI_HOME` | The page `/` and `/$/ui/` open: `datasets` (the default), `query`, `map`, `search` or `explore`. The top bar's name links there too. |
| `--default-dataset NAME` | `TRIPLETRAIL_DEFAULT_DATASET` | The dataset the Query, Map, Search, Explore, Records and Import pages and the top search open on, in place of the first in the list, when the viewer may see it and has not picked another. An address that names a dataset that isn't there opens none: the page says so and lists those there are. |
| `--ui-theme auto\|light\|dark` | `TRIPLETRAIL_UI_THEME` | The theme of a viewer's first visit; `auto` (the default) follows the system. The viewer's own choice is kept over it. |
| `--map-view [DATASET=]ZOOM/LAT/LON` | `TRIPLETRAIL_MAP_VIEW` (one per line) | Where the Map page starts, as in a map link's `#zoom/lat/lon` (such as `7/50.8/4.4`), when the dataset's extent is unknown or spans half the world or more. `DATASET=ZOOM/LAT/LON` gives one dataset's, which wins over the one for all. A link with a place still opens there. |
| `--ui-css FILE` | `TRIPLETRAIL_UI_CSS` | A stylesheet of at most 256 KB, read at start, that the web UI loads after its own from `/$/ui/brand/custom.css`, for what the options above do not cover. Its class names are not a stable interface: they may change between versions. |
| `--hide-version` | `TRIPLETRAIL_HIDE_VERSION` | The `Server` header of every answer says `TripleTrail` instead of `TripleTrail/VERSION`, for security scans that flag a version. The product token stays, because MatGUI recognises the engine by it. A caller without credentials does not find the version elsewhere either: the web UI's pages, files and settings, What's new, `/$/server`, `/$/metrics`, the OGC API's OpenAPI definition and the MCP endpoint leave it out. Who signs in, gives a key, or sends the admin or update token sees it as before, such as in the About dialog; without any of those on the server, nobody does. Two ways remain: a caller who may query can ask the function `pgr:pgr_version`, and the web UI's files can be compared with those of a release. The pages of `--docs-dir` say what you put in them. |
| `--examples [DATASET=]DIR` | `TRIPLETRAIL_EXAMPLES` (one per line) | Example queries for the Query page: the `.rq` files of a directory, by file name, each titled by its first line when that is a `#` comment (else its file name). The page lists them under **Examples…**, and a viewer's first visit opens up to five as tabs. `DATASET=DIR` gives one dataset's, listed before every dataset's. Repeatable; at most 200 files of 64 KB each per directory. |
| `--default-query [DATASET=]FILE` | `TRIPLETRAIL_DEFAULT_QUERY` (one per line) | The text of a new tab in the Query page, such as the dataset's prefixes, in place of MatGUI's. `DATASET=FILE` gives one dataset's. At most 64 KB. |

An image file is SVG, PNG, ICO, WebP or JPEG, at most 256 KB, read when the server starts, and
served with its type, `X-Content-Type-Options: nosniff` and a sandboxing
`Content-Security-Policy` (an SVG runs no script). An image given as a URL is a redirect from
the same path, so the pages always name the server's path. `/$/ui/brand/favicon` without
`--site-favicon` is TripleTrail's icon.

With `--site-favicon`, the OGC API and describe pages link the favicon too, and their titles
end with ` · NAME` under `--site-name`. A favicon or logo given as a URL is a redirect, so the
tools app adds its origin to its `img-src`.

`GET /$/ui/config.json` gives the settings to scripts: `{"site": {"name", "named", "favicon",
"logo", "logoDark", "color", "banner", "links", "supportUrl", "contactEmail", "defaults"},
"version"}` (`named` is false without `--site-name`; what is not set is null, and `links`
empty). The banner is `{"text", "level", "link"}`, each link `{"label", "url"}`, and the
defaults `{"dataset", "home", "theme", "mapView", "mapViews"}` (`home` is `datasets` and
`theme` `auto` when unset; `mapViews` holds the per-dataset start views by name). It and `/$/ui/brand/…` need no credentials, also
with [authentication](#authentication) on: they hold no data. With authentication, the
defaults name only datasets the caller may list: `dataset` is null and `mapViews` leaves out
the datasets the request's credentials (if any) may not read, and the answer is
`Cache-Control: private, no-cache`. The web UI's page does the same for the browser that
loads it, and the web UI then asks for the defaults again with its token, so a token's datasets
count. The About dialog keeps naming
TripleTrail, its version and the licences of what it ships, whatever the name.

## Linked Data

With `--base-iri DATASET=PREFIX`, the IRIs of a dataset dereference: a `GET` of a URL that
starts with `PREFIX` (and is none of the server's own paths) answers the description of the
resource with that IRI.

```sh
tripletrail serve --location /data --dataset kg --base-iri kg=https://data.example.org/
curl -H 'Accept: text/turtle' https://data.example.org/op/BE123
```

- **Formats.** A suffix (`.ttl`, `.jsonld`, `.nt`, `.rdf`, `.html`) or `?format=` picks the
  format, else `Accept`; Turtle when nothing is asked for. A browser gets the resource's
  describe page (see [Describe pages](#describe-pages)), in the tools app when it is served
  (see [The tools app at `/~/`](#the-tools-app-at-)); `?format=view` gives that page's view
  model as JSON.
- **What is returned.** The concise bounded description over all graphs: the resource's
  triples and those of the blank nodes they reach, the blank nodes named `b0`, `b1`… in the
  order they come; Turtle declares prefixes for the namespaces it uses (well-known ones such
  as `rdfs:` and `geo:`, others used twice or more after their last path segment), and an IRI
  whose local name would need a `\` escape (a `/` or `%` in it) is written in full rather than
  as `era:habd\/a` (#1397). For an IRI without a `#`, the resources
  `IRI#...` come with it, so a hash-namespace vocabulary is one document. A description stops
  at 100,000 triples (with an `X-Truncated` header).
- **Caching.** `Vary: Accept`, `Link` headers to the other formats, and an `ETag` that
  changes with every write (for a caller who reads only some graphs, with every change of
  the description); `If-None-Match` with it answers `304 Not Modified`.
- **303.** With `--see-other`, a request for the resource itself answers `303 See Other`
  to its document (`/op/BE123` → `/op/BE123.ttl`), as recipe 5 of the W3C "Best Practice
  Recipes for Publishing RDF Vocabularies" does. Most publishers answer 200 directly, so it is
  off by default.
- **Letters outside ASCII.** Clients send them percent-encoded: `/id/Li%C3%A8ge` answers the
  description of `<…/id/Liège>` when nothing is known about the IRI as it was sent (#2626). What
  is encoded within ASCII, such as `%20`, is never decoded: `/id/b%20c` is the IRI `<…/id/b%20c>`.
- **An IRI with a query** (`<…/id/q?k=1>`) has no description at its own address, as the
  parameters there are the server's own (`format`). Use `/{ds}/describe?iri=`, with the IRI
  percent-encoded.
- **Any IRI.** `/{ds}/describe?iri=<iri>` describes any resource, also outside the base
  IRIs, with the same formats. With `preview=<id>`, a preview's shapes (`POST
  /{ds}/tiles/preview`) lay out the page in place of the dataset's own, and its links to other
  resources keep the preview; an unknown or expired id is `404`. With `profile=<iri>`, the
  page uses the shapes of that [profile](#profiles-on-the-readers) and its links keep it.

A dataset name or a service path (`/kg`, `/sparql`, `/$/...`) answers as before, so keep
those out of your IRIs' first path segment. Datasets are also found by their VoID description
at `/.well-known/void`, and by data portals in the DCAT-AP catalog at `/.well-known/dcat`.

Behind a reverse proxy, forward the original host and scheme, so the URL the server rebuilds
is the IRI:

```nginx
location / {
    proxy_pass http://127.0.0.1:7878;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-Host $host;
    proxy_set_header X-Forwarded-Proto $scheme;
}
```

With Traefik, the `Host` header is passed through and `X-Forwarded-Proto` is set by default.

When TLS ends in front of that proxy (a tunnel or load balancer that passes the request on as
plain HTTP), the proxy sees `http` and must still say `https`, for example in Caddy:

```text
reverse_proxy tripletrail:7878 {
    header_up X-Forwarded-Proto https
}
```

Otherwise the IRIs and absolute links the server builds start with `http://`. The Map page
asks the tiles of its own host by its own scheme either way (#1213).

## Describe pages

Every resource has a readable page: its HTML answer at `/{ds}/describe?iri=<iri>` and, under a
base IRI, when its IRI is dereferenced by a browser. It works without configuration and follows
the dataset's DASH shapes when it has them (#140).

- **Layout.** A header with the resource's classes, title and IRI, and its actions: Copy IRI,
  Share (copies the page's URL with the open tab, `&tab=<key>`), Open in map
  (`/$/ui/map/{ds}?feature=<iri>#zoom/lat/lon`, for geometries that can be put in
  longitude/latitude), Explore
  (`/$/ui/explore/{ds}?iri=<iri>`) and Export (the documents below, saved as `{local name}.{format}`; in the tools app,
  signed in, fetched with the key, #1360). Then tabs, each a
  `<section class="tab-panel" data-tab="…">`: `overview` (the map and the groups without
  `rd:tab`), one per `rd:tab` of the shapes, `properties` (every property with its first 100
  values; literals over 1,000 characters are cut), `incoming` (every link to the resource,
  20 per property, read within 10,000 links), `graph` (one hop out and in, at most 24 nodes a
  side and 6 per property; literal values only when there are at most 12), `model` (the
  resource's classes and superclasses, at most 12, as UML boxes from the property shapes'
  `sh:path`, `sh:datatype`/`sh:nodeKind`/`sh:in`, `sh:class`, `sh:minCount` and
  `sh:maxCount`, with the classes whose shapes point at them; each property on the most
  specific class; also as a table and as a Mermaid `classDiagram`) and `rdf` (the
  description as Turtle in the page when it has at most 5,000 triples and 1 MiB, the other
  formats fetched on a click). With the web UI, its script `describe.js` makes the sections tabs
  and the buttons work; without it (`--ui none`), or without script, the sections follow each
  other and only the links work.

- **From the shapes.** The page reads the shapes of the describe reader: the dataset's own
  (`/$/datasets/{ds}/shapes`), over those generated from its profile. The node shapes of the
  resource's classes and their superclasses apply (`sh:targetClass`, `dash:applicableToClass`,
  or a class that is itself a `sh:NodeShape`), the dataset's own before the generated ones.
- **Rows.** Each property shape gives a row: its name (`sh:name`, in the browser's
  `Accept-Language`), its group (`sh:group`, with the group's `rdfs:label` and `sh:order`), its
  order (`sh:order`) and its viewer (`dash:viewer`: `LabelViewer`, `LiteralViewer`,
  `URIViewer`, `DetailsViewer`, `ValueTableViewer`, `ImageViewer`, `HTMLViewer`, ...).
  A value that starts an `rdf:List` (each cell a blank node with one `rdf:first` and one
  `rdf:rest`, ending in `rdf:nil`, at most 1,000 members) shows as its members in order; in the
  view's JSON it is a `bnode` with a `list` of the members. A chain that loops or breaks shows
  as its blank nodes.
  A property shape of the dataset's own for a property, without `sh:group` (one that only adds
  a constraint), keeps the group, key and order of the generated row of that property.
  `dash:hidden true` and `sh:deactivated true` hide a row. A path is any SHACL path: a
  property, `[ sh:inversePath p ]` (the resources linking to this one), a sequence `( p q )`,
  `sh:alternativePath`, `sh:zeroOrMorePath`, `sh:oneOrMorePath` or `sh:zeroOrOnePath`, nested.
  A path other than a property or its inverse is followed from the resource reading at most
  100,000 triples (a path of more than 256 nodes, counting shared named paths each time they
  are used, gives no row), and its row's tooltip (and `path` in the JSON) gives it in SPARQL syntax;
  without `sh:name` the row is labelled with that path in local names, and an inverse property's
  with an arrow (`← from`, #1735). A path that is not well
  formed (a sequence of one, a list that does not end) gives no row. A named node with path
  triples (`ex:parts sh:alternativePath ( ... )`) is that path wherever a path goes, so shape
  files can share paths. Two shapes with the same `tts:key` (or path; for a row of the
  dataset's own shapes without a key, also its name, as rinf-describe keys it: *Part of* is
  `part-of`) give one row, from the
  first: the shapes of the resource's most specific classes come first (a resource typed with
  a class and its superclass gets the subclass's rows), and the dataset's own property shapes
  before the generated ones. `[ tts:key "parts" ; sh:deactivated true ]` turns off the row of
  that key that a superclass's shape gives.
- **Key figures, units, tabs, summaries.** A row with `dash:propertyRole dash:KeyInfoRole` is
  also a badge under the title (only a badge without a `sh:group`); `dash:LabelRole` gives the
  title. The rinf-describe terms load as they are: `rd:key` (as `tts:key`), `rd:unit` (written
  after the values; without it, `qudt:hasUnit` as a symbol such as `km/h`), `rd:tab` on a group (the overview first, then each tab as a heading over
  its groups; with groups of the dataset's own shapes, the generic *Attributes* and *Links*
  groups go to an *Other properties* tab; property shapes that only check the data, without
  `sh:group`, `sh:order` or a term of another vocabulary than SHACL, add their rows to
  *Attributes* or *Links* and move nothing, #1737), `rd:class` (only the values of that class), `rd:hidden`, and
  `rd:over` with `rd:aggregate` (`count`, `distinct-count`, `range` or `sum` of the path's
  values on the resources `rd:over` reaches, read as rinf-describe reads them: `count` counts
  those resources, a distinct count ends with `none (n)` for the ones without a value, so it
  is a row even when none has one, and a range of only some of them ends with `(k of n)`; a
  range or sum without any value is no row; the links and the values are each read up to
  100,000 triples, and past that the row has `truncated` and the page says the summary is of
  the first ones; without a key, rows with the same path differ by `rd:over` and
  `rd:aggregate`). A property shape without `sh:path` is accepted
  when it is `sh:deactivated` or names a `dash:viewer` (a widget that reads no path of its
  own). A rinf-describe widget (`dash:viewer rd:ValidityViewer`, `rd:LrsLocationViewer`...)
  gets the values of the paths it names (`rd:begin`, `rd:end`, `rd:km`: any `rd:` term with a
  path, not a setting; up to 10 values each, read within 100,000 triples) as `widget` and
  `params` in the view; the page shows a validity as "from … until …" and other widgets'
  values by name. A widget row without `sh:path` (keyed by its `sh:name`) is shown when one
  of its paths has a value. Three widgets are drawn on the page: `rd:DocumentViewer` shows
  each value as a card with its file type, named by its `name` cell and opening its `url`
  cell (`sh:node` columns, web addresses only); `rd:ScaleBarViewer` draws a number as a bar
  against `rd:marks` ("400 Passenger train; 740 Freight train", ticked when reached), or the
  `rd:min` to `rd:max` range on `rd:scale` ("4 7"), and the view has `marks` and `scale`;
  `rd:ConceptTreeViewer` draws its values as a tree by their `broader` cells, with their
  `notation`, the page's own concept in bold (up to 32 levels; concepts that are each
  other's broader concept are drawn once; values that are not IRIs are counted below it).
  `rd:FacilitiesViewer` draws each `rd:facility` property as a tile (yes, no, not given, or
  its value), named by the property's label; those properties get no rows of their own.
  `rd:KeyFiguresViewer` draws the summary rows named in `rd:figures` as tiles, in that
  order, and the view has them as `figures`; a hidden row it names is read for it and stays
  hidden elsewhere. `rd:LrsLocationViewer` writes the values' railway location from its `km`
  and `offset` paths (`km 53+240`). `rd:StepChartViewer` draws a profile written
  `value(length),...` (a gradient profile) as a step chart along the distance, rising steps
  green and falling ones red, with `rd:unit` and `rd:lengthUnit`. `rd:LineStopsViewer` lists
  the operational points at the ends of the sections of its `rd:table` row (columns `from`,
  `to`, `start-km`, `start-offset`, `end-km`, `end-offset`) in km order, each once. `rd:RouteDiagramViewer` draws a section
  from its `start` to its `end` operational point with their km and its `length`.
  `rd:AlongLineViewer` draws a section as a strip between the km of its `rd:table` row
  (`startKm`, `startOffset`, `endKm`, `endOffset`), with the values of each `rd:markers` row
  at their km: a stretch (`start-km`... `end-offset` columns) as a band, a point (`km`,
  `offset`) as a tick, `km` with `length` in metres as a short band; what lies outside the
  section is left out, and at most 500 markers are drawn. `rd:LineProfileViewer` draws a
  line along km with a lane per `rd:lanes` column of its `rd:table` sections: numbers as
  steps (the highest of a section), other values as coloured bands (the most common), the
  operational points at the sections' ends as ticks; a section is placed by `start-km`
  (+ `start-offset`) and `end-km` or `length` (in km, unlike a marker's metres), sections
  without a km or with a span that is not a finite number of km are left out (the
  page says so), and `rd:profiles` lanes (gradient profiles) are not drawn yet.
  `rd:LinePositionViewer` shows where a kilometric post (the page's resource, found in its
  `rd:posts` row by its `km` column) is on its line: a strip over the km of the line's
  sections (`rd:table`) and posts, with the operational points as stops, the other posts as
  ticks and this one marked, then the stops on either side and how far they are.
  `rd:PlatformViewer` sketches a platform edge side-on: its `height` (a number of mm, or a
  concept labelled so) to scale against the TSI heights 550 and 760 mm, its usable `length`
  (m, not to scale) and whether it is `curved`; a height in words is written as it is.
  `rd:CrossSectionViewer` draws a track end-on, not to scale: the `gauge`, the gauging
  profile (`loadingGauge`), the contact wire from `wireMin` to `wireMax` (m) and the rail
  `inclination`. `rd:TrackLayoutViewer` draws an operational point's tracks (the row, by its
  `id` column without the start all ids share, "2" before "10") as bars with their platform
  edges (the `rd:platforms` row: `track`, `length`, `height`) and the sidings below (the
  `rd:sidings` row: `length`), platforms and sidings to their length against the longest.
  `rd:ConnectionsViewer` draws the sections that start or end at the resource (columns
  `start`, `end`, `line`, `length` in km, `wkt`) as spokes to the operational point at their
  other end: with the resource's and every section's geometry, each spoke points where its
  section goes, north up; else they are spread evenly. A table lists them clockwise from
  north. `rd:TopologyViewer` draws the net relations of the row (columns `a`, `b`,
  `navigability`, `origin-a`, `origin-b`) as a graph: the page's element marked, the others
  by how many relations away they are, arrows the way a train can pass (from the
  navigability concept's local name `Both`, `AB`, `BA`; `None` dashed), the meeting ends in
  each connection's tooltip. With the geometries of the `rd:elements` row (`wkt`, `length`)
  each element sits where its middle lies, north up; else in rings around the page's element
  (at most 200 elements and 400 relations). `rd:PositionedViewer` draws what is positioned on
  a linear element (columns `type`, `on`, `offset` in m): the points on this element as ticks
  at their offset, a lane per type (its most specific one), over the page's `length` row (else
  the furthest offset), then everything by type, with what runs over the element.
  `rd:ChangesViewer` puts parameters that apply from or until a date (columns `parameter`,
  `value`, `begin`, `end`; `xsd:date` or `dateTime`) on a time axis from today (or the first
  begin) to a year on (or the last end), with today marked and past, current and future
  periods apart. `rd:SymbolViewer` puts a small symbol beside each value by `rd:symbol`:
  `loading-gauge` (the default), `track-gauge`, `country` (a flag, from an EU authority
  country IRI), `platform-height`, `direction` (against the kilometres) and `energy-supply`
  (OpenRailwayMap's colour of "AC 25kV-50Hz", "DC 3kV"...). When the resource marks parameters
  `era:notApplicable` or `era:notYetAvailable` (RINF), they are one *Data status* row
  (`rd:DataStatusViewer`, `params` `notApplicable` and `notYetAvailable`), last on the
  overview, two folded lists by name, instead of two rows of links. rinf-describe's
  `rd:GraphViewer` (a neighbourhood graph read from ERA's endpoint) is not drawn: the page
  lists the links in and out. `rd:ParameterIndexViewer` lists every RINF parameter of the
  resource: the properties with an `era:rinfIndex` in the dataset (ERA's ontology loaded with
  the data), also those of the resources it links to that are not infrastructure elements
  (its contact line system, ETCS...; up to 100 of them, not itself), and those it marks not
  applicable or not yet available. The table lists the first 1,000 by index and is then
  `tableTruncated`.
  They are ordered by index under the resource's index root (`rd:indexRoot`, else the root
  most of them share), under the two innermost chapters of the index (the labels of the
  properties with that index), with the unit of `era:unitOfMeasure`. In the view they are the
  row's `values`, with a table of columns `index`, `value`, `on` and `status`, and hidden
  `unit`, `chapter` and `section`. A map row's `rd:context` (the section of line a track is part
  of) is drawn on the page's map, muted, under the resource's own geometries, also when it has
  none (`context` in the view); the map row itself is that map, not a row. A widget drawn here
  with nothing to draw (an along-the-line strip without the section's kilometres, a line
  profile whose sections have none), on a row with nothing else, is left out of the page, as
  rinf-describe leaves it out. Rows of
  one property with different `rd:class` (tracks, sidings) each keep their own row. A widget gets the rows it names in `rd:table`, `rd:markers`, `rd:posts`,
  `rd:platforms`, `rd:sidings` and `rd:elements` as `rows` in the view (by key; hidden ones
  are read for it and given whole, a row the page also shows is given as `{"key": ...,
  "shown": true}`, and every row of a shape has its `key`), and its literal `rd:` settings as `settings`. Table
  columns with `rd:hidden` or `dash:hidden` are read for widgets (up to 20, apart from the
  20 shown ones), marked `hidden` in the view and left off the page: hiding is presentation,
  and the view JSON still has them (access control is for row rules and graph grants). A drawn table still says when its cells were not all read, and very
  large or small numbers on a scale bar are in exponent form. Other widgets fall back to
  their values, table and named paths. With rinf-describe's `shapes/` on its Luxembourg sample,
  every one of its 237 pages has the groups and rows rinf-describe shows, in the same order;
  `RINF_DESCRIBE_DIR` runs a check of an operational point and a section of line in
  `tests/describe_pages.rs`.
- **Tables.** A row with `sh:node` shows its values as a table: one line per value (up to
  100), one column per property shape of that node shape (in `sh:order`, up to 20, without
  hidden ones, with `rd:unit` in the header), up to 10 values per cell, all read within
  100,000 triples. `?format=view` gives `columns` and `cells` (per value, per column); when the budget
  runs out, `tableTruncated` is set and the page says an empty cell may not have been read.
- **Without shapes.** The resource's other properties are rows too: under *Attributes* when
  every value is a literal, under *Links* otherwise.
- **Values.** Links show their label (`tts:labelPath` of the shapes, then `rdfs:label`,
  `skos:prefLabel`, `dcterms:title`, `schema:name`, `foaf:name`, in the browser's language),
  literals their datatype or language, a blank node its own rows (each property by its label
  or local name, as the rows above, such as `asWKT`). A row shows 100 values and
  counts the rest; the first 100,000 triples of the resource are read (the page says when there
  are more). `URIViewer` links to the IRI itself only for `http(s)` IRIs.
- **Map.** The resource's geometries (WKT or GML literals of its own, of its blank nodes, and
  of the geometries it links to by `geo:hasGeometry` or `geo:hasDefaultGeometry`, up to 20,
  not those of a property its shape hides) are drawn as an SVG at the top of the page, in the
  first geometry's CRS, with a link to OpenStreetMap at their centre and extent for
  longitude/latitude coordinates. Geometries of many points are thinned to about 50,000
  points, keeping their shape; a short ring or line keeps 4 points at least, so it stays
  visible next to a long one. With a web UI on (not `--ui none`), the page also loads
  its script `describe-map.js`, which shows the geometries on an interactive map with MapLibre
  GL JS 6.16.0 (served by the server, BSD-3-Clause) and hides
  the drawing. The map gets every geometry put in longitude/latitude (a CRS that cannot be
  leaves the drawing only), thinned to about 20,000 points. Its base map, and the Map
  page's, is OpenStreetMap's standard tiles by default, with their credit. `--map-tiles`
  (`TRIPLETRAIL_MAP_TILES`) names other XYZ raster tiles, with `--map-attribution` (HTML) for
  their credit, and `--map-tiles none` draws no base map, so the pages fetch nothing from
  elsewhere. `--map-basemap 'TITLE|URL|ATTRIBUTION'` (repeatable; `TRIPLETRAIL_MAP_BASEMAPS`,
  one per line) adds base maps the Map page's **Base map** menu offers besides it, such as
  aerial photos; the describe pages keep `--map-tiles`. A fourth field,
  `TITLE|URL|ATTRIBUTION|MAXZOOM`, gives the last zoom (0 to 24, default 19) the provider has
  tiles for: past it the map enlarges that zoom's tiles instead of asking for tiles that are
  not there. The attribution is everything after the URL, so it may hold a `|`, and only a
  last field of one or two digits is taken as the zoom (a year at the end of a credit stays
  the credit's). Each viewer's browser fetches the tiles of the place it looks at, so the tile
  server learns where the viewed resources lie: check its usage policy (OpenStreetMap's
  allows light use, not heavy or commercial traffic), and use your own tile server or `none`
  for private data. The page sends only its origin as `Referer` (`strict-origin`), as tile
  servers ask, never the resource's IRI. Without the web UI or script, the drawing stays.
- **Incoming links.** Every link to the resource, per property, with up to 20 of the resources
  they come from (the first 10,000 links are read), on the page's Incoming links tab.
- **Names.** A link to a resource, there and in every row, shows its label, else the end of its
  IRI after the last `#` or `/` (`S01`), as the web UI names it, with the whole IRI as its title
  (#1420).
- **JSON.** `?format=view` gives the view model (label, classes, groups of rows, and in
  `incoming` the links to the resource that no row shows), for a page that draws it itself.
  `reader=forms` reads the shapes for the forms reader (`tts:Reader-Forms`), as the web UI's
  **Records** page (`/$/ui/records/{ds}`) does; `reader=describe` is the default, and another
  reader a 400.

The page has no `ETag`: it also depends on the shapes, which can change without a write to the
data.

## Search by name

`GET /{ds}/search/labels?q=…` finds resources by their labels, for a search box: those of the
classes the `search` reader's shapes offer (`/$/datasets/{ds}/shapes?reader=search`; every
class with instances when the dataset has no shapes of its own) with a label holding every word
of `q`, the last as a prefix so it works while typing, case and accents aside, from the
[full-text index](full-text-search.md), which also covers the `tts:labelPath` properties of the
dataset's own shapes and pack (#2253). Labels with the fewest other words come first, then by
score.

- `class` limits the search to one class or several (comma-separated), by the REST API's
  dataset id (`Station`) or by IRI; an unknown one is a 404. Without it, a class gives at most
  5 results, so that one class with many alike labels leaves room for the others.
- `limit` is 20 by default and at most 100.
- `geometry=true` (#1669) gives only the resources with a geometry of their own (`geo:asWKT`, or
  through `geo:hasGeometry`) that the caller may read: those the `area` of a
  [search](#the-search-builder) or of the map can name by their IRI.
- Each result has `iri`, `label`, `class` and `classTitle` (the class's id and title), and the
  links `describe` (its [describe page](#describe-pages)) and `record` (its REST API record).
  The answer also lists the `classes` that can be searched.
- A caller limited to some graphs or rows finds only what it can read.

The web UI has the same search in its top bar: type a name (or press `/` to get there), pick
a result with the arrow keys and Enter, and its describe page opens. It searches the dataset
the page shows, else the one picked next to the box. In a window under 1280 px wide the box is a
magnifier icon that opens it.

### Similar resources

`GET /{ds}/search/similar?property=…&vector=[…]` (or `&iri=…`), or the same parameters as a
`POST` form for a long vector, gives the `k` resources
nearest a vector, with their scores and descriptions in JSON-LD, for retrieval (GraphRAG): see
[vector search](vector-search.md#retrieval-for-graphrag).

The Search page's **Meaning** mode (#1269, the search box's Words · Meaning switch, `"mode":
"meaning"` in the page's link, not sent to the server) asks it with the box's text or an IRI,
`k=20`, on Enter. It lists the properties with `tt:vector` values from `/{ds}/search/vectors`
(below), and the switch shows only when there are some; the filters do not apply to it. A text is turned into a vector in the browser by the user's AI service (the one set up
for the Workbench's AI tab), whose OpenAI-compatible `POST {base URL}/embeddings` gets the text,
the embedding model and the key; the server gets only the vector. The model is kept per service
in the browser's `localStorage` (`tripletrail-ui_embedding-models`).

### The search builder

The web UI's **Search** page (`/$/ui/search/{ds}`, the top bar's dataset when the path names
none) opens on the largest class's results (#1265). Its classes are tabs with their `count`
(four, the rest under **More (n)**), and a search box sets the search's `q`. A filter panel
(#1266) has a facet per property: values with their counts (`/search/values` with the facet's
own condition left out by `at`, and the number without a value from a `missing` search with
`limit=1`) whose ticks make an `is` condition or an `any` group of them (`true`/`false` for
booleans, `missing` for no value), and from/to pairs that make `between`, `ge` or `le` for numbers,
durations and clock times, and `from` and `until` for dates, with a box for a time of day beside
each day of an `xsd:dateTime`. A number may have a decimal comma; other text in a number's box is
flagged there and not searched (#2268). A number's pair has a bar chart above it (#1270,
`/search/values?buckets=12` with `at`): a click or a drag over bars sets the pair, and a failed
call only leaves the chart out. Four facets are open at first; a folded one asks nothing
until it is opened. A class with `geometry` has a **Where** facet first (#1669): a place found
with `/search/labels?geometry=true`, a typed point with a radius (`dwithin` of a `POINT`), or
pasted WKT or GeoJSON (sent as WKT), with a relation and a distance, which set `area` below. Its **Near another class** (#1678) sets `near`: a class with `geometry`, a
distance, and the facets of that class, which are asked as a search of it alone. Next
is a folded **Geometry** facet (#1680): the types of `@geometry`, with **no geometry** (`missing`)
first, and inside it **Length (m)** and **Area (m²)** when the class has lines or polygons. A
model of more than 6,000 characters in an address is asked for with `POST` forms, and the page's
link holds it behind its `#` (`#m=`). On the results' map
(#1670) the Map page's tools draw the area, and its view gives a box: once, or with **Search as I
move the map** when each movement stops. **Search this area** on the Map page and **Open on the
Map page** carry the area with its relation and distance (#1671); the Map page's link keeps a
place's name as `area-label`, for the reader only. In the page's link the area also keeps the place's name as `label`, which the page does not send. Other conditions ("Section where line contains 2") are edited under
**Other conditions**. The results follow each change (after 250 ms; an older answer is
dropped), the text and each complete condition show as chips to remove, and the search stays in
the link (`?m=`, the JSON below), so links made before keep working. The results (#1267) show
as a **Table**, as **Cards** or, for a class with `geometry` and a `map` layer, on a **Map**
(#1288: each row's geometry from the OGC API's item of the class's `map` collection; **Open on the Map page** turns
`is`, `true`/`false`, number ranges and `contains` into the Map page's link filters and `area`
into an area of its own, with `rel` and `dist`, and names the rest; for a class that has no layer of
its own, such as an umbrella class, it shows the layers of the other classes its instances have, found
with a SPARQL query for their types, and without such a layer there is no link, #1728) (the link's `view`, which the page keeps and does not send);
**Columns (n)** sets `show`, a click on a header of the name or of a `single` property sets
`sort`, and they come 50 at a time (`limit=50`, **Show 50 more** asks the next `offset`, up to
1,000,000). Each result links to its describe page and to Explore. The results' toolbar (#1268) has
**Save search** (a name for the search's model, kept per dataset in the browser's local storage
under `tripletrail-saved-searches`, listed under **Saved (n)** to open, rename or remove; the
server keeps nothing), **Copy link**, **Download ▾ CSV** (`results?f=csv` of the same model)
and **SPARQL ▾** (the search's SPARQL with a copy button, and **Open in Query**, which opens it
on the Query page). Three endpoints serve it, and programs; they read the same `search`
reader's shapes, and a limited caller sees only what it can read.

- `GET /{ds}/search/vectors` lists the properties with `tt:vector` values (#1354), the ones
  Meaning searches: `{"properties": [{"property", "label", "count"}]}`, the most values first.
  They come from the profile of what the caller may read (1,000 instances of each class), so a
  property only on untyped resources is not listed, and `count` is that sample's.
  `timeout=` asks for a shorter time than the dataset's query timeout.
- Every `/{ds}/search/…` endpoint takes `profile=` (IRIs, repeated or comma-separated, #1367):
  the classes and properties come from the shapes of those [profiles](#profiles-on-the-readers),
  and the `describe` links keep it.
- `GET /{ds}/search/graphs?class=` (a class's `id` or IRI) lists where a new record of the class
  can go (#2417), for the Records page's form and its import: `{"graphs": ["default", IRI, …],
  "proposed": …}`. `graphs` are those the caller may add to, `default` for the default graph and
  the first 1,000 named graphs. `proposed` is the graph that holds all records of the class the
  caller sees, when it may add to it; else the default graph; else the only graph it may add to;
  else it is left out. `graphs` is empty when there is nothing to choose: for a caller who may not
  write, when the default graph is not the union of all graphs, and without named graphs.
- `GET /{ds}/search/classes` answers `{"classes": [...]}`, with `"generatedShapes": false`
  beside them when the dataset shows only the classes with shapes (#1481). It lists the
  classes to search, in the order the **Records** and **Search** pages open on the first of
  (#1283): the classes a node shape of the dataset's own
  set or its pack targets (`shaped`: true) and that have instances, then the others, then
  those of OWL, RDF, RDFS, SKOS and XSD (`meta`: true); within each, the most instances
  first, then by title. Per class: `id` (the REST API's dataset id),
  `title` (the node shape's name, the one the Shapes page shows, #1284: its `rdfs:label`, else
  `sh:name`, else `skos:prefLabel`, a label without a language first, then English; else its
  `tts:key`), `class` (IRI), `shape` (#1487: the IRI of the node shape its keys come from, the
  one the Records page's **Add a column…** adds a property shape to through
  `POST /$/datasets/{ds}/shapes/edit` with `properties`), `count` of instances with an IRI (#1382: blank nodes are not
  records; `blankNodes`: true when the class has members but all are blank nodes; `graphs`, #2209: when the
  default graph has no records of the class and named graphs do, the IRIs of up to three of those), `geometry`,
  and `properties`, each with `key`, `title` (its property shape's `sh:name`: with names in
  several languages, the one for `lang=…`, or else for the first language of `Accept-Language` that it has one in, #1736),
  `path` (SPARQL), `single`, and `kind`: `text`, `number`, `year`
  (`xsd:gYear`, #1777), `boolean`, `date` (a date, a date-time or an `xsd:gYearMonth`),
  `reference` (with the `target` class's id), `iri`, `object` or `geometry` (the first step of
  the way the map draws the class's geometry, unless it links to other records: a mast's
  `onSection`, whose section the mast is drawn with, stays a `reference`, #1378, and a link to
  records of several classes an `iri`, #2208, whose values show the label of any class), and `required`
  (`sh:minCount` 1 or more in a shape that is not generated, #576: the dataset's own shapes or
  its pack's, which a write is checked against and flagged by; a generated shape's
  `sh:minCount` asks nothing of a write, so it makes no key required), `in` (#2019: the values
  that `sh:in` of such a shape allows, each with its `value` as a record gives it, an IRI for a
  resource, and a `label`: a resource's name in the reader's language, else the end of its IRI;
  where several shapes list the values of one property, those in all of the lists; left out
  above 1,000 values, for texts with a language, and for an `sh:in` inside `sh:or`; the API's
  OpenAPI definition has the same values as the key's `enum`), `inferred`: true when every
  value follows from other triples under a kept entailment (#1773), and `unit` when the
  property shape gives one (#1262: `rd:unit` as written, else `qudt:hasUnit` as a symbol such
  as `km/h`). `map` (#1378) is the OGC API collection of the class, the Map page's layer of
  it, for every caller; the Search page draws the results on a map from it. When the caller
  may write the dataset (#82), a class also has
  `writable` and `rest`, the REST API's dataset its records are written to, and each property
  `writable` (its path is one predicate or the inverse of one there); `iriTemplate` is the
  class's `tts:iriTemplate`. `collection` (#1156) is the OGC API collection of the same class
  when that API can write its geometry (its first geometry way is one predicate or two): the
  **Records** page then edits the geometry as WKT, in CRS84 or in the CRS it is stored in (#2220), with a map to draw on, reads it from
  the feature and writes it with a `PATCH` of the feature (`?dry=true` while it is edited,
  `If-Match` with the feature's ETag), after the keys. The **Records** page edits a record through these: `+ New` and
  `Edit` only for a `writable` class, a field for each `writable` key, checked with
  `?dry=true` on the REST API's writes (its `violations` shown as warnings under their fields,
  a 422's `errors` as errors) and saved with `If-Match`. A record shown of a `writable` class
  is checked the same way with no change (`PATCH {}` with `?dry=true`, #1054), and its
  `violations` are marked on the record view under their keys. Its **Edit cells** mode (#1153) edits the `writable` keys in the grid and saves them with one `POST /{ds}/api/batch` of `PATCH` operations, each with the record's ETag (read by `GET …?f=json` for the preview) as `ifMatch`; its undo is the inverse batch, under the ETags the save answered. The `count` is what a
  search of the class without conditions finds (#577): its instances in the graphs a query
  reads, the default graph or, with `--union-default-graph`, every graph; so the Records page's
  list, its grid and the OGC API's `numberMatched` agree. It is counted once per data version,
  in the background, one class after another and each for at most 60 s; the map's warm-up
  counts them, and after a write the first request waits up to a second for the new counts. A
  class not counted yet shows its last count, else the profile's `tts:instances`, which counts
  every graph; so does a class whose count fails or runs out of time.
  The list itself may lag a write by a moment too (#1466): while the shapes are the same, its
  classes and map collections are made again in the background (one at a time), as the map's
  collections are (#438), and a request waits up to a second for them; past that it answers
  those from before the write. Making them reads the whole dataset's profile, seconds on a
  large one, which a dataset written to every few minutes would otherwise make the first
  visitor after each write wait for. On a small dataset they are made within that second; on
  a large one a class a write adds shows on a request after that. A change of the shapes shows
  at once. A caller with row rules or hidden properties waits for the new ones each time, as an
  answer from before the write could show what the rules hide now. For such a caller the profile
  is brought up to date: a sample of each class is read again, and of the other instances only
  those that the write touched or that the rules now hide or show. Every instance is read again
  after a write of more than 1,000 resources, a compaction, or a change of the rules or of a kept
  entailment.
  SHACL's own classes (`sh:NodeShape` and the like) and those of saved queries are left out, and the Records page opens
  on the first class with records.
- `GET /{ds}/search/results?m=…` runs a search, given as JSON:
  `{"class": "Section", "where": [{"key": "maxSpeed", "op": "gt", "value": 120}], "show": ["lengthKm"]}`.
  At most 20 conditions, all of which must hold, and 20 extra columns. A condition can be
  a group `{"any": [condition, …]}` (1 to 10 conditions, not nested) of which at least one
  must hold. It finds the class's members with an IRI (#1382), as its count and facets do.
  The operators:
  - `exists`, `missing`: the property has a value, or none;
  - `eq`, `ne`, `lt`, `le`, `gt`, `ge` with a number, and `between` with `"10..20"` (both
    ends included). An `xsd:gYear` compares by its year (`"1900"`, `"1600..1700"`). On a key
    whose datatype is no number, such as a text or a date, they are a 422. A key of
    `xsd:time` or a duration (`xsd:duration`, `xsd:dayTimeDuration`, `xsd:yearMonthDuration`)
    takes them with such a value (`"07:30"`, `"PT24H"`, `"PT1H..PT2H"`) and compares as SPARQL
    does (#2266);
  - `contains`, `starts`: in the value's text, case aside (`contains` on a reference or IRI:
    in its IRI or in its label, #1217); `is`: the text is exactly `value`, or, for a
    reference or IRI, the value is the IRI `value`;
  - `has`: the value's text holds `value` as given, case and spaces included; `matches`: the
    value's text matches the regular expression `value` (SPARQL's `REGEX`, case-sensitive
    unless it starts with `(?i)`; one that does not compile is a 422). The Records grid's
    **Find and replace** counts what it would change with these;
  - `from`, `until`, `on`, `before`, `after`: dates and times, compared by when they are,
    whatever UTC offset each is written with; one without an offset is read at the dataset's
    `--time-offset` (#2214). The value is a moment (`2026-12-27T06:00:00Z`; the seconds and
    the offset may be left out), a day, a month (`2026-11`) or a year. A day, month or year is
    its whole span: `from` and `until` take it in, `before` and `after` leave it out, and
    `on` is within it (#2215). For a moment, `on` is within the hour, minute or second it is
    written to. A value of the data that is no date is compared as text;
  - `true`, `false`: booleans.

  A class with a geometry has three more keys (#1680), with the operators of a text or a number:

  | Key | The value, of each geometry of the resource |
  |---|---|
  | `@geometry` | its type: `Point`, `LineString`, `MultiPolygon`, …; `missing` finds the resources without a geometry |
  | `@length` | the length of a line, in metres; other geometries have none |
  | `@area` | the area of a polygon, in square metres; other geometries have none |

  Both measures are on the ellipsoid, whatever the coordinate system of the data. These keys are
  for `where` and for `/search/values`, not for `show` or `sort`, and give no column. On a class
  without a geometry they are a 422. For instance, the lines longer than a kilometre:
  `{"class": "Section", "where": [{"key": "@length", "op": "gt", "value": 1000}]}`.

  `"area"` keeps the resources whose geometry (the class's `tts:geometry` ways, as the map draws
  it) is in a relation to an area:

  | `area` | Keeps the resources whose geometry |
  |---|---|
  | `[minLon, minLat, maxLon, maxLat]`, or the same as text, `"4.3,50.8,4.4,50.9"` | meets that box, in CRS84; a box that crosses the antimeridian (`minLon > maxLon`) is two |
  | `{"geometry": …, "rel": …, "dist": …}` (#1645) | is in the relation `rel` to `geometry`: WKT (CRS84 unless it names its CRS), the IRI of a resource with a geometry, or such a box as an array |

  `rel` (`intersects` by default) and `dist` (a number of metres, with `dwithin` only) mean what
  they mean on the map ([vector tiles](#vector-tiles), "a spatial filter"), with the same limits
  and errors: a bad geometry, `rel` or `dist`, or an IRI without a geometry that the caller may read, is a 400. So is any other
  member of `area`, and `layer:{id}`, which is the map's. A class without a geometry is a 422.
  `disjoint` keeps only resources that have a geometry. For instance, the signals at most 50 m
  from a tunnel:

  ```json
  {"class": "Signal",
   "area": {"geometry": "https://example.org/rail#Tunnel7", "rel": "dwithin", "dist": 50}}
  ```

  The count, the facet counts of `/search/values` and the SPARQL of `/search/sparql`, where an IRI
  stands as the WKT it had, follow the area. The Map page's **Search this area** (in a layer's
  Filter panel) opens the Search page with the box the map shows.

  `"near"` (#1677) keeps the resources with a geometry at most `dist` metres (0 to 1,000,000)
  from a geometry of another resource: one of the class `class` that meets the conditions of
  `where`, which are those of an ordinary search on that class (none by default). For
  instance, the signals at most 50 m from an open level crossing:

  ```json
  {"class": "Signal",
   "near": {"class": "LevelCrossing", "dist": 50,
            "where": [{"key": "status", "op": "is", "value": "open"}]}}
  ```

  Distances are those of `geof:distance`, between any two geometries of the two resources. A
  resource is never near itself, also when both classes are the same. `near` goes together with
  `area` (which is about the resources found, not those they are near), `where`, `q` and `ids`,
  and the count and the facet counts of `/search/values` follow it. A class without a geometry,
  on either side, is a 422, as is a condition the class does not take; an unknown class or
  member of `near`, or a `dist` that is missing or out of range, is a 400. The caller's access
  rules hold for both classes: a resource the caller may not read brings none near it.

  The resources near another are listed once and the list is kept until the data changes, so the
  rows, the count and every facet of a search share it. What is held meanwhile stays within the
  dataset's query memory (**Query memory** above); a list that does not fit in a quarter of it, or in
  64 MiB, is a 503, and a smaller `dist` or an `area` helps. The SPARQL that `/search/sparql` and
  the answer show is plain GeoSPARQL that gives the same resources. On a store that joins every
  pair, it can take much longer for a long distance.

  `"ids": [iri, …]` (at most 1,000) keeps only those resources; an id that is not an IRI is a
  422. The Records grid's **Show them in the grid**, after a CSV import, uses it (#1494).
  As 1,000 IRIs, or a long polygon, make an address longer than most proxies take,
  `search/results`, `search/values` and `search/sparql` also take their parameters as a form
  (`POST`, `application/x-www-form-urlencoded`),
  as `search/similar` does; the Records page sends a model with `ids` that way.

  The answer has `count` (all matches), `more`, `columns` (the conditions' properties, then
  the shown ones: `key`, `title`, `kind`), `rows` and the `sparql` it ran. The rows (`limit`:
  100 by default, at most 1,000) come in label order, each with `iri`, `label`, `describe` and
  `values` by key: a number, boolean or text, or for a resource `{iri, describe, label}`. A
  condition's property with several values shows the smallest that meets it (the SPARQL
  `MIN`), so the same data always gives the same answer. A shown property that may have
  several values (no `sh:maxCount 1`) is an array of them, the first 10 (resources in label
  order, other values in their own); this holds for a condition's property that is shown too, as
  the conditions choose the resources and not their values. The row's `moreValues` says how many
  more values there are by key (`{"code": 2}`), also of a key with one value in the answer. The
  values of an array are read by a query
  of their own for the rows answered, so columns do not multiply the search's rows, and
  `sparql` leaves them out. `/search/sparql` has them joined (`GROUP_CONCAT`) instead. An unknown class is a 404; an unknown key or operator, or a
  value that does not fit, a 422.

  For the Records page (#81) a search also takes:
  - `"sort": "lengthKm"` or `{"key": "lengthKm", "desc": true}`: the rows in the order of that
    key's value (numbers as numbers, dates by when they start, durations and clock times by
    value, other values by their text, case aside; records without a value last), then by label. The key is a condition's or a shown one, and has at most one
    value (`sh:maxCount 1`), else a 422; `label` is the default.
  - `"sort": {"distance": "area"}` or `{"distance": "near"}`, with `desc` as above (#1679): the
    nearest first, by the metres from the resource to the search's `area`, or to the nearest
    resource that its `near` finds, as `geof:distance` measures them. Of a resource with several
    geometries the nearest one counts, and one in the area is at 0. Resources at the same
    distance come by label, then by IRI, so pages neither repeat nor skip rows. Each row then has
    its `distance`, and the CSV a last column `distance (m)`. A search without the `area` or the
    `near` it names is a 422.
  - `"q": "text"`: the records whose label (or IRI, when they have none) contains the text,
    case aside.
  - the `offset` parameter: the rows after the first `offset` (0 to 1,000,000), and the answer
    says `offset`. A number has all the digits it is stored with (#2270), as in the REST API; many
    JSON libraries round one of more than 15.
  - `f=csv`: the rows as CSV (`text/csv`, as a download named after the class): `iri`,
    `label`, then a column per key, a resource as its IRI and several values joined with
    ` | `. Each cell has every value that the record has, whatever the conditions, so that the
    file can be changed and imported again (#2419). `limit` is then 10,000 by default and at most (#1789); the JSON answer's `count` says
    how many rows match. A cell that a spreadsheet would run as a formula
    (starting with `=`, `+`, `-`, `@`, a tab or a carriage return, not a number) gets a `'` before it. Another `f` is a
    400.
- `GET /{ds}/search/sparql?m=…` gives the SPARQL of a search, as `application/sparql-query`.
- `GET /{ds}/search/values?m=…&key=…` suggests values for a condition: the values property
  `key` takes among the resources the search finds, most frequent first (then by value),
  each once, with `value` (its text, a number the shortest way, or the IRI with `"iri": true` and a reference's `label`) and
  `count`, the resources that have it. `at` leaves out the condition at that index of `where`
  (the one being edited); `q` keeps the values whose text, or label, contains it, case aside;
  `limit` is 20 by default and at most 100, and `more` says whether there are more. A
  geometry or embedded object has no values to list (422).
  With `buckets=N` (1 to 50, #1270) a `number` or `year` key's values come in `N` equal-width buckets
  instead, for the Search page's bar chart: `{"key", "kind", "min", "max", "total", "buckets":
  [{"from", "to", "count"}]}`, with `total` the resources with a numeric value. A bucket is
  `[from, to)`, the last `[from, to]`, and its `count` is what a `between` of it finds: a
  resource with several values counts in each bucket that holds one, so the counts sum to
  `total` when each has one value. When every value is a whole number and they span fewer
  than `N`, a bucket per value (`from` = `to`); one value, one bucket; none, `min` and `max`
  null and no buckets. `at` works as above; `q` or `limit` with it is a 400, and a key that is
  no number or year a 422. Two aggregate queries, under the request's timeout.
  `@geometry` lists the types of the geometries; `@length` and `@area` take `buckets`, and the
  answer then has their `unit`, `m` or `m2`. A resource with several geometries counts for each.

## OGC API – Features

`/{ds}/ogc` serves a dataset as [OGC API – Features](https://ogcapi.ogc.org/features/) Part 1
(conformance classes Core, GeoJSON, HTML and OpenAPI 3.0), Part 2 (CRS), Part 3
(filtering with CQL2) and Part 4 (create, replace, update and delete), so QGIS, ArcGIS,
Leaflet or OpenLayers can load its features without SPARQL, and QGIS can edit them.

```sh
curl http://localhost:7878/kg/ogc/collections
curl 'http://localhost:7878/kg/ogc/collections/Station/items?bbox=5.5,58.2,6,58.6&limit=100'
```

- **Collections** are the node shapes the `ogc-features` reader reads
  (`/$/datasets/{ds}/shapes?reader=ogc-features`): each one with an `sh:targetClass` and an
  `tts:geometry` way. Its id is the shape's `tts:key`, its title the shape's name (see
  `/{ds}/search/classes`). A shape that targets several classes gives one per class, under the
  class's local name (#1916). Generated shapes
  give one per class with a geometry; a dataset's own shapes choose the classes, their ids and
  properties, and hide one with `tts:hiddenFrom tts:Reader-OgcFeatures`.
- **Collections without a feature** are listed too, as a client may want to add the first one.
  `POST /$/datasets/{ds}/empty-collections?emptyCollections=false` leaves them out of
  `/{ds}/ogc/collections` (#2198), for a dataset whose shapes describe more classes than its
  data has. What the caller may read decides what is empty, and a collection is listed again
  after a write that gives it a feature. After a write the server looks again, in the
  background: a list asked meanwhile waits a second at most, and then has every collection.
  `/{ds}/ogc/collections/{id}` of an empty collection keeps answering, `/{ds}/ogc/api` still
  describes it, and the Map page and the tiles don't change. A caller who may read only some
  graphs never sees the collections it has no feature of, whatever the setting.
- **Features** are the class's instances. With `tts:mostSpecificOnly true` on the
  `tts:ShapeSet` of a pack or the dataset's own set (#448), an instance is left out of a
  collection of that set when it is also an instance of the class of another shown collection
  (of any layer) whose class is a proper subclass of this one's: `rdfs:subClassOf`,
  transitively, in the data the caller sees and in the shapes, read when the collections are
  made (again after each write). Mutual subclasses leave out nothing, and an instance of two
  unrelated classes stays in both. The map's tiles, facets, counts and searches and the OGC
  API's items, counts and extents all read a collection's features through one pattern, so
  they agree: `?f a <C>`, with `MINUS { ?f a ?s VALUES ?s { <D1> … } }` for the more specific
  classes. The [REST API](#rest-api-json-ld), [GraphQL](#graphql) and the
  [search builder](#the-search-builder) (and so the Records page) use the same pattern (#534),
  with their own reader's node shapes as the shown classes. Without the setting, nothing changes. `shapes check` refuses it anywhere but on the
  set. The geometry is the first way's (by `sh:order`)
  value as GeoJSON in CRS84; an instance with no value on it takes the next way's, and so on
  (#259). When the collections are made (again after each write), each later way is narrowed
  to the instances the ways before it leave without a geometry, when there are at most 1,000
  (and dropped when none of them has a value on it), so that a tile does not look for every
  instance on it. The narrowing is decided on the whole dataset: a caller who may read only
  some graphs gets a later way's geometry for those instances alone, even where an earlier
  way's geometry is in a graph it cannot read.
- **Two property shapes of one path** are one property (#2013), such as an own shape with only an
  `sh:order` beside the generated one. What the own shape says goes first; what it leaves out
  (`tts:facet`, `sh:datatype`, the unit) comes from the generated one. Two shapes with a different
  `tts:key` stay two properties, and so does a computed facet (`tts:select`).
- **A line between two features.** A geometry way with `tts:lineBetween ( A B )` in place of
  `sh:path` (two SHACL paths, each to a geometry literal) gives the straight line from the
  geometry at the end of `A` to the one at the end of `B` (`st:ST_MakeLine`), such as a
  section of line between its two operational points. The map, OGC API Features, the REST
  API and search take it for the instances that have no value on any way with
  `sh:path`, and filter on it as on any geometry. Such lines have no spatial index: the
  server reads the box of every line once per store generation (and per caller's access), in
  the background, and a tile, `bbox` or search area builds only the lines whose box meets it.
  The map's warm-up reads them and waits for them (#479), so a first window after it builds
  none it does not meet. Until the boxes of the store's latest write are read (a second per
  100,000 lines), and on a store written to without pause, a window builds every line. The boxes kept take at most
  128 MB. A window that more
  than 10,000 boxes meet (a map of a whole network at a low zoom) builds every line, about a
  second per 100,000 on a laptop; give such a class an `tts:minZoom`. A feature with several values there gets those of
  the first alternative of the path (`sh:alternativePath`) that gives it one, in the shape's
  order, so a track with a line of its own is not drawn with the longer line of the section
  it is part of (#316); of those the most detailed (most coordinates, then most digits), as
  data often holds a rounded and an exact copy; `geometries=all` gives a `GeometryCollection`
  of them all instead. Longitudes and latitudes have at most 7 decimals (about a centimetre,
  as RINF Atlas's PostGIS writes them), Web Mercator's metres 2. The properties are values
  under their `tts:key`, numbers and booleans typed, several values as an array (see
  **Properties** below). The feature id is its IRI; `…/items/{id}` takes it percent-encoded. A dataset with
  one base IRI (`--base-iri`) gives the features under it their IRI's local part as id
  (`https://data.example.org/s1` is `s1`, at `…/items/s1`); the whole IRI still finds them, and
  a feature outside the base, or whose local part is an IRI itself, keeps its IRI. In an id, `%`,
  `#` and `?` are percent-encoded (`https://example.org/rail%23LV`, #1087), so a client that
  appends the id to the items' URL as it is (QGIS) keeps the fragment; such a URL, whose `//`
  the path reads as one `/`, finds the feature too.
- **Items** take `limit` (10 by default, at most 10,000), `offset` and `bbox` (four numbers,
  or six with heights, in CRS84; `minx > maxx` crosses the antimeridian), and give a `next`
  link while there are more. The box is tested beside each way to the geometry (each
  alternative of its path), so each uses the spatial index. A page holds `limit` distinct features; with `bbox`, a feature
  is in it when any of its geometries intersects the box, and comes once. They also take the
  map's spatial filter, `area`, `rel` and `dist` ([vector tiles](#vector-tiles)), and with
  `area=layer:{id}` that collection's own filters (`{id}.{key}`). Other parameters
  are refused with `400`. Features come in the order
  the store finds them (no sort, so the first page of a large class is fast), which stays the
  same while the dataset does not change: a write between two pages can shift them.
- **Properties** (#356). By default a feature carries the collection's facets, the
  properties a map shows and filters by (computed facets too), in the shapes' order, with each
  IRI value as its label: the `rdfs:label` or `skos:prefLabel` in the reader's language (`lang`,
  else the request's `Accept-Language`, else English, as the map's facets), without what
  `tts:labelStrip` matches; an IRI without a label stays its IRI. `properties=*` (OGC API
  Features Part 6) gives every property shape's values instead, IRIs as IRIs, and
  `properties=a,b` those keys (of the property shapes or the facets), also IRIs as IRIs; an
  unknown key is refused with `400`. A collection without facets (shapes without
  `tts:facet`) gives every property by default, as `properties=*`. One feature,
  `…/items/{id}`, takes the same.
- **Property filters.** A property with an `tts:facet` in the shapes (generated shapes give
  one to properties with a few values or a range) filters the items by its key:
  `…/items?tracks=2&open=true` keeps the features with those values, compared as text (an
  IRI by its full form), and a number by its value: `rating=400` finds `400`, `400.0` and
  `4e2` (#1751). An IRI value also matches by the label the items show for it (#368):
  in the reader's language (`lang`, else `Accept-Language`, else English) and without what
  `tts:labelStrip` matches, so `country=Belgium` finds what `country=http://publications.europa.eu/resource/authority/country/BEL`
  finds, for a property with up to 10,000 IRI values. Several filters must all hold. The OpenAPI definition lists them per
  collection; a property without a facet is refused as an unknown parameter. A key that is
  also a parameter of the items (`limit`, `offset`, `bbox`, `bbox-crs`, `crs`, `datetime`,
  `geometries`, `filter`, `filter-lang`, `filter-crs`, `area`, `rel`, `dist`, `properties`, `lang`, `f`, `timeout`) is never a filter:
  give the property another `tts:key`.
- **CQL2** (Part 3). `filter` takes a CQL2 expression over the collection's queryables,
  `…/collections/{id}/queryables` (a JSON Schema): every property of the collection, typed
  from its `sh:datatype`, with its unit as `x-ogc-unit` (Part 5) when the shape gives one
  (`rd:unit`, else `qudt:hasUnit`), and `geometry`. `filter-lang` is `cql2-text` (the default) or
  `cql2-json`, and `filter-crs` the CRS of the filter's geometries (as `bbox-crs`).

  ```text
  …/items?filter=tracks > 1 AND name LIKE 'Sta%'
  …/items?filter=S_INTERSECTS(geometry, BBOX(5.5, 58.2, 6, 58.6)) AND opened >= DATE('2020-01-01')
  ```

  Read: comparisons (`=`, `<>`, `<`, `>`, `<=`, `>=`, of a property with a value or another
  property), `AND`, `OR`, `NOT`, `IS [NOT] NULL`, `[NOT] LIKE` (`%`, `_`), `[NOT] BETWEEN`,
  `[NOT] IN`, `CASEI`, `TIMESTAMP`, `DATE`, and the spatial functions `S_INTERSECTS`,
  `S_EQUALS`, `S_DISJOINT`, `S_TOUCHES`, `S_WITHIN`, `S_OVERLAPS`, `S_CROSSES` and
  `S_CONTAINS` with WKT, `BBOX` or (in JSON) GeoJSON, and the temporal functions `T_AFTER`,
  `T_BEFORE`, `T_CONTAINS`, `T_DISJOINT`, `T_DURING`, `T_EQUALS`, `T_FINISHEDBY`,
  `T_FINISHES`, `T_INTERSECTS`, `T_MEETS`, `T_METBY`, `T_OVERLAPPEDBY`, `T_OVERLAPS`,
  `T_STARTEDBY` and `T_STARTS` on instants (a property, `TIMESTAMP`, `DATE`) and
  `INTERVAL`s (`..` for an open end); as for `datetime`, a date covers its day and a value
  without a timezone is UTC. For `T_MEETS` and `T_METBY`, which ask whether two ends touch, a
  date ends at the next midnight, so `INTERVAL('2026-02-01', '2026-02-28')` meets 1 March.
  A spatial function other than `S_DISJOINT` on `geometry` and a `BBOX` or WKT, that the whole
  filter needs (not under `OR` or `NOT`), reads its candidates from the spatial index as
  `bbox` does, and tests the function on those (#881), when `filter-crs` is CRS84 (the
  default). On RINF's eight countries, the 878 running tracks in a box around Mechelen took
  4 s with `S_INTERSECTS(geometry, BBOX(…))` and now 0.03 s, as with `bbox`. The same goes for
  `area=` with WKT and any `rel` but `disjoint` and `dwithin`: `area=POLYGON(…)&rel=within`
  went from 8.6 s to 0.06 s there. Not read, and refused with `400`: arithmetic, the array
  (`A_*`) functions, `ACCENTI`, and other functions. A property is compared the way the value asks: as text against a string, as a
  number against a number, as an `xsd:dateTime` against a `TIMESTAMP`, and by its date part
  against a `DATE`. An `xsd:gYear`, which the queryables and the items give as text, compares
  with a whole number (`built BETWEEN 2000 AND 2010`) as with a quoted year. Against a `DATE` or
  a `TIMESTAMP`, a year or an `xsd:gYearMonth` is its first day, so `built >= DATE('2000-01-01')`
  keeps 2000; in the temporal functions it covers all its days. A property `IN` a list of strings matches a value by its text, whether it is
  a string, a language-tagged string or an IRI; when the property's values come only in those
  forms, they are looked up as terms (each string in each form), so a list of a thousand
  strings stays fast, and otherwise the text of each value of the collection's features is
  compared. A property may have several values: a predicate holds when some of them
  make it true, `NOT` when none does, and `IS NULL` when it has none. An unknown property is
  refused with `400`, and so is a filter longer than 64 KiB, nested deeper than 64 levels,
  with more than 200 predicates, with more than 1,000 values in its `IN` lists, or with a
  geometry of more than 1,000 vertices.
- **JSON-FG.** With `Accept: application/vnd.ogc.fg+json` (before any other JSON type) or
  `f=jsonfg`, items and features are [JSON-FG](https://docs.ogc.org/is/21-045r1/21-045r1.html)
  1.0, which is GeoJSON with more members: `conformsTo` (the Core class, also listed in
  `/conformance`) and `featureType` (the collection id) on the document, and on each feature
  `time` from its `tts:time` values (`date`, a UTC `timestamp`, or a start and end as an
  `interval`, `..` for a missing end; `null` without one). With a `crs` other than CRS84,
  `place` holds the geometry in that CRS, `geometry` the CRS84 one, and the document's
  `coordRefSys` names the CRS; otherwise `place` is `null`.
- **Time.** `datetime` keeps the features whose time meets an instant or an interval
  (`2026-02-01`, `2026-01-01T00:00:00Z/2026-03-31`, `2026-04-01/..`, `../2025-12-31`; RFC 3339
  dates or date-times, a date covering its whole day): those `?f tt:validDuring` it, by the
  validity the shapes declare ([validity](#validity)): `tts:validity`, or the property shapes
  marked with `tts:time`: `tts:Time-Instant` (it holds then), or
  `tts:Time-Start` and `tts:Time-End` (a missing start or end leaves that side open, so work
  without an end still holds). An instant meets the filter when it is in the interval, a
  start and end when the two overlap. A feature without a time (or without one that can be
  read) is kept too, as Part 1 asks (requirement 26 C). `tt:validAt`, `tt:validDuring` and the
  map's tiles and facets leave it out: they ask what is valid then, and nothing says that such a
  feature is. So a map can count fewer features than `numberMatched` does. Values and
  bounds without a timezone are read at the dataset's `--time-offset` (UTC by default; RFC
  3339 asks for one in `datetime`), and a date with a timezone covers its day in that timezone.
  JSON-FG's `time` and the temporal extent read the `tts:time` marks: those of the collection's
  shape or, when it has none, of the other shapes of its class. Generated shapes mark no
  time. `datetime` then keeps every feature, as Part 1 asks for features without a time
  (requirement 26 C), and the client is told: the collection's `description` ends with a sentence
  on it, and the items carry the header `TripleTrail-Ignored: datetime`. To filter, add
  `tts:validity` or `tts:time` to the dataset's own shapes, for example in a file of their own:

  ```turtle
  <urn:tripletrail:shape:http%3A%2F%2Fexample.com%2FWork:http%3A%2F%2Fexample.com%2Ffrom>
      tts:time tts:Time-Start .
  ```
- **Coordinate systems** (Part 2, CRS): `crs` gives the geometries of items and features in
  CRS84 (the default), EPSG:4326 (latitude first, as EPSG defines it) or EPSG:3857 (Web
  Mercator metres), named by their IRI (`http://www.opengis.net/def/crs/EPSG/0/3857`), and the
  answer says which in `Content-Crs`. `bbox-crs` does the same for `bbox`. Other CRSs are
  refused with `400`. `storageCrs` names the system the collection's geometries are kept in when
  they are all in one of these three; it is left out when they are in another (Part 2 allows
  only the CRSs of `crs` there) or in several, and until the geometries were read (as
  `extent`). One feature (`…/items/{id}`) is also given in the CRS that its geometry is stored in
  (#2220): a `GET` names it in the header `TripleTrail-Stored-Crs` when it is not CRS84, `crs` with
  that IRI gives the coordinates as they are in the data, in the CRS's axis order, and a `PUT` or
  `PATCH` with it in `Content-Crs` stores the numbers given, without a conversion (`422` when they
  lie outside the area of that CRS). A feature with several geometries, or with a 3-D form
  that GeoJSON can't hold, has no such header. A feature without a geometry has the header with
  the CRS that all the geometries of its class are in (those the caller may read), and an
  `OPTIONS` on the items gives it for a new feature, to a caller who may add one; a `POST`, `PUT`
  or `PATCH` with it in `Content-Crs` then stores the numbers given (#2517). There is no header
  when the class is in CRS84, in several CRSs or without geometries, nor on a CORS preflight.
- **Extents.** A collection gives `extent.spatial` (the box around its geometries in CRS84, so
  literals in different CRSs add up; a projected geometry's box holds its edges, which are arcs
  in longitude and latitude, and is a little wider, by about 10 cm; empty geometries and ones
  in a CRS that cannot be converted are left out) and, with `tts:time`, `extent.temporal`
  (the earliest start or instant to the latest end or instant; its end is open when a feature has a
  start and no end, its beginning when one has an end and no start), so QGIS can zoom to a layer.
  An open one also has `tripletrail:known`: the earliest and the latest time that any feature has. They read every geometry of the class, so they are
  made in the background when the data or shapes change: the first answer waits up to 250 ms
  for them and goes without the ones not made yet, or with those of the last finished fill (an
  older data version) while the new ones are made, so a dataset under steady writes keeps its
  boxes. A fill for an older version stops when a newer one starts. The fill parses geometries
  without the geometry cache, so it does not grow memory. The HTML page of a collection shows
  them.
- **Conformance.** The OGC test suite (Team Engine, `ogccite/ets-ogcapi-features10`) passes
  with no failures (567 tests).
- **`numberMatched`** (#317): every items page says how many features match in all. The
  last page knows it from its own rows. A page without filters takes the number from a
  count kept for the collection until the next write; the warm-up makes these counts as the
  dataset opens. A filtered page (`bbox`, properties, `datetime`, `area`, `filter`) is counted
  next to the reading of its geometries and properties, within 2 s (or the dataset's
  timeout, if shorter). A count that takes longer is left out of the page, as OGC API
  Features allows.
- **Paging.** `limit` and `offset` page the items. A filtered page (`bbox`, properties,
  `datetime`, `area`, `filter`) is in the order of the features' IRIs, so paging with `offset`
  gives each matching feature once (#592). A page without filters keeps the store's order,
  which is the same from page to page. From `offset=1000` on, a page without filters is a
  slice of the collection's features in that order, read once per data version and kept
  (#882): a page deep in the collection no longer skips the features before it one by one.
  On RINF's eight countries, `running-track` items at `offset=250000` went from 1.7 s to
  0.06 s (0.04 s at `offset=1000`), so following `next` links through a whole collection
  takes time in proportion to its size. The first deep page of a version reads the whole
  order (2 s for those 289,000 tracks). A collection of more than 1,000,000 features is not
  kept and pages with `OFFSET` as before, and a new order that would bring the kept ones past
  2,000,000 features together takes their place; the kept orders count in the dataset's `mapCaches` and go first under memory
  pressure, after the tiles and feature lists (`ogcItemOrders` in the log).
- **`/{ds}/ogc/api`** is an OpenAPI 3.0 definition with a path per collection, and
  `/{ds}/ogc/conformance` lists the conformance classes, with the two of Part 4 only for a
  caller who may do every write (#2199). The definition lists every parameter the items
  and one feature take (with `properties` as an array of the collection's keys or `*`, `lang`,
  `timeout`, `f`, and `area`, `rel` and `dist` for the items, #367) and their `400`; the
  `{id}.{key}` filters of an `area=layer:{id}` are the other collection's and are not listed. For a
  caller who may write a collection (the writes `OPTIONS` allows them, see Writes below), it
  also lists that collection's Part 4 operations (#1429): `POST` on the items, `PUT`, `PATCH`
  and `DELETE` on a feature, with their GeoJSON (or merge patch) bodies, `dry`, `timeout`,
  `If-Match`, `Content-Crs` and answers; a reader's definition has the reads only, and that of
  a caller who may only add has `POST` and `PATCH`. Queries run
  under the dataset's limits and timeout, like any other read.
- **Errors** (#659). A 4xx is `application/problem+json` (RFC 9457): `type` (`about:blank`),
  `title` (the status's name), `status` and `detail`, such as `No collection Nope` or
  `No feature nope`. The definition lists the statuses each path gives: `400`, `406` for an
  `f` the resource does not answer in, and `404` for one feature; a write's `404` names the
  feature as a GET's does, its IRI decoded (`No feature https://example.org/rail#NOPE in
  Station`, #1429).
- **HTML.** Every resource is also a page: with `f=html`, or without `f` for a client whose
  `Accept` names HTML before any JSON type (a browser), so `http://localhost:7878/kg/ogc` can
  be browsed. A page is made from the JSON document of the same resource and links back to
  it (`f=json`). Items and features show a table of their properties and an SVG sketch of
  their geometries, each one a link to its feature. A page of items says which features of
  how many it shows ("Features 3–4 of 5", when the count is known) and links the previous
  and the next page (#371). The JSON documents link their page as
  `rel=alternate`. `f=json` (or `geojson` for items and features) always gives JSON.
- **Writes** (Part 4, #1087). `POST …/collections/{c}/items` adds a feature (201, `Location`);
  `PUT …/items/{id}` replaces one (a property it leaves out loses its values), `PATCH` changes
  the members it sends (JSON Merge Patch: `null` removes a property; a `geometry` replaces the
  feature's) and `DELETE` removes it (204). `OPTIONS` on the items or a feature answers `Allow`
  with the methods the caller may use: the writes only when the caller may write the dataset
  (`--update-token`, or a policy that lets them write a graph), the dataset is not read-only,
  no row rules apply to the caller and the class is in the REST API. A caller who may only add
  (`sg:appendAllGraphs`, `sg:appendGraph`) gets `POST` and `PATCH`, which can add a value, and
  neither `PUT` nor `DELETE` (#2199). An `OPTIONS` that cannot be
  answered for the caller (a CORS preflight, without credentials) offers the reads. A write is
  a write of the [REST API](#rest-api-json-ld) on the record of the same class: each property is
  the REST key of the same path (one whose path is not one predicate, or its inverse, is
  read-only: 422; the queryables mark it `"readOnly": true`, as they do every property of a
  class the REST API does not have, so QGIS neither offers it for editing nor sends it, #1097),
  and the write has the same access checks, shape checks
  (`TripleTrail-Violations`), audit log and `dry=true`. A property whose value is what the
  feature shows now, with `properties=*` or with its facets (an IRI as its label), is not
  written, and a `PUT` of the facets alone leaves the other properties as they are. A text for a
  `rdf:langString` key that the property already has keeps its language; a new one takes the
  property's language when it has one (none when it has no text), and is refused (422) when it
  has texts in several languages, which the REST API writes by language. The geometry is written
  through the collection's first geometry way when it is one predicate or two (`P1/P2`, such as
  `geo:hasGeometry/geo:asWKT`): into the feature's existing geometry node, else a new blank
  node, as a `geo:wktLiteral` in the CRS of the literal it replaces. A feature
  without one gets the CRS that all the geometries of its class are in (those the caller may
  read, on this way), or CRS84 when they are in several or there are none. A geometry that CRS
  cannot hold, or a CRS that TripleTrail cannot convert to, is refused with 422 and the CRS's
  name.
  A geometry the same as the feature's to 1.5e-7 degrees is not written again. `Content-Crs`
  gives the body's CRS: CRS84 (default), EPSG:4326, EPSG:3857 or the
  one the feature is stored in (for a new one, or one without a geometry, the one its class is
  in), whose coordinates are then stored as given. A position whose longitude is not between
  -180 and 180, or latitude between -90 and 90, in that CRS is refused with `422`, which names the
  value, also with `dry=true` (#2646): metres sent without `Content-Crs`, for instance. Only a
  geometry that the feature has already is left as it is. A write answers the feature as
  it is now, in that CRS, with its `ETag`.
- **`ETag`** (#1087). A feature (`…/items/{id}`) has an `ETag` made from its properties and its
  geometry in CRS84, whatever the representation asked for. `PUT`, `PATCH` and `DELETE` with
  `If-Match` and an older tag are refused with 412; the tag is checked while the dataset's REST
  writes wait their turn, so two editors cannot both write over the same version.

### Vector tiles

`/{ds}/tiles/{collection}/{z}/{x}/{y}.mvt` answers a Mapbox Vector Tile (Web Mercator, the
XYZ scheme of MapLibre, OpenLayers, Leaflet and QGIS's "Vector Tiles" source) with one layer,
named by the collection's id; `all` instead of a collection gives a layer per collection.

```text
https://tripletrail.example.org/kg/tiles/all/{z}/{x}/{y}.mvt
```

- A request of the map (`/{ds}/tiles/…`, tiles, facets, feature lists, search) or of the OGC
  API (`/{ds}/ogc/…`) runs for at most `--map-timeout` seconds (`TRIPLETRAIL_MAP_TIMEOUT`, 60 by
  default, 0 for no limit), all its queries together, and, on Linux, stops as soon as its
  client closes the connection (#878): it then answers `503` (`The request ran past the map's time limit`),
  and nothing it counted is kept, so the next request counts it again. `--timeout` still bounds
  each of its queries. Every connection is watched, also under the server's own TLS
  (`--tls-cert`), whose relay closes the server's side when the client leaves; behind a reverse
  proxy, the request stops when the proxy closes its connection to the server, which nginx and
  Caddy do when their client leaves. A client that closes only its sending side and still waits
  for the answer is taken for one that left, as nginx does; browsers, curl and QGIS do not do
  that. Queries of the other services stop the same way (see `--timeout`). On other systems only the time limit applies. A facet index such a request makes, or
  waits for while another request makes it, is not stopped with it: it is made for every
  request, within its own time (`--timeout`, or 60 seconds), and the request holds its worker
  thread until it is ready, also after its client left. Before, a slow request ran to its end
  with no client left, and a few reloads of a slow map page took every worker thread.
- The queries of map and OGC API requests take turns: at most one per core the process sees (its
  CPU limit in a container) runs at once in the whole server, and the others wait for their turn,
  at most until their request's time limit, its client leaving, or their own `--timeout` (then
  `503`, `The server's map queries are all busy: ask again shortly`, with `Retry-After: 1`). A
  facet index build or a warm-up does not wait. Such a query can hold memory its `--query-memory`
  share does not count (the box and path tests of a filter that the facet index cannot answer),
  and a map panned with a filter asked for over a hundred at once (#1544). Facet filters (values,
  ranges, `.missing`) with a `bbox`, graphs or neither are tested in the collection's facet index,
  as tiles test them, so such counts run no query once the index is made.
- The layers are the collections the `map` reader reads (`?reader=map` on the shapes), as for
  the OGC API but with the map's choices: a collection with `tts:minZoom` is left out of
  tiles below that zoom (generated shapes give 10 from 5,000 instances and 12 from 50,000).
- `all` takes `collection=ID`, repeated, for a tile of only those layers (in the map's order,
  as `all` has them), and `allZoom=ID`, repeated, to draw those collections at every zoom,
  ignoring their `tts:minZoom` in this request (#444). An `allZoom` collection has to be one
  of those asked for, or any when none are; a name that is no collection, or an `allZoom`
  outside the ones asked for, is `400` and names it. Layer tiles are cached per collection
  and are the same whichever layers a request picks, so the two only choose which kept
  layers make up the answer; without them a tile is the one `all` always gave. A collection
  drawn far below its `tts:minZoom` can hit the 200,000-feature limit below.
- Each feature has one geometry (of the first alternative with one, the most detailed, as in
  the items), clipped to the tile
  with a 64-unit buffer in a 4096 extent, and its IRI as the attribute `iri`. Below zoom 14,
  lines and polygons are simplified to one tile unit (Douglas–Peucker), so low zooms carry
  no detail they cannot show.
- Below zoom 8, a layer of more than 1,000 features in one tile is generalised, as RINF Atlas
  does (#92): a 512 extent (and an 8-unit buffer) instead of 4096, and one feature per
  position, the one drawn on top (the last by IRI). Lines and polygons smaller than a unit are
  left out. Such a layer's features carry no `iri`: each has the MVT feature id instead, a
  number made from its IRI (the low 40 bits of its 64-bit FNV-1a hash, the same in every store
  and version), which `/{ds}/tiles/iris/{collection}?id=N&id=M` turns back into IRIs (#261).
  On RINF's eight countries this takes nine z6 tiles of every class around Brussels from
  2,481 KB to 756 KB (RINF Atlas 1,019 KB). A layer of fewer features keeps them all below
  zoom 8, with `iri`.
- From zoom 8 to 12, a feature smaller than a screen pixel (its box under 16 of the 4096 units
  a side: every point, and the lines and polygons that small) shares its pixel with the other
  small features of its layer there (#597), as tile generators reduce what cannot be told
  apart on screen: one of them is sent, the one drawn on top (the last by IRI), with its
  number instead of `iri`, as below zoom 8. Features a pixel or larger are all sent, with
  `iri`. From zoom 13 every feature is sent with `iri`. A node shape's `tts:mergeBelow` (an
  integer from 0 to 24) moves that zoom for its collection: `tts:mergeBelow 0` sends every
  feature at every zoom from 8 on. On RINF's eight countries the
  z9 tile over Paris goes from 5,857 features in 395 KB to 4,106 in 201 KB, and nine tiles
  of every class around Paris, Frankfurt, Brussels and Zurich from zoom 8 to 12 take 30% to
  73% fewer bytes.
- The layers of an `all` tile that are drawn from the map's index are drawn at once, on the
  `--query-threads` pool, the largest first, when there are two or more of them with 5,000 or
  more features near the tile in all (#922); a tile with fewer is drawn on its request's
  thread. The bytes are the same either way, and `--query-threads 1` draws them one at a
  time. On RINF's eight countries, with no tile cache, the p95 of the z5 tiles of every class
  fell from 39 ms to 26 ms and of the z6 tiles from 22 ms to 17 ms (four cores).
- A client whose `Accept-Encoding` takes gzip gets tiles gzipped (level 3; level 5 for an
  answer of a megabyte or more, such as a page of features), as it does the
  styles, facets, counts and searches under `/{ds}/tiles/` and every answer of the OGC API
  (`/{ds}/ogc/`); answers under 1 KB and streamed ones go as they are, and these answers say
  `Vary: Accept-Encoding`. On RINF's eight countries the nine tiles of every class around
  Brussels come to 401 KB at z6, 113 KB at z9 and 34 KB at z12 (RINF Atlas, gzipped too: 431,
  228 and 82 KB). A page of the 7,281 running tracks in a box around Vienna takes 3.9 s and
  5.4 MB (RINF Atlas: 3.8 s and 5.4 MB).
- Collections that read their geometry through the same path are fetched with one query
  (the spatial index is asked once per tile), and those queries run on up to four threads.
- Tiles are kept in memory, 256 MiB at most per dataset (least recently used out first,
  #595; a layer tile over 4 MiB is not kept), with each gzipped answer as it was sent, so a
  repeat gzipped request is a lookup too. They are kept per store generation and version of the
  dataset's shapes: the first write or shapes change after a tile was made gives a new one. The
  collections are kept the same way, so a cached tile is a lookup; after a write, the
  collections made before it are used while new ones are made in the background (making them
  profiles the data), so the lists of collections and the style wait up to a second for a class that a write
  adds or removes (#2280); if making them takes longer, it shows up a moment later. Until the warm-up after a
  write has brought a collection's facet index up to date, its tiles are drawn from the index of
  the data before the write, with no query (#870), when the collection reads what it read then:
  the write shows in the tiles a few seconds late after a small write, rather than every layer
  of every tile taking a query, and only once the warm-up ends after a write the index cannot
  follow (a bulk load, `rdfs:subClassOf` and the like) or one whose index would pass the
  indexes' memory budget. Such an answer is not kept and has no `ETag`, and the first one starts
  that warm-up. A limited caller's tiles (graph grants, row policies) are never drawn from the
  index before a write: the warm-up brings only the default view's up to date. Once the index is
  up to date, tiles are drawn from it and kept for the new data, filtered, coloured or with
  `prop.` too, also before the collections are made again; the extents follow the collections
  they were made for. A write leaves the tiles it did not change (#596): once the warm-up has brought a collection's facet index up to date
  from it, the collection's unfiltered tiles whose box meets none of the features the write
  changed (their boxes before and after it) are carried over to the new data, with the
  gzipped answer of that layer alone, and answer while the collections are made again and
  after. A write that makes the index whole instead (a bulk load, a blank node,
  `rdfs:subClassOf` and the like) or a change of the shapes still gives new tiles, as do
  filtered tiles, a limited caller's tiles and the `all` answers (made again from the layer
  tiles carried). With 130,000 stations, the 64 z12 tiles over a dense area load in 0.15 s
  after a write elsewhere, instead of 1.5 to 1.6 s (debug build). A layer with more than 200,000 features
  in one tile, drawn from its facet index, is thinned instead of refused (#597): one feature
  per pixel by the centre of its box, the last there, then per two pixels and so on until they
  fit, so they spread over the whole tile. A layer read with its query (filtered by a facet the
  index does not hold, or before the warm-up made the index) is still refused with `413`: its
  rows come in no order, so the ones read first would be one part of the tile. The facet index
  finds up to 3.2 million features near a tile; past that the layer is read with its query
  too. Zoom in, or set an `tts:minZoom`, to see every one. The tile builds of a
  dataset hold at most a budget at once (#633): 1 GiB, or a quarter of its `maxMemory` when
  that is less. A build takes its part as it goes, and gives it back when done: the WKT it
  keeps of its query's rows, taken in steps of 1 MiB (at most an eighth of the budget) as the
  rows are read, so a build past the budget stops reading at once; then about 48 bytes a
  point of the geometries it draws (projected, then clipped and simplified) before it draws
  each layer. The query's own working memory is under the query limits, not this budget. A build that alone needs more than the budget is
  refused with `413` and the bytes it needed; one that fits but finds the rest held by other
  builds gets `503`, to ask again. A tile under the budget is the same as without one.
- A tile answer has a weak `ETag` (#595), made from the data version, the caller's grants,
  the layer, the tile and every query parameter (in any order), with `Cache-Control: no-cache`
  unless it may be kept (below).
  A request whose `If-None-Match` names it gets `304` with no body, before any tile is looked
  up or drawn, so a browser or a proxy in front revalidates its tiles cheaply. A caller who
  reads only some graphs or rows gets `private, no-cache` and a tag of the answer's bytes, as
  the data version would tell it when hidden data changed: its `304` comes after the tiles are
  taken from the cache, and saves the sending. After a write the tag changes
  (and while the collections are made again the tiles have none). A restart or a new server
  version gives new tags too. A tile drawn again, after a restart or on another server of the
  same version and data, has the same bytes (#911).
- The tile version (#869) names the data a tile shows: 16 hex digits of a hash of the server's
  version, the dataset's attach, its data version and the loads of the access configuration,
  so a write, a shapes change, a restart (whose generations may start again) or a reload of
  `--auth-config` gives a new one. `style.json` gives it as `metadata."tripletrail:tileVersion"`
  and in its tile URL, `…/all/{z}/{x}/{y}.mvt?v={token}` (a preview's style has none). `v` is no
  filter, nor a facet's bare `{key}=value`: a tile asked with it has the bytes of one asked
  without; it is part of the tag. A client that builds its own tile URLs takes the token from
  the style or the endpoint below, and adds its filters after it with `&`.
  `GET /{ds}/tiles/version` answers `{"tileVersion": …, "dataVersion": …, "tilesBehind": …}`
  (`dataVersion` as in the style), `Cache-Control: no-cache`, with the token as its `ETag`, so a
  page that checks it gets `304` until the data changes. `tilesBehind` is `true` while a tile may
  still be drawn from the data before the last write, until the map's indexes are brought up to
  date (under a second after a small write): a page that asked its tiles meanwhile asks them once
  more when it is `false` (the `ETag` ends in `-behind` until then). It reads the data version only, not the collections, so
  it stays quick while they are made again after a write. The style's, facets' (`/tiles/facets`
  and `/tiles/facets/{collection}`) and search's answers carry the token in the header
  `TripleTrail-Tile-Version` too (exposed to other origins by CORS). Both are `null` or left out
  for a store that keeps no generation.
- A tile asked with the current tile version (`v=`, as the style's URL has it) may be kept
  without asking again for `--tile-max-age` seconds (`TRIPLETRAIL_TILE_MAX_AGE`, 3600 by
  default; DR 0014), when its answer has the data version's tag: the caller reads every graph
  and row, and the tile is of the data as it is (not while the collections are made again
  after a write, nor drawn from the index before it, nor a preview). An anonymous caller's
  answer says `Cache-Control: public, max-age=N, immutable`, so a CDN or proxy in front keeps
  it too; a signed-in caller's says `private, max-age=N, immutable`, for the browser alone, as
  a shared cache would hand it to whoever asks the same URL. Every other answer is asked
  again each time, as above: one without `v` or with another one (`no-cache`), and any answer
  to a caller limited to some graphs or rows (`private, no-cache`, never kept by a shared
  cache). Its `304` says the same as its `200`. `--tile-max-age 0` sends `no-cache` on every
  tile; the version, its endpoint and header stay. A kept URL is never stale, as a write gives
  new URLs; `N` only bounds how long a client that never looks at the version shows older
  data. Tightening access does not reach copies already made: tiles an anonymous caller got
  before a reload limited anonymous access stay in shared caches and browsers for at most
  `N` (the reload gives a new version, so pages move off them). Purge the CDN after
  tightening access, or run with `--tile-max-age 0` where that window matters.
- The web UI's Map page asks `/{ds}/tiles/version` every 30 seconds while it is visible and
  when it shows again, takes the `TripleTrail-Tile-Version` of its style, facets and search
  answers, and on a new version moves its tiles to it (#869), once more when `tilesBehind` ends.
  Its Refresh button, and the interval of the link's `refresh` (5, 30 or 60 seconds; off without
  it), also load the counts, the Overview and the open feature again (#2070).
- When several requests ask for the same tile answer at once, one draws it and the others
  wait for it (up to their timeout, at most 2 minutes), then answer from the cache (#595).
  `/$/stats/{name}` counts the layer tiles drawn by query as `mapTilesMade`.
- An empty tile is `200` with an empty body.

`/{ds}/tiles/style.json` is a [MapLibre style](https://maplibre.org/maplibre-style-spec/) of the
dataset, the one the web UI's Map page draws:

- One vector source, `tripletrail`, of the `all` tiles (fetched up to zoom 16, deeper zooms
  enlarge those: a unit of a zoom 16 tile is 15 cm or less, half a pixel at zoom 18), and the `--map-tiles` base map under it when the server has one, or a plain
  background.
- Three layers per collection, `{id}-fill`, `{id}-line` and `{id}-point`, filtered by geometry
  type, in the collection's `tts:color` (generated shapes give each class one; others take the
  next of the same palette of 24), from its `tts:minZoom`. Areas are drawn first and points last,
  so nothing hides what is smaller. Within each, classes are drawn by their shape's
  `tts:drawOrder` (an integer, default 0, higher on top), then those with more instances
  first, so a few stations are not hidden under thousands of track sections.
  The legend lists them by their node shape's `sh:order`, then by title, and last those whose
  class the profile did not find in the data.
- Each layer's `metadata."tripletrail:completeFrom"` is the zoom from which its tiles send
  every feature with `iri` (#597): the collection's `tts:mergeBelow` (13 without one), or its
  `tts:minZoom` when higher. Below it a click on a small feature finds one of those in its
  pixel.
- `metadata."tripletrail:collections"` lists the collections for a legend: `id`, `title`,
  `description`, `class`, `color`, `minZoom`, `instances` (from the profile) and `time`
  (`true` when its shapes mark a `tts:time`, which `datetime` filters on).
- `metadata."tripletrail:dataVersion"` is the data version the map shows, for citing it: the
  store's write generation, and with the dataset's own shapes `-` and their version. A write or
  a shapes change gives a new one. Stores that keep no generation leave it out.
- `metadata."tripletrail:idBase"` is the base IRI that the ids of the OGC API's items are
  relative to, when the dataset has exactly one `--base-iri` (#1635).
- `metadata."tripletrail:tileVersion"` is the tile version the style's tile URL carries as
  `?v=` (#869, see the tiles above).
- `metadata."tripletrail:generatedShapes"` is `false` when the dataset shows only the classes
  with shapes (#1481), so the Map page can explain an empty layer list; it is left out otherwise.
- `metadata."tripletrail:views"`, when the shapes have map views (`tts:MapView` not
  `sh:deactivated`), lists them by `sh:order`, then by title: `key`, `title`, `description`,
  the `collections` each shows, and the `filters` (`{id: {key: [values] | {"min", "max"}}}`)
  and `colors` (`{id: key}`) it sets, as the tiles take them, and the `facets` its filter
  panel lists first (`{id: [key]}`, also of a collection it hides, for when it is shown). A filter or colour on a facet a
  collection lacks is left out for it, and a view shows only the collections the caller
  sees: one that shows none is not listed. The Map page offers them in a **View** list above
  its layers and keeps the one picked in its link (`view={key}`).
- `metadata."tripletrail:basemaps"` lists the base maps the Map page lets viewers switch
  between: the server's `--map-tiles` first (`key` `map`, titled OpenStreetMap for its tiles,
  else Base map), then each `--map-basemap` (`basemap-1`, `basemap-2`…), with `key`, `title`,
  `tiles`, `attribution` and `maxzoom` (the last zoom of its tiles: 19 for `--map-tiles`, the
  base map's own for the others); empty without any.

The Map page draws this style with buttons of its own: an eye per layer to show or hide it
(and **Show all**/**Hide all**), a magnifier on a layer that is not drawn at this zoom, which
zooms in to its `minZoom`, and a funnel that opens its filters, with the number of filters
on. On the map, under the zoom buttons: **Zoom to all the data** (the collections' extents
from the OGC API), the **Base map** menu (the base maps above, the first also in grey, and
none), **Tools**, **Time**, **Export**, **Cite this map** and **Fullscreen**, which takes the
layer list and the detail panel along. **Time** (`/$/ui/core/map-share.js`, #37), shown when a
collection has a `tts:time`, sets `datetime` from two sliders over the span of the
collections' temporal extents (an open end up to today, and an open side at least as far as the
times that are known), or from dates typed; it goes into the
page's link and the tiles', facets' and OGC API links' requests. **Export** downloads the map as
a PNG with a title, a scale bar, a north arrow, the legend of the layers shown and a credit line
(the base map's attribution, the dataset, its data version, the time and the day). **Cite this
map** gives a text with the dataset, its data version, the day, the page's link, the time, and
per layer shown its OGC API items and the SPARQL of its features under the filters (`query` of
its facet counts).
**Tools** (`/$/ui/tools/map-tools.js`, #33) draws an area every layer is filtered by (a rectangle
or polygon as a `POLYGON`, a circle as its centre with `rel=dwithin` and its radius as
`dist`, a corridor as a `LINESTRING` with `rel=dwithin`, or the geometry of the feature open
in the detail panel by its IRI, with **Filter by it**, or the features of another layer as its
filters keep them, `layer:{id}`), with a relation picked from those of
`rel`; the area goes into the page's link and into the tiles', facets' and OGC API links'
requests as `area`, `rel` and `dist` ([vector tiles](#vector-tiles)). It also
measures lengths (each leg's length and bearing) and areas with perimeter, on the sphere, and
shows or copies the coordinates under the pointer, in CRS84 and in an EPSG code the viewer
types (transformed by `geof:transform` through `/{ds}/sparql`, with the page's headers). The feature
open in the detail panel is outlined: an area with a light fill and an edge, a line with a
light band and an edge on both sides, a point with a ring. The base map picked goes in the
page's link (`basemap={key}`, left out for the default) and is remembered in the browser for
links without one. With `--map-tiles none` the page starts without a base map, and draws one
only when a viewer picks it.

#### Previews of proposed shapes

`POST /{ds}/tiles/preview` (#146) draws the dataset with shape files that are not its own yet,
for the Workbench's **Preview on map**. The body is one Turtle file (`text/turtle`) or JSON
`{"files":[{"name":"stations.ttl","text":"…"}]}`; the files take the place of the dataset's own
shapes, over its packs and the generated ones, as a promote would. It needs read access only,
and answers `201` with `{"id": …, "style": "…/tiles/preview/{id}/style.json"}`:

- `/{ds}/tiles/preview/{id}/` serves `style.json`, tiles, `search` and `facets` as above, with
  those shapes, and `/{ds}/describe?iri=…&preview={id}` a describe page. `preview={id}` on
  `/{ds}/search/…` and on reads of `/{ds}/api/…` (OpenAPI definition included) answers with
  the preview's shapes too; a write with it is `400`. The UI's Search page and the REST API's
  docs page take `?preview={id}` and pass it on. Rows the caller may not read are left out as in the dataset's own tiles.
- Files that do not load are `422` with what is wrong, a body over 4 MiB is `413`, and an
  unknown or expired id is `404`.
- The id is 128 random bits. A preview is kept in memory for an hour, 64 at most (the oldest
  go first), and belongs to its dataset.

Facets (#139) count and filter a collection's features by its property shapes with an
`tts:facet`: `tts:Facet-Values` by values (generated shapes give it to code lists),
`tts:Facet-Range` by a range (numbers and dates) and `tts:Facet-Text` by text the values
contain (generated for other plain and language-tagged strings, such as names):

- `/{ds}/tiles/facets/{collection}` answers the number of features the filters keep
  (`features`; only those with a geometry, which the map draws and the OGC API serves; one whose
  geometry is empty or cannot be read counts here too, though nothing is drawn of it), those
  without a geometry under the same filters (`unlocated`, #445; `null` with a `bbox` or `area`
  filter, which keeps only features with a geometry: ask without it to count them), and per facet its 50 most frequent values (`value`, the IRI or text; `label`,
  from `rdfs:label` or `skos:prefLabel`: the one in the request's language, `lang=…` or else
  the first of `Accept-Language` it has one in (#2058), then English, then one without a language, then any, without
  what the shapes' `tts:labelStrip` matches (#260); `count`; the facet's `title` is its shape's
  `sh:name` in the same language, #1736; values with the same text, such as `160` and `"160"`, are one, as they are to the
  filters, with their counts added up), with `more` when it has others, and
  `boolean: true` when all of them are `xsd:boolean`, which the map shows as "yes" and "no" (#1636). A range
  of years (`xsd:gYear`) has `year: true`, so that its numbers are written as 2004 and not 2,004 (#2210). A facet's
  counts are under the filters of the other facets only, so they show what choosing another of
  its values gives. A range facet instead has `range: true` and the `min` and `max` of its
  numbers, with `count`, the features that have any value, `withValue`, the features that have a
  number (#590; a feature whose values are no number is in `count` only), `unit` (the symbol
  of its property shape's `qudt:hasUnit`, such as `km/h`) and `classes` (its
  `tts:colorClasses`: `upTo` and `label` each, low to high, the last `upTo` null) when it has
  them, each with its `count`: the features whose highest number is in that class (above the
  `upTo` before it, up to its own), under the other facets' filters as `min` and `max` are, so
  that the counts add up to `withValue`. `bins=N` (2 to 50; another value is `400`) gives each
  range facet without colour classes `N` classes of even width from `min` to `max`, `label`
  null, counted the same way. Text, a literal that its datatype does not allow and `NaN` are no
  numbers; infinity is one, given as `"INF"` or `"-INF"`, and then there is one class (#2582). A
  facet without any number has the `min` and `max` of its dates or times. With `color={key}`
  (`color.{collection}={key}`) naming a range facet, as the map's *Colour by* sends it, its
  `classes` are those the map colours by (its `tts:colorClasses` when they are 2 to 8, else up
  to 8 of one round width over `min` to `max`) and each has a `count`: the features drawn in
  that class under all the filters, its own too, each by its highest number, as the tiles
  colour it (#92). Once the map is warmed, a colour or `bins=` without a filter is counted in
  the collection's facet index, from the counts kept for the data, with no query (#880). A text facet has `text: true` and no
  counts: it is searched, `{key}.text=…` keeping the features with a value that contains the
  text, whatever its case. `query` is a SPARQL query of the same features, each once with one
  of its geometries (`?f ?geometry`, at most 1,000 features), which the Map page opens in the
  query page. A computed facet (`tts:select`) whose query fails, such as one too slow for the
  data, comes with no values and its `error`, and the others still answer. Its queries, and
every count and tile filtered or coloured by it, get at most 10 seconds (less under a shorter `--timeout`), and a timeout is remembered per caller,
filter and data version: until the collection's facet index is ready (it is made after a start or a
change, and holds most computed facets' values), or the data or the shapes change, the same request
answers the same error at once. Other failures (a memory limit) are tried again on the next request. Facets are counted
  in parallel, a query each (those counted in memory, below, on the request's own thread, #490); values tied at the 50th place come in the store's order. On RINF's DE+FR running
  tracks (234,811, 44 facets) this takes about 0.5 s unfiltered and 0.8 to 1.7 s under a
  filter, and repeats come from the result cache in milliseconds. A facet's own pattern
  comes after the other facets' filters and the check that a feature is drawn, so that it
  (a computed facet's above all) is evaluated only for the features they keep (#256; RINF FR+BE running tracks, 40,143, RINF Atlas's shapes, a country
  and a minimum speed, first request: 1.0 to 1.1 s → 0.1 to 0.45 s).
- `filtered=true` on `/{ds}/tiles/facets` (#2423; another value is `400`) counts each facet under
  its own filters too: the values, `min` and `max` are then those of the features the filters
  keep, a summary of what the map draws. A feature with several values counts under each.
- `combinations=true` on `/{ds}/tiles/facets` (#2369; another value is `400`) adds to each values
  facet `combinations`: the sets of values its features have together, so that each feature with a
  value counts once. Each has `value` (the text that a tile with `combinations=true` carries),
  `values` (each with its `value` and `label`, sorted), `count` and, with `measure=length`, `km`;
  the most frequent 50, and `moreCombinations`. The features whose values can't be one text are
  counted together, as the `value` `__mixed__` with `values` null. They are counted under the same
  filters as the facet's values, from the collection's facet index: a collection without one (a
  geometry outside CRS84, a preview) has `combinations: null`, and so has a facet in `shared` when
  one of its collections has none.
- `missing=true` on `/{ds}/tiles/facets` (#591; another value is `400`) adds to each values
  and range facet `missing`: `count`, the features its own filters keep that have no value of
  it (in the facet index: none; in a query: none bound by its pattern). `measure=` takes a
  comma-separated list of measures, today only `length` (another is `400`, naming the valid
  ones). `measure=length` adds `km`: to each value, to `missing` when asked and to the answer
  beside `features`, the sum of the geodesic lengths on the WGS 84 ellipsoid of the lines of
  the features counted (each feature's drawn geometry, #598; points and polygons add 0), as
  `geof:metricLength` measures them, to the metre. They match PostGIS's
  `ST_Length(geom::geography)` to 1 mm a km. They come from the collection's facet index, which holds each feature's length from when
  it is made; a request before the warm-up made it makes it and keeps it. Without one (a
  geometry outside CRS84, a preview, or after a write until the collections are made again)
  `km` is `null` and `missing` is counted by a query per facet. Each facet whose own filters
  differ from the others' reads its features once more (one query). Without `measure` and
  `missing` the answer is unchanged. Several collections sum each value's `km`, `missing` and the answer's
  `km` in `shared`, as the counts (`null` when one collection has none).
- `/{ds}/tiles/iris/{collection}?id=N&id=M` (up to 1,000 `id`s) answers the IRIs of the
  collection's features with those numbers, the ids of a generalised low-zoom tile's features,
  as `{"N": [IRI, …]}`; a number no feature has is left out. Two IRIs of a class of a million
  share a number about once in two classes, so a number can give more than one. The Map page
  asks it for the features under a click and computes the number itself to outline a feature.
  It reads every feature of the class (RINF's sections of line: 21 ms).
- `/{ds}/tiles/features?collection=A&collection=B` lists the features that the facets' filters
  keep (#447): it takes every parameter `/{ds}/tiles/facets?collection=…` takes, read the same
  way, plus `limit` (100 by default, at most 500; more is `400`), `offset` (0 by default),
  `sort` and `lang`. The answer is `{"total", "bbox", "limit", "offset", "features"}`. `features` holds
  one row per collection a feature is in (a feature of two of the classes is listed under
  each), the collections in the order named and their features by IRI, with `iri`,
  `collection`, `class`, `label` (the label the map shows, as `/{ds}/tiles/search` gives it,
  without what `tts:labelStrip` matches; `null` when it has none), and `lon` and `lat`, the
  centre (CRS84) of the box around the feature's geometries, for a marker: not a centroid, and
  `null` for a feature without a geometry. Those are listed unless a filter on the geometry
  (`bbox`, `area`) keeps them out, so `total` is the sum of the facets' `features` and
  `unlocated` for the same filters. `bbox` is the CRS84 box around every kept feature with a
  geometry, not only the page's (`null` when none has one). The kept features of each
  collection and their boxes are read once for the data version and the filters, and kept
  (the boxes the warm-up read for the facets, #483, when it read them): the next page then
  looks up only its labels. With a `bbox`, the facet filters and `graph` are then tested in the
  same facet index, however many features the box holds (#1619). The lists kept hold at most 2 million features in all; a
  collection that keeps more under its filters is not kept, and is read again for each page. The order stays the same for one version of the data; after a
  write, pages may shift. The kept features are read on the data as it is; after a write and
  until the map is warmed again, their boxes come from the facet index of the data before it,
  and only the features added since have their geometries read (#559), so the answer has
  `"stale": true` (a box filter keeps features by those boxes too), and is not kept. The first
  page for all of RINF's collections then takes 0.74 s instead of 15.1 s (0.5 s once warm). The same access as
  the facets: a collection the caller cannot see is `404`.
  With `q`, `sort=match` puts the features whose label matches best first, over all the
  collections together (#2197): a label that equals `q`, then one that starts with it, then one
  with all its words, then the features found by another text. Case, accents and punctuation are
  folded as the search folds them (`Paris Nord` equals `Paris-Nord`), the last word of `q` may be
  the start of a word, and what `tts:labelStrip` matches is left out. Of a feature with several
  labels, in several languages say, the best one counts. Features that match as well keep the
  usual order, and `offset` pages over the whole. Without a word in `q`, `sort=match` changes
  nothing; another value is `400`, unless a named collection has a facet of the key `sort`, which
  it then filters by.
- `/{ds}/tiles/search?q=…` finds the map's features by name, with the
  [full-text index](full-text-search.md): those with a label holding every word of `q` (the
  last as a prefix, so it works while typing; case and accents aside), labels with the
  fewest other words first, then by score, at most 5 of a class and 20 in all. Each result has
  `iri`, `label` (the label that matched, without what `tts:labelStrip` matches), `collection`
  and `bbox` (CRS84, around its geometries). The map's warm-up builds the index (or else
  the first search: about 7 s on RINF's eight countries); a search then takes milliseconds. As
  `tt:search`, a caller limited to some graphs or rows searches only what it can read.
- `color.{collection}={key}` on the `all` tiles (`color={key}` on a collection's own) gives
  each feature of the collection the value of that values facet as the property `value`, or of
  a range facet its highest number, for a map coloured by it. A feature with more than one
  distinct value of a values facet gets `__mixed__` (#589). A key that is no values or range
  facet of the collection is left out, as filters on such keys are.
- `prop.{collection}={key}` on the `all` tiles (`prop={key}` on a collection's own), repeatable,
  gives each feature that facet's value as a property named after the key, by the same rules as
  `value` (#589), so a map can colour by one facet and draw another, such as a quality halo.
  Unknown keys are left out as for `color`. The facets' `values` count a `__mixed__` feature
  under each of its values.
- `combinations=true` on a tile (#2369; another value is `400`) makes `color` and `prop` carry
  *all* values of a values facet as one text instead of `__mixed__`: the distinct values, sorted,
  with the control character U+001F between them, before the first and after the last
  (`␟1␟2␟` for the values 1 and 2, `␟1␟` for the value 1 alone). A style can so look for one value
  (`["in", "␟2␟", ["get", "value"]]`), take the text apart, or match a combination that the facets
  list. A feature gets `__mixed__` when the text would be over 2,048 bytes or a value holds U+001F
  itself. A range facet gives its highest number, as without it.
- Filters are query parameters: a bare `{key}=value` on each collection that has the facet,
  on the facets and on the tiles, `all` tiles too (#733), and `{collection}.{key}=value` on
  that collection only. Values of one key are alternatives (up to
  1,000), keys must all hold, and values compare with the property's values as text, and
  numbers by their value (#1751), as the OGC API's property filters. A facet lists each number
  once, written the shortest way (`400` for `400.0`). A range takes `{key}.min` and `{key}.max` (either may be left out),
  read as the facet's `sh:datatype` (numbers, or dates and times), and keeps the features with
  a value within it. Where a property holds both dates and dates with a time (#1839), the range
  compares their texts, and a `max` of a day keeps the times of that day. `{key}.missing=true` (#591; another value is `400`) keeps the features
  without a value of the facet, on the facets, the tiles and `/{ds}/tiles/features` alike;
  beside values or a range of the same facet it keeps the features with one of them or with
  none. A filtered collection's tiles are made and kept apart.
- `/{ds}/tiles/facets?collection=A&collection=B` counts several collections in one request
  (#92, up to 64): `collections` holds each one's answer, as `/{ds}/tiles/facets/{id}` gives
  it; `features` their sum; `unlocated` the sum of theirs (`null` when every one is `null`);
  `uncounted`, when there are any, the collections whose facets could not be counted within
  the query memory (#994; each with `"counted": false`, `features` and `unlocated` `null`, no
  facets, and the `error`; a full-text search too broad even for the whole limit is still the
  `400` it is alone); and `shared` the facets whose key more than one of them has,
  with `collections` naming them. A shared values facet adds up the counts of each value (its
  50 most frequent kept, `more` when any collection had more; then the sums are lower bounds,
  as each collection counts only its own 50 most frequent values), a range takes the lowest
  `min`, the highest `max` and the sums of `count` and `withValue` (numbers, or dates and times compared as
  text), and a text facet is listed as such. A facet of different kinds in different
  collections, a range with different units, or with numbers in one and dates in another, is
  not shared. The request has one timeout for all its collections. After a write and before
  the map is warmed again for it, unfiltered counts, and those of a `bbox` alone (#501), are
  those of the data before the write, with `"stale": true` (on the answer, and on each
  collection's), as the warm-up above says; under other filters, the facets they do not
  narrow are counted in the facet index of the data before it, marked the same way (#559); not
  for a caller with row rules or hidden properties, who waits for the new counts. Filters work as on one collection: a
  bare `{key}=value` on each collection that has the facet, `{collection}.{key}=value` on that
  one only. A feature of two of the classes is counted in each.
- Three filters apply to every collection, on the facets and on the tiles alike (#92), with
  the same names on `all` tiles: `bbox=minLon,minLat,maxLon,maxLat` (CRS84) keeps the features
  with a geometry that meets the box, read through the spatial index as the OGC API's `bbox`
  (tested beside each geometry path of the collection, #436);
  `graph=IRI`, repeated for up to 100 graphs, the features with triples in one of those named
  graphs (under a union default graph, or a caller's graphs; the filter is a `UNION` of `GRAPH <iri>` patterns, which the id executor answers, #437); `q=words`, the features with a
  literal in the [full-text index](full-text-search.md) that holds every word (up to 8, the
  last as a prefix; case and accents aside), as `/{ds}/tiles/search` matches them. The
  values of the collection's `tts:Facet-Text` facets are its text too (#820): the full-text
  index covers the last property of each text facet's path in the dataset's own shape set or
  shape pack (not in the shapes generated from the data), besides `--text-properties` (set again, and the index made again on the next search, when the
  shapes change that list), and a word is found in the feature's own indexed literals or, for
  a path of several steps such as `( ex:border ex:borderPointId )`, in that property's
  literals at the end of the path (`text:query`), not in the other literals of the node there.
  A text facet with a `tts:select`, or whose path ends in an inverse, alternative or repeated
  step, is not searched by `q` (its `{key}.text=` filter still works). A
  tile with `q`, alone or beside facet filters the index answers, runs one query, the search,
  and tests the features it finds in the facet index (#771), and the collection is not read
  whole. A zoomed-out tile with `q` read every feature of the collection with its query before.
  A `q` of several words is searched one word at a time (#939): the words are counted in the
  text index, the rarest is searched (in the features' own texts and at the end of the text
  facets' paths), and each next word is tested only among the features found so far, named
  2,000 at a time (past 50,000 features, the word is read whole and the features found in
  both kept). The features found are the same as with one query of every word, which held
  every feature of the commonest word.
  The search is made once for the caller's view and the data version and shared (#935): by
  the tiles, by `/tiles/facets`, whose collections count the features it found in their facet
  indexes (those without a geometry it found are tested with one query that does not search
  again), and by `/tiles/features`. Requests for the same search at once wait for the one
  that makes it. The features found are kept within their own budget, 256 MiB or a quarter of
  the facet indexes' budget when that is less, least recently used going first, and dropped
  when the warm-up of a newer data version ends; a search that finds more than that is made by
  each request, a tile's matches then held under the tile builds' budget (below). A caller
  limited to some graphs or rows never gets another view's matches. A tile with
  `graph` or `bbox`, alone, together, or beside `q` and facet filters the index answers, is
  drawn from the facet index with no query too (#868): the index holds the named graphs each
  feature is the subject of a triple in (read by the warm-up after the boxes, and brought up
  to date after a write with the rest), and a box is tested on the features' boxes and, on its
  edge, their geometries, as a box's facets are. Such a tile ran a query per layer before (on
  RINF's eight countries, a z6 tile with one `graph` took 61 ms at the median and up to 2 s).
  `area`, `rel`, `dist` and `datetime` keep the query, as do a caller limited to some graphs or
  rows and a collection whose index has not been made. A
  bad box or graph IRI is `400`. A facet named `bbox`, `graph` or `q` is no longer filtered by
  that bare name: use `{collection}.{key}`. The facet counts of one named graph that the
  warm-up made (above) are kept until the next write, as the unfiltered ones are, and after a
  write answered `"stale": true` in the same way; other graphs, or several at once, are
  counted on each request. Under `graph` alone the other
  facets count over up to 50,000 kept features by name, instead of 5,000. A `bbox` on a
  collection the warm-up kept in memory (above, #483) takes its features from there; with
  other filters too (`graph`, `q`, a facet), one query keeps those of the box's features
  that pass them (when the box holds at most 50,000), and the facets that no filter of their
  own narrows are counted over them in memory. Without a box, such a collection's kept
  features (up to 1,000,000, by one query) are counted in memory in the same way. The counts
  are the same as the queries'.
- `datetime` (#37) applies the same way: an instant or `start/end` (`..` for an open end),
  read as the [OGC API's `datetime`](#ogc-api--features), keeps the features whose `tts:time`
  meets it. A collection whose shapes mark no time keeps all of its features; a bad value is
  `400` on every collection. A facet named `datetime` is filtered as `{collection}.datetime`.
- A spatial filter (#33) applies the same way, and to the [OGC API's items](#ogc-api--features):
  - `area` is a geometry. It is WKT, in CRS84 unless it names its CRS first as a
    `geo:wktLiteral` does, of at most 200,000 bytes. It can also be the IRI of a resource whose
    geometry (`geo:asWKT`, or through `geo:hasGeometry`; several are taken together) is the
    area, read as the caller sees the data. Or it is `layer:{id}`, "select by location": the
    features of collection `{id}` with a geometry, as that collection's own filters keep them
    (`{id}.{key}=…`, `.min`, `.max`, `.text`; never the bare ones), each feature taken
    against every one of them but itself. The join is worked out once per request, for every
    relation: both layers' geometries are read (through any geometry path of their shapes,
    alternatives too), the other layer's boxes (widened by `dist`) go into a grid, and the
    exact test runs only on the pairs whose boxes meet (#877). A tile joins its own features
    with all of the other layer's, and `disjoint` takes the matching features away all at
    once. The matching features are kept (32 joins, 64 MB) for the store's version and the
    caller's view, so the map's tiles and facets that ask again read them. Past 500,000
    geometries on a side, 256 MB of their terms on a side (or half of the request's query
    memory, when less), 200,000 matching features, or features that are blank nodes, the join
    runs as one SPARQL spatial join instead. The join ends at the request's timeout with `503`,
    as a query does. Boxes are not split at the antimeridian: a feature across it gets a box
    almost as wide as the world, which costs exact tests but changes no answer. The
    OGC API's items take that collection's `{id}.{key}` filters too; an unknown collection is
    `400`.
  - `rel` is one of `intersects` (the default), `within`, `contains`, `touches`, `crosses`,
    `overlaps`, `disjoint` or `dwithin`. Each is judged as `geof:sf…` judges it, between one
    of the feature's geometries and the area. `disjoint` keeps the features with a geometry,
    none of which meets the area.
  - `dist` is in metres, from 0 to 1,000,000, with `rel=dwithin` only. It keeps the features
    with a geometry at most that far from the area, as `geof:distance` measures it.

  The candidates come from the spatial index: the area's box, widened by `dist`. The exact
  test runs on those only. A bad `area` (not WKT, or an IRI without a geometry), `rel` or
  `dist`, or a `rel` or `dist` without an `area`, is `400`. The tile and facet caches key on
  the filter. A facet named `area`, `rel` or `dist` is filtered only as `{collection}.{key}`
  on the tiles and facets, and is not a property filter of the OGC API's items (which have no
  `{collection}.{key}` form): give such a property another `tts:key` to filter the items by
  it. `dwithin` does not reach across the antimeridian: the widened box stops at ±180°.

## REST API (JSON-LD)

`/{ds}/api` is a REST API made from the dataset's shapes (#143): the node shapes the
`rest-api` reader reads (`/$/datasets/{ds}/shapes?reader=rest-api`), which are the generated
ones until the dataset has [its own](#a-datasets-own-shapes). Developers get JSON records and
an OpenAPI definition without writing SPARQL, and the JSON is still RDF.

```sh
curl http://localhost:7878/kg/api/v1
curl 'http://localhost:7878/kg/api/v1/OperationalPoint?country=BE&limit=50'
curl 'http://localhost:7878/kg/api/v1/OperationalPoint/http%3A%2F%2Fexample.com%2Fop1'
curl http://localhost:7878/kg/api/openapi.json
```

- **Datasets.** `/{ds}/api/v1` lists one dataset per node shape with an `sh:targetClass` (one per class
  when it targets several, each under its class's name, #1916): its
  `id` (the shape's `tts:key`, else the class's local name as written, `WorkOrder`), title, class, URL
  and `count`, the number of records its list gives: counted as for `/search/classes` (#1738), in
  the graphs a query reads. Generated shapes give every class and property an
  `tts:key`, its local name as written (`OperationalPoint`, `hasTrackCount`). A property of the
  dataset's own shapes that sets no key has that same key, and a class keeps its name when it gets
  a shape without `tts:key` (#2008). Of two classes with one local name, the second gets a number
  (`WorkOrder_2`). Up to 1.0.0-rc.1 such a class was `work-order`: that name still answers in 1.x
  where no other class has it, but no list and no definition gives it.
- **Records.** `GET /{ds}/api/v1/{dataset}` gives a page of the class's instances (IRIs only,
  in the store's order), `GET /{ds}/api/v1/{dataset}/{id}` one of them; `id` is the
  percent-encoded IRI, its slashes too. Under `tts:mostSpecificOnly` (see
  [OGC API Features](#ogc-api--features)), an instance of a more specific dataset's class is a
  record of that dataset only, and a 404 in the others (#534); a `POST` or `PUT` of it to a
  less specific dataset is a 409 that names the more specific one, and `PATCH` and `DELETE` a 404. A record has `id`, `type` (the class) and a key per property shape: its
  `tts:key`, else the predicate's local name as written, with a `_` for a character that is no
  ASCII letter, digit, `_` or `-` (`hasTrackGauge`). An inverse path has that name with `_inverse`
  (`from_inverse`, titled `← from` without a `sh:name`), and another path its `sh:name` in lower camel case
  (`"lock code"` is `lockCode`), else the key of its last property (`asWKT`); a path that gives no
  key this way, such as `sh:alternativePath` without a name, or whose key is taken, is left out. `id`,
  `type`, `truncated` and the list parameters get a `_` after them. The keys are the same at every
  load, and a property shape without a key on a path that has one adds none and changes none
  (#1735, #1753, #1755). With `sh:maxCount 1` a key
  has one value, otherwise a list. Numbers and booleans are JSON's own; an IRI whose
  `sh:class` is another dataset's class, or whose `sh:node` is the node shape of one (#2207), is a
  reference `{id, type, label}` (the label from that
  dataset's `tts:labelPath`; of labels in several languages, the one in the first language of
  `Accept-Language` that it has a label in, by the `q` values (`nl-BE, nl;q=0.9, fr;q=0.8`; the first eight count, #2058), else in English, then one without a language, then any, #1775); `rdf:langString` values are a language map (`{"en": …, "fr": …}`).
  A key whose values have a node shape (its `sh:node`, else the node shape of its
  `sh:class`) embeds them: a blank node, or an IRI that is no dataset's record, is an object
  with its `type`, the IRI as `id`, and a key per property shape of that node shape
  (`{"type": …, "city": "Gent", "region": {…}}`). Objects embed two levels deep; blank nodes
  below that, and blank nodes with no node shape, are left out. A key gives at most 1,000 values (the first in SPARQL order);
  a record whose keys have more says how many under `truncated` (`{"platform": 300000}`), and an
  answer that would hold more than 200,000 values is refused (413: ask for a smaller `limit`).
  The values are counted for the first 100 records, then 1,000 at a time (#884): the page is
  refused as soon as the count passes the cap, or after the first 100 when at their rate it
  would hold more than 1.5 times the cap. The answer says how many values it counted and
  suggests a `limit` (two thirds of what fits at that rate). On RINF's eight countries,
  `running-track?limit=10000` (about 40 values a record) is refused in 0.9 s instead of 54 s;
  a page just past the cap is still counted until it passes it.
  A page reads its records' keys with a few patterns, whatever the number of keys (#883): one
  over all of a record's predicates for the keys of one predicate, one per first predicate for
  the keys of two (`ex:system/ex:voltage`), and one per other key (an inverse or alternative
  path); a record with more than 1,000 values of one predicate, wanted or not, has its keys
  read one by one. On RINF's eight countries (about 195 keys a running track),
  `running-track?limit=100` went from 1.2 s to 0.14 s and `limit=1000` from 10 s to 0.44 s.
- **JSON-LD.** Answers are `application/ld+json` with an `@context` that maps each key to its
  predicate (`@reverse` for an inverse path; keys over longer paths are not in it; an
  embedding key has a scoped `@context` for its objects' keys), so a JSON-LD
  processor reads a record back as the triples it came from. A reference's `label` is not
  mapped. `f=json` gives `application/json` without the `@context` (a page's records are then
  under `records` instead of `@graph`).
- **GeoJSON and CSV.** `f=geojson` gives the records as GeoJSON features (CRS84) for a dataset
  with a geometry: the shape's first `tts:geometry` path, several values as a
  `GeometryCollection`, the rest of the record as `properties`. `f=csv` gives a column per key,
  `id` and `type` first; several values are joined with ` | `, a reference is its IRI, an
  embedded blank node its JSON, and a language string `text@lang`, and the next and previous pages are in the `Link` header. A cell
  that starts with `=`, `+`, `-` or `@` and isn't a number gets a `'` before it, so that a
  spreadsheet doesn't run it as a formula. Without `f`, the `Accept` header chooses:
  `application/ld+json`, `application/json`, `application/geo+json` or `text/csv`, JSON-LD
  otherwise.
- **Filters and paging.** `?{key}=value` keeps records with that value, compared as text (an
  IRI for references), a number by its value (`400` finds `400.0`, #1751); `q` keeps those whose label contains the text, regardless of case and accents (`koln` finds `Köln`), [folded](full-text-search.md#what-is-indexed) as the full-text search does; `bbox`
  (CRS84, `minlon,minlat,maxlon,maxlat`) those whose geometry (the shape's first
  `tts:geometry`) meets the box. `limit` (100 by default, at most 10,000) and `offset` page,
  and a page has `next` and `prev` URLs. An unknown parameter is a 400.
- **Writes.** Records are written as they are read (a reference as `{"id": …}` or its IRI, a
  language map, JSON numbers, booleans and strings as literals of the key's `sh:datatype` (of a
  list of numeric ones the first that fits, whole numbers before decimals: `18` or `"18"` is an
  `xsd:integer`, `3.5` an `xsd:decimal`, and `"heavy"` a 422; of a list of dates and times
  likewise, `"2026-12-24"` an `xsd:date` and `"2026-12-24T08:00:00Z"` an `xsd:dateTime`), an
  embedded object without `id` as a new blank node with its keys' values, of the key's
  `sh:class` when it gives no `type`). A number is read
  and given with the digits it is written with (#2006): `0.12345678901234567891` for an
  `xsd:decimal` is stored so, `1e-7` as `0.0000001`, and `1.0` for an `xsd:integer` as `1`. Many
  JSON libraries read numbers as 64-bit floating point: send and read more than 15 digits with
  one that keeps them, or send them as text:
  - `POST /{ds}/api/v1/{dataset}` makes a record, its IRI in `id`: 201 with the record and its
    URL in `Location`, 409 when it exists. Without `id` (#82), the IRI comes from the node
    shape's `tts:iriTemplate` (`{uuid}` a random UUID, `{key}` the body's value of that key,
    percent-encoded; a missing value is a 422), else it is `urn:uuid:` and a random UUID.
  - `PUT /{ds}/api/v1/{dataset}/{id}` replaces the record's writable keys: a key the body leaves
    out loses the values that a read of the record shows. It makes the record when it is missing (201).
  - `PATCH` (JSON Merge Patch) changes only the keys in the body; `null` removes a key's values,
    those that no read shows too, and `[]` only the values it shows.
  - `DELETE` removes the record's type and its writable keys' values (204). When only other types
    would be left (a room that is a `bot:Space` too), they go as well, and so does the geometry
    node when nothing else links to it (#2212). A record with values that its class's keys don't
    show keeps them, and its other types.
  - `?dry=true` on any of them (#82) runs every check (the body, `If-Match`, the shape, the
    graphs the caller may write) and writes nothing: 200 with `{"dry": true, "id": …,
    "created": …, "violations": […]}` (the record's violations of its shape, which the write
    would flag, #624), and for `DELETE` `referencedBy`, the links to the record that would be
    left, and `stays` when part of the record would be: `{"classes": [{class, title}], "values": n}`,
    its other classes and its number of values. `stays` also has `nested`, for any write, when
    nested blank nodes lose their link from the record and stay: their number (#2412). A refusal is the same as the write's. `inferred` lists the keys with values that only
    the dataset's kept entailment gives, each `{"values": […], "from": [keys they follow from],
    "only": true when the key has no value of its own}`.
  - Values that a kept RDFS or OWL 2 RL entailment infers (`--rdfs`, `--owl-rl`) are not the
    record's own (#1774). A body that changes or removes one is a 422 that names the key to
    change instead (a `label` that follows from `title`); a PUT that leaves the key out keeps
    it. A record sent back as it was read asserts nothing inferred. A key with a value of its
    own stays writable; when the default graph has no inferred graph (no
    `--union-default-graph`), the record is read without the inferred values, and only a key
    without a value of its own is refused.
  - `POST /{ds}/api/batch` (#1152) writes up to 1,000 records, of any datasets, in one
    transaction: `{"operations": [{"method": "POST" | "PUT" | "PATCH" | "DELETE", "dataset":
    …, "id": the record's IRI (not encoded; for PUT, PATCH, DELETE), "record": the body its own
    request would send (not for DELETE), "ifMatch": an ETag, "graph": for a POST}, …]}`. Each
    operation is checked as its own request would be (keys, `If-Match`, the shape, the graphs
    the caller may write; row rules refuse the batch), against the data as it was before the
    batch, so a record is written by one operation at most (another is a 409). All or nothing:
    when an operation cannot be written, nothing is, the answer has its status and lists per
    operation `{index, status, message, errors}`, the others `424`. Written, it answers 200
    with `{"written": true, "results": [{index, status (201, 200 or 204), id, etag, record,
    violations}]}` and the violations' total in `TripleTrail-Violations`; `?dry=true` checks it
    and writes nothing (`created`, `referencedBy` for a DELETE, and `stays`). More operations are a 413. On
    the tripletrail store the batch is one transaction of exactly its quads, elsewhere one
    SPARQL update. The records' shape results (`violations`) are of the data as the whole
    batch leaves it, so records of one batch may refer to each other. Two operations on
    different records can still touch one triple through an inverse key (a section's station,
    and that station's inverse key listing its sections): the later operation in the batch
    decides, and neither is told.
  - `POST /{ds}/api/import` (#1155) writes the rows of a CSV file (`,` or `;` separated, a
    header line, up to 1,000 rows) as records of one dataset, through the batch above:
    `{"dataset": …, "csv": the file's text, "columns": {header: a key, "key@lang" for a key
    of texts by language, "id", or null}}`. A column `columns` leaves out maps to the key of its
    name (case aside), or `id`, else to nothing. A row whose `id` is a record of the dataset is
    a `PATCH` of it (empty cells leave keys as they are); any other row a `POST` (with its `id`
    when it has one). A key of several values takes them in one cell separated by `|`. A cell
    that says what `f=csv` of `/search/results` writes for the record now, in any order, changes
    nothing (#2419): a file that was downloaded and not changed leaves the data as it was. A `'`
    that such a file puts before `=`, `+`, `-` or `@` is left out. A column of one language
    (`label@nl`) leaves the texts in the languages that the row says nothing of. The
    answer reports `columns` (each column's key), `created`, `updated`, `rejected`, `flagged`
    (shape results) and per row `{row, line, action: "create" | "update" | "reject", status,
    id, message, errors, violations}`, with the batch's status. A row that changes a record also
    has `before`, the values that its cells replace, all of them, by key (`{}` when nothing
    changes), and `kept`, those of the keys with an empty cell. A geometry that the record has
    already, to about a centimetre when the file gives it in another coordinate system, is not
    written again: it is in `kept.geometry`, not in `geometry` (#2420). `?dry=true` writes nothing.
    `"graph"` in the body is the named graph that the new records go to, when the default graph is
    the union of all graphs (#2417); a record that a row changes stays in its own graph.
    `"decimal": "comma"` or `"point"` in the body is the decimal sign of the numbers (#2100).
    Without it, that is the comma when the cells are separated by `;` and a column of a key of
    numbers has values such as `23,689` and no other text. A key of numbers then takes `23,689`
    as 23.689, unless its column also has numbers with a point (other than between thousands, as
    in `1.234,56`, #2279); a key of text keeps the text. The
    answer's `decimal` is the sign that was used, the columns read so have `"decimal": "comma"`,
    and `warnings` names them, and those whose decimal commas are refused or stay text (#2014).
    A mapping that names no key, a column the file lacks, or two columns of one key is a 400.
    So is a file of which no column goes to a key, `id` or the geometry (#2647), such as one
    separated by tabs: nothing is written.
    A column of a link (a key whose values are records of another dataset) takes their IRIs,
    or (#1495) `{"key": "from", "match": "code"}`: each value (each of several, separated by
    `|`) is looked up among the target dataset's records by that key, one of their
    single-valued keys of literals, matched as literals of the key's datatype (texts by
    language by their text). A value no record has, or more than one has, rejects its row with
    `errors` (`"no Station has code XYZ"`, `"2 records of Station have label Mechelen"`), in
    the dry run too, next to what is wrong with its other cells (#2021); the other rows are then checked as a dry run and not written. A match key the
    target does not have, or a match on a key that is no link, is a 400. `/{ds}/search/classes`
    lists a link key's match keys as `match`.
    `geometry` (#1496) makes the records' geometry from columns: `{"lat": …, "lon": …}` (WGS 84
    degrees), `{"x": …, "y": …, "crs": "EPSG:31370"}` (X and Y, easting and northing, in any CRS
    that transforms: a code, `EPSG:` code, CRS IRI or URN) or `{"wkt": …, "crs": …}` (`crs`
    optional, WGS 84 without it). Both forms read X, easting or longitude first, in EPSG:4326
    and EPSG:4258 too; a WKT cell that starts with its own `<CRS IRI>` is a `geo:wktLiteral`
    and keeps that CRS's axis order (latitude first in EPSG:4326). A number may have a decimal comma. It is written as the OGC API writes a
    feature's geometry: through the dataset's `tts:geometry` path of one or two properties, in the
    CRS of the geometry it replaces, or for a record without one in the CRS the class's geometries
    are all in (WGS 84 when they are in several, or there are none); a row whose geometry that CRS
    cannot hold is rejected (422). Each row's geometry is
    reported as `geometry`, WKT in WGS 84 to 7 decimals, and its columns as key `geometry`.
    Empty cells leave a changed record's geometry as it is; one of two cells empty, a value that is
    no number or no WKT, a latitude past ±90 or a longitude past ±180, or a point outside the
    CRS's area of use (by a tenth of a degree) rejects the row with `errors` of key `geometry`. An
    unknown code, a column the file lacks, a column in `columns` too, or a dataset whose geometry
    is missing or not written through one or two properties is a 400.

  A record read alone has an `ETag` (plain JSON a tag of its own), and so has the answer of a write. The tag
  tells the reader's labels of its references apart, but `If-Match` leaves them aside, so a tag read in one
  language is good for a write in another (#1775). `PUT`, `PATCH` and
  `DELETE` with `If-Match` (that tag, or `*` for any existing record) are refused with 412
  when the record has changed since: a client that reads, edits and writes back keeps others'
  changes.
  A key is writable when its path is one predicate or the inverse of one; other keys, unknown
  keys, `truncated`, and an `id` or `type` that isn't the record's are refused. A record that
  was read and written back with `PUT` stays as it was (#2002): a value given back as it was read
  keeps its own form (`1.50`), its graph and its blank node. What a read does not show stays too: a
  blank node with no node shape, such as a plain `geo:hasGeometry [ geo:asWKT … ]`. A `PUT` that
  would delete such data is refused with a 422 that names the key: one that changes or leaves out
  an embedded object with data below it that the record does not give, or that removes values
  of a key with more than the 1,000 a read gives. `PATCH` replaces such an object as a whole. A key
  of one value (`sh:maxCount 1`) whose value the record does not show takes no other until a
  `PATCH` has set it to `null`.
  Before writing, the record as it would be is validated against its node shape in the
  dataset's [own shapes](#a-datasets-own-shapes), over the data the caller can read. A record
  with a violation is written all the same, and flagged (#624): the write's answer has
  `TripleTrail-Violations` with the number of violations (exposed to other origins by CORS),
  and a dry run lists them in `violations`, each with its `key`, `value`, `constraint`
  (`sh:minCount`), `name` (the property's name in the reader's language, when it is of a property),
  `message` (the shape's `sh:message`: of several languages, the one for the first of
  `Accept-Language` it has, else English, then one without a language, then the first by language
  tag; without one, a sentence in English that begins with the name, such as `Speed must be 0 or
  more.`, #2244) and `shape`. When the
  shapes can't be used, such as for a SPARQL constraint with a prefix that nothing declares,
  the record is not checked, and the answer says so in place of an empty list (#1723): one
  item with `constraint` `notChecked` and the reason in `message`.
  A dataset set to [refuse](#refusing-writes-that-break-the-shapes) answers a write that adds a
  violation with 422 instead, and writes nothing (#625). `resultCount` counts the violations and
  `errors` lists at most 100, in the same form. A violation of another record, such as one that
  links to the record a `DELETE` removes, has no `key` but the record's IRI in `focusNode` and
  the property in `resultPath`. A dry run still answers 200 with its `violations`, and has
  `"refused": true` and those `errors` when the write would be refused. A batch is judged as a
  whole: each error is at the operation it is about, those of none in `errors` beside
  `results`; a CSV import has them at their rows. What
  cannot be written at all is refused with 422, `application/problem+json`, with `errors` of
  the same form: an unknown or read-only key, a value that is not of its key's datatype (a
  text in an `xsd:integer` key), a wrong `id` or `type`. The generated shapes describe the data as it is,
  so they constrain nothing: they only decide how values are read. A generated property shape
  that the pack or the own set states (refined on the Shapes page, or in a customised set) is
  checked for every constraint the set's files state; the value list and counts the readers
  take from the generated shape where the files state none (`sh:in`, `sh:minCount`,
  `sh:maxCount`, the profile) are not checked (#1196). The record's triples are in the default graph. When the default graph is the
  union of all graphs, the values a write removes go from every graph that holds them, new values
  go to the graph of the record's type triple, and a new record to the default graph or
  `?graph=` (`graph` in an operation of a batch and in the body of an import). Removing an
  embedded blank node removes its triples too, and so does a `DELETE`, or a
  `PATCH` that sets the key to `null`, for a blank node with no node shape or type (#2412). Those of the blank
  nodes below it go as well, from every graph that holds them, when nothing else links to them once the
  record's link is gone (in any graph, those the caller can't read too; a cycle among them
  goes as a whole). A blank node something else links to, or with triples in a graph the
  caller may not change, keeps its triples: only the record's link goes. On the tripletrail
  store the write is then one transaction of exactly those triples; on other stores it is a
  SPARQL update that removes the link only. An embedded object with an `id` is only a
  link: its other keys are written through its own dataset, or SPARQL. An embedded object that
  fails its `sh:node` is explained key by key (`"key": "address.city"`). REST writes to a dataset take turns, from reading the record to writing
  it, so each is checked against the record as the one before left it; a SPARQL update or
  Graph Store write at the same time is not held back, and can still change the record
  between the check and the write. The write has the rights of an update: the update token,
  or with authentication a policy that may write those graphs; under row-level rules writes go
  through SPARQL only (403).
- **`/{ds}/api/openapi.json`** (and **`openapi.yaml`**, the same as YAML) is an OpenAPI 3.1 definition made from the same shapes: a path
  per dataset and per record, with their reads and writes, and three schemas per dataset: a
  record as it is read (`Station`), the body of a `POST` or `PUT` (`StationInput`: the keys that
  can be written, none required, a reference as an IRI or `{"id": …}`) and that of a `PATCH`
  (`StationPatch`, where a key may also be `null`) (#2004). A list
  names every parameter it takes (`f`, `limit`, `offset`, `timeout`, `q` when the dataset
  has a label, `bbox` when it has a geometry, and a key filter per key), its answers in each
  format `f` names (`application/ld+json`, `application/json`, `application/geo+json` for a
  dataset with a geometry, `text/csv`) and the `406` for a format it does not name; a record
  the same, with `f` and `timeout` (#1305). A write lists the parameters it takes (`dry` and
  `timeout`, and `graph` for a `POST`), its `If-Match`, and its answers: the dry run's `200`,
  `400` for an unknown parameter or a bad body, `403` for a graph the caller may not write or
  row-level rules, and the write's own (#1430). On a server with tokens, keys or users,
  `components.securitySchemes` has `bearerAuth` (and `basicAuth` with password users), each
  operation that takes credentials lists them in `security`, and its answers have the `401`
  (#1734): with only an update token, the writes; where anyone may read, credentials are
  optional for the reads (`{}` in the list). The definition of OGC API Features says the same.
- **Errors** (#659). A 4xx is `application/problem+json` (RFC 9457, the `Problem` schema):
  `type` (`about:blank`), `title`, `status` and `detail`, such as `No class Nope` or
  `No record https://example.org/rail#NOPE in Station` (the id decoded). A refused write's
  422 adds `errors`, one per key.
- **API page** (#1489). The **API** tab of the admin UI (`/$/ui/api/{ds}`, with `?preview=` from
  the Shapes page) and of the tools app (`/~/{ds}/api`) shows the definition in Swagger UI
  (5.34.0, Apache-2.0, built in), where each request can be tried out with the page's own
  credentials (the admin token and **View as**, or the tools app's key and profile). Swagger UI
  takes the page's dark theme. `/{ds}/api/v1` links to it as `docs`: the admin UI's page when
  the server has the admin UI, else the tools app's.
- Requests run under the caller's access like queries: a caller limited to some graphs or
  rows sees datasets made from those, and records from those only.

## GraphQL

`/{ds}/graphql` answers GraphQL queries over the records of the [REST API](#rest-api-json-ld),
made from the shapes the `graphql` reader reads (`/$/datasets/{ds}/shapes?reader=graphql`; the
generated shapes unless the dataset has its own), and writes them with mutations.

- **Requests.** `POST` with a JSON body (`query`, `variables`, `operationName`) or an
  `application/graphql` body, or `GET` with `query`, `variables` (JSON) and `operationName`
  parameters. The answer is `application/json`, `{"data": …}` with `errors` when a field
  failed; a request without a query is a 400. A browser that opens `/{ds}/graphql` (asking for
  `text/html`) is sent (303) to the GraphQL page: the admin UI's, else the tools app's.
- **Schema.** Each dataset is an object type (`Station`) with two root fields: `station(id:
  ID!)`, one record by its IRI or null, and `stations(first, after, filter, q, bbox)`, a
  connection with `edges { cursor node }`, `nodes`, `pageInfo { hasNextPage endCursor }`. `first` is 100 by default and at most 1,000; `after` takes a cursor; `filter`
  takes a text per key, as `?key=` on the REST API; `q` searches the labels and `bbox` (`[minx,
  miny, maxx, maxy]`, WGS 84) the geometry. A key's GraphQL name is its REST key with
  characters outside `[_0-9A-Za-z]` replaced by `_`. Every type has `id` (null for a blank node) and
  `type`. An argument that is `null`, written so or from a variable the request leaves out, is
  no argument (#1498), and so is a `null` key in `filter`: the first page of a query with
  `$after` needs no `after` variable.
- **Values.** Numbers and booleans by their datatype (`Int`, `Float`, `Boolean`, and `Long` for
  `xsd:long`, `xsd:unsignedLong` and `xsd:unsignedInt`: a whole number of up to 64 bits), language
  strings as a `LangString` map (`{"en": …, "fr": …}`), other literals as `String`; a key with
  `sh:maxCount 1` is one value, others a list. A reference to another dataset's records is an
  object of that type, and an embedded object (a blank node, or a value with a node shape and
  no dataset) a nested type (`StationAddress`) or its class's type. `hasGeometry` is the IRI of
  the geometry, `null` when that is a blank node (its description in the schema says so, #1582);
  its coordinates come from OGC API Features or SPARQL. References are read one
  batch per level the query follows, not one query per record. Only the keys the query selects
  are read, of a list's records and of the records it refers to (#883): `runningTracks(first:
  1000) { nodes { id label } }` on RINF takes 0.06 s instead of 10 s.
- **Values that don't fit.** `Int` is 32 bits in GraphQL and `Float` has no `NaN` or `INF`. A value
  that its field's type cannot hold (a larger `xsd:integer`, `"abc"^^xsd:integer`, text where the
  shape says a record) is `null`, or left out of its list. An error beside the data has its
  `path`, and in `extensions.value` the value as the REST API gives it. The rest of the answer stays (#2005).
- **Limits.** A query is at most 16 levels deep and selects at most 10,000 fields (aliases
  and introspection counted). One whose brackets nest more than 200 levels deep answers `400`. A request reads at most 500,000 values in all (each object,
  list, text and number, over every root field and level; a record that several places refer
  to counts once per place), and the dataset's query timeout (or `timeout=`) is for the whole
  request, not each read. Past either, the fields not yet read fail with a GraphQL error.
- **Type names** come from the classes. A name taken by a GraphQL type (`Int`, `String`,
  `Query`, `PageInfo`, `LangString`, `Long`, …) or by another class's `…Edge`, `…Connection` or
  `…Filter` type gets `_` added (`Int_`); the root fields keep the class's name (`ints`).
- **Introspection** works, so GraphQL clients and code generators read the schema from the
  endpoint.
- **GraphQL page** (#1493). A tab of the admin UI (`/$/ui/graphql/{ds}`) and of the tools
  app (`/~/{ds}/graphql`; `graphql` in a dataset's `tools` of `--tools-config`): the schema
  (where **Use as query** writes a query for a list or a record), a query editor with
  variables, and the answer. The editor is CodeMirror 6 with cm6-graphql and graphql-js (all
  MIT, in the UI's CodeMirror bundle): from the schema it completes fields, arguments and
  types, marks what the schema lacks, and Ctrl+click on a field opens it in the schema.
  **Examples** are written from the schema and the dataset's first record (a list, one
  record by id, a filter, a text search, paging, a reference, the schema's types), so they run
  as they are. Its requests carry the page's credentials and, in the tools app, the dataset's
  shapes profile. `/{ds}/api/v1` links to the endpoint as `graphql` and to the page as
  `playground` (the tools app's when the server has only that).
- **Mutations** (#27). Each type has `createStation(record: JSON!, graph: String)`,
  `updateStation(id: ID!, record: JSON!)` and `deleteStation(id: ID!)`, which are the REST
  API's `POST`, `PATCH` and `DELETE` of the record: the same keys (a `JSON` object, as the REST
  body: references as IRIs or `{"id": …}`, language maps, embedded objects), the same IRIs for
  new records, the same check against the dataset's own shapes, and
  the same rights, quotas and refusals as a SPARQL update (401 or 403 for the whole request,
  405 on a read-only dataset; row-level rules refuse writes). A mutation is sent with `POST`;
  by `GET` it is a 405. Create and update answer the record as it now is, delete its id. A
  record that breaks its shape is written all the same (#624): the field answers the record,
  and a GraphQL error beside it names each key and problem ("The record was written, but does
  not conform to its shape: …"), with `extensions.violations` (the REST API's `violations`:
  `key`, `constraint`, `message`, `shape`) and the write's status in `extensions.status` (200, or 201 for a new record). A refused write changes
  nothing and fails with a GraphQL error of the same form, with the REST API's status in
  `extensions.status` (422 for a value that cannot be written, 409 for a new record whose id
  exists, 403). On a dataset that [refuses](#refusing-writes-that-break-the-shapes) writes that
  break its shapes, that error has `"code": "SHAPES_VIOLATED"` in `extensions` (#625). The fields of one mutation run one after the other, each its own transaction.
- Queries run under the caller's access like SPARQL queries, with the dataset's query timeout
  (`timeout=` too). The schema is kept until the data, the shapes or the caller's view change.

## MCP

`tripletrail serve --mcp` (`TRIPLETRAIL_MCP`) serves each dataset to AI agents and assistants
over the [Model Context Protocol](https://modelcontextprotocol.io) at `/{ds}/mcp` (and `/mcp`
with one dataset). It is off by default: without `--mcp` the path is a 404.

- **Transport.** Streamable HTTP without streams: each JSON-RPC 2.0 message is a `POST`
  answered with one `application/json` answer; a notification gets 202 and no body. `GET` is a
  405. Protocol versions `2025-06-18`, `2025-03-26` and `2024-11-05`; the server answers the
  client's version when it knows it, else the newest. Methods: `initialize`, `ping`,
  `tools/list`, `tools/call`. No sessions, resources or prompts.
- **Instructions.** The `initialize` answer's `instructions` tell the agent how to find its way
  in a dataset it doesn't know: `dataset_summary`, then `list_shapes` and `shape`, then
  `example_queries`, then its own `sparql_query` (#495).
- **Tools**, all read-only:
  - `sparql_query` (`query`, `max_rows`): a SELECT, ASK, CONSTRUCT or DESCRIBE query; SPARQL
    JSON results, or Turtle for CONSTRUCT and DESCRIBE. An update is refused.
  - `describe` (`iri`): the triples about one resource, as Turtle.
  - `search` (`text`, `limit`, 20 by default): [full-text search](full-text-search.md) (`tt:search`) as SPARQL
    JSON results, with `resource`, the matched `literal` and its `score`.
  - `list_shapes`: the dataset's node shapes as JSON (`iri`, `label`, `targetClass`, `paths`),
    as the `describe` reader reads them: its own shapes and packs, or the generated ones.
  - `shape` (`iri`): one node shape with its property shapes, as Turtle.
  - `dataset_summary`: what the dataset holds, as JSON: `title`, `description` and `license`
    when the [`--catalog`](#endpoints) file gives them (on `<{ds}/void#dataset>` or
    `<{ds}/void#dump>`), `triples`, `vocabularies` (the namespaces of its classes and
    properties), `classes` (`iri`, `instances`) and `properties` (`iri`, `subjects`: how many
    subjects have it), the 100 most used of each with `classCount` and `propertyCount`. For a
    caller who reads all of the dataset, the counts are `/{ds}/void`'s, kept with the
    indexes. For one who may read only some graphs or rows, they are counted by queries under
    its view, with the dataset's query timeout, and there is no `triples`.
  - `example_queries`: the dataset's example queries (`--examples`, and `--default-query`
    first), as JSON with `title` and `query`, as the Query page lists them.
  - `list_datasets`: the datasets the caller may read, with their MCP and SPARQL endpoints.
  - `result_rows` (`handle`, `offset`, `limit`): more rows of a large `sparql_query` SELECT
    answer, as SPARQL JSON results (see **Paging**).
- **Access.** A request needs what a query of the dataset needs (an API key, a token, a
  session; 401 or 403 otherwise), and the tools read only the caller's graphs and rows. Each
  call has the dataset's query timeout. An answer holds at most 1,000 rows (and `--max-rows`
  when lower), and ends with a note when there were more. A tool's failure (a syntax error, a
  timeout) is a result with `isError`, which the agent sees; a wrong method or tool is a
  JSON-RPC error.
- **Paging** (#495). A SELECT answer with more rows than `max_rows` ends with a note that
  gives a handle: `result_rows` with that handle and an `offset` (counted from the answer's
  first row, so the first call is at `max_rows`) reads the next rows, at most `limit` (1,000)
  at a time, and says the offset of the ones after. The rows are those of the query when it
  ran, kept on the server for 10 minutes, for the same caller on the same dataset only: at most
  100,000 rows or 16 MB of one answer (and `--max-rows` in all), and 64 answers or 64 MB for
  all callers, the oldest dropped first. Rows past that, or after the query's timeout, are not
  kept, and the last page says so. So a SELECT over `max_rows` reads up to 100,000 rows before
  its first page comes back, where it stopped at `max_rows` before: a `LIMIT` avoids that. A
  CONSTRUCT or DESCRIBE answer is cut as before.
- **Records.** The query a tool runs (the query of `sparql_query`, and the `DESCRIBE` or
  `tt:search` query that `describe` and `search` make) is recorded as a query to
  `/{ds}/sparql` is: operation `query`, with its text in the slow-query log
  (`--slow-query-ms`) and its hash in the request log, audit records and traces.
- **Browsers.** A request with an `Origin` header (a web page) is refused with 403 unless
  `--cors` allows that origin, against DNS rebinding. MCP clients send none.

## RDF4J REST API

Every dataset is also an RDF4J repository, so RDF4J's `HTTPRepository`, `RemoteRepositoryManager`
and tools written for an RDF4J server or GraphDB work with only the URL changed:

```java
Repository repo = new HTTPRepository("http://localhost:7878/rdf4j-server", "kg");
try (RepositoryConnection c = repo.getConnection()) {
    c.begin();
    c.add(new File("network.ttl"), RDFFormat.TURTLE, vf.createIRI("urn:graph:network"));
    c.remove(oldTrack, null, null);
    c.commit();
}
```

The server speaks protocol 12 (RDF4J 4 and 5) under `/rdf4j-server`, and at the root
(`/repositories/kg`) as GraphDB does, unless a dataset is called `repositories` or `protocol`.

| Path | |
|---|---|
| `/rdf4j-server/protocol` | `12` |
| `/rdf4j-server/repositories` | the datasets the caller may read, with `readable` and `writable` |
| `/repositories/{id}` | SPARQL queries (`GET ?query=`, `POST` form or `application/sparql-query`) |
| `/repositories/{id}/statements` | `GET` by `subj`, `pred`, `obj`, `context`, in any RDF format that `/{ds}/data` writes; `POST` adds (the same formats) or runs `update=`; `PUT` replaces; `DELETE` removes by pattern |
| `/repositories/{id}/contexts`, `/size` | named graphs, and the number of statements (by `context`) |
| `/repositories/{id}/rdf-graphs/service` | the Graph Store Protocol with `?graph=` or `?default`, as `/{ds}/data` (#2286); `/rdf-graphs/{name}` is the graph whose IRI is that address |
| `/repositories/{id}/namespaces[/{prefix}]` | prefixes; kept in `namespaces.json` in the dataset directory |
| `/repositories/{id}/transactions[/{txn}]` | `POST` begins; `PUT ?action=ADD`, `DELETE`, `UPDATE`, `QUERY`, `GET`, `SIZE`, `PING`, `COMMIT`, `ROLLBACK` |

`context=null` is the default graph. A transaction's changes are kept by the server and
applied at `COMMIT` as one update, so a commit is all or nothing; reads inside a transaction see
the committed data, not the transaction's own changes. Transactions idle for an hour are
dropped. When a commit fails, or the queued changes pass `--max-upload`, nothing of the
transaction is written and only a rollback is left, which answers `204` as RDF4J's client expects
(#2284); other changes to it are a `409`. A `LOAD` in an update is refused when it is added. Every write in a
transaction (`ADD`, `DELETE`, `UPDATE`, `COMMIT`) needs the update token or write access, as
on the SPARQL endpoints, and a transaction belongs to the caller who began it.

Queries and updates are read as RDF4J's server reads them:

- **Default graph.** A query without `FROM` (or `default-graph-uri`) reads every statement as
  its default graph, as on RDF4J and GraphDB. Such queries take the general evaluation path,
  without the spatial index rewrite; spatial queries are faster on `/{ds}/sparql`, or with
  `--union-default-graph`.
- **Inferred statements.** In a dataset that keeps its entailment (`--rdfs`, `--owl-rl`),
  queries and `statements` include the inferred statements. `infer=false` leaves them out: the
  graph they are kept in (`urn:tripletrail:inferred`) is then not read, not even when the
  request names it. `size` counts the asserted statements only, as RDF4J does (#2263), unless
  `context` names that graph; `contexts` lists it.
- **Direct classes and properties** (#2292). `?x sesame:directType ?class`,
  `?class sesame:directSubClassOf ?parent` and `?property sesame:directSubPropertyOf ?parent`
  (`sesame:` = `http://www.openrdf.org/schema/sesame#`) give the nearest ones: a class is left
  out when another type of `?x`, or another parent of `?class`, is a proper sub-class of it. They
  work in every query and update, also on `/{ds}/sparql`, and in a dataset without an
  entailment: the levels are then read along the `rdfs:subClassOf` and `rdfs:subPropertyOf`
  statements, and `directType` gives the asserted types that have no more specific one beside
  them. Classes that are sub-classes of each other (equivalent classes, a cycle) are one level, so
  each of them is given and neither is the other's parent; in RDF4J's own inferencer such types
  hide each other from `directType`. A `statements` request with
  one of the three as its `pred` finds only statements that are stored.
- **Special graphs.** In `FROM` and `default-graph-uri`, GraphDB's
  `http://www.ontotext.com/explicit` and `http://www.ontotext.com/implicit` read only the asserted
  or only the inferred statements: of the other graphs that the query names, or of every graph
  when it names none. `http://www.openrdf.org/schema/sesame#nil` and
  `http://rdf4j.org/schema/rdf4j#nil` are the default graph alone, without the named graphs. The
  inferred statements are in none of the graphs you name. GraphDB's other special graphs
  (`onto:disable-sameAs`, `onto:count` and the like), and any of them in `GRAPH` or `FROM NAMED`,
  are refused with a `400` that names the graph (#2289).
- **Prefixes.** `rdf`, `rdfs`, `owl`, `xsd`, `fn`, `sesame` and the repository's namespaces
  may be used without a `PREFIX` declaration.
- **Requests.** `baseURI`, `$name` bindings, `default-graph-uri` and `named-graph-uri` are
  read. A bound variable keeps GeoSPARQL's relations (`?f geo:sfWithin $area`) and computed
  properties (`geo:hasMetricLength`), as an unbound one does. Updates take `$name` bindings
  too, alone and in a transaction, where each update has its own. The value goes wherever the
  query or update names the variable, also in a sub-select that does not select it (#2285); one
  that binds the variable itself keeps its own. A value that can't be bound
  (a blank node) is refused. A value of a variable that the query or update does not have is
  ignored. Update datasets (`using-graph-uri`, `remove-graph-uri`, `insert-graph-uri`) are
  refused; write `USING`, `WITH` or `GRAPH` in the update instead.
- **Uploads.** Uploads may be gzip or zip files. What they unpack to, all files of a zip
  together, is held to `--max-upload`; without it, to 256 MiB, or to 100 times the upload's size
  if that is more. Past that the answer is 413. Their blank nodes are new ones unless the
  client sends `preserveNodeId=true`.
- **Errors.** Errors carry RDF4J's types (`MALFORMED QUERY`, `MALFORMED DATA`, `QUERY
  EVALUATION ERROR`), which the client turns into its exceptions.
- **Refused writes.** A dataset that [refuses the writes that break its
  shapes](#refusing-writes-that-break-the-shapes) answers `409` with the report as
  `application/shacl-validation-report+n-quads`, as RDF4J's own SHACL store does (#1661). The
  Java client throws a `RepositoryException` (an `UpdateExecutionException` for an update) whose
  cause is a `ValidationException`; its `validationReportAsModel()` has the violations. Nothing
  is written. A transaction refused at `COMMIT` stays open, to roll it back or to add what is
  missing and commit again.

RDF4J's repository test suite (`rdf4j-repository-testsuite` 5.3.2) passes 383 of its 497 tests
against `HTTPRepository`. The differences:

- **Transactions.** A transaction's changes are applied at `COMMIT`, all at once. Reads inside
  the transaction don't see its own changes, and statements added in it get new blank nodes,
  so a blank node can't be removed later by value.
- **DESCRIBE.** `DESCRIBE` returns the statements about the resource, not those that point to
  it.
- **Speed test.** One test runs about 98,000 requests in a minute.

Not available: creating or deleting repositories through `/repositories/{id}` (use the
[admin API](#admin-api)), the RDF4J Workbench, and statements about
a triple (RDF-star): a triple is taken as the object only, as in RDF 1.2.

## Federated queries

`SERVICE <https://...>` calls a remote SPARQL endpoint, for an endpoint the server allows.
There are none by default, so a remote SERVICE is refused (403) until you list it:

```sh
tripletrail serve --location /data --dataset kg \
  --service-allow https://query.wikidata.org/sparql \
  --service-allow https://data-interop.era.europa.eu/
```

- `--service-allow` (`TRIPLETRAIL_SERVICE_ALLOW`, comma-separated) takes endpoint IRIs or
  prefixes of them. An endpoint is allowed when an entry has the same scheme, host and port
  (80 or 443 when not written) and its path is a prefix of the endpoint's on a `/`
  boundary: `https://example.org/kg` allows `https://example.org/kg/sparql` but not
  `https://example.org/kgx`, and `https://example.org` never allows
  `https://example.org.evil.com`. Only `http` and `https` endpoints are called, endpoints
  with user info (`user@host`) never, and redirects are not followed, so an allowed
  endpoint cannot send a call elsewhere.
- An entry may be this server's own address. Whatever the entry says, only the query endpoints of its
  datasets are then called (`/{ds}/sparql`, `/{ds}/query`); any other path is a `403`. Such a call
  waits for a worker while it holds one, so at most `(--threads - 1) / 2` of them run at once (one
  when that is less, none with one thread), and a call beyond that is a `503` at once. The server
  knows itself by its port at any address of the machine that it listens on, and by the names in
  `--allowed-host` at that port, 80 and 443, with `--base-path` or without. It doesn't know a name or
  port that a proxy or a container forwards to it, nor `--allowed-host` patterns (`*`,
  `.example.org`): don't list those, or list the full query endpoint. See
  [security](security.md#a-malicious-remote-endpoint-or-database).
- Each call sends the SERVICE pattern as a `SELECT *` query (POST,
  `application/sparql-query`) and reads SPARQL JSON, XML or TSV results.
- `--service-timeout` (30 s) bounds a call, and `--service-max-bytes` (64 MiB) bounds its
  answer. A larger answer is an error, never a cut result. A call also ends with its query, at
  the query's own timeout (503, also with `SILENT`) or when its client leaves.
- `--service-max-calls` (a quarter of `--threads`, at least 1) is how many calls run at once, over all
  datasets and all queries, calls to the server itself included. A call holds a worker thread while
  the endpoint answers, so the limit keeps the other workers for other queries. When it is reached, a
  few more calls wait up to 5 seconds for a turn, as many as leave a worker free and never more than
  run. Any other call ends its query or update with a 503, `Retry-After: 1` and a message that says so,
  also with `SILENT`: an empty solution would look like an answer. A server whose queries mostly call
  other endpoints takes more `--threads`, and a higher limit with it.
- `--service-cache-seconds` (0, off by default) reuses an answer for the same endpoint and
  query for that long, for up to 256 answers.
- `SERVICE SILENT` turns a failed call into one empty solution. `SERVICE ?endpoint` calls each endpoint
  the patterns before it in its group bind, once per row of them, as Fuseki does
  (`?project void:sparqlEndpoint ?endpoint SERVICE ?endpoint { ... }`), also under `OPTIONAL`,
  with or without more patterns in its group, where a row whose endpoint answers nothing
  stays. `LATERAL` does the same anywhere:
  `VALUES ?ep { <https://query.wikidata.org/sparql> } LATERAL { SERVICE ?ep { ... } }`. A row
  that reaches the SERVICE without an endpoint is an error (500), as on Fuseki.
- A blocked call is a 403, in a query and in an update. The message names the endpoint and the rule:
  `not listed` (`--service-allow` has no entry for it), `own address` (a path of this server that is
  not a query endpoint), or `limited access` (the caller reads only some graphs or rows, and sends
  nothing to other servers, whatever the list says). It never shows the list.
- With `SERVICE SILENT` a call blocked by the first two stays one empty solution, as SPARQL 1.1 has it;
  the answer's `TripleTrail-Warning` header then has the message, the log has the same line, and the
  Query page shows it above the results.
- Errors: a blocked call is 403, as above. A remote failure (an HTTP error, a timeout
  or an answer that is too large) is 502, with the endpoint's status and message.
- Bind join: when a SERVICE is joined with the rest of its group (or is the only thing in an
  `OPTIONAL`), that rest is evaluated first, and its distinct values of the variables the
  SERVICE shares are sent along as a `VALUES` block, 100 rows per call. The remote endpoint
  then only answers for what can join. With more than 10,000 distinct rows, a blank node
  or an unbound value among them, a SERVICE under `GRAPH`, or `SERVICE SILENT` (whose
  failure must stay one empty solution), the SERVICE is sent as written; keep such a remote pattern selective (a constant subject, a `FILTER`). With no
  rows to join, no call is made.
- Queries with a remote SERVICE are never kept in the result cache.

## Live database tables

Queries can read PostgreSQL live, without loading it, through Facade-X
(`SERVICE <x-sparql-anything:table=rail.station,database=rail>`, or `sql=`; see
[facade-x.md](facade-x.md#databases) for the rows, values, FILTER push-down and bind joins).
Off by default: the administrator names the connections.

```
tripletrail serve --location data \
  --fx-connection rail=postgresql://reader:secret@db/rail
```

- `--fx-connection NAME=URL` (repeatable): a connection queries pick with `database=NAME`.
  A query must name one; there is no default.
- Any caller who may query a dataset may run read-only queries on these connections, as
  `table=` or as `sql=` (one statement, in a read-only transaction). What they can read is
  what the connection's role can read: give it a role with `SELECT` on what callers may
  see, and nothing more. Dataset access policies do not filter these rows.
- The [pipelines of workspaces](#workbench-workspaces) read the same connections, for the same callers and
  within the same limits: a query with `database=NAME`, and an RML or YARRRML mapping with the name
  as its database (`d2rq:jdbcDSN "NAME"`, `access: NAME`; see [rml.md](rml.md#on-a-server)).
  `--fx-timeout`, `--fx-max-rows` and `--fx-max-bytes` also hold for an R2RML mapping there, which
  reads the database of `TRIPLETRAIL_DATABASE`.
- `--fx-timeout` (seconds, default 30) is the longest one call may take, reading the rows
  included: it is the PostgreSQL `statement_timeout`, and TripleTrail also cancels the query
  when it is up, so SQL that changes the setting does not run on.
- `--fx-max-rows` (default 100,000) is the most rows one call may read (`database.max-rows`
  in a query may ask for fewer), and `--fx-max-bytes` (default 100,000,000) the most bytes,
  counted in PostgreSQL's text form as they arrive. Rows stream in, so a call stops at a
  cap without holding more than it in memory (a single value is read whole: PostgreSQL
  allows up to 1 GB).
- Facade-X on a server reads no files and no URLs (`location=` is refused); inline
  `content=` still works. A query may lower the size limits of a source
  (`yaml.max-alias-nodes`, `spreadsheet.max-cells`, `spreadsheet.max-bytes`) but not raise
  them above their defaults.
- `--fx-graph IRI=SERVICE` (repeatable) names a virtual graph: `GRAPH <IRI> { … }` in a
  query reads the Facade-X SERVICE instead of the store, so clients query a table without
  writing `SERVICE`:
  `--fx-graph https://example.org/stations=x-sparql-anything:table=rail.station,database=rail`.
  `GRAPH ?g` and `FROM NAMED` do not list virtual graphs, and updates read the store. A
  caller with access to only some graphs, or under row rules, may not call a SERVICE, so for
  them `GRAPH <IRI>` reads the store's graph of that name, as without the option. A virtual
  graph is read even when the query's `FROM NAMED` leaves it out.
- `--fx-cache-seconds` (default 0: never) reuses a result for the same connection and
  statement (the SQL sent, with its FILTER and join values) for that long, up to about 256 MB
  of memory for results (as RDF terms, several times their size as text); a result over a
  quarter of that is not kept. A cached call still takes a session to prepare
  the statement, but reads no rows.
- Each connection keeps up to `--fx-sessions` (default 4) PostgreSQL sessions, shared by
  every dataset and query; more calls at once wait for a free one. A session is reset after
  each call (`DISCARD ALL`: advisory locks, settings and `LISTEN`s a query left go). A session whose query was cancelled (at the
  timeout or a cap) is closed, and the next call opens a new one; so is a connection the
  database closed, retrying the call once.

## Offline tools

Four commands work without a server, as Jena's command-line tools do, on files loaded in memory
(`--data a.ttl b.nq`, or `--data` repeated; format from the extension, before `.gz` when the file
is gzipped, as the server's backups are) or on a dataset folder
(`--location`, `--dataset`, `--store`) that no server has open. Blank node labels belong to
their file, as in Jena: when several files are read, those of file *i* become `f<i>_<label>`,
so two files that both say `_:b1` have two blank nodes. `tripletrail load` and `serve --load`
do the same, as `tdb2.tdbloader` does: each file, and each load into a dataset that already
holds data, gets its own blank nodes (each label becomes a 32-digit hash of it, keyed for that load, so a dump loaded again keeps labels of the same length). To add to a blank
node already stored, give it an IRI, or load its triples in one file.

- `tripletrail query --query Q` runs a query. `Q` is the text, `@file`, or the path of a `.rq`
  file. Rows are written as TSV and graphs as Turtle, unless `--format` (`tsv`, `csv`, `json`,
  `xml`; `ttl`, `nt`, `nq`, `trig`, `rdf`, `jsonld`, `rj`, `trix`, `trdf`, `prdf`, `brf`) or the extension of `--output` says
  otherwise. `--union-default-graph` queries the union of all graphs, as on the server, and
  `--text-properties IRI` (repeated, or a comma-separated list) indexes more properties for
  full-text search, as `serve --text-properties` does for a dataset. What the server says in
  `TripleTrail-Warning` (geometries in two coordinate systems or a blocked `SERVICE SILENT`, say) goes to standard error.
- `tripletrail update --update U` runs an update. A dataset folder keeps the changes. With
  `--data`, the dataset after the update is written to `--output` (or as N-Quads to standard
  output). The number of quads before and after goes to standard error.
- `tripletrail dump` writes every quad of a dataset folder as N-Quads, or in `--format`;
  `--graph IRI` (or `--graph default`) writes one graph, which Turtle, N-Triples and RDF/XML
  need when the dataset has named graphs. Without it they are refused before anything is
  written. As with the other commands, an output file that could not be written whole (RDF/XML
  can't hold every predicate) is removed again, and the command exits with status 1.
- `tripletrail store info` and `tripletrail store upgrade` show the versions of a dataset
  folder's files and bring them to this build's (#516): see
  [upgrading TripleTrail](#upgrading-tripletrail).
- `tripletrail store compact --location DIR [--dataset ds] [--memory-limit SIZE]` rewrites a
  dataset folder with only the terms its quads still use (#759), giving back the space of the
  dead terms `disk-usage` counts. It writes the next checkpoint with the live terms, renumbered,
  and every index sorted again (past `--memory-limit`, on disk, as for `load`); the answers are
  the same. A crash leaves the dataset as it was, and running the command again starts over.
  It needs room for one more checkpoint of the live data, prints `compact:` lines on standard
  error as it goes and a line with the terms dropped and the checkpoint's size before and after,
  and leaves a dataset without dead terms as it is. Besides the sort, it holds a bit per term
  on the heap: the kept keys are written to a file as they are read, not held in memory. A
  dataset a server has open is refused (stop the server, or run it on a copy of the folder), and
  so is one whose files an older release wrote, which compaction would upgrade with no way
  back: run `tripletrail store upgrade` first, which keeps a restore point (`store info` says
  whether a dataset is up to date). See [compaction](store.md).
- `tripletrail disk-usage --location DIR [--dataset ds] [--json]` shows what a dataset
  folder takes (#152): its files by kind, numbered pieces and runs counted under their kind
  (`dict.bin`, `geoms.bin`, `spog.seg`, …), and, read from every key, the dictionary's keys by
  kind of term (`iri`, `blank`, `string`, `langString`, `typed`, `wkt`, `wktBinary` for WKT
  kept in binary form by `--render-wkt`, `geometry` for other geometry literals, `triple`),
  with the bytes their datatype IRIs or language tags take and, for the IRIs written in full,
  their namespaces (up to the last `/` or `#`; an IRI that shares its namespace with an
  earlier one refers to it, #152), and the dead terms (#758): the dictionary's terms that no
  quad uses any more, with their key bytes and their saved geometries' bytes (`deadTerms` in
  JSON: `terms`, `dead`, `keyBytes`, `geometryBytes`), which a delete leaves as the dictionary
  only grows; numbers, booleans and dates kept in the quads never count. It opens the dataset read-only, so a dataset a server has open
  is refused (stop the server, or run it on a copy of the folder), as is a folder that is not
  TripleTrail storage. The index of key ends (`dict.idx`) is not in the dictionary's count. Keys
  written since the last checkpoint are counted with the dictionary but are still in
  `wal.log`, not `dict.bin`: the output says so when the log is not empty (`keysInLog` in
  JSON). Its last lines give the transformations (#523): this build's, and those the saved lon/lat
  boxes of the geometries and the saved spatial index were built with, each `current` or
  derived again at the next open (`transforms` in JSON: `build`, `geometries`, one stamp per
  geometries file, `spatialIndex`, `current`; stamps as 16 hex digits, the version in the low 32
  bits and the BD72 grid's hash in the high ones, or `ffffffff` for data with no Lambert 72
  geometry, which stays current with any grid, #1033).
- `tripletrail convert files…` reads RDF files as a stream and writes them as N-Quads, in `--to`,
  or in the format of `--output`. `--syntax` names the input format when the extensions
  don't, and `--base` the base IRI (as for `load`, `query`, `update`, `validate`, `infer`,
  `entail` and `diff`, #2254). `--validate` only checks each file and prints its first
  error; `--count` prints how many triples each holds. Either exits with status 1 when a file
  is not valid.

## Coming from Fuseki

| Fuseki | TripleTrail |
|---|---|
| `fuseki-server --loc=DB /ds` | `tripletrail serve --location DB --dataset ds` |
| `tdb2.tdbloader` | `tripletrail load --location DB --dataset ds files...` |
| `arq`, `tdb2.tdbquery` | `tripletrail query --data files... \| --location DB --dataset ds --query (text\|@file\|q.rq)` ([offline tools](#offline-tools)) |
| `tdb2.tdbupdate` | `tripletrail update --location DB --dataset ds --update ...` (or `--data files... --output new.nq`) |
| `tdb2.tdbdump` | `tripletrail dump --location DB --dataset ds [--graph IRI] [--format nq\|trig\|ttl\|nt]` |
| `riot` (`--output`, `--validate`, `--count`) | `tripletrail convert files... [--to FORMAT \| --output file] [--validate] [--count]` |
| assembler file (`fuseki-server --config`) | `tripletrail serve --config tripletrail.yaml` ([configuration file](#configuration-file)), `TRIPLETRAIL_*` variables and the admin API |
| `/$/datasets`, `/$/backup`, `/$/backups-list`, `/$/tasks`, `/$/stats`, `/$/server`, `/$/ping` | same paths and keys |
| `POST /$/compact/{ds}` (TDB2 compaction) | the same path: a `Compact` task (`202`, `taskId`) that folds the write-ahead log now and then, for a dataset on disk, compacts its dictionary online (#760): the terms no quad uses any more are dropped while the dataset serves. The task's `message` says what it did (`dataset kg compacted: D of T terms dropped, checkpoint A instead of B`, `dataset kg has no dead terms`, or why it gave up: writes outran it, a bulk load or another checkpoint came in between, reads still ran after 10 s or a write held the store for as long, another compaction ran). A task that gave up changed nothing and ends with `"success": false`; it is not tried again, so ask again later (#1618). Queries go on while the compacted data is built and caught up. At the cutover, queries, updates and other requests to the dataset wait for it, which takes at most 250 ms for the last running ones plus the time to apply the last writes and switch to the new checkpoint; a slow query is waited for without holding other queries back. `/$/ping`, `/$/ready`, `/$/metrics` and the web UI never wait. The spatial index, routing graphs and cached results are built again afterwards, so the first queries that use them are slower The server also compacts a dataset by itself once enough of its terms are dead (`--auto-compact`, see [Operations](#operations)); one compaction runs at a time, so a request during another gives up. `deleteOld` has nothing to do (#831) |
| `/$/validate/query`, `update`, `data`, `iri`, `langtag` | the same paths, GET or POST, parameters `query`, `update`, `data` (with `languageSyntax`, Turtle by default), `iri` (one or more) and `langtag`; JSON with `input`, `errors` (`parse-error`, `parse-error-line`, `parse-error-column`) and `warnings`, or for IRIs `iris` with each `iri`'s `error` list, and for a language tag `valid` (#831) |
| RDF Patch service `POST /{ds}/patch` (`application/rdf-patch`) | the same path: `A` and `D` rows (triples or quads), `PA`/`PD` prefixes, `TX`/`TC`/`TA` (an aborted transaction's rows are left out) and `H` headers, applied as one SPARQL update with the update service's access checks, `200` as Fuseki answers; a `D` row with a blank node is refused (400), since an update can't name one (#831) |
| `POST /$/sleep?interval=ms`, `GET /$/logs` | a `Sleep` task (10 minutes at most); a plain-text note on where the log goes (stderr, `--request-log`) (#831) |
| Java functions and property functions (Fuseki modules) | SHACL-AF `sh:SPARQLFunction`s and `--functions` ([user-defined functions](validation-and-reasoning.md#user-defined-functions)); the spatial, text and path property functions are built in |
| `tdb2:unionDefaultGraph true` | `--union-default-graph ds` (or `unionDefaultGraph=true` in the admin API) |
| shiro.ini admin password | `--admin-token` (Bearer) |
| shiro.ini write access to datasets | `--update-token` (Bearer) |
| shiro.ini users and roles | `--auth-config` with users who sign in with HTTP Basic (`tripletrail import-shiro shiro.ini`), API keys or trusted headers ([Authentication](#authentication)) |
| `jena-text` | `text:query` and `tt:search` on TripleTrail's own full-text index |
| SHACL service `fuseki:shacl` (`POST /ds/shacl?graph=&target=`) | the same: `POST /{ds}/shacl` ([below](#shacl-service)) |
| jena-geosparql `spatial:` property functions and its spatial index | the same `spatial:` calls on TripleTrail's own spatial index, nothing to configure ([spatial](spatial.md#jenas-spatial-search-spatial)) |
| `GenericRuleReasoner` rule files | `tripletrail import-jena-rules rules.txt > rules.ttl` prints them as SHACL-AF SPARQL rules for `tripletrail infer --shapes` or a dataset's shapes: the body's triples and builtins (comparisons, `noValue`, arithmetic, `strConcat`, `uriConcat`, `regex`, `makeTemp`, `now`, …) become the `WHERE`, the head the `CONSTRUCT`, and `<-` rules run forward; rules with functors, builtins in the head or `table` are left out and listed, and `@include` is not read |
| RDFS inference assembler (`ja:reasoner`) | `tripletrail serve --rdfs ds` keeps RDFS materialised in a named graph (`urn:tripletrail:inferred`, or `--rdfs ds=GRAPH`), up to date with every write; `--owl-rl ds` the same with the OWL 2 RL rules; `tripletrail entail` materialises it once; `tripletrail infer` runs SHACL-AF rules |

The answers to queries and updates are compared with Apache Jena's in a test of the repository
(`crates/tripletrail/tests/fuseki/`). The few that differ on purpose are in
[answers that differ from Fuseki](guide/11-fuseki.md#answers-that-differ-from-fuseki).

The SPARQL endpoints follow the SPARQL 1.1 Protocol as Fuseki does: `default-graph-uri` and
`named-graph-uri` set a query's dataset, `using-graph-uri` and `using-named-graph-uri` an
update's, and relative IRIs resolve against the endpoint's URL. A request that repeats `query`
or `update`, sends one in both the body and the URL, or names a charset other than UTF-8 is
refused. A successful update is answered `200` with a short HTML page, as Fuseki answers
it (clients written for Fuseki check for `200`; the protocol also allows `204`). Graph
Store `PUT` and `POST` also take `multipart/form-data` uploads, one file per
part; a `POST` without `?graph` adds to the default graph, as on Fuseki, where the protocol
would create a new graph. `NOW()` is the server's local time with its offset
(`2026-11-12T00:41:35.123+01:00`), as Jena gives it, not UTC: a rule that takes today's date
from `SUBSTR(STR(NOW()), 1, 10)` sees the same day as on Fuseki. Run the server with `TZ` set
to change it. `IF` and `COALESCE` give back the term of the branch they pick as it is stored, as
Jena does: a loaded `28.0e0` or `07` keeps its text, also when another branch is computed
(it used to come back as `"28"^^xsd:double` then). `MIN` and `MAX` order values as Jena's `NodeValue.compareAlways` does (#517):
by kind first (IRIs, plain strings, language-tagged strings by tag, numbers, booleans, dates
and times, durations, other datatypes last), then by value, and equal values by their text, so
`MAX` of `3.0`, `3` and `3.0e0` is `3.0e0` and a plain string is below every number. `ORDER BY`
keeps SPARQL's order of terms (blank nodes, IRIs, then literals), and orders literals by the
same kinds first (#148), then by value within a kind, and values of a kind that don't compare
(different datatypes, language strings of different tags) by datatype and then their text: a
number and a string compare only as written, so sorting a mix of them as written made a cycle
(`2 < 10`, `10 < "1z"`, `"1z" < 2`) and the sort failed with a 500. Durations are ordered by one
number of seconds, a month being 1/12 of 365.2425 days, then by datatype and text: XSD leaves
`P1M` and `P30D` unordered, and the order it does give is kept. Numbers are compared as doubles, and an integer or decimal
equal to another number as a double then by its exact value, so large integers keep their order. Both read a date, time or dateTime without a timezone as UTC
when it meets one with a timezone (#78), as Jena's F&O comparison does, and order values of the
same instant by their text: XSD leaves `2020-01-01T03:00:00` and `2020-01-01T02:00:00+02:00`
unordered, which made a sort of such values panic. `FILTER` and `BIND` do not: when only one of
two dates or times has a timezone, `<`, `>`, `=`, `!=` and the like have a value only if they are more
than 14 hours apart, which no timezone can change, and `-` never has one. An `xsd:time` or a date is compared the same way.
So `FILTER(?departure > NOW())` leaves out the local times near now, as in Jena. To lose no row,
give those times their timezone, `ADJUST(?departure, "PT1H"^^xsd:dayTimeDuration) > NOW()` (a value
that has a timezone keeps its instant), or compare with a value that has none either;
`--time-offset` is for the temporal functions and does not count here. An answer in which such a
comparison had no value has a `TripleTrail-Warning` header, which the log repeats and the Query
page shows (#2241). `NaN` sorts after every other number. Durations add up (#2221): `SUM` and `AVG` of durations give a duration, `?d * 2` and `?d / 2`
too, and `?d / "PT1H"^^xsd:dayTimeDuration` gives a decimal, here the hours. Durations and numbers
in one `SUM` are an error, and so is a product or an average of an `xsd:duration` with both months
and days. So a group with an `xsd:yearMonthDuration` and an `xsd:dayTimeDuration` has a `SUM`, an
`xsd:duration` such as `P1MT1H`, but no `AVG`. Months are rounded to whole ones. A division of decimals or integers, `AVG` and `win:avg` give
what Jena's `XSDFuncOp.decimalDivide` gives (#8): the exact quotient when it ends (`1 / 8` is
`0.125`), else 24 digits after the point rounded half to even (`2 / 3` is
`0.666666666666666666666667`). A product of decimals is exact, as Jena's `BigDecimal` product
is (`0.1234567891 * 0.123456789` is `0.0152415787625361999`); it used to give no value past 18
digits after the point. Arithmetic and comparisons read a decimal with more than 18
digits after the point, computed or loaded, at 18 digits rounded half to even. [Conformance](conformance.md) lists the W3C test results.

### Configuration file

`tripletrail serve --config tripletrail.yaml` (or `TRIPLETRAIL_CONFIG`) reads the server's options from
a YAML file (#826). Its keys are the long options of `tripletrail serve`, with `-` or `_`
(`bind`, `location`, `timeout`, `max-body`, `admin-token`, `cors`, …): a value, a list for an
option given several times, `true` for a flag. `datasets` lists the datasets, each a map:

| Key | Means |
|---|---|
| `name` | the dataset's name (required) |
| `path` | a dataset directory to serve, as `--attach name=path`; without it the dataset is `--dataset name` (in `location`, or in memory) |
| `read-only` | with `path`: opened read-only (`:ro`). The datasets of `location` are read-only with `read-only: true` at the top |
| `union-default-graph` | `true`: the default graph is the union of all graphs (`--union-default-graph`) |
| `rdfs`, `owl-rl` | `true`, or the IRI of the graph to keep the entailment in (`--rdfs`, `--owl-rl`) |
| `aliases` | a name or a list of names that answer for the dataset (`--alias`) |
| `text-properties` | an IRI or a list of IRIs whose literals full-text search indexes too (`--text-properties name=IRI`, see [full-text search](full-text-search.md#what-is-indexed)) |
| `examples` | a directory of the dataset's example queries (`--examples name=DIR`) |
| `default-query` | a file with the text of a new query tab for the dataset (`--default-query name=FILE`) |
| `map-view` | the Map page's start view for the dataset, in quotes (`"7/50.8/4.4"`, `--map-view name=ZOOM/LAT/LON`) |
| `time-offset` | the offset, in quotes (`"+01:00"`), at which the temporal functions read dates without a timezone (`--time-offset name=OFFSET`) |

```yaml
bind: 0.0.0.0:3030
# Not loopback, so changes need a token (or auth-config, or open: true) for it to start.
update-token: change-me
admin-token: change-me-too
location: /data/tripletrail
timeout: 30
datasets:
  - name: kg
    union-default-graph: true
    rdfs: true
    aliases: [live]
  - name: rinf
    path: /snapshots/rinf
    read-only: true
```

The file is read as if its options came after the command line's: an option given as a flag,
or set by its environment variable, wins over the file, and datasets given with `--dataset` or
`--attach` replace the file's. An unknown key, or a value of the wrong kind, stops the server
with a message that names it. `GET /$/server` gives the file in use as `configFile`.

`tripletrail config import-fuseki config.ttl [--output tripletrail.yaml]` translates a Fuseki
configuration (the assembler file `fuseki-server --config` reads) into such a file:

| Fuseki | Configuration file |
|---|---|
| `fuseki:Service` with `fuseki:name` | a dataset of that name |
| `tdb2:unionDefaultGraph true` (or TDB1's) | `union-default-graph: true` |
| `tdb2:location` | a comment with the `tdb2.tdbdump` and `tripletrail load` commands that move the data |
| `ja:InfModel` with the RDFS reasoner | `rdfs: true` and `union-default-graph: true`, as the inferred triples are kept in a named graph; the dataset's own named graphs then show in the default graph too |
| `ja:InfModel` with an OWL reasoner | `owl-rl: true` (OWL 2 RL, noted as an approximation) and `union-default-graph: true` |
| `arq:queryTimeout` (server, service or dataset `ja:context`, ms) | `timeout` in seconds (the overall limit, the largest) |
| `ja:data` files of the first dataset | `load` |
| `text:TextDataset`, `geosparql:GeosparqlDataset` | the dataset they wrap (TripleTrail's full-text and spatial indexes are built in) |
| `text:entityMap` fields on other properties than the ones always indexed | `text-properties` |

What it can't carry over is listed at the end of the file as comments, and counted on stderr:
endpoint names other than TripleTrail's standard ones, services with no update endpoint (read-only
in Fuseki), other context settings, other reasoners and dataset types, and `ja:namedGraph`.

### SHACL service

`POST /{ds}/shacl` (#829) validates a dataset against shapes sent with the request, as Fuseki's
SHACL service does. The body holds the shapes, in any RDF format by its `Content-Type`
(Turtle when there is none, or when it is curl's form data); the answer is the W3C validation
report (`sh:ValidationReport` with `sh:conforms` and its `sh:result`s), `200` whether or not
the data conforms, in Turtle or the format `Accept` or `format=` asks for.

- `graph=default` (the default), `graph=union` (the named graphs as one, as
  Jena's union graph: not the default graph), or `graph=` a graph's IRI
  (`404` when the dataset has no such graph).
- `target=` an IRI: only that node, against the shapes that target it.
- SHACL-AF rules in the shapes run first, in memory, and validation sees what they infer;
  SHACL-SPARQL constraints and functions declared in the shapes work as in
  [validation](#validation-and-inference).
- Shapes that do not parse are a `400`, shapes that do not compile a `422`, another method
  than `POST` a `405`. `timeout=` and the dataset's limits apply as for a query: a validation
  that runs longer stops with a `503`, and one whose client closes the connection stops too.
  The time to parse the shapes counts, and the shapes count against the query memory. So does
  the report: one that does not fit is a `503` that names the limit, never a part of the report.
- The data is read from one snapshot of the store, taken when the validation starts. Writes
  go on while it runs and it does not see them (it does not hold the store's dictionary lock
  for the run). The same holds for `/$/datasets/{name}/validate`.
- It needs read access to the whole dataset: a caller limited to some graphs, or under row
  rules, is refused.

Difference from Fuseki: report nodes are blank nodes with other labels.
