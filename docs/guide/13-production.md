# 13. Running TripleTrail in production

This chapter puts the pieces together for a server others depend on: data on disk, backups,
new releases of the data without downtime, limits, monitoring, HTTPS, containers and
encryption at rest. Each section is a starting point; the [server reference](../server.md) has every option.

## A checklist

- Data on disk: `--location /data` (the Docker image's default).
- Access control on ([chapter 12](12-access-control.md)), and `--bind 0.0.0.0:7878` only then.
  On any address but loopback the server refuses to start while writes or admin calls are
  open: it needs `--auth-config`, or both `--update-token` and `--admin-token`, or `--open`.
- HTTPS, from a reverse proxy or the server itself.
- The addresses of a reverse proxy or ingress in the auth configuration: see
  [behind a reverse proxy](#behind-a-reverse-proxy-or-an-ingress).
- `--timeout` so that no query or SHACL validation holds the server for long, and limits per dataset or caller
  if many people share it.
- Backups on a schedule, kept somewhere else.
- The data, backups, write-ahead log archive, temporary files and logs on an encrypted
  volume: see [encryption at rest](#encryption-at-rest).
- `/$/ready` for the load balancer, `/$/metrics` for Prometheus.
- The operator's part of the [security model](../security.md#the-operators-part): host names,
  the proxy, least privilege for remote sources, and who may read the files and logs.

## Backups

Start a server on a dataset on disk, with an admin token:

<!-- test: run -->
```sh
tripletrail load --location data --dataset rail_v1 network.ttl
```

<!-- test: serve -->
```sh
tripletrail serve --location data --dataset rail_v1 --alias rail=rail_v1 --admin-token adm1n
```

A backup runs in the background and writes gzipped N-Quads, which any RDF tool reads, to
`data/backups`:

<!-- test: run -->
```sh
curl -s -X POST -H 'Authorization: Bearer adm1n' 'http://localhost:7878/$/backup/rail_v1'
```

<!-- test: output contains -->
```text
"file":"rail_v1_
.nq.gz"
"taskId":
```

- `kind=store` writes a copy of the store instead, which restores without parsing: faster for
  large datasets.
- `GET /$/backups-list` lists the backups, and `POST /$/backups/{file}/verify` checks one.
- A file that is cut off or damaged is not restored: the answer is a `422` that says so, and no
  dataset is left behind.
- `tripletrail canon --digest`, `load`, `query` and the other commands read a `.nq.gz` backup as it
  is, so you can check a copy on another machine: its digest is the one that
  `POST /$/digest/rail_v1` gave when the backup was made.
- `--backup-keep 7` keeps the newest seven backups of each dataset.
- `POST /$/datasets?name=rail_restored&type=disk&from={file}` restores one as a new dataset,
  and with `--wal-archive` a store backup restores to any moment after it (`until=`).

Run backups from cron or your scheduler with `curl`, and copy `data/backups` off the machine.
The **Tasks & backups** page of the web UI does the same by hand. It says what each list is for
and links to this chapter, as the Access pages link to [Access control](12-access-control.md);
the book button in the top bar opens the guide where it shows the page you are on (the Map page
opens [The Map page](10-maps-and-apis.md#the-map-page)). Those links go to docs.tripletrail.eu: a
server whose users cannot reach it serves [its own copy](#without-internet-access) with
`--docs-dir`, or points them elsewhere with `--docs-url` (an http(s) URL, or a path on the server
such as `/docs`). See [backups](../server.md#backups).

## New data without downtime

Clients query the stable name `rail`, an alias that points at a version, `rail_v1`. Build the
next version offline, next to the running server, here with one more station:

<!-- test: file extra.ttl -->
```turtle
@prefix ex: <https://example.org/rail#> .
ex:BRG a ex:Station .
```

<!-- test: run -->
```sh
tripletrail load --location data --dataset rail_v2 network.ttl extra.ttl
```

Attach it read-only, then point the alias at it. Requests already running finish on the old
version; new ones see the new one at once:

<!-- test: run -->
```sh
T='Authorization: Bearer adm1n'
curl -s -o /dev/null -X POST -H "$T" 'http://localhost:7878/$/datasets?name=rail_v2&location=data/rail_v2&mode=read-only'
curl -s -o /dev/null -X POST -H "$T" 'http://localhost:7878/$/datasets/rail/swap?to=rail_v2'
curl -s http://localhost:7878/rail/query -H 'Accept: text/csv' \
  --data-urlencode 'query=SELECT (COUNT(?s) AS ?stations) WHERE { ?s a <https://example.org/rail#Station> }'
```

<!-- test: output -->
```text
stations
11
```

To roll back, swap to `rail_v1` again. `release=true` on the swap detaches the old version
once it is idle. A read-only dataset is memory-mapped, so it opens at once and shares memory
with every process that maps it. Pipelines can write such a folder for you with a `publish`
step ([chapter 8](08-pipelines.md)). See
[releasing a new version](../server.md#releasing-a-new-version-without-downtime).

Each release leaves the old version's directory behind. Once you no longer need to roll back
to it, add `delete-files=true` to a swap with `release=true`: the old version is detached
once it is idle, and its directory removed. Here `rail_v3` replaces `rail_v2`, whose
directory goes:

<!-- test: run -->
```sh
tripletrail load --location data --dataset rail_v3 network.ttl extra.ttl
```

<!-- test: run -->
```sh
T='Authorization: Bearer adm1n'
curl -s -o /dev/null -X POST -H "$T" 'http://localhost:7878/$/datasets?name=rail_v3&location=data/rail_v3&mode=read-only'
curl -s -o /dev/null -X POST -H "$T" 'http://localhost:7878/$/datasets/rail/swap?to=rail_v3&release=true&delete-files=true'
for i in $(seq 100); do [ -d data/rail_v2 ] || break; sleep 0.1; done
ls -d data/rail_v?
```

<!-- test: output -->
```text
data/rail_v1
data/rail_v3
```

Without `release=true`, `delete-files=true` is refused with a `400`: the files of a version
that stays attached are never removed. Only a dataset directory is removed, as by
`DELETE /$/datasets/{name}?delete-files=true`.

The server keeps what the admin API set up, so that it is still there after a restart. A
server with `--location` records each dataset on disk that `POST /$/datasets` made or
attached, and every alias as it was last swapped, in `.datasets.json` in that folder. At the
next start it serves them again after the datasets of its start flags. A flag that names the
same dataset wins. `--alias` only gives an alias its first target, so a restart doesn't undo
the last swap. A version that a swap or a `DELETE` removed with its files stays away after a
restart, even when a unit file or a Helm value still says `--dataset rail_v1`: the log says that it
is not served, and `POST /$/datasets` can make a dataset of that name again. A version that was
only released, without `delete-files=true`, still has its files, so its flag serves it again:
take it out of the flags. A dataset whose folder is gone is left out with a warning in the log. Datasets
in memory, and those on a server without `--location`, are not kept, and the answer to
`POST /$/datasets` says so with `"kept": false`.

## Disk space

`tripletrail disk-usage` shows what a dataset on disk takes: its files by kind, and the
dictionary (`dict.bin`, the text of every IRI and literal) by kind of term. It reads the
dataset without changing it, so run it on a dataset no server has open, here a fresh one:

<!-- test: run -->
```sh
tripletrail load --location data --dataset sized network.ttl
tripletrail disk-usage --location data --dataset sized
```

<!-- test: output contains -->
```text
sized:
dict.bin
dictionary keys:
  kind                 keys      bytes      %   datatype  namespace
  iri                    35
  wktBinary              22
dead terms (no quad uses them; the dictionary only grows): 0 of
```

The `.seg` files are the eight quad indexes. In a dataset without named graphs the four
whose names start with `g` read the blocks of the other four and are only a few percent of
their size; the first quad in a named graph gives them blocks of their own.

The `datatype` column is what the datatype IRIs repeated in every typed literal take, and
`namespace` what the namespaces (up to the last `/` or `#`) of the IRIs written in full take.
IRIs keep their namespace once: an IRI that shares one with an earlier IRI refers to it, so
only the first of each namespace is written in full. `--json` gives the
same as JSON. Keys written since the last checkpoint are counted with the dictionary but are
still in `wal.log`; the output says so when there are any.

The last line counts the dead terms: the IRIs and literals that no quad uses any more,
since a delete removes the quad but leaves its terms in the dictionary. Their keys stay in
`dict.bin` and a geometry's in `geoms.bin` too, so a dataset that keeps replacing values (new
timestamps, measurements or geometries each time) grows by them. Numbers, booleans and dates
are kept in the quads themselves and never count. A fresh load has none; in JSON they are under
`deadTerms` (`terms`, `dead`, `keyBytes`, `geometryBytes`).

`wktBinary` is WKT kept only in binary form. A new dataset keeps a WKT literal that way
whenever its text can be written back from the geometry exactly, as it usually can for data
written by a tool with a fixed number of decimals; otherwise the text is kept, in `wkt`, and
its geometry in `geoms.bin`. Queries give the same text either way. A query that outputs many
WKT literals is slower, since each is written back (on 290,000 OpenStreetMap geometries, 1.9 s
instead of 1.3 s for all of them); spatial filters and joins are not. On that OpenStreetMap
extract of Norway the store takes 178 MB instead of 731 MB with the text kept: coordinates
with a fixed number of decimals are kept as small integers, each the step from the one before.

`--keep-wkt-text` keeps the text of every WKT literal, for a new dataset or to turn it off on
an existing one; `--render-wkt` turns binary form on for a dataset made before it was the
default:

<!-- test: run -->
```sh
tripletrail load --location data --dataset texts --keep-wkt-text network.ttl
tripletrail disk-usage --location data --dataset texts
```

<!-- test: output contains -->
```text
geoms.bin
  wkt                    22
```

The setting stays with the dataset. Only `tripletrail load` makes binary form the default:
on-disk datasets the server creates keep the WKT text, as do other storages. See [the
store](../store.md).

When the disk is full, a write is refused with `507` and a text that says so. Nothing of it is
kept, also not after a restart, so a client can send it again. Reads still work, and the server
starts and stops as usual. Free space on the disk, or make it larger, and the next write is
taken without a restart. Only when the text asks for a restart, because the disk failed while a
write was brought to it, the server takes no more writes until then. Watch the free space of the
volume of `--location` as well as the server's own figures: a checkpoint needs room for a second
copy of what changed.

## Read replicas

For more query capacity, or a copy in another place, a replica follows a leader's dataset and
applies each of its transactions, in order:

```sh
tripletrail serve --location /replica --follow rail=http://leader:7878/rail --follow-token "$ADMIN_TOKEN"
```

A replica takes over the data, not the leader's configuration. If the leader has an
`--auth-config` with policies ([chapter 12](12-access-control.md)) or `--limits`, start the
replica with the same files, or it lets everyone read the whole copy:

```sh
tripletrail serve --location /replica --follow rail=http://leader:7878/rail --follow-token "$ADMIN_TOKEN" \
  --auth-config auth.json --limits limits.json
```

The replica's log has a warning when it lets more people read than its leader does.

A shape pack and the shapes that you made on the Shapes page
([chapter 6](06-validation-and-reasoning.md)) stay on the leader too, and the replica's log says so.
Keep their files somewhere else as well: after a promotion you
put them on the new leader, with `PUT /$/datasets/rail/shapes/pack` and
`PUT /$/datasets/rail/shapes/files`.

A replica answers queries only. `/$/status` shows how far behind it is. Leave room in its
`--location` for the largest transaction the leader commits: the replica collects a long one in a
file there before it applies it.

A replica lags its leader by a moment, a few milliseconds even while the leader takes thousands of writes a second. To read your own write from a replica, take the
`TripleTrail-Version` header from the leader's answer to the write and send it with the read. The
replica waits until it has that write, for up to 10 seconds:

```sh
version=$(curl -s -D - -o /dev/null --data-urlencode 'update=INSERT DATA { <x:a> <x:b> <x:c> }' \
  http://leader:7878/rail/update | grep -i '^tripletrail-version:' | cut -d' ' -f2 | tr -d '\r')
curl -H "TripleTrail-Min-Version: $version" --data-urlencode 'query=ASK { <x:a> <x:b> <x:c> }' \
  http://replica:7878/rail/query
```

The JavaScript client and the Python package have this built in: see
[reading your own writes](14-high-availability.md#stale-reads-and-reading-your-own-writes).

To lose no answered write when the leader's machine dies, start the leader with
`--sync-replicas 1`: each write then answers only once a replica holds it too (a millisecond or
two more per write), and its `TripleTrail-Replicas` header says how many do. If no replica answers
within 10 seconds (`--sync-timeout`), the write answers anyway and the leader logs a warning;
the writes after it answer at once (with `TripleTrail-Replicas: 0`) instead of each waiting 10
seconds, until a replica has caught up, when writes wait for it again. `GET
/$/replication/rail` with the admin token shows whether writes wait (`sync.waiting`) and where
each replica stands.

When the leader's machine is lost, promote a replica: it stops following, takes writes, and
notes in its history where on the old leader's timeline it took over. Promote the replica that
is furthest along: `offset` and `generation` under `replica` in its `/$/status`. With
`--sync-replicas 1` and two replicas, only one of them may hold the last answered write.
Stop the old leader first, if it still runs, so that only one server takes writes:

```sh
curl -X POST -H "Authorization: Bearer $ADMIN_TOKEN" 'http://standby:7878/$/replication/rail/promote'
```

A promotion raises the dataset's epoch (`epoch` in the answer), a number that never goes back.
A replica that has read from the new leader refuses a leader with a lower epoch: if the old
leader comes back, the replica does not copy the writes it took, and its `/$/status` says why.
The old leader's own clients still reach it, so stop it all the same.

A promoted replica keeps serving what its own start flags and `.datasets.json` name. It does
not take over the datasets and aliases that the old leader's admin API made, because those
are not replicated: create them on the new leader again, or start it with flags that name them.

To have the servers elect a new leader themselves, without a promotion by hand, run them with
`--failover` and an etcd: see [chapter 14](14-high-availability.md).

Give the other replicas every server that may become the leader. A replica reads from the
first that answers. When that one is down, or on another timeline, it moves to the server
that took over at the replica's position, and goes on from there without copying the data
again. A replica that was behind (or ahead of) the one promoted copies a new base from it:

```sh
tripletrail serve --location /replica --follow-token "$ADMIN_TOKEN" \
  --follow rail=http://leader:7878/rail,http://standby:7878/rail
```

A promoted replica stays the leader when it restarts, with or without its `--follow` on the
command line, and with no `--dataset`. To make it a replica again, or the old leader a
replica of the new one, start it with a fresh `--location` and a `--follow` to the leader. A load balancer sends writes to whichever server answers 200 on
`/$/role/{name}`. The leader answers `leader`. A replica answers 503 with `follower`, and a
read-only dataset answers 503 with `read-only`:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/role/rail_v1'
curl -s 'http://localhost:7878/$/role/rail'
```

<!-- test: output -->
```text
leader
read-only
```

See [read replicas](../server.md#read-replicas).

## Limits

- `--timeout 120` stops queries and updates after 120 seconds (a request may ask for less). On
  Linux they also stop when their client closes the connection, an update only before it
  commits. Set `--timeout` all the same: a proxy in front may keep its connection to the server
  open after its own client left.
- `--map-timeout 60` (the default) stops a request of the map or the OGC API after 60 seconds,
  all its queries together; on Linux such a request also stops when its client closes the connection,
  so a page reloaded while a slow map request runs does not keep a worker thread busy. This
  holds for plain HTTP, for the server's own TLS (`--tls-cert`), and behind a reverse proxy that
  closes its connection when its client leaves (nginx and Caddy do). `0` lifts the limit.
  The queries of those requests take turns, at most one per core at once, so a map panned
  with a filter cannot fill the server's memory with hundreds of queries at once.
- `--tile-max-age 3600` (the default) lets browsers keep a map tile for an hour without asking
  again, and a CDN or proxy in front keep those anonymous callers ask for, when the tile's URL
  names the data it shows (`?v=`, as the Map page asks). A write gives new URLs, so a kept tile
  is never of older data. Signed-in callers' tiles are kept by their browser only, and those of
  a caller limited to some graphs or rows are not kept at all. Tightening anonymous access does
  not reach tiles already kept: purge the CDN then, or run with `0`, which asks the server
  about every tile again.
- `--keep-alive-timeout 60` (the default) closes a connection that sends nothing for 60
  seconds, between requests or in the middle of one, so that clients that keep connections
  open and forget them do not pile up: each open connection holds a thread. An answer that
  takes longer is still sent whole, and the connection closes after it. A client that takes
  nothing of its answer for that long, or sends next to nothing of its request, is cut off
  too; a slow line that keeps moving is not. `0` keeps connections open until the client
  closes them, which suits a reverse proxy with a pool of its own; a negative number stops
  the server at start:

<!-- test: run fails -->
```sh
tripletrail serve --keep-alive-timeout=-1
```

<!-- test: output contains -->
```text
--keep-alive-timeout takes a positive number of seconds, or 0
```

- `--max-rows 100000` caps the rows of one answer.
- `--query-memory 2G` bounds the memory of one query. `queryMemory` in the limits file sets
  a lower limit for one dataset, and a request may ask for less with `query-memory`. A map
  tile, facet count or OGC API page holds that limit for all of its queries together (1 GiB
  without either), and the built-in services (`pgr`, `path`, `window`, `st`) of one query share
  its limit: the network that a routing function reads has to fit in it, with its paths and
  rows. A query
  whose joins, sorts and groups together would hold more fails with 503 instead of taking the
  server's memory, and so does a spatial join of two large sides that would not fit even read
  in parts. One call of a geometry function or aggregate may hold what is left of the limit, at most 1 GiB,
  and fails the query with 503 when it needs more. Long texts that a query computes count too,
  and one computed value may take a quarter of the limit (at least 16 MiB and at most 256 MiB):
  a longer one fails with 400:

<!-- test: run -->
```sh
q='SELECT (COUNT(*) AS ?n) { SELECT DISTINCT ?s ?x { ?s ?p ?o . ?x ?q ?y } }'
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:7878/rail_v1/query \
  --data-urlencode "query=$q" --data-urlencode 'query-memory=16KB'
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:7878/rail_v1/query \
  --data-urlencode "query=$q"
```

<!-- test: output -->
```text
503
200
```

- `--limits limits.json` sets, per dataset, how many requests run at once, a queue, timeouts
  and disk and memory quotas, and per caller a request rate. See
  [operations](../server.md#operations). A write that finds a dataset over its memory
  quota first drops the indexes its queries built (full-text, spatial, range), which the
  next query that needs one builds again; only when the data alone is over the quota are
  writes refused. The range indexes that `serve` builds at start take at most an eighth of
  the dataset's memory quota or of `--memory-limit`; it leaves the rest to the queries that
  need them, and its log line says how many it left.
- With a limits file, the **Limits** section of a dataset's dialog on the Datasets page of
  the web UI sets that dataset's limits: requests at once, the queue, timeouts, rows, upload
  size, query memory and the disk and memory quotas, with the dataset's memory and disk use
  next to its quotas. Saving writes the file and applies at once; **Use the defaults** removes
  the dataset's entry. It does what `PUT /$/limits/{name}` does, which this server, started
  without `--limits`, refuses:

<!-- test: run -->
```sh
curl -s -X PUT -H 'Authorization: Bearer adm1n' 'http://localhost:7878/$/limits/rail_v1' \
  -d '{"maxConcurrent": 2}'
```

<!-- test: output -->
```text
The server has no limits file: start it with --limits FILE (the file may hold {})
```

- A query can carry its own hints in `#pragma tt.…` comment lines: `#pragma tt.timeout 5s`
  stops it sooner than the server's timeout. When the planner gets a query wrong,
  `#pragma tt.optimizer off` keeps the written join order. `/explain` shows the hints it
  ran with:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/rail_v1/explain' --data-urlencode 'query=#pragma tt.optimizer off
SELECT * WHERE { ?s ?p ?o } LIMIT 1' | grep -o '"hints":\[[^]]*\]'
```

<!-- test: output -->
```text
"hints":["#pragma tt.optimizer off"]
```

  Queries written for Blazegraph (Wikidata's query service) keep working: their `hint:`
  triples are taken out before the query runs, and `hint:optimizer "None"` keeps the written
  join order too:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/rail_v1/explain' --data-urlencode 'query=PREFIX hint: <http://www.bigdata.com/queryHints#>
SELECT * WHERE { hint:Query hint:optimizer "None" . ?s ?p ?o } LIMIT 1' | grep -o '"hints":\[[^]]*\]'
```

<!-- test: output -->
```text
"hints":["#pragma tt.optimizer off"]
```

- The id executor (`--executor ids`, the default) answers a `SELECT` whose pattern runs on
  term ids (joins, `OPTIONAL`, `MINUS`, filters, `ORDER BY`, `DISTINCT`) straight from the id
  tables, without the term evaluator: a query that returns many rows comes back up to twice
  as fast, and an `OPTIONAL` several times. Anything else goes to the evaluator, and the
  answers are the same. `/explain` says which executor answered:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/rail_v1/explain' --data-urlencode 'query=SELECT ?s ?type WHERE { ?s a ?type }' | grep -o '"executor":"[a-z]*"'
```

<!-- test: output -->
```text
"executor":"ids"
```

  `--executor spareval` sends every query to the evaluator, as before; one query can ask
  for it with `#pragma tt.executor spareval`. `/explain` then shows the evaluator's plan,
  without an `executor`, and the hint it ran with:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/rail_v1/explain' --data-urlencode 'query=#pragma tt.executor spareval
SELECT ?s ?type WHERE { ?s a ?type }' | grep -o '"executor":"[a-z]*"\|"hints":\[[^]]*\]'
```

<!-- test: output -->
```text
"hints":["#pragma tt.executor spareval"]
```

  All hints are listed under [query hints](../server.md#query-hints).

## Monitoring

The **Server** page of the web UI shows, at a glance, what the server already keeps count of:
the version and uptime, the memory the process uses against `--memory-limit`, the free space
where the datasets live, the requests being answered and the requests per minute, and the share
of queries the result cache answered. Below that, one row per dataset gives its triples, its
size on disk and in memory, its requests per minute, its cache hits, whether its spatial index
is built, and when it last took a write and was last backed up. The figures refresh every 10
seconds while the page is open, and pause while the browser tab is hidden. None of them scans
the data, so the page stays fast on a large store. For alerts and history, scrape the endpoints
below instead.

- `/$/ping` answers while the process lives (liveness); `/$/ready` answers `200` once every
  dataset is open and indexed (readiness), and `503` before. A request for a dataset that isn't
  open yet also answers `503`, with `Retry-After`, so a client that gets it can try again; `404`
  means that there is no such dataset. After a bulk load the server
  builds the spatial index again by itself, so `/$/ready` turns `200` without a spatial query
  asking for it. A script or dashboard that shows
  the state rather than routing traffic asks `/$/ready?report`, which answers `200` either
  way, with `ready` in its body. The body names the datasets to callers who may see them; a closed
  server tells a probe without a key only how many there are. The Docker image's health check calls
  `tripletrail health`.

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/ready?report' | grep -o '"ready":[a-z]*'
```

<!-- test: output -->
```text
"ready":true
```

- `/$/metrics` is in the Prometheus format: requests, durations, timeouts, triples, cache
  hits and more:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/metrics' | grep '^tripletrail_triples'
```

<!-- test: output unordered -->
```text
tripletrail_triples{dataset="rail_v1"} 158
tripletrail_triples{dataset="rail_v3"} 159
```

- For datasets on disk it also has the write-ahead log, commits and checkpoints with their
  times, runs waiting to be merged, and the check of the files; for read replicas their lag,
  and on a leader the replicas it hears from. `rail_v1` has taken no writes since this server
  started (`rail_v3`, read-only, has no commits to count):

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/metrics' | grep '^tripletrail_commits_total'
```

<!-- test: output unordered -->
```text
tripletrail_commits_total{dataset="rail_v1"} 0
```

- `tripletrail_dataset_memory_bytes` is the heap a dataset holds, by part: what a `maxMemory`
  quota counts. An index counts once a query has built it, so a search or a spatial query
  can take a dataset over its quota and stop its writes: give `maxMemory` room for about
  twice the data when the spatial, full-text, vector and range indexes are all in use. Over
  the quota, the map's caches go first, then those indexes, each built again when needed:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/metrics' | grep '^tripletrail_dataset_memory_bytes{dataset="rail_v1"' | cut -d' ' -f1
```

<!-- test: output unordered -->
```text
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="dictionary"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="quads"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="geometries"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="spatialIndex"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="textIndex"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="vectorIndexes"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="rangeIndexes"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="resultCache"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="routingNetworks"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="unionCopies"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="stringRanks"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="mapCaches"}
tripletrail_dataset_memory_bytes{dataset="rail_v1",part="readerCaches"}
```

  `/$/stats/rail_v1` has the same parts under `memory`. `stringRanks` is the order of the
  dataset's IRIs and strings that `MIN`, `MAX` and `ORDER BY` read, and `mapCaches` what the
  map and the OGC API keep of it: collections, tiles, facet counts and their labels, and each
  feature's facet values, box and drawn geometry. `readerCaches` is what the REST API, GraphQL
  and the Search page keep of it: the collections the shapes give each reader, the GraphQL
  schema made of them, the counts of each class and the history of the shapes read so far.

- `tripletrail_budget_trips_total` counts, per dataset, the queries that ran into a budget:
  stopped by its query memory (`memory`; the 503 above is one), refused for more rows than `max-rows` (`rows`), or
  cut at `max-rows` with `partial=true` (`partial`). Timeouts have their own
  `tripletrail_timeouts_total`. A query asking for at most one row of a larger result is
  refused, and counted:

<!-- test: run -->
```sh
curl -s -G -o /dev/null -w '%{http_code}\n' 'http://localhost:7878/rail_v1/query' \
  --data-urlencode 'query=SELECT * WHERE { ?s ?p ?o }' --data-urlencode 'max-rows=1'
curl -s 'http://localhost:7878/$/metrics' | grep '^tripletrail_budget_trips_total{dataset="rail_v1"'
```

<!-- test: output unordered -->
```text
413
tripletrail_budget_trips_total{dataset="rail_v1",budget="memory"} 1
tripletrail_budget_trips_total{dataset="rail_v1",budget="rows"} 1
tripletrail_budget_trips_total{dataset="rail_v1",budget="partial"} 0
```

- On an Enterprise server, `tripletrail_license_expiry_timestamp_seconds` is when the licence
  ends. Administrators see the same on the Server page, and a warning over every page from 30 days
  before. This Prometheus rule tells you two months ahead, and when the server has no licence that
  it accepts (`job="tripletrail"` is the name of your scrape job):

```yaml
groups:
  - name: tripletrail-licence
    rules:
      - alert: TripleTrailLicenceEnds
        expr: tripletrail_license_expiry_timestamp_seconds - time() < 60 * 86400
        for: 1h
        annotations:
          summary: "The TripleTrail licence of {{ $labels.instance }} ends in {{ $value | humanizeDuration }}"
      - alert: TripleTrailLicenceMissing
        expr: up{job="tripletrail"} == 1 unless on (instance) tripletrail_license_expiry_timestamp_seconds
        for: 1h
        annotations:
          summary: "{{ $labels.instance }} has no TripleTrail licence that it accepts"
```

- For Grafana, import [`deploy/grafana/tripletrail.json`](../../deploy/grafana/tripletrail.json)
  (Dashboards → New → Import) and pick your Prometheus data source: requests, errors,
  latency, timeouts, limits and memory per dataset, commits, checkpoints and the
  write-ahead log, and replica lag.
- `--log-requests` writes a JSON line per request, and `--slow-query-ms 2000` logs the full
  text of slow queries. Slow map, OGC API, REST, GraphQL and search requests get a
  `slow_request` line with their path and parameters and where their time went: each query
  they ran inside (its time and hash; its text with `--slow-query-texts`) and steps such as
  counting facets or drawing a tile. A slow facets request whose time is all in one query
  points to that query; see [the slow query log](../server.md#operations).
- `--otlp-endpoint http://collector:4318` (or `OTEL_EXPORTER_OTLP_ENDPOINT`) sends an
  OpenTelemetry trace of every request to an OTLP collector (Jaeger, Grafana Tempo, the
  OpenTelemetry Collector): a span per request, with its steps (`sparql.prepare`,
  `sparql.evaluate`, `http.send`) as children. A client that sends a `traceparent` header
  sees TripleTrail's spans inside its own trace. `--otlp-sample 0.1` traces one request in ten.
  See [operations](../server.md#operations).

## HTTPS

Behind a reverse proxy (nginx, Traefik, an Ingress) that ends TLS, nothing changes in
TripleTrail. To serve HTTPS itself, give it the certificate and key; a renewed certificate is
picked up without a restart:

```sh
tripletrail serve --location /data --dataset rail \
  --tls-cert /etc/letsencrypt/live/kg.example.org/fullchain.pem \
  --tls-key /etc/letsencrypt/live/kg.example.org/privkey.pem
```

## Behind a reverse proxy or an ingress

A server that strangers can reach belongs behind a proxy that limits how many connections one
address may hold (`limit_conn` in nginx) and how long the body of a request may take
(`read_body` among Caddy's `timeouts`): many clients that each send slowly could else keep the
server busy.

Let the proxy speak HTTP/1.1 to the server (`proxy_http_version 1.1` in nginx). A client of
HTTP/1.0, which such a proxy can be, gets an answer of 64 MiB at most, and only once it is whole;
a larger one is refused with a 503.

To the server, every request that a reverse proxy or a Kubernetes ingress passes on comes from
one address: the proxy's. The server counts failed sign-ins and the limits of anonymous callers
by address, so tell it which addresses are proxies. It then takes the client's address from
the `X-Forwarded-For` header the proxy adds. Save as `proxy-auth.json`, with your proxy's
address or range (this one is for a proxy on the same machine):

<!-- test: file proxy-auth.json -->
```json
{ "auth": { "anonymous": true, "apiKeys": [], "trustedProxies": ["127.0.0.1"] } }
```

Here one client sends twelve requests with a key that isn't known, and another sends one:

<!-- test: run -->
```sh
tripletrail serve --bind 127.0.0.1:7880 --dataset rail --load network.ttl \
  --auth-config proxy-auth.json >/dev/null 2>&1 &
until curl -s 'http://localhost:7880/$/ready' | grep '"ready":true' > /dev/null; do sleep 0.1; done
try() {
  curl -s -o /dev/null -w '%{http_code}\n' -H "X-Forwarded-For: $1" -H 'X-API-Key: old-key' \
    'http://localhost:7880/rail/sparql?query=ASK%7B%7D'
}
for i in 1 2 3 4 5 6 7 8 9 10 11 12; do try 198.51.100.7; done | uniq -c | sed 's/^ *//'
echo "another client: $(try 198.51.100.8)"
kill %1
```

<!-- test: output -->
```text
10 401
2 429
another client: 401
```

After ten failures in a minute the first client has to wait. The other has a count of its own,
and a key that is known works from either address. On Kubernetes, list the range the ingress
controller's pods run in: the [chart's README](../../deploy/helm/tripletrail/README.md#access)
has an example. [Behind a reverse proxy](../server.md#behind-a-reverse-proxy) tells what the
server believes of a listed proxy.

## Under a path behind a reverse proxy

When a proxy serves TripleTrail under a path of another site, say `/tt/` of an app's
domain, tell the server the path with `--base-path` (or `TRIPLETRAIL_BASE_PATH`). The proxy
takes the path off before it passes a request on; nginx does that with a slash at the end of
`proxy_pass`:

```nginx
location /tt/ {
    proxy_pass http://127.0.0.1:7878/;
    proxy_set_header Host $host;
}
```

The server then writes the path in front of every link, script and redirect of its pages and
of the URLs in its answers, so the describe pages and the whole web UI work under `/tt/`:

<!-- test: run -->
```sh
tripletrail serve --bind 127.0.0.1:7879 --dataset rail --load network.ttl --base-path /tt >/dev/null 2>&1 &
until curl -s 'http://localhost:7879/$/ready' | grep '"ready":true' > /dev/null; do sleep 0.1; done
curl -s -H 'Accept: text/html' \
  'http://localhost:7879/rail/describe?iri=https%3A%2F%2Fexample.org%2Frail%23BXC' \
  | grep -o 'src="/tt/[^"]*"' | sed -E 's#/assets/[^/]+/#/assets/{version}/#' | sort -u
kill %1
```

<!-- test: output -->
```text
src="/tt/$/ui/base.js"
src="/tt/~/assets/{version}/describe-map.js"
src="/tt/~/assets/{version}/describe.js"
```

(With the tools app off, `--ui admin`, the describe pages load their scripts from
`/tt/$/ui/` too.)

Requests go to the server without the path: `/rail/describe`, not `/tt/rail/describe`. The
web UI's scripts load `/$/ui/base.js` first, which adds the path to the requests they make.
It leaves `/cdn-cgi/` at the root of the site, where a CDN such as Cloudflare answers it, so
Cloudflare's Web Analytics beacon keeps reporting from pages under `/tt/`.

## Behind a proxy for outgoing calls

Some features make the server call out: single sign-on fetches the provider's discovery
document, signing keys and tokens, `--otlp-endpoint` sends traces, a replica (`--follow`) reads
its leader, and shapes come from git or go to a forge for review. Those calls connect directly,
even when `HTTPS_PROXY` is set. Where outgoing traffic must go through a forward proxy, turn
it on with `--outbound-proxy`: `env` takes `HTTPS_PROXY` (or `ALL_PROXY`, then `HTTP_PROXY`)
and `NO_PROXY`, or give the proxy's URL. The password of an authenticated proxy (Basic) can
come from a file or `TRIPLETRAIL_OUTBOUND_PROXY_PASSWORD`, so it is not in the
configuration:

<!-- test: file proxy-password.txt -->
```text
s3cret
```

<!-- test: run -->
```sh
timeout 2 tripletrail serve --bind 127.0.0.1:0 \
  --outbound-proxy http://svc-tripletrail@proxy.corp.example:8080 \
  --outbound-proxy-password-file proxy-password.txt \
  --outbound-no-proxy '.corp.example,10.0.0.0/8' || true
```

The server says once which proxy it uses, never with the password, and what goes direct:

<!-- test: output contains -->
```text
outbound proxy: http://svc-tripletrail:***@proxy.corp.example:8080
bypassed: localhost, 127.0.0.0/8, ::1, .corp.example, 10.0.0.0/8
```

HTTPS goes through the proxy in a `CONNECT` tunnel, so TLS still runs from TripleTrail to the
provider. `--outbound-no-proxy` takes host names and domains (`corp.example`, `.corp.example`
and `*.corp.example` all match the domain and its subdomains), `*`, IP addresses and CIDR
ranges, each with an optional `:port`. A mistake in the list stops the server at start:

<!-- test: run fails -->
```sh
tripletrail serve --outbound-proxy http://proxy.corp.example:8080 --outbound-no-proxy 10.0.0.0/33
```

<!-- test: output contains -->
```text
--outbound-no-proxy: 10.0.0.0/33 is not a host, domain, IP address or CIDR range
```

A SOCKS5 proxy works the same way: `socks5h://` hands the proxy the host name to resolve,
`socks5://` resolves it on the server first, and a user name and password in the URL sign in:

<!-- test: run -->
```sh
timeout 2 tripletrail serve --bind 127.0.0.1:0 --outbound-proxy socks5h://proxy.corp.example:1080 || true
```

<!-- test: output contains -->
```text
outbound proxy: socks5h://proxy.corp.example:1080
```

A TLS-inspecting proxy opens the HTTPS it passes on and signs every site again with its own
CA, which TripleTrail does not trust: calls fail with `UnknownIssuer`. Add that CA with
`--outbound-ca`, as a PEM or DER file or a directory of them, beside Mozilla's roots, which stay
trusted; `--outbound-ca-system` adds the operating system's trust store too. The log says
where the roots come from, for example `outbound TLS roots: 112 from Mozilla, 1 from
corp-ca.pem`. A file that is not a CA certificate stops the server at start, with the file named:

<!-- test: file corp-ca.pem -->
```text
-----BEGIN CERTIFICATE-----
TUlJQm9ndXM=
-----END CERTIFICATE-----
```

<!-- test: run fails -->
```sh
tripletrail serve --outbound-proxy http://proxy.corp.example:8080 --outbound-ca corp-ca.pem
```

<!-- test: output contains -->
```text
--outbound-ca corp-ca.pem: the certificate is not a CA certificate webpki accepts
```

When the proxy cannot be reached, refuses the tunnel or asks for credentials (407), the error
names the proxy and the host that was asked for. A proxy that needs NTLM or Kerberos, or a
proxy auto-config (PAC) file, is not supported: run a local helper such as
[px](https://github.com/genotrance/px) or [cntlm](https://cntlm.sourceforge.net/) that does the
Windows sign-in, and point `--outbound-proxy` at it. See
[outbound proxy](../server.md#outbound-proxy) for every setting.

## Without internet access

TripleTrail runs on a server that reaches no other host: it asks for no licence or update, and the
web UI is in the binary. Two things come from the internet unless you say otherwise, the map's
background and the guide that the documentation links open. Carry these files over from a machine
that does have access, all of the same [release](https://github.com/Matdata-eu/tripletrail/releases):

- the archive for your platform, or the Docker image as a file
  (`docker save ghcr.io/matdata-eu/tripletrail:<version> -o tripletrail.tar`, then
  `docker load -i tripletrail.tar` on the server);
- `tripletrail-docs-<version>.tar.gz`, this guide and the reference as web pages;
- `SHA256SUMS`. [Check its signature](01-install.md#check-a-download) before you carry it over, as
  that needs the internet; on the server, `sha256sum --check --ignore-missing SHA256SUMS` then
  shows that the files are the ones you checked;
- for scripts, the Python package with what it needs
  (`pip download tripletrail==<version> -d wheels`, then
  `pip install --no-index --find-links wheels tripletrail` on the server; both with the same
  Python version and platform), and the JavaScript client (`npm pack @matdata/tripletrail-client`
  gives a file that `npm install` takes).

Unpack the guide and name its folder when you start the server:

```sh
tar -xzf tripletrail-docs-<version>.tar.gz
tripletrail serve --location data --docs-dir tripletrail-docs-<version> --map-tiles none
```

The guide is then at `http://localhost:7878/$/docs/`, with its search, and every documentation link
of the web UI opens it there. `--map-tiles none` leaves the map without a background; with a tile
server on your own network, give its address instead.

## Upgrading and rolling back

Every release's notes in the [CHANGELOG](../../CHANGELOG.md) start with **Upgrading from** the
version before: read that first, and the [compatibility policy](../compatibility.md) for what a
release may change. Then go through four steps: back up, upgrade, check, and, only if the
check fails, roll back.

### 1. Back up

Take a [store backup](#backups) of each dataset, and wait until it is written:

<!-- test: run -->
```sh
T='Authorization: Bearer adm1n'
task=$(curl -s -X POST -H "$T" 'http://localhost:7878/$/backup/rail_v1?kind=store' \
  | grep -o '"taskId":"[^"]*"' | cut -d'"' -f4)
until curl -s -H "$T" "http://localhost:7878/\$/tasks/$task" | grep '"success":true' > /dev/null; do
  sleep 0.2
done
ls data/backups | grep '\.store$'
```

<!-- test: output contains -->
```text
rail_v1_
.store
```

A store backup is written in the format of the TripleTrail that wrote it, so the version you
upgrade from can open it again. Note the answer to a query you know, to compare after the
upgrade:

<!-- test: query rail_v1 -->
```sparql
SELECT (COUNT(*) AS ?quads) WHERE { ?s ?p ?o }
```

<!-- test: output -->
```text
quads
158
```

Keep the old binary, or the old image tag, until the new version has run for a while.

### 2. Upgrade

Stop the server, replace TripleTrail, and start it again with the same options. With the
binary, put the new one in place of the old one:

```sh
mv /usr/local/bin/tripletrail /usr/local/bin/tripletrail-0.2.0
install -m 755 tripletrail /usr/local/bin/tripletrail
```

With Docker, change the image tag (a fixed version, not `latest`, so that you know what to go
back to):

```sh
# in compose.yaml: image: ghcr.io/matdata-eu/tripletrail:0.7.0
docker compose pull && docker compose up -d
```

With Helm, set the chart's image tag, in a [checkout](../../deploy/helm/tripletrail/README.md) of
the same release:

```sh
helm upgrade tripletrail deploy/helm/tripletrail --reuse-values --set image.tag=0.7.0
```

With [read replicas](#read-replicas), upgrade the replicas first and the leader last: a replica
stops applying the log of a leader with a newer store format until it is upgraded too. For a
cluster that fails over by itself, see
[upgrading a cluster](14-high-availability.md#upgrading-a-cluster).

### 3. Check

When a dataset of the older TripleTrail has files the new one would rewrite (`tripletrail store
info` below lists them), the server upgrades it as it opens it, before it serves it. It first
keeps a **restore point**: the dataset's checkpoint and log as the older release wrote them,
hard-linked into `pre-upgrade-<version>/` in the dataset's directory, so they take almost no
disk until later checkpoints replace those files. Then it runs the steps of `tripletrail store
upgrade`, with `upgrade:` lines in its log. A crash or a kill meanwhile leaves a dataset that
opens, and the next start finishes the upgrade. Read-only datasets are served as they are.
`--upgrade refuse` (or `TRIPLETRAIL_UPGRADE=refuse`) stops the server instead, changing nothing,
for operators who run `store upgrade` themselves; `--upgrade manual` serves such a dataset as it
is, for an upgrade later through the admin API.

Check the version, that the server is ready, and the answer you noted:

<!-- test: run -->
```sh
tripletrail --version
curl -s http://localhost:7878/\$/ready
```

<!-- test: output contains -->
```text
tripletrail
```

<!-- test: query rail_v1 -->
```sparql
SELECT (COUNT(*) AS ?quads) WHERE { ?s ?p ?o }
```

<!-- test: output -->
```text
quads
158
```

Each store keeps its format in a `FORMAT` file:

<!-- test: run -->
```sh
cat data/rail_v1/FORMAT
```

<!-- test: output -->
```text
1
```

Files the new release did not need to change stay in the versions the older one wrote, which
it reads. `tripletrail store info` shows the version of each file of a dataset and whether any
is older than this release writes; `tripletrail store upgrade` rewrites them, without a dump and
a reload. Both work on a dataset no server has open: stop the server first, or try them on a
copy, as here:

<!-- test: run -->
```sh
mkdir -p copy && cp -r data/rail_v1 copy/
tripletrail store info --location copy --dataset rail_v1 | grep -E 'dict.bin|spog.seg|up to date'
```

<!-- test: output contains -->
```text
OXGSDIC
current
OXGSSEG4
up to date
```

<!-- test: run -->
```sh
tripletrail store upgrade --location copy --dataset rail_v1
```

<!-- test: output -->
```text
dataset rail_v1 is up to date: nothing to do
```

When a file is older, `store upgrade` keeps a restore point, as the server does, then writes
the dataset's checkpoint again with every file in this release's versions, then raises the
store's format when the release says so, a step at a time, and prints each step as it goes
(`--dry-run` prints the steps and changes nothing). Each step writes a new checkpoint and makes
it current only once it is complete, so a crash or a full disk leaves the dataset as it was,
and running the command again finishes the work. It needs room for one more checkpoint (about
the size of the dataset directory), and the restore point keeps the old one until you remove
it. Here the copy's `stats.bin` is marked as of the older version a release before 0.2 wrote, so
that there is something to upgrade:

<!-- test: run -->
```sh
cp="copy/rail_v1/checkpoint-$(cat copy/rail_v1/CURRENT)"
printf OXGSSTA1 | dd of="$cp/stats.bin" bs=1 count=8 conv=notrunc status=none
tripletrail store upgrade --location copy --dataset rail_v1 2>/dev/null
tripletrail store info --location copy --dataset rail_v1 | grep -E '^(up to date|restore point|  store rollback)'
```

<!-- test: output contains -->
```text
dataset rail_v1 upgraded in
up to date
restore point pre-upgrade-
store rollback goes back to it; store upgrade --finish removes it
```

A dataset the server has open can be checked and rewritten without stopping it, through the
admin API. `GET /$/datasets/{name}/upgrade` answers what `store info --json` prints:

<!-- test: run -->
```sh
curl -s -H 'Authorization: Bearer adm1n' 'http://localhost:7878/$/datasets/rail_v1/upgrade' \
  | grep -o '"upToDate":[a-z]*'
```

<!-- test: output -->
```text
"upToDate":true
```

`POST` to the same path starts the rewrite as a task (`?dry=true` gives the plan instead),
while the dataset keeps answering queries and taking writes. `GET /$/tasks/{id}` says how it
ended, with what `store info` says afterwards as `store`:

<!-- test: run -->
```sh
curl -s -X POST -H 'Authorization: Bearer adm1n' 'http://localhost:7878/$/datasets/rail_v1/upgrade'
```

<!-- test: output contains -->
```text
"taskId":
```

A raise of the store format needs the dataset closed: the server answers `409` for it, and
`tripletrail store upgrade` runs it once the server is stopped.

### 4. Roll back

Most releases leave the files of a store as they are; **Upgrading from** in the
[release notes](../../CHANGELOG.md) says so. Then there is nothing to undo: stop the new server and
start the older binary on the same directory. It opens the datasets with everything written since
the upgrade. This is so between 1.0 and 0.7.x. Don't put the backup back in that case, as that
would drop those writes.

You can also see it on the dataset. If the new server rewrote it, it wrote `upgrade:` lines in its
log at its first start, and `tripletrail store info` shows a `restore point`. If you are not sure,
start the older binary: a store that it can't read is refused before anything in it is read or
changed.

An older TripleTrail refuses a dataset that an upgrade rewrote in a newer format. Go back to
the restore point then: stop the new server, and run `tripletrail store rollback` with the new
binary. It makes the checkpoint and log of before the upgrade current again (here on the copy
upgraded above):

<!-- test: run -->
```sh
tripletrail store rollback --location copy --dataset rail_v1
```

<!-- test: output contains -->
```text
dataset rail_v1 rolled back to checkpoint-
nothing was written since the upgrade
```

Then start the older binary on the dataset. Everything written since the upgrade is dropped:
the rollback says how many logged transactions and later checkpoints that is, and refuses,
changing nothing, unless you add `--force`. The dataset starts a new timeline, so that the logs
of what was dropped never mix with its own in a `--wal-archive` or on a read replica: take a new
store backup, and set up replicas again from it. Once the new release has run long enough,
`tripletrail store upgrade --finish` removes the restore point and frees what only it holds
(`store info` shows how much); the next upgrade replaces it too. A rollback uses the restore
point up, so it cannot be run twice.

When the older binary refuses the dataset and there is no restore point (removed, or a dataset
upgraded by a release before 0.4), go back to the backup of step 1. An older TripleTrail says why it refuses a store (here a copy marked as
format 2):

<!-- test: run fails -->
```sh
mkdir -p old && cp -r data/rail_v1 old/rail_v1 && echo 2 > old/rail_v1/FORMAT
tripletrail load --location old --dataset rail_v1 network.ttl
```

<!-- test: output contains -->
```text
is in format 2, written by a newer TripleTrail
```

Then roll back with the backup. Stop the new server, put its dataset directory aside
(it holds what was written since the upgrade, should you need it), and put the store backup in
its place. A store backup is a dataset directory:

<!-- test: run -->
```sh
mv data/rail_v1 rail_v1.after-upgrade
cp -r "data/backups/$(ls data/backups | grep '^rail_v1_.*\.store$' | tail -1)" data/rail_v1
```

Then start the older binary with the same options (here `tripletrail` again):

<!-- test: serve -->
```sh
tripletrail serve --location data --dataset rail_v1 --alias rail=rail_v1 --admin-token adm1n
```

<!-- test: query rail_v1 -->
```sparql
SELECT (COUNT(*) AS ?quads) WHERE { ?s ?p ?o }
```

<!-- test: output -->
```text
quads
158
```

Writes made after the backup are not in it. With `--wal-archive`, a store backup restores to
any moment after it instead (see [restoring to a point in time](../server.md#restoring-to-a-point-in-time)),
but only with a TripleTrail that reads the archived logs' format. See
[dataset directories](../server.md#dataset-directories) and
[upgrading TripleTrail](../server.md#upgrading-tripletrail).

## Containers

Almost every option is also an environment variable (not `--load` and the `--fx-*` options):
`--admin-token` is `TRIPLETRAIL_ADMIN_TOKEN`,
`--dataset` is `TRIPLETRAIL_DATASETS`, and so on. The image listens on every interface, so it
starts only with both tokens, `--auth-config` or `TRIPLETRAIL_OPEN=true`. A Docker Compose
service:

```yaml
services:
  tripletrail:
    image: ghcr.io/matdata-eu/tripletrail
    ports: ["7878:7878"]
    volumes: ["tripletrail-data:/data"]
    environment:
      TRIPLETRAIL_DATASETS: rail
      TRIPLETRAIL_ADMIN_TOKEN: ${TRIPLETRAIL_ADMIN_TOKEN}
      TRIPLETRAIL_UPDATE_TOKEN: ${TRIPLETRAIL_UPDATE_TOKEN}
      TRIPLETRAIL_TIMEOUT: "120"
volumes:
  tripletrail-data:
```

On Kubernetes, the Helm chart in [`deploy/helm/tripletrail`](../../deploy/helm/tripletrail/README.md)
sets up the volume, secrets, probes, an Ingress and a ServiceMonitor. See
[Kubernetes](../server.md#kubernetes).

### Ship the command in another image

Another image can carry the `tripletrail` command, to validate or convert data in a worker,
by copying it out of the published image. The binary is `/usr/local/bin/tripletrail`, and
`/usr/share/doc/tripletrail` holds `LICENSE`, `NOTICE` and `THIRD_PARTY_LICENSES.md`, which
go with it:

```dockerfile
FROM debian:bookworm-slim
COPY --from=ghcr.io/matdata-eu/tripletrail:0.7.0 /usr/local/bin/tripletrail /usr/local/bin/tripletrail
COPY --from=ghcr.io/matdata-eu/tripletrail:0.7.0 /usr/share/doc/tripletrail /usr/share/doc/tripletrail
```

Pin a version tag rather than `latest`, so a rebuild gets the same command. The image is
published for linux/amd64 and linux/arm64, and `COPY --from` takes the one for the platform
being built, so a multi-platform build needs no emulation for this step. The binary is built
on Debian 12 and needs glibc 2.36 or newer (Debian 12, Ubuntu 24.04 and later, not Alpine).
Each release also has the binaries as archives on its GitHub release page.

## The enterprise edition

TripleTrail Enterprise is the same server with a few features for larger organisations, sold
with a subscription that includes updates and support. It is a separate build: the Apache-2.0
`tripletrail` you have used in this guide never contains enterprise code. `/$/server` says which
edition a server is:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/server' | grep -o '"edition":"[a-z]*"'
```

<!-- test: open output -->
```text
"edition":"open"
```

The enterprise build answers `"edition":"enterprise"`, and `tripletrail --version` ends in
`(enterprise)`. It takes the licence Matdata sends you, one line of text starting with
`ttlic1.`, from a file or a variable:

```sh
tripletrail serve --license-file /etc/tripletrail/license.txt --location /data
# or, in a container, a mounted secret:
TRIPLETRAIL_LICENSE_FILE=/run/secrets/tripletrail-license tripletrail serve
```

The licence is checked inside the server, with no network access, so it works on closed
networks. To see what a licence covers:

```sh
tripletrail license inspect /etc/tripletrail/license.txt
```

```text
Licence:   2026-001
Customer:  Example Rail AS
Issued:    2026-11-14
Expires:   2027-11-13
Features:  audit, sso
Key:       95322a17
Status:    valid
```

It exits with status 0 while the licence unlocks the enterprise features, so a monitoring
check can run it; `--json` prints the same as `GET /$/license` on the running server.

A licence never stops the server. In its last 30 days the log warns at start and once a day;
after it expires, everything keeps working for 30 more days with warnings; after that only the
enterprise features turn off and the open features keep working. The enterprise image,
`ghcr.io/matdata-eu/tripletrail-enterprise`, is public and needs no token to pull: the licence
decides what it turns on. Releases after 0.3.4 also come as standalone binaries for Linux, macOS
and Windows, with the same licence check, from
[tripletrail-enterprise-releases](https://github.com/Matdata-eu/tripletrail-enterprise-releases/releases). [TripleTrail Enterprise](../enterprise.md) has the details.

### Who changed what: the audit log

An enterprise server can keep an audit log: one line for each change and admin call (updates,
uploads, loads, new datasets, access changes) and for each refused attempt at one, saying who
sent it, when, to which dataset, what it did to each graph, and how it ended. Queries are not
logged unless you ask for them with `--audit-reads`, nor is the text of an update (only its
hash).

Starting a new audit log needs a licence that covers `audit` (`Features:` in `tripletrail
license inspect`). Without one the server does not start, and says why. A log that was already
running goes on when the licence lapses or is removed, with a warning at start, once a day and
in `GET /$/license` (`"auditLog": {"running": true, "licensed": false}`), so a lapsed licence
never leaves a gap in the record. With the licence installed (see above):

<!-- test: enterprise run
# The tests have no licence: they start from a log that is already running (one start line).
body='{"event":"start","seq":1,"time":"2026-01-01T00:00:00Z"}'
hash=$(printf '%064d\n%s' 0 "$body" | sha256sum | cut -c1-64)
printf '{"seq":1,"time":"2026-01-01T00:00:00Z","event":"start","hash":"%s"}\n' "$hash" > audit.jsonl
-->

<!-- test: enterprise serve -->
```sh
tripletrail serve --load network.ttl --update-token s3cret --audit-log audit.jsonl
```

<!-- test: enterprise run -->
```sh
curl -s -o /dev/null -H 'Authorization: Bearer s3cret' http://localhost:7878/ds/update \
  --data-urlencode 'update=INSERT DATA { <https://example.org/rail#S01> <https://example.org/rail#checked> true }'
tail -n 1 audit.jsonl
```

<!-- test: enterprise output contains -->
```text
"event":"update"
"outcome":"done"
"path":"/ds/update"
"graphs":[{"added":1,"graph":null,"removed":0}]
```

`graphs` says how many quads the update added to and removed from each graph (`null` is the
default graph). The line of an access change has a `change` instead: the id, groups and datasets
of a key that was made or revoked, or the hash of a dataset's policies before and after. The key
itself is never in the log.

Each line carries the hash of the line before it, so a line that is removed, changed or moved
breaks the chain, and `tripletrail audit verify` finds it:

<!-- test: enterprise run -->
```sh
tripletrail audit verify audit.jsonl
```

<!-- test: enterprise output contains -->
```text
The chain is whole.
```

Keep the last hash it prints somewhere else (a ticket, a log server) now and then: then lines
cut from the end show too. Each `start` line names the licence the server ran under (its id,
key, customer, expiry and standing, never the licence itself), or `null` without one. To rotate
the log by hand, do it while the licence is valid, since the new file is a new log: run
`tripletrail audit verify` on the closed file and keep its last hash. The check is not copy
protection: it only keeps a log going that was started under a licence. To have the lines in your SIEM as well, add
`--audit-syslog udp://logs.example.org:514` (or `tcp://…`): each line also goes to that
syslog collector as it is written.

To answer "who changed what last week?", `tripletrail audit report` reads the log and sums it up
by agent and dataset: the changes done and refused, the quads added and removed in each
graph, how each agent signed in and from where. `--since`, `--until`, `--agent` and
`--dataset` narrow it, and `--json` gives it as JSON:

<!-- test: enterprise run -->
```sh
tripletrail audit report audit.jsonl
```

<!-- test: enterprise output contains -->
```text
  ds: 1 changes; +1 -0 quads
    default: +1 -0
```

### When the audit log cannot be written

If the log's disk fills up, the server goes on taking changes, and their lines are lost. It does
not hide that: `tripletrail_audit_log_failures_total` on `/$/metrics` counts each one (set an
alert on it), and the first line written afterwards says how many are missing before it, so that
`tripletrail audit verify` prints the gap and exits with status 3.

Where no change may be made without its record, start the server with `--audit-required`. It then
answers changes with a 503 while the log cannot be written; queries go on, and changes do too
as soon as there is room again:

<!-- test: enterprise serve -->
```sh
tripletrail serve --load network.ttl --update-token s3cret --admin-token s3cret \
  --audit-log audit.jsonl --audit-required
```

`GET /$/server` says how the log is doing:

<!-- test: enterprise run -->
```sh
curl -s -H 'Authorization: Bearer s3cret' 'http://localhost:7878/$/server' | grep -o '"auditLog":{[^}]*}'
```

<!-- test: enterprise output contains -->
```text
"auditLog":{"lost":0,"required":true,"writable":true}
```

The option keeps 1 MiB of the disk in a file beside the log (`audit.jsonl.reserve`), so that the
changes under way when the disk fills still get their lines. Give the log a disk of its own
when you can, so that nothing else fills it.

## Publish to a data portal

Open data portals such as [data.europa.eu](https://data.europa.eu/) list datasets from a
[DCAT-AP](https://semiceu.github.io/DCAT-AP/) catalog that they harvest. TripleTrail serves one
at `/.well-known/dcat`, with each dataset, its SPARQL endpoint and its dump. The titles, the
publisher and the licence are for you to say, in a Turtle file. Its relative IRIs are the
server's own: `<#catalog>` is the catalog, and `<rail/void#dataset>` is the dataset `rail`.
Save this as `catalog.ttl`:

<!-- test: file catalog.ttl -->
```turtle
@prefix dct:  <http://purl.org/dc/terms/> .
@prefix dcat: <http://www.w3.org/ns/dcat#> .

<#catalog> dct:title "Belgian rail network" ;
  dct:publisher <https://example.org/infrabel> .
<https://example.org/infrabel> dct:title "Example rail infrastructure manager" .
<rail/void#dataset> dct:title "Rail network" ;
  dct:description "Stations and sections of the network, with their geometry." ;
  dcat:keyword "railway" ;
  dct:license <http://creativecommons.org/licenses/by/4.0/> .
```

and name it with `--catalog`:

<!-- test: serve -->
```sh
tripletrail serve --location data --dataset rail_v1 --alias rail=rail_v1 --catalog catalog.ttl
```

<!-- test: run -->
```sh
curl -s http://localhost:7878/.well-known/dcat -H 'Accept: application/n-triples' \
  -H 'X-Forwarded-Host: data.example.org' -H 'X-Forwarded-Proto: https' \
  | grep -E 'title|endpointURL' | sort
```

<!-- test: output -->
```text
<https://data.example.org/#catalog> <http://purl.org/dc/terms/title> "Belgian rail network" .
<https://data.example.org/rail_v1/sparql> <http://purl.org/dc/terms/title> "SPARQL endpoint of rail_v1" .
<https://data.example.org/rail_v1/sparql> <http://www.w3.org/ns/dcat#endpointURL> <https://data.example.org/rail_v1/sparql> .
<https://data.example.org/rail_v1/void#dataset> <http://purl.org/dc/terms/title> "rail_v1" .
<https://data.example.org/rail_v1/void#dump> <http://purl.org/dc/terms/title> "Dump (N-Quads)" .
<https://data.example.org/rail_v1/void#sparql> <http://purl.org/dc/terms/title> "SPARQL endpoint" .
<https://data.example.org/rail_v3/sparql> <http://purl.org/dc/terms/title> "SPARQL endpoint of rail_v3" .
<https://data.example.org/rail_v3/sparql> <http://www.w3.org/ns/dcat#endpointURL> <https://data.example.org/rail_v3/sparql> .
<https://data.example.org/rail_v3/void#dataset> <http://purl.org/dc/terms/title> "Rail network" .
<https://data.example.org/rail_v3/void#dump> <http://purl.org/dc/terms/title> "Dump (N-Quads)" .
<https://data.example.org/rail_v3/void#sparql> <http://purl.org/dc/terms/title> "SPARQL endpoint" .
<https://example.org/infrabel> <http://purl.org/dc/terms/title> "Example rail infrastructure manager" .
```

The catalog lists the datasets themselves: `rail_v1`, and `rail_v3`, which the swap earlier
attached and which the server kept across the restart. What the file says about the alias
`rail` goes to the dataset it names, here `rail_v3`, because the alias stays swapped. A dataset with no title or
description in the file gets its name and a short sentence, since DCAT-AP requires both. The
two `X-Forwarded-` headers are what a reverse proxy sends: the IRIs are then the public
ones, here `https://data.example.org/`. Each caller sees only the datasets it may list.

The same titles and descriptions tell visitors what each dataset holds on the web UI's
Datasets page: the title and the description have columns of their own in the table, and show in
the dataset's dialog. The admin
API's `/$/datasets` gives them as `title` and `description`, for the alias `rail` too:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/datasets/rail' | jq -r '.title, .description'
```

<!-- test: output -->
```text
Rail network
Stations and sections of the network, with their geometry.
```

## Branding your server

A server you run for a team, a customer or the public can carry that service's name and look
instead of TripleTrail's. Four options set it: `--site-name` names the server in the web
UI's and the tools app's tab titles and top bar, in map exports and as the
catalog's title (unless `--catalog` gives one). `--site-logo` replaces the mark in the top
bar (`--site-logo-dark` for the dark theme). `--site-favicon` sets the browser tab's icon, and
`--site-color` sets the colour of buttons, links and tabs. Images are SVG, PNG, ICO, WebP or
JPEG files of at most 256 KB, or `http(s)` URLs. Save a logo as `logo.svg`:

<!-- test: file logo.svg -->
```xml
<svg xmlns="http://www.w3.org/2000/svg" width="96" height="24"><rect width="24" height="24" rx="5" fill="#00634f"/></svg>
```

<!-- test: serve -->
```sh
tripletrail serve --location data --dataset rail_v1 \
  --site-name "Rail Knowledge Graph" --site-logo logo.svg --site-color "#00634f"
```

The web UI now shows "Rail Knowledge Graph" with your logo, in green. Scripts read the same
settings from `/$/ui/config.json`, which needs no credentials:

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/ui/config.json' | jq -c '.site | {name, logo, color}'
```

<!-- test: output -->
```text
{"name":"Rail Knowledge Graph","logo":"/$/ui/brand/logo","color":"#00634f"}
```

White text must read on the colour (a contrast of at least 4.5:1, as WCAG AA asks), so a
light colour is refused when the server starts:

<!-- test: run fails -->
```sh
tripletrail serve --location data --dataset rail_v1 --site-color "#f5d000"
```

A public server often needs a notice and a few links of its own. `--banner` puts one line of
text over every page of the web UI (`--banner-level warning` shows it in amber, and
`--banner-link` makes it a link), `--site-link "LABEL|URL"` adds a link to the footer of the web
UI and of the OGC API and describe pages (repeat it for more), `--support-url` is where the
About dialog sends someone with a bug or a question, and `--contact-email` is shown there and
given to data portals as each dataset's contact:

<!-- test: serve -->
```sh
tripletrail serve --location data --dataset rail_v1 --site-name "Rail Knowledge Graph" \
  --banner "Public read-only demo: data is reset nightly" \
  --site-link "Privacy|https://example.org/privacy" --contact-email data@example.org
```

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/ui/config.json' | jq -c '.site | {banner, links, contactEmail}'
```

<!-- test: output -->
```text
{"banner":{"level":"info","link":null,"text":"Public read-only demo: data is reset nightly"},"links":[{"label":"Privacy","url":"https://example.org/privacy"}],"contactEmail":"data@example.org"}
```

A viewer may close the banner; it stays closed for the browser session, until its text
changes. The About dialog still names TripleTrail, its version and the licences of what it
ships.

The Datasets page, where the web UI opens, is an admin's page. A server for end users can open
somewhere else: `--ui-home` picks the page (`query`, `map`, `search` or `explore`),
`--default-dataset` the dataset the pages open on in place of the first in the list,
`--ui-theme dark` (or `light`) the theme of a first visit, and `--map-view ZOOM/LAT/LON` where
the Map page starts when the data's extent is unknown or spans half the world
(`--map-view DATASET=ZOOM/LAT/LON` for one dataset, over the one for all):

<!-- test: serve -->
```sh
tripletrail serve --location data --dataset rail_v1 --ui-home map --default-dataset rail_v1 \
  --ui-theme dark --map-view 5/50.8/4.4 --map-view rail_v1=7/50.8/4.4
```

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/$/ui/config.json' | jq -c '.site.defaults'
```

<!-- test: output -->
```text
{"dataset":"rail_v1","home":"map","mapView":"5/50.8/4.4","mapViews":{"rail_v1":"7/50.8/4.4"},"theme":"dark"}
```

A viewer's own choices still win: the dataset they picked, the theme they set and the place a
map link names.

Example queries help someone who does not know the data yet. `--examples DIR` offers the `.rq`
files of a directory on the Query page, each titled by its first `#` comment line, and opens
them as tabs on a viewer's first visit. `--default-query FILE` is the text of each new tab,
such as the prefixes of your data. Give either as `DATASET=PATH` for one dataset only:

<!-- test: run -->
```sh
mkdir -p examples
printf '# Stations by name\nPREFIX ex: <http://example.org/rail#>\nSELECT ?station ?name WHERE { ?station a ex:Station ; ex:name ?name } ORDER BY ?name\n' > examples/stations.rq
printf 'PREFIX ex: <http://example.org/rail#>\n\nSELECT * WHERE { ?s ?p ?o } LIMIT 10\n' > rail.rq
```

<!-- test: serve -->
```sh
tripletrail serve --location data --dataset rail_v1 --examples examples \
  --default-query rail_v1=rail.rq
```

<!-- test: run -->
```sh
curl -s 'http://localhost:7878/rail_v1/examples' | jq -c '{titles: [.examples[].title], defaultQuery}'
```

<!-- test: output -->
```text
{"titles":["Stations by name"],"defaultQuery":"PREFIX ex: <http://example.org/rail#>\n\nSELECT * WHERE { ?s ?p ?o } LIMIT 10\n"}
```

In the `--config` file, a dataset takes them as `examples:` and `default-query:`, and its
start view as `map-view:`.

For what the options do not cover, `--ui-css FILE` adds your own stylesheet after the web
UI's; its class names may change between versions, so check it after an upgrade.
`--hide-version` leaves the version out of the `Server` header and of all that a caller without
credentials gets, for security scans that flag it. Whoever signs in or gives a key still finds
it in the About dialog:

<!-- test: run -->
```sh
printf '.topbar { border-bottom: 3px solid #00634f; }\n' > custom.css
```

<!-- test: serve -->
```sh
tripletrail serve --location data --dataset rail_v1 --ui-css custom.css --hide-version
```

<!-- test: run -->
```sh
curl -sI 'http://localhost:7878/$/ui/brand/custom.css' | grep -i '^server:' | tr -d '\r'
```

<!-- test: output -->
```text
Server: TripleTrail
```

Every option also works as an environment variable (`TRIPLETRAIL_SITE_NAME`, ...) and as a key
of the `--config` file. See [the web UI](../server.md#web-ui).

## Browsers and host names

A web page a user opens can send requests to any server the user's browser reaches, also one
on their own computer or on the company network. TripleTrail stops two ways a page of another
site could use that.

Changes (updates, uploads, admin requests) sent by a page of another site are refused,
whatever the user signed in with. Clients that are not browsers, such as curl or scripts, send
no `Origin` and work as before. To let the pages of your own application change data, list
its origin with `--cors https://app.example.org`. For a SPARQL editor on another site that only
sends queries, `--cors` without an origin is enough.

<!-- test: serve -->
```sh
tripletrail serve --location data --dataset rail_v1
```

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' -H 'Origin: https://other.example' \
  --data-urlencode 'update=INSERT DATA { <urn:a> <urn:b> <urn:c> }' \
  'http://localhost:7878/rail_v1/update'
```

<!-- test: output -->
```text
403
```

A server without authentication answers only for its own host names. Otherwise a page could
give its own name the server's address (DNS rebinding) and read the answers. IP addresses and
`localhost` always work. When the server listens on loopback (the default), other names are
refused; when it listens beyond loopback, it warns at start. Give the names it is reached by
with `--allowed-host`, such as the name a reverse proxy passes on:

<!-- test: run -->
```sh
curl -s -o /dev/null -w '%{http_code}\n' -H 'Host: other.example' \
  'http://localhost:7878/rail_v1/query?query=ASK%7B%7D'
```

<!-- test: output -->
```text
403
```

```sh
tripletrail serve --location data --dataset rail_v1 --allowed-host kg.example.org
```

Pages of an exact name given this way may also change data, like the server's own. A `*` or
`.example.org` entry only says which names to answer for: pages of those names may not.

With authentication on ([chapter 12](12-access-control.md)), any name is answered: a page of
another name has no credentials to use.

The describe, Linked Data and OGC API pages are built from your data. Each of them carries a
`Content-Security-Policy` that runs no inline script, so a label holding markup stays text:

<!-- test: run -->
```sh
curl -s -o /dev/null -D - -H 'Accept: text/html' \
  'http://localhost:7878/rail_v1/ogc/collections?f=html' | grep -io '^content-security-policy: default-src [^;]*; script-src [^;]*'
```

<!-- test: output -->
```text
Content-Security-Policy: default-src 'self'; script-src 'self'
```

## Encryption at rest

TripleTrail does not encrypt its files itself, and has no per-dataset keys. To keep the data
encrypted on disk, put every directory it writes on an encrypted volume. The engine needs no
change and no option for this: the volume's driver encrypts each block as it is written and
decrypts it as it is read.

### Where data lands

Each of these holds data, or query text that can hold data. Put each one on the encrypted
volume, or keep it off the machine:

- **The datasets:** the `--location` directory, with each dataset's segments, dictionary and
  write-ahead log, and a read replica's copy (`<location>/NAME.r<n>`).
- **Backups:** `--backup-dir` (by default `backups` inside `--location`).
- **Write-ahead log archive:** `--wal-archive`, which holds every transaction since the last
  store backup.
- **Workspaces:** `--workspace-dir` (by default `.workspaces` inside `--location`).
- **Temporary files:** the system's temporary directory, which TripleTrail uses for uploads
  being imported, the mappings it generates from a database's tables, and workspaces when
  there is no `--location`. On Linux and macOS, set `TMPDIR` to a directory on the encrypted volume. On
  Windows, set `TEMP` and `TMP`.
- **Logs that hold query text:** the slow query log (`--slow-query-ms`) and, in the
  enterprise edition, the audit log with `--audit-reads`. They go to standard error or to the
  audit log's file, so they end up wherever your process manager keeps them, such as the
  systemd journal under `/var/log/journal` or a container's log driver. Keep those on an
  encrypted disk too, or send them to a log system that encrypts what it stores.

The simplest layout keeps everything under one mount point:

<!-- test: run -->
```sh
mkdir -p secure/tmp
tripletrail load --location secure/data --dataset rail network.ttl
```

<!-- test: serve -->
```sh
env TMPDIR=secure/tmp tripletrail serve --location secure/data --dataset rail \
  --backup-dir secure/backups --wal-archive secure/wal --admin-token adm1n
```

<!-- test: run -->
```sh
curl -s -X POST -H 'Authorization: Bearer adm1n' 'http://localhost:7878/$/backup/rail'
```

<!-- test: output contains -->
```text
"file":"rail_
"taskId":
```

Here `secure` stands for the mount point of the encrypted volume, such as `/srv/tripletrail`.

### Encrypting the volume

These commands need root, so the guide's tests don't run them. On **Linux**, with LUKS
(dm-crypt) on a spare disk `/dev/sdb`:

```sh
cryptsetup luksFormat /dev/sdb               # asks for a passphrase; erases the disk
cryptsetup open /dev/sdb tripletrail         # /dev/mapper/tripletrail
mkfs.ext4 /dev/mapper/tripletrail
mkdir -p /srv/tripletrail
mount /dev/mapper/tripletrail /srv/tripletrail
```

To open it at boot, add a line to `/etc/crypttab` (with a key file readable only by root, or
`none` to be asked for the passphrase) and one to `/etc/fstab`. Then start TripleTrail only
after the mount, for example with `RequiresMountsFor=/srv/tripletrail` in its systemd unit.

- **Cloud block storage:**
  - **AWS EBS:** create the volume encrypted (`--encrypted`, with a KMS key), or turn on
    encryption by default for the account and region.
  - **Azure managed disks:** encrypted at rest by default, with platform-managed keys. Use
    customer-managed keys if you need to hold the key.
  - **Google Cloud persistent disks:** encrypted at rest by default. Use customer-managed
    keys (CMEK) if you need to hold the key.
  - **Hetzner Cloud volumes:** Hetzner's documentation does not say they are encrypted at
    rest, so use LUKS on the volume as above.
- **Windows:** turn on BitLocker for the drive that holds the data (`manage-bde -on D:
  -RecoveryPassword`, or from the drive's properties), and keep the recovery key off the
  machine.
- **Docker:** mount a directory of the encrypted volume as the container's `/data`
  (`volumes: ["/srv/tripletrail:/data"]`), rather than a named volume in Docker's own storage,
  unless that storage is on an encrypted disk too. Set `TMPDIR` to a directory under `/data`.
- **Kubernetes:** give the chart's volume a storage class that encrypts, such as the AWS EBS
  CSI driver's with `encrypted: "true"`, or a node disk that is encrypted.

### What it costs

Close to nothing in query time. The store reads its files through memory maps, so a read that
the page cache already holds is answered from memory, which is plain text, and pays nothing
for the encryption. Only reads from the disk and writes to it go through the kernel's block
layer, which encrypts them with the processor's AES instructions. A query that has to read
cold data from disk is bound by the disk more than by the encryption.

The page cache and swap hold decrypted data while the server runs. Encrypt swap too, or turn
it off. Encryption at rest protects a disk or a backup that leaves the machine. It does not
protect a machine that is running and unlocked, so access control
([chapter 12](12-access-control.md)) and file permissions still matter.

## What you learnt

- Backups are one admin request, run on a schedule; store backups restore fastest.
- An alias and a swap publish a new version of the data with no downtime and an easy rollback.
- `tripletrail disk-usage` shows where a store's bytes go; a new dataset keeps WKT literals
  once, in binary form, unless `--keep-wkt-text`.
- Replicas, limits, metrics and HTTPS are options of the same `tripletrail serve`.
- `/.well-known/dcat` is a DCAT-AP catalog for data portals; `--catalog` adds titles,
  publisher and licence.
- `--site-name`, `--site-logo`, `--site-favicon` and `--site-color` give the pages your
  service's name and look; `--banner`, `--site-link`, `--support-url` and `--contact-email`
  its notices and links; `--ui-home`, `--default-dataset`, `--ui-theme` and `--map-view` where
  a new viewer starts, and `--examples` and `--default-query` the queries they start with;
  `--ui-css` adds your own stylesheet.
- Pages of other sites cannot change data; a server without authentication answers only the
  names given with `--allowed-host` (besides IP addresses and `localhost`).
- The enterprise edition is a separate build that reads an offline licence and never stops
  the server when it expires; its audit log records who changed what, in a chain that shows
  tampering.
- Encryption at rest comes from the volume: the datasets, backups, write-ahead log archive,
  temporary files and query logs all on an encrypted disk, at almost no cost to queries.

Next: [high availability](14-high-availability.md), a cluster that elects its own leader.
