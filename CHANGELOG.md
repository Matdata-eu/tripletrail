# Changelog

All notable changes to TripleTrail are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org) from the first release on. Until 1.0, minor
versions may change the store format and the API; the release notes say how to upgrade.

## [Unreleased]

Changes after 1.0.0-rc.1. Fixes that also ship in 0.7.x are backported to `release/0.7.x`. Until
the release, its entries are files in [`changelog.d/`](changelog.d/README.md), one per change;
`.github/scripts/changelog.py show` prints them as they will stand here.

## 1.0.0-rc.1 - 2027-01-01

The first release candidate of 1.0: 0.7.x made faster, with the fixes of several rounds of user
tests, and no large new features. Some answers and defaults change, so read the upgrade notes first.
Please try it beside your current version, on a copy of your data, and report what you find. It is a
pre-release: the `latest` image, npm's `latest` and `pip install tripletrail` stay on 0.7.x, so ask
for this version by name. No change to the store format is planned between this candidate and 1.0.0.

### Upgrading from 0.7.x

- **Store format.** Unchanged: 1.0.0-rc.1 opens 0.7.x datasets as they are, with no upgrade step.
  To go back, stop the server and start 0.7.x on the same directory: it opens the datasets with
  everything written since, without `store rollback` or a backup. See
  [rolling back](docs/guide/13-production.md#4-roll-back).
- **From 0.7.2** you have some of these changes already: the `408` and `431` for slow or very large
  requests, the limit on routing answers and on long computed texts, and admin keys with `datasets`.
  From 0.7.0 or 0.7.1, read [its section](#072---2026-12-26) too: on Linux, a query now stops when its
  client closes its sending side.
- **Behaviour that changes.** Check your scripts and monitoring for these:
  - **`/{dataset}/sparql` takes queries only**, as on Fuseki. A client that sends updates there gets
    `400` (a form) or `415` (`application/sparql-update`): have it send them to `/{dataset}/update`.
    `/{dataset}` still takes both, for a client that has one address for queries and updates. A
    MatGUI of your own that saves queries in a dataset is one: give its workspace the address
    `/{dataset}`.
  - In the REST API, GraphQL and Search, a property of your own shapes without `tts:key` has its
    local name as written: `hasOperator` and `isOpen`, where they were `operator` and `open` (#1735).
    See **Changed** below; `tts:key` keeps an old key.
  - `serve` starts at least 8 worker threads by default, also on fewer cores (#1575). Set
    `--threads` to keep another number.
  - A compaction that gave up ends with `"success": false` in `/$/tasks`, where it said `true`
    (#1618). A script that compacts should read `message` and ask again later.
  - While a server opens its datasets after a start, a request for one that isn't open yet answers
    `503` with `Retry-After`, where it answered `404` (#1580).
  - `/{ds}/search/results?f=csv` without a `limit` gives up to 10,000 rows, where it gave 100
    (#1789). In `/{ds}/search/classes`, the `kind` of a year is `year` and that of a month `date`,
    where both were `text`, and a search that compares a text, date or boolean key with a number
    answers `422`, where it found nothing (#1777).
  - Facets, `/search/values` and the tiles' values write a number the shortest way: `400` for
    `400.0` (#1751).
  - The REST API answers `422` to a write that changes or removes a value that is only inferred,
    where it added a second one (#1774).
  - A `LIMIT` or `OFFSET` in the SPARQL of a SHACL constraint or rule counts for each focus node
    (#1860), so validation reports violations, and rules infer triples, that it left out.
  - A read replica's `behindBytes` is null until its leader has told it how long the log is, where
    it was 0 (#1610).
  - A routing parameter that takes one value answers `400` when it gets a second, different one
    (#1717), and a true-or-false one, such as `pgr:directed`, for anything but `true`, `false`, `1`
    and `0` (#1718). Such calls answered before, with a value ignored or taken as false.
  - Validating, or inferring from, a graph that does not exist answers `404`, where it answered
    that the data conforms (#1709).
  - A property that holds both dates and dates with a time is a date in the REST and GraphQL APIs,
    OpenAPI and Search, where it was text (#1839).
  - A shape with `tts:` settings that targets several classes lists each class, where it listed one.
    Where such a shape replaces the generated ones, a class is named by its own local name in URLs,
    not by the shape's `tts:key` (#1916).
  - A class with a shape of the dataset's own without `tts:key` is named by its local name as written
    in the REST API, the batch and CSV imports and Search: `/api/v1/WorkOrder`, not
    `/api/v1/work-order` (#2008). The old name still answers in 1.x, unless another class has it, but
    lists and the OpenAPI definition give the new one. `tts:key "work-order"` on the shape keeps it.
  - A property with years or months beside each other or beside full dates is a date in the REST and
    GraphQL APIs, OpenAPI and Search, where it was text (#2056).
  - A class of GeoSPARQL geometries that all belong to other resources is no OGC API collection
    and no class to search (#1815).
  - **A routing answer that needs more than 1 GiB is refused with `503`** on a server without
    `--query-memory`, such as a very large cost matrix, where it was computed (enterprise#253). To
    allow more, start the server with a higher `--query-memory` (`4G`), or set the dataset's
    `queryMemory`. Either one also limits the joins, sorts and groups of other queries.
  - Language tags keep the form of RFC 5646, `en-GB`, where they were given in lower case: a filter
    such as `LANG(?l) = "en-gb"` no longer matches (#2073).
  - `DESCRIBE` also gives the triples in the named graphs, as Fuseki does.
  - What is asked in metres of a geometry in Web Mercator (EPSG:3857) is measured on the ground, where
    it was in units of the projection (#1795). The third argument of `st:ST_Point` is an SRID, where it
    was read as a height (#1746).
  - **Slow and very large requests.** `--keep-alive-timeout` (60 seconds by default) also ends a
    request whose client is stuck or sends less than 240 bytes a second (`408`). A request line and
    its headers may be 1 MiB together (`431`). A client of HTTP/1.0 gets answers of 64 MiB at most:
    behind nginx, set `proxy_http_version 1.1`.
  - **`--query-memory` counts more**: the rows and results of the built-in services (`pgr`, `path`,
    `window`, `st`), long computed texts, and more of SHACL and of the exports. If a query that
    worked is refused with `503`, raise the limit. Without one, what the `st` and `path` services
    make may take 1 GiB.
  - Queries and documents have limits on their size and on how deep they nest, far above normal use.
    What is past them gets `400`. The [reference](docs/server.md#endpoints) names the depth for each
    RDF format.
  - With a kept entailment (`--rdfs`, `--owl-rl`), a write that leads to too many inferred triples
    is refused with `422`, and one whose entailment takes longer than `--timeout` with `503`. Without
    `--max-upload`, a compressed file sent to `/repositories/{id}/statements` may unpack to 256 MiB,
    or 100 times its size if that is more.
  - A query with an `OFFSET` that hits its timeout or memory limit answers `503`, where it gave no
    rows or too few, and an error inside `EXISTS`, `NOT EXISTS` or `MINUS` ends the query.
  - **Geometry answers follow PostGIS** where they differed. An intersection of areas that only touch
    is their common line or point, where it was empty, and can be a collection:
    `ST_CollectionExtract(…, 3)` keeps the polygons (#2345). The union of a group merges lines and
    points, so lengths over it are smaller (#2347). `st:ST_Length` of a polygon is 0, and a distance
    to an empty geometry has no value (#2276). The hull of points on one line is that line (#2353).
    `st:ST_AsTWKB` keeps 5 decimals in degrees (#2350).
  - Measures in metres take the short way across 180 degrees. Relations, `bbox` and `area` filters
    still take a wide box as it is drawn (#2348).
  - A length or area in metres has no value in a coordinate system that TripleTrail does not know,
    where it was the raw number (#2248).
  - In Search and Records, `before` and `after` a day, month or year leave that whole period out. Use
    `from` and `until` to take it in (#2215).
  - The Import page offers the dataset itself (its default graph) first while there are no named
    graphs, where it made a graph for the file (#2209).
  - The Import page reads a calculated cell of an Excel or ODS workbook as its value (#2413), and whole
    numbers as `xsd:integer`, others as `xsd:decimal` (#2415). IRIs made from such a column change, from
    `…/1056.0` to `…/1056`: when you import a workbook again, remove the records of the earlier import
    first, or you have both.
  - A property that a shape links with `sh:node` to a class's node shape is a reference in the REST
    API, also once the class has records (#2207).
  - A GraphQL, REST or Search client sees the datatype that a shape declares, also when a value in
    the data is of another type (#2243).
  - Python: `Engine.load` and `bulk_load` give each document its own blank nodes, where `_:b0` of two
    files became one node. Pass `rename_blank_nodes=False` to keep the labels, for example to load a
    dump in parts (#2424). The `language` of a term is `en-GB`, where it was `en-gb` (#2258).
  - **Rust: an application that embeds the engine needs two more lines in `[patch.crates-io]`**, for
    `i_overlay` and `oxjsonld`, as [docs/library.md](docs/library.md#add-it-to-your-project) shows.
    Without `i_overlay` the build fails.
  - Rust: the `validate…` methods give an error for a graph that does not exist (#2240), and a write
    to a store from inside a transaction of the same store is an error (#2236).
  - **Routing:** a negative cost closes an edge for `pgr_bellmanFord` and `pgr_edwardMoore` too (#2543),
    `pgr:path_id` counts on over all starts and ends (#2545), a component of numbered vertices is
    named by its smallest number (#2547), and a `tt:` parameter that a function would ignore answers
    `400` (#2477).
  - **Validation:** a shape that refers to itself no longer reports valid data (#2559), integers and
    decimals are compared exactly (#2560), and `"Infinity"` or `"nan"` is no valid `xsd:double`
    (#2562). So a report on the same data can have other results.
  - **Queries as in Fuseki:** `GROUP_CONCAT` keeps the order of its sub-select (#2575), and a literal
    in a triple term is found as it was written (#2576).
  - Callers under row rules that hide rows or properties read the data as it is written, without the
    inferred triples of a kept entailment (`--rdfs`, `--owl-rl`). After a write they wait until the
    map's counts and lists are made again: shortly after a small write, longer after a write of more
    than 1,000 resources, a compaction or a change of the rules. See **Changed** below.
  - Records and Search offer no editing during **View as** (#2629).
  - `REGEX` and `REPLACE` read `[a-z-[b]]`, `&&` within brackets, and with the flag `x` a `#` or a
    space within brackets, as XPath does, so a pattern with one of these can match other texts
    (#2567). A pattern that is too large is an error, where the filter dropped every row (#2608).
  - `ofn:daysBetween` counts whole days of 24 hours and is never negative; `tt:daysBetween` counts
    from date to date (#2293).
- `expires` of a key or user in the access configuration must be a date that exists: `2027-02-30` was read
  as 2 March, and now stops the server from starting, with the entry named. A key with a date alone
  works one day longer than before, through the end of that day in UTC (#2066).
- A key or user in `tripletrail:admin` that has `datasets` administers those datasets only. If you
  use such a key for the Access page or anything else server-wide, give that work a key without
  `datasets`.
- In the access configuration, a `prefix*` pattern counts for an alias by the dataset it points to. If
  you have a pattern for aliases only, name each alias exactly, or cover the datasets behind them. A
  key or user in `tripletrail:admin` whose `datasets` names only an alias may read through it. To let
  it write or administer, name the dataset as well.
- **A row rule that refers to something its policy files do not have is refused** (TripleTrail
  Enterprise), as any other policy file that cannot be enforced: a server does not start with it, a
  running one keeps the policies it has, and the **Access** page does not save it. That is a
  `sh:node`, `sh:property`, `sh:not`, `sh:and`, `sh:or` or `sh:xone` that names a missing shape, a
  property shape without `sh:path`, a misspelt `sg:` term as a value, and a `sg:hideProperties`
  shape without a `sh:property` of its own or that refers to other shapes. The error names the shape
  and what it misses. Try your policy files on a copy before you upgrade.
- **A mapping on a server names its database, and gives no address.** This is about `lift` steps in the
  pipelines of workspaces. Where a mapping there has the address of a database (`d2rq:jdbcDSN`, or
  `access:` in YARRRML), start the server with `--fx-connection rail=postgresql://reader:…@host/db`,
  put `rail` in the mapping in place of the address, and take the user name and password out of it.
  Such a lift reads at most `--fx-max-rows` rows (100,000) and `--fx-max-bytes` bytes per query:
  raise these for larger tables. The caller must be one who may query a dataset without limits,
  also for the database of `TRIPLETRAIL_DATABASE`, which is now read in a read-only transaction.
  `tripletrail lift`, `tripletrail pipeline run` and the Python package work as before.
- **R2RML mappings on a server read within `--fx-timeout`, `--fx-max-rows` and `--fx-max-bytes`.** This is
  about `lift` steps in the pipelines of workspaces that read the database of `TRIPLETRAIL_DATABASE`.
  Each query there may now take 30 seconds and give 100,000 rows and 100,000,000 bytes, as on the
  connections of `--fx-connection`; a larger one is an error. Raise these options of `serve` for
  larger tables. `tripletrail lift` and `tripletrail pipeline run` have no such limits. The rows that
  all triples maps of a mapping read from databases count together against `--query-memory`, also with
  `--fx-connection`. A mapping whose rows need more is refused: raise the limit, or split the mapping
  over several steps.

### Known issues

- On a server that needs a key, the Query page cannot save queries in the dataset or list the saved
  ones. Queries in its tabs work. The fix needs a later version of MatGUI (#2224).
- Intersections, differences and buffers of large or detailed shapes, with thousands of corners, can
  take up to 1.7 times as long as in 0.7.1. Most of it is work that makes the answers right (#2476).
- Relations between a geometry collection that holds a detailed area and many other geometries are
  slower than in 0.7: 34 seconds for the outline of Canada against 300 lines, where it took 1.6
  seconds with partly wrong answers (#2643).
- A class of which more than about 1,000 features have no geometry of their own can be missing from the
  map and the OGC collections for callers with row rules or access to some graphs only, where features
  can also take a geometry from one they are `geo:sfWithin`. The first map after a write then takes
  10 seconds or more. Other callers see the class (#2661).

### Changed

- **Rust projects that take the `tripletrail` crate from Git** need two more lines under
  `[patch.crates-io]`, for `oxjsonld` and `i_overlay`; without them the build stops. See
  [Using TripleTrail as a library](docs/library.md#add-it-to-your-project).
- **An admin limited to some `datasets` administers those datasets only**, as their `admins` do. The
  Access page and everything else server-wide need an admin without that limit, and the last such
  admin key cannot be revoked. See
  [chapter 12](docs/guide/12-access-control.md#level-2-api-keys-and-groups) of the guide
  (enterprise#269).
- **`/{dataset}/sparql` takes queries only, as on Fuseki.** Updates go to `/{dataset}/update` or
  `/{dataset}`; one sent to `/sparql` is refused with `400` or `415` and a message that names the
  address to use. The web UI's Query page does so by itself, also for the queries it saves in a
  dataset, and the Python and JavaScript clients did already. The Service Description of `/sparql`
  and `/query` no longer lists SPARQL Update. Workspaces are unchanged. See
  [which addresses write](docs/guide/11-fuseki.md#the-same-requests).
- **Change in behaviour:** on Linux, a query stops when its client closes the connection, on every
  service (SPARQL, explain, RDF4J, REST, GraphQL, search, MCP), as map and OGC API requests already
  did. An update stops too unless it has started to commit: it writes everything or nothing. A
  client that closes only its sending side while it waits counts as one that left: keep the
  connection open both ways until the answer is in.
- `geof:buffer` and `st:ST_Buffer` give a `POLYGON` when the buffer has one part, as PostGIS does,
  instead of a `MULTIPOLYGON` with one part (#1797).
- The REST API, GraphQL and Search give a property without `tts:key` one key, the same at every
  load and with or without a shape on it (#1735, #1753, #1755). Set `tts:key` to keep an old key.
  These keys change, only for properties of your own shapes that have no `tts:key`:
  - A property has its local name as written, as it has without a shape: `hasOperator`, `isOpen` and
    `is-part-of`, where they were `operator`, `open` and `partOf`. A plain SHACL shape on `ex:isOpen`
    no longer gives each record both `isOpen` and `open`.
  - The inverse of a property has `_inverse` after it: `from_inverse`, where it was `from`.
  - A longer path has its `sh:name` in lower camel case (`lockCode`), else the name of its last
    property (`asWKT`), where it was `p` and a number that could change at each load. A path that
    gives neither, or a key that is taken, is left out.
- `serve` starts at least 8 worker threads by default (`--threads`), also on a machine or
  container with fewer cores, where it started one per core. With one core, a long request held
  up every other request until it was done (#1575).
- A compaction that gave up no longer reports success (#1618): its task in `/$/tasks` ends with
  `"success": false`, and its `message` says why. It changed nothing; ask again later. See
  [the server](docs/server.md#operations), also for datasets that are written to all the time.
- **`st:ST_Point(x, y, srid)` gives a 2D point in that SRID**, as PostGIS does. The third argument
  was read as a height before, so the point had a Z and no reference system. For a height, use
  `st:ST_MakePoint(x, y, z)`, which is unchanged, or `st:ST_PointZ(x, y, z, srid)`. ([#1746](https://github.com/Matdata-eu/tripletrail/issues/1746))
- A known API key or token now works also while its address is sending too many unknown ones:
  after ten in a minute, only the next unknown ones get 429. Wrong passwords are counted apart
  from unknown keys. See [authentication](docs/server.md#authentication).
- `auth.trustedProxies` lists reverse proxies whose `X-Forwarded-For` names the client, without
  trusting them to sign users in. List your ingress there, so that failed sign-ins and the limits
  of anonymous callers are counted per client. See
  [behind a reverse proxy](docs/server.md#behind-a-reverse-proxy).
- A read replica says in its log when it lets more people read a dataset than its leader does. A
  replica takes over the data, not the leader's `--auth-config`, policies and `--limits`: the
  [reference](docs/server.md#read-replicas) and the guide now say so, with an example.
- The Rust function `tripletrail::text::fold` is gone. `tripletrail::text::folded` takes its place;
  it folds a whole text at once, as an accent can be a character of its own (#1769).
- What is asked in metres of a geometry in Web Mercator (EPSG:3857) is now measured on the ground,
  as for CRS84: `geof:distance`, `geof:metricLength`, `geof:metricArea`, `geof:metricPerimeter`,
  `geof:metricSize`, their forms with a unit, `geof:buffer`, `st:ST_DistanceSphere`,
  `st:ST_DWithinSphere` and `st:ST_LengthSpheroid`. Before, they gave the units of the projection
  as metres: 59% too much for a distance in Belgium, and another answer with the two geometries
  the other way round (#1795).
- Loading a shapefile whose text can't be decoded is now an error that names the `charset`
  option, which gives the encoding (`charset=ISO-8859-1`). Before, the file loaded with `�` for
  every such character (#1754). See [Shapefiles](docs/facade-x.md#shapefiles).
- A shapefile's `.prj` and a GeoJSON file's `crs` now give the coordinate system of the lifted
  geometries, where `geo.crs` does not. Before, projected coordinates were silently taken as
  longitudes and latitudes. A system that is not recognised is never guessed: `tripletrail lift`,
  a pipeline and the Import page then warn, as they do for coordinates that cannot be longitudes
  and latitudes. A lift that relied on the old answer keeps it with `geo.crs=CRS84` (#1757).
- Python: a plain `str` as a value of `substitutions` is a `TypeError` that names the variable and
  asks for `Literal('…')` or `NamedNode('…')`, as in pyoxigraph, in the engine and the remote
  client. The engine read it as an IRI, so a text with a colon found nothing, without an error
  (#1721).
- The Python package's README and the guide show `Engine.export_geoparquet` and
  `Engine.load_geoparquet`, with an example for GeoPandas (#1801).
- `tripletrail --help` has one short line per command; `tripletrail COMMAND --help` keeps the long
  text (#1819). `tripletrail load` ends with the number of quads in the dataset, and writes its
  `load step` lines only for a file that took 10 seconds or more, or with the new `--verbose`.
- Every command but `lift` takes several files after one `--data`, `--shapes` or `--lookup`, as
  `query` and `update` did: `tripletrail validate --data a.ttl b.ttl --shapes s.ttl` (#1799).
- OGC API: a collection whose shapes mark no time says so in its `description`, and its items
  answer a `datetime` with the header `TripleTrail-Ignored: datetime`, as every feature is kept
  (#1792).
- OGC API: `datetime` keeps the features of a collection that have no time, as OGC API – Features
  Part 1 asks (requirement 26 C). They were left out. The map's tiles and facets, `tt:validAt` and
  `tt:validDuring` still leave them out (#1932).
- **Enterprise:** `--audit-required` refuses changes (503) while the audit log cannot be written,
  such as on a full disk, and reads go on; `tripletrail_audit_log_failures_total` and
  `tripletrail_audit_log_writable` on `/$/metrics` and `auditLog` in `GET /$/server` say how
  the log is doing (enterprise #255).
- `DESCRIBE` gives the triples of the resource in the named graphs too, as Fuseki does, and not only
  those in the default graph. `FROM` and `FROM NAMED` limit it to their graphs.
- As on Fuseki, `DROP GRAPH` of a graph that does not exist and `CREATE GRAPH` of one with triples
  succeed without `SILENT`, so `DROP GRAPH <g> ; INSERT DATA …` works on its first run. They
  answered 400.
- Queries answer the formats that Fuseki clients ask for: a text table for `output=text` and
  `Accept: text/plain` (which gave TSV), N-Quads and TriG for a `CONSTRUCT`, and the default format,
  not 406, for an `Accept` that names no format the server writes. An `ASK` as CSV has
  Fuseki's `_askResult` header line.
- Language tags are given in the form of RFC 5646, as Jena and Fuseki do: `en-GB`, `zh-Hant-TW`. This
  goes for `LANG()` and for every format of an answer or an export. They came back in lower case. A
  filter that compares with a lower-case tag, such as `LANG(?l) = "en-gb"`, no longer matches:
  write `"en-GB"`, or use `langMatches`, which ignores case. Tags without a region or script (`en`,
  `nl`) don't change, and stored data needs no reload (#2073).
- The web UI's built-in MatGUI is 6.19.0 (was 6.15.0) (#1639). The results table shows small numbers
  as they are, not as 0.00. An answer without rows says so in every view, also on the Geo tab.
  Graph results download as Turtle, N-Triples, TriG, N-Quads, JSON-LD or RDF/XML. A query's
  prefixes start folded, and an unfinished query is flagged before you run it. The editor, the
  tabs and all views work with the keyboard and a screen reader. An update says "Update done" with
  its time. See [MatGUI's release notes](https://github.com/Matdata-eu/MatGUI/releases). If you load
  your own MatGUI with `--matgui-url`, use 6.19.0 there too.
- **Change in behaviour:** `--keep-alive-timeout` (60 seconds by default) also ends a request whose
  client is stuck: a body that brings less than 240 bytes a second over that time is answered
  408, and a connection whose client takes nothing of its answer for that long is closed. Uploads
  and downloads that keep moving are not cut off. `0` bounds neither, as before.
- **Change in behaviour:** a request line and its headers may be 1 MiB together. A longer one is
  answered 431.
- **Change in behaviour:** `before` and `after` a day, month or year in `/{ds}/search/results` and on
  the Records page leave that whole day, month or year out. `after 2026-12-27` had records of the
  27th. Use the new `from` and `until` to take it in (#2215).
- Rust: `Engine::validate` and the other `validate…` methods give an error when the shapes graph or
  the data graph does not exist, instead of saying that the data conforms.
  `validate_report_checked` and `validate_checked` still answer, and say what they checked (#2240).
- **Python, a change in behaviour:** `Engine.load` and `bulk_load` give each document its own blank
  nodes, as pyoxigraph, `tripletrail load` and the server's uploads do. Before, `_:b0` of two files
  became one node, and counts and sums over them were too large. Pass `rename_blank_nodes=False` to
  keep the labels, for example to load a dump in parts (#2424).
- `ofn:daysBetween` counts as GraphDB does: whole days of 24 hours, never negative. From
  `2019-01-01T10:00:00Z` to `2019-01-02T09:00:00Z` it gives 0, where it gave 1; the other way round
  it gives 0 too, where it gave -1. `tt:daysBetween` still counts from date to date, negative when
  the second is earlier (#2293).
- A routing function answers `400` for a `tt:` parameter that it would ignore, such as
  `tt:constraint` on `pgr_breadthFirstSearch` or `tt:departure` on `tt:route` (#2477).
- **Rust programs** that build a `PropertyProfile` themselves must give its new field
  `distinct_values_all`: whether `distinct_values` are those of the whole class (#2421).
- **`pgr_bellmanFord` and `pgr_edwardMoore`: a negative cost closes the edge in that direction**,
  as in pgRouting and in every other function (#2543). They took it as a cost below zero, so data
  that closes a direction with -1 gave routes over closed edges. With the edges 1-2 (cost 10), 2-3
  (cost -1) and 1-3 (cost 20), the route from 1 to 3 is now 1, 3 with cost 20; it was 1, 2, 3 with
  cost 9.
  If you used negative costs on purpose: no function takes them any more. Adding one amount to
  every cost, so that none is negative, keeps the cheapest route only among routes with as many
  edges.
- **`pgr:path_id` counts as in pgRouting** (#2545). `pgr_KSP` and `pgr_withPointsKSP` number the
  paths on over all starts and ends: two starts, one end and `pgr:K 2` give 1, 2, 3, 4, where they
  gave 1, 2, 1, 2. So grouping by `?path_id` no longer mixes the paths of two starts. If you used
  the number as the rank of a path, `MIN(?path_id)` per start and end gives where to count from.
  In `pgr_dijkstraVia`, `pgr_trspVia` and their forms with points, a leg keeps its number when one
  before it has no path: without a way for the first of two legs, the other one is 2, where it was
  1.
- A SHACL shape that refers to itself no longer reports valid data: two persons who know each
  other both conform to "whoever a person knows is a valid person", and so do lists of more than
  20 items and chains of any length. Before, a node did not conform 64 shapes down. See
  [shapes that refer to themselves](docs/validation-and-reasoning.md#shapes-that-refer-to-themselves)
  (#2559).
- SHACL compares integers and decimals exactly, as SPARQL does, and no longer as doubles (#2560).
  With `sh:maxInclusive 9007199254740992`, the value 9007199254740993 is now a violation; before,
  the two were taken as equal. A decimal and an `xsd:float` are compared as floats, so
  `"0.1"^^xsd:float` is within `sh:maxInclusive 0.1`. An `xsd:integer` may have any number of
  digits.
- **`GROUP_CONCAT` over a sub-select with `ORDER BY` joins the values in that order**, as Fuseki does.
  `SELECT (GROUP_CONCAT(?stop) AS ?route) { SELECT ?stop { … } ORDER BY ?km }` gave the stops in
  alphabetical order. Without an `ORDER BY` in the sub-select, the order is still open
  ([#2575](https://github.com/Matdata-eu/tripletrail/issues/2575)).
- **A literal in a triple term keeps the text it was written with**, as Fuseki has it. After loading
  `:r rdf:reifies <<( :track :length 1.50 )>>`, the pattern
  `?r rdf:reifies <<( :track :length 1.50 )>>` found nothing, and neither did a
  `DELETE WHERE` with it, because the query read `1.50` as `1.5`. Both now find the triple.
  `OBJECT()` gives `1.50`, `=` still compares by value, and a pattern with `1.5` finds only `1.5`
  ([#2576](https://github.com/Matdata-eu/tripletrail/issues/2576)).
- `/{dataset}/why-empty` answers `503` when its time runs out, as the query does, not `400`; what
  else a query fails with has the same status on both (#2451).
- Python: `dump(path)` without a format takes it from the path's extension, as pyoxigraph does,
  and refuses an extension it doesn't know. It wrote N-Quads or N-Triples whatever the file's
  name (#2426).
- Python: a file or store that is not there raises `FileNotFoundError` with its name, a document
  that does not parse a `SyntaxError` with its file and line, and a value that is no quad a
  `TypeError`, as in pyoxigraph (#2429).
- `st:ST_IsValid`, `st:ST_IsValidReason` and `st:ST_IsValidDetail` are fast for detailed borders,
  and with them `st:ST_MakeValid` and `st:ST_SimplifyPreserveTopology` of valid areas (#2443). A
  ring that goes back along itself is invalid, as in PostGIS.
- `pgr_dijkstraVia` and `pgr_withPointsVia` take `pgr:U_turn_on_edge false`, which they ignored.
  With it, `pgr_trspVia` turns back where that is the only way, as pgRouting does; it left the leg
  out (#2542).
- `pgr_withPointsKSP` also returns the paths that leave a point the other way along its edge
  (#2544).
- `pgr_contraction` lists every vertex that it contracts. One that belonged to the dearer of two
  ways between the same vertices was in no list (#2546).
- `pgr_connectedComponents` and `pgr_strongComponents` name a component of numbered vertices by its
  smallest number, as pgRouting does: one with 3 and 10 is 3. It was 10, the first as text. The
  rows of these functions, `pgr_floydWarshall` and `pgr_johnson` come in that order too. IRIs are
  compared by their text, as before (#2547).
- A SHACL report has a result for `sh:qualifiedMinCount` and one for `sh:qualifiedMaxCount` when a
  property breaks both, which it can when the minimum is above the maximum (#2561). It had the
  first only.
- `sh:datatype xsd:double` and `xsd:float` report `"Infinity"`, `"inf"` and `"nan"`, which are not
  valid: XSD writes `INF` and `NaN` (#2562).
- A path that can have no steps (`ex:a ex:p* ?x`) in a `GRAPH` that doesn't exist no longer gives a row,
  whatever the path looks like, also with `FROM` and in an update. In `EXISTS`, such a path from a
  variable that the row outside binds matches its value, also when the value is in no triple. Both
  are as in Fuseki ([#2577](https://github.com/Matdata-eu/tripletrail/issues/2577)).
- `xsd:decimal()` of an `xsd:int`, an `xsd:long` or another type derived from `xsd:integer` gives
  the number, as Fuseki does. It gave no value, so a `FILTER` on it dropped the row. The casts to
  integer types and the numeric `fn:`, `math:` and `afn:` functions also read integers of up to 128
  bits, and those functions give no value for a literal outside its type, such as
  `"300"^^xsd:byte` (#2573).
- **`ASK`, `EXISTS` and a query with `LIMIT` no longer find a row in `GRAPH ?g { … }` that the query
  without them doesn't have.** It took an `OPTIONAL` and another pattern that share a variable, such as
  `GRAPH ?g { OPTIONAL { ?g ex:next ?e } ?e ex:name ?n }`
  ([#2585](https://github.com/Matdata-eu/tripletrail/issues/2585)).
- `REGEX` and `REPLACE` read their patterns as XPath does, as `sh:pattern` does (#2567).
  `REGEX("b", "^[a-z-[b]]$")` is false now, since `-[b]` leaves the b out; `\i` and `\c` are the
  characters of XML names; and `&&` within brackets is two times the character. With the flag `x`,
  `#` is a character and starts no comment, and spaces within brackets count.
- The form that edits a shape takes these patterns too; it refused `\i` and `\c` (#2567).
- `REGEX` and `REPLACE` take patterns of up to 10 MB when compiled, such as `^\w{1,20}$`, as
  `sh:pattern` does. A pattern that is too large is an error that names it; before, it gave no
  value, so a filter dropped every row.
- Callers under row rules that hide rows or properties read a dataset with a kept entailment
  (`--rdfs`, `--owl-rl`) as its data is written, without the graph of the inferred triples. The
  rules go by both. The start log and the admin API warn when that graph has a name of its own.
  See [row rules and entailment](docs/enterprise.md#row-rules-and-entailment).
- An RML or YARRRML mapping in a workspace's pipeline can read the databases of `serve
  --fx-connection NAME=URL`: it gives the name as its database (`d2rq:jdbcDSN "rail"`,
  `access: rail`). A server reads no other databases, and only for callers who may query a dataset
  without limits.

### Deprecated

- The `rail:` names of TripleTrail's own functions (`http://w3id.org/tripletrail/rail#`) and the
  `pgr:` names of its own options and result columns: write them `tt:`
  (`http://w3id.org/tripletrail/fn#`). So `rail:route` is `tt:route`, `rail:kmAt` is `tt:kmAt`,
  `pgr:function`, `pgr:network`, `pgr:constraint` and `pgr:vehicle` are `tt:function`,
  `tt:network`, `tt:constraint` and `tt:vehicle`, and a stored network's `pgr:edgeQuery` is
  `tt:edgeQuery`. What comes from pgRouting stays `pgr:` (`pgr:pgr_dijkstra`, `pgr:start_vid`,
  `pgr:agg_cost`), now with `pgr:alphaShape` and `pgr:analyzeGraph`. The old names give the same
  answers in every 1.x release, also mixed with the new ones (#1934).

### Performance

- Deleting recently added quads from a store of more than 16.8 million no longer rewrites every
  index in one commit while a merge runs in the background (#1576). Adding a graph of 500,000 quads
  to a store of 18 million and deleting it again in commits of 2,000, on one core, the longest
  commit took 2.6 s rather than 11.9 s. The log line of a slow commit now says how many indexes
  the commit rewrote in full, and why.
- After a large write, the spatial index compares the changed geometries by id and reads only
  those that are new or gone (#1595). A `MOVE` or `COPY` of a graph decodes none of them. With
  1 million polygons and the index built, `MOVE` takes 18 s (was 36 s) with a peak of 0.8 GB of
  extra memory (was 2.3 GB), `COPY` 17 s (was 30 s) and `DROP GRAPH` 6 s (was 24 s). Inserting
  1 million new polygons takes 33 s (was 43 s), with 0.9 GB instead of 1.9 GB.
- Counts per value over one class (`SELECT ?v (COUNT(?x) AS ?n) { ?x a <C> ; <p> ?v } GROUP BY
  ?v`, the query behind most facets) read only the class's part of a property that many classes
  share: 3 to 6 times faster for 37,000 of 329,000 subjects. For a large class, the count is
  shared out over the cores (#1596).
- An online compaction catches up with the writes made meanwhile without decoding their whole
  log in memory first. After a large commit that took about ten times the log's size; the
  catch-up now takes about a third of the memory (#1597).
- `COPY`, `MOVE` and `ADD` sent to the server copy the graph by term id again, as #1534 meant
  them to: only updates limited to some graphs did. A commit of more than 65,000 changes also
  writes them to the write-ahead log in the order of the dictionary (#1602).
- The map's feature list (`/{ds}/tiles/features`) of a large area with a facet filter or a named
  graph no longer runs a query over the area's features once the map is warmed up: the filters are
  tested in the map's facet index, as its facets do (#1619). Since 0.7.0 such a list could take
  several times longer, once that query passed its share of the query memory.
- A spatial filter on a geometry that a `BIND` computes, such as
  `BIND(geof:buffer(?river, 500, uom:metre) AS ?area) FILTER(geof:sfWithin(?point, ?area))`, computes
  each buffer once and searches the spatial index with it, instead of testing every pair (#1796).
- A routing network that is built while data is written stays cached when the writes do not touch
  what its edge query reads, such as vehicle positions. It was thrown away, so that under
  constant writes every route built the network again (#2060).
- A buffer in metres of a wide shape has fewer corners, and the same ones each time. Voronoi cells
  of points nearly in a row are exact: some were off by a few percent (#2442).
- A buffer of very many lines, such as the streets of a large town, is made of groups that lie
  together, in less than half the time (#2442).
- Queries that look things up row by row (`EXISTS`, `OPTIONAL`, joins on a few values) are up to
  16 % faster: a lookup no longer copies six shared counters, but two (#2605).
- The union of detailed areas, such as the borders of all countries, or of thousands of areas around
  one corner, takes less than half the time. An intersection with a detailed area and the Voronoi
  diagram of thousands of points take 15 to 30% less (#2476).
- The first map, list of collections or class list after a write no longer waits while the server
  looks for other ways to a geometry, when every feature of a class has one already. With a way
  over `geo:sfWithin` that search took longest: about 1.5 of 1.6 s with 20,000 features, and it
  grew with the data.
- After a small write, a caller under row rules waits less for the first map, list of collections or
  class list: what the server knows of each class is brought up to date from what the write
  changed, rather than read again from every instance.

### Fixed

- A class keeps its address in the REST API and its name in `/search/classes` when the dataset gets a
  shape of its own for it. `/api/v1/WorkOrder` became `/api/v1/work-order`, and the old address
  answered 404 (#2008).
- An own SHACL shape that gives a property an `sh:order` no longer takes it out of the map's filters,
  **Colour by** and the items of OGC API Features. Property shapes of the same path are read as one: what
  the own shape says goes first, and the facet, the type and the unit come from the generated shape
  unless the own one gives them (#2013).
- The Map page and the collections of OGC API Features show a dataset's classes at the first look after
  the first load into an empty dataset. The list made while it was empty was given once more (#2023).
- **Validate before and after** on the Shapes page no longer reports values as missing that are in a named
  graph. The generated shapes it validates with are made from the graphs it validates, the default
  graph unless others are ticked; they were made from every graph (#2027).
- A property with years, months and full dates (`xsd:gYear`, `xsd:gYearMonth`, `xsd:date`) holds dates of
  several precisions, not text. An edit in Records or through the REST API stores the kind that its text
  is: `1250` a year, `1250-03` a month. It stored a plain string before. Any other text is refused with a 422 that names the
  forms. Search finds such dates with **before**, **after** and **on** (#2056).
- With `--rdfs` or `--owl-rl`, the properties of the data keep the keys and the titles they have without
  entailment. An inferred super-property with the same local name, such as `dct:creator` beside
  `ex:creator`, could take `creator` and leave `creator_2` to the property it follows from. No two
  properties of a class have the same title any more: the inferred one is `creator (dct, derived)`
  (#2057).
- `/$/ready` no longer answers 503, and the Server page no longer says "building", while a write
  or a query uses a spatial index that is already built. A load balancer or Kubernetes could take
  a server that gets many geometry writes out of service for it (#1999).
- The CSV that the Map page's **Overview** downloads gives each feature's IRI as `id`. Before, it
  had the id of the OGC API, with `#`, `?` and `%` percent-encoded, and with `--base-iri` only the
  local part (#1635).
- The key of the map's **Colour by** and its **Overview** show a true/false property as "yes" and
  "no", as its filters do, and a text "true" stays as it is in all three. A facet of
  `/{ds}/tiles/facets` whose values are all booleans has `boolean: true` (#1636).
- With automatic failover, a REST, batch, GraphQL or OGC API Features write can no longer land on
  a server that has just stopped being the leader (#1656). It is refused, as a SPARQL update is.
  Before, a write that arrived at the very moment of the hand-over could stay in that server's
  copy only.
- `geof:buffer` in metres on longitude and latitude has the width `geof:distance` measures. It was up
  to 0.5 % too wide, so a search in a buffer found a few more features than a search by distance
  (#1797).
- A GeoSPARQL function of two geometries in different coordinate systems does a bounded amount of work
  for every geometry. `st:ST_Segmentize` gives no value when it would add more than 10 million points
  (#1966).
- `st:ST_AsEncodedPolyline` gives no value for coordinates that are too large for an encoded polyline,
  and `st:ST_LineFromEncodedPolyline` none for a text with such coordinates. Before, they gave other
  coordinates (#1990, #1993).
- `st:ST_SnapToGrid` writes clean decimals on a grid such as 0.000001: `50.942883`, not
  `50.942882999999995` (#1798).
- A query in which an `st:` function gets geometries in two coordinate systems says so: the
  answer has a `TripleTrail-Warning` header that names the two systems, the server's log has the
  same line, and the Query page shows it above the results. Until now the rows were left out
  without a word ([#1763](https://github.com/Matdata-eu/tripletrail/issues/1763)).
- A GeoSPARQL join of two classes keeps to `--query-memory` (#1688). A sub-select on one side
  joins by number like the other side, rather than with the text of every pair, and is faster. A
  join with more pairs than fit stops with 503 at the first ones too many.
- A query's timeout also stops the filter, `BIND`, `DISTINCT` or `GROUP BY` that follows a large join.
  They ran on to their end first, seconds after the timeout (#1959).
- A property shape on an inverse path without `sh:name` is shown with its direction, `← from`, on
  describe pages, in Records and in Search, which lists its values as links instead of text (#1735).
- The Import page and `POST /{ds}/import` read CSV files whose cells are separated by semicolons or
  tabs, as spreadsheets write them in much of Europe. The page shows the separator it found and lets
  you change it (#1733).
- The `sh:name` that a plain SHACL shape gives a property is used in Search, the Records grid, the
  CSV import and the Map's facets, as it already was on describe pages, and in the reader's
  language when there are several. The property's key stays the same (#1736).
- A SHACL shape that only checks the data no longer moves the other properties of a describe page to
  an *Other properties* tab: its row joins *Attributes* or *Links* (#1737).
- The Shapes page names a property shape without an IRI in the validation results by its node shape and
  its name or path ("Section › Maximum speed"), not by the end of its Turtle (#1741).
- The Shapes page says in words which shapes are in use ("4 shapes from the data · 13 generated"), and shows
  the number of instances for a shape in the data that targets one class (#1742).
- Search, the Records page, the REST and GraphQL APIs show the label of a linked resource, and of a
  row, in the reader's language (`Accept-Language`, or `lang` for the search), as the map and the
  describe pages do, not the first in the alphabet of all languages. Rows and values are sorted
  by the label shown (#1775).
- Changing a plain SHACL shape of the data on the Shapes page no longer adds a class named after the
  shape. The change applies to every class the shape targets (#1778).
- A search with two conditions on one property, such as a range of dates, shows its column once, in the
  table and in the CSV (#1790).
- The geometry nodes of features (`geo:hasGeometry [ a geo:Geometry ; geo:asWKT … ]`) are no longer an
  empty `Geometry` layer in OGC API Features, nor a class on the Search page. Features that are
  themselves typed as a geometry still are (#1815).
- The web UI labels sizes with the units they are counted in, `KiB`, `MiB` and `GiB`: a quota of `200MB`
  shows as `191 MiB`, not as `191 MB` (#1817).
- A property that holds both dates and dates with a time (`xsd:date` and `xsd:dateTime`) is a date
  in the REST and GraphQL APIs, OpenAPI, Records, CSV import, Search and the Map's range filter.
  Before, it was taken as text, so an edit stored a string, which date filters then left out. The
  generated shape lists both datatypes: `sh:datatype ( xsd:date xsd:dateTime )` (#1839).
- A shape with `tts:` settings that targets several classes, such as one that puts two classes in a
  profile, no longer hides all but one of them: Search, the Records page, the REST and GraphQL
  APIs and the map list each class with its own records and properties. Where such a shape
  replaces the generated ones, each class goes by its own local name, not by the `tts:key` and
  name of the shape (#1916).
- `profile=` knows the profiles that the shapes in the data declare or name, as the readers already
  read those shapes. Such a profile was refused as unknown (#1922).
- In Records, a date and time with whole minutes, as the browser's picker gives it, can be saved, in
  the form and in the grid, and an edited value keeps its time zone, which the field now shows and
  lets you change. Before, the first was refused and the second lost its `Z` or offset (#1716).
- Search's **Download CSV** has all matching rows, up to 10,000, and the page says so when more
  match. It had the first 100 without a word. `/{ds}/search/results?f=csv` without a `limit` gives
  up to 10,000 rows as well (#1789).
- Search and Records compare years (`xsd:gYear`) as numbers: "greater than" and "between" find
  them, and a year has a range with a bar chart instead of a list of single years. Months
  (`xsd:gYearMonth`) are filtered as dates. In `/{ds}/search/classes` their `kind` is `year` and
  `date`; both were `text`. A comparison with a number on a key that holds text, dates or
  booleans answers a 422 that says what to use; it found nothing without a word (#1777).
- A number is found and counted however it is written: `rating=400` in the OGC API, the REST API
  and the map's filters finds `400`, `400.0` and `400e0`, as `filter=rating=400` did, and a
  facet lists that number once with all its features. Facets, `/search/values` and the tiles'
  `value` and `prop.` give a number the shortest way (`400` for `400.0`) (#1751).
- A value that only the dataset's kept RDFS or OWL entailment infers can no longer be edited by
  accident, which left the record with two values. The Records form shows it as derived, with the
  key it follows from, and the REST API (single writes, batches and CSV import) refuses to
  change or remove it with a 422 that names that key. New values are never written into the
  inferred graph, and `?dry=true` lists the `inferred` values (#1774).
- On a full disk a write is refused with `507` and a text that says so, and nothing of it is there
  after a restart. A write that failed half way could be completed by the next one, or come back
  when the server started again. The server no longer reports an internal error, stops cleanly, and
  a start that fails ends the process with the reason instead of leaving the dataset "still being
  opened". A bulk load that cannot be saved is undone, and a checkpoint that cannot be written
  leaves no files behind (tripletrail-enterprise#260).
- REST and OGC API: a record or feature read and sent back with `PUT` stays as it was. Its values
  that no read shows, such as a geometry or an address on a blank node without a shape, were
  deleted without a word. A `PUT` that would still delete such data, by changing an object with more
  below it than the record gives, is refused with a 422 that names the key. Values sent back as
  they were read also keep their form (`1.50`) and their graph (#2002).
- The REST API, GraphQL and the OGC API read and give decimals and whole numbers with all their digits.
  A small number such as `1e-7`, as JavaScript and Python write it, was refused for an `xsd:decimal`,
  a long one lost digits without a word, and a whole number beyond 64 bits could not be written (#2006).
- A `LIMIT` or `OFFSET` in a SPARQL-based SHACL constraint, a SPARQL validator or a SHACL-AF rule
  counts the rows of each focus node. It counted those of up to 4,096 focus nodes together, so
  validation missed violations, rules inferred too little, and an `ASK` validator with a limit
  reported values that conform (#1860).
- On a server with `--auth-config`, the web UI's **Datasets** page lists the datasets a caller may
  read for every caller, with the figures they may see. It was empty for all but the
  `tripletrail:admin` and `tripletrail:monitor` groups, and asked an anonymous visitor for the
  admin token at once. The dialog now asks for an API key there, and only when one is needed; the
  **Server** page says which key it needs (#1806).
- The files of the web UI and of the tools app no longer count for a caller's `requestsPerMinute`,
  `burst` and `maxConcurrent`: a limit on anonymous callers left the pages half loaded, as one page
  is some fifty files. Requests for data count as before. The example in the reference now has
  limits under which the Map and Search pages load (#1805).
- Search's **Download** and **SPARQL** menus open inside the results when their button is the
  first of a line. They opened under the facet panel, so **CSV** could not be seen or clicked at
  common window widths (#1788).
- **Open on the Map page** in Search no longer opens an empty map for a class whose features the
  map draws under narrower classes (roads that are each a motorway or a local road): it shows the
  layers of those classes, with the search's filters (#1728).
- In Records, **+ New** pressed right after a save keeps its empty form. The record that was just saved
  could be drawn over it when its answer arrived later (#1980).
- In Records, a click on ↓ or ↑ in the record drawer is no longer lost when the record that is
  loading arrives during the press (#1952).
- In the Records page's CSV import, **Next** is enabled as soon as the coordinate system of X and Y
  is typed, not only when its field loses the focus (#1764).
- `st:` functions that still calculated with two coordinate systems as if they were one, such as
  `ST_LineLocatePoint`, `ST_ClosestPoint`, `ST_AddPoint`, `ST_SetPoint`, `ST_Azimuth` and
  `ST_Rotate`, give no value for them and a warning, as the other `st:` functions do
  ([#2011](https://github.com/Matdata-eu/tripletrail/issues/2011)).
- EPSG:4087 (World Equidistant Cylindrical) and the older EPSG:32662 and 32663 are converted on the
  ellipsoid, as PROJ does. They were converted as on a sphere, 25 km too far north in Belgium. A
  store with geometries in one of them builds its spatial index again at its next open.
- What is asked in metres (`geof:distance`, `geof:metricLength`, `geof:buffer`, …) of a geometry in
  World Mercator (EPSG:3395), PDC Mercator (EPSG:3832) and every other Mercator, or in equidistant
  cylindrical (EPSG:4087, 4088), is measured on the ground, as in Web Mercator. It was in the units
  of the projection, 58 % too long in Belgium.
- A distance bound with `BIND` and tested in the `FILTER` of a join came back empty in every
  row when one side of the join was a sub-select and most of its resources had several matches.
  An `ORDER BY` or `MIN` of that distance was then wrong too, and a second test of it could leave
  out every row (#1690).
- On a phone, Records' **Import CSV…** shows the table that matches columns to keys, and the
  sentence above its buttons is readable. With X and Y chosen, the step no longer says that the
  geometry is missing from the file until the coordinate system is filled in (#1577).
- On a phone, the whole **+ Filter** form of the Records page is inside the window, with its
  **Add filter** button (#1578).
- A syntax error in a large N-Triples or N-Quads file is reported with its line in the file, not
  its line in the part of the file that was parsed on its own (#1579). `tripletrail load` and
  `serve --load` also name the file: `Error: bad.nt: Parser error at line 150001 …`.
- While long queries keep every worker (`--threads`) busy, health checks (`/$/ping`, `/$/ready`,
  `/$/role/{name}`), replicas reading their leader's log, and writes no longer wait behind them.
- A request whose client offers another protocol next to HTTP/1.1 is answered in HTTP/1.1, and
  its connection stays open for the next one.
- While a server opens its datasets after a start, a request for one that isn't open yet, or for
  an alias of it, answers `503` with `Retry-After` instead of `404`, so a client can tell "not
  yet" from "no such dataset". The paths without a dataset name (`/query`, `/update`) no longer
  go to the first of several datasets that opens (#1580).
- The Helm chart of a release installs that release's image. Without `image.tag` it installed the
  image `main`, the next release as it stands (#1631).
- `pgr_findCloseEdges` refuses a point in another coordinate system than the edges, with an error
  that names both systems and says how to transform the point. It compared their bare numbers,
  so it found nothing, or a wrong edge
  ([#1924](https://github.com/Matdata-eu/tripletrail/issues/1924)).
- The GraphQL page's first examples leave out the keys the first records have no value for, such
  as a geometry that is a blank node, and the schema describes what `hasGeometry` holds (#1582).
- On a phone, the row of tabs is scrolled to the page you are on, in the admin UI and in the
  tools app (#1583).
- The web UI shows its "What's new" dot for a final release to a browser that has seen a release
  candidate of it (#1626).
- A read replica gets past a transaction of any length. One whose log was longer than 1 GiB kept
  it asking its leader for the same bytes again and again, without an error, until it copied a
  new base. It now collects a long transaction in a file (`NAME.replica-log`) and applies it from
  there in one commit, without holding its text in memory; `collectedBytes` in its status says
  how far it is. A read over a slow link no longer fails for taking longer than `--follow-wait`
  and 5 seconds, and a log that ends inside a transaction is reported as an error (#1594).
- A read replica no longer says that it is caught up (`behindBytes` and `lagSeconds` 0) before its
  leader has told it how long the log is that it reads next: after a new base, a checkpoint of the
  leader, or a restart. `behindBytes` is null until then (#1610).
- An online compaction waits for a build of the spatial index and for the end of a write, as it
  does for queries. Before, a build in the background could panic when the compaction replaced
  the data under it (#1611).
- A path or a blank node from a feature to a computed property of its geometry, as
  `?f geo:hasGeometry/geo:hasMetricLength ?l` or `?f geo:hasGeometry [ geo:hasMetricArea ?a ]`,
  gives each feature its own value. It gave every feature the values of all geometries; the form
  with a variable for the geometry was right (#1743).
- `st:ST_GeomFromText(wkt, srid)` keeps the SRID, as `st:ST_GeometryFromText` does. It was
  ignored: the geometry was read as longitude and latitude, so a distance query copied from PostGIS
  found nothing. It also keeps Z and M now, and an SRID of 0 means none in every `*FromText`
  function (#1744).
- The Import page drafts a query with every column for a long file too. It looked at the first
  2,000 triples, which for a table of 2,000 rows are only the links to its rows, so the draft
  lost columns and then came out empty. It now looks at the first 1,000 records, whole. ([#1758](https://github.com/Matdata-eu/tripletrail/issues/1758))
- The query the Import page drafts keeps every value. One that did not fit the type guessed for
  its column, such as `unknown` among numbers, was left out without a word. It now keeps its
  text, and the page and the query say how many do. The type is also chosen from the whole
  column rather than from the first records. ([#1759](https://github.com/Matdata-eu/tripletrail/issues/1759))
- Full-text search finds text whose accents are stored as characters of their own (decomposed
  text, as macOS file names and many export tools write it), and folds more letters: `å`, `ø`,
  `ł`, `ß` (`ss`), `æ` (`ae`), `œ` (`oe`) and Greek accents, so `strasse` finds "Straße" and
  `μαρμαρο` finds "μάρμαρο". The label search of the map, the Search page and the REST API do the
  same. The index is made in memory, so there is nothing to rebuild (#1769).
- CONSTRUCT, DESCRIBE and a Graph Store GET of one graph answer JSON-LD (`Accept:
  application/ld+json` or `format=jsonld`), as the documentation said. They answered 406 (#1767).
- Python: `validate` on a dataset of a server (`tripletrail.connect`) no longer fails with a
  `TypeError` when a result has a `sh:message` (#1725).
- Shapes in the data keep the prefixes that their SPARQL constraints take from an ontology
  (`sh:prefixes`, `sh:declare`). Without them the shapes could not be used, and REST writes and
  the Records page checked nothing without saying so. When shapes can't be used for another
  reason, a write's `violations` now hold one `notChecked` item with the reason, never an empty
  list, and the Records page shows it (#1723).
- A join on `geof:sfEquals`, `st:ST_Equals` or `geo:sfEquals` between two variables returns the
  pairs in which both geometries are empty (`POINT EMPTY`), as the function counts them equal.
  The spatial index holds no empty geometries, so these rows were missing (#1712).
- Shapefiles keep their accents, heights and whole numbers:
  - Text is decoded with the encoding that the `.cpg` file or the `.dbf` names, or the new
    `charset` option. Before, it was always read as UTF-8, and other text came out with `�`
    (#1754).
  - Geometries with heights are written with them, as `POINT Z(…)`; they were dropped (#1752).
  - Numeric fields without decimals give `xsd:integer`, with all their digits, instead of
    `xsd:double` (#1756). A query that matches the double literal itself needs a change.
- The Import page reads a zipped shapefile, as it says it does: its drafted query has the
  attributes and the geometry, and with several shapefiles in the zip you choose one. Before, it
  only listed the names of the files. A `.shp` alone gets a message that says what to upload.
  Lift queries read a shapefile in an archive too, with `from-archive`. The drafts of KML and GPX
  files now have their geometries as well (#1760).
- `st:ST_Snap` adds a vertex where a segment comes within the tolerance of a vertex of the other
  geometry, as PostGIS does, so a valve in the middle of a pipe's segment gets connected. Before,
  the line came back unchanged. A vertex no longer moves to the other geometry's segments, which
  PostGIS doesn't do either (#1750).
- The describe page of a resource whose geometry is in a projected system, such as Belgian Lambert
  72, has its **Open in map** and **Open in OpenStreetMap** too (#1749).
- `COPY SILENT` and `MOVE SILENT` of a graph that does not exist leave their target as it is, as on
  Fuseki. They emptied it. Without `SILENT`, `COPY` and `ADD` of such a graph answer 400 and
  change nothing, as `MOVE` did.
- The RDF4J API binds the values a prepared update gives its variables (`$name=`), alone and in a
  transaction. They were ignored, so a `DELETE` with a bound subject ran for every subject.
- `infer=false` on the RDF4J endpoints (queries and `statements`) leaves out the inferred
  triples of a dataset that keeps its entailment (`--rdfs`, `--owl-rl`), so an export of the
  asserted data holds only that. It was ignored. GraphDB's `FROM <http://www.ontotext.com/explicit>`
  and `…/implicit` work there too (#1772).
- With a kept entailment (`--rdfs`, `--owl-rl`), a class has the same properties in Search, Records
  and the APIs as without it, and its links keep their target (#1773). Before, it also showed the
  properties of its sibling classes. What is inferred of its own records, such as a
  super-property, stays and is marked: `tts:inferred` in the generated shapes, `"inferred": true`
  in `/{ds}/search/classes`. Without an entailment too, a generated shape no longer takes over
  the generated properties of a superclass. See [Shapes](docs/server.md#shapes).
- A link to resources with several classes shows their names again in Search, Records, REST and
  GraphQL, instead of their IRIs (#1729). It leads to a class they all have, the most specific one.
- `tripletrail validate` warns when it checked nothing (#1726): the shapes files hold no shapes, no
  shape has a target, or a shape matched no data. Its last line counts the shapes and focus nodes
  that were checked. The exit status stays 0. In Python, `Engine.validate` raises a `ValueError`
  for a graph that does not exist, where it answered that the data conforms. See
  [SHACL validation](docs/validation-and-reasoning.md#shacl-validation).
- OGC API filters on an `xsd:gYear` property compare it with whole numbers (`built > 2000`,
  `BETWEEN 2000 AND 2010`), which found nothing, and with a `DATE` or a `TIMESTAMP` by the first day
  of the year, which was wrong for the year itself. The same goes for the first day of an
  `xsd:gYearMonth`, and the temporal functions read both.
- SHACL value ranges and `sh:lessThan` compare `xsd:gYear`, `xsd:gYearMonth`, `xsd:gMonthDay`,
  `xsd:gMonth` and `xsd:gDay` values, as queries do (#1765). Before, every such value was reported
  as out of range.
- `GROUP_CONCAT` over numbers, dates, booleans, IRIs or a mix of them gives their text joined, as
  Fuseki does (`1 2.5 "abc"` gives `1|2.5|abc`). It gave no value as soon as a group held anything but
  strings. A group with an unbound value still has none, as in Fuseki (#1794).
- A dataset named by `--dataset` or `--attach` that a swap or a `DELETE` removed with its files
  (`delete-files=true`) is no longer made again, empty, by a restart with the same command line.
  The log says why it is not served, and `POST /$/datasets` can make one of that name again (#1818).
- Python: the rdflib store gives a string back as `Literal("oak")`, as rdflib's own stores do. It
  gave `Literal("oak", datatype=XSD.string)`, which rdflib does not treat as equal, so a
  comparison or a lookup in a set found nothing (#1783).
- The index of the REST API (`/{ds}/api/v1`) counts the records that each class's list gives. It
  counted those of every graph, so a class with records only in named graphs had a count there and
  an empty list. Classes with a shape of the dataset's own have a `count` now too (#1738).
- The documentation says how a Rust project depends on the `tripletrail` crate: from Git at a
  release's tag, with the `[patch.crates-io]` lines it needs. Without those it does not compile (#1724, see
  [the library](docs/library.md#add-it-to-your-project)).
- The Map page's *Colour by* draws the colours of its key when a property has the same value in two
  datatypes, such as `160` and `"160"`: every feature stayed in the layer's own colour. The key and
  the filters list such a value once, and `/{ds}/tiles/facets` answers it once with its counts added
  up (#1727).
- Map: a colour, a filter or a hidden layer picked while the map is still loading is drawn. It
  was lost before, while the key showed it (#1964).
- Map: the page goes to the data also when the server doesn't have the extents of the layers at the
  first request, as after a start or a write. It stayed at the whole world (#1947).
- Explore: the list of a class stays after a click on its chip. It closed again at once when the
  answer came fast (#1955).
- A JSON-LD file that names a remote context (`"@context": "https://schema.org/"`) is refused with a
  message that names the context and says what to do: TripleTrail does not fetch it, so put the
  context in the file, or convert the file to Turtle or N-Triples first. Before, the message was "No
  LoadDocumentCallback has been set to load remote contexts" (#1768).
- Python: other threads run while `Engine.query` evaluates a query. It held the GIL until the query
  was evaluated, so one slow query stopped every other request of a threaded web application, and
  queries on several threads ran one after another (#1720).
- On the Shapes page's Diagram, the Mermaid text stays open when the page draws itself again, for
  example after a zoom, and follows the filters and the draft (#1837).
- The web UI's Server page says who may change datasets. With `--auth-config` it no longer claims
  that anyone who reaches the server can; `/$/server` has the same as `changes` (#1811).
- The web UI's Access page shows the users who sign in with a password, the admins of each dataset
  and name pattern, and when a key was last used as a local time. `GET /$/access` answers
  `readAllGraphs: true` for a policy that writes all graphs, as its callers read them too, and how
  many users are in each group (#1812).
- `/$/stats` and the Datasets page show a `tripletrail:monitor` key the figures of every dataset, as
  `/$/metrics` does, also of those whose policies don't let it read the data (#1808).
- On a dataset closed to anonymous callers, the web UI's Search page draws its results on the map, and
  "Open on the Map page" carries the filters: these requests were sent without the key (#1821).
- An online compaction (`POST /$/compact/{ds}`) no longer gives up because several clients write
  without a pause. At the switch to the new data it waited for updates that were themselves
  waiting for the compaction (#1616).
- Signing out of the tools app no longer signs in again by itself when the page still waited for an
  answer of the server (single sign-on, #1905).
- `tripletrail validate` and `tripletrail infer` stop with an error that names the graph when the
  graph given with `--shapes-graph`, `--data-graph` or `--lookup-graph` does not exist (#1714).
  They said that the data conforms, so a misspelt name passed in a script. The `validate` step of a
  pipeline gives a warning in its report. See
  [validation](docs/validation-and-reasoning.md).
- The OpenAPI definitions of the REST API and of OGC API Features say which operations take a
  token, and list the `401` answer (#1734): a generated client has a place for the token, and
  Swagger UI shows **Authorize**. A server without tokens says nothing. See
  [the REST API](docs/server.md#rest-api-json-ld).
- The Helm chart's ServiceMonitor scrapes each pod once with `failover.enabled` (#1809). It matched
  all three Services, so figures summed over the pods counted double or triple. Each Service has an
  `app.kubernetes.io/component` label now.
- Four accessibility findings of axe (WCAG 2.1 AA) are gone (#1820): the name of a map layer that is
  switched off is readable, the Server page's figures are a proper list, the Records grid has the
  roles a screen reader needs, and the links in the sketch of an OGC items page, and in the network
  drawings of describe pages, can be reached.
- `/$/datasets/{name}/validate` and `…/infer` answer `404` with the graph's name when the shapes
  graph or the data graph does not exist (#1709). They answered that the data conforms, or that
  nothing is inferred, so a misspelt name looked like valid data. See
  [validation](docs/server.md#validation-and-inference).
- A property that holds both whole numbers and decimals (`12` and `3.5`) is a number in the REST and
  GraphQL APIs, OpenAPI, Records, Search and the Map. Before, it was taken as text, so an edit
  stored `"18"` as a string, which number filters and routing then left out or refused. The
  generated shape lists both datatypes: `sh:datatype ( xsd:integer xsd:decimal )` (#1715).
- A routing parameter that takes one value, such as `pgr:constraint` or `pgr:distance`, answers 400
  when it is given a second, different one. Before, only the last value counted, so of two
  `pgr:constraint` conditions one was ignored without an error. Join them with `&&` (#1717).
- `pgr:directed` and the other true-or-false routing parameters answer 400 for any value but `true`,
  `false`, `1` and `0`. Before, `"yes"` or `"True"` meant false, so a route could go against a
  one-way street (#1718).
- A load into Oxigraph's store (`--store oxigraph`), and `read_target` of the RML crate, name a
  JSON-LD file's remote context and what to do about it, as the other loads do (#1896).
- The `pgr`, `path`, `st` and `window` services read the graphs that the query names with `FROM`,
  `default-graph-uri`, `USING` or `WITH` (in Python `default_graph`). Before, they
  read the store's default graph, so that a route `FROM` the planned network was computed on
  another one (#2033).
- An alternative property path (`ex:p|ex:q`) gives a row for each of its sides that joins two
  resources, as SPARQL 1.1 and its `UNION` form do. A pair that both sides joined came back once,
  so `COUNT(*)` was too low and `SUM` left values out. The same goes for `!(ex:p|^ex:q)`. Use
  `DISTINCT` where each pair should count once (#2071).
- A member of a failover cluster starts again with its own command after it was elected leader.
  With `--dataset NAME` (`TRIPLETRAIL_DATASETS`) in it, as the Helm chart gives every pod, it
  stopped at once: "ds is a read replica promoted to a leader" (#2015).
- JavaScript client: `graphs.put` and `graphs.post` take a stream in Node, such as
  `fs.createReadStream(path)`, so that a large file loads without being read into memory. It threw
  a `TypeError` (#2009).
- JavaScript client: the type `Term` tells IRIs and blank nodes, literals (with `its:dir`) and triple
  terms apart, `toValue` gives a triple term as N-Triples text instead of an object, and the types
  no longer need the DOM library (#2010).
- What a routing function finds counts against the query memory (`--query-memory`, `queryMemory`,
  else 1 GiB), and every function stops at the query's timeout (enterprise#253, enterprise#254). Past
  the limit the query answers 503. See [Routing](docs/routing.md#graph-analysis).
- A key or user with a date as `expires` works through that day, until midnight UTC. It stopped when the
  day began. A new key that has expired already is refused (#2066).
- A key limited to some datasets reads the figures (`/$/stats`) and limits (`/$/limits/{name}`) of those
  it may read, so the Datasets page shows them. They answered 403, also to the admin of the
  datasets (#2102). See [Access control](docs/guide/12-access-control.md#admins-of-a-group-of-datasets).
- The last key that lets someone administer the server can no longer be revoked, and revoking the key you
  are signed in with asks for a confirmation (`?confirm=self` in the API). Either one could lock every
  administrator out (#2103). See [Access control](docs/server.md#authentication).
- **Enterprise:** entries that could not be written to the audit log are no longer missing
  without a trace: the next line has their number (`lost`) and the time of the first
  (`lostSince`), `tripletrail audit verify` prints the gap and exits 3, and `audit report`
  warns (enterprise #255).
- A replica no longer takes a log of its leader for finished at the length it had when a checkpoint
  failed. In rare cases it could miss the writes made after that (tripletrail-enterprise#260).
- Turtle and N3 answers name their charset (`text/turtle; charset=utf-8`), as Fuseki's do. Clients that take
  `text/*` for Latin-1 without one, such as `.text` of Python's requests, read accented letters
  wrong (#2055).
- Labels and shape names come in the first language of `Accept-Language` that there is one in, by
  the `q` values: with `nl-BE, nl;q=0.9, fr;q=0.8`, a resource without a Dutch label shows its
  French one. Only the first language counted, and then English (#2058). See
  [the REST API](docs/guide/10-maps-and-apis.md).
- The geometry nodes of features (`geo:Geometry`) are no empty class of the REST and GraphQL APIs either,
  nor of the OGC API and Search for a caller whose row rules hide some of the features (#2065).
- `LOAD` answers 400 and says what to use instead; it was a 500. The documentation no longer lists it among
  the updates that work (#2067). See [Moving from Fuseki](docs/guide/11-fuseki.md#small-differences).
- SHACL validation runs a rule or constraint that routes from a node its pattern finds
  (`$this ex:at ?at` and then `pgr:start_vid ?at`), as `infer` does, instead of ending in an error
  (#2016).
- `tt:geomBetweenKm` gives the part of a kilometre range that is on the line when the range goes
  past the line's end or begins or ends inside a jump, instead of no value (#2030).
- Data that RDF/XML can't write, such as a predicate that does not end in an XML name, is an
  error that names the predicate instead of a file no parser reads: the server answers 406, and
  `convert`, `query`, `update` and `dump` exit with status 1 and leave no output file (#2052).
- A query that selects a variable which is not in its `GROUP BY` is refused with a message that names
  the variable, its place and the rule, not with "unexpected end of the text" (#2059).
- `load`, `serve --load`, `query`, `update`, `validate`, `convert`, `canon` and `diff` read
  gzipped RDF files such as `kg.nq.gz`, the backups the server writes among them. A file that is
  cut off is an error, and nothing of it is loaded (#2063).
- An integer beyond 64 bits is a number in expressions, up to 128 bits: `isNumeric`, arithmetic,
  comparison, `SUM` and `ORDER BY` treated it as an error, and so they did a result past 64 bits
  (#2072).
- Three results are now as Fuseki's: a string with a language tag is true in `FILTER` and `IF` when
  it is not empty, a comparison with `NaN` is false instead of an error, and `SUBSTR` rounds
  numbers that are not whole (#2074).
- Turtle, TriG, N-Triples and N-Quads files that start with a UTF-8 byte order mark, as many files
  saved on Windows do, are read. They were refused with a syntax error on line 1.
- An XML literal read from RDF/XML (`rdf:parseType="Literal"`) declares only the namespaces it
  uses, as in exclusive canonical XML, and not every prefix of the document: `<b>x</b>`
  is read as `<b>x</b>` (#2081).
- TriX with the root element `<trix>`, as Jena writes it, is read like `<TriX>` (#2082).
- `tripletrail config import-fuseki` writes `union-default-graph: true` for a dataset with a reasoner.
  Without it, queries on the moved dataset did not read the inferred triples.
- RDF/XML writes every blank node label as a valid XML name (`rdf:nodeID="x03c2"` for a label
  that starts with a digit), a different one for each label, so other tools read the file (#2086).
- The address of a dataset (`/{ds}`) takes Graph Store requests as `/{ds}/data` does, in every RDF
  format it reads, so Jena's `RDFConnectionFuseki` works with that one address.
- Restoring a backup file that is cut off or damaged answers 422 with the file's name, what is
  wrong with it and that nothing was restored, instead of a 500 (#2104).
- Python, rdflib store: a triple read from a graph is found and removed again when its literal is not
  in rdflib's own form, such as a dateTime that ends in `Z`. `g.remove(triple)` did nothing, without
  an error. Such literals now come back as they are stored (#2038).
- Python, rdflib store: `initBindings` takes names with a `?`, and leaves out variables that the query
  does not have, as rdflib does (#2045).
- Python: reading the result of `Engine.query` in another thread raises a `RuntimeError` that says what
  to do. It was a panic, which `except Exception` does not catch. The results of a remote query can
  be read in any thread (#2039).
- Python and JavaScript clients: a query timeout that passes during the answer is a timeout error
  (`TimeoutError`, or a `TripleTrailError` with `timedOut`). It was a network error. An answer that
  breaks off for another reason is a `RemoteError` or a `TripleTrailError` (#2040).
- Python: `RemoteDataset.load` uses `base_iri` for TriG and N-Quads too (#2041).
- Shapes page: shapes inside another shape, such as the members of `sh:or`, are no longer listed as
  "(unnamed shape)" (#2018). A shape without a label is named by its IRI, with its class next to it,
  so that several shapes of one class differ, and a deactivated shape says so in the tree (#2089).
- Shapes page and `shapes/edit?validate=true`: each validation result has the `sh:message` of its
  shape, for SPARQL constraints too (#2026).
- CSV import: a row whose link matches no record also reports what is wrong in its other cells
  (#2021).
- Explore: the view moves to a found path and to the nearest results when they are outside it, and
  keeps what was in view when the map opens (#2036). A node takes its colour and its place in the legend
  from its most specific class, and its describe page names that class first (#2037).
- **The admin UI opens on a server without anonymous access.** With `"anonymous": false` a browser
  got a line of text and no way to give an API key. The pages and files of `/$/ui/` hold no data, so
  they now answer without credentials, as the tools app's do. The page asks for the key and shows what
  it may read. The APIs stay closed. (#2062)
- **The Map's feature card works on a phone and by keyboard.** On a narrow screen the card is a sheet
  over the lower part of the map, with the feature in view above it. It used to open below the
  screen. The card takes the focus when it opens, Escape closes it, and the focus goes back to where
  it was. (#2068, #2069)
- The admin UI has a "Skip to the content" link past the top bar, as the tools app has. (#2069)
- The Search page's **More** menu stands beside its class tabs, not among them, and a long GraphQL
  query can be scrolled by keyboard and shows when it has the focus. (#2105)
- `spreadsheet.align-headers=true`, a Facade-X option: a row whose first cells are empty has its other
  values under their own headers (#2028).
- The Import page reads spreadsheets (`.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods`) with the first row
  of each sheet as column names, and drafts a kind of record for each sheet. It drafted an empty
  query. A file in which it finds no records now says so (#2028).
- The Import page takes a key column only when it is unique in the whole file, not only in the first
  1,000 records, so rows that share a key further down no longer become one record. When you choose
  such a column yourself, the page says how many rows share a value, and a row without one gets its
  row number (#2046).
- The Import page drafts the elements and attributes of an XML file whatever their namespace. It left
  them out (#2047).
- The Import page says which arrays of a JSON file its draft does not keep as they are: those inside
  other arrays, and those with a repeated value (#2048).
- The Import page gives a column the type of most of its values, also when one of the first does not
  fit, such as `NA` among numbers. That value stays text, and the page says so (#2049).
- The Import page types numbers written as `1.5e-04` as `xsd:double`. They stayed text (#2050).
- REST API: clients generated from the OpenAPI definition can write. The bodies of `POST`, `PUT` and
  `PATCH` have schemas of their own, without a required `id` or `type` (#2004), and `bbox` is described as
  one parameter with commas. A list with `bbox` given once per number is read too (#2003).
- GraphQL: a value that its field's type cannot hold, such as `NaN` or an integer beyond 64 bits,
  gives an error with its path and the value, and no longer `null` without a word. `Int` keeps to
  GraphQL's 32 bits; `xsd:long`, `xsd:unsignedLong` and `xsd:unsignedInt` read as the new scalar
  `Long` (#2005).
- The message of a record's violation, in the REST API, a batch, an import and GraphQL, is in the
  language of `Accept-Language` when its shape has messages in several, else in English. It was
  one of them at random (#2007).
- The Import page and the CSV import of Records (also `POST /{ds}/api/import`, as `warnings`) name
  the columns whose numbers have a decimal comma, such as `23,689`, and say that they stay text or
  are refused. The Import page said nothing (#2014).
- `pgr:K`, `pgr:cap`, `pgr:max_depth` and the other routing parameters that count something refuse
  a number with decimals, and `pgr:distance` a negative number or NaN, with an error that names
  the parameter. They were cut to a whole number or answered nothing (#2017).
- `tt:compatibilityReport` with a start and an end checks every row of an edge, such as every track of
  a section, not only the first. It said that a section conforms when its first track did, while
  `tt:route` left the section out (#2022).
- `pgr_findCloseEdges` on longitude and latitude answers with a `TripleTrail-Warning`: it measures
  in degrees, so the edge it gives may not be the closest on the ground. The warning and
  `docs/routing.md` say how to measure in metres.
- The flow functions (`pgr_maxFlow` and the others) use an edge both ways with
  `pgr:directed false`, with its `?capacity` where it gives none for the way back. They followed
  each edge only as it was drawn, and could answer 0 (#2024).
- The flow functions add up capacities with decimals exactly. They cut the decimals off, so that
  two edges of 6.3 carried 12 instead of 12.6 (#2025).
- The Map page, asking for a tile within a moment of a write, could keep it as it was before
  that write, until the next one or a reload. It now asks again once the server's map is up to
  date, which `/{ds}/tiles/version` says with `tilesBehind` (#2184).
- `pgr_edgeDisjointPaths` with `pgr:directed false` no longer gives two paths over the same edge
  when the edges have a reverse cost (#2034).
- A search, a filter or a save on the Records page in the moment its grid is drawn again no longer
  gives an error in the browser's console (#2147).
- The Diagram of the Shapes page keeps a part being dragged and what is typed in a form when the
  superclasses arrive a moment after the page (#2177). Before, the page was drawn again, the drop did
  nothing and the form was empty.
- A read replica logs a warning when its leader has a shape pack or own shapes, which a replica
  does not copy, and when a dataset without them is promoted (#2179). The documentation said in one
  place that a replica takes its leader's shapes; it now says how to put them on the new leader.
- The OGC API's `/conformance` names the classes of Part 4 (create, replace, update and delete)
  only to a caller who may write the dataset, and not for a read-only dataset. It named them to
  everyone, so a client offered editing that was then refused. For a key that may only add,
  `OPTIONS` and the OpenAPI definition no longer name `PUT` and `DELETE` (#2199).
- A computed facet of the map (`tts:select`) that took too long while the facet indexes were being made
  has its values once they are ready, without a write or a restart (#2193).
- A request body that the server leaves unread is dropped in small pieces.
- The sub-selects of a routing call (`SERVICE <http://w3id.org/tripletrail/pgr>`) stop at the
  query's timeout and when its client leaves, and keep to the query's memory limit, as those of
  the other built-in services do.
- Long texts that a query computes count against `--query-memory`, and one computed value has a
  longest size: a quarter of that limit, at least 16 MiB and at most 256 MiB. A query past it
  ends with an error that says so. See [operations](docs/server.md#operations).
- A relation triple such as `?b geo:sfWithin ?zone` now takes about as much memory and time as the
  same query with a `FILTER`, also when the zone has many vertices.
- The web UI reads a decimal comma in its number boxes: `22,5` in a Records form, in **Edit cells**,
  in **Set value** or in a number filter of Records, Search or the Map page is 22.5, and
  `1.234,5` is refused with a message. In a browser in English, a Records form and **Edit cells**
  stored 225, without a warning (#2226).
- Requests whose clients send their body or take their answer slowly no longer hold up others: a
  thread that waits for its client gets a stand-in.
- A SHACL validation keeps to the request's timeout and stops when its client goes away, for every
  request that validates: the SHACL service, `validate` and `infer`, the preview of a shapes edit,
  the check of a record that is written, and shapes that filter a route (enterprise #274).
- The datatype that a shape declares for a property holds for REST, GraphQL, Search, Records and
  the CSV import, also when a value in the data is of another type. One wrong value used to make
  a column of numbers text, so that each corrected number was saved with the wrong type. Records
  shows such a value in a text box, to be corrected (#2243).
- A node shape that only says something about its class, such as `tts:labelPath` or `tts:color`,
  leaves the class its properties. In REST, GraphQL, Search and Records the class used to lose
  them, or to get those of the other classes under the same superclass (#2252).
- The rows that a built-in service (`pgr`, `path`, `window`, `st`) collects from its sub-selects
  count against the query memory when a limit is set (`--query-memory`, `queryMemory`,
  `query-memory=`). A call whose rows don't fit fails with a 503 that says so. If a routing query
  on a large network is refused now, raise the limit.
- Validating or inferring on a named graph runs the routing of a rule or constraint
  (`SERVICE <http://w3id.org/tripletrail/pgr>` and the other built-in services) on that graph, as
  the rest of the shapes. It ran on the default graph, so the report could be wrong (#2306).
- Search and Records filter and sort dates and times by when they are, whatever UTC offset each is
  written with; one without an offset follows `--time-offset`. They compared the text, so times
  with different offsets were found, left out or ordered wrongly (#2214).
- The date boxes of a Search filter read *from* and *until*, and take in both days: the same day in
  both finds that day, where it found nothing. For a property with times, each has a box for a
  time of day (#2215).
- Durations and times of day (`xsd:duration` and its kinds, `xsd:time`) sort by value in Search and
  Records, and Search filters them from and to, also with `lt`, `le`, `gt`, `ge` and `between` in
  the API (#2266).
- A store on disk opens again after a lenient load (`lenient=True` in Python) of IRIs that are not
  valid, such as one with a space, and after an update that uses them. It ended with "corrupt store
  file", and the commits after it could not be reached. Stores in that state open now, except
  where an IRI holds a line break or `<`. An error about a damaged log names the line, and [the
  documentation](docs/server.md#upgrading-tripletrail) says how to correct it (#2225).
- The union of a set of polygons no longer depends on the direction their rings are drawn in.
  `geof:aggUnion`, `st:ST_UnionAgg`, `st:ST_MemUnion`, `st:ST_CoverageUnion` and `st:ST_UnaryUnion`
  left out or subtracted polygons drawn the other way round, and filled holes drawn as their outer
  ring, so areas came out wrong without a message. Data from shapefiles and GeoJSON together has
  both directions (#2310, #2275).
- A dataset directory whose current write-ahead log (`wal-n.log`) is missing no longer opens
  without its last writes and without a message: it is refused, read-write and read-only, with
  an error that names the file and says how to go on. `open_read_only` of a directory that holds
  no store is an error too, not an empty dataset (#2218).
- `geof:metricLength`, `metricArea`, `metricPerimeter`, `metricSize`, their forms with a unit, the
  `geo:hasMetricLength` family and `st:ST_LengthSpheroid` gave the raw numbers of a coordinate
  system that TripleTrail does not know as metres, degrees included. They now give no value, as
  `geof:distance` does, with a warning that names the system. In a system whose unit is not the
  metre, such as US survey feet, they now convert to metres (#2248).
- The cluster functions (`st:ST_ClusterDBSCAN`, `st:ST_ClusterWithinWin`, `st:ST_ClusterKMeans` and
  the others) compared the raw numbers of geometries in two coordinate systems. They now give no
  value for them, and they and the aggregates (`st:ST_Extent`, `geof:aggUnion`, …) send the
  warning that names both systems (#2249).
- Metres asked of a geometry in a world equal-area projection (EPSG:6933, 3410, 8857) are measured
  on the ground, as in Mercator: they were the units of the projection, 23 % too many in Belgium
  (#2262).
- `geof:transform` and `st:ST_Transform` between coordinate systems that measure heights from
  different surfaces, such as NAP and the ellipsoid, send a warning that the heights were copied and
  not converted (#2282).
- The Import page keeps the dates and times of a spreadsheet as they are: `07:30` is an `xsd:time`
  (it was a date in 1899), a day is an `xsd:date`, and a date with a time has no time zone (it was
  given UTC). In a query of your own, the Facade-X option `spreadsheet.typed-dates=true` does this
  (#2216).
- The note of the Import page and of the CSV import of Records on numbers with a decimal comma also
  names columns with points between thousands, such as `1.234,56`, and, in a file with commas between
  its cells, those whose numbers can't be thousands, such as `"1,5"` (#2279).
- The Import page adds a file to the whole dataset (its default graph) or to a graph of its own, and
  offers the first while the dataset has no named graphs, so that the records of a spreadsheet are on
  the Records, Search, Explore and Map pages. When a class has records only in named graphs, those
  pages say which, and the map no longer keeps looking for them (`graph=default` in the import API,
  `graphs` in `/{ds}/search/classes`) (#2209).
- A link drawn in the Shapes page's Diagram takes the records of its target class only: text such
  as `hoofd` is refused or flagged instead of saved. Shapes that link with `sh:node` to a class's
  node shape are read as references as well, before and after the class has records (#2207).
- A class keeps the name that its shape gives it once it has records, in Search, Records, Explore
  and the map (#2227).
- GraphQL answers introspection and `__typename` on a dataset without typed data, instead of a 500
  (#2222).
- With kept RDFS entailment and no union default graph, Search, the REST index and the OpenAPI
  document no longer list a class whose instances are only inferred, with 0 records (#2265).
- With `--cors` for every origin, a query that a SPARQL editor on another site sends as a form
  `POST` to `/{ds}/sparql` or `/{ds}/query` is answered instead of refused as a change. A form
  with an update still is (#2223).
- Rust: a write to a store from inside a `Store::transaction` of the same store, such as
  `engine.insert`, is an error (`StoreError::InTransaction`) instead of a wait that never ends
  (#2236).
- A REST write no longer reads the whole dataset again to describe its classes when it only
  changes values: a `PATCH` takes a few milliseconds, whatever else the dataset holds (#2245).
- `tts:labelPath` on the shape of a superclass names the records of its subclasses everywhere: in
  the Records grid, Search, the map's search and the REST and GraphQL labels too, not only on the
  details panel. Explore now follows `tts:labelPath` (#2253).
- `GET /repositories/{id}/size` counts the asserted statements, not the inferred ones of a kept
  entailment, and inside a transaction it reads `context` (#2263).
- The OGC collections and the map's style show a class that a write just added, and drop one whose
  last feature it removed, from the first request on; on a large dataset that request waits up to a
  second for them (#2280).
- After a commit that failed on the RDF4J API, the client's rollback succeeds, so the connection
  stays usable and the cause is shown. A `LOAD` in a transaction is refused when it is added
  (#2284).
- On the RDF4J API, a value given with `$name` (`setBinding`) also reaches a sub-select that does
  not select the variable, as on RDF4J and GraphDB. The query used to return other rows, without
  a message (#2285).
- A full-text search in the form of GraphDB's connectors returns each resource once, with its best
  score, also when several of its literals match; its limit and offset count resources (#2288).
- On the RDF4J API, `FROM onto:explicit` or `onto:implicit` together with other `FROM` graphs reads
  the statements of those graphs only, `FROM sesame:nil` reads the default graph, and GraphDB's
  special graphs that are not supported are refused by name (#2289).
- The RDF4J API's errors are RDF4J's plain text for a dataset called `api` or `ogc` too, so its
  client throws the right exception (#2290).
- Queries saved in a dataset from the Query page no longer show up as records: Search, Records,
  Explore, the map, OGC API Features and the REST and GraphQL APIs leave their classes out
  (#2295). The guide says [how to save queries](docs/guide/03-data.md#keep-queries-in-the-dataset).
- The Query page shows the whole text of the selects in MatGUI's dialogs, and **Dataset** and
  **Examples…** have the same type size (#2296).
- The RDF4J API has the Graph Store Protocol at `/repositories/{id}/rdf-graphs/service` and
  `/rdf-graphs/{name}`, as RDF4J's server and GraphDB do (#2286).
- `tt:geomBetweenKm` with a kilometre that is not a number (`NaN`) ended `tripletrail query` with an
  error. It gives no value now, and so does `tt:offsetGeom` with such a distance (#2260).
- An empty geometry was at distance 0 from everything, so `st:ST_DWithin` found it near any point.
  As in PostGIS, a distance to it now has no value and `st:ST_DWithin`, `ST_DWithinSphere` and
  `ST_DFullyWithin` are false; `geof:distance` has no value either. `st:ST_Length` of a polygon is 0
  (it was the perimeter), and `st:ST_Perimeter` counts the polygons in a collection (#2276).
- Deleting a record of two classes, in Records or over the APIs, no longer leaves a record without a
  name in the other class, or its geometry as a record of its own. When the record has values that
  the form does not show, they stay, and the dialog and the dry run (`stays`) say so (#2212).
- A link to records of several classes, such as a work order's equipment, no longer disappears from
  Records and Search when those records lead to a geometry. It is a column, a filter, a facet and a
  field of the form, its values show their names, and a value is found by name in any class (#2208).
- The Map page's **Overview** writes the span of a date as dates, not as "NaN – NaN", and that of a
  year without a separator for thousands (#2210).
- The Explore page shows labels in the language of the browser, as Search, Records and the map do (#2211).
- A property or class without a label whose IRI is percent-encoded, such as a spreadsheet column with
  a space, is shown with a readable name: *In dienst*, not *In%20dienst* (#2232).
- In the form of a record, **+ Add** puts the cursor in the new box, and removing a value keeps the
  focus in the list. The numbers beside the classes follow a create, an import and a delete (#2234).
- RDF/XML: an empty `rdf:parseType="Literal"` element is an empty literal; it stopped the whole
  file (#2251).
- A base address for files with relative IRIs: `--base` on `load`, `query`, `update`, `validate`,
  `infer`, `entail` and `diff`, `?base=` on Graph Store requests, and a field in **Add data** when
  a file needs it. Without one, the error says what is missing (#2254).
- RDF/XML: `xml:lang=""` switches the language off, where the file was refused (#2259).
- The Search page flags text that is no number at its box and keeps the results and the other
  filters as they are. It gave an error in place of all of them (#2268).
- The Search page's **Columns** list stays open while you tick, and a second tick made before the
  results are back no longer undoes the first (#2269).
- Numbers of more than 15 digits, such as long serial numbers, are shown and edited with all their
  digits on the Records and Search pages, and `/{ds}/search/results` gives them so in its JSON and
  CSV. They were rounded (#2270).
- The count on the selected class tab of the Search page has enough contrast in the dark theme, and
  the tables of the Workbench, Tasks, Backups and Server pages can be scrolled with the keyboard on
  a narrow screen (#2271).
- RDF/XML: a property with an `rdf:parseType` that is not a standard value is read as an XML
  literal, with a warning, instead of being left out without a word (#2272).
- `st:ST_VoronoiPolygons` gives one cell for every distinct point. It left cells out for some points
  on a raster, without a message, and gave no value for two points or points in a row.
  `st:ST_VoronoiLines` no longer gives a line without a length for the corners of a square. With a
  third argument the diagram fills at least the area it fills without one, as in PostGIS (#2206).
- `st:ST_HausdorffDistance` measures from each vertex to the nearest point of the other geometry, as
  PostGIS does. It measured to the nearest vertex only, so the same shape drawn with one more vertex
  was at a distance. It takes PostGIS's optional third argument, `densifyFrac` (#2213).
- `st:ST_Union(?g)` and `st:ST_Collect(?g)` with one argument are the aggregates in `SELECT` and
  `HAVING`, as in PostGIS and as `st:ST_MakeLine(?g)` was already. `ST_Union(?g)` gave a row without
  a value for every row. The names with `Agg` stay, and so do the functions of two geometries (#2242).
- The log says it when a query calls a `st:`, `geof:` or `tt:` function with a number of arguments it
  does not take, as it does for an unknown function. Such a call has no value (#2242).
- The map has 24 colours for its layers, no longer 12, so from the thirteenth class on a layer does not
  look like one of the first (#2255). The first twelve keep their colours.
- The temporal extent of an OGC API collection has an open beginning when a feature has an end and no
  start, as its end is open for one with a start and no end. The time sliders of the Map page then
  start at the earliest start or end that is known. `tts:time` marks on a shape without a geometry
  count for the extent and for JSON-FG's `time` too (#2257).
- Routing and path calls whose start and end vertices are both variables, as for an origin-destination
  matrix from the data, take time in step with the number of pairs. It grew with their square (#2205).
- Python: the `language` and the text of a term have the tag as `LANG()` and the exports give it
  (`en-GB`, `zh-Hant-TW`), not in lower case. Tags that differ only in case are still equal (#2258).
- Request bodies sent in chunks are read more strictly: the lines between the chunks have a limit, a body
  that is cut or not valid is refused with `400`, and the rest of a body that is not read is dropped.
- Heights (Z) are no longer lost when a geometry is read from or written to GeoJSON, GML or KML,
  or written by `ST_AsText` or `ST_AsEWKT`. The OGC API and the REST API give and take them too
  (#2281).
- `ST_Translate`, `ST_Scale`, `ST_Rotate`, `ST_Affine`, `ST_FlipCoordinates`, `ST_TransScale`,
  `ST_ShiftLongitude` and `ST_LineExtend` keep Z and M, as in PostGIS. `ST_Translate` and
  `ST_Scale` take a fourth argument for Z (#2281).
- An answer says so when a `FILTER` compared a date or time without a timezone with one that has a
  timezone, as `NOW()` has, less than 14 hours apart: that has no value, as in Jena, and the row was
  left out without a word. The warning is in the `TripleTrail-Warning` header, the server's log and
  on the Query page. The documentation says how to write such a filter (#2241).
- A GeoParquet export leaves a line of one point or a ring of fewer than four empty and warns with
  its row, instead of writing a file that GeoPandas and QGIS cannot open. It also warns when a
  geometry literal that cannot be read makes the column text (#2283).
- [docs/library.md](docs/library.md) now covers transactions, threads, stopping a query, errors,
  panics and backups for a Rust application that embeds the engine, with examples that CI builds and
  runs. It says that `panic = "abort"` is not supported (#2237).
- An update (or a query on the evaluator) that joins on a value computed with `BIND`, such as each
  stop of a trip with the next one by sequence number + 1, no longer reads every resource with
  that number for each row. With 3,000 trips of 20 stops the update did not finish in 50 s (#2231).
- A server without `--location` or `--workspace-dir` removes its temporary workspace folder when it
  stops, also when it still worked on something in the background (#2365).
- A query with an `OFFSET` that hits its timeout or its memory limit answers `503`, as without
  `OFFSET`, and an update with one fails. It gave no rows, or too few, and that answer was kept in the
  result cache. An error inside `EXISTS`, `NOT EXISTS` or `MINUS` (such as a limit, or a `SERVICE`
  that fails) now ends the query too.
- A GraphQL request whose brackets nest more than 200 levels deep answers `400` with a message
  that names the limit. A GML or KML literal whose elements nest more than 128 deep is not a
  geometry.
- Parsing an RDF body keeps to the request's limits: it stops at the timeout and when the client
  leaves, and the shapes sent to the SHACL service count against the query memory. Each format has a
  deepest nesting, which the [reference](docs/server.md#endpoints) gives; a
  body past it is answered 400.
- Every YAML file that TripleTrail reads (configuration, pipelines, tests, YARRRML mappings) has the
  limit that Facade-X had: its aliases may make at most 100,000 nodes, and a file past that is
  refused with a message that names the line. The length of texts counts too.
- The functions of `SERVICE <http://w3id.org/tripletrail/st>` stop at the query's timeout and when its
  client leaves, and what they make counts against the query memory (`--query-memory`, `queryMemory`,
  else 1 GiB). Past the limit the query answers 503. See
  [set-returning and window functions](docs/spatial.md#set-returning-and-window-functions).
- `ST_ClusterKMeans` is much faster with many clusters, and so is its `st:max_radius` where it needs
  many more than `st:k`. It may give another number of clusters than before there.
- The memory for parsing a query, an update or an RDF document sent to the server is limited by its
  size: names of more than 256 bytes that prefixes, base addresses and JSON-LD contexts write out
  in full may take 32 MiB and 16 times the size of the text; past that the answer is `400`. Files
  that you load yourself are read as before.
- The start and end values that `VALUES` or a sub-select gives to `SERVICE
  <http://w3id.org/tripletrail/pgr>` and `SERVICE <http://w3id.org/tripletrail/path>` are kept
  within the query's memory and timeout, and lists of them that have no variable in common are
  no longer combined first. What the path service finds counts against the query memory
  (`--query-memory`, `queryMemory`, else 1 GiB); past it the query answers 503.
- Long queries are read and planned faster, and reading and planning end at the query's timeout.
  What is inside a `LATERAL` counts toward the size a query may have.
- A `SERVICE` call to a remote endpoint, and the reading of a source from a URL, end with their
  query: at its timeout, or when its client leaves. `SERVICE SILENT` does not hide the query's own
  timeout.
- A `lift` step with an RML, R2RML or YARRRML mapping ends at the step's timeout, and when the
  client leaves, as the other steps do; so do the updates of its `then`, and a mapping's SQL. It
  also ends once it gives more triples than the dataset may hold, or when what it holds takes more
  than the memory a query may use.
- A client of HTTP/1.0 gets an answer of 64 MiB at most, and a 503 that names HTTP/1.1 for a larger
  one. An answer that the timeout stops is a 503 for such a client, where the connection closed
  without one. Behind nginx, set `proxy_http_version 1.1`.
- The limits on how deep a query nests and how large it is hold wherever a query is read: also in
  shapes, import mappings, the MCP tools, the explanation of an empty answer and the edge queries
  and constraints of routing.
- `geof:intersection` and `ST_Intersection` have what two geometries share where they only touch: the
  common border of two parcels is a line, and a corner they share a point, where the answer was
  empty. An intersection of polygons that overlap in one place and touch in another is now a
  collection of polygons and lines, as in PostGIS; `ST_CollectionExtract(…, 3)` keeps the polygons
  (#2345).
- The four set operations take a `GEOMETRYCOLLECTION` as an argument, which gave no value (#2349),
  and a part of a line that is there twice counts once.
- An intersection or a difference of a small polygon with a very large one is as exact as between
  polygons of one size, and a new corner is where two edges cross to the last digit, `1.6` where it
  was `1.5999999940395355` (#2360).
- The union of a group (`geof:aggUnion`, `st:ST_UnionAgg`, `st:ST_MemUnion`) also merges lines and
  points, as PostGIS does: a stretch that several lines share counts once, equal points are one,
  and the part of a line inside a polygon is left out. Lengths over the result were too large.
  `st:ST_UnaryUnion` and `st:ST_Node` are much faster for many lines, and `st:ST_UnaryUnion` no
  longer keeps a stretch of a line that runs along a merged polygon's edge (#2347).
- The aggregates `geof:aggUnion`, `geof:aggConvexHull`, `geof:aggConcaveHull`, `st:ST_UnionAgg`,
  `st:ST_MemUnion`, `st:ST_CollectAgg`, `st:ST_PolygonizeAgg` and `st:ST_ClusterIntersecting`
  keep the heights (Z) of their input (#2352).
- Geometries with vertices above each other, such as a mast, a shaft or a wall, keep every height in
  the 3-D functions: `st:ST_3DLength`, `ST_3DPerimeter`, `ST_3DDistance`, `ST_3DMaxDistance`,
  `ST_3DDWithin`, `ST_3DDFullyWithin`, `ST_3DIntersects`, `ST_3DClosestPoint`, `ST_3DShortestLine`,
  `ST_3DLongestLine`, `ST_3DLineInterpolatePoint` and `ST_LocateBetweenElevations` gave a wrong
  answer. A polygon is a face for them whatever its direction. The functions that rewrite or pick
  vertices, among them `st:ST_Force3D`, `ST_Reverse`, `ST_Simplify`, `ST_Segmentize`,
  `ST_SnapToGrid`, `ST_EndPoint` and `ST_MakeLine`, keep the heights too. `ST_3DLength` and
  `ST_3DPerimeter` of a collection measure its lines and its polygons (#2346).
- `st:ST_AsTWKB` without a precision keeps 5 decimals of a geometry in degrees, as PostGIS does. It
  rounded to whole degrees (#2350).
- `st:ST_RemoveRepeatedPoints` with a tolerance keeps the first and the last point of a line. It
  dropped a line shorter than the tolerance, and the last point next to the one before it (#2354).
- Measures across 180 degrees: `geof:metricArea` of a polygon that crosses the meridian was that of
  the rest of the earth, and `geof:distance` from a point to a polygon on the other side of it was
  too large. An edge between two longitudes more than 180 degrees apart now goes the short way
  round, as in PostGIS's `geography`. Relations, `bbox` and `area` filters still take a wide box as it
  is drawn (#2348).
- An update may declare prefixes and a base again after each `;`, as SPARQL and Fuseki allow. It was
  a syntax error (#2175).
- New function `fn:resolve-uri(relative, base)`: the address that a relative one stands for, seen from
  a base address, as a string (#2175).
- `st:ST_LargestEmptyCircle` finds the largest circle where a larger one would fit outside the hull:
  the search looked for it there and gave a smaller one (#2355).
- `st:ST_BuildArea` keeps a hole that touches the outer ring in a point. The hole was filled.
  `st:ST_Polygonize` writes such a hole as a ring of its own (#2356).
- `st:ST_SharedPaths` and `st:ST_WrapX` count a part of a line that runs back over itself once, as
  PostGIS does. `st:ST_Node` and `st:ST_UnaryUnion` already do since #2347 (#2358).
- The convex and concave hull of points on one line is that line, and of one point that point, as in
  PostGIS. They were polygons with a ring of two or three points, which other programs refuse. This
  covers `geof:convexHull`, `geof:concaveHull`, their `st:` functions and the aggregates.
  `st:ST_SimplifyVW` keeps four points in an outer ring, leaves out holes that have fewer left, and
  now also simplifies the members of a collection (#2353).
- `st:ST_IsSimple` and `geof:isSimple` are false for lines where one ends in the middle of another,
  and no longer false for polygons that share an edge. `st:ST_IsValid` is false for a polygon whose
  ring is flat. `st:ST_Relate` and `geof:relate` give no boundary to lines that close a ring together
  (#2357).
- `st:ST_Snap` of an empty geometry gives that geometry instead of an error (#2359).
- Functions that gave nothing for geometry types that PostGIS takes now have a value for them:
  `st:ST_Reverse`, `ST_StartPoint` and `ST_MaximumInscribedCircle` for every type,
  `ST_ClosestPoint` and `ST_FrechetDistance` between any two geometries, `ST_ClipByBox2D` for points
  and collections, `ST_FilterByM` without M, `ST_CollectionExtract` without a dimension,
  `ST_SwapOrdinates` with the names of two ordinates, `ST_Scale` by a point, about a point or with
  a third factor, and `ST_Translate` with a third distance. `ST_IsValid` is false for a point that is
  not a number. `ST_ChaikinSmoothing` also smooths the members of a collection and, as PostGIS
  does, adds no points next to the ends of a line. `ST_ShortestLine` of two lines that cross is
  the point where they do. `ST_LargestEmptyCircle` may lie inside a polygon, as in PostGIS (#2351).
- While a single sign-on provider is slow to answer, requests that don't need it no longer wait.
- A remote `SERVICE` gets the arithmetic of a query with its brackets. `(?a + 1) * 2` was sent as
  `?a + 1 * 2`, and the endpoint answered that (#2405).
- `/{ds}/why-empty` takes a query with a long chain of `||`, `&&` or `UNION`, as `/{ds}/query` does.
- A named network whose `tt:edgeQuery` cannot be read answers 400 and names the network. It
  answered 500.
- N3 whose lists, blank nodes or formulas nest more than 65,536 deep is refused, as Turtle is.
- The query memory (`--query-memory`) covers more of what a request keeps: the values of
  TripleTrail's own aggregates, the rows of a GeoParquet result, a `CONSTRUCT` as RDF/JSON, and
  the results of SPARQL constraints and the triples of rules in SHACL. Past it, the request
  answers 503. A `DELETE … INSERT … WHERE` of many rows takes less memory, and so do
  `st:ST_Extent`, `st:ST_3DExtent` and `geof:aggBoundingBox`.
- Geometry functions and their aggregates stop at the query's timeout, and hold no more than the
  query's memory limit (at most 1 GiB per call), also in spatial joins and in the
  map's filters by area. `tt:levenshtein`, `tt:jaroWinkler`, `tt:ngramSimilarity` and joins of
  `apf:strSplit` stop at the timeout too, and splitting a text into many parts is faster
  (enterprise #288, #307).
- Without `--max-upload`, a gzip or zip file sent to `/repositories/{id}/statements` may unpack to
  256 MiB, or to 100 times its size if that is more, and gets a 413 past that. Set `--max-upload`
  for files that unpack to more.
- A CSV file or a sheet with very many columns is read in a moment, where 100,000 columns took
  ten seconds and more. A header that names thousands of columns alike is refused with the reason.
- The Import page's endpoint refuses a file over the largest size it says it takes (256 MiB)
  also when `--max-body` is higher.
- The area in square metres of a thin polygon in longitude and latitude, such as the overlap of
  two neighbouring areas, could come out as the area of the whole Earth, and a thin hole could
  make an area negative. This holds for `geof:metricArea`, `geof:area` and the functions that use
  them (#2457).
- A write to a dataset that keeps its RDFS or OWL 2 RL entailment (`--rdfs`, `--owl-rl`) is
  refused when it leads to too many inferred triples: at most 10 million, plus 3 for each quad
  the dataset holds and 10 for each triple the write adds. It gets a `422`. The entailment of a
  write of up to 100,000 triples also keeps to `--timeout`, with a `503`. A refused write leaves
  the dataset as it was (enterprise #295).
- With a kept entailment, a load of up to 100,000 triples is entailed from its own triples where
  it can be, no longer from the whole dataset.
- Row rules (TripleTrail Enterprise) that take more than half an hour to compute in the background
  are stopped, with a line in the log that names their shapes, and tried again half an hour
  later. They used to keep the server's cores busy for as long as they took.
- A long check of SHACL shapes in a routing query (`tt:shapes`, `tt:shaclRules`), or a long run
  of SHACL rules, no longer makes writes to the dataset, and the reads after them, wait for it.
- `geof:asDGGS` and `st:ST_H3Cells` keep to the timeout and the memory of a query for many areas that
  overlap.
- **Python:** with the rdflib store, a `Dataset(default_union=True)` or `ConjunctiveGraph` gives a
  triple that is in several graphs once, as rdflib's own store does, so sums over `objects()` are
  right (#2427).
- The Import page reads a calculated cell of an Excel or ODS workbook as its value, not as the text of
  its formula, and names the columns whose values the file does not hold (#2413).
- The Import page uses the column chosen for the IRIs, and the namespace, at once: they were left out
  of what was added unless **Draft again** was pressed. A query that you edited is not replaced: the
  page asks (#2414).
- Whole numbers in an Excel or ODS workbook are `xsd:integer` on the Import page, and others
  `xsd:decimal`, as from a CSV file, so asset 10000001 no longer becomes `…/1.0000001E7`. In a query
  of your own, the Facade-X option `spreadsheet.typed-numbers=true` does this (#2415).
- **Download CSV** on the Records and Search pages has every value of a record. It left out those
  past the tenth, and under a filter on a property all but one, and importing the file again
  deleted them (#2419).
- **Import CSV…** leaves a record as it is where the file says what it has already, also for
  texts in several languages, and its review shows every value that a changed cell replaces
  (#2419).
- The Records grid says *+2 more* on a cell that does not show all values of a record, and does
  not edit it. Under a filter on a property with several values it shows them all (#2419).
- The union of some borders now ends, with the right area. An overlay whose outline does not close
  gives no value.
- `geof:boundingCircle`, `geof:aggBoundingCircle`, `st:ST_MinimumBoundingCircle` and
  `st:ST_MinimumBoundingRadius` are fast for detailed borders and stop with their query, and the
  circle is more exact in a coordinate system in metres.
- A spatial join with a measure of each pair in a `BIND` and a `FILTER` on it is planned as the same
  join in a sub-select, and gives no coordinate system warning for classes the query does not name.
- A `prefix*` pattern in the access configuration, or in the `datasets` of a key or user, counts for
  an alias by the dataset it points to, as the guide says. An alias with an entry of its own keeps
  that entry's policies, and its admins need the dataset too. To check when upgrading: a pattern
  meant for aliases only (`live-*` for aliases of `v1` and `v2`) no longer reaches the datasets
  behind them, so name such an alias exactly or cover the datasets; and a key or user in
  `tripletrail:admin` whose `datasets` names only an alias reads through it, but no longer writes
  or administers, so name the dataset as well.
- After an upgrade, a browser loads the new version's query editor, map and table libraries at once.
  It could keep those of the old version for up to 24 hours, and the Query page then showed the
  result of an update as raw HTML (#2430).
- **Map and Search:** a feature whose geometry is empty or cannot be read, or a line between ends of
  which one is, went missing from the filtered counts of `/{dataset}/tiles/facets` and from the list of
  a text search once the map was warm. It counts in `features`, as it did before the warm-up and
  without a filter, so that `features` and `unlocated` add up to the total of `/tiles/features`
  (#2536).
- **Records, Edit cells:** on a slow page, a double-click on the next cell right after a change
  could drop the change and leave the next cell closed. The change is kept now, and the next cell
  opens (#2506).
- `INSERT DATA`, and statements sent to the RDF4J API, give a blank node inside a triple term the
  same new label as in the statements around it. It kept the label that the request wrote, so the
  triple term spoke about another node (#2520).
- Binary RDF sent to the RDF4J API keeps to the limits that other formats have.
- The union of many areas that have one corner in common, with `st:ST_Union`, `st:ST_UnaryUnion` or
  `geof:aggUnion`, is valid and has every one of them.
- A spatial join of two classes inside `GRAPH <g> { … }` is planned as the same join outside it.
- A spatial join in a sub-select of the `pgr`, `path`, `st` and `window` services no longer loses
  its rows when the sub-select is a `UNION` of edges, or when the service is evaluated while the
  first results of the query are already read (#2524).
- A JSON-LD document with a `@set` or `@list` as the value of a term with
  `"@container": "@graph"` is read, instead of ending in an internal error (#2539).
- A JSON-LD term with the container `@type` reads objects that have an `@id`, and
  `["@type", "@set"]` is a container too. Both were refused (#2558).
- The searches and spanning trees from a root (`pgr_breadthFirstSearch`, `pgr_depthFirstSearch`,
  the `pgr_kruskal` and `pgr_prim` functions, `pgr_lengauerTarjanDominatorTree`) answer `400` for
  `tt:constraint`, `tt:shapes` and `tt:vehicle`, which they ignored without an error. So does any
  function for a parameter of another one, such as `tt:departure` on `tt:route` (#2477).
- The answer of a query ends at `--timeout`, also when all of its rows were found before and its
  client takes them slowly. Such answers, those of many `CONSTRUCT` queries among them, were sent
  until their end.
- Reasoning on a workspace, on request or as a pipeline's `reason` step, keeps to
  `--query-memory` and ends sooner after `--timeout`. When more would be inferred than there is
  memory for, the request answers `503` and the step fails, with the reason.
- A distance or relation between two geometries that a sub-select, an inner group or a `UNION` gives
  is tested on its rows, or in the join that it makes. Before, it was a second join of all
  geometries of the dataset.
- Opening a store on disk that Oxigraph or pyoxigraph made says what it is and how to move its
  data, and writes nothing into its folder. Before, it said "corrupt store file" and left a file
  there (#2428).
- A plain shape's `sh:node`, `sh:class` and `sh:nodeKind` hold in REST, GraphQL, Records and the
  other readers also once the data has values for the property. A nested object, such as an
  address, was left out of the answer from then on, and could not be written (#2411).
- "Features in view" on the Map page follows a write also when the last tile to come had not changed. It
  kept the old list until the map was moved (#2466).
- A page of the web UI whose address names a dataset that isn't there says so and opens no other
  one, so a file or an edit no longer goes into the wrong dataset from an old link (#2425).
- The map's Overview shows a property's values and span under that property's own filter too: it
  listed values that the filter leaves out. `/{ds}/tiles/facets` takes `filtered=true` for it
  (#2423).
- A colour or a filter picked on the map while the server brings its tiles up to date after a write
  is drawn at once: on a busy machine the features could stay grey until the map was moved (#2409).
- The generated shape of a class with more than 200 records lists every code of a code list in
  `sh:in`, not only those of the 200 records it samples, so validation no longer reports records
  with a rarer code. `GET /$/datasets/{name}/profile` says with `distinctValuesAll` whether a
  list is that of the whole class (#2421).
- A read replica that restarts, or a server that was killed, is ready soon also while writes go
  on without a pause: what is written while the spatial index is built is added to it. Before, no
  index was kept until the writes paused, and each spatial query built one for itself (#2434).
- An update request of many small operations, such as a `DELETE … INSERT … WHERE` for each of
  20,000 records, is carried out: the limit of 10,000 patterns and expressions now holds for each
  operation instead of all together. The message of a refusal says what to do instead. The
  operations also no longer slow down as their number grows: 4,000 take 0.2 s instead of 20 s
  (#2441).
- `ST_VoronoiPolygons` and `ST_VoronoiLines` have no answer for points so close together or so far
  apart that the distances between them can't be computed, instead of a wrong or failing one
  (#2454).
- The Records page names the graph that a new or an imported record goes to, on a dataset whose
  default graph is the union of its named graphs, and proposes the one that holds the class's
  records. Before, such a record went to the default graph without a word, where a colleague who
  may read only the class's graph did not see it, and someone who may write only that graph could
  not create one. `POST /{ds}/api/import` takes `graph`, `GET /{ds}/search/graphs?class=` lists the
  graphs, and the refusal now says "You may not write to the default graph" (#2417).
- The Import page's endpoint (`POST /{ds}/import`) reads a long CSV file faster and in much less
  memory. The reading ends at `--timeout` and when the client leaves, and keeps to
  `--query-memory`. Two files are read at once; another one gets a 503 with `Retry-After`.
- **REST API, Records:** deleting a record, or setting a key to `null`, also removes the triples of
  a nested blank node without a type or node shape (`ex:contact [ ex:phone … ]`), which stayed in the
  dataset with nothing linking to them. A nested node that something else links to stays, and
  `?dry=true` and the delete dialog say so (`stays.nested`) (#2412).
- A number at the end of its range no longer overflows (#2496): `st:ST_InteriorRingN` has no value
  for the smallest integer, and routing refuses a start time whose year or hour is too large to count
  with, where it computed with a wrong time.
- The relations of a geometry collection with members of different kinds, such as `st:ST_Contains`,
  `geof:sfWithin`, `st:ST_Overlaps` and `st:ST_Relate`, are right: the collection counts as the union
  of its members. `ST_Contains` could be true for a polygon that no member contained (#2391).
- `st:ST_Relate`, `st:ST_Contains`, `geof:sfCrosses` and the other relations are right for lines
  that cross a polygon or another line at a place that has no exact coordinates. A line that is
  part of a multi-line could count as not contained in it (#2400).
- A buffer with a negative distance of detailed areas that lie in each other, such as a collection of
  a region and its towns, no longer loses a strip along the inner borders (#2442).
- `sh:pattern` takes `\i` and `\c`, the characters of XML names, and `[a-z-[aeiou]]` leaves the
  vowels out; it kept them in (#2562).
- A range facet on the map gives the lowest and highest of its numbers as `min` and `max`, whatever
  stands beside them. A text such as `"unknown"` came out as the `min`, and the answer could change once
  the map's index was ready. `NaN` is no longer counted as a number
  ([#2582](https://github.com/Matdata-eu/tripletrail/issues/2582)).
- A `--location` that is itself a store of Oxigraph or pyoxigraph is refused with a message, by
  every command. Before, `serve` and `load` started an empty dataset in it.
- On a phone, the Search page of a dataset with vectors fits the window (#2620): Words · Meaning
  and its settings are on a line of their own under the search text.
- On a phone, the Access page fits the window (#2621): its tables scroll sideways by themselves,
  by touch and with the arrow keys, so Revoke and Edit access are within reach.
- Map tools (#2623): the chosen tool can be read with the pointer on it in the light theme, and
  the ruler button can be seen while its panel is open in the dark theme.
- With `--base-iri`, a resource whose IRI has a letter outside ASCII (`…/id/Liège`) can be opened at
  its own address, which clients send as `/id/Li%C3%A8ge` (#2626). It answered 404. See
  [Linked Data](docs/server.md#linked-data).
- Explore: what a click on a node opens is in view (#2627). When a new node settles outside the
  canvas, the view moves to the opened node and its new nodes; else it stays. See
  [the Explore page](docs/guide/10-maps-and-apis.md#the-explore-page).
- Explore: **Path from here** says when what was typed is not an IRI, or is an IRI that the data does
  not have, in place of "No path of at most 8 links" (#2628).
- Records and Search show what the other caller sees while an admin uses **View as** (#2629), as the
  map and Explore do. They showed the admin's own data under the banner. Meanwhile they offer no
  editing, adding or importing. See
  [Access control](docs/guide/12-access-control.md).
- The full-text index is built and updated beside the requests, so other requests are answered in
  the meantime and a build goes on for the next search. A search that can't wait for it answers
  503 with `Retry-After` and says that the index is still being built.
- A pattern of `REGEX`, `REPLACE` or `sh:pattern` may have 250,000 bytes, with `\i` and `\c`
  written out, and those of one shapes graph take 200 MB at most when compiled. Patterns that
  differ per row stop with the query's timeout.
- `pgr_contraction` needs less memory and time.
- A query with more than 30 `REGEX` and `REPLACE` counts all its compiled patterns against
  `--query-memory`, and compiles each once.
- Large fixed patterns of `REGEX` and `REPLACE` stop with the query's timeout too, and the limits of
  patterns that ignore case hold however the pattern asks for it.
- The limits of patterns also hold for `fn:matches`, for the `matches` conditions of the Search API,
  where a request with too many large ones gets a 422, for `tts:labelStrip` and for the option
  `archive.matches`. A pattern may hold about 3,000 classes such as `\W` or `\p{L}`.
- **Validation:** the report of a SHACL validation counts against `--query-memory`, and takes less memory. One that does not fit answers `503` and names the limit.
- The built-in services (`pgr`, `path`, `window`, `st`) of a query count in the query's one
  memory total (`--query-memory`, `queryMemory`, `query-memory=`), with the rows of their
  answers. If a query with several calls is refused now, raise the limit.
- `REGEX`, `REPLACE` and `sh:pattern` stop at the timeout within one match of a long text too. A
  `REPLACE` whose large pattern has very many groups is refused on a very long text, with an error that
  says how long the text may be.
- A caller with row rules or hidden properties gets map counts, feature lists, collections,
  queryables, styles and class lists of the data after a write, as queries do. Such a caller may wait
  for the first map after a write; for others nothing changes.
- The union and the symmetric difference of areas that touch in one point are valid: areas of their
  own instead of one ring that passes the point twice (#2435).
- The union of a set that holds two slightly different versions of an area, such as one with all
  decimals and one in millimetres, keeps a hole that touches the outline. It could be filled, which
  made the area too large.
- A leader that was replaced and comes back as a follower drops every write of its own that the new leader
  doesn't have. One that was still being written to disk at that moment could stay, so that the member
  held data that the others didn't. No client was told that such a write had succeeded.
- All expressions of a query keep to its timeout and memory limit.
- Spatial tests on areas take less memory for some shapes, and count it against `--query-memory`.
- The rows that a `lift` step reads from databases count against the query memory
  (`--query-memory`), those of all its triples maps together.

## 0.7.2 - 2026-12-26

Writes that could be lost, and requests that could hold up or stop the server. Updating is recommended for every server, and first of all for servers that others can query. Read the changes in behaviour below before you update. The store format is unchanged: 0.7.2 opens 0.7.1 datasets as they are.

### Changed

- **Change in behaviour:** on Linux, a query stops when its client closes the connection, on every
  service (SPARQL, explain, RDF4J, REST, GraphQL, search, MCP), as map and OGC API requests already
  did. An update stops too unless it has started to commit: it writes everything or nothing. A
  client that closes only its sending side while it waits counts as one that left: keep the
  connection open both ways until the answer is in.
- **Change in behaviour:** a key or user in `tripletrail:admin` that is limited to some `datasets`
  administers those datasets only, as their `admins` do. The Access page and everything else
  server-wide need an admin without that limit (enterprise#269). See
  [chapter 12](docs/guide/12-access-control.md#level-2-api-keys-and-groups) of the guide.
- **Change in behaviour:** what a routing function finds counts against the query memory. On a server
  without `--query-memory` a routing answer above 1 GiB, such as a very large cost matrix, is now
  refused with a 503 where 0.7.1 computed it. To allow larger answers, raise the limit: start the
  server with `--query-memory` (such as `4G`), or set the dataset's `queryMemory`. See
  [Routing](docs/routing.md#graph-analysis).
- **Change in behaviour:** `--keep-alive-timeout` (60 seconds by default) also ends a request whose
  client is stuck: a body that brings less than 240 bytes a second over that time is answered
  408, and a connection whose client takes nothing of its answer for that long is closed. Uploads
  and downloads that keep moving are not cut off. `0` bounds neither, as before.
- **Change in behaviour:** a request line and its headers may be 1 MiB together. A longer one is
  answered 431.
- **Change in behaviour:** long texts that a query computes count against `--query-memory`, and one
  computed value has a longest size: a quarter of that limit, at least 16 MiB and at most 256 MiB
  (256 MiB without a limit). A query that computes a longer one is answered 400 with an error that
  says so. See [operations](docs/server.md#operations).

### Fixed

- While long queries keep every worker (`--threads`) busy, health checks (`/$/ping`, `/$/ready`,
  `/$/role/{name}`), replicas reading their leader's log, and writes no longer wait behind them.
- A request whose client offers another protocol next to HTTP/1.1 is answered in HTTP/1.1, and
  its connection stays open for the next one.
- `COPY SILENT` and `MOVE SILENT` of a graph that does not exist leave their target as it is, as on
  Fuseki. They emptied it. Without `SILENT`, `COPY` and `ADD` of such a graph answer 400 and
  change nothing, as `MOVE` did.
- The RDF4J API binds the values a prepared update gives its variables (`$name=`), alone and in a
  transaction. They were ignored, so a `DELETE` with a bound subject ran for every subject.
- Every routing function stops at the query's timeout. See [Routing](docs/routing.md#graph-analysis).
- A SHACL validation keeps to the request's timeout and stops when its client goes away, for every
  request that validates: the SHACL service, `validate` and `infer`, the preview of a shapes edit,
  the check of a record that is written, and shapes that filter a route. See [Limits of a
  validation](docs/validation-and-reasoning.md#limits-of-a-validation) (enterprise #274).
- On a full disk a write is refused with `507` and a text that says so, and nothing of it is there
  after a restart. A write that failed half way could be completed by the next one, or come back
  when the server started again. The server no longer reports an internal error, stops cleanly, and
  a start that fails ends the process with the reason instead of leaving the dataset "still being
  opened". A bulk load that cannot be saved is undone, and a checkpoint that cannot be written
  leaves no files behind (tripletrail-enterprise#260).
- REST and OGC API: a record or feature read and sent back with `PUT` stays as it was. Its values
  that no read shows, such as a geometry or an address on a blank node without a shape, were
  deleted without a word. A `PUT` that would still delete such data, by changing an object with more
  below it than the record gives, is refused with a 422 that names the key. Values sent back as
  they were read also keep their form (`1.50`) and their graph (#2002).
- A GeoSPARQL function of two geometries in different coordinate systems does a bounded amount of work
  for every geometry. `st:ST_Segmentize` gives no value when it would add more than 10 million points
  (#1966).
- A request body that the server leaves unread is dropped in small pieces.
- The sub-selects of a routing call (`SERVICE <http://w3id.org/tripletrail/pgr>`) stop at the
  query's timeout and when its client leaves, and keep to the query's memory limit, as those of
  the other built-in services do.
- A relation triple such as `?b geo:sfWithin ?zone` now takes about as much memory and time as the
  same query with a `FILTER`, also when the zone has many vertices.
- A store on disk opens again after a lenient load (`lenient=True` in Python) of IRIs that are not
  valid, such as one with a space, and after an update that uses them. It ended with "corrupt store
  file", and the commits after it could not be reached. Stores in that state open now, except
  where an IRI holds a line break or `<`. An error about a damaged log names the line, and [the
  documentation](docs/server.md#upgrading-tripletrail) says how to correct it (#2225).
- Requests whose clients send their body or take their answer slowly no longer hold up others: a
  thread that waits for its client gets a stand-in.
- Request bodies sent in chunks are read more strictly: the lines between the chunks have a limit, a body
  that is cut or not valid is refused with `400`, and the rest of a body that is not read is dropped.

## 0.7.1 - 2026-12-24

Four fixes: distances that came back empty in some joins, faster filtered feature lists on the map, a rare crash during an online compaction, and a replica that said too early that it was caught up. The store format is unchanged: 0.7.1 opens 0.7.0 datasets as they are.

### Fixed

- A distance bound with `BIND` and tested in the `FILTER` of a join came back empty in every
  row when one side of the join was a sub-select and most of its resources had several matches.
  An `ORDER BY` or `MIN` of that distance was then wrong too, and a second test of it could leave
  out every row (#1690).
- The map's feature list (`/{ds}/tiles/features`) of a large area with a facet filter or a named
  graph no longer runs a query over the area's features once the map is warmed up: the filters are
  tested in the map's facet index, as its facets do (#1619). In 0.7.0 such a list could take
  several times longer than in 0.6.1, once that query passed its share of the query memory.
- An online compaction waits for a build of the spatial index and for the end of a write, as it
  does for queries. Before, a build in the background could panic when the compaction replaced
  the data under it (#1611).
- A read replica no longer says that it is caught up (`behindBytes` and `lagSeconds` 0) before its
  leader has told it how long the log is that it reads next: after a new base, a checkpoint of the
  leader, or a restart. `behindBytes` is null until then (#1610).

## 0.7.0 - 2026-12-23

Finer access for applications that share a server, and updates that say what they changed: keys that may only add data, never remove it; admins of a group of datasets by name pattern; `$name` request parameters that give values to a query's variables; and an update's answer that counts what it added and removed. Shapes held in the data are read in place, and a dataset can show only the classes with shapes. The admin UI and the tools app get API and GraphQL tabs, Records imports CSV in three steps with links by key and geometry, and spatial joins, value joins and filtered maps are much faster and lighter. Read the upgrade notes first.

### Upgrading from 0.6.x

Read this first.

- **Store format.** Unchanged: 0.7.0 opens 0.6.x datasets as they are, with no upgrade step.
- **Answers that change.** Check your pages, clients and shapes for these:
  - SHACL shapes and OWL or RDFS ontologies loaded as data are no longer records (#1499): their classes (`sh:NodeShape`, `owl:Class`, `rdfs:Class`…) leave the map, the OGC API collections, the REST API, the GraphQL schema, the Records page and the AI assistant. Search, the describe pages and SPARQL still show them.
  - An update's answer carries `TripleTrail-Added` and `TripleTrail-Removed` headers, and a JSON body `{"added": n, "removed": m}` when the request asks for `Accept: application/json` (#1521).
  - A `$name` request parameter on `/{ds}/sparql`, `/{ds}/query` or `/{ds}/update` now binds the variable `?name`; one the query has no variable for, or a value that does not parse as an N-Triples term, is a 400 (#1522). The RDF4J API keeps ignoring unused bindings, as RDF4J does.
  - The admin UI's REST API docs page and the GraphQL playground are replaced by the **API** and **GraphQL** tabs (#1489, #1493); a browser opening `/{ds}/graphql` is sent to the tab.
  - Map and OGC API requests take turns, at most one query per core at once in the whole server (#1544).
  - The store checks each commit against the caller's graph grants (#1520, #1538): a write that reaches a graph the caller may not write, or removes where it may only add, is refused whole with 403 and nothing written, also where a route's own check let it through. Writers of the whole dataset are not checked.
  - With `--location`, datasets and aliases made through the admin API now come back after a restart, kept in `<location>/.datasets.json` (#1570). A start flag still wins for a dataset it names, and `--alias` no longer undoes the last swap.
- **Enterprise: a new audit log needs a licence that covers `audit`** (enterprise#228). Before
  upgrading a server that starts a fresh `--audit-log` file (a new install, or a log rotated by
  hand), check that its licence lists `audit` (`tripletrail license inspect`): without one it no
  longer starts. A log that is already running goes on as before, with a warning while the
  licence does not cover it. See [TripleTrail Enterprise](docs/enterprise.md#audit-log).

### What you can do now

- **Let an application add data but never remove it**: `sg:appendAllGraphs` and `sg:appendGraph`, "add only" and "read, add only" on the Access page (#1520). See [Keys that may only add](docs/guide/12-access-control.md#keys-that-may-only-add).
- **Give an application the admin of its own datasets** on a shared server, by name pattern (`net*`), so it can build a fresh dataset, swap its alias and drop the old one (#1535). See [Admins of a group of datasets](docs/guide/12-access-control.md#admins-of-a-group-of-datasets).
- **Pass values without writing them into the query** with `$name` request parameters (#1522). See [The same from the command line](docs/guide/02-first-steps.md#the-same-from-the-command-line).
- **Know whether an update changed anything**: the added and removed counts, also from the Python and JavaScript clients (#1521). See [Know whether an update changed anything](docs/guide/03-data.md#know-whether-an-update-changed-anything).
- **Use the shapes that come with the data** where they are, and show only the classes with shapes (#1481, #1482). See [Shapes that come with the data](docs/guide/10-maps-and-apis.md#shapes-that-come-with-the-data).
- **Try the REST API and GraphQL in the UI**: the API and GraphQL tabs (#1489, #1493). See [The API page](docs/guide/10-maps-and-apis.md#the-api-page) and [The GraphQL page](docs/guide/10-maps-and-apis.md#the-graphql-page).
- **Import a CSV in Records** in three steps, linking records by a key such as a code and making geometry from Lat/Lon, X/Y with an EPSG code, or WKT (#1494-#1496), and **add a column** to a class from the grid (#1487).

### Added

- A dataset can show only the classes that have a shape: `generatedShapes=false` on
  `POST /$/datasets`, or later with `POST /$/datasets/{name}/generated-shapes`, hides the
  classes that no node shape of its pack or own set targets from the map, Search, Records, the
  OGC API, REST, GraphQL and the AI. SPARQL and the data are unchanged, and a store backup carries
  the setting. A plain SHACL shape with its own IRI now counts as declaring its class where a
  set hides the generated shapes with `tts:hidesGenerated` (#1481).
- The New dataset dialog's More options and a line at the top of the Shapes page choose
  whether a dataset shows every class in the data or only the classes with shapes. When it
  shows only those, Map, Search and Records explain an empty list and link to the Shapes page,
  and the MCP `list_shapes` tool says that the other classes are still in the data (#1481).
- **Shapes in the data are read in place** (#1482): SHACL node shapes in any graph of a dataset
  (a model delivered with its shapes) are a layer of their own, between a pack and the own set,
  with no import step. An update that changes one changes what the readers read at once, a
  caller reads only the shapes of graphs they may read, and with only the classes with shapes
  shown a dataset can run on its data's shapes alone. See
  [shapes in the data](docs/server.md#shapes-in-the-data).
- **The Shapes page lists the shapes in the data** (#1482): under **From the data**, each with
  the graphs that hold it and a note that it is changed by writing the data; the outline gives
  `layer: "data"` and `graphs`. See [shapes in the data](docs/server.md#shapes-in-the-data).
- The Records page adds a column from its **⋯** menu (#1487): **Add a column…** adds a property
  shape (name, property IRI made from the name, its values, one value per record) to the class's
  node shape through the Shapes page's own edit (`…/shapes/edit`), so the Shapes page and its
  History show the same change. `/{ds}/search/classes` names each class's node shape (`shape`).
- An **API** tab in the admin UI (`/$/ui/api/{ds}`) and the tools app (`/~/{ds}/api`) shows the
  dataset's REST API in Swagger UI, with the other tools' dataset picker (#1489). **Try it out**
  sends the page's own credentials (the admin token and **View as**, or the tools app's key and
  shapes profile), and Swagger UI follows the dark theme. It replaces the stand-alone docs page
  at the same admin address; `/{ds}/api/v1` names it as `docs`, the tools app's page when the
  server has no admin UI. `--tools-config` takes `api` in a dataset's `tools`.
- A **GraphQL** tab in the admin UI (`/$/ui/graphql/{ds}`) and the tools app (`/~/{ds}/graphql`)
  replaces the stand-alone GraphQL playground (#1493). Its editor (CodeMirror with cm6-graphql,
  MIT) completes fields, arguments and types from the dataset's schema (Ctrl+Space), marks what
  the schema lacks before you run, and Ctrl+click opens a field in the schema pane. **Examples**
  are written from the schema and the dataset's first record, so each runs as it is, and
  **Prettify** lays a query out. A browser opening `/{ds}/graphql` is sent to the page (the tools
  app's when the server has no admin UI), and `--tools-config` takes `graphql` in a dataset's
  `tools`.
- `/{ds}/search/results` takes `ids` in its model: only those resources (at most 1,000). It and
  `search/sparql` also take their parameters as a form in a `POST`, for models too long for an
  address (#1494).
- A CSV import's link column can name its records by a key of theirs, such as a station's code or
  label (`{"key": "from", "match": "code"}` in `/{ds}/api/import`, and "matched by the Station's
  code" in Records' Import CSV…). A value no record has, or several have, rejects its row with a
  plain reason; `/{ds}/search/classes` lists each link key's `match` keys (#1495).
- The CSV import makes the records' geometry from a latitude and a longitude, from X and Y in a
  coordinate system given by its EPSG code (such as Belgian Lambert 72), or from WKT: `geometry`
  in `POST /{ds}/api/import`, and a Geometry section in the Records import's Columns step, with
  each row's point in the review (#1496).
- Add-only access: the policy terms `sg:appendAllGraphs` and `sg:appendGraph` let a caller add
  triples to the dataset or a graph but never remove or replace any. SPARQL updates that may
  delete (`DELETE`, `CLEAR`, `DROP`, `COPY`, `MOVE`), Graph Store `PUT`/`DELETE` and REST
  writes that remove or replace a value are refused as a whole. Adding grants no reading, so
  give `sg:readAllGraphs` or `sg:readGraph` as well to a caller that must read. The Access
  page offers "add only" and "read, add only" per graph (#1520).
- An update says what it changed: the `TripleTrail-Added` and `TripleTrail-Removed` headers, and
  `{"added": n, "removed": m}` with `Accept: application/json`. The counts are net, over the whole
  request, so a guarded write can tell whether its guard held. Callers who can't read the whole
  dataset aren't told. In Python, `Engine.update` and `RemoteDataset.update` return the counts.
- `$name` request parameters on `/{ds}/sparql`, `/{ds}/query` and `/{ds}/update` give values
  to a query's or an update's variables, each one N-Triples term (an IRI or a literal), as on
  RDF4J and GraphDB: a client passes a user's text without writing it into the query. An
  unused variable, a blank node, a repeated variable or a term that does not parse is a 400
  naming the parameter. `substitutions` (also in the Python `RemoteDataset.query`/`update`,
  `Engine.update` and the rdflib store's update `initBindings`) may now bind any variable of the
  query, not only the selected ones.
- The auth configuration's `datasets` takes name patterns such as `net*`, which cover every
  dataset and alias whose name starts with the rest; an exact entry wins, then the longest
  pattern. Keys and users may be limited to patterns too. A dataset's admins may now also
  create datasets of names they administer, swap their aliases (the alias and its new target
  both theirs) and upgrade or change entailment, and `/$/tasks` and `/$/backups-list` show
  them their own. So one application on a shared server can build into a fresh dataset, swap
  its alias and drop the old one, and nothing of anyone else's (#1535).
- The JavaScript client's `update()` resolves to what the update changed, `{added, removed}`, or to
  `null` when the server doesn't say.
- A swap with `release=true` takes `delete-files=true` to remove the old target's directory once it
  is idle, by the rules of `DELETE /$/datasets/{name}?delete-files=true`, so that each release does
  not leave one behind (#1571). Without `release=true`, `delete-files=true` on a swap is a `400`.

### Changed

- TripleTrail now builds on Oxigraph 0.5.14, with its SPARQL parser, optimizer, evaluator, results
  formats and RDF/XML and Turtle parsers on their latest releases (spargebra 0.4.9, sparopt 0.3.10,
  spareval 0.2.10, sparesults 0.3.6, oxrdfxml 0.2.6, oxttl 0.2.6). TripleTrail's own changes to
  them are kept (#1444).
- What the REST API, GraphQL and the Search page keep of a dataset (its collections per reader,
  the GraphQL schemas and the class counts), and the shapes history read so far, now belong to
  the dataset (#1445): deleting or replacing it frees them, `/$/stats` and `/$/metrics` show
  them as `readerCaches`, and a dataset over its memory quota drops them after the map's caches
  and before its indexes. Queries on the shapes history no longer wait on each other.
- The **New dataset** dialog asks first what you want to do (start empty, restore a backup, open a
  directory on the server, add an alias), then shows only the fields it needs, a sentence that
  says what will happen and a button named after it. Options the server cannot offer are greyed
  out with the reason (#1480).
- The Records grid's **+ Filter** offers every property of the class, the name, the geometry
  and nested objects included, not only the grid's columns, with the operators of its kind:
  text takes *is* and *starts with* besides *contains*, dates *before* and *after* besides
  *on*, and every property *has a value* and *has no value* (#1486).
- Records' **Import CSV…** works in three steps: File (what was read and the first rows, an empty
  CSV for the class to download), Columns (sample values, each key's type, unit and whether it is
  required, how a column was matched) and Review, which checks every row by itself and shows it as
  it will be written, with plain reasons for a cell that cannot be written. Rows that need a fix
  no longer mark the others as rejected and can be skipped and downloaded; **Show them in the
  grid** keeps the grid to the imported records (#1494).
- SHACL shapes and OWL or RDFS ontologies loaded as data are no longer records (#1499). SHACL's
  own classes (`sh:NodeShape`, `sh:PropertyShape`…) get no generated shape, and the classes of
  OWL, RDF and RDFS (`owl:Class`, `owl:ObjectProperty`, `owl:NamedIndividual`, `rdfs:Class`,
  `rdf:Property`…) are shown by Search and the describe pages only. **API change:** they leave
  the map, the OGC API collections, the REST API's datasets, the GraphQL schema, the Records
  page and the AI assistant's classes. Their triples stay data for SPARQL.
- The store checks each commit of a request against the caller's graph grants
  (`sg:writeGraph`, `sg:appendAllGraphs`, `sg:appendGraph`), after the route's own check: a
  write past them is refused whole with 403 and nothing written. Writers of the whole dataset
  are not checked (#1520).
- **Enterprise: the audit log's start lines name the licence** (enterprise#228): each `start`
  line has `licence` (`id`, `kid`, `customer`, `expires`, `standing`, never the licence itself,
  or `null`), and `GET /$/license` has `auditLog` (`running`, `licensed`) while a log runs. See
  [TripleTrail Enterprise](docs/enterprise.md#audit-log).

### Performance

- The dataset profile is made once per data version and options, also when several requests ask
  for it at once (#1468): after a start, the first class list in Search or Explore waits for the
  map warm-up's profile instead of making a second one beside it. On a store of eight countries'
  RINF data the first class list takes 29 s (was 33 s); the profile alone takes 26 s.
- A spatial join after another join, or a cycle of spatial relations, uses the index (#1478):
  each relation of a FILTER, or of relation triples (`?a geo:sfIntersects ?b . ?b
  geo:sfIntersects ?c`), gets its own block, probed with the geometries an earlier block binds,
  and the relation closing a cycle is joined on both its variables. On 5,000 squares, a chain of
  two `sfIntersects` takes 0.45 s and the triangle 0.7 s (both timed out at 30 s), and the chain
  from 10 seed features 10 ms (was 2.6 s).
- `FILTER(?a = ?b)` between parts of a pattern that share no variable is a join on the
  values, not a cross product, for literals too (strings, numbers of any type, dates in any
  time zone), after a `BIND`, between sub-selects, and for an `||` of such equalities: a
  join of 300,000 rows with 20,000 that timed out at 20 s takes about 70 ms, and its `||` form
  0.23 s (#1479). `#pragma tt.equality-rewrite off` evaluates the filter as written.
- Relation triples (`?a geo:sfIntersects ?b`) are planned with the `VALUES` and other triples of
  their group, as the FILTER form is: from 10 seed features on 5,000 squares, a single relation
  takes 10 ms (was 1.2 s) and a chain of two 22 ms (was 5.9 s).
- Shapes held in the data are read once after a write, however many requests ask for them at the same
  time. Before, each request read them itself. With 2,000 shapes, eight requests at once now take 19%
  less time.
- `DROP` and `CLEAR`, and the drop in a `MOVE` or `COPY`, work on term ids instead of decoding
  every quad of the graph, and a commit of more than about a million changes builds its
  indexes one after another. A `MOVE` of a 3-million-quad graph took 11 s and 0.9 GB more than
  the idle store, down from 71 s and 2.6 GB. Building the indexes one at a time makes the
  apply step of such a commit slower (1.4 s to 3.1 s for a `COPY` of 3 million quads) (#1534).
- A commit of more than about a million changes builds its indexes from one copy of the
  changes, permuted and sorted in place for each index in turn. A `MOVE` of an 11-million-quad
  graph peaked at 3.5 GB rather than 4.1 GB (#1534).
- A spatial test against a large constant box under `--query-memory` keeps the index: when
  its candidates' literals would pass the query's memory, they join as a table of their term
  ids (8 bytes each) instead of being left to the `FILTER`. On a European rail network at
  `64M`, a filtered map query takes 1.9 s instead of 5 s, and 8 concurrent ones add 185 MB
  (#1556). `/explain` counts these as `id_blocks`.
- Describe pages no longer wait for the whole dataset profile to be made again after every
  write: they answer with the profile kept from before the write, and one new profile is
  made in the background once the dataset has had no write for 2 seconds. On a large dataset
  written to every few seconds, pages had taken 10 to 16 seconds each (#1539).
  `GET /$/datasets/{name}/profile` still answers the profile of the current data.
- Opening a store replays its write-ahead log from the file in batches of 262,144 changes, rather
  than holding the whole log in memory as decoded quads (#1562). A store with a 550 MB log of 10M
  changes now opens under a 500 MB memory limit, where it needed more than 1.5 GB before; the open
  takes about 55 s rather than 42 s. A read-write open also folds a log larger than 256 MB, which a
  crash or a kill can leave, into a new checkpoint, so the next open does not replay it again.

### Fixed

- A misspelt routing function answers `unknown function pgr:pgr_dijkstr; did you mean
  pgr:pgr_dijkstra?` instead of `unsupported function`, as a misspelt parameter does, and a
  pgRouting function TripleTrail does not run is named as one (#1440).
- A literal in SPARQL XML results keeps the whitespace at its ends (#1455): a `SERVICE` answer,
  or an XML results file read by a client, with `<literal> a </literal>` now gives `" a "`
  rather than `"a"`, so joins and `FILTER`s on it see the value the endpoint sent.
- A `FILTER(?a = ?b)` next to a spatial join, on values the join's table holds (`?a` and `?b`
  both read with the joined features), compared terms instead of values: `1` and `1.0` did
  not meet (#1479).
- Web UI: buttons line up across the pages. In Records, Edit, Map, Open in ▾, ⋯ and + Filter
  have their text centred, the items of the Open in and ⋯ menus are all full width with their
  text on the left, and the filter form's fields are as tall as Add filter. In the Workbench, ←
  is as tall as the bar beside it, and small selects match small buttons (#1484).
- GraphQL reads a `null` argument, written so or from a variable the request leaves out, as no
  argument, and a `null` key in `filter` as no filter (#1498). These failed with "not a string":
  the first page of a Relay-style query with `$after` (`stations(after: $after)` with no `after`
  variable) answers its records now.
- Records: a reference opened with Ctrl+click (or from Linked from) shows and edits as a record of
  its own class (#1500), not of the grid's: Edit saves it to its class, no request fails while
  it opens, and the address names its class with `of=`, so it opens the same record again.
- New dataset: on a server with no backup directory, *Restore a backup* is greyed out with how to
  start the server to make backups (`--location` or `--backup-dir`), not a link to Tasks &
  backups, and the dialog no longer asks `/$/backups-list`, which answered 400 (#1501). With no
  name typed yet, its sentence reads "Creates an empty, read-write dataset, …".
- Explore's **Open page** in the tools app opens the node in the app's **Describe** tool, in the
  same tab, so Back returns to Explore (#1502); it opened the server's bare describe page in a new
  tab. The admin UI still opens the describe page in a new tab.
- Records: **+ Filter**'s list and its chips name each property as the grid heads it (#1503): the
  name as the name column (the class's name), the geometry as *Geometry*, a column by its title.
  A value that does not fit is refused with what fits, such as *maxSpeed takes a number, such as
  120.*
- `/$/stats` no longer shows a finished compaction (`compactions.runs`) next to the dead-term
  count from before it: the fresh count is stored before the run is counted, and read after it.
- Records: a record that finishes loading in the drawer after you have moved on (clicked or typed in the
  grid) no longer takes the focus away from where you put it.
- A blank node in the same basic graph pattern as a relation triple (`?a a [] . ?a
  geo:sfIntersects ?b`) no longer merges the rows that differ in it alone: the query gives one
  row per match, as SPARQL asks.
- A map filtered by facet values (a country, an infrastructure manager) and panned no longer
  takes the server's memory: those filters, with a box, are tested in the facet index instead
  of a query per facet that tested the box on every feature again, and the queries of map and
  OGC API requests take turns, at most one per core at once in the whole server. On RINF,
  five such requests at once went from over 11 GB (killed) to about 110 MB, and one from a
  60 s timeout to 0.4 s (#1544).
- A spatial test against a large constant box (a map filtered by country, say) no longer holds
  several times `--query-memory` outside the limit: when the index's candidates, put in the
  query as a `VALUES` block of their literals, would pass the query's memory, the test is left
  to the `FILTER` instead, with the same answer. `/explain` counts these as
  `values_over_memory`. Eight concurrent such queries at `64M` took 1.8 GB above idle memory
  before and 260 MB now (#1551).
- A dataset written right after it opened, while the files of a checkpoint larger than 1 GiB
  were still being checked, kept its write-ahead log however large it grew, and a server
  stopped then left it too: every later open replayed the whole log, which for one write of
  11 million changes took 2.5 minutes and 10 GB of memory. The log is now folded into a
  checkpoint as soon as the check ends, and a store that closes or a server that stops waits
  for the check and folds it (#1560).
- Datasets and aliases made through the admin API came back after a restart only if a start
  flag named them, so a swap-based release answered 404 on its alias after one. A server with
  `--location` now keeps them in `<location>/.datasets.json`, with each dataset's mode,
  union default graph and kept entailment, and serves them again at start. A start flag wins for
  a dataset it names, and `--alias` no longer undoes the last swap. `POST /$/datasets` answers
  `"kept": false` for a dataset that can't be kept (#1570).
- An update with `FILTER(?a = ?b)` that had to wait for another write could miss matches, and so
  add or remove too few triples: when that write gave the first numbers or other literals to a
  property that had only IRIs until then. The filter is now judged on the data the update runs
  on, not on what the store held before it waited (#1591).
- An update that waits for another write to finish no longer keeps an old copy of the recent
  changes in memory for every commit meanwhile, so many large updates at once take less memory
  (#1591).
- After a restart, a dataset or alias created through the admin API under the name of a dataset
  that was still being opened took its place: writes went to the new one, and
  `.datasets.json` forgot the one on disk, whose files stayed as they were. Such a request, a
  swap to that name and its removal now answer `503` with `Retry-After` until the dataset is
  open (#1580).
- A read replica whose copy of a new base failed after the leader bulk loaded data asks for the
  base again. It went on reading the log after the load, and so served the dataset without the
  loaded data, with no error (#1594).

## 0.6.1 - 2026-12-22

Five fixes for the tools app, the admin UI, the RDF4J API and the class list. The store format is unchanged: 0.6.1 opens 0.6.0 datasets as they are.

### Fixed

- The Documentation button in the top bar opens the guide at the section on the page you are on (the Map page opens "The Map page", the Shapes page "The Shapes page"), in the admin UI and the tools app. In the tools app it opened `guide/`, a page the documentation site does not have (#1464).
- Behind a reverse proxy under a path (`--base-path`), the tools app's maps start again: the Map tool, Search's map and Explore's map loaded MapLibre with the base path twice (`/tt/tt/~/assets/…`) and failed (#1462).
- The RDF4J API refuses statement writes, updates and transactions from a caller that may write
  only some graphs (`sg:writeGraph`), as the access documentation says; it answers that caller's
  reads as before.
- The admin UI's Query page adds its sign-in and "view as" headers only to requests to this server.
- The class list of the Explore, Search and Records pages (`/{ds}/search/classes`) no longer makes the dataset's shapes and map collections again inside the request after a write (#1466): they are made in the background, at most four at a time per dataset, and a request waits at most a second for them before it answers the list from before the write. On RINF of eight countries the first list after a write took 19-32 s and now takes 1.1-1.4 s.

## 0.6.0 - 2026-12-21

The tools app: search, the map, Explore, describe pages and queries for the people who read the data, at `/~/` beside the admin UI, without the admin pages. It is configured per server and per dataset (title, logo, links, which tools, a shapes profile, an app of its own), signs in with an API key or single sign-on (Enterprise), is checked against WCAG 2.1 AA, can be shown in a frame on another site, and can be served as static files from a web server of your own. Shapes now keep a history of who changed what, the path search and Explore find the nearest nodes that meet a condition, and Explore turns what it shows into a query. Read the upgrade notes first.

### Upgrading from 0.5.x

Read this first.

- **Store format.** Unchanged: 0.6.0 opens 0.5.x datasets as they are, with no upgrade step.
- **The tools app is on by default.** `serve` serves it at `/~/` beside the admin UI (`--ui admin,tools`, #46). `--ui admin` keeps the admin UI alone, as in 0.5.x; `--ui tools` serves only the tools app, and `/` then opens it. With the tools app on and `--base-iri`, a browser that opens a resource's IRI gets the tools app's describe page (#43); `?format=html`, the `.html` document and `--see-other` answer as before.
- **Answers that change.** Check your pages, clients and shapes for these:
  - The form renderer moved from `/$/ui/forms.js` (now 404) to the ES module `/$/ui/core/forms.js` (#41). Pages of your own that load it import the module instead; the admin pages' `window.TripleTrailForms` stays.
  - A class whose node shape only puts it in a profile (`tts:inProfile` and no other `tts:` annotation) keeps its generated shape and the ids that come with it (#1419): `Station` in the REST API, Search and the map, where 0.5.x gave it `station`. Clients that used the lower-case id use the other.
  - Links on describe pages to a resource without a label show the end of its IRI (`S01`) instead of the whole IRI, which stays the link's title (#1420).
- **Shapes history.** From 0.6.0 every write of a dataset's shapes is recorded in the shapes folder's `history/` (#1347). Back it up with the shapes.

### What you can do now

- **Give readers the tools without the admin pages**: the tools app at `/~/` (#1334, #1335) with search, the map, Explore, describe pages and queries, a start page that finds a resource by name, and sign-in with an API key (#44) or single sign-on (Enterprise). See [the tools app](docs/guide/10-maps-and-apis.md#the-tools-app-the-tools-without-the-admin-pages).
- **Make it your own**: `--tools-config` sets the title, logo, colours, links, datasets and tools (#45), a dataset can have an app of its own (#1376) and the app can read with a shapes profile (#1401, #1367). See [Configuring the tools app](docs/guide/10-maps-and-apis.md#configuring-the-tools-app).
- **Show a tool on another site** with `--frame-ancestors` and `?embed=1` (#47), or serve the tools from a web server of your own with `tripletrail tools-bundle` (#47). See [A tool on another site](docs/guide/10-maps-and-apis.md#a-tool-on-another-site) and [The tools on a web server of your own](docs/guide/10-maps-and-apis.md#the-tools-on-a-web-server-of-your-own).
- **See what changed in the shapes**: who saved what and when, with old and new values, on the Shapes page and through `GET /$/datasets/{name}/shapes/history` (#1347-#1349). See [See what changed in the shapes](docs/guide/10-maps-and-apis.md#see-what-changed-in-the-shapes).
- **Find the nearest**: `path:nearest k` in the path search (#1345) and **Find nearest…** on the Explore page (#1346). See [Hops over any links](docs/guide/05-routing.md#hops-over-any-links).
- **Turn a view into a query** with Explore's **To query** (#1110), and search by meaning in the tools app (#1354). See [the Explore page](docs/guide/10-maps-and-apis.md#the-explore-page).

### Added

- With the tools app (`--ui tools` or `admin,tools`) and `--base-iri`, a browser that opens a
  resource's IRI gets the tools app's describe page of it at that address (200), and a
  resource followed in it opens at its own IRI. `?format=html`, the `.html` document and
  `--see-other` answer as before (#43).
- The tools app at `/~/` signs in with an API key (#44). It reads anonymously where the server
  allows it; **Sign in**, or a request refused for want of credentials, asks for a key, which
  is kept in the browser tab only and sent only to this server. Without credentials, the app's
  page and files load (they hold no data), so a browser can sign in on a server that reads
  nothing anonymously.
- `--tools-config FILE` configures the tools app at `/~/`: its title, logo, accent colour,
  footer and links, which datasets it lists with which tools, the one it opens on, and its
  map's base maps. `/~/config.json` gives them, with each dataset's `tools`, the `site` and an
  `api` version (#45).
- `tripletrail tools-bundle DIR --endpoint URL` writes the tools app as static files for a web
  server of your own, and each release attaches them as `tripletrail-tools-<version>.tar.gz`.
  The files read from the server that `config.json` names, and say so when that server speaks
  another version of the tools API (`api` in `/~/config.json`) or does not answer (#47).
- `serve --frame-ancestors ORIGIN,…` (`TRIPLETRAIL_FRAME_ANCESTORS`) lets other sites show the
  tools app and the describe pages in a frame, and `?embed=1` shows a tool without the app's
  header and footer, anonymously, staying embedded as it moves between tools (#47).
- The Explore page has a **To query** button (#1110). It opens the links shown as a query
  pattern in a new tab of the Query page: each node is a variable named after its label, unless
  its panel keeps its IRI, and the panel can also add the node's classes.
- The tools app at `/~/` (#1334): search, the map, Explore, describe pages and queries for the
  people who read the data, without the admin pages, with a start page that finds a resource by
  name. `serve --ui admin|tools|admin,tools|none` chooses the web UIs (`admin,tools` by default, #46);
  `--no-ui` is `--ui none`. With the tools only, `/` opens the tools app and the admin UI
  answers 404.
- The tools app asks for nothing under `/$/` (#1335). Its files are at
  `/~/assets/{version}-{digest}/`, kept for a year (`immutable`), and its page has an `ETag`. Its
  datasets come from `/~/config.json`. Its pages, files and config answer without credentials,
  and every page sends a full `Content-Security-Policy` (`default-src 'self'`, with the base
  maps' hosts), `nosniff` and `Referrer-Policy: same-origin`. With the tools app on, the
  describe pages load their scripts from there too.
- The path search takes `path:nearest k` (#1345). It finds the `k` nearest ends of each source
  that meet a condition, given as the target's sub-select (a class, a predicate the end has or
  any pattern; a full-text match in a sub-select before the `SERVICE`), and stops the search
  once it has them.
- The Explore page's *Find nearest…* (#1346) finds the nodes nearest to the selected one that
  meet a condition (a class, a link they have, words or a SPARQL pattern) and draws them with
  their paths. It runs the path search's `path:nearest`; the link keeps the search, and *Open as
  SPARQL* shows the query.
- Every write of a dataset's shapes is recorded as a PROV-O activity: who made it, when, its
  note, the version it made from which, and each shape and field that changed, with old and new
  values. The records are kept in the shapes folder's `history/` and `…/shapes/sparql` reads
  them as the graph `urn:tripletrail:shapes:history` (#1347).
- `GET /$/datasets/{name}/shapes/history` lists the changes of a dataset's shapes as JSON, newest
  first: who, when, the note, and each shape and field changed with old and new values;
  `shape=` filters by shape, `limit=` and `before=` page (#1348).
- The Shapes page shows the shapes history: a shape's **History** tab lists who saved what on it
  and its property shapes, and when, with the old and new values, newest first; **Saved changes**
  on Changes lists them for the whole set, and a **Note** typed there goes with the save (#1349).
- `GET /{ds}/search/vectors` lists a dataset's properties with `tt:vector` values, as the caller
  may read them. The Search page's Meaning mode reads it instead of the server's profile, so the
  tools app at `/~/` searches by meaning too (#1354).
- `profile=` on the map's `/{ds}/tiles/…` (`style.json`, tiles, facets, features, search) and on
  the Map and Explore pages (#1367): the map draws the collections of the profiles' shapes, kept
  apart from the dataset's own, and the pages pass the profile on to their requests and links.
- `profile=` on the Search endpoints (`/{ds}/search/…`) and the describe and Linked Data pages
  (#1367): they read the node shapes of the profiles asked for and those in none, their links
  keep the profile, and an unknown profile is `400 Unknown profile <iri>`. A profile chooses
  shapes only: the data a caller reads is the same.
- The tools app can give a dataset an app of its own: `alone: true` for it in `--tools-config`
  shows the dataset's name instead of the dataset picker, keeps every link on that dataset, and
  leaves it out of the shared app at `/~/` (#1376).
- The tools app can read with a shapes profile: `profile: <IRI>` in `--tools-config`, for the app
  or per dataset, and the tools' requests to that dataset's readers (Search, Describe, the Map) carry
  `profile=` (#1401).
- The tools app at `/~/` signs in with single sign-on (Enterprise): a page opened without
  credentials goes through the provider and comes back to it, **Sign in** offers the provider
  beside a key, and a session that ends while a page is open signs in again. A sign-in that
  names no page comes back to the web UI the server has (`/~/` with `--ui tools`). Audit log
  lines name the client program (`app`, from `X-TripleTrail-Client`, such as `tools`).

### Changed

- The web UI's scripts are split into core, tools and admin modules (#41). The form renderer
  moved from the classic script `/$/ui/forms.js` (now 404) to the ES module
  `/$/ui/core/forms.js`: import it (`import * as Forms from "/$/ui/core/forms.js"`), or, on the
  admin pages, read `window.TripleTrailForms` as before. The other moved scripts were internal.
- The tools app is checked against WCAG 2.1 AA in both themes (#46: names, labels, contrast,
  visible focus, language): muted text and the dark theme's filled buttons have
  enough contrast, a selected Explore node shows its focus, the Explore graph is a group of
  buttons for screen readers with "The graph as a list" beside it, and the Map has "Features
  in view", a list of what is drawn that opens each feature. `serve` now serves the tools app
  at `/~/` beside the admin UI by default (`--ui admin,tools`); `--ui admin` keeps the admin
  UI alone, and the describe pages' Map and Explore buttons then open the admin UI's.
- A record is named the same way everywhere (#1420): the Records edit form is headed by the
  record's label (else the end of its IRI), a reference box shows the record it holds by that
  name with the IRI as its title, and a describe page's links to a resource without a label
  show the end of its IRI (`S01`) instead of the whole IRI, which stays the link's title.

### Performance

- The map under a shapes profile (`profile=` on `/{ds}/tiles/…`) is served by the dataset's own
  indexes and kept tiles when the profile's collections read the same as the dataset's (#1406):
  on 250,000 features a z8 tile takes 1.7 ms (was 441 ms) and a layer's facets 4.4 ms (was 51 ms).

### Fixed

- The describe card's **Export** menu downloads again when signed in to the tools app: each
  format is asked for with the key, and every download is saved under the resource's name
  (`BXS.ttl`) instead of a bare `describe` (#1360).
- The tools app's Map no longer offers **Configure with AI**: it was a dead button with
  `--ui tools` and the static bundle, and with both UIs it left for the admin Workbench and made a
  workspace. The admin UI's Map keeps it (#1417).
- The tools app shows each control once: its Map page has no second dataset picker under the
  header's, and its describe tool keeps its own **Open in** row (Explore, Map, Query) without
  the describe card's **Open in map** and **Explore** too. The admin pages are unchanged (#1418).
- A node shape whose only `tts:` annotation is `tts:inProfile` refines the class's generated
  shape instead of replacing it (#1419): putting a class in a profile no longer takes its
  geometry and properties away, so it stays on the map, in Search's facets and on describe
  pages. Such a class keeps the ids it has without the shape (`Station` in the REST API, Search
  and the map), where the replacing shape had given it one of its own (`station`).
- `--tools-config` errors show a bad value as written (#1421): `profile must be an absolute IRI,
  not "not an iri"` and `unknown key "colour"`, not Rust's `String("…")` form.
- The tools app's Explore page no longer shows a second dataset picker under the header's: every
  tool page has one, the header's. The admin UI's Explore keeps its own (#1428).
- The OGC API's OpenAPI definition (`/{ds}/ogc/api`) lists the Part 4 writes to a caller who may
  write (#1429): `POST` on the items, `PUT`, `PATCH` and `DELETE` on a feature, with their bodies,
  `dry`, `timeout`, `If-Match`, `Content-Crs` and answers, as `OPTIONS` allows them. Every read
  lists its `406`, and a write's `404` names the feature by its decoded IRI, as a GET's does.
- The REST API's OpenAPI definition lists what a write of one record takes and answers (#1430):
  `dry` and `timeout` on `POST`, `PUT`, `PATCH` and `DELETE` (and `graph` on `POST`), the dry
  run's 200, and 400 and 403, so a client generated from it can make dry runs.
- Every request the tools app makes to the server says `X-TripleTrail-Client: tools`, so the
  audit log names it as `app`: also the describe page (now asked for by the app and shown from
  its answer), and the Map's collections and facets of a layer (#1431).
- The tools app's Query page draws the results' **Geo** tab over a base map again (#1439): it
  offers the Map page's base maps (those of `--tools-config`, else `--map-tiles` and
  `--map-basemap`) and none, instead of MatGUI's own list, whose tile hosts the app's
  Content-Security-Policy refused, which left the route on a grey background.
- **Sign out in the tools app stays signed out** (enterprise#200). On a server that reads nothing
  without credentials, Sign out of a single sign-on session loaded the page again, which went
  through the sign-in, and a provider that still knew the browser signed it straight back in. The
  tools now show a **You are signed out** page with **Sign in** (back to the page signed out
  from); `/~/config.json` says whether the server reads anonymously (`anonymous`), and
  `/~/?signed-out` answers without sending the browser to sign in. With anonymous reading, Sign
  out loads the page again, as before.

## 0.5.0 - 2026-12-18

The web UI for managing shapes and records. The Shapes page edits every SHACL Core constraint of a shape, keeps unsaved changes as a draft with undo, shows what each reader (map, search, APIs, forms) makes of a shape, lists all shapes in one table and as a diagram you can edit, and previews validation before a save. The Records page edits cells in its grid, sets or replaces values across a filter, imports CSV and edits geometries on a map, all through the new batch API in one transaction. The Search page has facets, table and card views, saved searches and a map, and the Map page an Overview, an OGC API panel and a context menu. QGIS edits a dataset as a layer through OGC API – Features Part 4. SHACL 1.2 Core is nearly complete (163 of 173 W3C tests), validity periods are declared once in the shapes, route compatibility says why an edge is left out, and `/{ds}/why-empty` says why a query has no results. Some answers change to match SHACL 1.2, Jena and Oxigraph: read the upgrade notes first.

### Upgrading from 0.4.x

Read this first.

- **Store format.** Unchanged: 0.5.0 opens 0.4.x datasets as they are, with no upgrade step.
- **Answers that change.** Check your shapes, queries and exports for these:
  - `sh:defaultValue` takes part in validation, as SHACL 1.2 says (#858): a property with `sh:minCount 1` and a default no longer reports a missing value, and a default that breaks another constraint now reports it.
  - `COUNT(expr)` skips the rows where `expr` is an error instead of answering unbound for the whole group (#1271), and casts and comparisons follow XSD as Jena and Oxigraph do (#1272): `xsd:integer(" 12 ")` is 12, `"300"^^xsd:byte` is ill-typed.
  - Belgian Lambert 72 converts through the built-in BD72 grid (#1033), 10 to 30 cm away from the 7-parameter shift; `--bd72-grid none` keeps the old conversion. See below.
  - GeoParquet export writes GeoParquet 2.0 (#530); readers that only know 1.1 may need an update. Import reads a column with `crs: null` as an unknown CRS, not CRS84.
  - A misspelt `tt:` function in an update's `WHERE` answers `400` (#723), where the update wrote nothing; a misspelt routing parameter is named as unknown (#467).
  - OGC API feature ids percent-encode `%`, `#` and `?` (#1087).
  - `serve` and `load` refuse a dataset name the admin API would refuse, such as `$` or `a/b` (#1333).
  - The Query page's own **Explain** button and the Search page's **Find similar** card are gone (#1212, #1269): use MatGUI's **Explain** tab and the search box's **Meaning** switch.
- With the BD72 grid built in (#1033), a store that holds Belgian Lambert 72 (EPSG:31370)
  geometries and was made without `--bd72-grid` derives the lon/lat boxes of its projected
  geometries and its spatial index again, once, at its first open, and saves them at the next
  checkpoint; it says so on standard error, and answers as a fresh load would. Stores with no Lambert 72 geometry keep what they saved: their stamp names no
  grid (`no BD72 geometry` in `tripletrail disk-usage`). To keep the 7-parameter shift, and
  every saved box, start with `--bd72-grid none`. See [spatial](docs/spatial.md).
- A shape set customised before 0.5.0 holds copies of the value lists and counts the data had
  then, and writes are now checked against them (#1196): a record written with a value the data
  did not have is flagged "Fails sh:in". Remove those constraints on the Shapes page
  (**Remove** in the property's Constraints), or customise the set again (`force=true`), to
  let them follow the data.

### What you can do now

- **Manage shapes in the web UI**: edit every SHACL Core constraint, groups and reader settings (#1136, #1137, #1098, #1168), undo and redo (#1138), keep a draft across reloads (#1224), see a shape as each reader does (#1226), edit all shapes in one table (#1227) or on a diagram (#1106, #1229), review the changes (#1228) and preview validation before saving (#1165, #1166). See [the Shapes page](docs/guide/10-maps-and-apis.md#the-shapes-page).
- **Edit records in bulk**: edit cells in the Records grid (#1153), set a value or find and replace across a filter (#1154), import a CSV file (#1155), edit a geometry on a map (#1156), and write up to 1,000 records in one transaction with `POST /{ds}/api/batch` (#1152). See [the Records page](docs/guide/10-maps-and-apis.md#the-records-page).
- **Search with facets**: a filter panel per property (#1266), table and card views (#1267), saved searches and CSV download (#1268), number histograms (#1270) and a map of the results (#1288). See [the Search page](docs/guide/10-maps-and-apis.md#the-search-page).
- **Edit a layer in QGIS** through OGC API – Features Part 4 (#1087, #1097), and find the addresses in the Map page's OGC API panel (#1215). See [Edit a layer in QGIS](docs/guide/10-maps-and-apis.md#edit-a-layer-in-qgis).
- **Look around the map**: an Overview of what the view holds, with GeoJSON and CSV download (#1214), and a context menu (#1216).
- **Say when things are valid**: declare validity once in the shapes and query it with `tt:validAt`, `tt:validDuring` and `tt:validity` (#302). See [Valid on a day](docs/guide/03-data.md#valid-on-a-day).
- **Check SHACL 1.2 Core**: list, pair, targeting, RDF 1.2 and severity constraints (#725, #852-#858).
- **Find out why**: `rail:compatibilityReport` says why routing leaves an edge out, also along a route (#951-#954), and `/{ds}/why-empty` why a query has no results (#724).
- **Fail over on Kubernetes** with a `Lease` instead of etcd (#780), load `.rete` files (#505), page through long MCP answers (#495), and see a request's steps with `--slow-query-ms` (#885).

### Added

- An entity's validity declared once in the shapes (#302): `tts:validity` on a node shape gives the path to its classes' temporal entity, or `tts:start` and `tts:end` paths (the map's `tts:time` marks say the same), and the property functions `?x tt:validAt ?t`, `?x tt:validDuring ?p` and `?x tt:validity ?p` keep what is valid on a day, at an instant or in a period, and give the periods. Without a declaration they read `time:hasTime`, `dcat:`/`schema:` `startDate`/`endDate` and `schema:validFrom`/`validThrough`. See [validity](docs/server.md#validity) and the guide's [Valid on a day](docs/guide/03-data.md#valid-on-a-day).
- `tts:orderedPeriod true` on a property shape (#313) reports the temporal entities its path
  leads to that `tt:hasPeriod` cannot read: an interval that does not begin before it ends, and
  an instant written twice (say as a date and as a date-time) with values that do not agree.
  See [validation](docs/validation-and-reasoning.md#shacl-validation).
- MCP paging (#495): a `sparql_query` SELECT answer with more rows than it shows ends with a handle, and the new `result_rows` tool reads the next rows with it, 1,000 at a time. The rows are kept for 10 minutes, for the same caller on the same dataset (at most 100,000 rows or 16 MB per answer, 64 MB in all).
- `tripletrail load` reads `.rete` files (#505), the single-file RDF format of the
  [rete](https://github.com/caviri/rete) project (formats `0x07` and `0x08`), as it reads
  N-Quads: named graphs keep their names, `--from-graph` loads one of them, and the dictionary
  is read a chunk at a time so memory stays bounded. Graph Store uploads and the web UI's
  "Add data" take them too, known by their first bytes, up to a limit on their N-Quads text
  (413 past it). See [server.md](docs/server.md) and
  the guide's chapter 3.
- `tripletrail disk-usage` shows which transformations (conversion version and BD72 grid) built a dataset's derived spatial data, and opening a dataset built with other ones says on standard error that its lon/lat boxes and spatial index are built again (#523). The transformations' pinned test also covers the `proj4rs` and `crs-definitions` versions. See [spatial](docs/spatial.md).
- `serve --bd72-grid FILE` (`TRIPLETRAIL_BD72_GRID`, read by every command) converts Belgian
  Lambert 72 (EPSG:31370) through the BD72 → ETRS89 grid (EPSG:8369): about 1 cm instead of the
  7-parameter datum shift's 10 to 30 cm, matching PROJ to 0.01 mm. NTv2 `.gsb` files and PROJ's
  GeoTIFF grids are read in Rust (#527); the grid is also built in (#1033). See
  [spatial.md](docs/spatial.md).
- GeoParquet export writes GeoParquet 2.0: geometry columns of Parquet's `GEOMETRY` type with their CRS, which DuckDB, GDAL and other readers take as the column type (#530). `export --split-crs` writes a variable whose geometries are in several CRSs as one column per CRS, `--crs` transforms every geometry to one CRS, and `--epoch` writes the coordinate epoch; import keeps a column's epoch on its geometries and reads files that have only the native `GEOMETRY` type. Also in Python (`crs`, `split_crs`, `epoch`). See [GeoParquet](docs/geoparquet.md).
- `/{ds}/why-empty` says why a query has no results (#724): a predicate that is not in the data (with the nearest one that is) or only in a named graph, a literal of another datatype or language, subject and object swapped, patterns that match apart but not together, a `FILTER` or `HAVING` condition that is never true. It runs only when asked, and its probes see only what the caller may read. The rules are `tripletrail::why_empty::explain` in the library.
- SHACL 1.2 list constraints (#725): `sh:memberShape`, `sh:minListLength`, `sh:maxListLength`
  and `sh:uniqueMembers` check values that are RDF lists, and only a well-formed list passes
  them. Shapes graphs can now be checked against the SHACL 1.2 draft's SHACL-for-SHACL shapes,
  and ten more W3C SHACL 1.2 tests pass (124 of 173). See
  [SHACL validation](docs/validation-and-reasoning.md#shacl-validation) and the guide's
  [Check lists](docs/guide/06-validation-and-reasoning.md#check-lists).
- Automatic failover on Kubernetes (#780): `--failover kubernetes` keeps each dataset's lease in
  a `coordination.k8s.io/v1` `Lease` (`NAME-DATASET` in the pod's namespace, the epoch in its
  `leaseTransitions`, every change a compare-and-swap on its `resourceVersion`), and the leader
  labels its pod `tripletrail.eu/leader-DATASET`. The Helm chart's `failover.enabled` runs three
  members in a StatefulSet, with a Service per dataset that reaches its leader and the RBAC for
  the `Lease`. Under `--failover`, `--follow` may list the member's own URL, which it skips, so
  every member can be given the same list. See [the lease in
  Kubernetes](docs/server.md#the-lease-in-kubernetes).
- `sh:datatype`, `sh:nodeKind` and `sh:class` take a list too, as in SHACL 1.2: a value then
  needs one of the datatypes, node kinds or classes (#852). Four more SHACL 1.2 Core tests
  pass. See [validation](docs/validation-and-reasoning.md#shacl-validation).
- SHACL 1.2 property pair constraints with a path (#853): `sh:equals`, `sh:disjoint`,
  `sh:lessThan` and `sh:lessThanOrEquals` take any property path as the other side, and
  `sh:subsetOf` checks that each value is also a value of another path. Seven more SHACL 1.2
  Core tests pass. See [validation](docs/validation-and-reasoning.md#shacl-validation).
- The other SHACL 1.2 Core constraints (#854): `sh:rootClass` (values within a class
  hierarchy), `sh:singleLine` (no line breaks), `sh:someValue` (at least one value conforms to
  a shape) and `sh:uniqueValuesFor` (a key among the shape's targets). Ten more SHACL 1.2 Core
  tests pass. See [validation](docs/validation-and-reasoning.md#shacl-validation).
- SHACL 1.2 Core for RDF 1.2 data (#855): `sh:reifierShape` and `sh:reificationRequired`
  check the reifiers of the statements a property shape reads, `sh:nodeKind sh:TripleTerm`
  accepts triple terms, and `sh:uniqueLang` keeps a base direction apart (`@ar--ltr` and
  `@ar--rtl`). Five more SHACL 1.2 Core tests pass (155 of 173 with #856). See
  [validation](docs/validation-and-reasoning.md#shacl-validation).
- SHACL 1.2 targets and shape typing (#856): `sh:targetWhere` (the nodes that conform to a
  shape), `sh:shape` in the data (a node naming the shape it should conform to),
  `sh:ShapeClass` (a class that is also a node shape, targeting its instances) and
  `sh:closed sh:ByTypes` (closed over the properties of the node's types and their shapes).
  SHACL 1.2 Core conformance goes from 145 to 150 of 173 tests. See
  [SHACL validation](docs/validation-and-reasoning.md#shacl-validation).
- SHACL 1.2 Core severities (#857): one constraint can have its own `sh:severity` or be
  `sh:deactivated` through an RDF 1.2 annotation of its triple
  (`sh:datatype xsd:integer {| sh:severity sh:Warning |}`), results of severity `sh:Debug` or
  `sh:Trace` leave the data conforming, and `ReportWriter::with_conformance_disallows` writes
  `sh:conformanceDisallows`. Six more SHACL 1.2 Core tests pass (161 of 173 with #855 and
  #856). See [validation](docs/validation-and-reasoning.md#shacl-validation).
- SHACL 1.2 `sh:values` with constant values (#858): it adds IRIs and literals to a property
  shape's value nodes, next to the ones the path reaches. Two more SHACL 1.2 Core tests pass,
  with the `sh:defaultValue` change below. See
  [validation](docs/validation-and-reasoning.md#shacl-validation).
- `--slow-query-ms` also logs slow map, OGC API, REST, GraphQL and search requests (#885): a
  `slow_request` JSON line on standard error with the request's path, parameters, status and
  time, and its steps: each query it ran inside with its time and hash, and steps such as
  `count facets`, `facet index build` and `draw from index`. The queries' texts are written
  only with `--slow-query-texts`. See [operations](docs/server.md#operations).
- `--stats` gives the time each targeted shape took to validate (#938):
  `ttsh:validationMilliseconds` in the report, `validationMilliseconds` in the server's JSON
  answer, `validation_milliseconds` in Python and `ShapeCount::validation_time` in Rust, with
  the shapes it reaches and without writing its results. See
  [validation](docs/validation-and-reasoning.md#shacl-validation).
- Compiled vehicle compatibility shapes keep their rule (#951): each `compat:Rule`'s shapes
  carry an `sh:message` from the rule and the vehicle's values (`Maximum height: the vehicle
  needs at least 4`), so `rail:compatibilityShapes` shows why a shape is there; in
  `tripletrail-shacl`, `compat::Compiled::source_of` maps a validation result back to its rule
  and `Validator::report_foci` reports on a list of focus nodes. First step of the route
  compatibility report (#864). See [routing](docs/routing.md#compatibility-shacl).
- `rail:compatibilityReport` says why routing leaves an edge out (#952): with the same rules
  and edge sub-select as the filter (`pgr:vehicle` with `pgr:rules`, `pgr:shapes`,
  `pgr:constraint`), one row per failing check with the edge, the rule, the path, the edge's and
  the vehicle's values and a message; it stops at the query's `LIMIT`. `pgr:vehicle` can be a
  variable, one report (or route) per vehicle. See
  [routing](docs/routing.md#why-an-edge-is-left-out-ttcompatibilityreport).
- `rail:compatibilityReport` route mode (#953): with `pgr:start_vid` and `pgr:end_vid`, or two or more `pgr:via`, it routes without the rules and `pgr:constraint` and checks the route's edges step by step, with the new columns `pgr:seq`, `pgr:agg_cost` and `pgr:conforms`.
- The routing chapter of the guide works through vehicle compatibility on a small network in the RINF vocabulary: `rail:route` with `pgr:vehicle` detours, and `rail:compatibilityReport` lists the blocking section with the rule and both values (#954).
- Dataset descriptions on the Datasets page (#1083): the title and description the `--catalog` file gives a dataset (`<rail/void#dataset> dct:description "…"`) show under its name in the web UI's Datasets page and in its dialog, and `/$/datasets` answers them as `title` and `description`. See the guide's [Publish to a data portal](docs/guide/13-production.md#publish-to-a-data-portal).
- OGC API – Features Part 4 (#1087): `POST`, `PUT`, `PATCH` and `DELETE` on a collection's
  features, `OPTIONS` with the methods the caller may use, and an `ETag` per feature that
  `If-Match` checks (412), so QGIS 3.32 or later edits a dataset as a layer. A write is a REST
  API write (same keys, access checks, shape checks, audit log, `dry=true`), and the geometry is
  written through the shape's first geometry way in the CRS of the literal it replaces. See
  [OGC API – Features](docs/server.md#ogc-api--features) and
  [Edit a layer in QGIS](docs/guide/10-maps-and-apis.md#edit-a-layer-in-qgis).
- The OGC API queryables mark `"readOnly": true` on each property a Part 4 write cannot change
  (#1097): one whose path is not one predicate or its inverse, and every property of a class
  the REST API does not have. QGIS then neither offers those fields for editing nor sends them
  on save, where a changed value was refused with 422. See
  [OGC API – Features](docs/server.md#ogc-api--features).
- Shapes page: the node shape's form sets the **IRI template** of new records (`tts:iriTemplate`, checked against the shape's keys), **Searchable** and **Merge small features below zoom**, and a property's form **Colour by order** and **Ordered periods**; `POST …/shapes/edit` takes them as `iriTemplate`, `searchable`, `mergeBelow`, `colorBy` and `orderedPeriod`. A setting the server refuses is shown next to its field (#1098).
- Web UI: the Shapes page has a **Diagram** page that draws every node shape as a class diagram,
  with filters by layer and area, boxes you move, and SVG, PNG and Mermaid export;
  `GET /$/datasets/{name}/shapes/diagram` gives the same diagram as JSON or Mermaid (#1106).
- Explore start page (#1108): `/$/ui/explore/{ds}` without a start IRI offers a search box with type-ahead, grouped by class, and a chip per class with its number of instances, named as the shapes name it; a chip lists that class's resources. Under the graph, a legend gives each class drawn its colour and count, highlights its nodes on a click and hides it. See the guide's [The Explore page](docs/guide/10-maps-and-apis.md#the-explore-page).
- The shapes edit API sets and removes SHACL Core constraints (#1136): `POST
  /$/datasets/{name}/shapes/edit` takes `{"shape", "path", "constraint": "minCount", "value":
  1}` beside the reader settings, for every SHACL Core constraint of a property shape, the
  severity and message of a node or property shape, and `sh:closed` with
  `sh:ignoredProperties`. Lists are JSON arrays, `null` removes a constraint, and a wrong value
  answers `400` naming it. A pack's or generated shape is changed in the dataset's own refining
  file only, so its other constraints still apply. The outline gives each shape's constraints,
  and `…/shapes/form` their fields with help text. See
  [the shapes editor](docs/server.md#the-shapes-editor).
- The Shapes page edits a shape's SHACL Core constraints (#1137): the forms of a property and
  of the node shape end in a Constraints block, with a **+ Constraint** menu built from the
  editor shapes, a Datatype pick list of the XSD and GeoSPARQL literal types with a line on
  each, the server's message next to a value it refuses, and keyboard use throughout. Property
  groups are made, renamed and ordered under the table: `POST /$/datasets/{name}/shapes/edit`
  takes `groups`, and the outline lists them. See
  [the shapes editor](docs/server.md#the-shapes-editor).
- The Shapes page undoes and redoes the changes not saved yet (#1138): **Undo** and **Redo**
  buttons, Ctrl+Z and Ctrl+Shift+Z (or Ctrl+Y; ⌘ on a Mac), for settings, constraints, groups
  and new profiles in the order they were made. A text box being typed in keeps its own undo,
  and a save clears the history.
- REST batch writes (#1152): `POST /{ds}/api/batch` creates, replaces, changes and deletes up to 1,000 records in one transaction, each checked as its own request would be, all or nothing, with a status per operation (and `424` for the others when one fails); `?dry=true` checks the batch without writing. See the guide's [REST API](docs/guide/10-maps-and-apis.md#the-rest-api) section and `docs/server.md`.
- The Records page edits cells in its grid (**Edit cells**): arrow keys and Enter to edit, Esc to
  cancel, the form's editors per key, a bar with the pending changes, Save with a diff preview
  first, then one batch through `POST /{ds}/api/batch` (each record under its ETag, refused rows
  marked with the server's words), and Undo of the last save (#1153).
- The Records grid sets one key on every record of its filter (**Set value…**) and finds and
  replaces a text in one key, as typed or as a regular expression (**Find and replace…**), each
  after a preview of the count and of five records. The changes join the grid's pending ones,
  saved in one batch and undone like them. `/search/results` takes `has` and `matches`
  conditions (#1154).
- Records: **Import CSV** creates or changes records of a class from a CSV file (#1155): map
  its columns to the class's keys, **Check** says per row what would be created, changed or
  rejected and what would break the shapes, and **Import** writes every row in one transaction.
  The page uses the new `POST /{ds}/api/import` (`?dry=true` for the check). See
  [the Records page](docs/guide/10-maps-and-apis.md#edit-a-record).
- Records page: a record's geometry is edited as WKT with a map, on which a point, line or polygon is drawn and its vertices moved, added or deleted; it is written through the OGC API in the CRS of the literal it replaces. `/{ds}/search/classes` names the class's OGC `collection` (#1156).
- The Shapes page opens the shape that targets a class with `/$/ui/shapes/{ds}?class=IRI`, and on the Records page `?iri=…&field=…` opens a record's form at that field (a key or its property's IRI), with a check against the shapes offered after the save (#1157).
- Shapes: `POST /$/datasets/{ds}/shapes/edit?dry=true&validate=true` validates unsaved shape changes and saves nothing: how many results are new and gone, by shape, with the first of each. `shape=` validates one node shape, `graph=` chooses the data and `inferred=true` adds the kept entailment. It runs within the dataset's query time limit, and the quads a union of several graphs copies must fit a quarter of its memory limit (`maxMemory` or `--memory-limit`); one graph is validated in place, and the default graph is shared, not copied (#1165).
- Shapes page: **Preview validation** shows the new and gone validation results of the unsaved changes, by shape, with the first of each linked to its describe page; **Validate this shape** validates the shape shown alone, with or without unsaved changes; **Data to validate** picks the graphs and the inferred triples. Nothing is saved. `POST …/shapes/edit?dry=true&validate=true` with no changes validates the shapes as they are (`current: true`) (#1166).
- Shapes page: **Label from** and **Valid from and until** pick a node shape's `tts:labelPath` and `tts:validity` (`tts:start`, `tts:end`) among its properties; `POST …/shapes/edit` takes them as `labelPath` and `validity`, and refuses a path the shape has not (#1168).
- Shapes page: **Colour classes** edits a range facet's `tts:colorClasses` as a table of upper bounds and labels; `POST …/shapes/edit` takes them as `colorClasses` and refuses classes out of order (#1168).
- Shapes page: **Settings of the set** edits the own set's `tts:labelStrip`, `tts:mostSpecificOnly`, `tts:hidesGenerated` and `tts:qualityReport`; `POST …/shapes/edit` takes them as `"set": {...}` and `GET …/shapes/outline` gives them as `set` (#1168).
- The Map page has an Overview: what the layers shown hold in the map's view, under the filters,
  the area and the time, with a count per layer and per facet value and the span of each range,
  counted from the facet index as you pan, zoom or filter. It downloads the listed features as
  GeoJSON or CSV (with WKT), through the OGC API's items, and opens as a bottom sheet on a phone
  (#1214).
- An OGC API panel on the Map page (#1215): its **OGC API** button shows the dataset's OGC API – Features address with a copy button, the address of each layer in view, short QGIS steps, and whether you may edit each layer from QGIS (Part 4). The addresses come from the server, so they hold behind a `--base-path` proxy. See the guide's [The Map page](docs/guide/10-maps-and-apis.md#the-map-page).
- A context menu on the Map page (#1216): right-click the map, or press long on a touch screen, to copy the place's coordinates (latitude, longitude, WKT, or the Tools panel's EPSG code), list the features there and open their describe pages, measure from there, show only what lies near there, centre or zoom in there, or open the place in OpenStreetMap. Shift+right-click keeps the browser's own menu. See the guide's [The Map page](docs/guide/10-maps-and-apis.md#the-map-page).
- Web UI: the Records grid shows 25, 50, 100 or 500 records a page, has a filter on every column
  (Label, and references by their label or IRI), fits its columns to the page or to their content
  from a header menu, and describes an IRI on Ctrl+click (Ctrl+Shift+click: what links to it);
  the search's `contains` on a reference also looks in its label (#1217).
- Web UI: Explore has a **View** menu, as the Query page's graph view: edges straight or curved, edge
  labels as names, symbols or none, node labels on or off and the node size, kept in the browser;
  Ctrl+click (or Ctrl+Enter) on a node describes it without opening its links (#1219).
- The web UI links its documentation: a Documentation (book) button in the top bar with a tour
  step for it, a line on what the Access, Tasks and Backups pages are for with their chapter of
  the guide, and About points at the documentation site instead of GitHub. `--docs-url`
  (`TRIPLETRAIL_DOCS_URL`) sets where all these links go, `https://docs.tripletrail.eu` by
  default (#1222).
- The Server page of the web UI shows more of what the server already keeps: memory in use
  against `--memory-limit`, free disk, requests now and per minute, result cache hits, and a row
  per dataset with its triples, size on disk and in memory, requests per minute, cache hits,
  spatial index, last write and last backup. Each figure has a unit and a one-line explanation,
  and the page refreshes every 10 seconds while it is shown. `GET /$/server` adds
  `requestsInFlight`, `threads`, `slowQueryMs`, `residentBytes`, `memoryLimit` and
  `freeDiskBytes`; `GET /$/stats` adds `resultCache` per dataset (#1223).
- The Shapes page keeps your unsaved changes as one draft per dataset (#1224): it stays when you
  pick another shape and, in the browser's storage per dataset and signed-in user, across a
  reload, which asks first. A bar shows **Showing: draft** with the number of unsaved changes,
  and switches to the **Saved version**, read-only, with the draft kept aside. **Save** and
  **Discard** empty it. See [the Shapes page](docs/guide/10-maps-and-apis.md#the-shapes-page).
- The Shapes page's Properties tab has a **Seen by** switch (#1226): **All readers** shows every
  property shape against every reader (validation, map, describe, search, OGC API, REST API,
  GraphQL, AI, forms) with how each reader uses it; one reader shows its settings, a Read box per
  property, "Also read by" and a preview of one record as that reader shows it with the draft
  (for the APIs, a sketch of their fields with the values as text).
  The inspector keeps the data part, read by every reader, apart from a part per reader. See
  [The Shapes page](docs/guide/10-maps-and-apis.md#the-shapes-page).
- The Shapes page's Table (#1227): every node shape in one table, with a view per reader whose
  columns are the settings that reader reads (and whether it reads the shape), sorted and
  filtered on every column, cells edited with the Records grid's keys into the draft, and one
  save bar for all. See [The Shapes page](docs/guide/10-maps-and-apis.md#the-shapes-page).
- Web UI: the Shapes page's **Diagram** changes the shapes: drag a node shape or a property from
  the palette, drag between two boxes to link them, rename, delete, and edit a property in the
  same panel as the Properties tab, all in the draft; `POST …/shapes/edit` takes `shapes` and
  `properties` to make and delete them (#1229).
- A filter panel on the Search page (#1266): each property of the class is a facet, with its
  values and how many results each leaves (ticked values are "any of", **no value** included),
  or a from/to range for numbers and dates. **Filter properties** finds a facet, folded facets
  load when opened, and on a narrow screen the panel is a **Filters (n)** button. Conditions no
  facet shows stay editable under **Other conditions**. See
  [the Search page](docs/guide/10-maps-and-apis.md#the-search-page).
- The Search page shows its results as a **Table** or as **Cards**. A click on a column's
  header sorts by it, **Columns (n)** picks the shown properties, and the results come 50 at a
  time with **Show 50 more**; the view, sort and columns stay in the page's link (#1267).
- The Search page's results have **Save search** (#1268): a name for the search, kept per
  dataset in the browser and listed under **Saved (n)** beside the class tabs, to open again,
  rename or remove. **Download ▾ CSV** downloads the matching results with the shown columns,
  and **SPARQL ▾** shows the search's SPARQL with a copy button next to **Open in Query**. See
  [the guide](docs/guide/10-maps-and-apis.md#the-search-page).
- The Search page's number facets show a small bar chart of the values among the results the
  other filters leave; a click or a drag over bars sets the range. `/{ds}/search/values` takes
  `buckets=N` (1 to 50) and answers a number key's range, total and per-bucket counts (#1270).
- Describe pages show an `rdf:List` value, such as a shape's `sh:in ( "a" "b" "c" )`, as its
  members in order, and Explore draws a list as one node named by its members, with the members
  in order in its side panel, instead of a chain of blank nodes.
- The Search page shows the results of a class with geometry on a **Map** beside their list,
  each lit up on the map as you point at it, and **Open on the Map page** opens the same search
  there with the filters that page can say (#1288).

### Changed

- The OGC API's and the map's `datetime` filter keeps the features `tt:validDuring` keeps (#302): it reads `tts:validity` as well as `tts:time`, and values and bounds without a timezone are read at the dataset's `--time-offset` (UTC by default, as before), so `datetime=` and `tt:validAt` give the same features.
- A misspelt routing parameter names itself as unknown, with the nearest parameter (#467):
  `pgr:start_vd ex:a` answered 400 `unexpected IRI for pgr:start_vd`, which read as if the
  vertex were wrong; it now says `unknown parameter pgr:start_vd; did you mean
  pgr:start_vid?`. A misspelt result column names the nearest column too. See
  [routing](docs/routing.md).
- GeoParquet import reads a geometry column with `crs: null` as an unknown CRS, as the specification says, not as CRS84: its geometries are tagged `<http://www.opengis.net/def/crs/OGC/0/unknown>` and `load` warns (#530). `query --data` and the other commands that load a `.parquet` file without `load`'s options no longer fail on its non-geometry columns.
- GeoParquet export writes GeoParquet 2.0.0 (final since November 2026) instead of 1.1 (#530): geometry columns are of Parquet's `GEOMETRY` logical type, not plain binary, and the `geo` metadata's `version` is `2.0.0`. Readers that only know the 1.1 layout may need an update; import reads both. See [GeoParquet](docs/geoparquet.md).
- A misspelt TripleTrail function or property function in the `WHERE` of an update answers `400` with the nearest name too (#723), as in queries since 0.4.0: such a name made the update write nothing. See [the function matrix](docs/function-matrix.md#d-not-in-the-plan-added-since).
- `sh:defaultValue` now takes part in validation, as SHACL 1.2 says (#858): it is a property
  shape's value node when the path reaches none and `sh:values` gives none. In SHACL 1.0 it was
  only a hint for forms, so a shape that has one can report differently: a property with
  `sh:minCount 1` and a default no longer reports a missing value, and a default that breaks
  another constraint of the shape (`sh:datatype`, `sh:maxInclusive`, …) now reports it. See
  [validation](docs/validation-and-reasoning.md#shacl-validation).
- A first visit gets one tour, the server's (#899). MatGUI's own five-page tour no longer opens
  over the Query page's editor and its **Run** button; the server's tour covers that page, and
  MatGUI's stays in its help menu ("How MatGUI works"). See [the web UI](docs/server.md).
- Belgian Lambert 72 (EPSG:31370) converts through the BD72 → ETRS89 grid by default (#1033):
  PROJ-data's `be_ign_bd72lb72_etrs89lb08.tif` ("(c)2014-2016 Grid created by Nicolas SIMON",
  IGN Belgium, CC BY 4.0, credited in NOTICE and THIRD_PARTY_LICENSES.md) is built in, so
  conversions agree with PROJ and its grid to 0.01 mm instead of the 7-parameter shift's 10 to
  30 cm. `--bd72-grid FILE` / `TRIPLETRAIL_BD72_GRID` still give another copy, and `none` the
  7-parameter shift. See [spatial](docs/spatial.md) and Upgrading.
- Compatibility messages read as a person would write them (#1055): `pgr:message` of
  `rail:compatibilityReport` names the rule by its `rdfs:label` (or else its paths) and gives
  the vehicle's value and the edge's, such as `Nominal track gauge: the vehicle needs 1435, the
  edge has 1668`; a rule's own `sh:message` is used as it is. `pgr:value` and
  `pgr:vehicle_value` are unchanged. See [routing](docs/routing.md#compatibility-shacl).
- OGC API Features ids (#1087): `%`, `#` and `?` in a feature's id are percent-encoded
  (`https://example.org/rail%23LV`), so a client that appends the id to the items' URL as it
  is, as QGIS does to edit a feature, no longer loses the IRI's fragment. See
  [OGC API – Features](docs/server.md#ogc-api--features).
- The image tag `main` is published on every merge to `main` (#1089), so it always holds the
  next release as it stands. See [Running the TripleTrail server](docs/server.md#quick-start).
- The Map page opens on a dataset with something to map (#1115): without a dataset in its address and without `--default-dataset`, `/$/ui/map` skips the datasets that have no layer, and a dataset without a geometry links to the datasets that have layers.
- The Shapes page's validation results name shapes, properties and constraints as the page does (*Section › maxSpeed*, *Minimum*) and show values as plain text, with the IRIs and literals as written in the tooltips, instead of encoded IRIs, SHACL component names and raw literals (#1185).
- The Datasets page's table reads as a table you can scan (#1210). The title and the description
  have columns of their own, and each row starts with **Query** and **Map**. A search box
  narrows the table to the datasets whose name, title or description holds what you type, and
  **All**, **Read-write**, **Read-only** and **Aliases** keep one kind. Every column sorts from
  its header, with the order shown and announced. **Columns** shows and hides graphs, memory
  mapped, queries, updates, failed requests, spatial index, store, attached time and location,
  and the choice is kept in the browser. The table keeps to the page width at 1280 px and up,
  whatever columns are shown. See [the web UI](docs/guide/02-first-steps.md#look-around-in-the-web-ui).
- The dataset dialog on the Datasets page is grouped by task (#1211): a header with the name,
  mode, title and description, an "Open in" row (Query, Map, Search, Records, Explore, Shapes)
  with the SPARQL endpoint to copy, and a section menu: Overview, Connect (every endpoint with its
  clients), Add data, Limits and Maintenance, or for an alias Swap target and Remove alias. The
  section is in the link (`?section=`). See
  [Look around in the web UI](docs/guide/02-first-steps.md#look-around-in-the-web-ui).
- The Query page no longer has an **Explain** button of its own above the editor (#1212): the
  **Explain** tab of MatGUI's results shows the same plan TripleTrail ran. The plan stays
  available from `/ds/explain` and from the Workbench's **Explain**.
- The Shapes page groups node shapes in a tree by area (group, own file, own set, pack,
  generated), worked with the arrow keys and searched by shape, class or property, with a picker
  on phones; a shape opens on tabs Overview, Properties, Diagram, Turtle and Used by, kept in the
  link (`?tab=`) and while other shapes are picked (#1225). `GET …/shapes?shape=IRI` answers one
  node shape with its property shapes. See [The Shapes page](docs/guide/10-maps-and-apis.md#the-shapes-page)
  and [Shapes](docs/server.md#shapes).
- The Shapes page has a **Changes** page beside Browse and Table (`?mode=changes`, #1228): what
  the draft changes, item by item with the saved and the new value and a link to where it was
  changed, the previews per reader (map, describe page, search, REST API), validation before
  and after, and Save, Propose, Export Turtle and Discard. The bar under Browse and Table keeps
  Undo, Redo, Save, Review the changes and Discard; the preview and validation buttons moved to
  Changes. A refused save opens the field it is about. See
  [The Shapes page](docs/guide/10-maps-and-apis.md#the-shapes-page).
- The Records page (#1260) gives the grid the whole width beside a narrow class rail, which
  collapses to icons, and opens a record in a drawer over the grid's right side, so the grid's
  columns stay as they are. The drawer steps to the previous and next record of the grid as it
  is filtered and sorted (↑/↓, across pages), names the record once with its class and IRI, has
  **Edit**, **Map** and an **Open in** menu (Describe, Explore, Open as SPARQL), and three tabs:
  **Details** with a small map of the geometry, **Linked from** (formerly Referenced by) and
  **Triples**. Esc or × closes it; on a phone it covers the page. See
  [The Records page](docs/guide/10-maps-and-apis.md#the-records-page).
- The Records page's grid has a new head: a search box, filters as chips added with **+ Filter**
  (column, operator, value) in place of a filter box under every column, and a **⋯** menu with
  Download CSV, Import CSV, Open as SPARQL, the fit actions and the columns to show. The link
  keeps the search and the filters (`q=`, `f=`), and the count says how many records are left
  (#1261).
- The Records grid and record drawer show values as text people read: a record without a label
  by its IRI's local name, links to other records as chips with their names, booleans as Yes
  or No, and numbers with the unit the shapes give (`rd:unit`, or `qudt:hasUnit` as a symbol
  such as km/h). `/{ds}/search/classes` gives each property's `unit`, the OGC API queryables
  give it as `x-ogc-unit`, and the describe view falls back to `qudt:hasUnit` (#1262).
- The Records grid loads more records as you scroll, 100 at a time and up to 20,000, with a
  light footer of what is loaded in place of the paging bar; a sort, search or filter starts
  again from the top, and the record drawer's ↓ loads the next records. **Pages instead of
  scrolling** in the grid's ⋯ menu brings paging back, and the browser keeps the choice (#1263).
- The Search page opens on the largest class's results (#1265): classes are tabs with their
  counts (**More (n)** for the rest), a search box narrows by name, results follow each change
  without a **Search** button, and the text and conditions show as chips with × and **Clear
  all**. It searches the top bar's dataset, and links made before open with the same results.
  See [the Search page](docs/guide/10-maps-and-apis.md#the-search-page).
- The Search page's **Find similar** card is gone: the search box has a **Words · Meaning**
  switch instead, shown when the dataset has `tt:vector` values, whose nearest resources show
  in the results card and whose settings sit under ⚙ next to it (#1269).

### Performance

Spatial distance joins written with `BIND` or `VALUES` use the spatial index (past a 15 s timeout before), `tt:hasPeriod` is about five times faster and ordered-period checks validate 1.5 million intervals in 30 s instead of almost 5 minutes, an idle connection takes 35 KB instead of 490 KB, OGC API items pages with many facets answer in 0.1 s instead of 11 s, and the first range filter after a start no longer waits seconds for its index.

<details>
<summary>Every performance change (15)</summary>

- Distance joins and selections written with `BIND` or `VALUES` use the spatial index (#727):
  `BIND(geof:distance(?a, ?b, uom:metre) AS ?d) FILTER(?d < 30)`, and a bound, unit or point
  from a `BIND` of a constant or a one-row `VALUES` block. On 40,000 points they ran past a 15 s
  timeout; now they take the time of the inline `FILTER`. See
  [the spatial index](docs/spatial-index.md#how-it-works).
- The layers of a busy low-zoom `all` tile are drawn at once on the `--query-threads` pool
  (#922), with the same bytes. RINF's eight countries, no tile cache, 4 cores: the p95 of the
  z5 tiles of every class from 39 ms to 26 ms, of the z6 tiles from 22 ms to 17 ms. See
  [vector tiles](docs/server.md#vector-tiles).
- A distance join written with a `BIND` of the distance (`BIND(geof:distance(?wa, ?wb, uom:metre)
  AS ?d) FILTER(?d < 30)`) now returns the distances the join measured instead of computing each
  row's distance again: about 3x faster on 40,000 points, about as fast as the inline `FILTER`
  (#1016).
- `tt:hasPeriod` over many subjects is about five times faster (#1029): the id executor groups
  each entity's writings on term ids and reads a stored `xsd:date` from its id, instead of
  packing every writing into text and parsing it back. `SELECT ?x ?p` over
  `?x ex:validity/tt:hasPeriod ?p` with 1.5 million generated intervals went from 63 s to
  11.2 s on 4 cores.
  See [the temporal functions](docs/function-matrix.md#d4-temporal-300).
- `tt:hasPeriod` after a `VALUES` block or another pattern that binds its subject reads only
  those subjects' periods, and `tts:orderedPeriod` reads the periods of its focus nodes through
  the query engine when the data graph is the store's default graph (#1032). One focus node of
  a 200,000-interval store validates in about 40 ms instead of 22 s; 1.5 million intervals
  validate in 30 s instead of 4 min 50 s. See
  [validation](docs/validation-and-reasoning.md#shacl-validation).
- An idle connection takes about 35 KB instead of about 490 KB (#1051): on Linux the threads
  that read connections take their memory from a small pool without transparent huge pages,
  while the threads that answer requests keep them. 1,000 idle connections took 531 MB and now
  take 79 MB; queries and loads stay within 10% of their speed. See
  [main options](docs/server.md#main-options).
- The background check of a large store's files (over 1 GiB) leaves in memory the pages that
  were there before it read them, and drops only those it brought in. It dropped them all, so a
  store just loaded went cold within seconds of opening and its first queries read the indexes
  from disk: BSBM explore Q7, Q8 and Q10 at 100M triples took 15 to 35 ms on average against
  2 ms at their fastest (#1058).
- The Explore page opens a node in two or three requests however many kinds of links it has,
  where it made one or two per kind, one after another (#1107). A shared link reopens its
  nodes a level at a time, six side by side, and the nodes already drawn stay where they are
  when another opens: only the new ones settle around it. See
  [the Explore page](docs/guide/10-maps-and-apis.md#the-explore-page).
- A `GRAPH ?g { … }` after a `VALUES` block, with a filter on the graph name such as
  `FILTER(!STRSTARTS(STR(?g), "urn:…"))`, is looked up from the block's rows in each graph
  (#1200), instead of read over every named graph first. On 6 million quads in 101 graphs it
  went from 0.9 s (`?f a ?c`) and 4.2 s (`?f ?p ?o`) to 0.25 s, the same as with
  `#pragma tt.id-rewrites off`.
- A filter written as a chain of equalities on one variable, `?v = 1 || ?v = 2 || …`, runs as
  the `IN` list it is: one hash lookup a row instead of one comparison per branch (about 200
  times faster at 2,000 branches), and long chains no longer risk a stack overflow (#1276).
- OGC API items pages read each property of their features in a query of its own. A collection
  with many facets, one of them along a path to a value few features share, read that facet for
  every feature of the store: a page of 200 RINF sections of line needed more than the default
  512 MiB of query memory (503) and a page of 100 took 11 s; now 0.1 s, and 1,000 in 0.5 s
  (#1282).
- The query planner sizes a property path with both ends free from its start, as it is read,
  not from its rarer end. A `UNION` branch looked up for each row of a `VALUES` block, such as
  `?f (ex:hasPart|^ex:isPartOf)/(ex:tent/ex:corridor|ex:corridor) ?v` with a rare corridor,
  started from that end for every row: 2.7 s for 50 RINF sections of line, now 3 ms (#1319).
- `xsd:float(…)` of a number, and arithmetic and comparisons on the floats it gives, now run on
  the id executor instead of sending the whole query to the evaluator (#1326). BSBM BI Q3,
  which orders products by `xsd:float(?monthCount) / ?monthBeforeCount`, answers about 2.4x
  faster warm (270 → 110 ms on 1.5 million reviews).
- The first numeric, date or date-time range `FILTER` (or `ORDER BY … LIMIT`) on a property after
  a start no longer waits seconds for its range index (#1327): the index is built from the store's
  count of quads per value instead of decoding every quad (5.7 s → 50 ms for 4 million offers),
  and `serve` builds the indexes of such properties at start, before the map (logged as
  `ds: range indexes: N built in S s`; `--no-warm-up` leaves them to the first query).
- `ORDER BY ?v LIMIT k` no longer reads the best values first when another triple pattern with a
  constant matches only a few triples, such as the offers of one product sorted by price
  (BSBM Q10): those few rows are joined and sorted, 8.4 ms → ~1 ms on a 50M-triple store (#1338).

</details>

### Fixed

- Under `--base-path`, the web UI no longer puts the path in front of `/cdn-cgi/` (#588): a
  CDN such as Cloudflare answers that path at the root of the site, and its Web Analytics
  beacon posted to `/tt/cdn-cgi/rum`, which answered `404` and lost the page view. See
  [the server](docs/server.md#under-a-path---base-path).
- Records and Describe: a property shape of your own without `sh:group`, such as one that only
  adds `sh:maxInclusive`, leaves its property in the generated group it had, with the same key
  and order, and no longer moves the *Attributes* and *Links* groups to an *Other properties*
  tab. Only `sh:group` moves a property.
- Changing a property of a generated shape on the Shapes page no longer freezes the value list and
  counts the generator found in the data (`sh:in`, `minCount`, `maxCount`) into the own shapes:
  the own file gets only the changed constraint, the readers keep taking the profile from the
  generated shape (a single-valued key stays single), and the page marks those constraints as
  found in the data (#1186). Own files saved before keep the lists and counts they copied: remove
  them on the Shapes page (**Remove** in the property's Constraints) to let them follow the data
  again.
- Explore: with a class chosen, typing finds its resources without a label by the name the list
  shows for them (the last part of the IRI), not only by labels (#1187).
- The Shapes page fits a phone's screen (the property table and wide fields scroll in their own
  box), keeps the bar with Save, Undo and the previews at the foot of the window while there are
  unsaved changes, and turns Discard off when there is nothing to discard (#1188).
- The Records grid's filter boxes have an accessible name ("Filter maxSpeed") and a hint of what
  each takes ("contains…", "yes / no", ">5, 5..10") (#1189).
- The Access page of a server without `--auth-config` says that access control is off, with a
  link to the guide's chapter on it, instead of an error (#1190).
- Writes to records are checked against a generated property refined on the Shapes page or in a
  customised set: every constraint the set's files state counts (a minimum set on the Shapes
  page is flagged now), the value list and counts found in the data do not (#1196). Customising
  no longer copies those (`sh:in`, `minCount`, `maxCount`) into the files; the readers keep
  taking them from the data, and the Shapes page shows them without **Remove**.
- The Map page draws its layers behind a proxy that ends TLS and passes the request on as plain
  HTTP (#1213): the style named the tiles `http://` on an `https://` page, which browsers block,
  so the layers listed their counts but drew nothing. Tiles of the page's own host are now asked
  by the page's own scheme. See [the server](docs/server.md#linked-data).
- The web UI's Documentation link, About and the tour open the documentation site's home page
  (`https://docs.tripletrail.eu/`, or the `--docs-url` base), where the user guide starts; they
  opened `guide/`, which the site does not have (#1222).
- Map: the menu that a long press opens on a phone stays open when the finger lifts, and opening
  the map again no longer adds a key listener each time (#1255).
- The Datasets page is laid out as a table again (#1257). Since the dataset pop-up was grouped
  by task, its styles also reached the page: each row's **Query** and **Map** stacked in a narrow
  column, rows grew tall and the tools wrapped. **Query** and **Map** now sit side by side in one
  size and colour, and the search, the mode buttons and **Columns** share one height.
- `COUNT(expr)` and `COUNT(DISTINCT expr)` count the rows where `expr` has a value and skip
  those where it is an error, as Jena and Oxigraph do, instead of answering unbound for the
  whole group (#1271).
- Casts and comparisons follow XSD as Jena and Oxigraph do (#1272): a cast from a string
  ignores whitespace at its ends (`xsd:integer(" 12 ")` is 12), `false < true` is true,
  `xsd:gMonthDay("--02-29")` is valid, and `(1/0) IN ()` is false. A number outside the range
  of its derived type (`"300"^^xsd:byte`) is ill-typed, so `"300"^^xsd:byte + 0` is an error,
  and `xsd:double("infinity")` is an error: only `INF`, `+INF`, `-INF` and `NaN` spell the
  special doubles. See [the guide](docs/guide/11-fuseki.md#small-differences).
- Map → Overview: a layer whose features cannot be read is left out of the GeoJSON or CSV
  download and named in the note, rather than failing the whole download (#1282).
- The Records and Search pages open on a class you wrote a shape for, else the largest, and no
  longer on a class of an ontology loaded next to the data (`owl:AllDisjointClasses`,
  `owl:Class`, …), which now comes last. `/{ds}/search/classes` lists the classes in that order
  and marks them `shaped` and `meta` (#1283).
- A class has one name across the tools: a node shape named by `rdfs:label` (or
  `skos:prefLabel`) and keyed with `tts:key`, as packs often are, is called by its label in
  Explore, the Map's layers, Records, Search, `/{ds}/search/classes` and the OGC API's
  collections, as on the Shapes page, instead of by its key (#1284).
- Generated shapes give `sh:maxCount 1` in a class larger than the profile's sample when no
  instance has two values of the property, so such keys are single in the REST API and the edit
  forms and sort on the Records page. On the tripletrail store the check is one id scan per
  property (about 70 ms more for a million records with five keys); the dataset profile gives
  it as `maxCountAll` (#1293).
- A range bound (`minInclusive`, `minExclusive`, `maxInclusive`, `maxExclusive`) set through
  `POST /$/datasets/{ds}/shapes/edit` or the Shapes page must be a value of the property's
  datatype: `"abc"` on an `xsd:integer` answers `400` naming the constraint and saves nothing,
  instead of flagging every record. A good bound is written typed (`"200"` as `200`). The Shapes
  page shows the message under the box and keeps the value out of the draft (#1304).
- The REST API's OpenAPI definition (`/{ds}/api/openapi.json`) lists all a list or a record
  takes and answers: the `timeout` parameter, the GeoJSON and CSV answers (`f=geojson` only for
  a dataset with a geometry) and the `406` for an unknown format, so generated clients and
  validators match the API (#1305).
- The Shapes page's reader preview (**Seen by**) names a record's geometry by its kind ("a
  line", "a point") instead of showing its blank node's id, and any other nested value as "a
  nested value" (#1306).
- The Shapes page's **Hide the generated shapes from** names the readers as **Seen by** does
  (Map, Search, OGC, REST…), not by their internal keys (`ogc-features`, `rest-api`) (#1307).
- The range indexes that `serve` builds at start (#1327) now stay within an eighth of the
  dataset's `maxMemory` or of `--memory-limit` (#1331). The indexes past it are left to the
  first query that needs them, and the log line says how many were left.
- A dataset or alias name from `serve`'s `--dataset`, `--attach`, `--alias`, `--pack` or its
  configuration file, or from `load --dataset`, now goes through the admin API's name check
  (#1333). A name such as `$`, `~` or `a/b` used to load a dataset that no URL reached, and
  `load --dataset ../x` wrote outside the location. Now `serve` and `load` stop with a
  message that names the option and, for a name from the file, the file.
- The query optimizer no longer swaps the operands of `+` (#1340, as sparopt 0.3.10): `+` is
  not commutative for every pair of types. The other fixes of spareval 0.2.10 (whitespace in
  casts, `<` on booleans, an `ORDER BY` that agrees with `<`) were already in.
- The dataset dialog's Limits section shows its form only once the dataset's limits are read,
  never empty or with another dataset's values.
- The Search page no longer moves the cursor to its own box when it finishes loading while the
  cursor is already elsewhere, such as the top bar's search box, so text typed there early stays
  there (#1374).
- A link that leads to a class's geometry (a mast drawn with the section it stands on) is a
  reference again on the Records and Search pages: a column, a filter and a facet. Search shows
  the Map view for every class the Map page has a layer of, also for callers who cannot write;
  `/search/classes` names that layer as `map` (#1378).
- Records: each column of the grid starts as wide as its values, with empty space after the last,
  so the values of a class with few columns stay in view beside an open record (#1379).
- The note beside **Open on the Map page** on the Search page says that the Map page shows more,
  then the conditions it can't filter by, instead of "Without …", which read as a filter; screen
  readers read it with the link (#1380).
- On a phone, the Map page's Tools panel folds to a strip once a drawing tool is picked, with
  Finish, Stop and Show tools, so the whole map is there to draw on; the Base map menu opens
  above the panel (#1381).
- Records and Search: a class counts and lists only its members with an IRI, so a class of
  blank nodes (such as an `owl:AllDisjointClasses` axiom) no longer says *1 record* next to
  *No records*: it shows *0 records* and says its members are blank nodes (#1382).
- The Shapes page's diagram keeps the focus on a box when the superclasses arrive after its first
  drawing, so Enter or the arrow keys pressed right away act on that box (#1383).
- Turtle and TriG no longer write prefixed names with escaped local names (#1397): an IRI
  whose local name would need a `\` escape (a `/`, `%` or `#` in it, a final `.`) is written
  as the full IRI, so a describe page shows `<http://data.europa.eu/949/habd/a>` instead of
  `era:habd\/a`. A more specific prefix that fits without escapes is still used. See
  [Linked Data](docs/server.md#linked-data).
- A triple term nested more than 128 levels deep (`<<( s p <<( … )>> )>>`) is a syntax error in
  N-Triples, N-Quads, Turtle, TriG and RDF/XML uploads, `tripletrail load`, the Python `parse`
  and `Engine.load`, and in the JSON and XML answers of `SERVICE` endpoints, the same limit as
  Oxigraph's. Much deeper terms could overflow the stack. oxttl is vendored for this until a
  release has the limit. See [the Graph Store endpoint](docs/server.md#endpoints).
- With authentication, `/$/ui/config.json` and the web UI's page name a default dataset and
  per-dataset map views only for datasets the caller may list; the others are left out.

## 0.4.1 - 2026-12-12

Fixes for 0.4.0: the Map page's OpenStreetMap base map loads again on a public server, a bulk load no longer leaves `/$/ready` at `503` until a spatial query, and saving shapes, installing a pack and the store's backup, copy and restore steps work on Windows again. RDF-list paths in a `UNION` branch no longer read the whole store, and serde_json is updated for three RustSec advisories.

### Upgrading from 0.4.0

- **Store format.** Unchanged: 0.4.1 opens 0.4.0 datasets as they are, and 0.4.0 opens datasets 0.4.1 wrote.

### Security

- serde_json is updated to 1.0.157 for three RustSec advisories (#1086).

### Performance

- A `UNION` after the pattern that binds its subject, with a branch through an RDF list
  (`?op era:netReference ?ref . { … } UNION { ?ref era:includes/rdf:rest*/rdf:first/… ?e }`),
  starts that branch from the bound subject again (#1111). The planner sized `rdf:rest*` as a
  tree and started the branch from the far end of the path, over the whole store, once for each
  row: on public RINF data it ran past two minutes and now takes 0.4 s, as the query split into
  one `GRAPH` block per branch does. See [Cost model](docs/architecture.md#52-cost-model-).

### Fixed

- The Map page's OpenStreetMap base map loads again on a public server instead of "Access
  blocked" (#1091). HTML pages now carry `Referrer-Policy: strict-origin-when-cross-origin`
  instead of `same-origin`, so the tile requests send the server's origin as `Referer`, as
  OpenStreetMap's tile usage policy requires; other sites still never see a page's path or
  query. See [server](docs/server.md#running-it-in-production).
- After a bulk load, the server builds the spatial index again until it is kept (#1082): a
  background build that failed, or that writes overtook, was not tried again, so `/$/ready`
  answered `503` until a spatial query built the index. It is retried after 1 s, then up to
  every 60 s, with a line on standard error. See
  [the server](docs/server.md#main-options).
- Windows (#1100): saving a dataset's own shapes, installing a pack, and the store's backup,
  copy and restore steps no longer fail with `Access is denied (os error 5)`. A written file
  is now flushed through a handle opened for writing, which Windows requires. See
  [Shapes](docs/server.md#shapes).
- The Query page's MatGUI window fills the page down to the footer (#1099), in both the stacked
  and the side-by-side layout; it stopped at 800 px, leaving empty space below it on a tall
  window. Long results scroll inside the results pane. See
  [the web UI](docs/server.md#web-ui).
- An elected member's `/$/replication/{ds}` no longer says `"role": "leader"` with
  `failover.state` still `following` (#1125): the election sets its state before the take-over,
  and the answer reads it after the role. See
  [automatic failover](docs/server.md#automatic-failover).
- A read replica whose dataset was replaced or detached no longer stops following silently
  (#1145): it says so on standard error, and `/$/status` shows its `state` as `stopped` with the
  reason. See [replication](docs/server.md#read-replicas).

## 0.4.0 - 2026-12-06

Hardening for 1.0. A newer TripleTrail now upgrades a dataset as the server opens it and keeps a restore point to roll back to; a cluster of servers fails over by itself; the dictionary is compacted offline, online and at idle moments; and map tiles name the data they show, so browsers and CDNs keep them. Spatial data in several coordinate systems is tested and measured across them. Map facets, filtered tiles, OGC API and REST API pages, row rules and reads beside kept entailment are much faster on large datasets, and memory stays within its limits in map warm-ups, text searches and spatial joins. Errors say what is wrong. Some answers change to match Jena and GeoSPARQL 1.1: read the upgrade notes first.

### Upgrading from 0.3.x

Read this first.

- **Take a [store backup](docs/guide/13-production.md#backups) before you upgrade.** A dataset this release writes a checkpoint into uses dictionary and geometry formats that 0.3.x does not read (#456): to go back, use the restore point or the backup.
- **The server upgrades a dataset as it opens it (#517).** When `tripletrail store info` would list steps for a read-write dataset, `serve` keeps a restore point (`pre-upgrade-<version>/` in the dataset's directory, hard links, so almost no disk at first), rewrites the older files, then serves the dataset, with `upgrade:` lines on standard error. `tripletrail store rollback` (with this release's binary, the server stopped) makes the restore point current again so that 0.3.x opens the dataset; it drops what was written since, and asks for `--force` when that is anything. `tripletrail store upgrade --finish` removes the restore point once you are happy. `serve --upgrade refuse` (`TRIPLETRAIL_UPGRADE`) stops instead, and `--upgrade manual` serves the dataset as it is, as 0.3.x did. See [upgrading and rolling back](docs/guide/13-production.md#upgrading-and-rolling-back).
- **Automatic dictionary compaction is on (#760).** A read-write dataset on disk whose dead terms reach a quarter of its dictionary and 64 MB is compacted online at an idle moment, one dataset at a time. `--auto-compact false` turns it off; `--auto-compact-window 01:00-05:00` keeps it to the night.
- **Idle connections are closed (#1037).** A connection that sends nothing for 60 seconds is closed; `--keep-alive-timeout` changes that (`0` keeps them open, as before). A map or OGC API request now stops after `--map-timeout` (60 s) for all its queries, and when its client goes away, with `503` (#878).
- **Error answers.** 4xx errors of the OGC API and the REST API are `application/problem+json` (RFC 9457), with the old text in `detail` (#659). A misspelt `tt:` or `st:` function answers `400` with the nearest name (#723), where it matched nothing or answered `500`. Any other unknown function is an error for each row, as in Fuseki: the query answers `200` with the value unbound, where it answered `500` (#897). A routing edge whose `?cost` or `?reverse_cost` is not a number answers `400` (#741), and a `pgr:vehicle` with no values for the rules is an error (#949), where both were skipped silently. A REST API page of more than 200,000 values answers `413` early (#884), and a full-text search past the query memory answers `400` naming the word (#934). SPARQL syntax errors and command-line errors are sentences now (#465, #804): a script that matched their old text should match the new.
- **Answers that change.** Check your updates and lifts for these:
  - `REPLACE` reads its replacement string as Jena and Fuseki do (#726): `$1x` is group 1 then `x`, `\$` and `\\` are a dollar and a backslash, and a lone `$` or a trailing `\` is an error.
  - A computed GeoSPARQL property of a feature without a default geometry (`geo:hasMetricArea`, `hasLength`, …) is one value, not one per geometry (#526).
  - GeoSPARQL tests, `geof:distance` and set operations across CRSs are computed (the second geometry is transformed into the first's CRS) instead of being an error (#525), so the nearest geometries on a dataset that mixes CRSs are the nearest (#520).
  - ETRS89 geometries (EPSG:4258, 4937) keep their CRS: `geof:getSRID` and function results say ETRS89, not WGS 84 (#524).
  - `<urn:x-arq:DefaultGraph>` names the stored default graph in queries, as in Jena (#706).
  - `geof:length`, `perimeter`, `area` and `size` with a unit answer in metres or kilometres (#786); the `st:` line functions measure a `MULTILINESTRING` as one line (#787); `ST_SnapToGrid` and `ST_ReducePrecision` keep Z and M (#783).
- **Map tiles.** From zoom 8 to 12 a tile sends one feature per pixel of those smaller than a pixel, by its number instead of its IRI, as below zoom 8; `tts:mergeBelow` on a node shape moves that zoom, `0` sends every feature (#597). The style's tile URL carries the data's version (`?v=`); a client that builds its own tile URLs adds its filters after it with `&`. Tiles asked with the current version are answered `Cache-Control: … max-age=3600, immutable` to callers who read every graph; `--tile-max-age 0` sends `no-cache` as before (#869).
- **Memory.** The map's facet indexes hold at most a quarter of the dataset's `maxMemory` or of `--memory-limit` (#809), the tile builds at most 1 GiB or a quarter of `maxMemory` (#633), an online compaction sorts within a quarter of them (#888), and spatial joins and text searches stay within the query memory (#811, #934). Under a memory quota the map's caches go before the query indexes (#583). If a map that worked before now answers `503`, raise `queryMemory` (or `--query-memory`).
- **Python.** `Engine.load` and `Engine.bulk_load` raise `SyntaxError` for a document that does not parse, where they raised `RuntimeError` (#968).

### What you can do now

- **Upgrade in place and roll back**: the server upgrades a dataset as it opens it, keeps a restore point, and `tripletrail store rollback` goes back (#517). See [upgrading and rolling back](docs/guide/13-production.md#upgrading-and-rolling-back).
- **Fail over by itself**: `--failover http://etcd:2379` with `--failover-name` and `--node-url` lets a cluster elect its leader; a replica takes over within a few seconds, fences the old leader, and the old leader comes back as a follower (#778, #779, #781, #782). See [high availability](docs/guide/14-high-availability.md) and [automatic failover](docs/server.md#automatic-failover).
- **Get the disk back from deleted terms**: `tripletrail disk-usage` counts the dead terms (#758), `tripletrail store compact` drops them offline (#759), `POST /$/compact/{ds}` online (#760), and the server does it by itself at idle moments. See [compaction](docs/guide/11-fuseki.md#compaction-and-syntax-checks).
- **Keep map tiles in browsers and CDNs**: tile URLs name the data's version, a tile with the current one is cacheable for an hour, and the Map page moves to new tiles after a write without a reload (#869). See [vector tiles](docs/server.md#vector-tiles).
- **Mix coordinate systems**: tests and distances across CRSs (#525), national CRS geometries 44 to 47 bytes smaller (#456), and a guide section on keeping a feature in several systems (#531). See [a feature in several coordinate systems](docs/guide/04-spatial.md#a-feature-in-several-coordinate-systems).
- **Route from the data**: `pgr:start_vid`, `pgr:end_vid`, `path:source` and `path:target` take a variable bound by the pattern, a `VALUES` block or a sub-select, also in an update and a SHACL rule (#785); the cost matrices take one set of vertices, as pgRouting's (#817). See [vertices from the data](docs/routing.md#vertices-from-the-data).
- **Let an AI agent find its way**: MCP `dataset_summary` and `example_queries` tools (#495). See [AI agents: MCP](docs/guide/10-maps-and-apis.md#ai-agents-mcp).
- **Find a feature by its code on the map**: `q=` searches the collection's text facets too (#820).
- **Run TripleTrail Enterprise without containers**: standalone enterprise binaries for Linux, macOS and Windows (enterprise#151). See [updates](docs/enterprise.md#updates).
- **See where a load spends its time** (`load step` lines, #730), **check SHACL 1.2 Core** conformance (#734), and **encrypt the data at rest** with the new guide section (#697, [encryption at rest](docs/guide/13-production.md#encryption-at-rest)).

### Performance

Map facets, filtered tiles and API pages answer in milliseconds on large datasets. On RINF's eight countries (4 cores): the facets of operational points in a polygon take 4 ms instead of 3.4 s, a map coloured by a facet 10 ms instead of `503`, OGC API items deep in a collection 0.06 s instead of 1.7 s and with a CQL2 spatial filter 0.03 s instead of 4 s, and a REST API page of 100 running tracks 0.14 s instead of 1.2 s. With entailment kept up to date, a point read's p95 under 1,000 users with 5 % writes is 0.9 ms instead of 97 ms. A restarted server has its spatial index ready at once (1.0 s instead of 4.5 s on 3M features), SHACL validation of RINF Norway takes 1.3 s instead of 3.0 s, row rules no longer slow down queries that do not touch what they hide, and large SELECT answers are written about twice as fast.

<details>
<summary>Every performance change (32)</summary>

- With entailment kept up to date (`serve --rdfs` or `--owl-rl`), reads no longer wait for
  writes (#1036). The server took writes on its `--threads` workers, where they waited for
  the writer lock behind each other, so a few slow entailing writes held every worker and
  reads queued behind them; writes now wait in a queue for write threads of their own, as
  many as the workers, and the kept entailment runs on half the cores. The first entailment (and any of 4,096 changes or more) is folded into
  the store at its commit instead of staying among the changes every read goes through, and
  reads take those changes a chunk at a time. Users suite, small size, 1,000 users with 5 %
  writes in a 4-core container with the load generator: point-read p95 97 ms → 0.9 ms with RDFS and 294 ms → 1.5 ms with OWL 2 RL
  (0.8 ms without inference). See [validation and reasoning](docs/validation-and-reasoning.md).
- A `UNION` after a `VALUES` block (`VALUES ?f { … } { ?a :p ?f . ?a :q* ?x } UNION { … }`)
  costs about the sum of its branches run alone with the same values (#987). The id executor
  looked each branch up from the block's rows, but a branch that is a join, of triples and a
  property path, was evaluated over the whole store first; it now starts from those values
  too. 26 branches with `^:p/:q*` paths on 1.4M triples (development build): no matching
  value 260 ms → 3 ms, one value 345 ms → 275 ms, the sum of its branches 268 ms.
- An update that deletes many quads (`DELETE … WHERE`, `DELETE DATA`, `CLEAR`, `DROP`, a Graph
  Store Protocol `PUT`) looks their terms up and checks them in the store on every core, as an
  insert does, not one by one (#966). Deleting 50,000 whole subjects (550,000 quads) from a
  5.5M-quad store on disk, 4 cores: the lookups 1.43 s → 0.37 s, the commit's "changes and
  term lookups" step 2.36 s → 1.19 s, of which the WHERE takes 0.8 s.
- A query whose patterns sit in `GRAPH ?g { … }` no longer looks a triple up by the graph alone
  (#970): the planner linked every pattern through `?g`, so a long property path such as
  `?ref era:includes/rdf:rest*/rdf:first/(era:startsAt|era:endsAt)/era:hasTopoCoordinate/era:onLinearElement ?e`
  read every `era:includes` triple of the graph for each row, alone or in a `UNION`. It now
  joins by subjects and objects first, as it does in a named graph. On 40 graphs (6.6 million
  quads), that path filtered to two graphs takes 0.32 s; it ran for more than 2 minutes.
- Small queries cost less fixed time per request (#971). A query goes to the pool thread that
  ran the last one, on a warm core, rather than to the one asleep longest; the SPARQL parser and
  its custom aggregates are built once rather than per query; and `NOW()` reads the local time
  zone only when a query calls it. Server CPU for `ASK {}` over keep-alive HTTP went from
  94-104 µs to 68-74 µs, and its median latency from 0.17 to 0.14 ms (4 cores).
- A numeric range FILTER whose bound is arithmetic on constants (`?l <= 1234 + 5`, as a client
  builds it from a parameter) is answered from the value-ordered index, as a bound written as one
  number is (#965). It was evaluated row by row over the whole predicate. On 1M assets, about
  1,000 rows by length with their code and name went from 97 ms to 2.4-3.3 ms, as fast as the
  subquery form, also after 5,000 small writes. See [the library](docs/library.md).
- The map's facets under an `area` given as a geometry (WKT or an IRI) are counted in the
  collection's facet index, from the features' boxes and geometries, with no query (#879), and
  under any other filter (`q`, a facet's) the features without a geometry are read once for the
  data version rather than for each request. RINF's eight countries (warmed map, 4 cores):
  operational points in a polygon 4 ms instead of 3.4 s, running tracks within 2 km of a point
  10 ms instead of 8.9 s, `q=brussel` on the running tracks 23 ms instead of 1.6 s, with the
  same answers. See [vector tiles](docs/server.md#vector-tiles).
- OGC API Features items with a CQL2 spatial filter on a literal geometry
  (`S_INTERSECTS(geometry, BBOX(…))`, `S_WITHIN(geometry, POLYGON(…))`, …, but not
  `S_DISJOINT`), or with `area=` WKT and a `rel` other than `disjoint` and `dwithin`, read
  their candidates from the spatial index as `bbox` does and test the relation on those
  (#881). On RINF's eight countries, running tracks in a box: CQL2 from 4 s to 0.03 s,
  `area=…&rel=within` from 8.6 s to 0.06 s, as quick as `bbox`, with the same features. See
  [OGC API – Features](docs/server.md).
- A map tile drawn from the facet index no longer runs the exact intersection test for a
  feature whose box lies inside the tile (#871): every such feature meets it. On RINF's eight
  countries (4 cores, warmed, uncached), z5 to z7 tiles took 5 to 10 % less on average, with
  the same bytes.
- OGC API Features items pages without filters are as quick deep in a collection as at its
  start (#882): from `offset=1000` on, a page is a slice of the collection's features in the
  store's order, read once per data version and kept, rather than skipping to the offset.
  `running-track` items at `offset=250000` on RINF's eight countries went from 1.7 s to
  0.06 s, so following `next` links through a whole collection no longer takes quadratic
  time. Collections of more than 1,000,000 features page as before. See
  [OGC API – Features](docs/server.md).
- The spatial index a caller under row rules reads is the shared one when the rules hide no
  geometry that only hidden quads have, and otherwise leaves out only those (#925): the
  geometries the filter can lose are known from its hidden quads, instead of each geometry in
  the index being looked up again. On the bench `large` dataset (712,000 geometries), a
  restricted caller's first OGC API items request with a `bbox` takes 0.40 to 0.45 s after a start
  (was 1.8 s). See [row rules](docs/enterprise.md).
- `ORDER BY ?v LIMIT k` over a numeric predicate under row rules reads the predicate's
  value-ordered column, as it does for a caller without them (#924): the rows are joined from
  the best values through the caller's view, and more values are taken while too few rows
  are seen. On the bench `large` dataset, the top 10 net linear elements by length took
  0.3 ms for a caller under row rules (was 19.5 ms; 0.6 ms without rules), with the same rows. See
  [row rules](docs/enterprise.md).
- Row rules (TripleTrail Enterprise) no longer slow down queries that do not touch what they
  hide (#889). A query under row rules is answered by the id executor, as one without them
  is; the counts of each predicate are the store's less the hidden quads, and those of each
  class are kept per store version; a restricted caller's data profile, which its map is made
  from, counts the classes on ids instead of reading every `rdf:type` quad; and the row rules
  of the API keys a policy with row rules names are computed at start, as those of groups
  are. The map's queries for features without a geometry, and for the instances a later
  geometry path is needed for, are ordered, so the id executor answers them (0.1 s instead of
  1.5 s on 406,000 net relations), for every caller. On the bench `large` dataset (10.5
  million triples) with a caller who may not see half of the signals and some tracks, a star
  join over 406,000 net relations takes as long as for a caller without rules (0.34 s, was
  2.0 s), the counts by class and by predicate take under 1 ms (were 130 and 550 ms), and
  that caller's first `tiles/facets/Signal` request after a start takes 0.42 s (was 4.2 s).
  See [row rules](docs/enterprise.md).
- REST API pages and GraphQL lists read their records' keys with a few patterns rather than
  one per key (#883): the keys of one predicate from all of a record's predicates at once, the
  keys of two predicates once per first predicate, and the other keys each on their own.
  GraphQL reads only the keys a query selects. On RINF's eight countries (about 195 keys a
  running track), `running-track?limit=100` went from 1.2 s to 0.14 s, `limit=1000` from
  10 s to 0.44 s, and `operational-point?f=csv&limit=2000` takes 0.2 s; the GraphQL list of
  1,000 running tracks with `id label` went from 10 s to 0.06 s. The answers are unchanged.
  See [the REST API](docs/server.md).
- An online compaction (`POST /$/compact/{ds}`, and the automatic one) sorts its quads within
  a quarter of the dataset's `maxMemory`, of `--memory-limit`, or of the machine's memory
  without either, and on disk past it (#888). It sorted every quad in memory when no
  `--memory-limit` was set, the default: 2.5 GB more heap for RINF's eight countries. Under
  `--memory-limit 2G` it now takes 334 MB more, in 16.5 s. See
  [online compaction](docs/store.md).
- The REST API refuses a page with more than 200,000 values early (#884): it counts the
  values of the first 100 records, then 1,000 at a time, and answers `413` once the count
  passes the cap or the first records show the page would hold more than 1.5 times it, with a
  `limit` that fits. `running-track?limit=10000` on RINF's eight countries is refused in 0.9 s
  instead of 54 s. See [the REST API](docs/server.md).
- The map's "select by location" (`area=layer:{id}`) is joined in the server (#877): both
  layers' geometries are read, each way of their shapes on its own, the other layer's boxes
  (widened by `dist`) go into a grid, and the exact test runs on the pairs whose boxes meet.
  One spatial join in SPARQL tested every pair when the geometry paths have alternatives, as a
  shape pack's do, and did not finish on RINF. The facets of RINF's operational points within
  500 m of a tunnel (8 countries): 0.86 s after a start and 0.23 s again, the same 1,872
  features. The matching features are kept for the store's version. The join ends at the
  request's timeout with `503`, and a side holds at most 256 MB of terms (or half of the
  request's query memory); past that the SPARQL join runs. See [vector
  tiles](docs/server.md#vector-tiles).
- A map coloured by a facet (`color=`) and `bins=`, without a filter, are counted in the collection's facet index once the map is warmed (#880). Only the facets they give classes to are counted again, and the rest comes from the counts kept for the data, so no query runs. Their queries over a large collection ran out of query memory and answered `503`. On RINF's eight countries (289,389 running tracks, 4 cores): `running-track?color=maximumPermittedSpeed` answers in 10 ms (p95 37 ms) instead of `503` after 6.6 s; `?bins=6` in 94 ms (p95 115 ms) instead of `503` after 7.2 s; `section-of-line?color=lengthOfSectionOfLine` in 4 ms instead of 10.6 s; `operational-point?color=opType` in 1 ms instead of 268 ms. Answers are unchanged. With a filter, the features it keeps are found with their query, as before. See [vector tiles](docs/server.md#vector-tiles).
- Map tiles with `graph=` or `bbox=` (alone, together, or beside `q` and facet filters) are
  drawn from the warmed facet index with no query (#868): the index also holds the named graphs
  each feature has triples in, kept up to date after writes, and tests a box on the features'
  boxes and geometries. On RINF's eight countries (4 cores, first request), tiles with one
  `graph` took 2.0 / 12.6 ms (p50 / p95) at z6 and 2.2 / 4.0 ms at z12, instead of 61 / 931 ms
  and 21 / 115 ms, with the same bytes; the warm-up took as long as before (242 s). `area`,
  `datetime` and callers limited to some graphs keep the query. See
  [vector tiles](docs/server.md).
- Low-zoom map tiles cost less CPU (#871): a feature's geometry is moved to Web Mercator in the
  same pass that maps it to tile units, with no copy in between, and the features drawn on the
  same pixels are found by their coordinates instead of their text. On RINF's eight countries
  (4 cores, warmed, uncached), the heaviest z5 and z6 tiles took 24 to 33 ms instead of 32 to
  46 ms, with the same bytes.
- A map's tiles share their request's facet filters (#871): a tile request made the filters of
  each layer again, about 0.4 ms of a light tile on RINF's 31 collections. They are now kept
  for the next tiles of the same query (16 queries), unless they read the tile or the data
  (`area`, `bbox`, `q`) or the caller is limited to some graphs or rows. On RINF's eight
  countries (4 cores, warmed, uncached), the median tile took 0.2 to 0.6 ms less at most
  zooms, with the same bytes.
- SHACL validation on the tripletrail store reads the data by term ids (#711): focus nodes,
  paths, `sh:class`, `sh:hasValue`, `sh:in`, `sh:nodeKind`, counts, `sh:equals`,
  `sh:disjoint`, `sh:closed`, the shape-based constraints and `sh:datatype` of IRIs, strings
  and inline numbers compare ids, and values are decoded only for the constraints that read
  their text or value and for the results. The ERA's RINF shapes without SPARQL constraints on
  the RINF data of Norway (1.7 million triples, 408 shapes): 1.3 s instead of 3.0 s, the same
  report; with their SPARQL constraints 10.4 s instead of 11.8 s. See [SHACL
  validation](docs/validation-and-reasoning.md#shacl-validation).
- A row filter's hidden resources are gathered in time linear in their number of 65,536-id
  chunks (enterprise#145): each new chunk rebuilt the filter's whole directory of chunks, so
  hidden ids spread over 80,000 chunks (billions of term ids) took about 10 s. Now they take
  10 to 21 ms. Chunks far apart are found through a hash map instead of a binary search.
  Lookups are as fast as before.
- Under row rules, a scan of a triple pattern the caller's filter hides nothing of reads its
  quads without testing each against the filter (enterprise #144): known from the filter (a
  hidden property while another is read) or, for a pattern of 1,024 to 262,144 quads, from its
  count through the filter, made once per store version. labels-text on the access-cost
  micro-benchmark under one `sg:visibleIf` rule on offers: 1.16 times the open build's time
  instead of 1.56 (local, interleaved). See [row-level policies](docs/enterprise.md#row-level-policies).
- A count of one triple pattern under row rules keeps its shortcut (enterprise #140): it is
  read from the store's counts when the caller's row filter cannot hide any of its quads, and
  otherwise counted once per store version and filter, then kept. `SELECT (COUNT(*) AS ?n)
  WHERE { ?o a ex:Offer }` over 200,000 offers: 0.06 ms with half of them hidden and 0.04 ms
  with a hidden property, instead of 4.9 and 4.2 ms (0.03 ms without rules). See [row-level
  policies](docs/enterprise.md#row-level-policies).
- An "own records" row rule (`sh:hasValue sg:requestingAgent`) takes memory per agent for that
  agent's own resources only (enterprise#139): each agent's filter kept a mask as wide as the
  shared set of hidden targets. Now it keeps a bit per 64 targets and the words that hold its
  own resources. With 200,000 offers and 1,000 agents, the filters take 32 MB instead of
  1.23 GB (32 kB per agent instead of 1.23 MB), the server's memory after every agent's first
  query is 500 MB instead of 785 MB, and queries are as fast.
- `tripletrail load` reads N-Triples and N-Quads from a pipe as fast as from a file (#775): a
  pipe gives at most 64 KB a read, and each such read cost about 2 ms, so a load from
  `zcat … |` or a named pipe took 4.5 times as long. The loader now reads into a block it zeroed
  once, and parses each block while it reads the next. 25M triples: 17.2 s from a named pipe,
  16.4 s from the file. The `read/input` load step overlaps `read/parse` now.
- Row filters hold the resources they hide in chunks of ids, 2 bytes an id or a bit each in a
  dense chunk, rather than two hash sets of 16 bytes a slot (enterprise #138), and one set
  serves for subjects and references when every resource is hidden with its references. A
  `sg:visibleIf` rule hiding half of 200,000 offers takes 281 kB instead of 3.67 MB: 0.67 bytes
  per resource of the data instead of 8.74, with queries as fast.
- Large SELECT answers are written faster (#722): a `LIMIT` (and `OFFSET`) without an `ORDER BY`
  over one triple pattern, the shape of an export read page by page, is answered from the ids,
  and answers on ids are written in parallel batches. 500,000 rows of `?s ?p ?o` take 2.3 times
  less time in TSV, 2.8 in CSV and 1.9 in SPARQL JSON, with the same bytes.
- Map tiles stay quick right after a write (#870, part 1): until the warm-up has brought a
  collection's facet index up to date, its tiles are drawn from the index of the data before
  the write instead of with a query per layer (not kept, no `ETag`), and tiles drawn once the
  index is up to date are kept, filtered ones too, also before the collections are made
  again, for callers who read every graph. A small write shows in the tiles a few seconds
  late; one the index cannot follow, once the warm-up ends.
- After a start, the warm-up makes the facet indexes of the collections drawn up to zoom 5
  first, for at most a minute, before it counts facets (#870), and the others after the counts
  lowest `tts:minZoom` first rather than by name. Tiles of those collections asked in the
  first minutes of a start take fewer queries.
- A transitive path whose two ends the rows bind, such as `VALUES (?s ?o) { (ex:a ex:b) } ?s ex:partOf+ ?o` or a hierarchy check after a join, stops at each row's end instead of walking the whole closure and joining on the end afterwards (#729). The pairs are searched level by level, on ids, from the side with fewer distinct values. A start is dropped once all its ends are reached. A pair the search cannot settle within its share of the lookups is searched again from its end, which settles an end that cannot be reached from the start, such as a chain's first node. Pairs too far apart both ways get the closure from their starts, read once, as before. `*` (equal ends), cycles and named graphs give the evaluator's rows. Measured on a 300,000-edge chain (release build, 4 cores, best of 5): `VALUES (?s ?o) {(ex:n0 ex:n5)} ?s ex:next+ ?o` takes 0.06 ms instead of 94 ms, two pairs take 0.10 ms instead of 104 ms, and the issue's join (`?s ex:side ?x . ?s ex:next/ex:next ?o . ?s ex:next+ ?o` from three starts) takes 0.09 ms instead of 140 ms. A pair the chain does not link, `(ex:n5 ex:n0)`, takes 8 ms instead of 66 ms. A pair 5,000 steps apart takes 66 ms, as before, and so does a join that binds both ends in many rows (15,000 starts: 583 ms against 571 ms), which keeps the closure from its starts. For `*`, a constant start matches itself even when it is no node of the graph, as in the evaluator.

</details>

### Added

- Python: `Engine.load` and `Engine.bulk_load` take `lenient=`, as pyoxigraph's, and a
  document that does not parse raises `SyntaxError` there instead of `RuntimeError` (#968).
  `Engine.flush()` (nothing to do: each write is in the log on disk) and `Engine.optimize()`
  (a checkpoint) exist, and `Store.read_only(path)` opens a store read-only, as in pyoxigraph;
  `engine.read_only` still says whether an engine was opened so (#969).
- Map tile URLs name the data they show (#869, part 1): `/{ds}/tiles/style.json` gives the
  dataset's tile version as `metadata."tripletrail:tileVersion"` and in its tile URL
  (`…/{z}/{x}/{y}.mvt?v={token}`), `GET /{ds}/tiles/version` answers the current one (with a
  tag, for a cheap `304`), and the map's style, facets and search answers carry it in a
  `TripleTrail-Tile-Version` header. A write, a shapes change, a restart or a reload of the
  access configuration gives a new token. `v` is not a filter; a client that builds its own
  tile URLs adds its filters after it with `&`. See [vector tiles](docs/server.md#vector-tiles).
- Browsers and CDNs keep map tiles (#869, part 2): a tile asked with the current tile version
  is answered `Cache-Control: public, max-age=3600, immutable` to an anonymous caller (a CDN
  or proxy in front keeps it too) and `private, max-age=3600, immutable` to a signed-in one who
  reads everything, so a screen of tiles seen before costs no request. A write gives new URLs,
  so a kept tile never shows older data. Tiles without the version or with an older one, and
  every tile of a caller limited to some graphs or rows, are asked again each time, as before.
  `--tile-max-age` (`TRIPLETRAIL_TILE_MAX_AGE`) sets the lifetime; `0` sends `no-cache` on
  every tile. See [vector tiles](docs/server.md#vector-tiles).
- The Map page follows the data (#869, part 3): it asks `/{ds}/tiles/version` every 30
  seconds while it is visible and when it shows again, takes the version the facets and search
  answers carry, and on a new one moves its tiles to it, so a write shows without a reload and
  without waiting for the tiles the browser keeps to expire.
- TripleTrail Enterprise comes as standalone binaries too, for Linux (x86_64, aarch64), macOS (aarch64, x86_64) and Windows (x86_64), next to its image (enterprise#151). Each enterprise release is published in the public repository [tripletrail-enterprise-releases](https://github.com/Matdata-eu/tripletrail-enterprise-releases/releases), with `SHA256SUMS` and a cosign signature for every file. Without a licence a binary runs as the open edition, as the image does. See [updates](docs/enterprise.md#updates).
- MCP discovery (#495): `dataset_summary` (title, description and licence from the catalog, triple count, vocabularies, classes and properties with their counts, under the caller's graphs and rows) and `example_queries` (the dataset's `--examples`) tools, and `initialize` instructions that tell an agent where to start on a dataset it doesn't know. The six existing tools are unchanged.
- Routing and path parameters take vertices from the data (#785): `pgr:start_vid`, `pgr:end_vid` (and `pgr:root_vid`), `path:source` and `path:target` take a variable bound by the pattern before the `SERVICE`, also in the `WHERE` of an `INSERT`/`DELETE` (up to 10,000 distinct rows of the variables the two share, handed over by the engine), by a `VALUES` block inside it, or by a sub-select inside it that projects the variable. The search runs once for all the values; every answer row binds the variable to its own vertex and joins back to the row it came from, and two variables are taken as pairs, not every combination: each start is searched with only its own ends. In an `sh:SPARQLRule`, `pgr:start_vid $this` routes from each focus node. A variable that nothing binds answers an error that says how to bind it. See [vertices from the data](docs/routing.md#vertices-from-the-data).
- Chaos tests of automatic failover (#782, the fifth part of #14), in a CI job of their own (`chaos`): three `tripletrail serve` processes against etcd, with a TCP proxy in the test that cuts members off. A kill -9 of the leader (writes resume within 10 s, and no write answered `200` is lost), a leader cut off from the others and from etcd, or from etcd alone (it stops taking writes before another member starts), and a follower whose disk is full (the leader goes on, and the follower catches up once there is room). They run with `TRIPLETRAIL_TEST_ETCD` (and `TRIPLETRAIL_TEST_SMALL_DIR` for the full disk); see [CONTRIBUTING.md](CONTRIBUTING.md).
- `POST /$/compact/{ds}` now also compacts the dictionary of a dataset on disk while it serves (#760, part 1): the terms no quad uses any more are dropped, as `tripletrail store compact` drops them offline. The compacted data is built from a snapshot without holding up reads or writes, caught up with the writes made meanwhile, and swapped in as the next checkpoint. At that cutover, writes wait, and queries to the dataset wait for at most 250 ms while the last running ones end plus the time the switch takes; a slow query is waited for (10 s at most, then the compaction gives up) without holding other queries back. Health probes, metrics and the web UI never wait. The spatial index, routing graphs and cached results are built again, so the first queries that use them afterwards are slower. The task's message says what it did. `Engine::compact` and `Store::compact_online` do the same for library users. See [the store](docs/store.md).
- The map's `q` (on `/tiles/features`, the tiles and the facets) searches a collection's `tts:Facet-Text` values too (#820): a code such as a uopid finds its feature without `--text-properties`. The full-text index covers the last property of each text facet's path in the dataset's own shape set or shape pack (not in the shapes generated from the data, whose facets depend on every graph), and a facet on a longer path, such as `( era:referenceBorderPoint era:borderPointId )`, is searched at its end (that property's literals only, not the other literals of the node there). A new shape set changes what is searched without a restart. A facet with a `tts:select`, or whose path ends in an inverse, alternative or repeated step, is not searched by `q`. Since those properties join the full-text index, `tt:search` finds their literals too. See [vector tiles](docs/server.md#vector-tiles).
- An old leader rejoins a `--failover` cluster as a follower (#781, the fourth part of automatic failover #14, decision record 0012). A member that serves its dataset without the lease and finds another member holding it at a higher epoch takes no writes and follows that member: from its own data when the new leader was promoted where its log ends, otherwise from a new base, so the writes it took past the promotion (never acknowledged) are dropped. It stays a follower when it starts again with the same command line. The guide has a new chapter, [High availability](docs/guide/14-high-availability.md): a cluster of three with Docker Compose and one etcd, what a write answers when the cluster cannot keep it safe, stale reads and `TripleTrail-Min-Version`.
- `tripletrail store compact --location DIR [--dataset ds]` rewrites a dataset no server has open with only the terms its quads still use (#759), as `tdb2.tdbcompact` does for TDB2. The dictionary only grows, so terms that deletes left behind stayed on disk. The command writes the next checkpoint with the live terms and every index sorted again (`--memory-limit` as for `load`). The answers are the same, and a crash leaves the dataset as it was. After 1M triples and 10 rounds each replacing a tenth of them, `dict*.bin` goes from 124.5 MB to 71.2 MB and `geoms*.bin` from 20.0 MB to 10.0 MB, the sizes of a fresh load of the same quads, in 0.7 s. Term ids change, and the saved spatial index is built again. The kept keys are streamed to disk, so the heap holds a bit per term besides the sort. A dataset whose files an older release wrote is refused (run `tripletrail store upgrade` first, which keeps a restore point). Running inside the server comes with #760. See [the store](docs/store.md) and [Fuseki's compaction](docs/guide/11-fuseki.md#compaction-and-syntax-checks).
- Automatic failover with a lease in etcd (#779, decision record 0012). `--failover http://etcd:2379`, `--failover-name` and `--node-url` make the servers of a cluster elect the leader of each `--follow` dataset themselves: when the leader goes away, a replica takes over within a few seconds. The members' lists (`--node-url` and the `--follow` URLs) must match, or a member refuses to start. A replica runs for leader only while the lease is free, when it reaches at least `members - --sync-replicas` members and none of them is further along (holds data of a newer leader, `appliedEpoch`, or of the same leader further on its timeline). It then takes the lease (an etcd key bound to an etcd lease, through etcd's JSON gateway, with the epoch kept beside it) and is promoted at that epoch. The leader gives the lease up when it stops. Under `--failover`, `--sync-replicas` must be 1 or more and writes never stop waiting for replicas: a write that too few hold within `--sync-timeout` answers `503`. A leader takes no writes, and serves no log or base, until it holds the lease; a promotion by hand answers `409`. `/$/replication/{name}` shows the member's view under `failover`, and a follower's position under `following`. The first leader of a new cluster is the member started with `--dataset NAME` beside its `--follow NAME=…`. An old leader that comes back does not follow the new one yet (#781). See [automatic failover](docs/server.md#automatic-failover).
- A promoted replica fences the old leader (#778, the first part of automatic failover #14, decision record 0012). Every leader has an epoch, which a promotion raises above every epoch the copy has seen and keeps in an `EPOCH` file in its directory and in its `HISTORY` entry. `/$/replication/{name}`, `/log` and `/base` give it in `X-TripleTrail-Epoch` (and `epoch` in the status). A replica keeps the highest epoch it has seen in its `NAME.replica` and its status, and refuses to read from a leader with a lower one, so an old leader that comes back cannot get a write held by a replica that has read from the new one. For the failover to come: a leader that holds a lease (`Handle::fence`, with a `LeaseBackend`; a test backend only for now) takes writes only before its deadline (its last renew sent, plus the time to live, minus a margin); past it, writes and `/$/role/{name}` answer `503` (`lease-expired`), the wait for `--sync-replicas` ends at the deadline, and a write answered after it is not acknowledged (`503`). Without a lease and without a promotion, nothing changes. **Format:** a new file, `EPOCH`, which older releases ignore. See [read replicas](docs/server.md#read-replicas) and [docs/store-formats.md](docs/store-formats.md).
- `tripletrail load` says where a bulk load spent its time (#730): when a file is loaded, a `load step` line for each step (`read`, `sort`, `write`, `entail`) with its wall time and the process's peak memory so far, each followed by the time its parts kept a thread busy (`read/parse`, `read/add terms`, `sort/posg`, `write/dict-0.bin`...). `Store::load_steps()` gives the same to code. See [where the time went](docs/guide/03-data.md#a-dataset-on-disk) and [docs/store.md](docs/store.md#where-a-bulk-load-spends-its-time-730).
- The Access page marks the policy terms only TripleTrail enforces, not the sparql-guard proxy (enterprise#120): the write terms `sg:editableIf`, `sg:writeAllGraphs` and `sg:writeGraph`, which the proxy loads and ignores, as it only reads. *Edit only when* and the rules in force that use it get a **TripleTrail only** mark, which opens to the reason. The shapes are plain SHACL that the proxy reads too, transitive paths included. One list, `crates/tripletrail-server/ui/native-terms.json`, serves the page and the server, and `GET /$/access/datasets/{ds}/shapes` gives it as `nativeTerms`. An opt-in test loads every read-only rule of sparql-guard's examples, as the builder writes them, in the proxy (`SPARQL_GUARD_CLI`). TripleTrail Enterprise. See [policies the sparql-guard proxy also enforces](docs/guide/12-access-control.md#policies-the-sparql-guard-proxy-also-enforces).
- `tripletrail disk-usage` reports the dead terms of a dataset (#758): the dictionary's IRIs and literals that no quad uses any more, how many there are, their share, and the bytes of their keys and saved geometries (`deadTerms` in `--json`). The dictionary only grows, so a dataset that keeps replacing values grows by them: in the new reproduction `cargo run --release -p tripletrail-store --example dict_churn`, replacing every literal of 1 million triples once, a tenth per round, takes the store from 124 MB to 203 MB, with a third of its terms dead. Reclaiming them is #757's next phase.
- The row rule builder of the Access page has "any of" groups (enterprise#119): next to the conditions that must all hold, **Add an "any of" group** adds conditions of which one or more must hold, written as `sh:or ( [ sh:property … ] … )` as sparql-guard's examples write them. A rule already saved opens in the builder (**Edit** beside it, or **Open in the builder** after picking its shape) with its class, conditions and groups, and saving rewrites that shape; a shape with more than the builder knows (a label, `sh:minCount 2`, a language-tagged value) stays Turtle only. `GET /$/access/datasets/{ds}/shapes` gives each shape's builder fields as `form` (`null` for those). Every row rule of sparql-guard's examples can be built, and the builder's Turtle is checked to be the same graph as each. TripleTrail Enterprise. See [rows hidden from some callers](docs/guide/12-access-control.md#rows-hidden-from-some-callers) and [docs/server.md](docs/server.md).
- The guide's production chapter has a section on [encryption at rest](docs/guide/13-production.md#encryption-at-rest) (#697): every place TripleTrail writes data or query text (the datasets, `--backup-dir`, `--wal-archive`, workspaces, the temporary directory, the slow query and audit logs), how to put them on an encrypted volume (LUKS, encrypted cloud disks, BitLocker, Docker and Kubernetes volumes), and why that costs queries almost nothing. TripleTrail does not encrypt its files itself. [docs/security.md](docs/security.md) points to it.
- A spatial index save still running when an engine goes is waited for (#707): the last clone of an engine waits for it (at most two minutes, logged past a second), so a command such as `tripletrail query` that builds the index and exits leaves the saved file whole instead of none, and the save holds the store until it is written, so a second open never finds it half done. Deleting a dataset with its files, and stopping a server, during a save answer as before. See [docs/spatial-index.md](docs/spatial-index.md).
- The spatial index is saved with each checkpoint, and a store opened again maps it instead of building the index (#491): a server that restarts on an unchanged dataset has its index ready at once, and the index's trees and slots stay in the page cache rather than on the heap. Measured on 3M synthetic features (2.1M CRS84 points, 600k small CRS84 polygons, 300k Lambert 72 points; release build, a 90 MB index file): the server's index is ready 1.0 s after start instead of 4.5 s, its anonymous memory after the first window query is 439 MB instead of 559 to 569 MB, the index's share in `/$/stats` drops by the file's size (103 MB instead of 194 MB, the rest being literals the queries read), and warm windows (130 to 153 ms against 136 to 160 ms) and 10-nearest queries (5.8 to 6.2 ms against 6.0 to 6.4 ms) take the same time. Each checkpoint saves the index when it holds exactly the checkpoint's quads, on a thread of its own after the checkpoint (which takes the same time as before), and only names the last file again when no write changed the index; an index built on a store with an empty log is saved at once. The file is used only for the checkpoint, timeline, indexed predicates and transform version it was saved for, and only whole (it ends with a CRC-32); otherwise the index is built as before. Stores opened read-only and Oxigraph's store build it as before. **Format:** new files, caches that older releases leave alone: `spatial-<generation>-<timeline>.idx` (`OXGSSPX1`) in the store's directory, and `spatial.key` (`OXGSSPK1`) in the checkpoint's. `Engine::wait_for_saved_index` waits for a save, as a server that stops does. A restore point of an upgrade (#517) leaves the checkpoint's `spatial.key` out, and `store info` does not read it, so an upgrade of an open dataset never meets a save half done (#748); after a rollback the index is built again. See [docs/spatial-index.md](docs/spatial-index.md#saved-with-the-checkpoint-491) and [docs/store-formats.md](docs/store-formats.md).
- Every geometry in a projected CRS (Lambert 72, UTM, the CRS table's and any EPSG CRS TripleTrail transforms) gets a box in the lon/lat index frame in its checkpoint's geometries file (#522, decision record 0011): four `f32` rounded outward, from its vertices with edges densified to at most a kilometre (10 m past 80 degrees of latitude), padded by 1e-6 degree (1e-4 more on a pole's side), for short geometries too. None for a geometry whose transform fails or that spans more than 180 degrees. `Snapshot::geometry_frame_box` reads it (computed when not saved), for the index and joins to use next (#669). The file records the version of the transformations (`tripletrail_geo::TRANSFORM_VERSION`, pinned by a test that hashes the CRS definitions); another version's frame boxes are ignored and written again at the next checkpoint. **Format:** inside `OXGSGEO4`, which no release wrote yet; a geometries file written by main between #456 and this change is parsed again from the keys. Output is unchanged byte for byte. See [docs/store-formats.md](docs/store-formats.md).
- The guide's spatial chapter shows how to keep a feature in several coordinate systems (#531): the surveyed original as `geo:hasDefaultGeometry`, with its `geo:hasMetricSpatialAccuracy`, and a CRS84 copy made from it with `geof:transform` and marked `prov:wasDerivedFrom`. It also says why ETRS89 or a national grid, not WGS 84, is the system to archive in, and how queries that mix systems behave.
- A memory budget for the tile builds of a dataset (#633): what they keep of the geometries they read and draw, the WKT of the features a query's rows give (taken as the rows are read) and about 48 bytes a point of each geometry drawn, is at most 1 GiB at once, or a quarter of the dataset's `maxMemory` when that is less. The query's own working memory stays under the query limits. A tile that alone needs more is refused with `413` (zoom in, or give the class a `tts:minZoom`), and one asked for while other builds hold the rest gets `503`. Tiles under the budget are unchanged. See [vector tiles](docs/server.md#vector-tiles).
- The conformance runner also runs the W3C SHACL 1.2 Core test suite (#734), as a row of its own in [conformance](docs/conformance.md): 114 of its 173 tests pass (SHACL Core 1.0 stays 98/98, SHACL-SPARQL 22/22). The 59 failures are listed as known, so CI fails only on a change, and each group is an issue: list constraints (#725), lists of values for `sh:datatype`/`sh:nodeKind`/`sh:class` (#852), pair constraints with a path and `sh:subsetOf` (#853), `sh:rootClass`/`sh:singleLine`/`sh:someValue`/`sh:uniqueValuesFor` (#854), RDF 1.2 terms (#855), new targets and `sh:closed sh:ByTypes` (#856), severity and deactivation per constraint (#857), node expressions in Core (#858) and the proposed `sh:condition` (#859). The tests get IRIs `urn:x-shacl12-test:/…`, since the W3C names them like the SHACL 1.0 tests. CI reads w3c/data-shapes at `0d4b2d0bb12f`.
- A newer TripleTrail upgrades a dataset of an older one as `serve` opens it, and `tripletrail store rollback` goes back (#517). When `store info` would list steps for a read-write dataset, the server keeps a restore point, runs the steps of `store upgrade`, then serves the dataset, with `upgrade:` lines on standard error; a crash or a kill meanwhile leaves a dataset that opens, and the next start finishes the upgrade. The restore point is the dataset's checkpoint and log of before the upgrade, hard-linked into `pre-upgrade-<version>/` in its directory, so it takes almost no disk until later checkpoints replace those files; `store upgrade` and the admin upgrade task keep one too, and `store info` shows it (`restorePoint` in JSON). `store rollback` makes it current again, so that the older release opens the dataset; it says how many logged transactions and checkpoints written since the upgrade that drops, and changes nothing without `--force` when that is any. `store upgrade --finish` removes the restore point; the next upgrade replaces it. `serve --upgrade refuse` (`TRIPLETRAIL_UPGRADE`) stops instead and changes nothing, and `--upgrade manual` serves such a dataset as it is, as before. Read-only datasets and the other commands open datasets as they are. The Upgrade forward workflow now also has the latest release open its own dataset after this build upgraded it and rolled it back. See [upgrading and rolling back](docs/guide/13-production.md#upgrading-and-rolling-back) and [upgrading TripleTrail](docs/server.md#upgrading-tripletrail).
- The server compacts the dictionary of a read-write dataset on disk by itself (#760, part 2): at an idle moment it counts the terms no quad uses any more, and once a quarter of them are dead and they take 64 MB or more, it compacts the dataset online as `POST /$/compact/{ds}` does, one dataset at a time, and not when the disk lacks room. `--auto-compact false` turns it off; `--auto-compact-share`, `--auto-compact-bytes` and `--auto-compact-window` (for example `01:00-05:00`, in local time) change when it runs. `/$/stats/{name}` shows the last count (`deadTerms`) and the compactions, and `/$/metrics` has `tripletrail_compactions_total` and the rest. See [the server](docs/server.md#operations).

### Changed

- `serve --load`, `validate --data` and the other commands that load files on the way to their own work write the `load step` lines of #730 only for a file that took 10 seconds or more (#898): the README's three stations loaded with nine lines of `0.0 s, peak RSS 0.0 GB`. `tripletrail load` writes them for every file, as before. The warm-up's log says `map ready: 1 collection and its facets` for one collection. See [loading data](docs/guide/03-data.md).
- A misspelt TripleTrail function or property function now answers `400` with the nearest name TripleTrail defines (#723): `?s tt:serach "abc"` used to match nothing and answer an empty result, and `tt:cosin(…)` failed with a `500`; both now say "did you mean tt:search?" or "did you mean tt:cosine?". This covers the `tt:` and `st:` namespaces. A predicate in them that the data itself uses still matches, as do user-defined functions. See [the function matrix](docs/function-matrix.md#d-not-in-the-plan-added-since).
- A computed GeoSPARQL property of a feature without a default geometry (`?f geo:hasMetricArea ?a`, `hasLength`, `dimension`, …) is one value, not one per geometry (#526): a feature kept in Lambert 72 and CRS84 gave two areas. One of its geometries is picked: a source geometry before one with `prov:wasDerivedFrom`, then the smaller `geo:hasMetricSpatialAccuracy`, then the most coordinates, then the text of its literal. Relation triples (`?f geo:sfWithin ?z`) still hold through any of its geometries and answer the feature once. See [spatial functions](docs/spatial.md) and the guide's [A feature without a default geometry](docs/guide/04-spatial.md#a-feature-without-a-default-geometry).
- A SPARQL syntax error says what is wrong instead of listing the parser's character classes (#465), on `/query`, `/update`, the Query page and `tripletrail query` / `update`: `error at 1:22: unknown prefix foo: in foo:bar; declare it with PREFIX foo: <…>`, `the triple pattern ?x ?p needs an object after ?p`, `unknown keyword SELEC; a query starts with SELECT, CONSTRUCT, ASK or DESCRIBE`, `string not closed: add its closing "`, an IRI or `{` not closed, and a query sent as an update or the other way round. Otherwise it names the token the parser stopped at and the keywords it expected there, at that token's position: a keyword that does not match was reported where its length ended, so `ORDER ?x` pointed past `?x`.
- A slow spatial join on term ids also logs when its first side was read, and which side it was reading when its timeout cut it off (`cut off while reading side ?w2`), so a timeout before both sides are read says where its time went (#340).
- A `UNION` joined with a small `VALUES` block (at most 64 rows), such as the geometry ways of a page of features, is looked up from the block's rows instead of found over the whole store first (#746). The id rewrite leaves a part a small `VALUES` binds to the planner, and the id executor looks a union's branches and a filter's rows up from the rows joined before them, also on the right of `OPTIONAL` and `MINUS`. On 516,000 geometries, `VALUES ?f { 10 features }` joined with a way by `netReference` `UNION` a way by `hasGeometry` with `FILTER NOT EXISTS` takes 0.06 ms instead of 42.7 ms (release build). Same answers. `COUNT(*)` over a part with a `FILTER (NOT) EXISTS` joined with such a block starts from the block too (#770): 25 ms → 0.06 ms; other parts, such as a `UNION` of basic graph patterns, are still counted from the store's indexes.
- A routing function refuses an edge row whose bound `?cost` or `?reverse_cost` is not a number (#741), as pgRouting refuses a cost column that is not numeric: the query answers 400 `pgr: ?cost of edge <iri> is not a number ("…")` for the first such row. Such rows used to be skipped silently, so a cost taken from the wrong property (a label, say) answered an empty route, which looked like "no route". Unbound costs are still skipped, and literals of every XSD numeric type, and strings that read as numbers, are costs as before. See [docs/routing.md](docs/routing.md).
- `STRLEN` and the casts of text tests (`xsd:integer(STRENDS(?o, "a"))`) in a `BIND` and in sums run as fast as the same text tests in a `FILTER` (#720). A `BIND` of a number now takes the number kernels, which read the length from the dictionary instead of building a term for each row, on several cores. Sums, averages and filters over many rows read their rows' strings under one lock of the dictionary per chunk, not one per row, which had made them slower on four cores than on one. 66,074 plain labels, release build, 4 cores, warm, median of 21 runs: `BIND(STRLEN(?o) AS ?l)` then `COUNT(?l)` 16.0 → 3.2 ms, `SUM(STRLEN(?o))` 12.0 → 2.5 ms, `SUM(xsd:integer(STRENDS(?o, "a")))` 11.5 → 2.5 ms; `FILTER(STRENDS(?o, "a"))` takes 2.4 ms. Same answers.
- `MIN` and `MAX` over language-tagged strings (`SELECT (MIN(?o) AS ?m) { ?s rdfs:label ?o }`) read each label's tag from the dictionary instead of decoding the term (#719): 66,074 labels `@en`, 20.4 ms → 5.0 ms for `MIN` and 21.1 → 5.1 ms for `MAX` (plain strings 3.2 ms), same answers.
- Reads under row-level policies no longer wait for, or repeat, the compute of what the rules hide (enterprise #110, TripleTrail Enterprise). The hidden set of a set of rules is computed once however many requests need it at the same time. After a write, a read under row rules waits up to 25 ms for the hidden set of the new version of the data; when its compute takes longer, the read is answered from the previous version, with that version's hidden set, while the new one is computed once in the background, so it does not see the write yet (and never sees what its rules hide). The read starts the compute of its own rules at once, so a caller sees the write after about one compute of its own rules, however many other rule sets there are, and after about two while writes keep coming (one such compute per rule set runs at a time). A caller writing under row rules reads its own write. When the server attaches a dataset or reads its access configuration again, it computes the hidden sets of the anonymous caller and of each group of a policy with row rules in the background. On RINF (42.3 M triples) under 5 and 20 shapes, a caller's reads during the recompute after a 1,000-triple write take at most 27 to 28 ms instead of 110 to 205 ms. See [row rules](docs/server.md#dataset-access-with-policies).
- A zero-or-more or zero-or-one path between two variables, `?a ex:next* ?b` or `?a ex:next? ?b`, runs on term ids (#721): every node of the graph, read from the subject- and object-sorted indexes, matches itself, and the path's own pairs are added, instead of the evaluator reading every quad. On 3 million triples with an 800-edge chain, `SELECT (COUNT(*) AS ?n) WHERE { ?a ex:next* ?b }` takes 79 ms instead of 3.2 s, `ex:next?` 70 ms instead of 0.55 s, with the same answers. See [docs/store.md](docs/store.md).
- More graph-grant leak cases: the leak suite (`cargo test -p tripletrail-server --test leaks`) covers more graph grants, each with and without a union default graph, and asks queries with `GRAPH` patterns with the id executor and with the evaluator, which must answer alike.
- A checkpoint after geometry writes saves only the spatial index's changes, not the whole index (#702, decision record 0011's amendment): a delta file beside the last full one holds every change since it (geometries added and removed, and the slots added), and a store opens with the full file and that one delta. The full file is written again only once a tree packs itself again, when its changes pass an eighth of its entries. On 1M points, a checkpoint after one point written writes 208 to 400 bytes in 4 to 8 ms instead of the 30 MB file in 341 to 403 ms (release build). The delta is synced and renamed into place before the key that names it, and the older deltas go after; a damaged or missing delta builds the index again, as a damaged index file does. A write to an index opened from its file no longer copies the mapped slots onto the heap. **Format:** caches only, no break: new `spatial-<generation>-<timeline>.<n>.dlt` files (`OXGSSPD1`) in the store's directory, and `spatial.key` is `OXGSSPK2`; an older release ignores them and builds the index. See [docs/spatial-index.md](docs/spatial-index.md#saved-with-the-checkpoint-491) and [docs/store-formats.md](docs/store-formats.md).
- From zoom 8 to 12, a map tile sends one feature per screen pixel of those smaller than a pixel (every point, and lines and polygons that small), by its number instead of its IRI, as below zoom 8 (#597). Features a pixel or larger keep their IRI, and from zoom 13 every feature is sent. A node shape's new `tts:mergeBelow` moves that zoom for its collection (`0` sends every feature), and the style's layers say it as `tripletrail:completeFrom`. A layer with more than 200,000 features in one tile, drawn from its facet index, is thinned to one feature per pixel (or per two, four and so on) over the whole tile instead of refused with `413`; one read with its query (a filter the index does not answer, or before the warm-up) is still refused, as its rows come in no order. Counts, facets and `/tiles/features` do not change. On RINF's eight countries, the z9 tile over Paris goes from 5,857 features in 395 KB to 4,106 in 201 KB.
- The spatial index keeps one tree in the lon/lat frame for every geometry whose CRS transforms to CRS84 (#669, decision record 0011): a geographic geometry by its own box, a projected one by the frame box the store saves with the checkpoint (#522), each tagged with its source CRS. A test against a constant takes its box into the frame once (a distance across CRSs once per CRS, in the coordinates it is measured in), and a `geof:` relation joining geometries of several CRSs sweeps the saved frame boxes instead of transforming every geometry's box: on 90,000 Lambert 72 squares against 90,000 CRS84 points, `geof:sfIntersects` between the two classes takes 0.8 s instead of 5.9 s, and against every indexed geometry 1.6 s instead of 6.6 s (debug build); a window in Lambert 72 takes the same 6 to 11 ms. A join within one CRS, and a distance join, are swept in the geometries' own coordinates as before. A CRS with no transform keeps its own tree. Answers are unchanged. See [docs/spatial-index.md](docs/spatial-index.md#crss).
- The OGC API's and the REST API's errors (4xx) are `application/problem+json` (RFC 9457) instead of plain text (#659): `type`, `title`, `status` and `detail`, the message that was the text before. A client that showed the text shows `detail`. The REST API says "No class Nope" for a class it does not have (it said "dataset") and gives a missing record's id decoded, and the OGC API's definition lists the 404 of one feature. A 422 of a REST write keeps its `errors`.
- In a Records form, a reference typed as exactly one record's name, whatever its case, is taken as that record when you leave the box (#578), as in a combo box; it had to be picked from the list. A name several records share, or none, still asks you to pick one, and **Save** waits for the lookup.
- GeoSPARQL tests and distances between geometries in different CRSs are computed instead of being an error (#525). A `geof:` relation, `geof:distance` or set operation (`geof:intersection` and the others) transforms the second geometry into the first's CRS, as GeoSPARQL 1.1 asks, so a Belgian Lambert 72 parcel and a CRS84 point can be tested, and `geof:distance(?lambert72, ?crs84, uom:metre)` is measured in Lambert 72. Queries on a dataset that mixes CRSs can now return more rows: those pairs used to be filtered out. A CRS TripleTrail cannot transform is still an error, and the `st:` functions keep refusing two SRIDs, as PostGIS does. The spatial index answers the same: its constant filters, joins and nearest geometries look in the other CRSs' trees, so the answers match an explicit `geof:transform`. `serve --strict-crs` (`TRIPLETRAIL_STRICT_CRS`) keeps the old behaviour on every dataset, and in the library `Engine::with_strict_crs(true)` on one engine: the setting belongs to the engine and its clones, so two engines in one process can differ at the same time (#564; there is no process-wide `set_strict_crs`). See [docs/spatial.md](docs/spatial.md) and [docs/spatial-index.md](docs/spatial-index.md#crss).
- The OGC API's caches belong to their dataset too (#584, second step): the collections' extents, the collection lists of each reader, and the items pages' counts (`numberMatched`) are dropped with the dataset when it is deleted or replaced. Their limits (64 limited views' collection lists, 4,096 counts) now hold per dataset, where they were shared by all datasets.
- The map's facet indexes and the feature lists of `/tiles/features` belong to their dataset too (#584, third step): they are dropped with the dataset when it is deleted or replaced. The feature lists' limits (256 lists, 2M rows in all) now hold per dataset, where they were shared by all datasets.
- The boxes of the map's line ways (a line made from a feature's two ends) belong to their dataset too (#584, last step): they are dropped with the dataset when it is deleted or replaced. Their limits (128 MiB and 256 ways) now hold per dataset, where they were shared by all datasets.
- Geometries in common national CRSs take 44 to 47 bytes less each, and their large ones get a saved bounding box as CRS84's do (#456, decision record 0007). A geometry record now names its CRS in one byte for a fixed table of 33 CRSs (Belgian Lambert 72 and 2008, the ETRS89 and WGS 84 UTM zones 28N to 38N, Web Mercator, ETRS89-LAEA, RD New, British National Grid, Lambert-93, LV95, Austria Lambert, Poland CS92 and SWEREF99 TM), in five bytes for any other EPSG CRS, and by its full IRI only otherwise. A Lambert 72 point takes 18 bytes instead of 65. Only the IRI spelled `http://www.opengis.net/def/crs/EPSG/0/<n>` is shortened, so every literal is still answered exactly as it was loaded. Measured on 1M Lambert 72 polygons and 1M points: the dataset takes 315.7 MB instead of 366.7 MB on disk (WKT keys 112.2 MB instead of 200.2 MB, plus 37.0 MB of boxes), and a join of the points with the polygons (`geof:sfIntersects`) gives the same 48,432 pairs in 2.4 to 2.6 s instead of 2.6 to 3.2 s. **Format:** a dataset that keeps WKT literals in binary form (the default for new datasets) is written with dictionary format 8 or 9 (`OXGSDIC8`, `OXGSDIC9`), which TripleTrail 0.3.1 and earlier refuse as written by a newer TripleTrail: 0.3.1 and earlier cannot open a store once this build has written a checkpoint with any new term into it (every new dictionary piece of a dataset that keeps WKT in binary form is format 8 or 9, whether or not it holds a geometry), so keep a backup from before the upgrade to go back. Geometry files are format 4 (`OXGSGEO4`), which older versions skip, parsing the geometries again. Both files record the highest CRS tag they use, so that a CRS added to the table later makes only the stores that use it unreadable to older versions. Stores written by 0.1.0 to 0.3.1 open as before, and are written in the new formats as their pieces are rewritten; their geometries get the short tags when their keys are written again. **After upgrading the binary:** `tripletrail store info` lists such a store's dictionary and geometry files as older, and `tripletrail store upgrade` (or `POST /$/datasets/{name}/upgrade`) rewrites them with the short tags. Nothing breaks if you do not run it. A file's version tag goes on past 9 with `A` to `Z`, so the dictionary's next version (`OXGSDICA`) is refused by this build as newer, not as damaged. See [docs/store-formats.md](docs/store-formats.md).
- A write keeps the map tiles away from what it changed (#596): once the warm-up has brought a collection's facet index up to date from the write, its unfiltered tiles that meet none of the changed features' boxes (before and after the write) are kept for the new data, with the gzipped answer of that layer alone, and answer while the collections are made again. With 130,000 stations, the 64 z12 tiles over a dense area load in 0.15 s after a write elsewhere instead of 1.5 to 1.6 s (debug build). A write that makes the index whole, a change of the shapes, filtered tiles, a limited caller's tiles and the `all` answers still get new tiles. The log line after a change says how many tiles were kept. See [vector tiles](docs/server.md#vector-tiles).
- Under a memory quota, the map's caches of a dataset go before the indexes its queries run on (#583): the kept tiles, facet counts and labels, the kept feature lists, the facet indexes of limited views, then the full view's, each made again on request, and only then the full-text, spatial, vector and range indexes. The log names what went, and `quotaEvictions` counts it. A dataset keeps the facet indexes of at most 8 limited views (callers under row policies or graph grants), the one used least recently going first. See [operations](docs/server.md#operations).
- The OGC API's extents, the map's search results and `/tiles/features` read a projected geometry's box in longitude and latitude from the store (#670, decision record 0011): the box the checkpoint saved for it (#522), so the geometry is neither parsed nor transformed. That box follows the geometry's edges, which are arcs in longitude and latitude (a long straight Lambert 72 edge bulges north of its ends), and is a little wider, by about 10 cm: an extent or `bbox` can be a few centimetres wider than before, and now holds such an edge whole where the transformed corners left part of it out. Geometries in CRS84 and other longitude/latitude CRSs give the same boxes as before.

### Fixed

- `FILTER(BOUND(?x))` after a `SERVICE`, a pgr routing service included, kept the rows where the
  service left `?x` unbound, and `FILTER(!BOUND(?x))` dropped them all (#1061). The optimizer
  typed the service's variables from its pattern as if it ran locally, so it took `?x` as always
  bound and folded `BOUND(?x)` to true. `BOUND` of a variable of a `SERVICE` pattern is now
  evaluated on each row; joins after the `SERVICE` are planned as before.

- The Explore page names a blank node by its label, or else by the link to it with its class
  or its geometry's WKT type (`hasGeometry · Point`), instead of "blank node", and its
  **CONSTRUCT** query gives every link drawn, a blank node's links included (#1056). See [the
  guide](docs/guide/10-maps-and-apis.md#the-explore-page).

- On a describe page, the properties of a blank node (a geometry under **Links** →
  `hasGeometry`) read by their label or local name, `asWKT`, as the rows above them do, not
  as the full IRI (#1057).

- The server keeps accepting connections when a connection cannot be set up, such as when no
  file descriptor is left (#1035). The accept thread used to stop, and every later connection
  was refused until a restart. Now that connection is dropped, the thread pauses briefly while
  the errors last and goes on, and stderr reports the dropped connections at most once a
  minute. At start the server raises its soft open-file limit to the hard limit and logs it
  (`open file limit: N`); each connection takes three file descriptors.
- Idle connections no longer hold their thread for good (#1037). A connection that sends
  nothing for `--keep-alive-timeout` seconds (60 by default, 0 for none) is closed and gives
  its thread back; an answer that takes longer is still sent whole first. A connection's
  thread has a 256 KiB stack.
- The function matrix gives the measured time of `tt:hasPeriod` over many subjects (#1025):
  about 40 µs per entity (7.5 s for 200,000 generated intervals, 63 s for 1.5 million), where
  it said half a second for 1.5 million validity links. Speeding it up is #1029. See
  [function matrix](docs/function-matrix.md).
- The Query page says "Update succeeded." in one line after a successful SPARQL update (#995),
  where it showed MatGUI's "Could not render results with the Table plugin" banner over the
  server's raw HTML answer. A failed update still shows its error; other clients still get the
  HTML answer.
- The map's facets of several collections with a search no longer fail as a whole under a
  small query memory (#994). Each collection's share of the request's `--query-memory` could be
  too small for its search (with every layer of RINF's eight countries on, 26 MB of 1 GiB), so
  the whole request answered `503` or `400` while each collection alone answered. Such a
  collection is now counted again alone with the request's whole limit, and one still too large
  is marked under `uncounted` (and shows "–" beside its layer) while the others are counted. See
  [vector tiles](docs/server.md#vector-tiles).
- The vehicle filter of routing never goes unchecked without a word (#949): a `pgr:vehicle` with
  no value for any of the rules (in the default graph, `pgr:data_graph` or the rules graph) was
  routed as if there were no rules, and is now an error that says where the values are read.
  With `--union-default-graph`, `pgr:vehicle`, `pgr:shapes` and the compatibility tables were
  refused as if the caller could read only some graphs; they now validate over every graph.
  See [routing](docs/routing.md#compatibility-shacl).
- A full-text search with a short or numeric last word, such as the map's `q=272000-1`, no
  longer takes memory past the query memory (#934, part of #932). A prefix of one or two
  characters held by more than 10,000 texts only ranks what the other words match, or alone
  matches as a whole word; required words, and searches of one subject joined in a group, are
  looked up rarest first; and the texts a search matches count against the query memory
  before they are made, so a search past it answers 400 naming the word instead of growing
  until the host runs out of memory. See
  [full-text search](docs/full-text-search.md#short-prefixes-and-memory).
- A map tile has the same bytes on each request with no write in between (#911). A small polygon that snapping to the tile grid made invalid was made valid by a step that traced its rings in hash order, so it came back starting at another vertex, and an uncached tile of it, such as some z10 tiles near Vienna on RINF's level crossings, had other bytes on each request. Its ETag held, but two servers or a restart could send different bytes for one tile. `ST_MakeValid` now gives each ring from its least vertex (by x, then y) and its polygons in that order. See [spatial functions](docs/spatial.md).
- The row rule builder on the **Access** page writes a code the data keeps as text as text
  (#901). "line is 25" became the number `25`, which never matches the text `"25"`, so the rule
  hid every resource of its class. The builder now learns the datatype of each property's
  values, and a shape with `sh:hasValue "25"` or `sh:in ( "25" "36" )` opens in it, so its
  **Edit** is offered and saving it unchanged gives the same graph. See [access
  control](docs/guide/12-access-control.md).
- An idle server no longer runs out of memory while it warms up the map when many features share one large geometry, such as references located through the line they are on (#863). The facet index's build kept a copy of the geometry's WKT for each feature, and its size counted the geometry once per feature. It now keeps and counts each distinct geometry once. On the bench `large` dataset (10.5M triples, 368k line references on 176 lines) with default settings, the warm-up builds all 9 collections in 90 s and peaks at 1.8 GB, where it was killed past 13 GB. Without a dataset `maxMemory` or `--memory-limit`, the facet indexes now hold at most a quarter of the machine's memory or of the process's cgroup limit, the lower, so one collection can no longer take the server down: a larger one is read with queries, with the usual `needs more than` log line. See [vector tiles](docs/server.md#vector-tiles).
- A follower that cannot read from its leader no longer logs the same error every second (#842). In a failover cluster it retries every second, so an outage of the leader flooded the log. Now a failure is logged when its error differs from the last one logged, or 30 s after that one, with the number of failures left out in between (`(29 more failures since the last one logged)`), and `reading again after N failures` is logged once when the follower reads again. The status (`/$/replication/{name}`) still shows every failure's error.
- A replica of a `--failover` cluster (or any replica given several URLs in `--follow`) waits at most 1 s between tries to reach a leader, rather than up to 30 s (#782). After a kill -9 of the leader, a replica that had backed off to 8 s held the new leader's first writes up for as long, since a write waits for a replica to hold it.
- A dataset's dialog in the web UI no longer logs a failed request (409 for `GET /$/limits`) on a server without `--limits` (#805). `GET /$/limits/{name}` now says whether there is a limits file to write to (`editable`), and the dialog reads that instead. See [the limits API](docs/server.md).
- The web UI's Import page no longer shows the word `null` under the file's card when the server runs without `--schema-tools`, nor after **Add to the graph** when no file is left to import (#801).
- A spatial join's side too large for one id join is read in parts again when a few of its features have two geometries (#340). Each part was sized for about one row per feature; a few more rows took its join past the memory, and the whole side was then joined row by row: at 1B triples the land-use side of `osm_track_landuse` ran past its timeout. Now a part whose join gives up is read again in halves (and the parts after it at that size), parts start at an eighth of the join memory instead of a quarter, and only a pattern estimated at more than 16 rows per value, not 4, is refused as a cross product (the estimate rounds each triple's fanout up). On a scaled-down copy of that store the query takes 0.22 s instead of 4.4 s. See [docs/spatial-index.md](docs/spatial-index.md).
- `tripletrail lift` sums up in correct English and counts mappings apart from queries (#808): `1 query, 18 triples`, `1 query and 1 mapping, 28 triples`, and `1 mapping written as SPARQL`, where it said `1 queries`, `2 queries` (counting the mapping as a query) and `1 mappings`. See [Lifting](docs/guide/07-lifting.md).
- The map's facet indexes of a dataset hold at most a quarter of its `maxMemory` or of `--memory-limit`, the lower (#809, #796). They keep each feature's IRI, values and geometry, and nothing bounded them: on OSM Europe (1B triples, `--memory-limit 32G`, 64 GB) the warm-up's indexes of the buildings, roads and land use held about 40 GB of heap (49 GB in all, against 14 GB before them), which left the store's files 11 GB of page cache instead of 41 GB, and short queries became 2 to 5 times slower (class counts 1.1 to 5.3 ms, label lookup 1.0 to 2.3 ms) and `osm_station_admin` 3.8 to 5.1 s. A build counts what it holds as it reads and stops past the budget, with a log line; that collection is counted and drawn with queries, and not tried again until the budget grows. Without either limit, nothing changes. On 11.7M triples of OSM Norway, the warm-up's peak heap with `--memory-limit 2G` is 1.5 GB instead of 5.5 GB, and 360 MB after it instead of 1.9 GB. See [the map's warm-up](docs/server.md#main-options).
- The Python package's README installs the `rdflib` extra from PyPI in its rdflib section too, `pip install "tripletrail[rdflib]"`, instead of from a checkout (#807).
- The web UI's first-visit tour, which is about the Datasets page, shows only there (#806). It opened over whichever page a fresh browser reached first, such as the Import page right after a dataset's **Add data**, where **Add to the graph** then took a fourth click to skip it, or a Records or Explore link. A visit that starts on another page gets the tour when it reaches Datasets, once per browser as before; the **?** button still opens it anywhere. See [docs/server.md](docs/server.md).
- A failing command prints its error as a sentence that names the file or address, such as `Error: missing.ttl does not exist` or `Error: cannot listen on 127.0.0.1:7878: address already in use` (#804). Before, `load`, `validate` and `serve` printed Rust's debug form, `Error: Os { code: 2, kind: NotFound, … }`, which did not say which file of several was missing, and other errors came out quoted (`Error: "1 of 1 queries failed"`). See [the server options](docs/server.md#main-options).
- `pgr_dijkstraCostMatrix` and the other cost-matrix functions (`pgr_aStarCostMatrix`, `pgr_bdDijkstraCostMatrix`, `pgr_bdAstarCostMatrix`, `pgr_withPointsCostMatrix`) take one set of vertices, as pgRouting's `pgr_dijkstraCostMatrix(edges, vids)` does (#817): with only `pgr:start_vid`s they answer every ordered pair of different vertices in the set, where they failed with `pgr: missing pgr:end_vid`. With `pgr:end_vid`s too they answer as before. See [docs/routing.md](docs/routing.md) and the [routing chapter](docs/guide/05-routing.md#distances-between-several-stations).
- `geof:length(?g, uom:metre)` answers on a projected CRS (#786): GeoSPARQL 1.1's form with a unit was unbound for `geof:length`, `geof:perimeter`, `geof:area` and `geof:size` on every CRS, while `geof:metricLength` and `st:ST_Length` gave the length. They now give the `metric*` value in metres or kilometres (square metres or kilometres for an area); another unit is still unbound. `geof:distance` and `geof:buffer` took a unit already. See [docs/spatial.md](docs/spatial.md).
- The Records page on a phone (#803): a record picked in the grid, which the one-column layout draws under it, is scrolled into view (below the top bar), as is its edit form after **Edit** or **+ New**; it looked as if nothing happened. The edit form's boxes now fit their card at 320 and 390 px, where they ran past the screen's edge, and on a narrow phone each label stands above its value. Desktop layout is unchanged.
- A saved record that breaks the shapes says so on the Records page (#1054): its view marks each value concerned with the shape's message (or "Breaks the shapes") and says above them that the record breaks the shapes. The edit form showed it only while editing, so a flagged write was invisible once saved. The view runs the edit form's dry check with no change, for a class you may write.
- The reference boxes of a record's edit form (`from`, `to` of a section) end inside the form at 1024 and 1440 px (#1053); they ran up to 134 px past it, and the end of a long name was cut off.
- A spatial join on term ids stays within the query memory (#811): it held both sides' rows and boxes and its table whole, whatever `--query-memory` said, so a join of two large sides could take many times the limit. Now the side estimated smaller is held in at most half of the limit and the other is read in parts of a quarter of it, each swept against the first and its pairs added to the table; when the three would pass the limit, the query fails with the memory error (503 on the server), as a hash join of the evaluator does. Without a limit nothing changes. See [docs/server.md](docs/server.md) (**Query memory**) and [docs/spatial-index.md](docs/spatial-index.md).
- `st:ST_LineSubstring`, `st:ST_LineInterpolatePoint` and `st:ST_LineLocatePoint` measure a `MULTILINESTRING` as one line, as the `rail:` functions do (#787): the parts in order, with a gap adding no length. Before, they answered unbound without a message, so a rule silently dropped net elements whose geometry came as touching parts. A substring across a gap is a `MULTILINESTRING`. An empty or non-line input still gives no value. See [the spatial functions](docs/spatial.md).
- `st:ST_SnapToGrid` and `st:ST_ReducePrecision` keep Z and M (#783). They dropped Z from a line as soon as a coordinate moved, so rounding a transformed 3D track lost its heights. In a `GEOMETRYCOLLECTION`, `ST_SnapToGrid` left a point unsnapped and `ST_ReducePrecision` gave it a wrong Z taken from the line next to it. Now every member of a collection is snapped alike and each moved coordinate keeps its own Z and M, as in PostGIS. Where snapping merges points, the first one's are kept. When `ST_ReducePrecision` has to add a vertex to keep the result valid, the result has no Z or M rather than an invented one.
- The Import page fits a phone's screen (#802). With a file dropped it was 535 px wide at 390 px and scrolled sideways: the **Namespace** and **Into graph** boxes kept the width their `size` asked, and the file picker and a button ran past the card at 320 px. Under 640 px each box now takes the rest of its label's line. Desktop layout is unchanged.
- A spatial join of two query sides runs on term ids under the union default graph too, each triple read once (#784): it went the `VALUES` way, which copied each polygon's literal into every pair and, with 90 large multipolygons and 11,000 lines in 30 named graphs, ran out of 16 GB of memory. The FILTER's tests of one side's variables alone, such as `STRSTARTS(STR(?w), "<…/EPSG/0/25832>")` to keep one CRS of a feature's geometries, now drop that side's rows before the pairs are swept and tested, so only the literals they keep are paired: on that graph the `sfContains` join takes 0.45 s, 5 s before in the default graph, and 26 s written as a box filter plus `BIND`. The example `contains_join` generates the data.
- A spatial join on term ids whose side takes more than the query memory (1 GiB by default; `osm_track_landuse` on OSM Europe 1B: 33.4M land-use features) reads that side in parts instead of giving up on it (#340). Given up on, the join ran row by row and timed out at 600 s. On the Norway extract with the memory lowered below the side, 0.25 s instead of 4–13 s. The slow-join log says `side ?w2 not read on term ids` for a side given up on, which it reported as cut off before.
- The README, the Python package's README and the guide's install chapter no longer say the Python package is missing from PyPI (#764): they start with `pip install tripletrail` (wheels for Linux, macOS and Windows, on PyPI since 0.2.0) and `pip install "tripletrail[rdflib]"`, and keep building from a checkout as the second way.
- A store that closes waits for the old checkpoints it retired to be deleted before it lets go of its directory (#755). They were deleted on a thread of their own, which could still be removing a `stale-checkpoint-…` directory after the close, so a copy or listing of the directory right after it (a test's, or a backup tool's) could meet a file that was gone.
- Spatial joins, the passes that parse or test geometries, aggregates of geometry measures and `pgr` shape checks run on the query pool that `--query-threads` sizes (#728), as the other parallel parts of a query do. They started threads of their own on every query, as many as cores: `--query-threads 1` did not keep them on one thread (a distance join over all pairs of 12,000 points started 22), and queries at once each took every core. Now a query starts no threads; the pool's threads help it when they are free. Building the spatial index is the store's work and still uses every core. See [the server options](docs/server.md#main-options).
- `<urn:x-arq:DefaultGraph>` names the stored default graph in queries too, as in Jena and Fuseki (#706), with or without `--union-default-graph`: `FROM <urn:x-arq:DefaultGraph>` and `default-graph-uri` read it (not the union, and merged with the other graphs listed), `GRAPH <urn:x-arq:DefaultGraph>` reads it, and with `FROM NAMED <urn:x-arq:DefaultGraph>` or `named-graph-uri` `GRAPH ?g` binds `?g` to that name. They read nothing before (an empty graph of that name). `GRAPH ?g` without `FROM NAMED` still lists the named graphs only. A caller limited to some graphs reads it by that name only when it may read the default graph. A `GRAPH ?g` bound to it by `VALUES` or `BIND` reads it too. Queries that name it are answered by the general evaluator, and so are queries with a `GRAPH` pattern from a caller limited to some graphs (`sg:readGraph`). See [docs/server.md](docs/server.md) and the [Fuseki chapter](docs/guide/11-fuseki.md#the-default-graph-by-name) of the guide.
- A routing call whose edge sub-select holds a blank node, written as `[ ... ]` or made by a sequence path such as `ex:vendor/ex:country`, finds its network in the cache again (#700). The parser names such blank nodes afresh at every call, so the cache key never matched and the network was built at every call. The key now names them by where they stand. On a grid of 9,850 edges, `pgr_dijkstra` corner to corner over an edge set with `ex:vendor/ex:country` takes about 2 ms after the first call instead of 55 to 90 ms every time, as one written with named variables does.
- `tripletrail infer -v` reports each rule as it finishes (#671, first step). The rules of a batch run at once, and their finish lines used to come only when the whole batch was done, so one slow rule made every rule of its batch look stuck. Now a rule's line comes as soon as it and the rules before it in the batch are done, its `running` line when a thread starts it, and the slow rule is the first one without a finish line. The counts are unchanged, and so is what the server's `reason` answer lists per rule.
- The Map page's **Layers** panel showed a stray "null" above the layer when a dataset has one map layer (#656), as on the quick start's first map and the public demo. With several layers, **Show all** and **Hide all** still head the list.
- The README's **Install** and the guide's [chapter 1](docs/guide/01-install.md) still said to build from source "until the first release" (#657). They now lead with the releases page and the published image, `ghcr.io/matdata-eu/tripletrail` (tags `latest`, `0.3`, `0.3.1`), and building from source comes after.
- A dataset's own plain SHACL constraint shape (no `tts:` annotation, such as the guide's chapter 6 shape) of a class that already has a shape adds its checks to that class, as [docs/server.md](docs/server.md#a-datasets-own-shapes) says (#658). Before, it became a second class named after the shape (`section` beside `Section`) in the search, the REST API and its OpenAPI, and a write to the real class skipped its checks: `PATCH /api/v1/Section/…` with `{"electrified": null}` was not flagged. Now its property shapes and node-level constraints join the class's shape for the readers, so the class is listed once, its keys are required in the record forms, and such a write answers `TripleTrail-Violations: 1`. A shape with a `tts:` annotation (or rinf-describe's or DASH's) is read as before.
- ETRS89 geometries (EPSG:4258, and EPSG:4937 with heights) keep their coordinate system (#524). They were read as WGS 84 (EPSG:4326): the literal's text was answered as loaded, but `geof:getSRID` gave the EPSG:4326 IRI, function results such as `geof:envelope` were written in EPSG:4326, and GeoParquet exports said WGS 84, so ETRS89 data could no longer be told from WGS 84 data. Now they name ETRS89 everywhere, while they still share the geographic index with CRS84 and EPSG:4326 and compare and measure with them (no datum shift: the two differ by under a metre). **Format:** the two CRSs are appended to the table of CRS tags (`37` and `38`) under the same geometry format 4 (`OXGSGEO4`), so this needs no step after the upgrade. A store whose geometry files were written before (formats 1 to 3) parses its EPSG:4326 geometries again from their keys, where an ETRS89 literal may hide. See [docs/store-formats.md](docs/store-formats.md).
- The nearest geometries to a point (`ORDER BY geof:distance(?w, point) LIMIT k`) are the nearest on a dataset that mixes CRSs (#520). Before, every geometry in another CRS came first: its distance was an error, which SPARQL sorts before every value, so on a dataset with CRS84 and Lambert 72 data the Lambert 72 geometries filled the answer. They are now at their distance (#525). With `st:ST_Distance` or `st:ST_DistanceSphere`, which refuse other CRSs, the nearest geometries the spatial index answers leave them out, count them in `last_spatial_stats().other_crs` and log how many (`tripletrail-spatial: nearest geometries: left out N in another CRS …`). See [docs/spatial-index.md](docs/spatial-index.md#nearest-neighbours).
- A bounding box over CRS84 (an OGC API `bbox`, a map tile, a facet box, the collection's own extent) finds the features stored only in a projected CRS, such as Lambert 72 or UTM, that lie on its edge (#521). Before, such a feature could be missing: the extent counted 3 sites, but a `bbox` query over that extent returned 2. A CRS84 geometry moved into a projected CRS is densified first, so that a parallel stays an arc; the index box moved into another CRS is widened by a hundredth of its size (candidates are still tested exactly); and the extent of projected geometries has a slack of about 10 cm. The densified box of a `bbox` or tile is transformed once per thread, not once per candidate.
- The upgrade docs said a newer TripleTrail writes an older store's files in the newer formats at its next checkpoint (#519). A checkpoint links the files it does not change, and adds a write's new terms as a new dictionary piece (in the format of the CRS tags for a dataset that keeps WKT in binary form, above): a 0.1.0 store keeps its `dict.bin` of dictionary format 3. The release's files a checkpoint does not change keep their versions, so its geometry files and dictionaries with geometry keys stay older until `tripletrail store upgrade` rewrites them. The upgrade-in-place test now checks the version of every file after the post-upgrade checkpoint, and [the store](docs/store.md) and [upgrading TripleTrail](docs/server.md#upgrading-tripletrail) say what it finds.
- The store and the spatial index no longer hold a panic for a few steps that can meet something they do not expect (#400, part 7): a write to a segment file already finished, a store format with no upgrade step, an explanation of an entailment whose restriction has no property, and a worker thread's panic, which now reaches the caller as it was instead of as a second panic. `tripletrail-store` and `tripletrail-spatial` now deny `unwrap`, `expect` and `panic!` outside tests; the ones left guard invariants of the store (term ids are 32 bits, a dictionary always has a piece, keys and files written by the store and checked by their CRC-32) and say why. Answers do not change.
- Facade-X sources (`fx:` and the lift's readers) no longer hold a panic for an internal step that finds something it does not expect, such as an XML end tag with no element open (#400, part 6). `tripletrail-fx` now denies `unwrap`, `expect` and `panic!` outside tests; the few that guard fixed inputs (constant patterns, element nodes) say why. Answers do not change.
- The spatial functions no longer hold a panic for an internal step that finds something it does not expect, such as a cluster or coverage input without a geometry or a single-part result with no part (#400, part 4). `tripletrail-geo` now denies `unwrap`, `expect` and `panic!` outside tests; the few that guard fixed inputs (the WGS 84 definition, DE-9IM patterns, the built-in glyphs) say why. Answers do not change.
- RML mappings and SHACL shapes answer an error instead of panicking where an internal step finds something it does not expect, such as a logical view used before it is built, a source that is not a node, or a SPARQL target without `sh:select` (#400, part 3). A lock left poisoned by a failed mapping no longer panics the next one. `tripletrail-rml` and `tripletrail-shacl` now deny `unwrap`, `expect` and `panic!` outside tests. Answers do not change.
- Routing and the `pgr:` functions answer an error instead of panicking where an internal step finds something it does not expect, such as a damaged saved contraction hierarchy or a part of a request missing past its checks (#400, part 2). `tripletrail-routing` and `tripletrail-pgr` now deny `unwrap`, `expect` and `panic!` outside tests. Answers do not change.
- A server reachable from other machines with both `--update-token` and `--admin-token` warned "no authentication" about DNS rebinding, right after noting that only reads are public (#579). It now says "reads need no authentication". With `--open` and no token the warning is as before.
- `REPLACE` (and `fn:replace`) reads its replacement string as Jena and Fuseki do (#726). It used to follow the Rust regex crate's syntax, which silently changed data in lifting and ETL updates: `$1x` was read as a group named `1x` (now group 1 then `x`), `\$` and `\\` were kept as written (now a dollar and a backslash), and a lone `$` or a `\` at the end was kept (now an error, so the variable stays unbound). Both executors and updates.
- The map beside the Map page's feature panel uses the base map the page has (grey, or none,
  which then fetches no OpenStreetMap tiles) and follows a change of it, and draws the feature in
  its layer's colour (#742).
- The facets of a map box no longer count the whole collection's features and those without a
  geometry after a start (#887): two queries over the collection, which the answer does not
  show, and which a write had left out until the next start. On RINF's eight countries, the
  facets of the running tracks in a box take about 20 ms instead of 1.5 s, with the same
  answer. A box counted with queries (a collection without boxes in its facet index, or a box
  with other filters over many features) runs the same queries as before. The `map ready` log
  line names the collections whose facet index has no boxes (geometries not all in CRS84),
  whose box filters and tiles take a query each.
- A function TripleTrail does not know outside `tt:` and `st:`, such as `geof:sfIntersect` or a
  misspelt full IRI, is an error for each row, as in Fuseki (#897): the query answers `200`
  with the value unbound, and a `FILTER` on it keeps no row. It used to answer `500`, which
  reads as a server fault. An update that calls one succeeds too, and writes no triple that
  needs its value (a `DELETE` filtered by it deletes nothing). The log says so once for each
  query or update, with the nearest name TripleTrail knows (`did you mean
  <…/geosparql/sfIntersects>?`). `tt:` and `st:` keep #723's `400`. See [the function
  matrix](docs/function-matrix.md#d-not-in-the-plan-added-since).
- A map or OGC API request now stops when its client closes the connection (on Linux), and after
  `--map-timeout` (60 seconds by default) for all its queries together, answering 503 and
  keeping nothing it had half counted; before, a reloaded page left the old request running
  and could tie up every worker thread. A stopped server also frees its port at once (#878).
- A map text search (`q=`) is made once for the data and shared by every tile, facet count
  and feature list that filters by it (#935, part of #932). Each tile, and each collection of
  `/tiles/facets` and `/tiles/features`, searched the text index again: one search of 31
  collections over a screen of tiles ran dozens of times. The features a search finds are now
  kept for the caller's view and the data version, within their own budget (256 MiB, or a
  quarter of the facet indexes' budget when that is less), and the facets and feature lists
  test them in the facet index, as the tiles do. Requests for the same search at once wait for
  one. A caller who sees some graphs or rows has their own. A search that finds more than the
  budget is made by each request, as before. Under the memory quota the kept searches go first
  after the kept tiles. See [vector tiles](docs/server.md#vector-tiles).
- A map text search (`q=`) of several words finds its words one at a time, rarest first (#939,
  part of #932). It joined one search per word, holding every feature of its commonest word:
  `q=272000-1` on a store of eight infrastructure managers' RINF data held the 125,000 features
  with a `1` and ran past the map's time limit. The words are now counted in the text index,
  the rarest is searched, and each next word is tested only among the features found so far,
  by name (or, past 50,000 of them, read whole and kept where they meet). The features found
  are the same. See [vector tiles](docs/server.md#vector-tiles).

## 0.3.4 - 2026-12-03

Fixes for map servers under load: a map tile could take several times the query memory limit, tiles with a text filter read whole collections, and a cold server built all its facet indexes at once. Uncached OGC API items pages are fast again on stores with a geometry path through a parent, and the all-collections tiles take a plain facet filter. Map servers should upgrade.

### Upgrading from 0.3.3

- **Store format.** Unchanged: 0.3.4 opens 0.3.3 datasets as they are, and 0.3.3 opens datasets 0.3.4 wrote.
- **Query memory for map and OGC API requests.** The queries the server runs itself for a request (map tiles, facets, `/tiles/features`, the OGC API, REST and search) now hold the dataset's `queryMemory`, and a map or OGC API request's queries share one limit. A request past its share answers `503` where it used to grow. If a map that worked before now answers `503`, raise `queryMemory` (or `--query-memory`).

### Fixed

- A dataset makes one facet index at a time (#771): the warm-up, the background and the facet requests that find none wait for the build that runs, each until its own timeout, instead of each reading a whole collection at once. A cold server asked for the facets of many collections together made all of their indexes at once and grew by gigabytes (a production map server went from 2 to 10.8 GB in about 10 s). A request that runs out of time is counted without the index, as before. See [docs/server.md](docs/server.md).
- A map request can no longer take several times the query memory limit, and a tile with a text filter is drawn from the facet index (#771). A tile with `q=` read every feature of its collections with its query to draw one zoomed-out tile; it now runs one search for the words and tests the features it finds in each collection's facet index, as a tile without a filter is drawn, with the search held to the request's query memory. On a store of eight infrastructure managers' RINF data (31 collections), a z5 tile of every collection with `q=` takes 33 to 49 ms and under 5 MB instead of 4.4 to 5.3 s and 460 to 660 MB, with the same bytes. And the queries the server runs itself for a request (map tiles, facets, `/tiles/features`, the OGC API, REST and search) now hold the dataset's `queryMemory`, as SPARQL requests did; a map or OGC API request's queries share one limit, `queryMemory`, else `--query-memory`, else 1 GiB (a quarter of `maxMemory` when that is less), half for each query's id joins and half for its evaluator, divided among the queries it runs at once. Before, each of up to four queries of a tile had the whole limit for each kind of join, so a tile could hold up to eight times `--query-memory` (a production map server with `1G` reached about 9 GB). Past its share a request answers `503`. The facet indexes are made under `--query-memory` alone, as before. See [vector tiles](docs/server.md#vector-tiles) and [query memory](docs/server.md#main-options).
- An OGC API items page that isn't cached answers in milliseconds on a store with a geometry path through a parent, as the RINF pack's `(era:isPartOf|^era:hasPart)/geo:hasGeometry/geo:asWKT` (#732); it took seconds whatever its size or box. Two fixed costs made it. The planner sized a property path from fixed guesses (1,000 rows for `^:hasPart` from a bound end), so the page started from the path over every geometry of the store and checked the class last; a path's steps are now sized from the data, as triple patterns are, and the page starts from the class. And the page's geometries were found for every feature of the store with each way after the first (its `FILTER NOT EXISTS`), then joined with the page; the page's features are now given beside each way. On a synthetic store of 100 named graphs with a union default graph (516,000 geometries, 16,000 tunnels), `limit=10` pages take 2 to 7 ms instead of 0.8 to 1.5 s, and pages with a city's or a region's `bbox` 1 to 33 ms. Answers are unchanged.
- The `all` tiles take a bare facet filter (`country=…`) on each collection that has the facet, as `/{ds}/tiles/features` and `/{ds}/tiles/facets` do, instead of drawing the tile unfiltered; `{collection}.{key}=…` still filters one collection (#733). A filtered tile is kept apart from the unfiltered one.

## 0.3.3 - 2026-12-01

Fixes found by running 0.3.x in production ETL pipelines: a SHACL rule that made `tripletrail infer` look stuck, SHACL-SPARQL constraints that use `$this` only in a nested group, a missing lift input reported as outside the allowed directories, and CSV results with IRIs holding a comma. Graph grants are tightened for queries with `GRAPH` patterns. Users of graph grants should upgrade.

### Upgrading from 0.3.2

- **Store format.** Unchanged: 0.3.3 opens 0.3.2 datasets as they are, and 0.3.2 opens datasets 0.3.3 wrote.
- **Graph grants.** Users of graph grants (`sg:readGraph`) should upgrade.

### Fixed

- A query with a `GRAPH` pattern from a caller limited to some graphs (`sg:readGraph`) is answered by the general evaluator, which reads `GRAPH` within the caller's named graphs.
- SPARQL CSV results (`text/csv`) quote an IRI that holds a comma (#714), as RFC 4180 and the SPARQL 1.1 CSV format ask and as literals already were: a client read such a row as having too many fields. ERA's RINF data has such IRIs. A triple term with a comma, a quote or a line break in any part is quoted as one field too.
- `FILTER NOT EXISTS { … }` and `FILTER EXISTS { … }` with a `BIND` in the pattern are looked up from the row's own values again (#671). The planner orders the triples of such a pattern from the variables the row binds (a rule's `$this`, say), but left them in their written order when the pattern also had a `BIND`, as an overlap check of normalised begin and end coordinates does; a pattern starting from every area of the network then ran once per row. A SHACL rule of that form took 1,397 s of a 1,566 s `tripletrail infer` run on a 20M-triple graph, and looked stuck; on a synthetic graph of 3.6M triples it went from over 15 minutes to 0.12 s, with the same triples.
- With `--allow` (and the server's Facade-X allowed directories), a Facade-X location that is missing inside an allowed directory is reported as missing ("cannot read … (os error 2)"), as without `--allow` (#645). It was refused as outside the allowed directories when the resolved path differed from the one given: on Windows, and on a base reached through a symbolic link. Paths outside the directories, missing or not, and links that leave them are still refused as outside.
- A SHACL-SPARQL constraint whose `$this` is used only inside a nested group, such as a `UNION` branch holding only `FILTER NOT EXISTS { $this ex:p ?v }`, now reports its focus nodes (#668). `$this` was bound where the query's outer pattern joins it, so such a group, which SPARQL evaluates on its own, saw it unbound and the constraint gave no result. It is now pre-bound in every group that uses it (the right side of a join, `OPTIONAL`, `UNION` branches, `GRAPH`), as SHACL asks and as pySHACL and TopBraid do. SHACL-AF SPARQL rules get the same fix.

## 0.3.2 - 2026-12-01

A fix for map layers whose facet index the warm-up ran out of time for: on all of RINF, the tunnel tiles took seconds each. It brings two changes that the fix builds on: each dataset keeps its own map caches, and a facet index is built once when several requests ask for it.

### Upgrading from 0.3.1

- **Store format.** Unchanged: 0.3.2 opens 0.3.1 datasets as they are, and 0.3.1 opens datasets 0.3.2 wrote.
- **Map caches are per dataset.** The tile cache's 256 MiB and the other map caches' limits now hold for each dataset, where all datasets shared them. A server with several mapped datasets can hold more for its map.

### Changed

- The map's tile caches belong to their dataset (#584, first step): kept tiles, shape previews, facet value labels, unfiltered and measured facet counts, failed computed facets and class sizes are dropped with the dataset when it is deleted or replaced, where they stayed in process-wide caches until pushed out. The tile cache's 256 MiB and the other caches' limits now hold per dataset, where they were shared by all datasets. `mapCaches` in `/$/stats` and `/$/metrics` now counts the kept `measure=` facet answers too (#627), which it left out.

### Fixed

- Tiles of a map layer whose facet index the warm-up ran out of time for were read with a query each, until the next write (#643). On all of RINF (101 graphs), the warm-up's five minutes ran out before the tunnels, the last of its 31 collections, whose geometry comes from the section they are part of: their tiles took 2 to 8 s each, empty ones too, and eight asked for at once took the server from 4.3 to 10.8 GB. The warm-up now makes the indexes it had no time for, or whose boxes it ran out of time reading, right after, in the background, one collection at a time, and names them in its log line; a tile that finds a collection without its index starts the same. On RINF's eight countries, z6 tunnel tiles take 1 to 5 ms with the index and 0.5 to 0.6 s without it.
- A collection's facet index is built once when a measured facets request (`measure=length`)
  and the warm-up, or several such requests, find none at the same time: the others wait for that
  build instead of reading every feature again each (#628).

## 0.3.1 - 2026-11-30

Map tiles at PostGIS speed, so that RINF Atlas can draw its whole map from TripleTrail. A warmed dataset draws its tiles, plain, filtered or coloured, from the map's facet index with no SPARQL query, and every uncached z9 and coloured z12 tile measured on RINF's eight countries is faster than PostGIS on the same machine. Tiles carry several facets per feature, can be revalidated with an `ETag`, and the facets give kilometres and counts per colour class. The server runs under a path behind a reverse proxy, and `tripletrail store info` and `store upgrade` show and bring a dataset to the formats a build writes. Writes that break the dataset's shapes are now saved and flagged instead of refused.

### Upgrading from 0.3.0

Read this first; everything else in this release works without changes.

- **Writes that break the dataset's shapes are written and flagged, not refused (#624).** A REST, Records or GraphQL write whose record breaks the dataset's own shapes was refused with 422; it is now saved, with `TripleTrail-Violations` (the number of violations) in the answer and the violations in a dry run's `violations` and beside a GraphQL mutation's record. A client that relied on the 422 to keep data that breaks the shapes out should check that header. Values that cannot be written at all (an unknown or read-only key, a value not of its datatype) are still refused with 422.
- **Store format.** Unchanged: 0.3.1 opens 0.3.0 datasets as they are, and 0.3.0 opens datasets 0.3.1 wrote, so you can roll back. `tripletrail store info` shows the version of each file; there is nothing to upgrade yet. Take a [store backup](docs/guide/13-production.md#backups) before you upgrade anyway.
- **Memory.** The map's facet index now keeps the geometry each feature draws, and the grid that finds features in a tile's window, so a warmed server holds more for the map, and `mapCaches` in `/$/stats` counts them (#598, #573).
- **Tiles.** A tile answer carries an `ETag` and `Cache-Control: no-cache` (`private` for a caller limited to some graphs or rows), and a matching `If-None-Match` gets `304` (#595). The map style asks for tiles up to zoom 16 instead of 18; deeper zooms enlarge them (#595). A feature with several values of the facet a tile is coloured by has `value` `__mixed__` (#589).

### What you can do now

- **Draw RINF Atlas's whole map from TripleTrail**: tiles carry more facets per feature with `prop.{collection}={key}` (#589), the facets count each colour class of a range facet (#590) and give the kilometres behind each value with `measure=length` (#591). See [carry more facets on each feature](docs/guide/10-maps-and-apis.md#carry-more-facets-on-each-feature) and [the tiles](docs/server.md#vector-tiles).
- **Serve TripleTrail under a path of another site**: `serve --base-path /tt` behind a reverse proxy that takes the path off (#588). See [under a path behind a reverse proxy](docs/guide/13-production.md#under-a-path-behind-a-reverse-proxy).
- **See and bring a store to the formats a build writes**: `tripletrail store info` and `tripletrail store upgrade`, or `/$/datasets/{name}/upgrade` on a running server (#516). See [upgrading and rolling back](docs/guide/13-production.md#upgrading-and-rolling-back).
- **Check what you download**: release files, the Docker image and the Helm chart are signed with keyless cosign (#552).

### Performance

Uncached map tiles of a warmed dataset are drawn from the facet index without a SPARQL query, plain (#599) or filtered and coloured (#600), and are the same bytes as before. On RINF's eight countries with RINF Atlas's 31 collections, every uncached z9 tile and every z12 tile coloured by speed was faster than PostGIS on the same setup (tracker #555); the entries below give the figures.

### Added

- `tripletrail store info` and `tripletrail store upgrade` (#516). `store info` shows a dataset's store format and the version (tag) of every file of its current checkpoint, says which are older than this build writes, and lists the steps an upgrade would run with the bytes each writes (`--json` too). `store upgrade` brings a dataset no server has open to this build's formats without a dump and a reload: it writes the checkpoint again with every file new when one is older (a checkpoint links the files it does not change, so an older version could stay forever), then raises the store format a step at a time when a release needs it (none yet). Each step makes its checkpoint current only once it is complete, so a crash leaves the dataset as it was, and running the command again finishes it; it needs room for one more checkpoint. `--dry-run` prints the steps. See [upgrading TripleTrail](docs/server.md#upgrading-tripletrail) and [upgrading and rolling back](docs/guide/13-production.md#upgrading-and-rolling-back).
- `GET /$/datasets/{name}/upgrade` and `POST /$/datasets/{name}/upgrade[?dry=true]` (#516): `store info` and the rewrite of `store upgrade` on a dataset the server has open, the rewrite as an `Upgrade` task (`202`, `taskId`) while the dataset keeps answering and taking writes. A store format step still needs the dataset closed (`409`). `store info --json` gives each step's `kind` (`rewrite` or `format`).
- `/{ds}/tiles/facets?measure=length` gives the kilometres behind each facet value (#591), for scorecards such as RINF Atlas's: `km` beside every count, the geodesic length of the lines of the features counted, matching PostGIS's `ST_Length(geom::geography)`, and, with `missing=true`, each facet's `missing`: the features without a value, with their count and length. `measure` takes a comma-separated list; `length` is the only measure for now. The lengths are those of `geof:metricLength`. `{key}.missing=true` keeps the features without a value of the facet, on the facets, the tiles and the feature list. The lengths are kept in the facet index, computed once when it is made. Answers without `measure` and `missing` are unchanged. See [the guide](docs/guide/10-maps-and-apis.md#measure-kilometres-and-count-features-without-a-value) and [the facets](docs/server.md#vector-tiles).
- `/{ds}/tiles/facets` counts a range facet's features per colour class (#590): each of its `tts:colorClasses` has a `count`, the features whose highest number is in that class, as the tiles colour them, under the other facets' filters, without asking for `color=`. A new `withValue` says how many features have a number, so a legend's counts add up; `count` also counts features whose only value is no number. `bins=N` gives a range facet without colour classes `N` even classes with counts. RINF Atlas sent 9 requests per legend for this. See [the guide](docs/guide/10-maps-and-apis.md#count-the-classes-of-a-coloured-map) and [the facets](docs/server.md#vector-tiles).
- Vector tiles carry more than one facet per feature (#589): `prop.{collection}={key}` on the `all` tiles (`prop={key}` on a collection's own), repeatable, adds that facet's value as a property named after its key, next to `value` from `color.`. RINF Atlas can then colour by speed and draw the data quality halo. See [Carry more facets on each feature](docs/guide/10-maps-and-apis.md#carry-more-facets-on-each-feature).
- Release files, the Docker image and the Helm chart are signed with cosign, keyless, by the GitHub workflow that built them (#552). Each file of a release has `<file>.sigstore.json` beside it, `SHA256SUMS` included, and the release workflow checks every signature before it publishes. The image and the chart are signed unless the repository variable `COSIGN_SIGN` is `false`. See [Check a download](docs/guide/01-install.md#check-a-download).
- `serve --base-path /tt` (`TRIPLETRAIL_BASE_PATH`) for a reverse proxy that serves TripleTrail under a path of another site and takes the path off (#588). The describe pages, the web UI and the REST API and GraphQL pages put the path in front of their links, scripts and redirects, and the OGC API, tiles, REST API, search, service description, VoID and RDF4J answers in front of their URLs. The web UI's scripts load `/$/ui/base.js` first, which does the same for the requests they make. Before, every link of a describe page and its script pointed at the root of the proxy's site.
- The write-ahead log has a line kind every reader skips (#513): `X name payload`, inside or between transactions, for information a reader may go without, such as who made a change. A later 1.x can write such lines and this version, and a follower of it, reads the log as without them. Before, any line but `+`, `-`, `C` and `L` read as damage, so nothing could be added to the log after 1.0 without refusing every store. Logs written today are unchanged. See [Store formats](docs/store-formats.md#the-store-directory).
- A seeded differential test checks the id executor against the evaluator (#585): from each seed, a random dataset of every kind of term (non-canonical numbers, language strings, dates, named graphs) and random queries of the shapes the executor covers, answered both ways before and after random writes. CI runs 600 queries in about 20 s. With the #229 fix reverted it finds the difference; 5,000 queries on main find none. See [CONTRIBUTING.md](CONTRIBUTING.md).

### Changed

- A write through the REST API, the Records form or a GraphQL mutation whose record breaks the dataset's own shapes is written, and flagged (#624). It was refused with 422. The shapes describe the data; they do not stop you from saving a record that is not finished yet. The write's answer has `TripleTrail-Violations` with the number of violations, a dry run (`?dry=true`) lists them in `violations` (the items a 422 had in `errors`), a GraphQL mutation returns the record with the violations as an error beside it, and the Records form shows them under their fields as warnings and saves. What cannot be written at all (an unknown or read-only key, a value that is not of its datatype) is still refused with 422. An option to refuse writes that break the shapes again, per dataset or per shape, is #625. See [the REST API's writes](docs/server.md#rest-api-json-ld) and [Edit a record](docs/guide/10-maps-and-apis.md#edit-a-record).
- The map style's vector source asks for tiles up to zoom 16, where it asked up to zoom 18 (#595). Deeper zooms enlarge the zoom 16 tiles, whose grid is 15 cm or less: half a pixel when the map shows zoom 18. Tiles from zoom 14 are not simplified, so zoom 17 and 18 tiles drew the same shapes, and each was a whole level of uncached tile requests more while a user zoomed in. RINF's geometries (two vertices, segments of 47 m and more) draw the same at zoom 18; a line with a vertex every 50 cm shows steps of a pixel or two from zoom 20. A client with its own style is not affected.
- An unfiltered map tile of a warmed dataset is drawn from the facet index's feature table, with no SPARQL query (#599): the features whose boxes meet the tile, each with the geometry it draws there. A feature with several geometries on the alternative it is drawn from (a track on two sections) is drawn in the tiles of each with the one there, as the query drew it. The tiles are the same bytes (124 tiles of z6 to z15 compared on RINF). On RINF's eight countries with RINF Atlas's 31 collections (4 cores, in a container, not for quoting), 9 uncached tiles of `all` take 12 to 42 ms at z15 instead of 54 to 139 ms (Brussels 12 ms, was 54), 17 to 75 ms at z12 instead of 182 to 462 ms, 30 to 117 ms at z9 instead of 248 to 910 ms, and 85 to 152 ms at z6 around Paris and Frankfurt instead of 2.6 and 4.3 s. Tiles with a filter the index cannot answer (see #600 above), tiles of a collection with a geometry outside CRS84, tiles before the warm-up has made the index, and those of a caller who may read only some graphs keep the query.
- Map tiles can be revalidated and are drawn once (#595). A tile answer has an `ETag` from the data version, the caller's grants and the request, and `Cache-Control: no-cache`; a caller limited to some graphs or rows gets `private` and a tag of the answer's bytes, which tells nothing of hidden data. A matching `If-None-Match` gets `304` with no body before any tile work. The gzipped answer is kept, so a repeat gzipped request no longer gzips again. Several requests for the same new tile wait for the one that draws it. The tile cache drops the least recently used tiles first, where it dropped the oldest. `/$/stats/{name}` counts the layer tiles drawn as `mapTilesMade`. See [the tiles](docs/server.md#vector-tiles).
- The map's facet index keeps the one geometry a tile draws of each feature, points included (#598): of the first way and alternative that gives the feature one, the most detailed, for the collection's members after `tts:mostSpecificOnly`. Tiles do not read it yet; it is the first part of drawing them without a SPARQL query (#593). `mapCaches` in `/$/stats` and `/$/metrics` now counts these geometries and the grid that finds features in a window, which it left out (#573). See [the memory parts](docs/server.md#operations).
- A feature with more than one distinct value of a values facet is `__mixed__` in a coloured tile's `value` (#589), where it had the least of its values as text, which the legend did not show. Tiles coloured by a facet whose features each have one value are the same bytes.
- Uncached map tiles coloured by a facet, and tiles of collections that share a geometry path, are read faster (#558). A tile leaves out the classes that have no instance at all, reads classes of up to 100,000 instances first (unless the facet index names a few features near the tile, #557), and checks a single class of few instances as a bound value rather than a filter. On RINF's eight countries with RINF Atlas's shapes (31 collections, 4 cores, after #557), 9 tiles of `all` at z12 with running tracks coloured by speed take 0.35 s instead of 1.0 s around Paris, 0.24 s instead of 0.49 s around Brussels and 0.28 s instead of 0.56 s around Zurich; z9 and z15 stay as they were, within the runs' spread (z9 Zurich 1.0 to 1.4 s on both). The classes are counted on the first tile after a start (about 50 ms) and kept across writes; after a write only the classes that had no instance are counted again, so the first instance a write adds is drawn. The tiles are byte for byte the same.
- An uncached map tile is drawn from the features near it (#557): the warm-up's facet index keeps each collection's feature boxes on a grid, so a layer with no feature in the tile's window runs no query, a layer with a few names them, and a way narrowed to the few instances drawn from elsewhere (RINF's tunnels drawn from their section of line, 755 named in every tile) names only those near the tile. The tiles are the same bytes. On RINF's eight countries (4 cores), 9 z15 tiles of all 31 layers take 40 to 118 ms instead of 149 to 216 ms (Brussels 40 ms, was 149), 9 z9 tiles 199 to 974 ms instead of 385 to 2,154 ms; z12 is about the same. Tiles before the warm-up has made the index, or after a write until it is made again, are drawn as before.
- The REST API, GraphQL and the search builder (and so the Records page) read a dataset's records through the map's and the OGC API's one membership pattern (#534). Under `tts:mostSpecificOnly` (#448) they leave out the instances of a more specific class's dataset as the OGC API does, in lists, single records (a `404` there), writes' checks, searches and name lookups. Without the setting their answers are unchanged. See [the guide](docs/guide/10-maps-and-apis.md#file-a-feature-under-its-most-specific-class) and [the REST API](docs/server.md#rest-api-json-ld).
- After a write, until the map is warmed again, filtered facets and `/{ds}/tiles/features` no longer read every feature again (#559). The filters are tested on the new data; the facets they do not narrow are counted in the facet index of the data before the write, and the feature list takes its boxes from there, reading the geometries of added features only. On RINF's eight countries after a `PUT` of one graph, the first page of the feature list takes 0.74 s instead of 15.1 s, and a facet filtered by a country 2.8 s instead of 8.3 s. Both answers are then marked `"stale": true`, as unfiltered and box-only counts already were, and the feature list is no longer read fresh on such a request. See [the facets](docs/server.md#vector-tiles).
- After a write, the warm-up brings a computed facet (`tts:select`) and the geometry up to date for the changed features too, where it read them again whole when the write touched a predicate they read (#508): it follows the facet's pattern, its `EXISTS` included, from the feature to the quads the write added or removed, which the store now keeps for its last 64 commits instead of only their terms. On RINF's eight countries (4 cores), after a `PUT` of one country's graph with 1,000 random triples removed, a new box's facets are fresh within 6 s instead of 140 s. A fresh answer given before the collections are made again labels its values from the data as it is, not from the data before the write. See [the warm-up](docs/server.md#main-options).
- CI now fails when a pull request removes or renames a command, an option, an HTTP route or a SPARQL extension function without a deprecation (#553). They are listed in `crates/tripletrail-server/api/surface.txt`. An addition updates the file. A removal also needs a line in `api/deprecations.txt` that names the release which deprecated it. See [compatibility](docs/compatibility.md#for-contributors).
- A map tile cuts only the geometries that cross its edge (#594). A line or polygon inside the tile's window is kept as it is, one outside is dropped after a box test, and a line that crosses is cut segment by segment and keeps its order, where every geometry went through a boolean intersection that could split a line inside the window into pieces (a line that went out and back came out as a MULTILINESTRING). Polygons that cross still use the intersection. On RINF geometries (in a container, not for quoting) the clip and simplify step of a z9 tile takes 0.4 ms instead of 1.4 ms and 0.9 ms instead of 2.0 ms, and a z6 tile 7.6 ms instead of 12.3 ms, where simplifying is most of the time. Tiles with lines that leave the window and come back have fewer, whole parts; others are the same bytes.
- A term id kind value is free before 1.0, as the escape to more kinds (#514): the rows and columns of a query's result tables, which only live inside a query, now share one value and tell each other apart by a bit of the payload. Value 12 is kept for a later inline type (`xsd:time`, `xsd:gYear`, a period), which can then come after 1.0 behind new file versions. Stored ids keep their values, so stores read unchanged. A process now numbers result tables in 23 bits, wrapping, and a table holds at most 2^36 rows: before, from the 1,048,576th table a process made, the table's row ids were cut to another number and its rows found no values. See [Store formats](docs/store-formats.md#inside-the-dictionary-and-segments).
- CI runs the engine and server tests on Oxigraph's store in a job of their own, `test-oxigraph`, beside the rest of the tests (`test-main`) instead of after them (#586): about ten minutes less from a push to a green `test`. The required check `test` now passes when both jobs did.
- A filtered, coloured or `prop.` map tile of a warmed dataset is drawn from the facet index's feature table too, with no SPARQL query (#600), when the index answers each of its tests: values and range facets and `.missing`, with no graph, box or area scope. The features are tested in memory, and `value` and the `prop.` properties are what the query gave (a range facet's highest number, a values facet's one value or `__mixed__`). The tiles are the same bytes (496 tiles of z6 to z15 compared on RINF, coloured, with `prop.`, a range and `.missing`). On RINF's eight countries (4 cores, in a container, not for quoting), 9 uncached z12 tiles coloured by `maximumPermittedSpeed` take 19 to 82 ms instead of 82 to 186 ms (Paris 37 ms, was 115), and with a range filter 13 to 14 ms instead of 48 to 284 ms. Text filters, date ranges and filters scoped to a graph, box or area keep the query.
- `ORDER BY ?v LIMIT k` and numeric, date and date-time range filters are as fast inside `GRAPH <g>` as on the default graph (#533). The value-ordered columns they read are now kept per graph: a top-k or range filter inside `GRAPH <g>` (or `GRAPH <g> { … } FILTER(…)`) reads that graph's own column, built on first use and patched by writes to the graph. On RINF with one graph per class, the top 20 running tracks by speed take 0.9 ms inside `GRAPH` where they took 7.4 ms, and a speed and cant filter 1.8 ms where it took 9.2 ms. `GRAPH ?g` and queries with `FROM` are as before.

### Fixed

- The Records form no longer marks a key `*` (required) because the generated shapes have `sh:minCount 1` on it (#576). Generated shapes describe the data as it is and hold no write to it, so the form said a key was required and then saved it empty without a word. Now only a key the dataset's own shapes (or its pack's) require is marked, and a write that leaves it empty is flagged under its field (#624). `/{ds}/search/classes` gives `required` the same way.
- Paging the OGC API's items with `bbox`, or with any other filter, and `offset` returns every matching feature once (#592). Those pages came in no fixed order, so the pages repeated some features and left others out (13,504 features gave 10,000 distinct over a box of Austria and Luxembourg). They are now in the order of the features' IRIs; pages without a filter keep their order.
- `tripletrail shapes import-atlas` writes the same files on every run from the same folder (#560). Before, the `sh:alternativePath` lists it builds (the geometry paths behind `atlas:geometryFrom`, as `sh:inversePath` branches, and the later rounds) came out in another order each time, because a graph gives a property's values in the order of their blank nodes' labels, which differ on each parse. The pack meant the same, but a diff of two runs, or a client that compares the files to see whether a shape set changed, saw a change every time. The node shapes and the values of `atlas:geometryPath` and `atlas:geometryFrom` are now taken in the order of their IRI or text.
- `geof:distance` in metres or kilometres between geometries of a projected CRS whose unit is not the metre was the planar distance in the CRS's unit, called metres (#529): US survey feet for EPSG:2263 (New York Long Island), 3.28 times too large. It is now converted from the unit the CRS's definition gives, and matches PROJ to well under 1 mm per km on EPSG:2263. `geof:buffer` in metres, `st:ST_DistanceSphere`, `st:ST_DWithinSphere` and the spatial index's distance search convert alike. A CRS of unknown unit gives no value instead of a mislabelled number. See [CRS](docs/spatial.md#jena-spatialf).
- The web UI's top-bar tabs no longer run into the search box on laptop screens (#549). Tabs that don't fit go into a **More** menu at the end of the row, which carries the current page's name when that page is in it, instead of scrolling sideways out of sight behind a fade (#365). Screens 760 px wide and less keep their own row of tabs that scrolls.
- The map's data-quality facet reads every report graph the shapes name with `tts:qualityReport`, not only the first (#562). A dataset validated graph by graph, as RINF Atlas validates each infrastructure manager's graph and keeps its report in a named graph of its own, now names each report graph, and their results count together, with no combined graph to rebuild after each validation. One report works as before. See [the guide](docs/guide/10-maps-and-apis.md#show-data-quality-on-the-map).
- The Records page's class list counts a class's records in the graphs its grid reads (#577): the default graph, or every graph with `--union-default-graph`, as the search's results and the OGC API's `numberMatched` do. Before, `/{ds}/search/classes` counted every graph, so a class could say 11 and list 10, or say 1 and show "No records". The counts are made in the background, by the map's warm-up and after each write, so the list never waits more than a second for them. SHACL's own classes (`sh:NodeShape`) are left out of the list, and the page opens on the first class with records.
- A map tile at a low zoom no longer takes hundreds of megabytes (#603). Where a collection's geometry path has alternatives (a feature's own line, else its section's), the tile's query joined the collection's class to the union of the alternatives, and the union was read whole first: every geometry in the window, of every class. Each alternative now reads the class beside its window. On RINF's eight countries (4 cores), a z3 tile of the sections of line takes 1.3 s instead of 5.0 s, and the server's memory peaks 145 MB above where it was instead of 890 MB, keeping 140 MB instead of 490 MB after it; four z3 tiles of all 31 collections at once peak 220 MB above instead of 1.3 GB. 9 z3 tiles around Paris take 1.8 s instead of 6.6 s and 9 z4 tiles 3.8 s instead of 5.5 s; z6 to z15 stay as they were, within the runs' spread. The tiles are byte for byte the same.

## 0.3.0 - 2026-11-29

The map's facets at PostGIS speed, for every box, graph filter and write, with what RINF Atlas needs to draw its map from TripleTrail alone: a list of the features the filters keep with their extent, a pick of layers on one tile, counts of features without a location and instances filed under their most specific class. A server other machines reach no longer starts open for changes, every HTML page carries a content security policy, and outbound calls go through your proxy.

### Upgrading from 0.2.0

Read this first; everything else in this release works without changes.

- **A server other machines reach refuses to start open for changes (#401).** `tripletrail serve` on any address but loopback, the Docker image's `0.0.0.0:7878` included, stops with exit status 2 when writes or admin calls need no credential, and names what is open. Choose one before you upgrade: `--auth-config` to identify callers; both `--update-token` and `--admin-token` (`TRIPLETRAIL_UPDATE_TOKEN`, `TRIPLETRAIL_ADMIN_TOKEN`), which keeps reads public; or `--open` (`TRIPLETRAIL_OPEN=true`) to serve it open as before, with a warning. Loopback binds are unchanged. The Helm chart fails to install the same way unless `authConfig.enabled`, both tokens, or the new `open: true`. See [running it in production](docs/server.md#running-it-in-production).
- **Store format.** Unchanged: 0.3.0 opens 0.2.0 datasets as they are. Take a [store backup](docs/guide/13-production.md#backups) before you upgrade anyway, as [upgrading and rolling back](docs/guide/13-production.md#upgrading-and-rolling-back) describes.
- **Memory.** After the map's warm-up a server holds more, for the facet index that answers a box from memory (on RINF's eight countries with RINF Atlas's shapes, 2.3 to 2.5 GB instead of 1.35 GB), and the warm-up takes longer (about 6.5 minutes there instead of 4). `/$/stats` and a `maxMemory` quota now count the map's caches and the string ranks too (`mapCaches`, `stringRanks`), so a dataset reaches its quota sooner. A Graph Store `PUT` that replaces a graph of up to 1,000,000 quads is one transaction, which holds the graph's old and new quads in memory while it writes.
- **Stale facets.** After a write, a box's facets are answered from the data before it, marked `"stale": true` as the unfiltered counts already were, until the map is warmed again. A client that shows counts can show that they are being brought up to date.
- **HTML pages.** Every HTML answer carries the web UI's `Content-Security-Policy`, which runs no inline script, and every answer carries `X-Content-Type-Options: nosniff`.
- **`shapes import-atlas`** now sets `tts:mostSpecificOnly` and hides the generated shapes from the map. Import RINF Atlas's pack again to get 31 layers instead of 45, with each instance in its most specific collection only.

### What you can do now

- **Draw RINF Atlas's map from TripleTrail**: `GET /{ds}/tiles/features` lists the features the filters keep, with the box around them; `/{ds}/tiles/all/…?collection=A&collection=B` gives only those layers and `allZoom=A` draws one at every zoom; facets count the features without a geometry (`unlocated`); and `tts:mostSpecificOnly` files an instance under its most specific collection only. See [list the features the filters keep](docs/guide/10-maps-and-apis.md#list-the-features-the-filters-keep) and [the facets](docs/server.md#vector-tiles).
- **Run it behind a proxy**: `--outbound-proxy env|URL` (HTTP CONNECT, `socks5://`, `socks5h://`) and `--outbound-ca`/`--outbound-ca-system` for a TLS-inspecting proxy, for single sign-on, OTLP, replication, shapes from git and shape reviews. See [behind a proxy for outgoing calls](docs/guide/13-production.md#behind-a-proxy-for-outgoing-calls).
- **Ask for the period of any temporal value**: `?x tt:hasPeriod ?p` reads OWL-Time, DCAT and schema.org writings alike, also at the end of a path. See [valid on a day](docs/guide/03-data.md#valid-on-a-day).
- **Let the schema write the lift**: `tripletrail schema lift DIR --namespace IRI` writes the Facade-X `CONSTRUCT` for XML files of a schema `schema xsd` lifted. See [let the schema write the lift](docs/guide/07-lifting.md#let-the-schema-write-the-lift).
- **Check what you run**: each release publishes CycloneDX SBOMs beside `SHA256SUMS`, and [the security model](docs/security.md) says what TripleTrail protects and what is left to the operator. [Upgrading and rolling back](docs/guide/13-production.md#upgrading-and-rolling-back) and the [compatibility and deprecation policy](docs/compatibility.md) say what to expect from the next releases.

### Performance

The map's facets answer at PostGIS speed. On RINF's eight countries with RINF Atlas's 31 collections (4 cores), a new box takes 24 ms at the median and 33 ms at p95 (v0.2.0: about a minute for the first box over a city), a graph filter 10 to 13 ms instead of 4 to 9 s, and the first facets after a write 19 ms instead of 0.56 s; after a `PUT` of one country's graph, a new box is fresh again within 6 s instead of 5 minutes. A bulk load of N-Triples is about 30 % faster, the spatial index takes half the memory, and building the full-text index peaks at 119 instead of 302 MiB on RINF Germany.

<details>
<summary>Every performance change (16)</summary>

- After a write, the warm-up brings the map's facet index of each collection up to date from the one before it, re-reading only the features the written quads can reach through the facets' and geometry's paths, before it makes the collections again (#508). A Graph Store `PUT` of up to 1,000,000 quads (was 100,000) that replaces a graph holding quads on the tripletrail store is one transaction that writes only the quads that change, so the store knows what it touched; other uploads above 100,000 quads are still bulk-loaded. On RINF's eight countries (4 cores), after a `PUT` of one country's graph (676,000 quads) with one triple more, the `PUT` takes 2.4 s instead of 3.3 s (holding 828 MB at its peak instead of 616 MB) and a new box's facets are fresh within 6 s instead of 5 minutes; with 1,000 of its triples removed, within 140 s, as computed facets that read the written predicates are still read again whole. See [the warm-up](docs/server.md#main-options).
- The map's first facets after a write answer at once (#502). Answered stale (#438), they are labelled with the labels kept for the data they were counted on, until the map is warmed again, instead of looking every value's label up again: that was 552 of the 563 ms of the first request. On RINF's eight countries with RINF Atlas's shapes (31 collections, 4 cores), after a `PUT` of one country's graph with one triple added, the first unfiltered facets of all collections took 16 to 63 ms (median 19 ms, five writes) instead of 0.56 to 0.95 s.
- The map's facets of a new box right after a write are answered from the facet index of the data before it, marked `"stale": true` as the unfiltered counts are, until the warm-up has made the new index (#501). The geometries of features on a box's edge are kept in memory with it, so a box reads no query. On RINF's eight countries (4 cores), after a `PUT` of one country's graph, the facets of all 31 collections in a new box take 12 to 37 ms instead of 0.8 to 4 s for the 5 minutes of the warm-up; the server holds about 125 MB more for the geometries. See [the warm-up](docs/server.md#main-options).
- The map's facets of a new box are counted from memory (#483): the warm-up keeps each collection's facet values and feature boxes, a box tests only the features on its edge against their geometries, and the collections are counted four at a time. On RINF's eight countries (4 cores) the facets of all 31 collections in 40 new boxes take 38 ms at the median and 52 ms at p95 (73 ms and 1.3 s before), with a graph filter 34 and 48 ms (78 and 215 ms), and in city boxes 43 to 95 ms instead of 1.1 to 6.8 s; the counts are unchanged. The warm-up takes longer there (about 6.5 minutes instead of 4) and the server holds more memory after it (2.3 GB instead of 1.35 GB before #478 and #483). See [the facets](docs/server.md#vector-tiles).
- The map's facets with `graph=` answer from the warm-up (#478): after the unfiltered counts, the warm-up counts each named graph's facets in five more minutes of its own, when the dataset has at most 32 named graphs, and keeps them until the next write as the unfiltered ones are (answered `"stale": true` after a write until the map is warmed again). Under a graph filter alone the other facets count over up to 50,000 kept features by name instead of 5,000. On RINF's eight countries (14 named graphs, 4 cores), the facets of all 31 collections for 0088, 0084 and 0081 took 10 to 13 ms instead of 4.9, 4.1 and 9.1 s on the first request, and section-of-line for 0087 2 ms instead of 18 s, with the same counts; the graphs added 115 s to the warm-up. The log line `map ready: …` ends `, and in each of its N named graphs`. See [the warm-up](docs/server.md#main-options) and [the guide](docs/guide/10-maps-and-apis.md).
- The first `bbox` facets after the map's warm-up no longer build every line a collection draws between two features (#479). The warm-up now reads the boxes of those `tts:lineBetween` lines and waits for them, so a window builds only the lines whose box meets it. On RINF Atlas's eight countries (31 collections, 4 cores), the facets of all collections for a new box over Brussels took 0.87 s instead of 1.58 to 1.76 s. Section of line alone took 0.5 s to make the line of each of its 43,576 sections, none of which needs one. Ghent took 0.87 s and Lyon 0.81 s, as before. The answers are the same.
- The map's facet panel answers at once after a write (#438): until the map is warmed again for the new data, unfiltered facet counts are those of the data before the write, marked `"stale": true`, and such an answer starts the warm-up again in the background instead of waiting for the dataset to keep still for 30 s. On RINF Atlas's eight countries, the first facets of all 31 collections after replacing one country's graph took 29.5 s. On OSM Norway (4 collections), the first request after an insert takes 8 to 11 ms instead of 297 to 342 ms, and the new counts are answered 361 to 512 ms after the write. A warm-up after a write makes the collections for the new data itself, instead of reading the ones answered while they are made again.
- The map's `graph=` filter under `--union-default-graph` (#437): the id executor now answers `GRAPH` under the union default graph, reading the named graph's own triples, and the filter is a `UNION` of `GRAPH <iri>` patterns instead of `VALUES … GRAPH ?g`. On a synthetic set (400k tracks and stations in 8 graphs), the first facets for one graph took 99–106 ms instead of 791–920 ms, for two graphs 143–188 instead of 1251–1524 ms, and for all collections 165–212 instead of 1074–1150 ms. The answers are the same.
- Building the full-text index needs less memory and time (#394). Each label is read and split into words once for all the resources that have it, each word is kept once until the posting lists are made, the lists grow by a quarter instead of doubling, and the pairs are numbered in place. On RINF Germany (11.7M quads, 572,000 labels), the build's heap peaked at 302 MiB to keep 128 MiB (2.4×); it now peaks at 119 MiB and keeps 89 MiB (1.3×), and takes 1.9 to 2.2 s instead of 3.0 to 3.3 s. The answers are the same.
- Range `FILTER`s on `xsd:date`, `xsd:dateTime` and `xsd:dateTimeStamp` values start from the matching literals, as numeric ranges do (#312): `FILTER(?d >= "2021-03-01"^^xsd:date && ?d < "2021-03-08"^^xsd:date)` over 1M orders takes 1.2 ms instead of 38 ms, and a six-hour date-time range 0.9 ms instead of 40 ms. Dates and date-times are kept apart, as XPath compares them, and the answers are the same.
- A bulk load's memory above `--memory-limit` (#241): the `tripletrail` binary's allocator gives freed memory back after 100 ms instead of 1 s (`MIMALLOC_PURGE_DELAY` overrides it). A load of 48.9M triples at `--memory-limit 256M` peaks at 877 instead of up to 1,142 MB and now finishes in a 1 GB cgroup; at 2560M it peaks at 1.13x the limit. `docs/store.md` says what the limit bounds: size a machine or cgroup at the limit plus 1 GB.
- A bulk load of N-Triples or N-Quads hashes the dictionary keys on the parsing threads and looks each one up once a block part, so the one thread that adds them to the dictionary is busy 7.6 s instead of 13.1 s (#419). 20M synthetic RINF-like triples on 4 cores load in 14.5 s instead of 20.7 s (median of 3), with the same store files and peak memory within 4 %. The generator is `crates/tripletrail-store/benches/gen_load.py`.
- The spatial index takes half the memory (#393): each tree is now a packed R-tree of 20-byte entries in one vector, instead of an `rstar` tree of about 47 bytes an entry. On OSM Norway the index went from 17.8 MB to 8.5 MB, with the same answers and the same query times; on 4 million boxes building it takes 0.42–0.48 s instead of 0.68–0.77 s. See [the spatial index](docs/spatial-index.md#the-packed-r-tree-393).
- The map's facets counted in memory are answered on the request's own thread (#490), instead of a thread per facet: a box with few or no features cost about 1 ms a collection in thread starts. On RINF's eight countries (4 cores), the facets of all 31 collections in 40 new boxes take 24 ms at the median and 33 ms at p95 instead of 35 and 44 ms, with a graph filter 26 and 32 ms instead of 34 and 40 ms. See [the facets](docs/server.md#vector-tiles).
- A spatial join on term ids with more than 64 million candidate pairs (`osm_track_landuse` on OSM Europe: 1.25M tracks, 33M landuse polygons) no longer keeps every polygon it reads, which filled 55 GB and timed out (#340). It splits its probe side along x and sweeps each half again until the candidates fit. On a synthetic set with the cap lowered, it took the same time at 450 MB instead of 3.4 GB. A join on term ids that runs past 5 s logs each step to standard error as it ends (`tripletrail-spatial: slow join, at … s: …`).
- Map facets for a new box (#436): `/{ds}/tiles/facets?…&bbox=…`, which the map sends after each pan with *Limit to view*, tests the box beside each of a collection's geometry paths, where the spatial index answers it, instead of after their union, where it tested every geometry in the store; the index's estimates no longer let a few geometries far off the map (RINF's schematic drawings in pixel units) make every box look like the whole store; and the index keeps the geometries a box test passed until the next write, so a box is tested once rather than once per path and query. All of RINF (42.9M triples) with the RINF Atlas pack, 44 collections, first request for a box on 4 cores: Brussels 114 s → 2.4 s, Ghent 0.95 s, Munich 3.1 s, Lyon 1.3 s, with the same answers. A tile request with `bbox=` gains the same way.

</details>

### Added

- [Store formats](docs/store-formats.md) (#507) lists every file a store keeps on disk. For each one it gives the tag, the code that writes and reads it, and whether it is final for 1.x, a cache built again when needed, or changing before 1.0 (#456, #513, #514, #6). It also says how a later 1.x adds to a store without a break: a new file version that older builds refuse, or a new checkpoint file they ignore. Two gaps found before 1.0: the write-ahead log has no line kind older builds skip (#513), and all 16 term id kinds are taken (#514). #491, #492, #493, and #494 as a file of its own, are new checkpoint files that need no break.
- `GET /{ds}/tiles/features` lists the features that the map's filters keep, with the box around all of them (#447, for RINF Atlas's results list and its "zoom to results"). It takes the parameters of `/{ds}/tiles/facets?collection=…` plus `limit` (at most 500), `offset` and `lang`, and answers `total`, `bbox` and a page of features with their IRI, collection, class, label and a place for a marker. On RINF's eight countries with RINF Atlas's shapes (31 collections, 4 cores, warm server), the first 500-row page and the extent of all collections took 3 ms at the median and 8 ms at p95 for 40 new boxes, 5 to 18 ms in five city boxes, and the next page 1 to 14 ms; unfiltered (636,316 rows), the first page took 0.24 to 0.46 s and the next 3 to 9 ms. The totals equal the facets' counts in every box, and the facets' own times are unchanged (p50 21 to 24 ms and p95 25 to 31 ms, against 26 ms and 32 to 35 ms on main). See [the tiles reference](docs/server.md#vector-tiles) and [the guide](docs/guide/10-maps-and-apis.md#list-the-features-the-filters-keep).
- Outbound calls through a TLS-inspecting proxy or a SOCKS5 proxy (#433). `--outbound-ca FILE|DIR` adds CA certificates (PEM, DER, or a directory of them) to Mozilla's roots for single sign-on, OTLP, replication, shapes from git and shape reviews, and `--outbound-ca-system` adds the operating system's trust store. A certificate webpki rejects stops the server at start, naming the setting and the file. `--outbound-proxy` takes `socks5://` and `socks5h://` URLs, with a user name and password. Both are off by default. See [chapter 13](docs/guide/13-production.md#behind-a-proxy-for-outgoing-calls) and [outbound proxy](docs/server.md#outbound-proxy).
- Each release publishes a CycloneDX SBOM of the binary's crates and one of the Python package's (#441), `tripletrail-<version>.cdx.json` and `tripletrail-python-<version>.cdx.json`, beside `SHA256SUMS`. A daily `cargo audit` of both lock files opens an issue on a new advisory, also when no code changed. See [the guide](docs/guide/01-install.md#from-a-release).
- The map's facets count the features without a geometry (#445): each collection's answer carries `unlocated`, under the same filters and graph filter as `features`, and a request for several collections their sum. A `bbox` or `area` filter keeps only located features, and `unlocated` is then `null`. See [the guide](docs/guide/10-maps-and-apis.md#narrow-facets-and-tiles-to-an-area-a-graph-or-a-text) and [the facets](docs/server.md#vector-tiles).
- Pick the layers of an `all` vector tile (#444): `/{ds}/tiles/all/{z}/{x}/{y}.mvt?collection=A&collection=B` gives only those collections' layers, and `allZoom=A` draws a collection at every zoom in that request, below its `tts:minZoom`. An unknown name is a `400` that names it. Without them a tile is unchanged. RINF Atlas can draw the classes a user picks from one tile source.
- `--outbound-proxy env|URL` sends the server's own outbound calls through a forward proxy, off by default (#141). Those calls are single sign-on discovery, keys and tokens, OTLP traces, replication, shapes from git, and shape reviews. HTTPS goes through a CONNECT tunnel. Basic credentials can come from the URL, `--outbound-proxy-password` or `--outbound-proxy-password-file`, and are never logged. `--outbound-no-proxy` (or `NO_PROXY` with `env`) takes hosts, domains, `*`, IP addresses and CIDR ranges, each with an optional port. The startup log names the proxy, and errors name it when it fails or answers 407. See [outbound proxy](docs/server.md#outbound-proxy) and [chapter 13](docs/guide/13-production.md#behind-a-proxy-for-outgoing-calls).
- [Security model](docs/security.md) (#405): what TripleTrail protects (data, credentials, AI keys, backups, logs), its trust boundaries, the attacker cases and what defends each, and the operator's part. The pull request template has a security checklist for changes that add an endpoint, an outbound request, a file option or HTML built from data.
- `?x tt:hasPeriod ?p` (#301): the period of an OWL-Time instant or interval however it is written (the five XSD writings, a date-time description, a Unix or nominal time position, a beginning and an end or a beginning and a duration, `time:hasTime`), or of a DCAT period of time or a schema.org event. Several writings of one instant give their intersection. It may end a path, `?track era:validity/tt:hasPeriod ?p`, so RINF's validities no longer need `(time:inXSDDate|time:inXSDDateTimeStamp)` by hand. See [the guide](docs/guide/03-data.md#valid-on-a-day) and [D.4](docs/function-matrix.md#d4-temporal-300).
- `tripletrail schema lift DIR --namespace IRI` writes the Facade-X `CONSTRUCT` that lifts an XML file of a schema from the shapes, provenance and concept schemes `schema xsd --out DIR` made (part of #277): an entity per element with a node shape, linked as the schema nests them, values typed as the shapes type them, and enumeration values as their SKOS concepts. The data conforms to the same shapes. See [the guide](docs/guide/07-lifting.md#let-the-schema-write-the-lift).
- The server's routes are one table, `tripletrail_server::routes` (#402), and the access-control leak suite (`cargo test -p tripletrail-server --test leaks`) asks every one of them as a caller who may read only some of the data, or names why not. A new endpoint fails the suite until it is asked there, and a router's match arm missing from the table fails it too. The suite now also asks the MCP endpoint, the SHACL service, the example queries, Linked Data IRIs, the admin routes and the workspace routes; they answer alike with and without the hidden data.
- File an instance under its most specific collection only (#448): `tts:mostSpecificOnly true` on a pack's or the dataset's own `tts:ShapeSet` leaves an instance out of a collection when it is also in a shown collection of a proper subclass (`rdfs:subClassOf`, transitively, in the data and the shapes). The map's tiles, facets and searches and the OGC API agree on it, as they read every collection through one pattern. `shapes import-atlas` sets it, as RINF Atlas files each instance under its most specific class. Without it nothing changes.

### Changed

- The Facade-X XML, HTML and spreadsheet readers, the GML, KML and MARC readers, and TriX uploads use quick-xml 0.42 (#459), whose events give names and text as strings. The output is unchanged. The vendored oxrdfxml and sparesults stay on 0.41.
- **Breaking default: a server other machines reach refuses to start open for changes (#401).** `tripletrail serve` on any address but loopback, the Docker image's `0.0.0.0:7878` included, now stops with exit status 2 when writes or admin calls need no credential, and names what is open. To upgrade, choose one: `--auth-config` to identify callers; both `--update-token` and `--admin-token` (`TRIPLETRAIL_UPDATE_TOKEN`, `TRIPLETRAIL_ADMIN_TOKEN`), which starts with a note that reads stay public; or `--open` (`TRIPLETRAIL_OPEN=true`) to serve it open as before, with a warning. Loopback binds are unchanged. The Helm chart fails to install the same way unless `authConfig.enabled`, both tokens, or the new `open: true`. See [running it in production](docs/server.md#running-it-in-production).
- `/$/stats` and `/$/metrics` count more of a dataset's heap in its memory, and so does a `maxMemory` quota (#392). Two new parts are counted: `stringRanks`, the order of the IRIs and strings that `MIN`, `MAX` and `ORDER BY` read, and `mapCaches`, the map's and the OGC API's collections, tiles, facet counts and labels of the dataset. The full-text index is counted by the room its word lists take, not their length. On RINF Germany after the map's warm-up, `memoryBytes` went from 24 % under the heap heaptrack measures to 5 % over it (152.6 MiB against 145.1 MiB). Over a quota, the map's caches stay and the engine's derived indexes go first, as before.
- `tripletrail shapes import-atlas` gives a map with RINF Atlas's own layers (#446): the set hides the generated shapes from the map (`_set.ttl`, `tts:hidesGenerated tts:Reader-Map`), so RINF's eight countries show the atlas's 31 classes instead of 45 layers that included `NetPointReference` and `Point`. The four record facets (the load capability and the raised pantographs at each speed, of running tracks and tracks) are not carried over, as a facet holds single values: standard error names each on a `not carried over` line instead of counting them, for RINF Atlas to keep.

### Fixed

- The map's facets are no longer answered stale with no end when the warm-up after a write cannot finish (#511). When it ran out of its five minutes, or a collection's facet index or counts failed (a memory limit, a query error), the counts and facet index from before the write stayed, and every request for that collection was answered from them, marked `"stale": true`, until the next write or restart, each starting the whole warm-up again. Now, when a warm-up is over, done, failed or out of time, what is kept of the data before it is dropped: such a collection is counted on the data as it is (slow, but current, as before #501), and the facet indexes of collections the shapes no longer have give their memory back. See [docs/server.md](docs/server.md).
- A section of line lists its rolled-up facets in the same order on every start (#503). When two parts roll up a facet of the same key, as RINF's running tracks and tracks both have `lineCategory`, the parts now go in the order of their shapes' IRIs instead of the order the shapes graph gave them, which changed from one start to the next. Before, `lineCategory` came with the running tracks' `sh:order` (820) or the tracks' (680), so it moved in the list. Now it is always the running tracks'.
- The Map page's count beside a layer is what the map draws (#464): the features under the layer's filters and the drawn area, from the facets, whether its filter panel is open or not. Before, a closed panel showed the class's instance count, which ignored the filters and the area and included features without a geometry. Those are now shown apart under the layer, "· 2 without a location". See [the guide](docs/guide/10-maps-and-apis.md#the-map-page).
- A response header whose value is not ASCII is left out (with a log line) instead of failing the answer, and the server's other `unwrap`/`expect` calls on request paths answer with an error instead of panicking (#400). `tripletrail-server` now denies `unwrap`, `expect` and `panic!` outside tests.
- The map's facets are fresh again after a write (#476). One warm-up of a dataset now runs at a time: the map watch's and the one a stale answer starts no longer count every collection twice at once and slow each other down. Before, under that load, a computed facet of `section-of-line` failed on its time limit. Because counts with a failed facet were never kept, that collection was answered the counts from before the write until the next write. Counts whose only failures are timeouts remembered for that data version are now kept, as the next count would fail the same way, and a collection counted with any other failure is no longer answered stale. On RINF Atlas's eight countries, after a graph is PUT again, all 31 collections are fresh 104 s after the write. Before, they were still stale when the measurement stopped, 312 s after it. The first filtered request after the write takes 7.7 s instead of 8.7 s (both builds measured on main at 1a04275 and one after the other).
- `python/Cargo.lock` had fallen behind a dependency bump (`wkt` 0.15), which the release's `--locked` build of the Python package refuses. CI now fails a pull request that leaves it behind.
- Every HTML page carries a `Content-Security-Policy` and `Referrer-Policy: same-origin`, not only the web UI's (#404). This covers the describe, Linked Data and OGC API pages built from data and the update's answer. The policy runs no inline script, so a value holding markup or a `javascript:` link cannot run script on the server's origin. Every answer carries `X-Content-Type-Options: nosniff`. See [docs/server.md](docs/server.md#running-it-in-production).
- `tripletrail`'s command line parses on clap 4.6.9 in a debug build's test threads (#462). The 117 options of `serve` are five groups now, so clap's generated code for them needs about 1.3 MB of stack instead of more than the 2 MiB a test thread has; the options, their help and `--config` are unchanged. clap is 4.6.9.

### Documentation

- [Upgrading and rolling back](docs/guide/13-production.md#upgrading-and-rolling-back) in the production chapter of the user guide (#432): back up, upgrade with the binary, Docker or Helm, check, and roll back by putting the store backup in place for the older binary. A [compatibility and deprecation policy](docs/compatibility.md) says what counts as public API, that a deprecation lasts at least one minor release before 1.0 and until the next major release from 1.0, and how it is announced; the pull request template asks for it.

## 0.2.0 - 2026-11-28

Records you can browse and edit from the shapes, **Add data** for any file, map tools (draw an area, measure, a time slider, export and cite), periods for "valid on a day" queries, AI agents over MCP, schema lifting from XSD, JSON Schema, OpenAPI, ASN.1 and PostgreSQL, and a store that takes about a fifth of the space. The id executor is now the default.

### Upgrading from 0.1.0

Read this first; everything else in this release works without changes.

- **Store format.** 0.2.0 opens 0.1.0 datasets as they are. The files it writes (dictionary formats 5 to 7, segment format 5) are refused by 0.1.0, so take a [store backup](docs/guide/13-production.md#backups) before you upgrade, and keep it until you no longer need to go back.
- **WKT in binary form by default.** A new dataset keeps WKT literals as geometries (`--render-wkt` is the default); `tripletrail load --keep-wkt-text` keeps the text as before. Existing datasets keep their setting.
- **The id executor is the default.** `--executor spareval` (or `TRIPLETRAIL_EXECUTOR=spareval`, or `#pragma tt.executor spareval` on one query) sends every query to the evaluator as before. A large answer is now held whole before it is written: a timeout while it is written answers 503 instead of a cut body, and its first byte comes later while the whole answer comes sooner.
- **Host names and browsers.** A server without `--auth-config` answers only for its own host names. Behind a reverse proxy that passes its own host name to a server on `127.0.0.1`, add `--allowed-host <name>`. Changes posted by a page of another site are refused (403), whatever the caller signs in with; add that site to `--cors` if it should be allowed. See [browsers and host names](docs/guide/13-production.md#browsers-and-host-names).
- **OGC API items** carry only the collection's facets by default, each IRI as its label; `properties=*` gives every property with IRIs, as 0.1.0 did. EPSG:4326 coordinates that are whole numbers are written as integers (`1`, was `1.0`).
- **Low-zoom map tiles** (below zoom 8, over 1,000 features) give each feature a numeric id in place of `iri`; `/{ds}/tiles/iris/{collection}?id=N` turns it back into an IRI.
- **Answers that change in detail**, each now as Jena and Fuseki give them: `SAMPLE`, `IF` and `COALESCE` return the stored term as written (`22.40`, `28.0e0`) instead of its canonical form; sums of doubles are exact and rounded once, so the last digit can change; `GROUP_CONCAT` joins its strings in order of their text; a negated property set gives one row per matching triple; rows with equal `ORDER BY` keys may come in another order.
- `GET /$/sso` answers `{"signIn": [], "signedIn": null}` instead of 404 on a server without browser sign-in.

### What you can do now

- **Browse and edit records** on the new Records page: a grid per class, sorted, filtered and downloaded as CSV, and forms drawn from your shapes that check a record before it is saved. The REST API takes `?dry=true`, and GraphQL has mutations. See [the Records page](docs/guide/10-maps-and-apis.md#the-records-page) and [mutations](docs/guide/10-maps-and-apis.md#write-records-with-mutations).
- **Add any file** from the Datasets page: RDF loads, and CSV, JSON, XML and other files open the Import page with a lift drafted in the file's own vocabulary, or drafted by your AI service with **Draft with AI**. See [import a file in the web UI](docs/guide/07-lifting.md#import-a-file-in-the-web-ui).
- **Lift schemas to OWL and SHACL**: `tripletrail schema xsd|jsonschema|openapi|asn1` and `tripletrail schema database` for a PostgreSQL schema's comments, keys and constraints; Python's `run_mapping` reads PostgreSQL tables. See [a database's own semantics](docs/guide/07-lifting.md#a-databases-own-semantics) and [a schema file's own semantics](docs/guide/07-lifting.md#a-schema-files-own-semantics).
- **Work on the map with tools**: draw an area to filter every layer by, select by the features of another layer, measure lengths and areas, read coordinates in any EPSG code, scrub a time slider, export a PNG with legend and scale bar, and cite the map. Facets of parts roll up to their parent (a section of line by its tracks). See [draw an area, measure and read coordinates](docs/guide/10-maps-and-apis.md#draw-an-area-measure-and-read-coordinates), [show the features of a time](docs/guide/10-maps-and-apis.md#show-the-features-of-a-time) and [filter a line by its tracks](docs/guide/10-maps-and-apis.md#filter-a-line-by-its-tracks).
- **Ask "valid on a day"** in one call: `tt:period` and Allen's relations over any temporal values. See [valid on a day](docs/guide/03-data.md#valid-on-a-day).
- **Serve AI agents** with `tripletrail serve --mcp`: read-only Model Context Protocol tools at `/{ds}/mcp`, under the caller's rights. See [AI agents: MCP](docs/guide/10-maps-and-apis.md#ai-agents-mcp).
- **Brand your server**: name, logo, colour, banner, footer links, start page, example queries and a stylesheet of your own. See [branding your server](docs/guide/13-production.md#branding-your-server).
- **Run it**: set a dataset's limits in the web UI, see where a store's bytes go with `tripletrail disk-usage`, follow a long load by its progress line, and let a dataset over its memory quota drop its derived indexes before it refuses writes. See [limits](docs/guide/13-production.md#limits) and [disk space](docs/guide/13-production.md#disk-space).
- **Compare validation runs**: `validate --stats` counts distinct focus nodes, names every shape with a stable IRI and gives each result a finding key and a summary. See [validate with SHACL shapes](docs/guide/06-validation-and-reasoning.md#validate-with-shacl-shapes).
- **Install the JavaScript client from npm**: `npm install @matdata/tripletrail-client`. The Python package is not on PyPI yet; `pip install ./python` builds it from a checkout.
- **TripleTrail Enterprise**: build row rules on the Access page without Turtle and preview what each caller would see before saving. See [try a rule before you save it](docs/guide/12-access-control.md#try-a-rule-before-you-save-it).

### Performance

Most queries are now answered straight from term ids, and more of one query runs on several cores. On the benchmark of #11, Trainmarks' largest CONSTRUCT takes 419 instead of 953 ms and BSBM's business-intelligence query 2 2.3 instead of 7.5 ms, with the same answers on every query. A new store of an OpenStreetMap extract of Norway takes 155 MB instead of 731 MB. OGC API items pages are up to 3.6 times as fast at less than half the size, map tiles go gzipped (2,481 to 401 KB at z6 on RINF), and the first search after a start takes 37 ms instead of 6.9 s.

<details>
<summary>Every performance change (65)</summary>

- Under `--executor ids`, an expression the evaluator's own code computes on ids (`IF` with a string test or `LANG`, `COALESCE` over such an `IF`) that reads a value an `OPTIONAL` may leave unbound, or a variable no pattern binds, runs on ids (#11). An unbound value was taken for a row the ids can't read, which sent the whole query to the evaluator. On 200k synthetic items, `BIND(IF(?s < "s50", ?p, ?q) AS ?x)` over an optional `?p` takes 122 instead of 600 ms, and the count per value of `IF(LANG(?l) = "en", ?p, 0)` 65 instead of 515 ms. Of the 944 `IF`/`COALESCE` queries of the reviewers' kit, 773 run on ids instead of 470.
- An `ORDER BY` of integers or decimals the store keeps in its dictionary (`xsd:int`, `xsd:long` and the other types derived from `xsd:integer`, `"+7"`, `".5"`) sorts their values as numbers on term ids (#11), instead of comparing each pair of terms as the evaluator does. Equal values written differently and mixes of integers and decimals still keep the evaluator's order. On 300k synthetic items with `xsd:long` values, the ten largest take 86 instead of 797 ms, and a page at offset 1,000 76 instead of 848 ms.
- `SUM`, `AVG`, arithmetic and comparisons of integers and decimals the store keeps in its dictionary run on term ids (#11), under both executors: `xsd:int`, `xsd:long` and the other types derived from `xsd:integer` (read as integers, as the evaluator reads them), and integers and decimals not in their usual form (`"+7"`, `"007"`, `".5"`). They used to send the query to the evaluator. A cast of such a stored term (`xsd:decimal(?v)` keeps its text) still does. On 300k synthetic items with `xsd:int` and `xsd:long` values, the sum per group takes 84 instead of 305 ms, the average per group 72 instead of 400 ms, and the ten groups with the largest sum of a product 143 instead of 659 ms.
- Under `--executor ids`, an `ORDER BY` of sums or averages of doubles (terms the query makes up) compares them as numbers instead of as terms (#11). On 133k synthetic orders, the ten customers with the largest total amount take 33 instead of 36 ms and by average 33 instead of 38 ms, as fast as the default executor.
- Transitive paths over an alternative of predicates and their inverses (`?s (ex:a|^ex:b)* ?o`, `(ex:a|ex:b)+`) are answered on term ids (#11), as single predicates are: each level follows every predicate's edges. They used to send the query to the evaluator. A search from a constant end that reaches most of the graph now reads all the edges once, and a filter on the values a path starts from is applied before the path, for single predicates too. On a random graph of 200,000 nodes and 300,000 edges, `(ex:a|^ex:b)*` from a constant takes 83 instead of 192 ms, `(ex:p|ex:q)+` between two variables 0.4 instead of 6.3 s, and the path from labelled nodes with a filter on the label 1.7 instead of 5.4 s.
- Under `--executor ids`, an `IF` or `COALESCE` with a part the term kernels don't decide themselves (`IF(LANG(?l) = "en", …)`, a comparison of strings, an error in the condition) is computed on term ids with the evaluator's own expression code (#11), as other expressions of the values alone are. It used to send the query to the evaluator. On 133k synthetic orders, `IF(LANG(?l) = "", ?l, "x")` takes 43 instead of 103 ms and a `COALESCE` over an `IF` on `STRENDS` 94 instead of 262 ms; the W3C queries `if01`, `if02` and `coalesce-empty` now run on ids.
- `FILTER EXISTS { … FILTER(e) }` and `FILTER NOT EXISTS { … }` whose filter reads a value of the outer row (`EXISTS { ?o ex:amount ?a FILTER(?a > ?q) }`) run on term ids (#11), under both executors: the filter runs on the outer rows joined with the pattern's. It used to send the query to the evaluator. On 133k synthetic orders, such an `EXISTS` takes 49 instead of 198 ms, its `NOT EXISTS` counted 23 instead of 139 ms, and a count per customer with a string test against the outer quantity 61 instead of 345 ms.
- An `ORDER BY` of a column with values of several kinds (numbers and strings, integers and doubles, date-times with and without a time zone), blank nodes or literals of other datatypes is ordered on term ids (#11), in the evaluator's own order of terms: each distinct term is decoded and ranked once. It used to send the query to the evaluator. Different terms that order as equal (`1` and `1.0`) are still left to it. On 133k synthetic orders, the amounts and quantities together in order take 461 ms instead of 1.7 s, and the first ten distinct objects of every triple 280 ms instead of 1.9 s. Under `--executor ids`, `SELECT DISTINCT … ORDER BY … LIMIT` keeps only the first distinct rows instead of ordering every row (`DISTINCT ?c` of 133k orders with `LIMIT 10`: 7 instead of 40 ms).
- Under `--executor ids`, a `FILTER` of an expression of the values alone that the id kernels don't decide themselves (`TZ`, date-time and duration arithmetic, a comparison of date-times with and without a zone, a double division) is decided on term ids with the evaluator's own expression code (#11), by its effective boolean value. It used to send the query to the evaluator. On 133k synthetic orders, orders placed more than 30 days into the year take 55 instead of 121 ms, and a count with `FILTER(?amount / ?qty > 10)` 10 instead of 126 ms.
- Under `--executor ids`, a `BIND` or `SELECT` expression the id kernels don't compute themselves but that depends on its values alone (`TZ`, `TIMEZONE`, date-time and duration arithmetic, `IN`, `sameTerm`, `LANGMATCHES`, a double division) is computed on term ids with the evaluator's own expression code (#11), each distinct input once. It used to send the whole query to the evaluator. `NOW`, `RAND`, `UUID`, `STRUUID`, `BNODE`, `IRI`, `EXISTS` and custom functions still do. On 133k synthetic orders, `TZ` of the order date takes 53 instead of 175 ms, the date plus one day 67 instead of 275 ms, and the amount divided by the quantity 115 instead of 368 ms.
- The casts to `xsd:date` and `xsd:time` (`xsd:date(?d)` of a date-time, a date or a string) are computed on term ids (#11), with the evaluator's own cast code, as the other casts are. It used to send the query to the evaluator. On 133k synthetic orders, the date of every order takes 63 instead of 244 ms, and a count of orders per day 23 instead of 142 ms.
- Under `--executor ids`, an `ORDER BY` of a number a `BIND` computes runs on term ids (#11), as an order on such an expression already did. Before, the whole query went to the evaluator. A computed value whose id isn't inline (a double made up for the query, a string) still leaves the order to the evaluator. On 133k synthetic orders, `BIND(?q * 3 AS ?x)` ordered by `DESC(?x)` with `LIMIT 10` takes 13 instead of 229 ms, and `BIND(YEAR(?d) AS ?y)` ordered by `?y` 18 instead of 291 ms.
- `MIN` and `MAX` of date-times and dates are computed on term ids (#11), by instant, when a group's values are all alike (all with a time zone or all without, all dates or all date-times). Two writings of one instant and other mixes are still left to the evaluator. On 133k synthetic orders, the first and last order date take 5 instead of 489 ms, and the last order date per customer 16 instead of 309 ms.
- Under `--executor ids`, an `OPTIONAL { … FILTER(e) }` whose filter compares with a value from the left side runs on term ids too (#11), on the joined rows, and its counts are counted on ids under both executors. On 133k synthetic orders, `?o ex:qty ?q OPTIONAL { ?o ex:label ?l FILTER(?q > 50) }` takes 51 instead of 156 ms, its `COUNT(?l)` 20 instead of 110 ms, and with `&& STRSTARTS(?l, "item 1")` 43 instead of 177 ms.
- `FILTER EXISTS` and `FILTER NOT EXISTS` whose pattern holds `FILTER`s or nested `EXISTS` run on term ids (#11), under both executors, when every value those filters read that the outer row binds is bound by the pattern itself (for a filter in an inner group, by that group). Before, only a basic graph pattern did. On 133k synthetic orders, a count with `EXISTS { ?o ex:label ?l FILTER(?l = "item 5") }` takes 8 instead of 141 ms, a nested `EXISTS` 15 instead of 231 ms, and a `NOT EXISTS` over a join with `STRSTARTS` 31 instead of 343 ms.
- `GROUP_CONCAT` of a variable, with `DISTINCT` and `SEPARATOR`, is computed per group on term ids (#11), into a simple literal, its text counted against the query's memory. A group with a value that is no string is still left to the evaluator. On 133k synthetic orders, `GROUP_CONCAT` of the labels per customer takes 60 instead of 155 ms, with `DISTINCT` 57 instead of 178 ms, and of the customers' names 33 instead of 120 ms.
- Under `--executor ids`, a `GROUP BY` over a `BIND` the kernels compute, with many distinct inputs, computes it on every row and groups on term ids (#11), instead of handing one row per distinct input to the evaluator. Few distinct inputs (16 rows or more each) are still counted per input first. On 133k synthetic orders with 21,000 distinct date-times, `GROUP BY (MONTH(?t) AS ?m)` takes 27 instead of 60 ms and `GROUP BY (HOURS(?t) AS ?h)` 23 instead of 68 ms; over 124,000 distinct amounts, `GROUP BY (ROUND(?a / 100) AS ?d)` takes 32 instead of 48 ms.
- `SECONDS` of an inline date-time is computed on term ids (#11), in filters, `BIND` and `SUM`, as an `xsd:decimal` with its milliseconds, as the evaluator gives it. It used to send the query to the evaluator. On 133k synthetic orders, `SUM(SECONDS(?t))` takes 9 instead of 94 ms and a count per customer of orders placed after the 30th second 23 instead of 227 ms.
- Under `--executor ids`, `STRSTARTS`, `STRENDS`, `CONTAINS` and `REGEX` with constant arguments are computed on term ids as `BIND` values too (#11), `true` or `false`, or unbound for a term that is no string. On 133k synthetic orders, a count grouped by `CONTAINS` of the customer's name takes 24 instead of 140 ms.
- Under `--executor ids`, `<p>?` and `^<p>?` with a constant end, or joined with a pattern that gives an end its values, are answered on term ids (#11): each start and the nodes one edge away. On 133k synthetic orders, a count over orders with a quantity under 50 and `ex:placedBy?` takes 42 instead of 125 ms.
- Under `--executor ids`, negated property sets (`?s !(ex:a|ex:b) ?o`, `^!ex:a`) are answered on term ids (#11), one row per triple whose predicate is not in the set. On 133k synthetic orders, a count per customer over such a path with a filter takes 41 instead of 164 ms.
- `SUM(DISTINCT …)` and `AVG(DISTINCT …)` of integers, decimals and doubles are computed on term ids (#11), each value once, as the evaluator tells values apart (by datatype and value). They used to be left to the evaluator. On 133k synthetic orders, `SUM(DISTINCT ?qty)` per customer takes 25 instead of 164 ms and `AVG(DISTINCT ?qty)` 32 instead of 179 ms.
- Under `--executor ids`, `GRAPH <g> { … }` and `GRAPH ?g { … }` are answered on term ids (#11): the pattern on that graph's quads, or on each graph's with its name in `?g`. On 133k synthetic orders in 8 graphs, `GRAPH ?g { ?o ex:qty ?q }` takes 50 instead of 90 ms and a join in one graph 18 instead of 40 ms.
- Under `--executor ids`, an alternative of predicates and their inverses (`?s ex:a|^ex:b ?o`) is answered on term ids (#11), as the union of the predicates' pairs without duplicates, as the evaluator gives it. On 133k synthetic orders, `?o ex:placedBy|ex:qty ?n` takes 85 instead of 175 ms.
- `AVG` of integers and decimals is computed on term ids too (#11), as the evaluator divides the exact sum by the count (Jena's decimal division: exact, else 24 fraction digits). It used to give up on every group whose average does not end, which is most of them. On 133k synthetic orders, `AVG` of a quantity per customer takes 35 instead of 200 ms.
- Under `--executor ids`, joins, `OPTIONAL` and `MINUS` on a variable a side may leave unbound (`VALUES` with `UNDEF`, a value an `OPTIONAL` may not give) run on ids too (#11), with SPARQL's rule that an unbound value is compatible with any other. On 133k synthetic orders a `VALUES` with `UNDEF` takes 19 instead of 108 ms and a `MINUS` on an optional value 57 instead of 221 ms; six more W3C queries (`values04`, `05`, `07`, `08`, `full-minuend`, `part-minuend`) run on ids. Counts over such patterns are now computed on ids as well.
- Under `--executor ids`, a `CONSTRUCT` whose pattern runs on term ids is built straight from the id table (#11), with the evaluator's rules for unbound parts, blank nodes and repeated triples. On 133k orders, copying two properties into new triples takes 210 instead of 500 ms and a join into a new property 120 instead of 280 ms. Nine more W3C queries run on ids.
- Under `--executor ids`, `MIN` and `MAX` of decimals, doubles and floats (also mixed with integers) are taken on ids too (#11), with the evaluator's own order of values, so ties of equal values written differently come out the same. Queries over money amounts or measurements no longer fall back to the evaluator for them; six more W3C `aggregates` queries run on ids. As these groups are now computed on ids under both executors, a `SAMPLE` beside such a `MIN` or `MAX` gives a member of the group as written (`22.40`, `"0.0"^^xsd:double`), as Fuseki does, where it gave the value in canonical form (`22.4`, `"0"^^xsd:double`).
- A facet count over a star whose key's triple is the smallest (`?t a era:RunningTrack ; era:inCountry … ; era:gaugingProfile ?g } GROUP BY ?g`) no longer reads the larger triples whole (#298). It now starts from the key's (track, gauge) pairs and walks the other triples from track to track, as the same count without groups already did. On 56M triples of RINF (Germany, Belgium, the Netherlands and Sweden, five copies), that facet takes 38 instead of 66 to 76 ms, as long as `COUNT(*)` of the pattern (32 ms) plus the groups; the same pattern without the class takes 30 instead of 41 to 48 ms. The answers are unchanged.
- A facet count over a star (`?t a ex:Track ; ex:country ex:DE ; ex:gauge ?g } GROUP BY ?g` with `COUNT`) takes about as long as the same count without groups (#298). The key's triple is read in the order of the star's centre, and each centre value was found by a binary search of all of them. Now each one is found from where the last one was, and the few groups are summed in a short list instead of a hash map. On 500k synthetic tracks, 550k rows in five groups take 33 instead of 48 ms, the same as `COUNT(*)` of that pattern. A `COUNT(?v)` of a variable bound in every row of its group no longer lists the values.
- `ORDER BY ?v LIMIT k` over a pattern where `?v` is the object of one triple pattern with a constant predicate whose objects are all numbers (`?t a era:RunningTrack ; era:maximumPermittedSpeed ?v ; rdfs:label ?l`) joins the pattern from the best values only (#297): they are read from the predicate's value-ordered index (the one numeric range filters use, built on first use and patched by writes), enough of them for a few times `k` triples, and the other triple patterns are looked up for those. When too few rows come out, more values are joined; when that would take a large share of the predicate's triples, the whole pattern is joined as before. On 300k synthetic tracks with eight speeds and 300k other items, the 20 slowest tracks take 8 instead of 21 ms and the 20 fastest other items 1.1 instead of 22 ms; when the best values are almost all other items', 25 ms as before. The rows are the same; rows that tie on every key of the order come by value, then subject.
- The same best-values join for one triple pattern alone (`SELECT ?t ?v { ?t era:maximumPermittedSpeed ?v } ORDER BY DESC(?v) LIMIT 20`) and for a top-k in a sub-select, also one that is only counted (#360). Both read all the predicate's triples before. On 1M synthetic tracks (5M triples), the 20 fastest of one pattern take 2.2 instead of 45 ms, and the count of the 20 fastest tracks with their label 9.3 instead of 94 ms. The rows and their order are the same.
- The map's filtered facet counts are 2 to 9 times faster (#256). A facet's value, a computed facet's (`tts:select`) above all, is read after the other facets' filters and the check that a feature has a geometry, on the features they keep, not on every feature of the class. And an `OPTIONAL` whose left side has no rows no longer evaluates its right side (it read every `rdfs:label` and `skos:prefLabel` of the store to label nothing). On RINF France and Belgium (40,143 running tracks) with RINF Atlas's shapes, a country and a minimum speed, first request: 1.08 / 1.12 / 0.99 s to 0.43 / 0.34 / 0.12 s, with the same counts.
- Under the id executor, triples that share no variable joined through a path (`?f a ex:Section . ?t ex:speed ?v . ?t (ex:isPartOf|^ex:hasPart) ?f`, as the map counts a facet rolled up from tracks to their section) were joined first as the product of their rows, and the path after. Each part now joins through a variable it shares with those before it (#257): the map's facets of sections of line, filtered on a rolled-up ETCS level, 4.4 s to 0.4 s on one country of RINF, with the same counts.
- A spatial FILTER on a window joined to triples that fan out (`?o ex:vendor ?v . ?v ex:country ?c . ?o geo:hasGeometry/geo:asWKT ?w FILTER(geof:sfWithin(?w, …))`) no longer scans every geometry when the window holds few (#209): the cost model counted the rows binding `?w` as those of the smallest triple (one per vendor), and left the window to the FILTER. It now follows the joins through the store's per-predicate fanouts, so the window's candidates are injected: 776 ms to 1.2 ms on 200,000 offers of 200 vendors, as fast as the same query written as a sub-select.
- A bulk load of N-Triples or N-Quads whose dictionary had outgrown `--memory-limit` looked up the terms it had seen before one at a time, each waiting alone for its read from the mapped key files (#232). A load of 5B triples on a network volume ran 39 hours with a third of a core busy. The terms of each block are now looked up on the lookup threads first, as quad loads already did, and the mapped key files are read without readahead, which read about 100 KB per page fault. On 48.9M synthetic triples with `--memory-limit 256M` and 1.2 GB of memory for the process, the load takes 71 to 78 instead of 91 s and reads 15 to 16 instead of 38 GB.
- Queries no longer read the number of cores from the system each time (#184). On Linux the standard library's count reads `/proc/self/cgroup` and the cgroup's CPU quota files on every call, and a query could ask several times. It is now read once. Between e36d3ba and a9aae02, BSBM explore at 2,785 products on 16 cores went from 83,400 to 59,800 query mixes per hour, with the 1 to 3 ms queries 0.2 to 1 ms slower. On 4 cores this change brings the short queries back to the e36d3ba times.
- A bulk load's checkpoint writes the dictionary's hash index in order from the heap, a window of at most half of `--memory-limit` at a time, instead of filling a mapped file at random (#232). Loading 400M triples with `--memory-limit 2560M` under a 10 GB memory cap wrote 85 to 99 GB, most of it while the 960 MB index was written; now 22 GB, and the load takes 1,413 s instead of 1,637 to 1,675 s.
- A map filter on a facet rolled up from parts is up to 7 times faster on its first request (#257). On RINF France and Belgium, the sections of line with an ETCS level 2 track took 1.34 s and now take 0.20 s, and a level no section has went from 1.25 s to 0.06 s. Two changes do it. When the filters keep at most 5,000 features, the other facets count over them by name instead of testing the filters on every feature again, and when they keep none, the other facets are not queried at all. And under the id executor, an alternative of predicates and inverses joined with other rows (`?t ^(era:isPartOf|^era:hasPart) ?f`, also reversed as a whole) follows only the edges that meet those rows, instead of all the predicates' edges.
- Map tiles, the map's facets, counts and searches, and the OGC API's answers go gzipped to a client that accepts it (#261), as RINF Atlas sends them. On RINF's eight countries, nine tiles of every class around Brussels come to 401 KB at z6 (was 2,481), 113 KB at z9 (was 497) and 34 KB at z12 (was 152); RINF Atlas sends 431, 228 and 82 KB.
- The map's unfiltered facet counts, which the warm-up makes, are kept for each collection until the next write, instead of only in the result cache, whose other queries could push them out (#258). On the RINF data of #256, the first request for the facets of all 31 collections took 68 s minutes after the warm-up. A request for them now asks the engine nothing until the next write (not measured on RINF yet).
- The id executor sums `SUM` and `AVG` (without `DISTINCT`) of one group of more than 16,384 rows, such as an aggregate without `GROUP BY`, in parts on several cores (#10): Sparqloscope's `date-day` on bsbm-2785 (93,000 dates) 7.6 → 4.1 ms on 4 cores, same answers.
- An unordered answer of more than about 8 million cells whose rows come from a pattern of triples under a `UNION`, `BIND` or `FILTER` is counted first and handed to the evaluator to stream, instead of being built on ids and thrown away (#234). On 98 million rows the peak over the server's start goes from 1.9 GB to 77 MB under a `UNION`, from 1.8 GB to 96 MB under a `BIND`, and from 2.0 to 1.4 GB under a `FILTER` (the evaluator's own; a filter that keeps 1% of the rows answers in 0.85 instead of 1.5 s, and one the ids turn into a smaller join, `FILTER(?s = ?x)`, stays on ids); the first byte comes after 14 to 44 ms instead of 0.5 to 0.9 s. A parallel join on ids keeps its parts within half the query's join memory, so that their copy into one table stays within the budget (it reached twice the budget), and counts their capacity rather than their length.
- `serve` builds each dataset's string ranks (the order of its IRIs and strings) as it opens, before the map warm-up, for dictionaries of up to 16 million terms, and a query no longer waits for a build another query started (#10). After #237 the first string `MIN` or `MAX` paid for the build the query before it had skipped (Sparqloscope `group-by-implicit-string-min` 2 to 16 ms on bsbm, 21 to 82 ms on rinf-0076); now both are as before and `group-by-complex-aggregate` takes 9 instead of 60 ms on bsbm, 15 instead of 119 ms on rinf, on the first run. `--no-warm-up` leaves the ranks to the first query again.
- The id executor answers `SUM` and `AVG` of a condition without the evaluator, and `MIN`
  and `MAX` of strings no longer wait for the dictionary's string ranks: they are built in
  the background (#10).
- A string `BIND` on term ids whose inputs hardly repeat (nine in ten of the first 65,536 rows distinct, as `STR(?s)` of every subject) no longer indexes each row's pair of ids to compute it once (#11): every row is computed, as fast as before, without an index entry per row (about 400 MB less on 10 million rows).
- Strings and IRIs that a `BIND` computes on term ids (#11) are computed on the query threads from 8,192 distinct inputs (each distinct input once), their new terms given ids under one lock, and the store's terms made up for a query are read under a shared lock. A query that computes a new string per row was slower on ids than on the evaluator and now takes about as long: on 133k synthetic orders, `BIND(STR(?o) AS ?u)` takes 120 instead of 227 ms (the evaluator 115), and `CONCAT(STR(?o), "x")` 117 instead of 214 ms (the evaluator 131).
- More of one query runs on several cores (#4): the sorted joins of a basic graph pattern (chunks of rows, each walking the index on its own), `GROUP BY` of many rows (split by the hash of the key) and the `SUM`, `AVG`, `MIN`, `MAX` and `SAMPLE` of the groups. The answers, and their order, are those of one core. On 2M orders and 4 cores, a join of three patterns grouped by country went from 500 to 220 ms, a count over three patterns from 480 to 190 ms, and 200,000 customers' sums from 420 to 260 ms. Rows to sort for a join are sorted as (key, row) pairs, which also helps one core (570 → 470 ms). `--query-threads` sizes the pool, as before; see [the server options](docs/server.md#main-options).
- Under `--executor ids`, `BIND`s of strings and IRIs run on term ids too (#11): `STR`, `CONCAT`, `IRI`, `STRLANG`, `STRDT` and `REPLACE` with a constant pattern, each computed once per distinct input. On 133k orders, `BIND(CONCAT(STR(?c), "/order") AS ?k)` takes 45 instead of 91 ms, and with a join on an `IRI` made that way 57 instead of 196 ms. See [the store](docs/store.md).
- Under `--executor ids`, the casts `xsd:string`, `xsd:boolean`, `xsd:double`, `xsd:float`, `xsd:integer` and `xsd:dateTime` of a variable or of a computed string run on term ids too (#11), through the evaluator's own cast code, so the answers are the same. On 133k orders, `BIND(xsd:integer(STR(?q)) AS ?n)` takes 45 instead of 120 ms and `xsd:double(?amount)` 150 instead of 230 ms. Six more W3C `cast` and `aggregates` queries no longer fall back.
- Under `--executor ids`, `MD5`, `SHA1`, `SHA256`, `SHA384`, `SHA512` and `ENCODE_FOR_URI` in a `BIND` run on term ids too (#11), each computed once per distinct input. On 133k orders, `BIND(MD5(STR(?c)) AS ?h)` takes 55 instead of 160 ms and `ENCODE_FOR_URI(STR(?c))` 53 instead of 119 ms; hashing every row to mint an IRI is about the same (322 against 347 ms).
- Under `--executor ids`, a `FILTER` on the effective boolean value of a column or of an expression the kernels compute (`FILTER(?big)`, `FILTER(?q - 50)`, `FILTER(STRAFTER(…))`) runs on term ids too (#11). On 133k orders, `BIND(?q > 50 AS ?big) FILTER(?big)` takes 25 instead of 45 ms and `FILTER(?q - 50)` 39 instead of 63 ms.
- Under `--executor ids`, `LANG`, `DATATYPE`, `isIRI`, `isBlank` and `isLiteral` in a `BIND` run on term ids too (#11), `DATATYPE` of a column decided from its kind of id where it can be. On 133k orders, `BIND(DATATYPE(?amount) AS ?d)` takes 70 instead of 130 ms, `BIND(isIRI(?c) AS ?d)` 43 instead of 78 ms and `BIND(LANG(?q) AS ?d)` 38 instead of 99 ms.
- Under `--executor ids`, a `BIND` of a condition on numbers and dates (`BIND(?q > 50 AS ?big)`, with `!`, `&&`, `||` and `BOUND`) runs on term ids too (#11), as an `xsd:boolean`. On 133k orders it takes 36 instead of 69 ms, and `BIND(?q > 50 && ?a < 3000 AS ?u)` 85 instead of 185 ms.
- Under `--executor ids`, `FILTER`s on the strings the term kernels compute run on ids too (#11): `e = "text"` and `STRSTARTS`, `STRENDS`, `CONTAINS` and `REGEX` of `STR(?x)`, `LCASE(?l)` and the like, each decided once per distinct input. On 133k orders, `BIND(STRAFTER(STR(?c), "http://ex/c") AS ?n) FILTER(?n = "1033")` takes 13 instead of 71 ms, and `FILTER(!CONTAINS(STR(?o), "9"))` 42 instead of 73 ms.
- Under `--executor ids`, `UCASE`, `LCASE`, `STRLEN`, `SUBSTR` (with an integer start and length), `STRBEFORE` and `STRAFTER` in a `BIND` run on term ids too (#11), with the evaluator's languages and errors, each computed once per distinct input. On 133k orders, `BIND(UCASE(STR(?c)) AS ?u)` takes 39 instead of 86 ms, and `STRAFTER(STR(?c), "http://ex/")` 40 instead of 95 ms. See [the store](docs/store.md).
- Under `--executor ids`, a `REPLACE` whose pattern or flags are expressions without variables (`REPLACE(STR(?x), STR(ex:), "")`) runs on term ids too (#11), computed once, so the queries that rewrite IRIs of one namespace into another stay on ids.
- Under `--executor ids`, `/` runs on term ids too (#11), in `BIND`, filters and orders: a quotient of integers or decimals is the evaluator's (exact, as Jena's), of doubles a double, and division by zero an error. On 133k orders, `BIND(?q / 4 AS ?h) FILTER(?h > 20)` takes 33 ms instead of 191. A decimal quotient that doesn't end within 18 fraction digits (`1 / 3`) is still left to the evaluator.
- Under `--executor ids`, a `GROUP BY` over a `BIND` with few distinct inputs counts the rows per input first, as under `spareval`, and computes the expression once per input instead of once per row (#11): `BIND(?q * 2 AS ?k) … GROUP BY ?k` over 133k orders takes as long as under `spareval` (11 ms) instead of 16 to 21.
- Under `--executor ids`, `ABS`, `CEIL`, `FLOOR` and `ROUND` of doubles, and `xsd:integer` and `xsd:decimal` casts of numbers, run on term ids too (#11), with the evaluator's answers. A rule such as `BIND(ROUND(?amount * 1000) / 1000 AS ?r)` over doubles no longer sends the query to the evaluator.
- Under `--executor ids`, an `OPTIONAL { … FILTER(e) }` runs on term ids too (#11) when the filter reads only the right side's own variables: on 133k orders, `OPTIONAL { ?o ex:qty ?q FILTER(?q > 90) }` takes 35 instead of 183 ms.
- Under `--executor ids`, `IF` and `COALESCE` run on term ids too (#11), in `BIND` and filters: the condition a comparison of numbers or dates, `!`, `&&`, `||` or `BOUND`, the branches numbers or the strings and IRIs the id executor makes. On 133k orders, `BIND(IF(?q > 50, "big", "small") AS ?k)` takes 35 instead of 67 ms, and `BIND(COALESCE(?q * 2, 0) AS ?t)` after an `OPTIONAL` 46 instead of 173 ms.
- Under `--executor ids`, `ORDER BY` an expression the id kernels compute (`DESC(?q * 3)`, `ABS(?x)`, `?d - 1`) runs on term ids too (#11), as a column of the computed values. On 133k orders, `ORDER BY DESC(?q * 3) ?o LIMIT 10` takes 15 ms instead of 117, and with a join and `LIMIT 100` 20 ms instead of 245. Rows with equal keys may come in another order than under `spareval`.
- The map's warm-up also builds the search box's full-text index, which the first search used to build (#92): on RINF's eight countries the first search after a start took 6.9 s and now takes 37 ms.
- An OGC API items page with `bbox` tests the box beside each way to the geometry, as the map's tiles do, so each way uses the spatial index (#317). The page of 100 running tracks in a box around Brussels took 6.4 s on a fresh start and now 2.2 s (24 ms after); the first page of the 7,281 tracks around Vienna 13.5 s, now 6.8 s.

</details>

### Added

- Example queries and default query text for the Query page (#262): `--examples [DATASET=]DIR` lists the `.rq` files of a directory under **Examples…**, each titled by its first `#` comment line, and opens up to five as tabs on a viewer's first visit; `--default-query [DATASET=]FILE` is the text of a new tab. A dataset in the `--config` file takes them as `examples:` and `default-query:`. `/{ds}/examples` gives them as JSON.
- Where a new viewer of the web UI starts (#262): `--ui-home query|map|search|explore` is the page `/` and `/$/ui/` open in place of Datasets, `--default-dataset` the dataset the pages open on in place of the first, `--ui-theme light|dark` the theme of a first visit, and `--map-view ZOOM/LAT/LON` the Map page's start view when the data's extent is unknown or spans half the world. A viewer's own choices still win.
- Notices and links for a server's pages (#262): `--banner` (with `--banner-level info|warning` and `--banner-link`) shows one line over every page of the web UI, which a viewer may dismiss for the session. `--site-link "LABEL|URL"` adds footer links to the web UI and to the OGC API and describe pages. `--support-url` is where the About dialog's feedback points, and `--contact-email` is shown there and becomes each dataset's `dcat:contactPoint` when `--catalog` gives none. With `--site-favicon` the OGC API and describe pages show the favicon, and their titles end with the `--site-name`. The REST API and GraphQL pages allow a favicon or logo given as a URL in their `img-src`.
- Server branding (#262): `--site-name`, `--site-favicon`, `--site-logo` (and `--site-logo-dark`) and `--site-color` give the web UI, the REST API and GraphQL pages, map exports and the DCAT catalog an operator's name, icon, logo and accent colour. A colour white text does not read on (WCAG AA, 4.5:1) is refused. Scripts read the settings from `/$/ui/config.json`, which needs no credentials. The web UI's tab title now names the page (`Query · TripleTrail`).
- The web UI sets a dataset's limits (#18): the dataset's dialog on the Datasets page has a **Limits** section with its concurrent requests, queue, timeouts, rows, upload size, query memory and disk and memory quotas, and its memory and disk use next to the quotas. Saving writes the limits file and applies at once, as `PUT /$/limits/{name}` does; **Use the defaults** removes the entry.
- `serve` makes a dataset's map again after a load, an update or new shapes, once the dataset has kept still for 30 s (#258), as it does at start-up: the first visitor after a load no longer waits for the facet counts (RINF's eight countries: the facets of all 31 collections in 0.13 instead of 68 s). The log says `{ds}: after a change, map ready: …`; `--no-warm-up` turns it off with the start-up warm-up.
- `tts:labelStrip` in a shape set: a regular expression whose matches the map takes out of the labels it shows (facet values, search results, the features it lists). `shapes import-atlas` gives every node shape the one for RINF's validity period, as RINF Atlas strips " (from 2022-12-11 until 2078-12-31)" from its labels (#260).
- The "Release" workflow builds the Python package's wheels (Linux x86_64 and aarch64, macOS, Windows, each with `THIRD_PARTY_LICENSES.md`) and the JavaScript client's npm package, and after the GitHub release can publish them to PyPI and npm with trusted publishing. Publishing stays off until the repository variables `PUBLISH_PYPI` and `PUBLISH_NPM` are set; see CONTRIBUTING.md, "Releasing".
- GraphQL mutations at `/{ds}/graphql` (#27): `createStation`, `updateStation` and `deleteStation` for each type write records as the REST API does, with the same keys (a `JSON` record), the same check against the dataset's shapes and the same write rights. A record that breaks a shape changes nothing and fails with the violations in the error's `extensions`.
- The map rolls the facets of parts up to their parent (#248): a node shape with `tts:rollsUpTo [ sh:path P ; sh:class C ]` (such as tracks, with the path to their section of line) gives each shape of `C` the parts' facets it lacks, read through the inverse of `P`. A section of line then matches a filter on its tracks' ETCS level when one of its tracks does, counts once per value of its tracks, and is coloured by its fastest track, in facets, tiles and the legend; a filter scoped to the tracks leaves the sections alone. `shapes import-atlas` writes it for the running tracks and tracks of RINF Atlas shapes, as RINF Atlas rolls them up. See [the guide](docs/guide/10-maps-and-apis.md#filter-a-line-by-its-tracks).
- `tripletrail serve --mcp` serves each dataset to AI agents over the Model Context Protocol at `/{ds}/mcp` (#153): read-only tools to run a SPARQL query, describe a resource, search labels, list the dataset's shapes and read one, and list the datasets, under the caller's graphs and rows, with the query timeout and at most 1,000 rows an answer.
- Row rules on the Access page (enterprise#8, TripleTrail Enterprise): a dataset's **Row rules** section lists each policy's `sg:visibleIf`, `sg:editableIf` and `sg:hideProperties` rules with their shapes, and builds new ones from the data without Turtle (a class, conditions such as *is the requesting user* or *is one of*, or properties to hide), with the shape's Turtle to check or edit. **Preview** shows for a caller, per class, how many resources they see now and would see after, with examples, before anything is saved (`POST /$/access/datasets/{ds}/preview`). `GET`/`PUT`/`DELETE /$/access/datasets/{ds}/shapes` list, write and remove the shapes, and a policy's JSON has its `rowRules`: the access pages now write a policy with row rules back with them, where they refused to before, and keep them when a client leaves them out. See [the guide](docs/guide/12-access-control.md#try-a-rule-before-you-save-it).
- `tripletrail load` writes a progress line every minute while a file loads (#232): the step (`reading`, `sorting`, `writing` or `entailing`), the triples read so far, and the gigabytes of the file read, so that a load of billions of triples can be followed. `Store::load_progress()` gives the step and count to other callers.
- `tripletrail validate --stats` (`statistics=True` in Python, `Engine::validate_counted` in Rust, the server's validate answer) counts each shape's distinct focus nodes and the distinct focus nodes of its results (`ttsh:distinctFocusNodes`, `ttsh:failingFocusNodes`), so a shape's failure rate is exact where `ttsh:focusNodes` counts a node reached from two parents twice (#164).
- Validation statistics name every shape with `ttsh:shapeIri` (`shape_iri` in Python, `shapeIri` in the server's answer, `Shape::iri` and `ValidationResult::source_shape_iri` in Rust): a blank node shape, such as an inline property shape, gets an IRI made from its node shape and a hash of its own triples, the same in every run, so runs can be compared (#164).
- Each validation result has a finding key (`ValidationResult::key` in Rust, `key` in Python's results and the server's JSON results, with `shape_iri`/`shapeIri`): a 128-bit FNV-1a hash of its focus node, path, value, source shape IRI, constraint component and severity, the same in every run and build (results on blank nodes only while the data is not loaded again: their labels change). Proposal validation tells new results from old ones by it (#164).
- `validate --stats` also writes the run's summary and cell index, counted while the results are found: `ttsh:results` and `ttsh:failingFocusNodes` on the report, and one `ttsh:cell` per rule, severity and constraint component, with its results, distinct focus nodes and up to three `ttsh:sample` results (`report.summary` in Python, `summary` in the server's JSON answer, `Cells` and `Summary` in Rust) (#164).
- The Map page's **Tools** (#33): draw an area to filter every layer by (rectangle, polygon, circle, corridor along a line, or a feature's geometry with **Filter by it**) with a spatial relation, measure lengths with bearings and areas with perimeter on the sphere, and read or copy the coordinates under the pointer. The area goes into the page's link as `area`, `rel` and `dist`. See [the guide](docs/guide/10-maps-and-apis.md#draw-an-area-measure-and-read-coordinates).
- Select by location (#33): `area=layer:{id}` takes the features of another collection, as its own filters (`{id}.{key}=…`) keep them, as the area of the tiles, facets and OGC API items; the Map page's Tools offer it as **Or the features of**.
- **Draft with AI** on the Import page (#20): your AI service (the Workbench's key and model) writes the `CONSTRUCT` from the file's first triples, the dataset's shapes and what you ask for, and checks it with previews on the file until it runs. Its query replaces the one on the page, which it previews, and **Back to the previous query** undoes that. The sample goes from the browser to the AI service only. See [the guide](docs/guide/07-lifting.md#import-a-file-in-the-web-ui).
- Forms are a reader of the shapes (#80): `tts:Reader-Forms` (`?reader=forms`), so `tts:hiddenFrom` and `tts:onlyFor` keep a shape or a property from the record forms. The web UI draws forms from shapes with one renderer, `/$/ui/forms.js`, whose editors and viewers are looked up by `dash:editor` and `dash:viewer` and can be added to; the Shapes page's settings use it. See [the guide](docs/guide/10-maps-and-apis.md#keep-a-property-from-the-record-forms) and [shapes](docs/server.md#shapes).
- The Map page's Tools show and copy the coordinates under the pointer in an EPSG code as well (#33), transformed by the server.
- The Map page's **Time**, **Export** and **Cite this map** (#37): a time slider over the layers' `tts:time` (the tiles and facet counts take `datetime`, as the OGC API's items do), a PNG of the map with a scale bar, a north arrow, the legend and the sources' credit, and a citation with the map's link, the data version (`metadata."tripletrail:dataVersion"` of the style) and each layer's SPARQL. See [the guide](docs/guide/10-maps-and-apis.md#show-the-features-of-a-time) and [vector tiles](docs/server.md#vector-tiles).
- A **Records** page in the web UI (`/$/ui/records/{ds}`) (#81): the classes with their number of records, a grid of a class's records (sorted, filtered and paged on the server, downloaded as CSV, opened as SPARQL), and a record as a form drawn from the shapes, with the resources that link to it. The search API takes `sort`, `q`, `offset` and `f=csv` for it, and `/{ds}/describe?format=view` takes `reader=forms`.
- Records can be checked before they are saved, and made without an IRI (#82): `?dry=true` on the REST API's writes runs every check and writes nothing (a dry `DELETE` says how many links would be left), a `POST` without `id` gets its IRI from the shape's new `tts:iriTemplate` or `urn:uuid:`, and `/{ds}/search/classes` says which classes and keys the caller may write and which keys are required.
- Records are created, edited and deleted on the **Records** page (#82): **+ New** and **Edit** open a form of the keys the caller may write, with a picker that finds references by name, a row per value or language, the server's checks shown at their fields as values change, saves of the changed keys only, a dialog that shows someone else's newer values beside yours, and a delete that first says how many links would be left.
- `tripletrail disk-usage --location DIR --dataset NAME [--json]` (#152): what a dataset folder takes, by kind of file and, read from every key, the dictionary by kind of term (IRIs, blank nodes, strings, language strings, other literals, WKT as text or in binary form, other geometries, triple terms), with the bytes of repeated datatype IRIs and of IRI namespaces. On an OpenStreetMap extract of Norway (290,000 geometries) WKT text is 93% of the dictionary's keys, and `--render-wkt` halves the store (731 MB to 364 MB).
- A layer's **OGC API** and **Copy GIS link** on the Map page put a drawn rectangle or polygon into the CQL2 `filter` (`S_WITHIN(geometry, POLYGON(…))`, …) instead of `area=`, so any OGC API client reads it (#33). Outside the area (none of a feature's geometries meets it), a circle, corridor, feature or other layer stays `area=`.
- Python's `Engine.run_mapping` reads PostgreSQL tables and queries as mapping sources (#21): from the `d2rq:Database` a source names, or, for R2RML, from the new `database=` connection string, as `tripletrail lift --database` does. They used to be refused. With `allowed`, a database the mapping names itself is refused unless `databases=True` is passed.
- A dataset over its memory quota because of the indexes queries built drops them before refusing a write (#18): the full-text, spatial, vector and range indexes and the result cache go, largest first, until it is under, and the next query that needs one builds it again. Writes are refused only while the data alone is over the quota. `quotaEvictions` in `/$/stats/{name}` and `tripletrail_dataset_quota_evictions_total` count it. `Engine::evict_derived` does it in Rust. `maxUpload` in the limits file also takes a size such as `"64MiB"`.
- **Add data** (#275): a dataset's dialog on the Datasets page takes any files. RDF loads as before; a CSV, JSON, XML or other file Facade-X reads opens the Import page with its lift drafted, so a file goes from the drop to a named graph in three clicks. The drafted lift is now the file in its own vocabulary under a source namespace (`https://data.example.org/src/{file}/` by default, `namespace=` on the upload): a class per kind of record (a table's rows, XML elements of one name, the objects under a JSON key), a property per column or key, links between nested records, values typed by what they look like, IRIs from a key column it finds or you choose (`POST /{ds}/import/{id}/draft`), and `prov:wasDerivedFrom` the file. It used to map one kind of record under `https://example.org/import/`. **Save as lift query** writes the query, the file and a `lift` step into a Workbench workspace's pipeline. A file larger than the import takes is drafted from its first lines. The upload's answer names the schema the file refers to (`schema`), and `GET /{ds}/import` the largest file taken.
- The rest of the web UI's branding (#262): `--map-view DATASET=ZOOM/LAT/LON` (repeatable, and `map-view:` on a dataset in the `--config` file) gives one dataset its own start view on the Map page; `--ui-css FILE` adds a stylesheet after the web UI's own, served at `/$/ui/brand/custom.css`; `--hide-version` leaves the version out of the `Server` header.
- The JavaScript client is on npm as `@matdata/tripletrail-client` (`npm install @matdata/tripletrail-client`).
- Each release builds the Python package as ready-made wheels (Linux x86_64 and aarch64, macOS, Windows x86_64; Python 3.9 and later), kept with the release's workflow run. They are not on PyPI yet: `pip install tripletrail` comes once the PyPI project is set up.
- Periods (#300): `tt:period` turns any temporal literal (`xsd:dateTime`, `xsd:dateTimeStamp`, `xsd:date`, `xsd:gYearMonth`, `xsd:gYear`, or a string of one) into one value, a half-open interval of milliseconds with open sides allowed, of the new datatype `tt:period` (`"2022-12-11/2078-12-31"^^tt:period`). `tt:period(start, end)` builds one from two values, an unbound side being open and a date as the end including that day. `tt:periodStart`, `periodEnd`, `periodDuration`, `isOpenStart`, `isOpenEnd` and `isInstant` read it; Allen's 13 relations (`tt:periodBefore` … `periodEquals`), `tt:periodIntersects` (SQL's `OVERLAPS`) and `tt:periodContains` (PostgreSQL's `@>`) compare any two temporal values, so "valid on a day" is one call even when the dates and date-times do not compare in SPARQL. Values without a timezone are read in UTC, or at `--time-offset [DATASET=]+01:00` (`time-offset:` in the `--config` file), or at a call's own offset (`tt:period(?d, "+01:00")`). The relations are tested against PostgreSQL's `tstzrange` operators.
- `tripletrail schema database --database … --namespace B --out DIR` (#278): a PostgreSQL schema's comments, keys and constraints as an OWL ontology, SHACL shapes and, for `--code-table`s, SKOS concept schemes, with the IRIs `direct-mapping` gives the data for the same base, so that data has the classes and is checked by the shapes. `NOT NULL`, `varchar(n)`, enum types, foreign keys, one-column unique keys and `CHECK`s on a column or its domain (comparisons, `IN`, `~`, `length`) become constraints; what is not translated is said. Run again, it says how many triples each file gained and lost.
- `tripletrail schema xsd|jsonschema|openapi|asn1 FILE --namespace IRI --out DIR` (#276): an XML Schema, JSON Schema, OpenAPI document or ASN.1 module as an OWL ontology, SHACL shapes (checked against SHACL-SHACL), SKOS concept schemes for its enumerations and the provenance of each, made by the optional Python tools `xsd2rdf`, `jsonschema2rdf`, `openapi2rdf` and `asn2rdf` (EUPL-1.2, `pip install`, never shipped) in a subprocess with a timeout. Schemas an XSD imports from URLs are not downloaded unless `--allow-download` is given. With `tripletrail serve --schema-tools`, the Import page does the same for a schema dropped on **Add data** (`POST /{ds}/import/{id}/schema`) and writes the result to the source's schema graphs (`{namespace}schema/owl`, `…/shapes`, `…/skos`, `…/provenance`).
- OGC API items pages give `numberMatched`, the number of features that match in all (#317), as RINF Atlas's API does. A page without filters takes it from a count kept per collection until the next write, which the map warm-up makes; a filtered page counts beside reading its features and waits for the count until a second after it began (or its own end, if later), then goes without it, as OGC API Features allows. On RINF's eight countries: 289,389 running tracks, 60,906 in a box over France (44 ms with the page).

### Changed

- [TripleTrail Enterprise](docs/enterprise.md) and the production guide describe the enterprise image as it is delivered (#391): the public, licence-gated `ghcr.io/matdata-eu/tripletrail-enterprise`, which needs no token to pull and keeps its enterprise features off without a licence that covers them, where they spoke of a private registry.
- The id executor is the default (`--executor ids`, `TRIPLETRAIL_EXECUTOR`; in the library `Engine::set_default_executor_ids`, #11): a query whose pattern runs on term ids is answered straight from the id tables, and anything else goes to the evaluator. `--executor spareval`, or `#pragma tt.executor spareval` on one query, sends every query to the evaluator as before. The benchmark of #11 (Trainmarks, BSBM, Sparqloscope on one server) gave the same answers on every query and none more than 10 % slower; Trainmarks' CONSTRUCT takes 419 instead of 953 ms at its largest scale, and BSBM's business-intelligence query 2 2.3 instead of 7.5 ms. CI runs the conformance suites under both executors, as before. For an operator: an answer is held whole before it is written, so a timeout while it is being written answers 503 instead of a cut body, and the first byte of a large answer comes later (0.4 s instead of 2 ms for 180 MB of CSV) while the whole answer comes 3 to 5 times sooner. An answer without an `ORDER BY` of more than about 8 million cells (rows times variables) streams from the evaluator, as before: 100 million rows of a two-pattern join take 126 MB at the peak instead of 2.1 GB, three at once 132 MB instead of 5 GB. Other large answers (an `OPTIONAL` or a sub-select over a join) are built first; under a `UNION`, `BIND` or `FILTER` they stream too (#234, above).
- Contributions no longer need a Contributor License Agreement: pull requests from anyone are welcome, licensed under the Apache License 2.0 as its section 5 says (see `CONTRIBUTING.md`).
- Doubles written with an exponent (`1.5e0`, `25E-1`, Turtle's short form for doubles) or with more than 16 digits are read from their dictionary key on term ids (#11), so `SUM`, `AVG`, arithmetic and comparisons on them no longer send the query to the evaluator, under both executors. Their sums are now exact and rounded once, as the sums of other doubles already were, so the last digit can change: ten times `1.0E-1` sums to `1`, not `0.9999999999999999`. On 300k synthetic items with amounts like `3395.64e0`, the sum per group takes 72 instead of 328 ms and the average of a product of two such amounts per group 121 instead of 692 ms. `INF`, `NaN` and doubles that are not valid are still left to the evaluator.
- `IF` and `COALESCE` give back the term of the branch they pick as it is stored, as Jena does (#11): in a `BIND` or `SELECT` expression whose other branch is computed (`IF(?ok, ?speed, ?speed * 2)`), a loaded `28.0e0` or `07` keeps its text, where it came back as `"28"^^xsd:double` or `7`. Groups on such a value are kept apart as Jena keeps them (`28.0e0` and `"28"^^xsd:double` are two groups). The id executor gives the same terms.
- `GROUP_CONCAT` computed on term ids (#11) joins a group's strings in order of their text, whatever the query plan. SPARQL does not define the order, and the evaluator's follows its plan, so the strings can come in another order than before (and than under `#pragma tt.id-rewrites off`), and so can rows ordered or grouped by such a concatenation.
- The web UI's built-in MatGUI is 6.15.0 (was 6.13.0). Its Explain view knows TripleTrail itself (yasgui-explain-plugin 1.1.0): it recognises the server by its `Server` header, also on other hosts and with `--matgui-url`, and the Query page no longer adds its own TripleTrail engine to it. Also new: a map click lists every feature under the pointer, the query editor can be hidden so the results fill the card, and share links can open that way.
- `tripletrail load` keeps WKT literals in binary form in a new dataset (#152): `--render-wkt` is the default, so a literal whose text can be written back from its geometry exactly is kept once, not as text and geometry; `--keep-wkt-text` keeps the text. On an OpenStreetMap extract of Norway the store takes 364 MB instead of 731 MB, and writing all 290,000 WKT literals out takes 1.9 s instead of 1.3 s; spatial queries are unchanged. Existing datasets keep their setting.
- WKT kept in binary form takes about a quarter of the space (#152): coordinates with at most 9 decimals are kept as fixed-point integers, each the difference from the one before, in 2 or 3 bytes instead of 8. On an OpenStreetMap extract of Norway (290,000 geometries, 7 decimals) a new store takes 178 MB instead of 364 MB (731 MB with the text kept); results and query times are the same. Such dictionary files are format 5 (`OXGSDIC5`), which an older binary refuses; format 4 stores still open.
- Loading WKT that binary form cannot hold (#152) stops checking a literal at its first number written differently from its text, instead of writing the whole geometry first: Geographica's corine and linkedgeodata (57,000 polygons and lines with 17-digit numbers) load in 2.5 s instead of 2.95 s (2.1 s with `--keep-wkt-text`).
- IRIs keep their namespace once in the dictionary (#152): an IRI shares the longest namespace (its text up to a `/` or `#`) that another IRI had, and its key holds the namespace's number and the rest of the IRI. On an OpenStreetMap extract of Norway (580,000 IRIs such as `…/way/4040292/geom/track`) the IRIs' keys take 10.7 MB instead of 29.3 MB, and the store 159.5 MB instead of 178 MB; answers, load and query times are the same. Such dictionary files are format 6 or 7 (`OXGSDIC6`, `OXGSDIC7`), which an older binary refuses; earlier stores still open.
- A dataset whose quads are all in the default graph keeps four of its eight quad indexes, not eight (#152): the indexes with the graph first (GSPO, GPOS, GOSP, GPSO) read the blocks of SPOG, POSG, OSPG and PSOG, which hold the same quads in the same order, and keep only their block index. On an OpenStreetMap extract of Norway the store takes 154.6 MB instead of 178 MB and loads in 2.2 s instead of 2.5 s; answers and query times are the same. The first quad in a named graph gives them blocks of their own again. Such segment files are format 5 (`OXGSSEG5`), which an older binary refuses.
- A generalised low-zoom tile layer (below zoom 8, over 1,000 features) gives each feature a number in place of `iri` (#261): the MVT feature id, the low 40 bits of the IRI's FNV-1a hash. `/{ds}/tiles/iris/{collection}?id=N` turns numbers back into IRIs; the Map page asks it for the features under a click. IRIs were most of such a tile's bytes: on RINF's eight countries, nine z6 tiles of every class around Brussels are 756 KB instead of 2,481 KB (RINF Atlas: 1,019 KB).
- OGC API items pages are up to 3.6 times as fast and less than half the size (#316): only the geometry kept for a feature is written as GeoJSON (a feature reached by several ways had each of its values written once per way), longitudes and latitudes have at most 7 decimals (Web Mercator's metres 2), as RINF Atlas's PostGIS writes them, and answers of a megabyte or more are gzipped at level 5. On RINF's eight countries the first 10,000 running tracks take 3.8 s and 10.6 MB instead of 14.0 s and 26.1 MB, and the 7,281 in a box around Vienna 3.9 s and 5.4 MB (RINF Atlas: 3.8 s and 5.4 MB). EPSG:4326 coordinates that are whole numbers are now integers (`1`, was `1.0`), as in CRS84.
- OGC API items carry the collection's facets by default, each IRI value as its label in the reader's language (`lang`, else `Accept-Language`), as the map and RINF Atlas's API show them (#356): `"country": "Germany"` where it was `"country": "http://publications.europa.eu/resource/authority/country/DEU"`, without the properties that are no facet (a collection without facets keeps them all). `properties=*` (OGC API Features Part 6) gives every property with IRIs as before, and `properties=a,b` the keys named. On RINF's eight countries the 182 operational points in a box around Brussels take 10.2 kB instead of 24.0 kB (RINF Atlas: 7.3 kB), the first 10,000 sections of line 719 kB instead of 1.42 MB (RINF Atlas: 1.53 MB); labels are kept once looked up, so a repeated page of 10,000 operational points takes 0.31 s.
- The HTTP client is ureq 3 (was 2) in `tripletrail`, `tripletrail-server` and `tripletrail-fx` (#339): remote `SERVICE`, Facade-X and RML URL sources, OIDC discovery, keys and sign-in, shapes from git and reviews on GitHub or GitLab, replication and OTLP traces. Timeouts, redirects, TLS roots and the handling of error statuses are as before (some error messages read differently), and the proxy settings in the environment are still not used.

### Fixed

- The web UI's status dot and Server page no longer log a failed request while the server is still starting or building indexes (#420). They read `/$/ready?report`, which answers 200 with the same body whether ready or not; `/$/ready` itself still answers 503 until ready, for load balancers. The browser tests wait up to 120 s for the server to be ready before opening pages, and fail if it never is.
- Changes sent from a browser by a page of another site are refused (403), whatever the caller signs in with: a page could post a form to `/{ds}/update`, `/{ds}/data` or `/$/` with a user's saved password. Before, only the enterprise browser sign-in was checked. Clients that are not browsers, the server's own pages and the origins of `--cors` work as before. See [the guide](docs/guide/13-production.md#browsers-and-host-names).
- A server without `--auth-config` answers only for its own host names (IP addresses, `localhost`, and the new `--allowed-host`), so a page of another site cannot read it through DNS rebinding. On loopback (the default) other names get 403; beyond loopback, every name is answered until `--allowed-host` is given, with a warning at start. Behind a reverse proxy that passes its own host name to a server on `127.0.0.1`, add `--allowed-host <name>`.
- The web UI no longer logs a failed request for `/$/sso` on every page of the open edition, or of a server without browser sign-in (#369). `GET /$/sso` now answers `{"signIn": [], "signedIn": null}` there instead of `404`; the sign-in box stays hidden. A browser test checks that the main pages load without a console error.
- The OGC API's HTML items page says which features of how many it shows, "Features 3–4 of 5" from the `numberMatched` of the JSON page, instead of "2 features on this page" (#371). It keeps the page's own count when the total is not known.
- An OGC API items filter on a facet whose values are IRIs matches the label the items show for them (#368): `country=Belgium` keeps the features whose `country` is shown as "Belgium" (in the reader's language, without what `tts:labelStrip` matches), where only the IRI found them, for properties with up to 10,000 IRI values.
- The OGC API's OpenAPI definition lists every parameter the items and one feature take (#367): `properties` (an array of the collection's keys, or `*`), `lang`, `timeout` and `f` on both, and `area`, `rel` and `dist` on the items, with a `400` response, so clients such as QGIS, GDAL and generated clients can offer them. A feature's path listed only its id before.
- The OGC API's HTML pages wrap long IRIs (#372): a feature whose heading is a long IRI (RINF's `http://data.europa.eu/949/functionalInfrastructure/operationalPoints/…`) made its page scroll sideways, on a phone and even at 1440 px with a 100-character IRI. Headings, the navigation line, table cells, definitions and code now break anywhere when they must.
- A spatial join that reaches the query's timeout stops (#338). A join whose timeout passed while it read its sides fell back to probing the index, which evaluated both sides again: on OSM Europe at 1B triples `osm_track_landuse` ran on far past its 600 s timeout with a 55 GB heap, and the queries after it in the benchmark (`osm_track_track_5m`: 7.8 s before, 164 s) shared the machine with it. The join on term ids now also checks the timeout while it reads the geometry boxes and sweeps them.
- The Query page reads a `\U` escape for a backslash or a quote in an N-Triples answer (CONSTRUCT, DESCRIBE) as that character; it used to fail to parse the line.
- A count over a spatial join (`SELECT (COUNT(*)) { … FILTER(geof:distance(?w1, ?w2, uom:metre) <= 5) }`) is read from the pairs the spatial rewrite found again (#363). Since #328 the query's view was taken before that rewrite and missed the table of pairs it registers, so the evaluator joined the table's rows back and counted them: `osm_track_track_5m` on osm_benelux went from 586 ms to 1.20 s. On 80k synthetic tracks with 4M buildings, it takes 180 ms again instead of 380 ms.
- A query reads the numeric value columns of its own snapshot (#328). The range rewrite (#71) and the top-k values of `ORDER BY ?v LIMIT k` (#297) read columns that followed the engine's current data, so a `DELETE` between a query's snapshot and its reading the column could drop rows the snapshot has. Each column is now kept with the store generation it holds, and a query whose snapshot differs (where the predicate changed in between) builds it from its snapshot.
- The map lists a collection's facets in the same order after each start (#257). Facets of the same `sh:order` (or none) whose property shapes are blank nodes, such as the ones rolled up from parts, came in the order of the blank nodes' labels, which change each time the shapes are read. They now come in the order of their `tts:key`.
- `shapes import-atlas` reads a linked feature's geometry over up to three rounds of links, as RINF Atlas derives it (#259): after the way behind `atlas:geometryFrom P`, a way per round behind `P` and one more link of the set per round, each for the features the ways before it gave none, so a hot axle box detector takes the geometry of its track's section of line. The map, OGC API Features, the REST API and search read every `tts:geometry` way with a path in its order (`sh:order`), each for the instances without a value on the ones before it; they read only the first before. A later way is narrowed, when the collections are made, to the instances the ways before it leave without a geometry (at most 1,000, by name), or dropped when none has one, so tiles do not look for every instance on it: map tiles of RINF stay as fast as before (nine z12 tiles of fast running tracks in 2 to 12 ms). On RINF's eight countries the map now locates 53,679 detectors instead of 5, 26,472 platform edges instead of 3,328 and 6,936 tunnels instead of 6,181, as RINF Atlas does.
- The map labels facet values in the reader's language (`lang=…`, else the browser's `Accept-Language`), then English, then without a language, then any; it took any language's label, so RINF's countries showed in Arabic (#260). The Map page picks the labels of the features it lists the same way.
- Row rules (TripleTrail Enterprise) hide the RDF 1.2 triple terms of the triples they hide, with the triples that name them (`rdf:reifies`, annotations), and nested triple terms whole, as sparql-guard does. A caller could read a hidden triple inside `<<( … )>>` or through a reifier (enterprise #9).
- With `#pragma tt.id-rewrites off`, `SAMPLE` gives the stored term as it is written in the data (`"-92"^^xsd:int`, `2.50`), as Jena does and as the other executors already did, not the canonical number (`-92`).
- `COUNT(DISTINCT *)` over a pattern with a blank node and a filter counted the solutions on term ids without the blank node's values, which the evaluator tells them apart by (3,000 instead of 15,000 in the test). Such a count is now left to the evaluator.
- On term ids, a `NaN` double or float compared with itself (`FILTER(?m = ?m)`, `?m IN (?m)`, or two variables holding the same `NaN`) was equal, so the row was kept. `NaN` now equals nothing, itself included, as the evaluator and Jena have it, under `=`, `!=` and `IN` (#11).
- A filter comparing a literal with an IRI the store doesn't hold read the IRI's placeholder id as a date-time on term ids (a panic in debug builds). It is now unequal to every term the store holds.
- A term that another writer commits while a query runs on term ids (#11) now gets one id in that query, whichever thread meets it first. It could get two before, so `DISTINCT` and joins on a value the query computes could see two terms.
- A negated property set between two bound ends (`?s ex:a ?o . ?s !ex:name ?o`, or two constants) gave one row in the evaluator however many triples join the pair, but one row per triple when an end is open, so the count depended on the join order. It now gives one row per matching triple in every case, as Jena does, and the id executor agrees. The id executor also no longer reads a query variable named `?__negated_p` as its own (#11).
- Under `--executor ids`, `<p>*` with an end bound by another pattern (`VALUES`, a `GRAPH` block) matched a term with itself even when the term is no node of the graph read (it occurs only in another graph, or only as a predicate). The evaluator gives no row there, and now neither does the id executor (#11).
- A `FILTER EXISTS` (or `NOT EXISTS`) no longer reads a variable its own group leaves free from a pattern joined to that group (#199). In `{ ?o ex:qty ?q FILTER EXISTS { ?o ex:next ?n } } ?o ex:link ?n`, the planner ran the group once per `ex:link` row with `?n` already bound, so the `EXISTS` looked for that one `?n` and the query could lose rows. Such a group is now joined instead.
- The OGC API link of **Cite this map** on the Map page dropped the layer's filters (#33).
- Under the id executor, a query grouped on a computed string and ordered on it (`BIND(STR(?v) AS ?k) … GROUP BY ?k ORDER BY ?k`, more than about 1,300 groups) failed with `unknown term Ephemeral#0`: it was evaluated on a newer view of the store than the one its rewrites made up ids for. It is now evaluated, and explained, on that view.
- A product of decimals with more than 18 digits after the point (`0.1234567891 * 0.123456789`) gave no value; it is now exact, as in Jena and Fuseki (`0.0152415787625361999`). Arithmetic on it reads it at 18 digits, as on a long quotient. See [Fuseki compatibility](docs/guide/11-fuseki.md).
- A `geo:gmlLiteral` whose `srsName` holds a character no IRI may hold (a space, a control character, `<`, `>`, a quote, …) is now an invalid literal. It was read with that name as its CRS, which the WKT the store writes for it could not hold, so the geometry could not be read back (found by the `geo_literals` fuzz target).
- Building the image for linux/amd64 and linux/arm64 together (the Release and Docker image workflows) no longer fails now and then with `failed to unpack package … File exists`: each architecture's build has its own crate cache.
- `ORDER BY` over a mix of numbers, strings and other literals (with `NaN` or `INF` among the numbers, say) no longer fails with a 500, "comparison function does not correctly implement a total order" (#148). Literals are ordered by kind first (plain strings, language-tagged strings, numbers, booleans, dates and times, other datatypes), as `MIN` and `MAX` order them, then by value; durations by one number of seconds (a month as 1/12 of 365.2425 days), as XSD leaves months and days unordered; an integer or decimal and a double that are equal as doubles by their exact values (`9007199254740993` after `9007199254740992`).
- An OGC API feature, and a map tile's feature, whose geometry path has alternatives takes the geometry of the first alternative that gives it one (#316), in the shape's order. It took the most detailed of them all, so a running track of RINF Norway with a line of its own came with the whole line of the section it is part of (a `GeometryCollection` of hundreds of lines), and a page of tracks was three times the bytes. `geometries=all` still gives them all.
- The web UI's top bar no longer hides tabs under the search box on screens 1401 to about 1900 px wide (#365): at every width, tabs that don't fit scroll sideways, a mouse wheel over them scrolls them, and the current page's tab is kept in view.

## 0.1.0 - 2026-11-21

The first release: an Import page, a faster and richer map, SHACL messages and lookup graphs, the id executor behind `--executor ids`, and a Docker image published with each version tag.

### Added

- A spatial filter for the map's tiles and facets and the OGC API's items (#33): `area` (WKT, or the IRI of a resource with a geometry), `rel` (`intersects`, `within`, `contains`, `touches`, `crosses`, `overlaps`, `disjoint`, `dwithin`) and `dist` (metres, for `dwithin`). Candidates come from the spatial index. See [the guide](docs/guide/10-maps-and-apis.md#filter-by-a-spatial-relation-to-an-area).
- `--map-basemap 'TITLE|URL|ATTRIBUTION|MAXZOOM'` (#52): a base map may give the last zoom its provider has tiles for (0 to 24, default 19), and the Map page enlarges that zoom's tiles beyond it instead of asking for tiles that are not there. `metadata."tripletrail:basemaps"` in `style.json` lists each one's `maxzoom`.
- Step-by-step provider setups for single sign-on (TripleTrail Enterprise, enterprise #3): Keycloak (the clients, the audience mapper, groups and realm roles, the browser client) and Microsoft Entra ID (the app registration, version 2 tokens, app roles or the groups claim and its 200-group limit, the browser sign-in), in [server.md](docs/server.md#setting-up-keycloak). The Keycloak setup is tested against Keycloak 26 in the enterprise repository.
- `tripletrail validate --lookup FILE` (and `--lookup-graph IRI` with `--location`) reads vocabularies, code lists and ontologies with the data, for `sh:class`, paths and SPARQL constraints, without validating them: focus nodes come from the data only (#91). RINF data checked with ERA's vocabularies no longer reports the vocabularies' own resources. `Engine::validate_report_with` and `validate_counted_with` take the lookup graphs. See [the guide](docs/guide/06-validation-and-reasoning.md#read-vocabularies-without-checking-them).
- Map facets of several collections in one request (#92): `/{ds}/tiles/facets?collection=A&collection=B` answers each collection's counts, their total, and the facets they share (such as a country) summed over them. See [the guide](docs/guide/10-maps-and-apis.md#narrow-facets-and-tiles-to-an-area-a-graph-or-a-text).
- A pack or a dataset's own set can show only its own classes on the map (#92): `<urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map` keeps the generated shapes it does not override or refine from that reader, so the map has no layers for RINF's references and coordinates, while the OGC API and describe pages still have them. See [the guide](docs/guide/10-maps-and-apis.md#shape-packs) and [shapes](docs/server.md#shapes).
- `serve` makes each dataset's map in the background once the datasets are open (#92): its collections and the unfiltered facet counts of each, so the first visitor of a large dataset no longer waits for them (on RINF's eight countries, 40 s for the 31 collections). The log says when it is ready; `--no-warm-up` turns it off. See [the guide](docs/guide/10-maps-and-apis.md#the-map-page) and [the server options](docs/server.md#main-options).
- An Import page in the web UI (`/$/ui/import`) (#20): drop a file, see it as Facade-X triples, edit the drafted `CONSTRUCT` that maps every column or key, preview the triples it makes and add them to a named graph, or download the query to run with `tripletrail lift`. The file stays in the server's memory for an hour, never on its disk, the query can read only that file, and only someone who may write to the dataset can import. Its API is `POST /{ds}/import`, then `/{ds}/import/{id}/preview` and `/run?graph=`. See [the guide](docs/guide/07-lifting.md#import-a-file-in-the-web-ui) and [Importing files](docs/server.md#importing-files).
- Map facets and tiles take three more filters (#92): `bbox` (the features in a map area, through the spatial index), `graph` (the features of some named graphs) and `q` (the features whose indexed text holds every word, as the map's search box matches), alone or together with the facet filters. See [the guide](docs/guide/10-maps-and-apis.md#narrow-facets-and-tiles-to-an-area-a-graph-or-a-text) and [the server reference](docs/server.md).
- The legend of a map coloured by a range counts its features (#92): with `color={key}`, `/{ds}/tiles/facets/{collection}` gives that facet's colour classes (the shape's `tts:colorClasses`, else the map's round ones) with the features drawn in each under the filters, and the Map page's key shows them, with the features that have no number. See [the guide](docs/guide/10-maps-and-apis.md#count-the-classes-of-a-coloured-map).
- Lighter map tiles at low zooms (#92): below zoom 8, a layer of more than 1,000 features in a tile has a 512 extent instead of 4096 and one feature per position (the one drawn on top), as RINF Atlas sends them. Small layers keep every feature. See [vector tiles](docs/server.md#vector-tiles).
- Data quality on the map (#92): with `tts:qualityReport <graph>` in the shapes, a stored SHACL validation report becomes a facet of every layer, each feature's worst severity (`violation`, `warning`, `info` or `ok`), to count, filter and colour by, and shared by a panel of several layers. See [the guide](docs/guide/10-maps-and-apis.md#show-data-quality-on-the-map).
- A version tag publishes the Docker image by itself (`1.2.3`, `1.2` and `latest`; a pre-release tag such as `v0.1.0-rc.3` only `0.1.0-rc.3`), so another image can copy the `tripletrail` command out of it (#93): the binary is `/usr/local/bin/tripletrail` and `/usr/share/doc/tripletrail` holds the licence files to ship with it. See [the guide](docs/guide/13-production.md#ship-the-command-in-another-image).
- Under row rules (TripleTrail Enterprise, enterprise #5), queries may call the built-in services: `st:`, the window service, path search and `pgr` routing read only the rows the caller sees (their sub-selects, the edges path search follows, the networks routing builds, cached apart per rules), and answer as on a store holding only those. Before, a query with `SERVICE` was refused (400) under row rules. `pgr:shapes`, `pgr:vehicle`, `pgr:compatibilityShapes`, `pgr:shaclRules`, other services and a service inside another stay refused. See [the guide](docs/guide/12-access-control.md#rows-hidden-from-some-callers).
- Access-control tests (enterprise #9): a key rotated in the auth file works without a restart and the old key is a 401 from then on, never anonymous, even with anonymous access on; updates sent while a policy file is swapped back and forth are each applied whole or refused whole.
- Leak tests under row rules (enterprise #9): in the enterprise build, `tests/leaks.rs` asks its several hundred requests, twice (queries, explain, RDF4J, Graph Store Protocol, describe, VoID, listings, OGC API Features, tiles, search, GraphQL, workspace samples) of a server where `sg:visibleIf` hides draft features, people without clearance and secrets (also as objects, and a graph holding only hidden rows) and `sg:hideProperties` hides properties on targets and everywhere, and of a server holding only what the rules let the caller see; every answer must be the same.
- Facade-X reads the RDF a web page embeds with `html.metadata=true`, as SPARQL Anything does with Any23: RDFa (the RDFa 1.1 and 1.0 processors) and Microdata join the page's Facade-X triples, with every literal a plain string (#20). See [the guide](docs/guide/07-lifting.md#data-a-web-page-embeds) and [the HTML options](docs/facade-x.md#html).
- Facade-X reads tar archives compressed with bzip2 (`.tar.bz2`, `.tbz2`, `application/x-bzip-compressed-tar`), as listings and with `from-archive`, as it already did gzip (#20). The decoder is the pure-Rust `crabz2` crate (MIT, no dependencies), which also reads blocks that do not compress and files of several streams (as pbzip2 and lbzip2 write). See [the guide](docs/guide/07-lifting.md#files-inside-an-archive).

- `--executor ids` (and `#pragma tt.executor ids` for one query) answers a `SELECT` whose pattern runs on term ids straight from the id tables, without the evaluator (#11): joins, `OPTIONAL`, `MINUS`, filters on ids, `ORDER BY` of variables, `DISTINCT`, `OFFSET` and `LIMIT`, each term of the answer decoded once. On 133k orders a three-pattern join returning every row took 340 ms and takes 164 ms, and an `OPTIONAL` 129 → 16 ms, with the same answers. `spareval`, the evaluator, stays the default for now; `/{ds}/explain` says which one answered. See [the guide](docs/guide/13-production.md#limits) and [the server options](docs/server.md#main-options).

### Fixed

- A spatial join of a few lines against many more polygons on the tripletrail store no longer runs out of memory (#2). It kept every polygon it tested in the store's cache and read them in the order the sweep met them, at random. It now finds candidates from the lines' segments, then reads each polygon once, in storage order, without keeping it. On 8 million synthetic polygons and 308,000 lines the join answers in 23 to 26 s at 6 GB peak, where it was killed at 15 GB; on 1 million polygons it takes 1.5 to 1.9 s (was 1.8 to 3.8 s) and keeps 32 MB of geometries (was 540 MB).
- SHACL: solutions of a SPARQL constraint that make the same result (focus node, value, path and message) give one `sh:ValidationResult`, as pySHACL does, where each gave its own (#91). On one RINF dataset with ERA's shapes, 3,296 of 125,896 results were such repeats, from queries that join through several paths.
- SHACL: the `sh:message`s of SPARQL-based constraints and constraint components are filled in (#90): each `{$var}` and `{?var}` of a `sh:resultMessage` takes the value of the solution that made the result, or of the component's parameter (SHACL 5.3.2, 6.4), where they were copied as written. ERA's RINF shapes rely on it. See [the guide](docs/guide/06-validation-and-reasoning.md#rules-in-sparql-with-messages-that-name-the-problem).
- With `--union-default-graph`, a spatial query over data in named graphs uses the spatial index again (#89). The rewrite estimated `?x geo:asWKT ?w` from the real default graph, which is usually empty, so it left every window to the `FILTER` and scanned every geometry: map tiles of named-graph data were 30 to 100 times slower than the same data in the default graph. It now estimates over every graph, as the query reads them.
- `ORDER BY` over dates, times or dateTimes with and without a timezone no longer panics ("user-provided comparison function does not correctly implement a total order"; the server answered 500) (#78). A value without a timezone is read as UTC, as Jena's F&O comparison does, where XSD leaves values less than 14 hours apart unordered; values of the same instant come in the order of their text, and `NaN` after every other number. `MIN` and `MAX` order the same way. See [the guide](docs/guide/11-fuseki.md#small-differences).
- Query page: MatGUI's **Explain** tab of the results showed no plan and said "No engine recognised for this endpoint", as it knows only QLever, GraphDB, Stardog, Blazegraph and Neptune. For this server's own endpoints it now asks `/{ds}/explain` (the Engine list reads "Detect (TripleTrail)") and draws the plan as a tree with the rows and time of each step. See [the guide](docs/guide/02-first-steps.md#see-how-a-query-ran).
- A dataset's turn (`maxConcurrent`) ends once its answer is read to its end, before the last bytes are written, as the caller's turn already did: a client that sends its next request as soon as an answer is in no longer waits for, or is refused for, the turn the answer still held, and `/$/stats` no longer shows it running.
- A division of decimals or integers, `AVG` and `win:avg` keep the digits Jena keeps (#8): the exact quotient when it ends, else 24 digits after the point rounded half to even (`2 / 3` is `0.666666666666666666666667`). They were cut, not rounded, after 18 digits. An `xsd:decimal` with more than 18 digits after the point, such as one Fuseki wrote, is now a number in arithmetic and comparisons (read at 18 digits) instead of an unknown literal. See [the guide](docs/guide/11-fuseki.md#small-differences).
- Result tables of the id rewrites are numbered over the whole process instead of per thread, so two queries evaluated at the same time (the map's facets, four at once) never name the same table. A view that held another query's tables could otherwise have answered one query's columns from the other's rows: a likely cause of the map facets that once came back with each other's counts (#7).
- A vector graph saved to its file (`<ds>.networks/vectors/`) counts as being made until the file is written: once its status says done, nothing writes to the folder any more.
- Installing, replacing or removing a shape pack changes the map, the OGC API's collections and their tiles at once; before, they kept the shapes of the pack before until the data or the dataset's own shapes changed. The guide's example packs now `tts:refines` the generated station shape, so the stations stay on the map as the guide says.

### Changed

- Row filters can hide a shared set of resources but for a few of each filter's own (`RowFilter::hide_shared`, `SharedHidden`, enterprise #7), held as a bitmap when the ids are dense. An "own records" rule (`sh:hasValue sg:requestingAgent`) uses it in TripleTrail Enterprise: every agent's filter shares the targets and lists only the agent's records, instead of holding every hidden target (about 4.5 MB per agent on 200,000 offers). A row filter skips its empty sets when testing a quad. `Snapshot::store_id` and `RowShapes::id` give keys for caches of what is derived from a store version and a set of shapes.
- Under `--executor ids`, `BIND` and `SELECT (expr AS ?v)` run on term ids too (#11): copies, constants and `+ - *`, `ABS`, `ROUND` and the other number kernels, with the literals the evaluator writes. A `FILTER` on a computed value is computed from its expression. On 133k orders, `BIND(?a * ?q AS ?g) FILTER(?g > 400000)` took 222 ms and takes 49 ms, and a select expression over a join 197 → 59 ms. Decimal products no longer give up past about 170 (they are exact on 256 bits), and numeric constants such as `2.5e0` are read by value, so more filters and sums run on ids in either executor. See [the store](docs/store.md).
- Under `--executor ids`, `VALUES` runs on term ids too (#11), and a `BIND` the ids can't compute (`STR`, a division) is found before the patterns run, not after, so such a query takes as long under `ids` as under `spareval` again. A computed number the store inlines is made straight into its id, without a literal or a lookup: `BIND(?a + 1 AS ?b)` over 133k doubles 116 → 77 ms. A `BIND` or `VALUES` constant the store doesn't hold (`2.5e0` when it holds `2.5`) compared by value in a filter is left to the evaluator.
- Under `--executor ids`, a `GROUP BY` with 1,024 groups or more is answered from the table of ids its counts and sums are kept in (#11), and so is any sub-select whose pattern runs on ids. Over 10,000 customers of 133k orders, `GROUP BY ?c ?name` with a count takes 11 ms instead of 20, and `SUM` with `ORDER BY` and `LIMIT` 20 instead of 27.
- Under `--executor ids`, sub-selects with `DISTINCT`, `REDUCED`, an `ORDER BY` of variables, or `LIMIT` and `OFFSET` under an order run on term ids too (#11). On 133k orders, `{ SELECT DISTINCT ?c ?q … }` takes 49 ms instead of 214, and a `DISTINCT` sub-select joined with a pattern 17 ms instead of 37.
- Under `--executor ids`, SPARQL JSON, CSV and TSV answers are written straight from the term ids (#11): each distinct term of the answer is decoded and written once, on the query threads, and copied into the rows where it occurs, byte for byte as before. A three-pattern join returning 133k rows went from 142 to 88 ms as CSV and from 228 to 119 ms as JSON (from 333 and 402 ms with the evaluator). The result cache keeps such answers as they are. See [the server options](docs/server.md#main-options).
- Filters that compare or compute on stored `xsd:double` values (`FILTER(?a > 4000)`, `?a * 1.21 > 5000`) run on term ids (#11): over 133k doubles, 60 → 15 ms and 89 → 27 ms, with the same answers. Integers and decimals are turned into doubles as before. `SUM(?a * 1.21)` runs on ids too (210 → 102 ms grouped); like the other double sums, it is summed exactly and rounded once, so its last digit can differ from before.
- `ORDER BY ?v LIMIT k` over inline doubles, decimals, dates and date-times is ordered on term ids (#64), and only the first rows are read back: the top 50 of 133k double amounts took 54 ms and now take 17 ms, and 319 → 34 ms with a three-pattern join. Rows with equal values keep the order they were found in.
- `SUM` and `AVG` over stored `xsd:double` values (also mixed with integers and decimals) run on term ids (#62): a `GROUP BY` of 133k doubles into 10k groups took 170 ms and now takes 50 ms. The sum is exact and rounded once, so it no longer depends on the order of the rows; it can differ from Fuseki's, which rounds after each addition, in the last digit (ten times `0.1` is `1`, not `0.9999999999999999`). See [the guide](docs/guide/11-fuseki.md#small-differences).
- `FILTER(?v IN (…))` and `NOT IN` with a list of IRIs and literals look each row up in a hash set of the items' term ids (#63) instead of comparing it with every item: 1,000 IRIs over 133k rows took 933 ms and now take 16 ms, close to the 11 ms of the same list as `VALUES`. Answers are unchanged: numbers of different datatypes still compare by value.
- A caller limited by graph grants or row rules keeps the count and id-row shortcuts the whole store has (tripletrail-enterprise#7): they read a view without the other graphs, the copies of a triple in several granted graphs and the hidden rows. On 200,000 offers in 10 graphs, a range count took 95 ms for a caller granted half of the graphs and 190 ms under a row rule, and now takes 8 and 13 ms (11 ms for a caller who sees everything); `COUNT(*)` of a class went from 10-16 ms to 2-4 ms. Answers are unchanged.
- Every answer carries `Server: TripleTrail/<version>` instead of `tiny-http (Rust)`, and `--cors` lets pages read it, so query tools can recognise the engine by it. The Explain plugin of MatGUI and YASGUI does not yet: its TripleTrail engine waits for a plugin release.

## 0.1.0-rc.2 - 2026-11-20

The second release candidate: vector search for GraphRAG, more full-text syntaxes, a richer Map page and describe pages, and fixes to spatial filters over property paths.

### Added

- `POST /{ds}/search/similar` takes the same parameters as a form (`application/x-www-form-urlencoded`), for a query vector too long for a URL: 768 numbers make about 17 KB, which nginx and Cloudflare refuse with 414. The Search page's **Find similar** sends its vector this way.
- **Find similar** on the web UI's Search page (#219): type a text or paste a resource's IRI, pick the property holding the vectors, and get the ten nearest resources with their similarity, linked to their describe pages. A text is turned into a vector in the browser by the user's own AI service (the one set up for the Workbench's AI tab, with its key, through its OpenAI-compatible `/embeddings`) and the server gets only the numbers; the embedding model is remembered per service. The card shows when the dataset has `tt:vector` values. See [the guide](docs/guide/10-maps-and-apis.md#search-by-meaning).
- `GET /{ds}/search/similar` (#219): retrieval for GraphRAG. Give a property and a query vector (`vector=[…]`, computed by the application with its own embedding model) or a resource (`iri=`), and get the `k` nearest resources (10 by default, at most 100) with their scores and their concise bounded descriptions in JSON-LD; `describe=false` leaves the descriptions out. A caller limited to some graphs or rows finds and sees only what it may read. See [vector search](docs/vector-search.md#retrieval-for-graphrag).
- Hybrid search in one SPARQL query, tested: `tt:search`, a spatial filter and `ORDER BY DESC(tt:cosine(…)) LIMIT k`, answered from the vector index. See [vector search](docs/vector-search.md#hybrid-search).

- Full-text search accepts more engines' syntaxes (#12), answered from the same index: Stardog's `SERVICE fts:textMatch { [] fts:query "…" ; fts:result ?literal ; fts:score ?score ; fts:limit n ; fts:offset n }`, Virtuoso's `?literal bif:contains "…"` in Virtuoso's text expression syntax (`AND`, `OR`, `AND NOT`, quoted phrases and `'word*'`), Jena's `apf:textMatch` (LARQ), QLever's `SERVICE textSearch:` and `ql:contains-word` (each word required, the literals as text records), and GraphDB's Lucene, Elasticsearch, Solr and OpenSearch connectors (`?search a luc-index:… ; luc:query "…" ; luc:entities ?entity . ?entity luc:score ?score`, with `luc:limit` and `luc:offset`). What can't be answered the same way is refused with the reason: `fts:threshold`, `fts:highlight`, `NEAR` or parentheses in a `bif:contains` string, QLever's entity searches, and the connectors' snippets and ordering. See [full-text search](docs/full-text-search.md#blazegraph-stardog-virtuoso-qlever-graphdb-and-jenas-apftextmatch).
- Map page controls: an eye per layer to show or hide it (with **Show all** and **Hide all**), a magnifier that zooms in to a layer not drawn at this zoom, a funnel icon for a layer's filters with the number on, **Zoom to all the data**, a **Base map** menu (the server's map, the same in grey, none, and those added with the new `tripletrail serve --map-basemap 'TITLE|URL|ATTRIBUTION'`), **Fullscreen** with the layer list, and an outline on the feature open in the detail panel. The link keeps the base map (`basemap=`); `style.json` lists the base maps in `metadata."tripletrail:basemaps"`. See [the Map page](docs/guide/10-maps-and-apis.md#the-map-page).

- Describe pages laid out as rinf-describe's: a header with the classes, title and IRI and the buttons Copy IRI, Share (a link to the page and tab), Open in map (with the resource selected), Explore and Export, then tabs: the Overview and the shapes' own tabs, All properties, Incoming links, Graph (the resource's neighbourhood), Data model (its classes and superclasses as UML boxes from the shapes, with a table of every attribute and the model as Mermaid) and RDF (Turtle, JSON-LD, N-Triples or RDF/XML to read, copy or download). The tab is in the address (`&tab=`). Without the web UI or script, the sections are shown one under the other. See [describe pages](docs/guide/10-maps-and-apis.md#describe-pages).
- Web UI: a **Share** button in the top bar copies a link that opens the same view for a colleague (the Query page's link carries the query, its tab title and result view, never the admin token; the Map page's link now also holds the feature open beside the map as `feature=IRI`, and the Shapes page's the shape shown as `?shape=IRI`), and a copy button follows every IRI the pages show (map features, Explore nodes, search results, shapes, a dataset's endpoint). See [Web UI](docs/server.md#web-ui).

### Changed

- Transitive property paths run on term ids (#11): `?s <p>+ ?o`, `?s ^<p>+ ?o`, and `<p>*` with a constant end, alone or joined, filtered, counted or grouped with other patterns, are found by a search over the predicate's edges on ids instead of one start at a time in the evaluator: from the values the other patterns give when they bind an end (either end), else over all the edges. Same answers. On a tree of 200,000 nodes (1.48 million pairs), a `GROUP BY` count over `?s <p>+ ?o` takes 0.19 s instead of 1.05 s, and the path joined with a class and counted 0.05 s instead of 1.61 s; a path from a few bound starts stays at about 1 ms. `#pragma tt.id-rewrites off` turns it off. See [the store](docs/store.md#design).
- A resource's Turtle document (Linked Data and `/{ds}/describe`) declares prefixes for the namespaces it uses, and every format names blank nodes `b0`, `b1`… in the order they come, so the same description is the same text.
- Web UI: every page uses the full width of the window (the Query, Map, Shapes and admin pages stopped at 1,400 pixels), and the fields outside the top bar (search, number and date boxes, text areas) take the page's colours instead of the browser's grey, most visible in the dark theme.
- `ORDER BY DESC(tt:cosine(?v, "[…]")) LIMIT k`, or `ORDER BY DESC(?score)` with `?score` bound to that cosine, is answered from the copy of the vectors that `tt:nearest` reads (#236): the query is evaluated again with `?v` kept to the vectors most similar, each one compared, so the answer stays exact and other patterns and filters still apply. It works on the union default graph and for a caller limited to some graphs. Among 100,000 vectors of 768 numbers: 40 ms instead of 6.2 s; at most two rounds, so a filter that keeps one row in a hundred costs about 130 ms instead of 93 ms. A query with its own dataset or under row-level rules, with an `OFFSET` and `LIMIT` past a sixteenth of the vectors, or over a property that also has plain strings in the form of a vector, is evaluated as before. See [vector search](docs/vector-search.md#functions).

### Fixed

- A spatial `FILTER` (`geof:sfWithin`, `geof:distance` and the other relations) over a geometry reached by a property path with an alternative, `?`, `*` or `+` (`?x (a|b/c)/geo:asWKT ?p`) gave every candidate geometry for every row, including those outside, repeated (#48). The parser joins such a path to the rest through a blank node, which the spatial rewrite didn't count as a link. Answers now match the evaluator's.
- The same for a GeoSPARQL relation written as a triple (`?g geo:sfWithin ?rg`) on a geometry reached by such a path (`?x (a|b)/geo:hasGeometry ?g`): every geometry for every row (#54).
- GeoSPARQL relation triples (`?g geo:sfWithin ?rg`) inside `FILTER EXISTS`, `FILTER NOT EXISTS` or `BIND(EXISTS …)` were not inferred: `EXISTS` matched only asserted relation triples, so it kept no row and `NOT EXISTS` every row (#56). The spatial rewrite now reaches the patterns inside expressions.

## 0.1.0-rc.1 - 2026-11-17

The first release candidate under the name TripleTrail, for trying it in place of Fuseki and Oxigraph.


### Fuseki parity

- `MIN` and `MAX` over values of different kinds answer as Jena (#517): values are ordered by kind first (IRIs, plain strings, language-tagged strings by tag, numbers, booleans, dates and times, durations, other datatypes last), then by value, and equal values by their text. `MAX` of `3.0`, `"3"^^xsd:decimal`, `3` and `3.0e0` is now `3.0e0` (was `3.0`), and `MIN` of those and a plain `"3"` is `"3"` (was `2.50` beside them). `ORDER BY` is unchanged.
- A dataset's own full-text properties (#188): `tripletrail serve --text-properties kg=IRI` (once per property, `*=IRI` for every dataset), or `text-properties:` in a dataset of the `--config` file, adds properties whose literals `tt:search` and `text:query` index, as the fields of a jena-text `text:entityMap`; `*` reaches datasets created over the admin API too, and `tripletrail query`/`update` take `--text-properties IRI`. Before, only `rdfs:label`, `rdfs:comment`, `skos:prefLabel`, `skos:altLabel` and the Dublin Core titles and descriptions were indexed, and `text:query` on another property answered 400. `tripletrail config import-fuseki` carries an entity map's fields over as `text-properties` instead of listing them as not carried over. `Engine::set_text_properties`.
- `tripletrail import-jena-rules FILE` (#831): a rule file of Jena's `GenericRuleReasoner` as SHACL-AF SPARQL rules (Turtle), for `tripletrail infer` and a dataset's shapes. The body's triple patterns and builtins (comparisons, `noValue`, arithmetic, `strConcat`, `uriConcat`, `regex`, `makeTemp`, `now`, …) become the `WHERE`, the head's triples the `CONSTRUCT`; backward rules run forward. Rules SPARQL can't say (functors, builtins in the head, `table`) are left out and listed with the reason.
- RDF/JSON and TriX (#831): Jena's `application/rdf+json` (`.rj`) and `application/trix` (`.trix`) are read and written by the Graph Store (`GET`, `PUT`, `POST`, multipart parts), CONSTRUCT and DESCRIBE answers, `tripletrail load`, `serve --load`, `convert`, `dump` and `query`/`update --data`. RDF/JSON holds one graph; TriX a graph or a dataset. RDF 1.2 triple terms are written as Jena does (`"type": "triple"` and a nested `<triple>`). Jena's binary RDF too: RDF Thrift (`application/rdf+thrift`, `.trdf`) and RDF Protobuf (`application/rdf+protobuf`, `.prdf`), read in every form Jena writes (prefix names, value forms, repeats), and SELECT results as `application/sparql-results+thrift` and `+protobuf`. Written by hand on Jena's schemas, with no new dependency. TriX and the binary formats stream as they are written; RDF/JSON, grouped by subject, holds at most 1,000,000 triples.
- Blank nodes belong to their file (#840): `tripletrail load`, `serve --load`, Graph Store uploads (`PUT`/`POST /{ds}/data`, each part of a multipart one) and `Engine::load` give each document its own blank nodes, as Jena's loaders and Fuseki do. Before, `_:b1` in two files, or in two uploads into one dataset, was one blank node. A label is stored as a 32-digit hash of it, keyed per load, so dumping and loading again never lengthens labels; the parallel N-Triples/N-Quads loader uses one key per load, so a label that two parts of one large file share stays one node. `Engine::load_with_blank_nodes(…, BlankNodes::Keep)` keeps the labels; the Python `Engine.load` keeps them as pyoxigraph does, and takes `rename_blank_nodes=True`.
- `tripletrail serve --config tripletrail.yaml` (#826): the server's options and its datasets (name, path, read-only, union default graph, RDFS or OWL 2 RL, aliases) from a YAML file, as a Fuseki assembler file gives them. Flags and `TRIPLETRAIL_*` variables win over the file; `/$/server` gives the file in use (`configFile`).
- `tripletrail config import-fuseki config.ttl` (#826): a Fuseki configuration translated to such a file (services, union default graph, RDFS or OWL reasoner, query timeout, data files), with what it can't carry over listed at the end.
- `POST /$/compact/{ds}`, `/$/validate/query|update|data|iri|langtag`, `POST /$/sleep` and `GET /$/logs` (#831): Fuseki's compaction (a task that folds the log now), its syntax checks in its JSON shape, and its small admin endpoints.
- `POST /{ds}/patch` (#831): Fuseki's RDF Patch service, the patch applied as one update.
- `POST /{ds}/shacl?graph=&target=` (#829): Fuseki's SHACL service, validating a dataset (a graph, or its named graphs as one, as Jena's union graph) against shapes sent in the body and answering the W3C report as RDF.
- Full-text queries written for Blazegraph and Stardog run unchanged (#188): `?o bds:search "words"` with `bds:relevance`, `bds:rank`, `bds:maxRank`, `bds:minRank`, `bds:matchAllTerms` and `bds:prefixMatch`, and Stardog's `?literal textMatch ("query" limit)`, on the same index as `tt:search`. Both match literals, one row per literal. Options that would answer differently (`bds:minRelevance`, a Stardog score threshold, `bds:matchExact`) are refused with a 400. All the full-text forms (`tt:search`, `text:query`, `bds:search`, `textMatch`) now work in the `WHERE` of an update, in its first operation that changes data; before, an update matched them as data and changed nothing.
- `tt:search` and `text:query` take the query string from a variable bound by the rest of the query (#188), as Jena does: `VALUES ?q { "zuid" "noord" } ?s text:query (rdfs:label ?q)`, a `BIND` or a triple pattern; each distinct string is searched with its own limit, read in what the caller may see. Before, a variable query string answered 400.
- `text:query` reads more of Lucene's syntax (#830): `AND`, `NOT`, `+word`, `-word` and phrases of several words, and takes Jena's `lang:` and `highlight:` options; with `lang:`, words match their other forms in that language (Snowball stemmers for 18 languages, as Jena's multilingual index). Other Lucene syntax is still refused rather than read differently.

### Command line

- Offline tools for Jena users (#828): `tripletrail query` (`arq`, `tdb2.tdbquery`), `tripletrail update` (`tdb2.tdbupdate`), `tripletrail dump` (`tdb2.tdbdump`) and `tripletrail convert` (`riot`, with `--validate` and `--count`) run on data files or on a dataset folder, without a server. See [offline tools](docs/server.md#offline-tools) and [coming from Fuseki](docs/guide/11-fuseki.md#without-a-server).

### Spatial

- A WKT literal with a signed NaN X or Y (`POINT(+nan 1)`) is invalid, as one with `nan` already was. Before, it parsed, and the WKT written back from it did not. `st:ST_H3Cells` and `geof:asDGGS` on a polygon with a latitude past ±90° are an error at once; before, they tried to cover most of the globe. Both found by the fuzz targets.
- A query with bound variables, RDF4J's `$name` parameters or the Python API's `substitutions`, keeps the GeoSPARQL rewrite. Before, it was evaluated as written: a relation triple such as `?f geo:sfWithin ?area` with `?area` bound matched only asserted triples (usually none), and computed properties such as `geo:hasMetricLength` matched nothing. The shortcuts that answer a whole query or aggregate from the store (nearest neighbours, counts, range scans) still stay off for such a query.
- jena-geosparql's spatial property functions (#827): `spatial:nearby`, `withinCircle`, `withinBox`, `intersectBox`, `north`, `south`, `east`, `west` and their `…Geom` forms (`spatial:` = `http://jena.apache.org/spatial#`) find features as in Fuseki, from TripleTrail's own spatial index (a few milliseconds among 200,000 features). Before, such a query matched nothing. Compared with Jena 5.2 on 44 queries over random points, lines and polygons, the answers are the same, `withinBox` included (#838): when it searches for features it tests their bounding boxes, as Jena does, and a bound subject must lie within the box. New `st:ST_EnvelopesIntersect` tests whether two bounding boxes meet, from the spatial index. `spatialf:distance` now gives Jena's distance on geographic geometries: the haversine distance between the nearest points of the two in longitude and latitude, not the geodesic one. See [spatial](docs/spatial.md#jenas-spatial-search-spatial) and [coming from Fuseki](docs/guide/11-fuseki.md#spatial-search).

### Enterprise edition

- TripleTrail Enterprise build and licence keys (#734): `cargo build -p tripletrail-server --features enterprise` (or `docker build --build-arg EDITION=enterprise`) adds the proprietary `crates/tripletrail-enterprise`; the default build is unchanged and CI checks it never contains that code. The enterprise build reads a signed offline licence (`--license-file`, `TRIPLETRAIL_LICENSE_FILE`, `TRIPLETRAIL_LICENSE`; Ed25519, no phone-home), warns 30 days before expiry, keeps working for a 30-day grace period after it, and never refuses to start. `tripletrail license inspect` and `GET /$/license` show a licence's standing; `tripletrail --version` and `/$/server` (`edition`) name the edition. `tripletrail-license-issuer` makes signing keys and issues licences and is never shipped. See [TripleTrail Enterprise](docs/enterprise.md).
- Proposed shape changes (#145, licence feature `review`): on a dataset whose shapes come from git, `POST /$/datasets/{ds}/shapes/proposals` takes the shapes editor's changes and a title, commits the changed files on a new branch onto the pulled commit through GitHub's or GitLab's REST API, and opens a pull or merge request against the bound branch; `GET …/shapes/proposals` lists them. The binding takes `forge`, `api`, `project` and `reviewTokenFile`; a pull now records each file's path in the repository.
- A proposal says what it changes for each reader and profile (`effects`: node shapes added, removed and changed, with their rows by key or path), in its answer and its pull request's description; `POST …/shapes/proposals?dry=true` shows the files and effects without asking the forge (#145).
- A proposal validates all of the dataset with the shapes as they are and as proposed, both on one snapshot of the store (writes go on meanwhile), in the background and one at a time (`queued`, `running`, `done`, `failed`, or `interrupted` by a restart). It keeps the result as its `validation` (results before and after, new and gone, new ones by shape; results are counted as they come, and past 4 million distinct ones only by shape) and comments with the counts on the pull request; the new results themselves (data) go there only with the binding's `reviewResults: true`. `validate=false` skips it, and a dry run validates with `validate=true`, within the request's time limit (#145).
- The Shapes page proposes changes on a set bound to git (#145): **Propose…** takes a title and a description, shows what the changes do for each reader, and opens the pull request; **Proposals** lists them with their status and validation. The note that a bound set's shapes come from the repository shows again.
- `GET …/shapes/proposals?refresh=true` asks the forge whether the open proposals' pull requests were merged or closed and keeps it (`status`, `checked`, `statusError`), for the dataset's admins, at most once a minute for each proposal and one refresh at a time; the Shapes page's **Proposals** list refreshes when it opens. A proposal's link is kept only when the forge gives an http(s) URL (#145).
- `datasets.<name>.shapeEditors` in the auth configuration names agents or groups (an SSO group, say) that may propose changes to the dataset's shapes, dry-run them and refresh the proposals without being its admins; they change nothing else (#145).

### Web UI

- Shapes page (#145): browse a dataset's shapes by class with their layer (generated, pack, own), change names per language, order, groups, keys, `dash:hidden`, `tts:hiddenFrom`/`onlyFor` and `sh:deactivated` in a table, preview the Turtle, edit an own file with live checks, and roll back to a kept version. New `GET …/shapes/outline` and `POST …/shapes/edit` (`dry=true` exports the changed files, also for a set bound to git or a read-only dataset). Editing a generated or pack shape writes a shape that refines it (new `tts:refines true`), holding only the changes, so the rest and properties the data gains later still come from below; it also refines a pack shape that replaces the generated one later. **Preview on map** draws the unsaved changes (`dry=true&all=true` gives the whole set). Profiles on the Shapes page: put a shape in profiles (`profiles` setting, `tts:inProfile`), make a new profile (`"profiles": [{iri, label}]` in the edit), and show one profile's shapes; the outline lists the profiles. **Preview a describe page** shows one instance's page with the unsaved changes (`/{ds}/describe?iri=…&preview={id}`). Forms built from editor shapes (SHACL with `dash:editor`, `GET …/shapes/form`) change every setting of a node or property shape, with the new settings `color`, `minZoom`, `drawOrder`, `facet` and `time`. **Preview search** and **Preview the REST API** open those pages with the unsaved shapes (`preview=` on `/{ds}/search/…` and reads of `/{ds}/api/…`). **Diagram** draws a shape with the shapes it links to and those linking to it; the outline gives each property's `class` or `datatype`.
- Path search over every predicate (#819): `SERVICE <http://w3id.org/tripletrail/path>` without `path:predicate` or a sub-select follows every link between IRIs, read from the indexes as the search goes, less those of `path:exceptPredicate`. Between one source and one target the shortest path is searched from both ends at once, so it reads the neighbourhoods of the two ends instead of the whole dataset. The Explore page's *Path from here* uses it, where it built a network of every triple first. See [paths over any predicates](docs/routing.md#paths-over-any-predicates).
- Search page: a shown property with several values lists them all (the first 10, resources in label order, then how many more) instead of the smallest one, read apart so that columns no longer multiply the search's rows (#142).
- Search page: **Search this area** from a layer of the Map page finds that class within the area the map shows (#142); the search model takes `"area": [minLon, minLat, maxLon, maxLat]`.
- Workbench **AI**: a `set_profile` tool puts a class's shape in a profile or takes it out (#146), and `get_dataset_shapes` takes a profile and keeps a class's property shapes.
- Workbench **Preview on map** (#146): the Map page drawn with proposed shapes, the AI's file or the workspace's `shapes/`, before Apply or Promote; `POST /{ds}/tiles/preview` answers a style, tiles, search and facets under `/{ds}/tiles/preview/{id}/`, kept for an hour.
- Workbench **AI** tab (#146): ask for shape changes in plain words with your own key (OpenAI-compatible services, Anthropic, or a local model in Ollama or LM Studio), the same setting as the Query page's assistant. The model reads the dataset's profile and shapes and checks the files it proposes. Each one is shown as a diff to apply to the workspace and then promote. Keys and requests stay in the browser, and data values are sent only when allowed. `POST /$/datasets/{name}/shapes/validate` now also works on an in-memory dataset without `--location`, and `/$/ui/tts.ttl` serves the `tts:` vocabulary. See [the Workbench](docs/server.md#workbench).
- **Configure with AI** on the Map and Search pages (#146): opens a Workbench workspace with a copy of the dataset's own shapes and the AI tab ready on that dataset (`/$/ui/workbench?configure={name}`), so promoting keeps the shapes the assistant left alone.
- Explore page (#226), `/$/ui/explore/{ds}?iri=…`: the graph around a resource, opened node by node, with large link sets grouped per predicate and shown 50 at a time, a panel with the selected node's values and links, pinning, hiding, filters on predicates and classes, a shareable link, and SVG and CONSTRUCT exports. The Map page's detail panel and the Search page's results link to it. See [the web UI](docs/server.md#web-ui).
- Explore page: shortest path between two resources (#226). *Path from here*, then another node or an IRI, adds the path (at most 8 links, either direction), highlighted and kept in the page's link. Labels stay readable when zoomed out, and the page fits a phone.
- Explore page: *Map* shows the nodes that have a geometry on a map beside the graph (#226), with selection shared both ways and kept in the link (`map=1`).

### User-defined functions

- SHACL-AF `sh:SPARQLFunction`s (#235): functions declared in a shapes graph (`sh:parameter` with `sh:order` and `sh:optional`, `sh:select` or `sh:ask` body, `sh:prefixes`) can be called by their IRIs in that graph's constraints and rules (`tripletrail validate`, `tripletrail infer`), and in any query or update with `tripletrail serve --functions file.ttl`, `Engine.with_functions(...)` in Python or `Engine::with_functions_from` in Rust. A body that is one expression (`SELECT ($km * 1000 AS ?m) WHERE {}`) is inlined into the calling query; other bodies run with the parameters pre-bound and give the first row's value. A function that calls itself, directly or through others, is refused. Callers limited to some graphs or rows may call only inlined functions (403 otherwise, as for `SERVICE`), and a body that hits the timeout fails its query. A `BIND` or `FILTER` expression left without a value by a cancelled query now ends the query with the cancellation. See [validation and reasoning](docs/validation-and-reasoning.md#user-defined-functions).

### Canonicalization and diff

- `tripletrail canon` writes a dataset (files or an on-disk dataset) in RDFC-1.0 canonical N-Quads and prints its SHA-256; `tripletrail diff` gives what changed between two releases, blank nodes matched through their canonical labels, as a JSON summary per graph, predicate and class, or an RDF Patch (#191). `POST /$/digest/{name}` computes a dataset's digest and `POST /$/diff/{name}?to=` compares two datasets, as tasks; Python has `Engine.canonical_digest()`, `Engine.canonicalize()` and `tripletrail.diff(a, b)`; `tripletrail::canon` in Rust. The W3C RDFC-1.0 test suite passes (SHA-384 aside); poisoned datasets, and long chains of alike blank nodes such as an RDF list of one value repeated, are refused within seconds (20,000 steps per blank node, 5 million units of work in all with copies of the labelling state counted by size, a search at most 200 levels deep).

### Validation

- Writes go on while `POST /{ds}/shacl` or `/$/datasets/{name}/validate` runs (#942): the validation reads its snapshot of the store without holding the dictionary lock for the run, so an update with new terms no longer waits for it to end (on a large production knowledge graph, a minute). The validation itself takes a little longer.
- SHACL rules run on several cores (#891): rules that read nothing the rules before them may write run together, and their triples are merged in rule order, so every rule sees what it would see run one at a time and the answers are unchanged. A rule copying a triple matched inside an `OPTIONAL` (`OPTIONAL { ?b ?p ?v }` constructing `?b ?p ?v`) no longer counts as writing any predicate, which kept every later rule waiting. On a large production knowledge graph (4 cores) the rules take 28.7 s instead of 46.8 s, and 14.2 s instead of 30.3 s in order (`ordered: true`, as that graph's pipeline runs them), with the same 1.2 M triples. `--query-threads 1` runs them one at a time.
- SHACL validation reports have `sh:detail` (#109): a result of `sh:node`, `sh:and`, `sh:or`, `sh:xone` or `sh:qualifiedMinCount` links to the value node's results against the nested shapes it fails, nested as deep as the shapes go, at most about 1,000 per focus node and shape. Details are not counted as results. The server's JSON results give them as `details`. The W3C SHACL tests still pass, as they leave `sh:detail` out of the comparison. See [validation and reasoning](docs/validation-and-reasoning.md).

### Facade-X and RML

- Facade-X `html.parser=xml` (#156): the HTML triplifier reads the file with an XML parser, keeping names as written and adding no `html` or `body`, and writes `innerHTML` as SPARQL Anything does in that mode. See [Facade-X](docs/facade-x.md).
- RML-star (#159): subject and object maps with `rml:quotedTriplesMap` (with or without `rml:joinCondition`) and `rml:NonAssertedTriplesMap`. Quoted triples are written as RDF 1.2 reifiers, `_:r rdf:reifies <<( s p o )>>`, one blank node per triple. The RML-star test cases pass, 8 of them once a stray Markdown line is removed from their data. See [R2RML and RML](docs/rml.md#quoted-triples-rml-star).
- Python: `Engine.run_mapping(mapping=None, *, path=None, yarrrml=False, base_dir=None, allowed=None, to_graph=None)` (#159) runs an RML, R2RML or YARRRML mapping over files and adds its quads to the store in batches as they are made, returning how many it made. See [the Python package](python/README.md#rml-mappings).
- `tripletrail lift` runs a mapping in bounded memory (#159): its triples are streamed to the output, which drops duplicates through temporary files, instead of being held all at once, and CSV file sources are held as their rows' text rather than as JSON objects. A 1,000,000-row CSV mapping now takes 8 s and 357 MiB, where it took 34 s and 5.3 GB. Benchmark against Morph-KGC in [bench/rml](https://github.com/Matdata-eu/tripletrail-bench/tree/main/bench/rml).
- Facade-X `spreadsheet.composite-values=true` (#156), the last spreadsheet option it refused: each cell becomes a container typed by its kind (`xyz:STRING`, `xyz:NUMERIC`, `xyz:FORMULA`, …) with its value as `rdf:_1`, and from xlsx and xlsm files its hyperlink (`xyz:address`, `xyz:label`) and comment (`xyz:author`, `xyz:threadedComment`), as SPARQL Anything gives them. See [Facade-X](docs/facade-x.md).
- `tripletrail lift --as-sparql` (#159) writes an RML, R2RML or YARRRML mapping as the Facade-X CONSTRUCT query that gives the same triples (CSV and JSON sources, term maps, classes, datatypes, languages and joins), to standard output, `--output` or `--output-dir`; other features are refused by name. New function `tt:encodeForIri`, R2RML's IRI-safe encoding. See [R2RML and RML](docs/rml.md#mappings-as-sparql).
- Facade-X reads the CSV formats with a backslash escape, as SPARQL Anything does through Apache Commons CSV: `csv.format=MySQL`, `PostgreSQLText`, `Oracle` and `InformixUnload`, so MySQL `SELECT … INTO OUTFILE` and PostgreSQL `COPY … TO` text dumps lift as they are.
- `tripletrail direct-mapping` (#159): the W3C Direct Mapping of a PostgreSQL schema, with no mapping document. Rows are named by their primary keys (blank nodes without one), columns become properties with their natural literals, and foreign keys become links. `--mapping` writes the R2RML mapping that does this, to edit and run with `tripletrail lift`. In Rust: `DatabaseLoader::direct_tables` and `tripletrail_rml::direct::r2rml`. See [RML](docs/rml.md#direct-mapping).
- On `tripletrail serve`, a query may no longer raise a Facade-X source's size limits above their defaults (`yaml.max-alias-nodes`, `spreadsheet.max-cells`, `spreadsheet.max-bytes`): a caller could otherwise lift a YAML alias bomb from `content=`. `FxConfig::fixed_limits`; `lift` keeps letting the options raise them.
- `tripletrail serve --fx-connection NAME=URL` lets queries read PostgreSQL live through Facade-X (#216): any caller may run read-only `table=` and `sql=` queries on the named connections, limited by the connection's role, `--fx-timeout` (30 s, enforced by TripleTrail as well as PostgreSQL), `--fx-max-rows` (100,000) and `--fx-max-bytes` (100 MB). Rows stream in through `COPY … TO STDOUT`, so the caps hold while reading. The session is reset after each call (`DISCARD ALL`). Off by default; files and URLs are never read on a server. A connection that was closed is opened again and the call retried once.
- Facade-X database sources keep up to `--fx-sessions` (default 4) PostgreSQL sessions per connection, so calls no longer run one at a time (#683).
- A LIMIT on a Facade-X database source becomes SQL `LIMIT` (#216): inside the SERVICE, or on a query that is just the SERVICE, for patterns about one row. Rows a FILTER drops make it ask again for twice as many.
- `tripletrail serve --fx-cache-seconds N` reuses a Facade-X database result for the same connection and statement for N seconds (#216); off by default.
- `tripletrail serve --fx-graph IRI=SERVICE` names a virtual graph (#216): `GRAPH <IRI> { … }` in a query reads that Facade-X SERVICE, so clients query a database table without writing `SERVICE`. `Engine::with_fx_graphs`.
- `explain` lists the database queries Facade-X SERVICE calls made: connection, the SQL sent with its parameters, rows and time (#216). Explain now applies bind joins as the query does.
- Facade-X database sources joined to local values on a column are bind joins (#216): one query per 1,000 distinct values, with the values as a `WHERE`, instead of reading the whole table.
- Facade-X database sources pass GeoSPARQL `sfIntersects`, `sfWithin` and the other simple-feature FILTERs on a PostGIS `geometry` column to PostgreSQL as a bounding-box overlap (`&&`) for rows in the constant's CRS, which a GiST index serves when the column is declared with its SRID (#216). PostGIS SRID 4258 geometries are written latitude first, as TripleTrail reads EPSG:4258.
- Facade-X database sources pass a SERVICE pattern's FILTERs to PostgreSQL as a `WHERE` when the pattern is about one row and PostgreSQL compares as SPARQL does: number comparisons, and equality of text and booleans (#216).
- Facade-X database sources: a `sql=` query that ends with a line comment works when only some columns are read, and `geo.x`/`geo.y` from `double precision` columns write plain numbers (`POINT(10.75 59.91)`). PostgreSQL `infinity` dates and timestamps, and dates before the common era (`0044-03-15 BC`), are strings in Facade-X and RML, since XSD has no such value.
- Facade-X sources may be PostgreSQL tables and queries (`table=`, `sql=`, #216), read from `tripletrail lift --database` or a named `--connection` (`database=<name>`), never from a database the query names. Rows are containers with a key per column and natural literals; the query runs read-only, as one statement, through a cursor, and at most `database.max-rows` rows (1,000,000) are read. Only the columns the pattern can match are selected.
- PostGIS `geometry` and `geography` columns are `geo:wktLiteral`s with their SRID's CRS, in Facade-X and RML database sources alike (#159).
- Facade-X reads HTML (`.html`, `.htm`, `text/html`, #156) as SPARQL Anything does. Elements are `xhtml:<tag>` containers with their attributes, their children as slots, and Jsoup-style `whatwg:innerHTML` and `whatwg:innerText`. `html.selector` takes a CSS subset. The page is parsed by html5ever (MIT/Apache-2.0), a tag may have at most 10,000 attributes, elements nest at most 512 deep, and innerHTML and innerText hold at most 256 MiB in all.
- `tripletrail pipeline run` takes `--allow-url`, `--url-timeout` and `--url-max-bytes`, so its lift steps may read URLs as `tripletrail lift` does. Workspace pipelines on a server still read none.
- RML spreadsheet sources skip rows of only empty and error cells, so such a row is never the header, and give a time without a date as `xsd:time` text (`13:05:00`).
- RML sources may be spreadsheets (`.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods`, #159), read with the CSV reference formulation as RMLMapper and Morph-KGC do: `rml:iterator` names the sheet (by default the first), and its first non-empty row names the columns.
- An RML logical target that is a URL is refused; it was written as a relative path such as `./http:/host/out.nt`.
- RML sources may be `http(s)://` URLs, read under `tripletrail lift --allow-url` as Facade-X locations are.
- Facade-X reads `location=https://…` (#156), off unless URL prefixes are allowed (`tripletrail lift --allow-url`, with `--url-timeout` and `--url-max-bytes`); redirects are followed only within the allowlist. SPARQL Anything's `http.method`, `http.payload`, `http.header.*`, `http.query.*`, `http.auth.*` and `http.redirect` options are read, and a URL without an extension is read by its `Content-Type`. The allowlist is the one of `SERVICE <https://…>` (#192), now in `tripletrail_fx::remote`.
- Facade-X `.xls` files are scanned before calamine reads them (#454): a 26 KB file whose DIMENSIONS record names billions of rows, or whose directory sector chain loops, aborted the process; these, sheets whose cells span a box over `spreadsheet.max-cells`, and cells naming more than `spreadsheet.max-bytes` of shared strings (calamine copies the string into each), are now refused.
- An RML logical target may not be an input of the run: a query or mapping file of the run, a file any of its mappings reads, or a file named like a query, mapping or pipeline file. Since pipeline lift steps overwrite their targets, a mistyped `rml:path` could otherwise replace a source.
- Facade-X ods files whose cell text, with repeated cells and runs of spaces (`<text:s text:c="N"/>`) written out, comes to more than `spreadsheet.max-bytes` are refused before calamine reads them: files of under 2 KB asked for 2 GB to 900 GB and aborted the process (#454).
- Facade-X spreadsheets have memory limits (#454): xlsx and xlsb sheets are read cell by cell instead of as calamine's ranges, which hold a sheet's whole bounding box, so a 1.5 KB xlsx with cells in A1 and XFD1048576 no longer asks for 17 billion cells and aborts the process. A workbook gives at most `spreadsheet.max-cells` cells (1 million by default, about 400 MB; empty cells between a row's cells and empty rows included, counted before any is made), and an xlsx, xlsm or ods file may unpack to at most `spreadsheet.max-bytes` (1 GiB by default). An ods file is scanned first, so that repeated rows and columns calamine would write out (750 bytes asked for 3.3 GB) count against the limit. Legacy `.xls` files are still read whole by calamine.
- `tripletrail lift --overwrite-targets` replaces RML logical target files that exist, for reruns without `--output-dir`; a pipeline's `lift` step always does, so rerunning a pipeline whose mappings have logical targets works again.
- RML fixes from review (#159): without `--output-dir`, `tripletrail lift` refuses a logical target file that exists and that the run did not write, instead of overwriting a file next to the sources; target files are written only after the mapping's default output succeeds; a gather map joining a parent whose subjects are gathered collections no longer copies the parent's collections into its own output. New user guide `docs/rml.md` for sources, logical targets, functions, collections and limits; named collections are gathered per triples map. Facade-X YAML refuses an alias whose copy would nest sequences and mappings more than 512 deep.
- Facade-X `slice=true` streams its answers (#156): slices are read and evaluated on a thread of their own and handed over one slice at a time through a short queue, so the answers of a large file are not all held either. A lift of a 1M-row, 90 MB CSV that keeps every row took 946 MB instead of 1,384 MB, with the same output.
- Facade-X reads Shapefiles, KML and GPX (#156, TripleTrail's own formats): one feature per record, placemark, waypoint, route or track, with its attributes as keys and `geo:hasGeometry` to a geometry with `geo:asWKT`, so a file joins GeoSPARQL data in one query. Shapefile attributes keep their dBase types; `geo.crs` sets the CRS. New dependency `shapefile` (MIT, with `dbase`, MIT). KML and GPX elements may nest at most 512 deep. Coordinates that are not finite numbers are an error; empty segments, rings and parts are dropped, a one-point line is that point (beside other lines, in a GEOMETRYCOLLECTION with them), and a feature with nothing left has no geometry. And a Shapefile's `.shx` or `.dbf` that links outside the allowed directories is denied.
- Facade-X `slice=true` for CSV (#156): the SERVICE pattern runs on `slice.rows` rows at a time (10,000 by default), so the file's triples are never all in memory. On a 1M-row, 90 MB CSV a selective lift took 154 MB instead of 2.2 GB (7.8 s instead of 11.3 s); a lift that keeps every row still holds its answers. SPARQL Anything runs one row at a time (`slice.rows=1`), which answers differently only for patterns that join rows.
- Facade-X reads Markdown (#156): `.md` files become the CommonMark tree SPARQL Anything gives (headings, paragraphs, lists, emphasis, links, images, code, HTML, tables, YAML front matter, link reference definitions), and SPARQL Anything's Markdown test files give the same graphs (28 of 28). New dependency `pulldown-cmark` (MIT). Blocks and inlines may nest at most 256 deep, since each node's IRI names its ancestors.
- Facade-X refuses XML elements and YAML sequences or mappings nested more than 512 deep, as JSON already did. A container's IRI names all its ancestors, so the graph grew with the square of the nesting: 140 KB of nested XML elements took 4.6 GB and 27 s, and deeply nested YAML block sequences overflowed the stack and aborted the process.
- Facade-X reads archives and folders (#156): a `.zip`, `.tar`, `.tar.gz` or `.tgz` file, or a directory, gives the list of names it holds (`archive.matches` filters them), and `from-archive` reads a file from inside an archive, as in SPARQL Anything. New direct dependency `regex` (MIT or Apache-2.0; already in the lock). `from-archive` decompresses at most 4 GiB of one entry, and a listing gives at most a million names. A folder listing names symbolic links as themselves and never the files they point to, a `.tar.gz` listing decompresses at most 16 GiB, and a missing location outside the allowed directories is denied like an existing one.
- RML collections and containers (RML-CC, #159): gather maps make `rdf:List`, `rdf:Bag`, `rdf:Seq` and `rdf:Alt` from term maps, referencing object maps and nested gather maps, with the append and Cartesian product strategies, empty ones on request, and named ones gathered across records per graph. A gather list that never ends is a mapping error, and a Cartesian product of more than 100,000 collections for one record a data error. The KG-Construct RML-CC cases pass (35 of 35).
- RML logical targets (RML-IO, #159): quads of term maps with `rml:logicalTarget` go to that target's file instead of the default output, in N-Quads, N-Triples, Turtle, TriG, N3, RDF/XML, JSON-LD or RDF/JSON, UTF-8 or UTF-16, and plain, gzip, zip, tar.gz or tar.xz. `tripletrail lift` writes them under `--output-dir` (else the base directory) and refuses paths that leave it. RML-IO 70 of 73 (RMLTTC0002q expects `33` as `"3.3E1"`; TripleTrail keeps lexical forms).
- RML mappings read XML sources (#159), with an XPath iterator and XPath references, and follow RML-IO for file sources: `rml:compression` (gzip, zip, tar.gz, tar.xz), `rml:encoding` UTF-16, `rml:null`, and in the RML-IO vocabulary an empty CSV cell is an empty string unless `rml:null` says otherwise. A reference to a CSV column the header lacks is an error. The KG-Construct RML-IO source cases pass (all but SPARQL endpoints and an unconfigured database). New dependencies `tar` (MIT or Apache-2.0) and `lzma-rs` (MIT).
- RML mappings call functions (RML-FNML, #159): `rml:functionExecution` and legacy `fnml:functionValue` in any term map, nested calls, and `rml:condition`. Built in: common GREL string functions, IDLab's comparison and null functions, and TripleTrail geometry functions `ttfx:point` and `ttfx:wkt` that make `geo:wktLiteral`s from coordinate columns. A triples map without a logical source runs once. A term map made of itself (through a function input, condition, datatype or language map), or nested more than 64 deep, is a mapping error, and so is a mapping that reads more than 100,000 term maps, counting each use of a shared one. The KG-Construct RML-FNML cases pass (22 of 22).
- `tripletrail lift` writes each query's output in bounded memory (#389). Past 64 MB, the output goes to a temporary file. Past 14.7 million distinct triples, the duplicate filter keeps sorted runs of hashes on disk instead of growing its set. The output is unchanged: each triple once, in the order the query made them. A 1.65M-triple lift takes the same time and gives the same file.
- Facade-X geometry, TripleTrail's own options (#156 part 3): `geo=true` gives GeoJSON geometries `geo:asWKT` (coordinates as written) and features `geo:hasGeometry`; `geo.wkt` or `geo.x`/`geo.y`/`geo.z` turn CSV columns into WKT points; `geo.crs=EPSG:<code>` puts the CRS in the literal. Without them the graph is SPARQL Anything's.
- Facade-X reads YAML and spreadsheets (#156): `.yaml`/`.yml` like JSON, with YAML 1.2 typing, `yaml.allow-duplicate-keys` and a limit on the nodes aliases make (`yaml.max-alias-nodes`); `.xlsx`, `.xlsm`, `.xlsb`, `.xls` and `.ods` as one graph per sheet, with `spreadsheet.headers`, `spreadsheet.headers-row`, `spreadsheet.evaluate-formulas` and `spreadsheet.ignore-columns-with-no-header`. SPARQL Anything's spreadsheet and YAML test files give the same graphs. New dependency `calamine` (MIT).

### Query engine

- Joins written as filters (#185): `FILTER(?a = ?b)` between two parts of a pattern that share no variable is answered as a join on that variable, when the pattern shows that `?a` or `?b` is never a literal (a subject or predicate of one of its triple patterns, or the object of a predicate whose objects are all IRIs or blank nodes, from the counts kept per predicate), or with `sameTerm(?a, ?b)`. Before, the parts were joined as a cross product and every pair was filtered. On the railway knowledge graph, the ETL update that links line sections to their parent line on the same net element went from 6.8 s to 0.13 s, with the 55 post-process `WHERE` clauses giving the same answers. Literals of equal value that are different terms (`1` and `1.0`) still match, and an update does not rely on the counts for predicates its own operations write.
- Embedding vectors (#236): literals of the datatype `tt:vector` (a JSON array of numbers, `"[0.1, 0.2]"^^tt:vector`) and the functions `tt:cosine`, `tt:dot` and `tt:l2` over two of them, so a query ranks resources by similarity: `ORDER BY DESC(tt:cosine(?v, $q)) LIMIT 10`.
- `?s tt:nearest (property query k ?score ?vector)` (#236): the `k` resources whose vector of the property is nearest the query vector by cosine, exact, from a copy of the property's vectors kept in memory and brought up to date after writes (100,000 vectors of 768 numbers: 90 ms a search). The query vector can be a variable bound by the rest of the query, so a query finds what is like a given resource. A caller limited to some graphs or rows finds only the vectors they may read. The copies count in the dataset's memory as the part `vectorIndexes`. See [vector search](docs/vector-search.md).
- `tt:nearest` follows a graph past 20,000 vectors of one length (#236): an HNSW index of TripleTrail's own, built on a thread of its own on the first search, using half the cores. Until it is ready searches stay exact; then they are approximate and fast: among a million vectors of 768 numbers, 8 ms a search instead of 290 ms (exact comparing is also three times faster than before). Vectors written afterwards are compared one by one until the graph is extended. `serve --vector-graph-min N` (`TRIPLETRAIL_VECTOR_GRAPH_MIN`) moves the threshold, and `0` keeps every search exact; or rank with `tt:cosine`. See [vector search](docs/vector-search.md#exact-then-approximate).
- A constant subject of `tt:nearest` (`ex:BRG tt:nearest (… k)`) matches only when it is among the best `k` of all the vectors (#236). Before, it matched whenever it had a vector.
- `tt:nearest`'s graph is walked with the vectors in 8 bits, compared in whole numbers, and what it finds ranked again with the full vectors (#236): among a million vectors of 768 numbers, recall@20 went from 0.84 to 0.95 at 9 ms a search, and from 0.975 to 0.997 at 3.4 ms among 100,000. For a dataset on disk the graph is saved in `<dataset>.networks/vectors/` and read again after a restart instead of being built again (up to 40 minutes on two cores for a million); vectors written since are compared one by one.
- A numeric `FILTER` on a variable that a rewrite's table binds (`tt:search`'s score, say: `?s tt:search ("zuid" ?score) FILTER(?score > 0)`) kept no rows: the range pass (#71) looked for the table's column among the store's triples. It now leaves those columns alone.
- Blazegraph query hints (#238): `hint:` triples (`<http://www.bigdata.com/queryHints#>`), as Wikidata queries write them, are taken out of a query or update before it runs. Before, they were matched as data, so such a query answered nothing. `hint:optimizer "None"` keeps the written join order, as `#pragma tt.optimizer off` does, and `/explain` lists it; the other hints are ignored. Virtuoso's `DEFINE` clauses before the prologue are taken out too: `DEFINE sql:select-option "order"` keeps the written order, and an `input:` one, which would change the answers, is refused with 400.
- `BNODE(str)` gives the same blank node for the same string within one solution and a new one in each other solution, as the SPARQL spec and Jena do (#224). Before, it gave one blank node per string for the whole query. The conformance runner also keeps the named graphs of a TriG update result. SPARQL 1.1 Query and SPARQL 1.2 now pass every test (W3C bnode01 and update-1).
- The query memory is one total per query (#874): the evaluator's hash joins, sorts, `DISTINCT`, groups, aggregate values and path closures count together against the limit, each until it lets its rows go, where before each had the whole limit to itself, so a query with several large operators could hold several times the limit. A `DISTINCT` under an `ORDER BY` over 1,000 rows (about 136 KB each) now fails at 200 KB. Queries running at once on one engine keep a total each. Without a limit nothing changes.
- A count of a property path answered from the id tables (`COUNT(*) { ?a :p+ ?b }`, also after `:q/` or a join on one triple) keeps to the query memory (#874): when the path's edges would pass the limit, about 48 bytes an edge, the count goes to the evaluator, whose closures count against it (503 past it). Without a limit nothing changes.
- The values an aggregate keeps count against the query memory (#874): the text `GROUP_CONCAT` builds and the values `COUNT(DISTINCT …)`, `SUM(DISTINCT …)` and the other `DISTINCT` aggregates have seen, with a 503 past the limit, where before only the groups counted. One `GROUP_CONCAT` of 5,000 values fails at 32 KiB. A `GROUP BY` with `GROUP_CONCAT` and `COUNT(DISTINCT)` over 300,000 rows takes 1.31 s against 1.27 s on main (debug build); answers unchanged.
- A `GROUP BY` answered from the id tables (such as `COUNT(*)` per subject) keeps to the query memory (#874): when its groups would pass the limit, the query goes to the evaluator, whose metered `GROUP BY` answers 503, where before the groups were held whatever the limit. The groups stop being gathered once they pass the limit, and `--query-memory 1GB` (the id joins' default) counts as a limit too. `tripletrail::set_query_memory(0)` now restores the default 1 GiB for id joins instead of evaluating every id join row by row.
- Property paths (`+`, `*`) keep to the query memory and the timeout (#874): the nodes a closure reaches count against the limit (503 past it), and the walk checks the timeout every 1,024 nodes, where only its quad reads noticed it before. No change in speed (1.1 million pairs: 6.0–6.3 s against 6.2–7.2 s on main, debug build).
- `ORDER BY … LIMIT k` (with or without `OFFSET`) keeps only the first rows as it reads, instead of sorting all of them (#874): an ORDER BY over a computed key with `LIMIT 10` over 300,000 rows took 2.0 s instead of 5.6 s (debug build), with the same rows, and it fits a small query memory. Rows that sort equal come in the order the query produced them.
- Query memory per dataset and per query (#189): a dataset's `queryMemory` limit bounds the joins of its queries as `--query-memory` does (an id join past it is evaluated row by row; a hash join, the rows `ORDER BY` sorts, the rows `DISTINCT` has seen or the groups of a `GROUP BY` in the evaluator past it fail the query; a `GROUP BY` answered from the id tables, such as a plain `COUNT(*)` per key, is not counted yet, #874), and a SPARQL request may ask for less with `query-memory=16MB`. In Rust, `Engine::with_query_memory(bytes)` limits the queries of one engine handle. A query past its limit answers 503, as with `--query-memory`.
- Prepared queries (#186): `Engine::prepare_query` parses a query once and `Engine::query_prepared` runs it with new values bound to its variables (`QueryOptions::substitutions`); in Python, `Engine.prepare(q)` gives a `PreparedQuery` that `Engine.query(prepared, substitutions=…)` runs. Caller values reach the query as bindings, never as text.
- Query hints (#238): `#pragma tt.optimizer off` (or `tt.join-order fixed`), `tt.spatial-rewrite off`, `tt.range-rewrite off`, `tt.id-rewrites off`, `tt.result-cache off` and `tt.timeout 30s` comment lines change how one query or update runs, without changing its answers. `/explain` lists them under `hints`, and the request and slow query logs write them. An unknown `tt.` hint is a 400. A timeout hint never goes past the server's or the dataset's timeout.
- On Oxigraph's store (`--store oxigraph`), the union default graph and `FROM` with several graphs give each triple once, as on the TripleTrail store and in Fuseki (#778). A triple stored in several named graphs was matched once per graph, so counts, joins and property paths over the union were too high. Each triple is kept from one graph, checked with a lookup, so the scan holds no set of the triples it has seen and its memory stays constant (#799).
- Checkpoints save the bounding box of each geometry whose binary record is longer than 64 bytes next to the records (geometries file format `OXGSGEO3`), so spatial joins on ids and the spatial index read boxes instead of whole records (#754). OSM Europe's 33 million landuse polygons have about 30 GB of records but about 1.2 GB of boxes; the file grows by about 4% (OSM Norway: 254 → 265 MB). Older pieces are still read, taking boxes from their records until they are written again. While a checkpoint writes the file, the boxes wait in a file beside it, not on the heap (up to about 7 GB for OSM Europe's 1B triples).
- `COUNT` of `MINUS`, `EXISTS`, `NOT EXISTS` and `OPTIONAL` with one triple on the right and many keys on the left reads the right side's counts per key from one sorted scan walked forward, instead of reading all its matches (#165). RINF `*-2-large-large-with-large-result` (labels against `rdf:type`): 13 → 5.5–6 ms (QLever 3.9–13.4 ms); answers unchanged.
- `COUNT` of `MINUS`, `EXISTS`, `NOT EXISTS` and `OPTIONAL` whose right side is one triple with far fewer matches than the left side's one triple reads the right side's keys first and looks up the left side's counts of those keys only, instead of reading every left match (#165). RINF, answers unchanged: `exists-join-large-small` 10.6 → 1.2 ms, `minus-join-large-small` 10.9 → 1.4 ms, `optional-join-large-small` 10.9 → 1.7 ms (QLever 5.6, 11.1, 11.2 ms); `minus-join-large-large` 13.8 → 7.8 ms, `exists-join-large-large` 12.8 → 8.1 ms, `optional-join-large-large` 11.9 → 8.8 ms.
- With `--union-default-graph`, a store without named graphs answers queries as on its default graph, which is then the same graph, with the id-level counts, joins and ranges, instead of evaluating every query on the union in the generic evaluator (#808). RINF (no named graphs), mean of 101 queries: 77 → 8.4 ms, the same as without the option; answers unchanged.
- With `--union-default-graph`, a store with named graphs also answers queries on the union with the id-level counts, joins and ranges (#808). They read every graph and skip the copies of a triple in later graphs. The copies are found by one scan of the store (about 0.1 s for 1.7 million quads), made by the first query whose triple patterns match at least an eighth of the quads, and then kept up to date by each write from the subjects it changed, so a write costs a scan of those subjects only. Lookups and DESCRIBE never wait for them. Past 4 million copies, queries go to the generic evaluator as before. They count in the dataset's memory as the new part `unionCopies` (`/$/stats`, `/$/metrics`, `maxMemory`). RINF with 100,000 of its triples copied into a named graph, mean of 101 queries: 83 → 17 ms; 3 million quads in three graphs, a join count after a one-triple write: 0.33 → 0.017 s, a lookup after a write unchanged at 0.5 ms; answers unchanged.
- `COUNT` of `MINUS`, `EXISTS`, `NOT EXISTS` and `OPTIONAL` whose right side is a star of triples on the key (`?s a ?t . ?s :validity ?v`, no other variable shared) counts each triple for the left side's keys only and multiplies the counts, instead of joining the right side's rows (#165). RINF, mean of three runs, answers unchanged: `minus-join-3-star-2` 8.8 → 6.5 ms, `exists-join-3-star-2` 8.3 → 7.1 ms (QLever 5.4 ms).
- `COUNT` of `MINUS`, `EXISTS`, `NOT EXISTS` and `OPTIONAL` whose right side is a chain of two triples (`?b :on ?c . ?c a ?d`, the key in the first only) counts the second triple once per value of the shared variable and sums those counts over the first triple's matches, instead of building the joined rows and sorting them by key; only when the first triple has about as many matches as the left side has keys (#165). RINF, mean of three runs, answers unchanged: `minus-join-3-chain-2` 13.9 → 9.9 ms, `exists-join-3-chain-2` 11.7 → 8.8 ms, `optional-join-3-chain-2` 12.6 → 8.8 ms (QLever 5.4, 11.3, 11.6 ms).
- `COUNT` of a join, `MINUS`, `EXISTS`, `NOT EXISTS` or `OPTIONAL` with a `UNION` of single triples on one side and far fewer matches on the other looks up each `UNION` side's counts of the other side's keys only, instead of reading every match of every side (#165). RINF, mean of three runs, answers unchanged: `union-constraint-large-join` 17.0 → 8.2 ms, `union-constraint-from-star` 15.8 → 8.8 ms (QLever 11.3 and 19.0 ms).
- `COUNT(*)` of a star whose other triples have many quads per remaining centre value walks one sorted scan of each forward, from value to value, instead of reading all their quads (#165): RINF `join-2-large-large` 14.4 → 8.9 ms (QLever 7.0 ms); answers unchanged.
- `SUM(STRLEN(...))` of `STRBEFORE`, `STRAFTER`, `UCASE` or `LCASE` of a string variable adds up on ids too (#165): RINF `strbefore` 18.2 → 6.6 ms, `strafter` 18.1 → 5.9 ms (QLever 6.5 and 10.5 ms).
- `COUNT` over a transitive path (`?s rdf:rest+ ?o`, `?s era:hasSequence/rdf:rest+ ?o`, also written as a triple and a path) reads the path's edges once and counts each start's reachable nodes by a search on ids, instead of evaluating the path's rows (#165); a path from one fixed subject stays with the evaluator. RINF: `transitive-path-plus` 34 → 8.3 ms, `transitive-path-large-join-and-plus` 51 → 6.7 ms, `transitive-path-small-join-and-plus` 46 → 6.8 ms (QLever 30–45 ms); answers unchanged.
- Grouped counts on RINF (#165), answers unchanged: a star grouped by a variable of its smallest triple (`?s era:inCountry ?c ; a ?t GROUP BY ?c`) reads that triple once and walks one sorted scan of each other triple forward, instead of seeking every subject twice: `group-by-count-object-wrong-sort-order` 22 → 4.6 ms (QLever 4.6 ms). Groups of one key are kept in flat lists, not two allocations a group: `group-by-count-object-low-multiplicity` (70,000 groups) 12.4 → 3.5 ms (QLever 4.6 ms).
- Filters between variables and on text, measured on the RINF Sparqloscope queries (#165); answers unchanged:
  - `FILTER(?a = ?b)` (and `sameTerm`) joins on ids, also pushed into each branch of a `UNION`, and `?x p ?x` is read by a leapfrog over two indexes: `union-constraint-filter-restrictive` 18.9 → 1.3 ms (maplib 2.6 ms).
  - `FILTER(?a != ?b)` counts as all rows less the equal ones, and `COUNT(?v)` of a variable bound in every row counts like `COUNT(*)`, without building the rows: `filter-many-results` 20 → 0.7 ms (QLever 7.3 ms).
  - `CONTAINS`, `STRENDS`, `STRSTARTS` and `REGEX` on stored strings read each value from its dictionary key instead of decoding the term: `regex-3-contains` 12 → 4.4 ms (QLever 7.5 ms).
  - `SUM(STRLEN(?o))` and `SUM(xsd:integer(STRSTARTS(?o, "a")))` (any of those text tests) add up on ids, from the dictionary keys: `strlen` 15 → 5.6 ms, `strstarts` 17.6 → 5.0 ms, `strends` 17.2 → 4.8 ms (QLever 4.4–4.5 ms).
- Spatial joins on term ids parse only the geometries that pair (#754): the sides' geometries enter the sweep as bounding boxes read from the saved records, and are parsed when a box pairs. Before, every geometry of both sides was parsed first, which at OSM Europe scale (33 million landuse polygons) took more memory and time than the timeout. These joins no longer wait for the spatial index either. OSM Norway track × landuse: 320 → 190 ms warm, 750 → 230 ms cold, 330 MB less memory; answers unchanged.
- More projected CRSs in transforms (#740): `geof:transform`, `st:ST_Transform`, `spatialf:transformSRS` and `st:srs` now also know the projected CRSs the `crs-definitions` crate (CC0-1.0) has outside the national table (about 4,500 codes), through `proj4rs`, with the datum shift each PROJ.4 definition gives; NAD27 uses its mean shift (about 10 m). Other longitude/latitude CRSs, CRSs with south or west axes, geocentric CRSs and grid-based ones still return nothing, in transforms and in `st:srs` alike. Before, any code outside the built-in list returned nothing.
- National CRSs (#740): `geof:transform`, `st:ST_Transform`, `spatialf:transformSRS` and the SRS catalogue (`st:srs`, `postgis_srs_search`) now know 65 national and regional CRSs, through `proj4rs` (MIT/Apache-2.0, pure Rust), with their datum shifts: Belgian Lambert 72 and 2008 (EPSG:31370, 3812), Lambert-93, RD New, Gauss-Krüger, LV95, British National Grid and more (list in [spatial](docs/spatial.md#jena-spatialf)). They agree with PROJ to within 1 cm. Before, these returned nothing.

- Grouped counts over a spatial join (`GROUP BY ?region` with `COUNT(?x)`) read the join's result table whole instead of looking each row up: bench v2 large `join_op_region` 86 → 36 ms (PostGIS 50 ms); answers unchanged.

- Spatial joins read their result rows whole: a pattern that reads only the join's result table gives its rows in one pass, and `COUNT` over a spatial join counts them without building rows, instead of one lookup with an allocation per row; the join groups each side's rows by geometry in flat arrays instead of hash maps of vectors. bench v2 large (4 cores): `join_signal_ne_20m` 1092 → 470 ms, `join_op_region` 102 → 86 ms; answers unchanged.

- Paths over any predicates (#234): bounded property paths `p{n}`, `p{n,m}`, `p{n,}` and `p{,m}`, as in Jena, and `SERVICE <http://w3id.org/tripletrail/path>`, which returns paths as rows (`path:source`, `path:target`, `path:predicate` or an edge sub-select, `path:direction`, `path:graph`, `path:minLength`/`path:maxLength`, `path:mode` shortest, simple or all, `path:maxPaths`), with each path's number, start, end and length and each edge's step, from, label and to. Hop counts are the shortest mode's ends and lengths. See [routing](docs/routing.md#paths-over-any-predicates). The sub-selects of the `path:`, `win:` and `st:` SERVICEs now stop at the query's timeout; before, a slow one ran to its end.

- Window functions (#237): `SERVICE <http://w3id.org/tripletrail/window>` over a sub-select's rows, with `win:partitionBy`, `win:orderBy`/`win:orderByDesc` and `win:rows` frames: `win:rowNumber`, `win:rank`, `win:denseRank`, `win:percentRank`, `win:cumeDist`, `win:ntile`, `win:lag`, `win:lead`, `win:firstValue`, `win:lastValue`, and running or sliding `win:sum`, `win:avg`, `win:min`, `win:max` and `win:count`. Results match PostgreSQL's; sliding sums and averages of floats and doubles add only the frame's values. See [the function matrix](docs/function-matrix.md).

- Statistical aggregates (#190): `tt:median`, `tt:percentile(?x, p)`, `tt:variance`, `tt:varPop`, `tt:stddev`, `tt:stddevPop`, `tt:mode`, `tt:first`, `tt:last` and `tt:topK(?x, k)`, with Jena's `agg:` names (`agg:median`, `agg:mode`, `agg:stdev`, `agg:var_pop`, …). Exact on integers and decimals (a double when the exact variance overflows, as for 1.7e15, 1.8e15, 1.9e15); see [the function matrix](docs/function-matrix.md). A custom aggregate with `DISTINCT` now parses.

- Spatial joins of polygons (#703): a pair whose boundaries don't meet gets its DE-9IM matrix from the positions of its rings' vertices, without `relate`; a large polygon (256 coordinates or more) keeps its topology graph for the next pairs on the same thread; and sides in a named graph (`GRAPH <g> { ... }`) are joined on term ids like default-graph sides, so the rows no longer carry copies of the geometry literals. Geographica on GAG and CLC: `Within_CLC_GAG` 19.6 → 1.2 s, `Overlaps_GAG_CLC` 62 → 11 s with 1.5 instead of 10 GB of memory (4 cores), same rows; its 17,005 rows are those GEOS gives.
- `FILTER(STR(?x) = "text")` and `IN` lists (`STR(?x) IN ("true")`, `?x IN (1, 2)`) run on term ids (#657): an `xsd:string` or IRI matches by id, another literal by its lexical form, decoded once per id. The Map's filtered facet counts on 400,000 features take 40 instead of 137 ms, `STR(?x) IN (...)` over 400,000 strings 20 instead of 266 ms.
- Areas computed ahead on every core (#703): when a projection or `BIND` asks for `geof:metricArea`, `geof:area`, `geof:metricSize` or `geof:size` of a variable bound by a single triple pattern (default graph or `GRAPH <g>`), and not under a `LIMIT` without an `ORDER BY`, the areas of its geometries (1,024 or more) are computed in parallel before the query runs, and a geometry the store keeps parsed keeps its area. Geographica `Area_CLC` (44,834 polygons): 4.2 → 1.3 s on 4 cores, 0.17 s when run again, same answers.
- Functions that return a geometry write its WKT faster: the coordinates are formatted with `zmij` (MIT, already a dependency of `serde_json`) instead of `Display`, with the same text byte for byte (shortest digits, ties rounded up as `Display` does). On 44,834 CORINE polygons: `geof:boundary` 3.1 → 2.0 s, `geof:convexHull` 0.81 → 0.62 s, `geof:asGeoJSON` 2.9 → 1.9 s, `geof:buffer` 21.3 → 19.4 s, same results.
- Spatial joins on the sweep line switch to bands of `y` when many boxes are open at once: a short box then tests only the open boxes of the bands it meets, not every open box (on a rail grid a whole north-south line's elements are open together). Tall boxes stay in a plain list and the sweep stays plain while few boxes are open, so lines and points cost what they did. Bench v2 large `join_signal_ne_20m` (313k signals × 344k elements within 20 m): 1.44 → 1.09 s, the sweep from 36% of the CPU to 2%. Same answers; Geographica joins unchanged.
- `FILTER(LANG(?o) = "en")` reads the tag from the dictionary key with one lock of the dictionary per chunk of rows, instead of locking it and decoding the literal for each row (RINF `filter-language-en`: 9.5 to 3.1 ms, QLever 6.5 ms) (#185, #170).
- Cyclic basic graph patterns no longer join a key of few values first: the join order counts the rows each step makes, so `?s ex:p ?o . ?s a ?c . ?o a ?c` joins `ex:p` before pairing everything of a class (0.8 s to 16 ms on 190k triples). The right side of an `OPTIONAL`, `MINUS` or join is looked up per value of the left's rows when it would be large on its own (`?s ex:p ?o OPTIONAL { ?s a ?c . ?o a ?c }`: 843 to 24 ms) (#185).
- `COUNT(*)` over `OPTIONAL`, `MINUS`, `FILTER (NOT) EXISTS` and joins whose sides share one variable is counted per value of that variable, from each side's counts, without building the rows (#185, #165); `UNION` adds its sides' counts. A side that is one triple pattern is counted from its index runs, or looked up for each value when the other side has few; other sides from their rows on ids. On RINF (Norway, 1.6M triples), Sparqloscope's `optional-join-3-chain-1` takes 7.5 instead of 39 ms, `optional-join-2-large-large-with-large-result` 13.5 instead of 34 ms, `union-no-constraint` 1.1 instead of 16 ms, and the geometric mean of the 102 queries 4.4 instead of 5.2 ms (warm, same answers).
- Chains of `BIND`s in an update's `WHERE` with at least three costly calls (`REPLACE`, `REGEX` or extension functions), at least one of them an extension function such as `spatialf:transformSRS` (casts don't count), are computed on every core (#292): the rows under the chain are evaluated first, then the chain over chunks of them on the query pool, each by the usual evaluator, and the update reads the computed rows directly. Only chains whose every row is needed are taken (not under a `LIMIT`, in an `OPTIONAL`, a join or `EXISTS`), not with `EXISTS`, `NOW()` or `BNODE()` in the chain, and only while the rows under the chain hold at most a 256th of the join memory in values (4M by default, 2M at least; the rail KG GPS update reads about 340,000 rows of 6); queries are left as they were, as they stream their rows. On 315,000 rail-KG-shaped points, the GPS locations update takes 15.9 instead of 20 s and writes the same quads, with a peak of 2.0 instead of 1.4 GB. Chains of only `REPLACE`s and casts are left to the evaluator: three `REPLACE`s and a `CONCAT` over 420,000 rows took 9.7 s in chunks against 7.0 s.
- `GET /$/metrics` has `tripletrail_update_bind_chains_total` by outcome: chains of an update `WHERE` computed in parallel (#292), and those left to the evaluator because the rows under them held too many values or a blank node.
- Full-text search (#188): `?s tt:search ("query" ?score ?literal limit)` finds the resources whose labels, comments or titles contain the query's words. Results are ranked with BM25, and the pattern joins the rest of the query like any other. The index sits on term ids, over the literals of `rdfs:label`, `rdfs:comment`, `skos:prefLabel`, `skos:altLabel` and the Dublin Core title and description properties. It is built on the first search, which takes 0.8 s for the 560,000 labels of the rail KG, and a search then takes milliseconds. After a write, the first search patches in the labels added and removed instead of building the index again: about 40 ms on the rail KG, whatever the size of the write up to a quarter of the index.
- Jena's `text:query` (#188) on the full-text index: `(?s ?score ?literal) text:query (rdfs:label "query" 10)`, with the property and limit optional. Lucene syntax other than plain words, `OR` and a trailing `*` (`AND`, `NOT`, `+word`, `-word`, phrases, fields, fuzzy and wildcard queries) is refused rather than read differently.
- Language-tagged strings get string ranks too (#171, #165): `MIN`/`MAX`, `ORDER BY ... LIMIT` and prefix filters (`STRSTARTS`, `REGEX "^..."`) over language-tagged labels run on ids, ordered by value and then language tag, as the evaluator orders them. On RINF 0076's `rdfs:label`s (66,000, all language-tagged), `MIN` takes 2 instead of 30 ms, `REGEX(?o, "^C")` 1.8 instead of 9.5 ms and `ORDER BY ?label LIMIT 10` 3 instead of 330 ms. Strings with a base direction keep the evaluator's path.
- A query no longer registers its custom functions again (#186): the engine registers the geo, Jena, XPath, `tt:` and Facade-X functions once and each query shares them, which took 0.3 ms per query, most of a small query's time. Over HTTP, `ASK {}` takes 0.28 instead of 0.85 ms and an OGC-style bbox page 0.85 instead of 1.33 ms. Long geo functions still stop with their query's timeout. The routing and `st:` SERVICEs share one evaluator too.
- The server no longer starts two threads per query (#186): queries run on reused threads with the same 256 MB stack, and one timer thread cancels every query at its timeout. Starting a thread took about a fifth of the server's time on small queries. Over HTTP, `ASK {}` takes 0.21 instead of 0.39 ms, a point lookup 0.26 instead of 0.54 ms, and with 8 clients an OGC-style bbox query answers 8,600 instead of 3,300 times a second. A query thread waits 30 s for the next query before it ends (at most 64 wait), so the stack a deep query used is given back then instead of at once.
- Query results are serialized on the thread that sends them, as the client reads them (#186), instead of on another thread that wrote them into a pipe. A result that fits in 64 KB is sent with a `Content-Length` instead of in chunks, and an error in it becomes the response status. Server CPU per query: 77 instead of 114 µs for `ASK {}` and 312 instead of 355 µs for an OGC-style bbox query; with 8 clients, 13,300 instead of 8,400 to 11,300 bbox queries a second. A timeout once the rows are being sent still ends the body early.
- A filter that equates a variable of one side of a join with a value computed from the other (`FILTER(?oid = STRAFTER(STR(?object), STR(src:)))`) is now the join key: the value is computed on its side and joined on, or looked up, instead of joining every row with every row first (#531). The rail KG `area_locations` rule, 60% of the Trasé uplift, spent most of its time there: on rail-KG-shaped data (133,000 focus nodes) it went from 131.8 s to 29.4 s, with the same triples.
- `xsd:double` of a double keeps its text too, as Jena (`xsd:double(3.0e0)` is "3.0e0"), so `COUNT(DISTINCT xsd:double(?y))` and `GROUP BY` on the same cast see the same terms (#517). A cast whose text is already the canonical form gives the double itself, so `COUNT(DISTINCT)` counts `xsd:double(3)` and a stored `"3"^^xsd:double` once.
- Casts of a double or float to `xsd:integer` and `xsd:decimal` are exact, as in Jena: `xsd:integer(xsd:double("2573.0"))` gave 2572, because Oxigraph multiplies by 10^18 in floating point. The rail KG uplift mints IRIs with this cast (#513). Computed decimals are written as Jena writes them: a whole number keeps `.0` (`STR(1.5 + 1.5)` is "3.0", not "3"), and, as Jena casts by lexical form when it is valid, `xsd:decimal` and `xsd:double` of a string, an integer or a decimal keep its text (`xsd:decimal(3)` is "3", `xsd:double(1.5 + 1.5)` is "3.0"); unary plus, `MIN`, `MAX` and the arguments of extension functions see a stored literal as written. Stored decimals keep the form they were written in, and `xsd:string` of a decimal stays canonical, as the W3C cast tests expect. The rail KG uplift mints net element IRIs from computed decimals and joins them with lifted ids ending in `_0.0`.
- Planning a long chain of triple patterns that each share a variable with the next (`?x0 :p ?x1 . ?x1 :p ?x2 ...`) no longer re-infers the types of the whole chain at every step (#509). 8,000 patterns took 25 s and 2.7 GB to plan past a 5 s timeout; the query now ends at the timeout (5.1 s) and the server peaks at 0.5 GB. 2,000 patterns plan and answer in 0.5 s. With lookup joins on (the default since #512), building the evaluator of such a chain searched the whole chain for lookup variables at every join, and 8,000 patterns ran for minutes; that search is now linear per join, skips sides of more than 64 triple patterns, and stops at the timeout, as does the choice of the first operand, so a chain or star of 8,000 ends at the 5 s timeout.
- `dateTime + duration` works with the duration first too: the optimizer orders the operands of `+`, and `xsd:dateTime(?c) + STRDT(?shift, xsd:dayTimeDuration)` was unbound (the rail KG's Oslo `time:inXSDDate` dates were missing). `spatialf:transformSRS` writes X and Y with 6 decimals and keeps Z, as Jena; the rail KG mints coordinate IRIs from it.
- Lookup joins (`--lookup-joins`, #494) are on by default; `--lookup-joins false` or `TRIPLETRAIL_LOOKUP_JOINS=false` turns them off (`1`/`0`, `yes`/`no` and `on`/`off` work too, and an empty variable counts as not set). The other commands (`infer`, `lift`, `validate`, ...) read the variable as well; the Python package has them on. On the full rail KG ETL with them on, the triple counts of all 27 step graphs were the same as without, and the uplift took the same time (1,177 s against 1,172 s).
- Joins and `OPTIONAL`s on a variable made by `BIND` (`BIND(IRI(CONCAT(...)) AS ?seq) ?link :seq ?seq`) look the other side up per row, instead of a hash join on another, weak key or on no key at all (#484, #486, #494). The conditions of an `OPTIONAL` that only read its own side are applied inside it, before its parts are joined (#485). On rail-KG-shaped data (1.75 M triples): the `MissingTurnout` rule 9.7 s → 0.01 s (Fuseki 0.06 s), `Farbarhet` 11.6 s → 0.06 s (Fuseki 0.12 s), `area_locations` 3.9 s → 1.6 s (Fuseki 2.2 s).
- `--lookup-joins` (`TRIPLETRAIL_LOOKUP_JOINS`, off by default) is a run-time safety net for joins without keys or with weak keys (#494): when one side is a basic graph pattern and the other side's rows bind one of its non-key variables (an IRI made by `BIND`), the pattern is looked up per row instead of building a product. The rail KG reproductions of #484 and #486 went from 20.5 s to 8 ms and from 23.5 s to 92 ms. The answers are unchanged, including on 18 rail KG queries and the W3C suites with the setting on.
- A deeply nested or very long query no longer crashes the server (#483). `FILTER(!(!(…)))` 1,000 levels deep, or 3,000 triple patterns, `UNION`s or `FILTER`s in one group, overflowed a query thread's 2 MB stack, which aborts the whole process. Query threads, and the command line, now get 256 MB of address space for their stack (only what a query uses is touched). A query nested more than 1,000 levels deep, or with more than 10,000 patterns and expressions, is refused with a 400 that says so: about 2,500 `?x = c ||` terms, 4,000 `UNION` branches or 10,000 triple patterns. The values of `VALUES`, `IN` lists of constants and the data of `INSERT DATA` do not count. Planning gives up looking for a better join order at the query's timeout, and parts that share no variable no longer plan in n³ steps (9,000 held a core for over 10 minutes). Programs that use the engine as a library should run queries on threads with a stack of `tripletrail::complexity::QUERY_STACK`. Planning a join of many triple patterns no longer takes minutes: the greedy join order kept estimating the whole join again for each candidate (900 patterns: over a minute, now 0.3 s; 3,000 patterns: 5 s).
- `NOW()` gives the local time with its offset and milliseconds (`2026-11-12T00:41:35.123+01:00`), as Jena does, instead of UTC. Rail KG rules take today's date from `SUBSTR(STR(NOW()), 1, 10)`: between midnight and 01:00 CET TripleTrail saw the previous day, so date filters against Trasé validity dates differed from Fuseki around midnight.
- A hash join of the evaluator notices the timeout while it collects its built side, and makes the rows of one probe row one at a time instead of buffering all its matches (#476). `--query-memory` now also limits the rows one hash join holds: past it, the query fails at once with 503. Four subqueries joined on a 7-valued key over 1,000 subjects ended 0.9 to 1.4 s after a 3 to 5 s timeout and held 2.9 GB; now they end 0.3 to 0.6 s after it, at 2.4 GB, and with `--query-memory 256M` fail after 0.26 s at 245 MB. Without the option, nothing changes for queries that finish. Row order is the same as before.
- The memory that one query's joins on term ids may take is a setting, `--query-memory` (`TRIPLETRAIL_QUERY_MEMORY`), instead of a fixed 1 GB (#479). Past it the query is evaluated row by row, so a lower value bounds what a cross join takes before its timeout: a 6-way cross join on 20 triples peaked at 1.1 GB, and peaks at 300 MB with `256M`. The default stays 1 GB.
- The spatial planner estimates `VALUES ?c { … } ?f a ?c` as the instances of the listed classes, not one row per class (#463), so a constant spatial test over them injects its candidates instead of testing every instance: 20 classes of 5,000 points, 0.9 instead of 190 ms.
- A cross product (`?a ?b ?c . ?d ?e ?f . ?g ?h ?i`) stops at the query's timeout and holds at most about 1 GB (#467). Before, the id joins checked for the timeout and their size only between input rows, so one input row could build millions of rows, and the evaluator's cross join never checked the timeout: on 3,000 triples such a query passed 4 GB in 3 s and ran past its timeout. A `COUNT(*)` of a cross product is now counted without its rows (27 billion in 0.4 s).
- A `+` or `*` property path joined to many rows walks once per distinct start instead of once per row (`?s rdf:type/rdfs:subClassOf+ ?o`, the Sparqloscope `transitive-path-*-join-and-plus` queries): on BSBM 1M, 17 instead of 47 ms.
- `GROUP BY` counts over a star of triple patterns with multi-valued properties (`?s a ?c ; ex:f ?f ; ex:t ?t GROUP BY ?c`) are computed from each pattern's matches per subject, without building the join's rows (#179): over 200,000 subjects with 3 × 5 × 4 values each, 42 instead of 464 ms by class and 47 instead of 730 ms by tag.
- `GROUP BY` counts over a star whose grouped key has few values but whose other patterns have many (`?s ex:in ?k ; a ?c ; ex:f ?f ; ex:t ?t GROUP BY ?k`) seek the other patterns' matches per subject of the smallest pattern, instead of giving up when the join would pass the join memory (#179): 0.03 s instead of 28 s for 300 subjects with 30 × 30 × 10 values each and a 1 MiB join memory. A timeout stops these counts while they seek, too.
- `GROUP BY … ORDER BY … LIMIT` keeps only the first groups also when the order uses group keys, not just counts (`ORDER BY DESC(?c) ?s LIMIT 20`): over 1M subjects that took 0.21 instead of 3.8 s, and `ORDER BY ?key LIMIT 20` over 333,000 groups 167 instead of 970 ms.
- That cut now also works when only the first sort keys are counts or group keys (`ORDER BY DESC(?n) STR(?v) LIMIT 49`, `ORDER BY DESC(?c) ?low` with `MIN`), or when a later group key mixes numbers, strings and IRIs: the keys before it make the cut, the groups tied on them are all kept, and the order is the same as before (#657). On 400,000 features with 130,000 track ids, the map's facet query took 65 instead of 670 ms.
- GROUP BY with many groups is faster: the groups are found on several cores (#185), without an allocation per group, and handed to the rest of the query as ids instead of decoded values. 333,000 groups of 1M rows took 507 instead of 771 ms, grouping by blank nodes 75 instead of 784 ms, and MAX of integers per group 78 instead of 141 ms (it no longer decodes them).
- The SPARQL parser follows the grammar more closely (seven W3C tests that failed now pass): `TRUE` and `False` are booleans, a SELECT expression may use one before it (`(COUNT(?v) AS ?n) (?n + 1 AS ?m)`), CONSTRUCT may have GROUP BY, and nested aggregates, `?x<?a&&?b>?y` and a literal or triple term as the subject of a triple term in an expression are rejected.
- `SELECT *` gives the columns in the order the pattern has them (`?s ?p ?o`), as Jena does, instead of sorted by name (W3C csv01 to csv04). This needs a patched copy of Oxigraph's parser, `vendor/spargebra` (see its `TRIPLETRAIL.md`).
- A FILTER over a large id table runs on several cores (#185), its rows in the same order: a selective filter over 1M joined rows took 49 instead of 60 ms on 4 cores.
- `=` between two triple terms compares their parts by value again when a filter runs on ids: `<<( :a :b 123 )>> = <<( :a :b 123.0 )>>` is true (W3C eval-triple-terms op-2). The conformance runner treats only a top-level `ORDER BY` as ordering the result (order-1, order-2). SPARQL 1.2 266 of 271.
- `=` and `!=` between a date or time with a timezone and one without, less than 14 hours apart, are an error instead of unequal, as XSD orders them (W3C open-world date-2; SPARQL 1.0 485 of 487).
- `GROUP_CONCAT` gives a simple literal, also when every value has the same language tag, as Jena does (W3C agg-groupconcat-04 and 06; SPARQL 1.1 Query 351 of 353).
- `MINUS` in `GRAPH ?g` no longer removes a row because of the graph variable alone (#427): a right row whose shared variables are unbound, as from an `OPTIONAL`, now removes nothing.
- Literals keep their datatype and lexical form (#379): `STRDT(?x, xsd:dateTimeStamp)`, `"5"^^xsd:long` in a query and casts such as `xsd:long(...)` give that datatype instead of the base one (`xsd:dateTime`, `xsd:integer`), and `DATATYPE`, `LANG` and `STR` of a literal from the data give its own datatype and lexical form (`"01"^^xsd:integer` is `"01"`). They still compare and compute by value. New cast `xsd:dateTimeStamp(...)`. This needs a patched copy of Oxigraph's evaluator, `vendor/spareval` (see its `TRIPLETRAIL.md`).
- `MINUS` in `GRAPH ?g` no longer removes rows when its sides share no variable but the graph variable (W3C test graph-minus, SPARQL 1.1 Query 349 of 353).
- GeoSPARQL results as other engines write them (#372): an empty `wktLiteral` or `gmlLiteral` is
  an empty geometry (so `geof:sfEquals` of two is true), set operations on areas no longer carry
  the integer-grid noise of `geo`'s boolean operations (`-83.60000000018627`), give a `POLYGON`
  for one part and write shells clockwise as GEOS does, `geof:convexHull` starts at the lowest
  point clockwise as JTS does, and a GML argument gives a GML result (in the input's GML
  namespace). GeoSPARQL compliance benchmark 68.1 % → 76.0 % (148 of 206).
- `geof:area`, `geof:metricArea` and `geof:metricSize` in a geographic CRS gave the Earth's surface
  minus the polygon for a clockwise shell (`geo`'s geodesic area takes it for the outside): each
  polygon is now oriented first, so the area is the same whichever way its rings wind.
- The joins, `OPTIONAL`, `MINUS` and `(NOT) EXISTS` evaluated on term ids (#167) index their
  right side without an allocation per row (a map of `Vec` keys with SipHash took about 60 % of
  their time), and probe tables of 64k rows or more on several cores, in chunks put back in
  order, so the rows and their order are those of one core (#185). The query's own thread works
  the chunks, and a thread pool for queries only helps, so busy cores (the store's background
  work after writes) slow a query to one core's speed at worst. New server setting
  `--query-threads` (`TRIPLETRAIL_QUERY_THREADS`, the pool's threads: 0 = as many as cores, 1 =
  none). Sparqloscope on BSBM
  1M: geometric mean 6.1 → 4.4 ms; `optional-join-large-large` 60 → 14 ms, `minus-join-large-large`
  38 → 7 ms; all answers identical.
- On Oxigraph's store (`--store oxigraph`) too, a zero-length path from or to a term that is in no triple matches that term: `SELECT (COUNT(*) AS ?n) { <x> :p* ?o }` gives 1, not 0, as on the TripleTrail store and in Jena (#814).
- A zero-length path also matches its constant end when the store knows that term only as a
  predicate or a graph name, or as an inline number, for `^(p*)` and `^p?`, and inside
  `EXISTS`.
- `xsd:decimal` of a double or a float is the decimal it prints as, as on Jena (#380):
  `xsd:decimal(xsd:double("0.518134715"))` is `0.518134715`, not `0.518134714999999936`, so
  `ROUND(... * 100000000)` gives `0.51813472` as on Fuseki. Most of the 140,000 coordinate
  triples that differed between the rail KGs published by Fuseki and TripleTrail came from this.
  The cast costs about 0.75 µs more per row (200,000 rows: 0.16 → 0.31 s).
- A zero-length path (`*`, `?`) matches its constant end when that term is in no triple of
  the store: `?s ex:p* ex:o` binds `?s = ex:o`. The evaluator only follows paths from nodes
  of the dataset, so it gave no row. Four more W3C tests pass (zero_or_more_set_start/end,
  zero_or_one_set_start/end).
- Constant expressions are evaluated once, when the query is planned (#375), not only `STR`
  of a constant: `CONCAT`, `LCASE`, arithmetic, comparisons and the other deterministic built-ins.
  `REPLACE(STR(?x), CONCAT(STR(ex:), "_"), "")` compiled its pattern for every row: 200,000
  rows 12.1 s → 0.24 s, and a copy of the rail KG GPS positioning rule 47.5 s → 17.2 s.
- A triple pattern on an IRI made by `BIND` is looked up per row of the part that makes it
  (#374). When the looked-up class was estimated smaller than that part, the two were joined
  on no key, every row with every row: the rail KG rules that build a linear coordinate's IRI
  from a km took 434 s and 762 s against 1.3 s and 10 s on Fuseki. Their shape on 80,000
  rows: 75.6 s → 0.24 s.
- A default graph made of several graphs, the union default graph or `FROM` with more than
  one graph, gives each triple once, as an RDF merge (#376). A triple in two graphs came back
  twice, which made `COUNT`, `GROUP BY` and joins wrong. The store now scans all graphs in
  one pass and skips a triple it has just returned. `GRAPH ?g` still sees each graph's copy.
- Triple patterns without variables (`:s :p :o`) keep every row or none (#366). The id
  evaluator and the store's joins read them as rows without columns, which counted as none:
  `FILTER EXISTS { :s :p :o }` was always false, `NOT EXISTS` always true, and
  `COUNT(*)` over two such triples was 0. One more W3C test passes (exists02).
- `GRAPH` follows the SPARQL algebra (#364): the graph variable is not in scope inside
  `GRAPH ?g { ... }` (a `FILTER` on `?g` inside sees it unbound, as in Jena), it ranges over
  every named graph even when the inside matches no triple there (`VALUES`, a nested `GRAPH`),
  `GRAPH <g>` is empty when `<g>` is no graph of the dataset, and a sub-select inside is
  evaluated once per named graph. Plain `GRAPH ?g { ?s ?p ?o ... }` is planned as before.
  12 more W3C tests pass.
- A spatial join whose side is a subselect with `ORDER BY`, `LIMIT`, `OFFSET` or `REDUCED`
  (`{ SELECT ?a WHERE { ?x geo:asWKT ?a } LIMIT 300 } ?y geo:asWKT ?b FILTER(geof:distance(?a,
  ?b, uom:metre) < 5)`) is answered through the spatial index: the side is evaluated and its
  geometries probe the index (#359). Before, the rewrite did not see that the subselect binds
  a geometry and left the join to a nested loop over all pairs, which timed out on the rail KG.
  On 100,000 lines, 300 probes take 8.4 ms instead of 78 s (distance) and 3.5 ms instead of
  22 s (`sfIntersects`).
- The metric distance between two lines (`geof:distance` in metres, `st:ST_DWithin`,
  `st:ST_DistanceSphere` on geographic coordinates) is measured where they come closest. Before, it
  was Euclidean in one tangent plane at the middle of both, whose longitude scale drifts
  away from its centre (about 1 % a degree of latitude at 50°N), so on long tracks pairs
  near 5 m flipped: `osm_track_track_5m` gave 489,220 pairs against QLever's 489,314
  (#350). That plane now only picks the segment pairs that may be closest, each measured
  again in the plane at its own closest points and on the ellipsoid beyond 50 m. Areas are
  first measured as before, which stays the answer when they meet or in a box small enough
  for the plane to be within a millimetre (buildings); otherwise between their rings in the
  same way. Segment pairs are found through an R-tree when there are many. Near pairs of
  40- and 30-vertex lines take 17 µs instead of 70 µs; polygon pairs take the same time as
  before.
- `GROUP BY` of one variable of a single triple pattern, with `COUNT(*)`, `COUNT(?v)` or
  `COUNT(DISTINCT ?key)` (`?f a ?c GROUP BY ?c`), is counted per value from the quads in
  key order without a row per quad: each value's first 256 quads are read, the rest of its
  count comes from the block index, and a seek skips them (#349). On 3M typed subjects in
  300 classes the class counts take 2.8 ms instead of 193 ms, and 1M `building` values in
  20 kinds 0.5 ms instead of 57 ms.

### Storage

- A server that shuts down gracefully stops its read replicas first: a replica finishes the read of the leader's log it is applying, then applies no other and copies no new base, so nothing writes into its folder while the datasets are checkpointed or after the server has stopped.
- mimalloc is the memory allocator of the `tripletrail` binary (#934), in place of glibc's. An `INSERT … WHERE` evaluates its `WHERE` on one thread and writes the rows on another, and glibc's malloc contended on its locks when the second thread freed what the first allocated. On a railway knowledge graph of 12.5M quads, an `INSERT` of 7.4M triples the store already held took 46 s and now takes 12 s; the 56 post-processing updates of its ETL take 72 s instead of 85 s, and its SHACL rules (`tripletrail infer`) 55 s instead of 63 s, with the same output. Peak memory is the same for updates and loads; `infer` peaks about 10 % higher (4.8 GB instead of 4.4 GB). `cargo build --no-default-features` (or leaving out the `mimalloc` feature) keeps the system allocator.
- OWL 2 RL entailment follows chains of `owl:someValuesFrom` and `owl:allValuesFrom` restrictions in linear time (#756). After the first pass, cls-svf1, cls-avf and cls-int1 join only each round's new triples with the rest, instead of reading every restriction again in every round. A chain of 2,000 restrictions takes 0.6 s instead of 214 s, with the same output, which was also checked on 125 random OWL 2 RL datasets. Kept OWL 2 RL entailment (`serve --owl-rl`) uses the same joins for inserts.
- RDF/XML uploads and the XML answers of remote `SERVICE` endpoints are parsed with quick-xml 0.41 (#133), no longer 0.37 with its two denial-of-service advisories (RUSTSEC-2026-0194, a quadratic check of attribute names; RUSTSEC-2026-0195, unbounded namespace declarations). Oxigraph's oxrdfxml and sparesults are vendored for this until they move upstream. DOCTYPE entities in RDF/XML are capped at 1 MiB each, so nested declarations cannot take all the memory. Text with entity references (`a &amp; b`) is read as one literal, as before. Two answers change with the new parser: a newline inside an RDF/XML attribute value becomes a space, as XML attribute-value normalisation says (it was kept as a newline), and a property whose text mixes plain text and CDATA is read as one literal (it was refused with 400 "Unexpected text event").
- Store format versions (#221): each dataset directory keeps its format in a `FORMAT` file (1 today, written on open when missing). A TripleTrail refuses a store of a newer format, or a store file with a newer version of a known magic number, with "... is in format N, written by a newer TripleTrail: this one (VERSION) reads up to format M" and before it replays or cuts the write-ahead log, where it used to say "corrupt store file" or could drop log entries it took for a torn end. Store backups and replication bases carry the file, so restores, copies and replicas refuse a newer one too; a replica stops applying the log of a leader of a newer format (`X-TripleTrail-Store-Format` on each log read). Older formats still open as they are. `tripletrail_store::STORE_FORMAT`. See [upgrading](docs/server.md#upgrading-tripletrail).
- Storage and replication metrics (#220): `/$/metrics` adds, per writable on-disk dataset, the write-ahead log (`tripletrail_wal_bytes`, `tripletrail_wal_generation`), commits with their time and the slow ones, checkpoints with their time, runs and merges, and the check of the files; per read replica its lag, bytes behind, transactions applied and bases copied; on a leader the replicas it hears from and whether `--sync-replicas` writes wait. The Grafana dashboard gets panels for them and for resident memory.
- Promoting a read replica (#217): `POST /$/replication/{name}/promote` makes a replica the leader, noting in its `HISTORY` where on the old leader's timeline it took over; it stays the leader across restarts. `--follow NAME=URL1,URL2` gives a replica several servers that may lead: when one fails or is on another timeline, it goes on with the one promoted at its position, without a new base. `GET /$/role/{name}` (open) answers 200 on the leader for load balancers.
- Synchronous read replicas (#217): `tripletrail serve --sync-replicas N` answers a write to an on-disk dataset only once N replicas hold it (`TripleTrail-Replicas` says how many), so losing the leader loses no answered write; after `--sync-timeout` seconds (10) it answers anyway, logs a warning, and later writes answer at once until a replica catches up (`sync` in `/$/replication/{name}` shows which). Writes wait for replicas on threads of their own, so more writers than `--threads` cannot starve the replicas' log reads. A single-triple write with one synchronous replica: 1.9 ms instead of 0.7 ms (p50). Replicas name themselves in their log reads, and a read of the log waiting for a commit wakes at the next write instead of polling every 20 ms: an idle replica sees a write after 2 ms instead of 12.
- Faster first writes into a large store on disk (#437): `INSERT DATA` looks up its terms and checks its quads in parallel, as `INSERT … WHERE` already did, on a pool of more threads than cores (`TRIPLETRAIL_LOOKUP_THREADS`, by default 4 per core, 32 to 128) for a store on disk, so that the reads of a store just opened wait side by side. The check of the store's files in the background (#436) pauses while the store is being written, reads at most about half as fast as the disk, and leaves the page cache to the store. On 40M quads with a cold page cache, the first commit of 10,000 triples took 1.6 s and now 0.6 s (5.2 s and now 2.2 s with another process reading the disk). On the 1B Europe run, the first seven commits after opening took 20 to 79 s each. When a store opens, its dictionary's hash index is read into the page cache in the background (`TRIPLETRAIL_PREFETCH=0` turns that off; skipped above a quarter of memory). With a cold cache on 6M triples, the first commit of 10,000 triples went from 180-220 ms to 90-115 ms.
- Read replicas keep up with busy leaders (#217): a replica applies all the transactions of one read of the leader's log in one commit, not one commit each. With 4,600 small inserts a second on the leader, a write showed on the replica after 14 s (p50) and 23 s (p95); now 1 ms and 5 ms.
- Read your writes on read replicas (#217): writes to an on-disk dataset answer with `TripleTrail-Version`, where the leader's log stands once the write is on disk; a read sent to a replica with that value as `TripleTrail-Min-Version` waits until the replica has applied it (up to 10 s, then 503).
- Read replicas (#217): `tripletrail serve --follow NAME=URL --follow-token TOKEN` serves a copy of another server's dataset and keeps it up to date from the leader's write-ahead log: it copies a base backup, then applies each transaction the leader has synced, in order. The replica refuses writes and reports its lag in `/$/status` and `GET /$/datasets/{name}`; it copies a new base when the leader's dataset is recreated or restored, bulk loaded, or its log is gone. Leaders serve `GET /$/replication/{name}`, `…/log` and `…/base` to the admin, and keep the newest retired log in each dataset's directory (`--keep-logs`, default 1). `Store::log_position`, `Store::read_log`, `Store::set_log_retention`, `Store::base_position`, `tripletrail_store::scan_log`, `Engine::apply_logged`.
- A dataset's `maxMemory` quota and its `memoryBytes` in the admin API now count its cached routing networks too, the stale ones kept for their contraction hierarchy included (#225).
- A dataset's `maxMemory` quota and `memoryBytes` now also count its parsed geometries, spatial and full-text indexes (and their per-caller views) and range indexes. `/$/stats/{name}` splits the total by part under `memory`, and `/$/metrics` has `tripletrail_dataset_memory_bytes` with a `part` label (#225).
- A dataset can keep its OWL 2 RL entailment up to date, as it keeps RDFS (#187): `tripletrail serve --owl-rl NAME[=GRAPH]`, `entailment=owl-rl` in the admin API, `Engine::set_entailment`. A write that only adds data is entailed from the added triples, round by round with the schema as it is. A removal, a schema change, `owl:sameAs` (asserted, derived, or a resource in an `owl:sameAs` class), a write into the inferred graph and a bulk load entail the whole dataset again. On 400k triples with 1.2M entailed, a 2-triple insert takes 40 ms and a removal 0.54 s.
- Concurrent small writes go faster (#709). Commits share log syncs (group commit): a commit appends to the write-ahead log under the writer lock but syncs it after letting go, so the commits queued meanwhile append too and one `fdatasync` covers them all. Each client still hears back only once its commit is on disk; readers can see a commit up to one sync before that. After a failed sync, the store refuses writes until it is reopened. Writes also no longer rewrite the routing cache's generation file and list its directory when no routing network is saved there. On a 600k-quad disk store, 3-triple `INSERT DATA` requests went from 1,190/s to 1,550/s at 1 client and from 2,900–3,160/s to 4,900/s at 4 clients.
- Small Graph Store uploads are fast and atomic (#702). A 10-triple N-Triples `PUT` took 43 ms and the server managed 25 per second whatever the concurrency: each N-Triples load zero-filled a 64 MB parse block under the writer lock. The block now grows with the text, and an upload of up to 100,000 quads is one transaction (clear and insert together, one log entry) that keeps the spatial index and cached counts instead of dropping them. Measured on a 600k-quad disk store: 947 `PUT`s/s at 1 client (1.0 ms) and 1,972/s at 8, against 24/s and 26/s before. `DELETE` of a graph keeps the index too. Bulk loads take as long as before.
- OWL 2 RL scm-cls, scm-op, scm-dp, scm-dom1/2 and scm-rng1/2 (#187): declared classes are their own sub class and equivalent, sub classes of owl:Thing (so their members are typed owl:Thing) and super classes of owl:Nothing; declared object and datatype properties are their own sub property and equivalent; domains and ranges are written with those of super properties and super classes. The W3C SPARQL 1.1 Entailment Regimes suite now runs in the conformance job (`--suite sparql11-entailment`): 39 of 44 RDFS and OWL RDF-Based tests pass, 26 tests of other regimes are not run.
- A pipeline `reason:` step's timeout now also stops the merge of derived triples and the noting of the changes, which took 8 s of the 23 s write of 36 million triples, and the step leaves the graph as it was (#659). The store commit that follows still finishes once begun; a timeout passing during it, or during the OWL 2 RL consistency checks, fails the step with an error saying the entailment was written.
- Faster bulk loads larger than `--memory-limit` (#218). The seven index orders after SPOG are now sorted from SPOG four at a time, each with its share of the sort memory, instead of one after another: their merges and segment writes, each on one thread, now overlap. On 20M synthetic RINF triples with `--memory-limit 1G` on 4 cores, the load went from 33.8 s to 23.3 s, peak memory went down (2.3 → 1.9 GB), and peak disk use stayed at 1.8 GB (it is reached at the final checkpoint; the runs of three more orders now wait on disk during the index build).
- Shorter checkpoint stalls on the write path (#218). The commit that checkpoints no longer pays for three things that grow with the store. First, it no longer flushes the segments a background merge wrote: the merge now flushes them itself. Second, past eight dictionary pieces, only the pieces after the first are written again, not the whole dictionary. Third, old checkpoints are renamed and deleted on a thread of their own. On a 25M-quad store with 400 commits of 10k quads and a checkpoint every 32 MB of log, the slowest commit went from 5.1 s to 1.0 s, p99 from 1.5–1.7 s to 0.5 s, and the total from 43–46 s to 37–38 s.
- RDFS entailment (#187), phase 1: `tripletrail entail` and `Engine::entail_rdfs(into)` write what Jena's default RDFS rules derive (domain, range, subproperty and subclass, with their closures, to a fixpoint) into a named graph, on term ids, in one transaction, and say how many triples came in and left. Running it again replaces the graph's content with a merge of the sorted old and new triples. On 5M quads it derives 14.5M triples in 10 s, and a rerun with no change takes 1.6 s.
- Entailment can be cancelled (#647): `Engine::entail` stops at the engine's deadline, so a pipeline `reason:` step honours its `timeout` and fails with the step graph as it was. `entail::entail_until` and `Transaction::entail_until` take a cancellation check, asked each round of the fixpoint, inside the OWL 2 RL joins, the class and property hierarchy closures, the owl:sameAs rewrite and the sort of a large round, so a step stops within about half a second of its timeout. Property chain joins keep each pair once as they go (a chain over a 3,000-node path held 180M duplicate pairs, about 2.9 GB, before), and an owl:sameAs class's own triples are no longer expanded a second time.
- OWL 2 RL consistency rules (#187): cax-dw, cax-adc, cls-com, cls-nothing2, cls-maxc1, cls-maxqc1/2, prp-irp, prp-asyp, prp-pdw, prp-adp, prp-npa1/2 and eq-diff1-3 write nothing and are listed after entailing, as in Jena's validity report: `Engine::inconsistencies(limit)`, the first 20 printed by `tripletrail entail --regime owl-rl`, and a `reason: owl-rl` step's `results.inconsistencies`. With `fail_on_inconsistency: true` the step fails on one.
- OWL 2 RL, fifth part (#187): scm-eqc2 and scm-eqp2, so classes (properties) that are sub classes (properties) of each other get owl:equivalentClass (owl:equivalentProperty), each also of itself, as it is its own sub class on the cycle.
- OWL 2 RL, fourth part (#187): a maximum cardinality of 1 (owl:maxCardinality, owl:maxQualifiedCardinality with owl:onClass: two values of a member of the restriction are the same), owl:hasKey (two members of the class with a value in common for every key property are the same) and owl:oneOf (its members are of the class).
- OWL 2 RL, third part (#187): owl:sameAs between resources (eq-sym, eq-trans, eq-rep-s/p/o, kept as classes and rewritten per round), owl:FunctionalProperty and owl:InverseFunctionalProperty. Generalized triples inside the fixpoint (a chain on a blank property) are no longer written, and neither are the literal-predicate triples RDFS derived from a sub property or domain on a literal, in a kept entailment too.
- OWL 2 RL, second part (#187): value restrictions (owl:hasValue, owl:someValuesFrom, owl:allValuesFrom with their scm rules), owl:intersectionOf, owl:unionOf and owl:propertyChainAxiom. The rules that join triples run on all triples in each round whose new triples they read.
- OWL 2 RL, first part (#187): `tripletrail entail --regime owl-rl`, `Engine::entail(into, Regime::OwlRl)` and pipeline `reason: owl-rl` add owl:equivalentClass, owl:equivalentProperty, owl:inverseOf, owl:SymmetricProperty and owl:TransitiveProperty to the RDFS rules, on term ids, to a fixpoint.
- Admin API: `entailment=rdfs` when creating or attaching a dataset (a graph that holds triples needs `replace=true`), `POST /$/datasets/{name}/entailment` to turn it on or off, and an `entailment` field in the dataset description (#187). `serve --rdfs` refuses a name that no writable dataset has.
- Kept RDFS entailment (#187): `tripletrail serve --rdfs ds[=GRAPH]` and `Engine::set_rdfs_entailment` keep a named graph holding the RDFS entailment of the others, updated in the same commit as every write: incrementally for added data, by delete and rederive for removed data, and by entailing again on schema changes and bulk loads.
- Pipelines: `reason: rdfs` steps (#187) write the RDFS entailment of the other graphs to the step's graph (`urn:tripletrail:inferred` by default), replacing what it held.
- An `INSERT … WHERE` without `DELETE` makes its quads and adds them to the transaction on a
  second thread while the WHERE goes on (#292); before, the WHERE waited for each batch of
  inserts. The rail KG GPS locations update (2.5M quads from 317,000 rows) takes 15 s instead of
  19.7 s when its quads are new, and 11 to 13 s instead of 14 s when they are already there.
- Dictionary pieces that may hold WKT literals in binary form are written with a new magic,
  `OXGSDIC4` (#428), so a binary from before #426 refuses such a store instead of misreading
  those keys. A piece in that format also tells the reader that keys may be compact, as the
  `compact-keys` file does. Format 3 pieces are read as before.
- A benchmark suite for update throughput by update size (#496): `run_suite.sh updates
  <dataset>` holds out real triples of a dataset and sends them as INSERT DATA batches of 10 to
  10^6 triples, then as DELETE DATA, with count checks after each size, plus INSERT { } WHERE
  { } updates that mint nodes like the rail KG uplift, on TripleTrail, Oxigraph, Jena and GraphDB
  (time per triple, p50/p95, failures, store size). Added to the `full` profile on
  `bsbm-28480`; manual workflow only, never in CI.
- After an update, only the changed quads that can touch the spatial index (a geometry literal or a `geo:asWKT`) are decoded to refresh it; the predicates are decoded once each (#292). Before, every inserted or deleted quad was decoded. An `INSERT ... WHERE` copying 2 M triples with IRI and string objects takes 6.5 s instead of 7.9 s.
- A commit that folds the delta into new runs updates the exact counts with its range counts
  in parallel, not one after the other (#437). On a store larger than memory each count can
  be a read from disk, and a fold of 70k changes takes up to two per change and permutation.
  On Europe 1B the 60 x 10k update test had p50 392 ms but p95 82 s; locally every seventh
  commit folds, so the slow ones are most likely those (the per-commit times were lost with
  the artifact). The slow-commit log now says how long a fold's lookups took, and the scale
  suite prints the per-commit times and the slow-commit lines in the job log, to confirm.
- A load of a store larger than memory is as fast as before #370 again (#218). Since the
  opt-in WKT rendering, every dictionary lookup read the bytes of each key it compared, to see
  whether it was a compact WKT key, even where the key's length already ruled it out; in a
  mapped dictionary larger than memory each such read is a read from disk. Loading Europe 1B
  took 6.9 h instead of 96 min. Lengths are compared first again, and only a dictionary that
  may hold compact keys looks for them: a checkpoint written with WKT in binary form, or a
  later one of the same store, carries a `compact-keys` file. A 15M-triple load under a
  1.2 GB memory cap: 121 s, now 69.5 s (69.4 s before #370).
- A checkpoint links the segment files it does not change instead of writing them again
  (#444). Segments read from a checkpoint had no file of their own as far as the next
  checkpoint knew, so every checkpoint rewrote every permutation in full: one inserted quad
  and a checkpoint wrote 677 MB on a 20M-quad store (about 80 GB at 1B triples, at every
  log-size checkpoint and server shutdown). It now writes about 1 MB there.
  Copies of the store (`save_to`, backups) still get files of their own: segment files are
  copied, never linked (already the case before for runs a fold had just written), and
  checked against their sums on the way, so a damaged file fails the copy.

- Runs left unmerged are merged once a store has been idle for 30 s (#442). Since #437 a
  small batch of updates leaves its runs unmerged, and reads merged them in (in the #441
  review on a 25M store: a join +19 %, a filter scan +10 %). Now a store that goes 30 s
  without writes merges its remaining runs into the segments in the background, so a
  read-mostly phase after updates reads the segments alone. Such a merge runs to its end
  through later writes, so a store written now and then merges once rather than starting
  over at every write. It takes the runs that hold at least 1/1024 of their segment, of
  segments up to 256M quads; larger ones are left to the 1/64 rule, since their rewrite takes
  many minutes. On a 20M store after 20 commits of 10,000 quads, a full scan went from 503 ms
  back to 373 ms once idle, and one-quad writes every 2.4 s (idle time 2 s) wrote 707 MB in
  all: one merge.

- Small commits into a large store no longer rewrite it in the background (#437). The first
  delta folded into runs (after about 65,000 changed quads) started a merge that rewrote every
  permutation's segment. On a 1B-triple store that merge ran for about 20 minutes, and the
  commits made while it ran took 11 to 155 s instead of about 4 s. A permutation's runs now
  merge into its segment only once they hold one quad per 64 of the segment, or once there are
  more than 8 runs. Until then, reads merge in the few runs. On a store of 20M quads, 20
  commits of 10,000 quads wrote 24 MB instead of 1.4 GB; a full scan right after them was 35%
  slower (510 vs 380 ms), and single-quad lookups were not slower. A commit slower than 1 s logs
  where its time went: the wait for the writer lock, the changes and term lookups, the
  write-ahead log, applying the changes (and whether that folded the delta), the checkpoint,
  and whether a merge ran.

- A store opens without reading its data (#436). Opening used to check every checkpoint file
  against its checksum (and every dictionary key and segment block) before the first query: a
  1B-triple store (171 GiB) took 22 minutes to start. A checkpoint larger than 1 GiB is now
  opened with only its file lengths and headers checked, and a thread then reads the files and
  checks their sums in the background
  (`Store::verification`, `Store::wait_verified`). A damaged file is logged, and the store
  answers queries but refuses writes and checkpoints (a damaged `geoms.bin` too, which a
  check at open ignores). Until the check is done, damaged data can be read as it is, and no
  checkpoint is written (it would sum unchecked data anew): commits stay in the write-ahead
  log, `Store::checkpoint` and a server shutdown keep the log, and bulk loads, `save_to` and
  backups wait for the check (a bulk load before it changes anything, so a load refused for
  damage leaves the store as it was). The check reads the files the store opened even after they
  are replaced. Smaller checkpoints are checked whole as they open, as before.
- Opt-in: WKT literals kept only in binary form (#370). `tripletrail load --render-wkt`, or
  `Store::set_render_wkt(true)`, has each later checkpoint keep a WKT literal as its binary
  geometry record only, without its text, when the text written back from the record (in the
  number format and spacing found in it) is byte for byte the text loaded; any other literal
  keeps its text, so results are unchanged. The setting is kept with the store (a `render-wkt`
  file, carried by `save_to`, backups, copies and restores). Default stores are unchanged.
  Trade-off: queries that output many WKT texts are slower, since each text is written back
  (5M geometries over HTTP: 8.4 s to 10.5 s; about 25 ns per number with fixed decimals, 55 ns
  with full-precision ones); spatial functions, filters and lookups are unaffected. Measured
  sizes: 5M OSM-like geometries 3.19 to 1.90 GB, the rail KG (mostly `POINT Z`) 1.78 to 1.53 GB.
- `tripletrail lift` writes each triple of a query once (#377). The evaluator's CONSTRUCT filter
  of duplicates empties itself past 1,048,576 triples, so a large lift repeated triples (52,770
  extra lines in one rail KG query); lift now filters by a 128-bit hash of each triple (16 bytes a
  triple plus hash-table overhead, for the whole query: about 3 GB for a 100M-triple lift), and
  its summary counts distinct triples.
- `tripletrail lift` keeps JSON numbers as written in the file (#378): they were parsed to
  doubles, which changed thousands of coordinates in the last digit, dropped trailing zeros,
  and gave invalid `xsd:decimal` literals for exponent forms. A numeral with an exponent is now
  `xsd:double`, as in SPARQL Anything; the others stay `xsd:decimal`.
- An `INSERT … WHERE` takes far less memory (#382). A transaction keeps its changes as term
  ids, net (a quad added and removed again is not among them), instead of a second copy of
  every quad as text; the write-ahead log and the changes a commit returns (`Changes`, now a
  type of its own) are decoded from the ids, the log a group of pieces at a time. An update
  without `DELETE` puts its quads into the transaction in batches as its rows come, and terms
  a query computes (`BIND(IRI(…))`) are kept once, as their key. On 4 M inserted triples
  (the issue's repro) the peak goes from 4.2 GB to 1.75 GB and the memory kept afterwards from
  2.8 GB to 0.7 GB, at the same speed.
- Point-in-time restore (#222). A commit in the write-ahead log carries its time
  (`C <unix millis>`; logs without times are still read), and a bulk load that bypasses the
  log leaves an `L` marker. `Store::set_wal_archive` keeps every log a checkpoint retires (a
  hard link, or a copy on another file system), `Store::save_base` writes a checkpoint that
  records where it starts in the log chain, and `Store::restore` replays the logs after a base
  up to a time into a fresh store, stopping with an error at a bulk load it cannot replay or
  at a gap in the chain. Each store directory has a timeline id, so the archive keeps the
  logs of a dataset's incarnations apart and a restore reads only its base's timeline.
- A full disk while writing a store's index is an I/O error ("No space left on device") instead
  of a SIGBUS crash (#218): the index file's blocks are written before it is mapped.
- The spatial index takes less than half the memory (#218). An entry's box is kept in `f32`,
  rounded outwards (candidates are still a superset, the exact tests are on the geometry),
  and a geometry no query asked for costs only its term id: the literal and parsed geometry
  read for queries are kept in chunks made on first use. A geometry without a saved record
  (3D, say) is parsed for its box without being kept. 10M polygons: 1.34 GB → 0.60 GB of
  heap; the rail KG (1.05M geometries, mostly 3D): 1034 MB → 157 MB. Spatial joins take the
  same time. The benchmark harness reports the peak heap of a TripleTrail load
  (`load_peak_anon_bytes`) and the heap in `rss`, next to the resident size that counts the
  mapped store files.
- Geometries are saved per dictionary piece (`geoms.bin`, `geoms-1.bin`, ...), mapped on
  open, and hard-linked by the next checkpoint like the pieces themselves, so a checkpoint
  encodes only the geometries of the keys added since (#218). Before, every checkpoint
  encoded all geometry literals again and copied them on the heap: on the rail KG (1.4M
  geometries, 217 MB of records) a checkpoint of one change took 2.5 s and up to 690 MB of
  heap, and now takes 1.1 s and 26 MB (`examples/checkpoint_cost.rs`). A store with the old
  single `geoms.bin` still opens, and its first checkpoint writes the new files.
- A checkpoint saves a hash index of each dictionary piece (`dict.idx`, `dict-1.idx`, ...),
  which a store on disk maps when it opens, so opening hashes no keys and the hash table on
  the heap holds only the keys added since (#218). An index takes 12 bytes a key on disk.
  The rail KG (12.5M quads, 3.6M keys) opens in 0.21 s instead of 0.33 s, with 3 MB of heap
  instead of 26 MB; term lookups take the same time (`examples/term_lookups.rs`, 1.2 µs a
  quad), and so do small commits after checkpoints (`examples/dict_commits.rs`): only the
  indexes of pieces with at least an eighth of the keys are used, so a new key costs one
  probe of mapped memory, and the keys of the smaller pieces go to the table. An index that
  is missing, damaged or from another hash function is built on the heap as before, and
  written by the next checkpoint.
- A store dropped while it merges runs in the background now stops the merge and waits for
  it, removing what the merge wrote. Before, the merge ran on and kept writing in the
  store's directory, which a test then failed to delete.

### Workbench

- The AI tab (#409) drafts rules, queries, updates and tests from a description, besides shapes, and explains a validation result (**explain**) or an inferred triple (**Explain with AI** in the why? panel) with a proposed fix. It checks each file with the new `POST /$/workspaces/{id}/check` (RDF, shapes and rules that compile, SPARQL, YAML and JSON; nothing is written), and with **may query the data** tries queries on the workspace and runs its tests. Proposed files may go only in `shapes/`, `rules/`, `queries/`, `updates/` and `tests/`; it never writes data and never runs an update.
- Reason tab (#407): what RDFS or OWL 2 RL entails from a workspace's data (`POST /$/workspaces/{id}/reason?regime=`), by class and by predicate, with the OWL 2 RL inconsistencies, and **why?** on any entailed triple: its derivation tree, rule by rule down to asserted triples (`…/reason/why`). The derivation is searched for after the entailment, on its result (`tripletrail_store::entail::Explainer`), so the entailment itself stays as fast as before.
- Why rules run in the order they do (#401, #408): `…/infer` answers a `plan` (with `plan=true`) with the groups the rules are split into, in run order, whether each repeats to a fixpoint, and the edges between rules (rule B reads what rule A writes, through which predicates, and whether only under a negation). The Workbench's Rules tab has a **strata** view of it. `Inference::with_plan` and `InferOptions::plan` give the same plan in Rust.
- A pipeline run's report gives each rule of an infer step (`rules`: the rule, pass, seconds, focus nodes, triples constructed and new), to compare rule by rule with the same rules run as INSERTs (#520).
- Rules on a union default graph (pipeline `infer` steps with `union_default_graph: true`, as the rail KG uplift steps) no longer copy every quad of the store before they run (#520). They run on a fork of the store that shares its quads, with the union put into its default graph by term id: 12 s instead of 43 s on the 12.5M-quad rail KG. Validation with a union default graph does the same.
- An export step's `query:` may be the query itself (a value with a `{`), not only the path of a `.rq` file; a missing query file is named in the error.
- Pipelines can declare more datasets for their python steps (`datasets: [metadata]` at the top): empty, in memory for the run, and served on the step's loopback server next to the pipeline's own, as `{base_url}/metadata/update` and so on. The rail KG ETL's `insert_lineage_triples` writes its lineage to Fuseki's separate `/metadata` dataset and failed with a 404.
- SHACL rule inference (`infer` steps, ordered or not, `tripletrail infer`, validation with rules) runs a SPARQL rule whose `$this` is only inside a sub-select that does not return it once, as the same rule sent as an `INSERT ... FILTER EXISTS { focus }` runs, instead of once per batch of 4,096 focus nodes with each of them joined to all its solutions (#520). Such a rule makes the same triples for every focus node. The rail KG uplift_trase step ran more than 1.5 h on its two `spot_location_km` rules; a synthetic copy of one (40,000 focus nodes) takes 0.6 s instead of more than 15 min.
- Overlays of a whole dataset (#406): `POST /$/workspaces/{id}/overlay` (and **Overlay…** in the Workbench) makes a workspace's store the dataset's quads as they are now, read only, with its own changes kept apart: updates (now taken by an overlay's `…/update`), validation, inference and the pipeline work on the whole dataset, which is never written and whose writers go on. `GET …/overlay/patch` gives the changes as an RDF Patch or added/removed N-Quads, `DELETE …/overlay/changes` drops them; `--workspace-max-overlay-changes` caps them. In Python: `ws.overlay(name)`, `ws.update(…)`, `ws.patch()`, `ws.drop_changes()`, `ws.detach()`. In the store, `Store::overlay` forks a store without copying a quad: its index is pinned, so its writes stay in runs beside the shared segments and are never folded into them, and its memory grows with its changes, not with the store.
- Promote a workspace's shapes to a dataset (#400): **Promote shapes…** makes the Turtle files of `shapes/` the next version of a dataset's own shape set with `PUT /$/datasets/{name}/shapes/files` (the whole set at once, checked as one, an admin's), naming the workspace as the version's source; the version before is kept for a rollback.
- Workspaces from git (#400): `POST /$/workspaces/{id}/pull` (and **Pull…** in the Workbench) fetches a folder of a branch of a git repository and writes the workspace files in it over the workspace's, checked against the caps first; the workspace remembers the repository for the next pull. For an admin only, as the server fetches the URL. The shapes' git pull and this one share the fetch (`shapes_git::fetch_files`).
- Share links for workspaces (#400): **Share link…** puts a small workspace's files in a link (deflated, in the URL's hash, up to 64 KB), and opening it makes a new scratch workspace with a copy. A file a sample of a dataset wrote is left out: a workspace marks it (`sampled`, kept across restarts and edits) until it is deleted. Files made from sampled data are not tracked.
- Inference with provenance costs about what inference without it does (#455): its SPARQL rules run in semi-naive passes and, for `tripletrail infer`, on the store itself (`Evaluator::select_native`), as without provenance. On 140,000 inferred triples (a transitive rule over 400 lines of 25 sections), provenance took 5.1 times as long as plain inference and now takes 0.9 times as long, with the same triples.
- Client runs in the Workbench (#405): what the Python client, a notebook or curl runs against a workspace (queries and updates, validations, inferences, tests, pipeline runs, completed steps) is listed in a new **History** tab, with a count of new runs, and opens where the workbench shows its own: a validation's report, an inference's triples with why? on each, a query run again as a file of `queries/`. `GET /$/workspaces/{id}/history` (last 100 runs, in memory), `ws.history()` in Python. `Workspace.url` now opens the workspace (it gave a link the workbench did not follow).
- The Pipeline tab's per-step overhead is gone (#488): a step runs on a fork of the store the step before it left (`Store::fork`: the quad index is shared until either side writes, the dictionary copied, nothing decoded) and its diff is one merge of the two quad indexes by id (`Store::changes_from`), with terms decoded only for what it reports. On a million quads, the copy takes 2 ms instead of 0.5 s and the diff 36 ms instead of several seconds.
- Python steps in the Workbench (#405): a run of a workspace's pipeline stops at a python step, which waits for its code; the store it works on is served read-write as a Fuseki dataset at `/$/workspaces/{id}/pipeline/{N}/sparql`, `/update` and `/data`, so code written for Fuseki runs against it from a notebook (`ws.run_step(N, function)`), and `…/pipeline/{N}/complete` (or **Complete step**) takes what it left as the step's result.
- Pipelines for the rest of the rail KG ETL (#404): a lift step with `for_each:` lifts once per input file (a folder or a `*.xml` pattern, the file bound to `?_file`), `then:` runs SPARQL updates on what each lift gave before it is added (e.g. to drop the M ordinate of WKT), every step can bind `variables:` over the parameters, and a `publish` step writes the graphs it names (`_graph_*` patterns, merged or not) as a new on-disk dataset, swapped in when complete.
- Pipelines as code (#405): `tripletrail pipeline export --to airflow` writes an Airflow DAG whose tasks run the steps with `tripletrail pipeline run` (one per step, or one for all; parameters as DAG params), and `--to python` a script that runs them in process with `tripletrail.Engine`; the Workbench's Pipeline tab offers both, and **Copy as Python** on its Query, Validate and Rules tabs copies the `tripletrail.Engine` code of what the tab does. `Engine.infer(..., ordered=True)` in Python.
- Rules and validation on the default graph of a store with a union default graph see every graph (but the shapes graph), and rules that read a `GRAPH` still find it when they run on a copy (#404).
- Python against a server (#405): `tripletrail.connect(url, workspace=…)` or `(url, dataset=…)` gives `query`, `explain`, `load`, `dump`, `validate` and `infer` over HTTP with the in-process result classes (and a workspace's files, tests, pipeline and blame), on the standard library only; `%load_ext tripletrail` adds the `%%sparql` and `%%shacl` notebook magics, with results as a table or DataFrame.
- Pipelines run the rail KG ETL's stages (#404): `python` steps call `module:function(base_url, dataset)` or run a script against the dataset served Fuseki-style on a loopback port for the step, so existing `requests` code runs unchanged; `infer` with `ordered: true` runs each rule once in `sh:order` (then rule IRI), each seeing the earlier rules' output, as a list of INSERTs (also `tripletrail infer --ordered`); `clear: true` drops a step's graph before it runs; `union_default_graph: true` makes the default graph the union of all graphs, as Fuseki's `unionDefaultGraph`.
- Workbench Pipeline tab (#404): runs a workspace's `pipeline.yaml` step by step on a copy of the store each step left, so a step runs again from its input; shows each step's time, quads, triples added and removed by predicate and class with samples, and validation results; marks steps whose files changed; queries the store as any step left it (`/$/workspaces/{id}/pipeline`, `…/pipeline/{N}/query`); and the why? panel says which step, and which file, added or removed a triple (`…/pipeline/blame`).
- Pipelines (#404): a `pipeline.yaml` lists the steps of an ETL (`lift`, `load`, `update`, `infer`, `validate` as a gate, `export`) with parameters, target graphs and timeouts, and `tripletrail pipeline run` runs it on a dataset from Airflow, CI or cron, all of it or `--from`/`--to` a step, with a JSON report of each step's time, peak memory, quad counts, files and validation results.
- Workbench tests (#403): a folder of a workspace's `tests/` with an input, a query, update, rules or shapes and the expected output (a graph compared up to blank node renaming, result rows in any order, or validation results as a count or a list) is a regression test. `tripletrail test [DIR]` runs them for CI (exit status 1 on a failure, `--junit FILE`, `--record` to write the expected output), `/$/workspaces/{id}/tests` lists, runs and records them, and the Workbench has a Tests tab and **Save as test…** on its Query, Validate and Rules tabs.

### Describe pages

- Search by name (#142): `GET /{ds}/search/labels?q=` finds resources of the `search` reader's classes by their labels (every word, the last as a prefix; case and accents aside; `class`, `limit`), with links to their describe pages and REST records, from the full-text index and ranked as the map search. The web UI's top bar has a search box over it (`/` to focus, arrow keys and Enter) that opens the describe page.
- Search builder (#142): the web UI's **Search** page (`/$/ui/search/{ds}`) builds a search without SPARQL, "Find [class] where [property] [operator] [value]", with operators fitting each property (numbers, ranges, text, dates, booleans, and a picker for links to other resources), extra columns, a shareable link and **Open in Query** for its SPARQL. `GET /{ds}/search/classes` lists the classes and their properties, `/search/results?m=` runs a search given as JSON (count, rows by label with their values, at most 1,000) and `/search/sparql?m=` gives its SPARQL. A limited caller sees only what it can read.
- Search builder: value boxes suggest the values a property takes among the resources the other conditions find, with counts (`GET /{ds}/search/values?m=&key=&at=&q=`), and **or** adds alternatives to a condition (`{"any": [...]}` in the search).
- Below 1280 px the top bar's search box is a magnifier icon that opens it over the bar, instead of being hidden or squeezed, and tabs that do not fit scroll sideways rather than widen the page; the Map page's own search box takes a line of its own there.

- Every resource has a readable page (#140), at `/{ds}/describe?iri=` and as the HTML answer of dereferenced IRIs (#141), in place of the list of triples. It follows the dataset's DASH shapes (`sh:group`, `sh:order`, `sh:name`, `dash:viewer`, `dash:hidden`, inverse paths) over its superclasses too, and without shapes groups the properties into attributes and links, with labels in the browser's language, blank nodes as nested rows and the links pointing to the resource. `?format=view` gives the page's view model as JSON.
- A describe page draws the resource's geometries (its own WKT/GML literals, those of its blank nodes and of the geometries it links to with `geo:hasGeometry`) as a map, with a link to OpenStreetMap for longitude/latitude coordinates (#140).
- Describe page rows take any SHACL path (#140): sequences, alternatives, inverses and the `*`, `+`, `?` paths, nested, followed from the resource within 100,000 triples; the row shows the path in SPARQL syntax. Small rings and lines keep 4 points on the map next to a huge geometry.
- rinf-describe's shapes load on describe pages (#140): `rd:key`, named paths shared between files, key figures (`dash:KeyInfoRole`) as badges, `dash:LabelRole` titles, `rd:tab`, `rd:unit`, `rd:class`, `rd:hidden`, and `rd:over` + `rd:aggregate` summaries over linked resources. The most specific class's rows win, a deactivated `tts:key`/`rd:key` row turns off a superclass's row, and own shapes come before generated ones. Property shapes without `sh:path` are accepted when deactivated or naming a `dash:viewer`.
- Describe page rows with `sh:node` show their values as a table, with the node shape's property shapes as columns (#140).
- Describe pages (#140): a table says when its cells were not all read (`tableTruncated`); rinf-describe widgets get the values of the paths they name (`rd:begin`, `rd:end`, `rd:km`...) as `widget` and `params`, and a validity shows as "from … until …".
- Describe pages draw three rinf-describe widgets (#140): documents as cards with their file type (`rd:DocumentViewer`), a length as a bar against reference marks or a range on a scale (`rd:ScaleBarViewer`, `marks` and `scale` in the view), and concepts as a tree by their broader concepts (`rd:ConceptTreeViewer`). Rows of equal `sh:order` compute their sort key once.
- Describe pages draw rinf-describe facilities as yes/no tiles (`rd:FacilitiesViewer`) and the summary rows named in `rd:figures` as key figure tiles (`rd:KeyFiguresViewer`, `figures` in the view), also when those rows are hidden (#140).
- The map of a describe page is interactive (#140): with the web UI on, MapLibre GL JS 6.16.0 (BSD-3-Clause, served at `/$/ui/vendor/maplibre/`) shows the resource's geometries over OpenStreetMap tiles, every geometry in longitude/latitude whatever its CRS. Without the web UI or script, the drawing stays.
- The describe-page map has no base map by default, so the page fetches nothing from elsewhere; `--map-tiles` and `--map-attribution` name XYZ raster tiles to draw under it (#140). Describe pages send no `Referer`.
- Describe pages write railway locations (`rd:LrsLocationViewer`, `km 53+240`), draw gradient profiles as step charts (`rd:StepChartViewer`) and list a line's operational points in km order (`rd:LineStopsViewer`), draw a section's route (`rd:RouteDiagramViewer`) and what lies along it as a strip (`rd:AlongLineViewer`), and draw a line's profile with a lane per section column (`rd:LineProfileViewer`), and show where a kilometric post is on its line (`rd:LinePositionViewer`) (#140). Shown and hidden table columns are capped apart. Widgets get the rows they draw from (`rows`) and their literal settings (`settings`) in the view; hidden table columns are read for widgets and marked `hidden`.
- Describe pages sketch a platform edge against the TSI heights (`rd:PlatformViewer`) and a track end-on (`rd:CrossSectionViewer`), draw an operational point's tracks with their platforms and sidings (`rd:TrackLayoutViewer`) and the sections that meet there as spokes pointing where they go (`rd:ConnectionsViewer`), draw a linear element's net relations as a graph with navigability arrows (`rd:TopologyViewer`) and what is positioned on it at its offset (`rd:PositionedViewer`) (#140). Rows of one property for different `rd:class` each keep their own row.
- Describe pages put parameters that change over time on a time axis with today marked (`rd:ChangesViewer`) and draw small symbols beside values: flags, gauges, platform heights, running directions and energy supply colours (`rd:SymbolViewer`) (#140). Drawings leave out kms, offsets, lengths and geometries they cannot scale to finite numbers (1e308, INF). In the view, rows carry their `key`, and a widget names a row the page also shows by key instead of repeating it.
- Describe pages gather the parameters a resource marks `era:notApplicable` or `era:notYetAvailable` into one *Data status* row at the end of the overview (`rd:DataStatusViewer`) (#140).
- Describe pages match rinf-describe on its Luxembourg sample (#140): all 237 pages show the same groups and rows in the same order (none did before). Summaries over linked resources read as rinf-describe's: `count` counts the linked resources, a distinct count ends with `none (n)` for those without a value, and a range of only some of them ends with `(k of n)`. A row of the dataset's own shapes without a key is also known by its name, so a subclass's *Part of* replaces its superclass's, and rows of one property with their own keys each stay. An inherited row of a key the subclass's shape has is left out. `tripletrail shapes import-atlas --hidden-from` hides the facets too, so the rail pack's map shapes add no rows to describe pages; a superclass's shape hidden from a reader still lends its property shapes (an abstract asset shape kept off the map gives signals their owner facet).
- The *RINF parameters* tab (`rd:ParameterIndexViewer`, #140): every RINF parameter of the resource and of what it links to (its contact line system, ETCS...), by RINF index under its chapters, with units and the parameters marked not applicable, from ERA's ontology in the dataset. A resource that links to itself lists its parameters once, and the table stops at 1,000 parameters (`tableTruncated`).
- A describe page's map shows what is around the resource, muted (`rd:context`: the section of line a track is part of), also when the resource has no geometry of its own (#140). Widgets with nothing to draw are left out of the page.

### REST API

- `/{ds}/graphql` answers GraphQL queries (#144) over the REST API's datasets, from the `graphql` reader's shapes: per dataset a type, a field for one record by IRI and a connection (`first`, `after`, `filter`, `q`, `bbox`) for the list; references are objects of their dataset's type and embedded blank nodes nested types, read one batch per level the query follows; language strings as a `LangString` map. GET and POST (JSON or `application/graphql`), introspection. Limits per request: 16 levels, 10,000 fields, 500,000 values read over all fields and levels, and one timeout for the whole request. A class named like a GraphQL type (`Int`, `Query`, another class's `…Connection`) gets a type name with `_` added. Read only. Built with async-graphql 7.2 (MIT/Apache-2.0). `/$/ui/graphql/{ds}` is a playground (schema, editor, answer) on the built-in CodeMirror; a browser that opens the endpoint lands there, and `/{ds}/api/v1` links both.
- The REST API's OpenAPI definition is also at `/{ds}/api/openapi.yaml` (#143), and passes Spectral's OpenAPI rules without a warning: tags per dataset, a description per operation, a contact.
- The REST API embeds objects (#143): a key whose values have a node shape (`sh:node`, or its `sh:class`'s) gives a blank node, or an IRI that is no dataset's record, as an object with that shape's keys, two levels deep, with a scoped `@context` and an OpenAPI schema. Writes take such objects as new blank nodes, remove a replaced blank node with the blank nodes below it when nothing else links to them, and explain an `sh:node` violation key by key (`address.city`).
- Fixed: a REST write that removed a blank-node value in the default graph sent `DELETE WHERE` with a `FILTER`, which is not SPARQL, and failed.
- A REST API record as plain JSON (`f=json`) has an `ETag` of its own, apart from the JSON-LD one; `If-Match` takes either (#143).
- A REST API record has an `ETag`, and `PUT`, `PATCH` and `DELETE` with `If-Match` are refused (412) when the record changed since it was read (#143).
- The REST API writes records (#143): `POST /{ds}/api/v1/{dataset}` makes one (its IRI in `id`), `PUT …/{id}` replaces its keys, `PATCH` changes the keys in the body (`null` removes), `DELETE` removes it. The record as it would be is validated against its node shape in the dataset's own shapes first, and refused with 422 and `application/problem+json` naming the key, value, SHACL constraint and message. Writes are one SPARQL update under the caller's write rights; with a union default graph, values stay in the graph of the record's type triple. The OpenAPI definition has the writes.
- `/$/ui/api/{ds}` shows the REST API's OpenAPI definition in Swagger UI (5.34.0, Apache-2.0, built in; listed in NOTICE), where requests can be tried out; `/{ds}/api/v1` links to it (#143).
- The REST API takes its format from `Accept` when `f` isn't given, and CSV cells that a spreadsheet would read as a formula (`=`, `+`, `-`, `@` but not numbers) start with `'` (#143).
- The REST API's records come as GeoJSON (`f=geojson`, for datasets with a geometry) and CSV (`f=csv`, pages linked in the `Link` header) as well (#143).
- `q` on the REST API's records ignores the accents of Latin letters as well as case, as the full-text index does: `q=koln hbf` finds "Köln Hbf" (#143).
- `/{ds}/api` is a read-only JSON-LD REST API made from the shapes of the `rest-api` reader (#143): `/{ds}/api/v1` lists a dataset per node shape, `/{ds}/api/v1/{dataset}` pages its records with `?{key}=value`, `q` (label text) and `bbox` filters and `next` links, `/{ds}/api/v1/{dataset}/{id}` gives one record, and `/{ds}/api/openapi.json` is an OpenAPI 3.1 definition. Keys come from `tts:key`; `sh:maxCount 1` gives one value, references to other datasets carry their label, language strings are language maps, and the `@context` maps every key to its predicate so the records read back as their triples. `f=json` leaves the `@context` out.

### Maps (OGC API, tiles)

- The Map's first facet counts of a collection where a few features have no geometry are quick again (#946). Each facet's query tested every feature's geometry path to leave those out; on all of RINF, 14 of 408,033 running tracks without one made the running-track facets take 48 s. Up to 1,000 such features are now looked up once and left out by name. On Germany's RINF graph with one such track, the 130 facets take 7.9 instead of 24.3 s, the same as with none. The counts are unchanged.
- CQL2 `T_MEETS` and `T_METBY` take a date to end at the next midnight (#497), so a span of dates meets the day after it; before, a date ended at 23:59:59.999 and met nothing.
- OGC API features in JSON-FG 1.0 (#497): `Accept: application/vnd.ogc.fg+json` or `f=jsonfg` adds `conformsTo`, `featureType`, each feature's `time` from its `tts:time` values, and with another `crs` the geometry in it as `place` beside the CRS84 `geometry`.
- OGC API feature ids are short under a dataset's base IRI (#497): with one `--base-iri`, a feature's id is its IRI's local part (`s1`, at `…/items/s1`). The whole IRI still finds it.
- A CQL2 `IN` list of strings looks the strings up as terms when the property's values are strings, language-tagged strings or IRIs (#497). On the rail KG, 1,000 strings that match nothing take 0.56 s (was 5.0 s), and 500 matching plus 500 not 1.95 s (was 6.1 s). Otherwise the text of the collection's own values is compared, no longer that of every value of the path in the store. `CASEI(p) IN (…)` no longer keeps features whose value is a blank node.
- The OGC API Features definition (`/{ds}/ogc/api`) passes Spectral's OpenAPI rules without a warning (#138): a tag per collection, a description per operation, a contact. CI lints it, with the REST API's (#143).

- Map search (#139): the Map page's search box finds features by the words of their labels (full-text index, the last word as a prefix) and goes to the one chosen, showing its layer and opening its page. `/{ds}/tiles/search?q=` answers it.
- Colour by a range facet (#139): the Map page colours a collection by classes of a number, such as speed bands, from the property shape's new `tts:colorClasses` (`tts:upTo` and `rdfs:label` per class) or else five classes of equal width. Tiles with `color.{collection}={key}` of a range facet give each feature its highest number. Range facets show their unit from `qudt:hasUnit` (`unit` and `classes` in the facets answer).
- A dataset's own node shape for a class replaces the class's generated shape whatever its IRI (#139) when it is written for the readers (an `tts:` annotation, no `tts:onlyFor`; a plain constraint shape adds to the generated one), and keeps the generated shape's `tts:instances`: shapes written apart, such as the rinf-atlas shapes, no longer give each class twice on the map and in the OGC API. The map legend follows the node shapes' `sh:order`, then their titles, with classes not in the data last.
- Map facets skip the geometry test when every instance of the collection has a geometry (#139): with the rinf-atlas shapes, whose geometry is a feature's own or its section's, RINF's 120 running-track facets took 27 s and now take 3 s.
- Map draw order (#139): within areas, lines and points, a style draws classes with more instances first, so a few stations are no longer hidden under thousands of track sections. A node shape's `tts:drawOrder` (an integer, higher on top, default 0) sets it. The facets `query` returns each feature once, with one of its geometries, so its `LIMIT 1000` counts features.
- The web UI has a Map page (#139): `/$/ui/map/{ds}` draws a dataset's collections (those the `map` reader reads) over its vector tiles with MapLibre, each in its `tts:color` and from its `tts:minZoom`, over the `--map-tiles` base map if the server has one. A layer list turns collections on and off and greys those below their zoom; a click lists the features under the pointer with their labels, each linking to its describe page. The map opens on the collections' extents and keeps its position in the URL. `/{ds}/tiles/style.json` is the MapLibre style it draws, usable by other MapLibre clients.
- Generated shapes leave two kinds of classes off the map (#139), which drew features twice: GeoSPARQL and Simple Features classes (`geo:Geometry`), whose instances are other features' geometries, and umbrella classes whose every instance also has narrower types covering them (RINF's `era:InfrastructureElement`, `era:NetBasicReference`). The OGC API keeps them. On the RINF Luxembourg sample the map has 6 layers instead of 9. An umbrella class is one whose every read instance has another type and whose other types all have fewer instances, checked on the sample first and then over every instance of the class, so a sampled profile neither misses one (full RINF DE+FR hides `era:InfrastructureElement`) nor hides a class whose first instances happen to all have a narrower type.
- Map facets count only the features with a geometry (#139), the ones the map draws and the OGC API serves, so a filter's count equals what the GIS link returns (RINF operational points: 22,013 of 30,752). The facets answer also carries `query`, the filtered features as SPARQL with their geometry, and the Map page's *Query* button opens it in a new query tab. Map text search escapes `%` and `_` in the CQL2 of GIS links and folds text facets other than names.
- Text facets (#139): generated shapes give other string properties (names, codes too many to list) `tts:Facet-Text`. The Map page searches them with a *contains* box, tiles and facet counts take `{key}.text=…` (whatever its case), and the OGC API link writes it as `CASEI(key) LIKE CASEI('%…%')`. Boolean values read *yes* and *no*. Such properties are now also OGC API queryable filters.
- Colour by a facet (#139): the Map page draws a collection in a colour per value of one of its values facets, chosen under *Filter*, with a key of its 10 most frequent values. Tiles take `color.{collection}={key}` (`color={key}` on a collection's own tiles) and give each feature its value of that facet as `value`. Map links from a link with keys that are no facet drop them once the facets load, CQL2 links quote keys that are no plain identifier, and a link's keys can no longer write onto `Object.prototype` (`__proto__.min`).
- Shareable maps (#139): the Map page's link holds the hidden layers (`hide=`) and the filters (`{collection}.{key}=value`, `.min`, `.max`) next to the position, so a shared link opens the same view. A collection's filter panel opens its filtered features in the OGC API and copies their GeoJSON link for a GIS, the filters written as CQL2.
- Buttons in the web UI kept their text readable on hover: the hover took MatGUI's hover *text* colour as its background, dark on dark.
- Map facets (#139): `/{ds}/tiles/facets/{collection}` counts a collection's features per value of each `tts:Facet-Values` facet and gives the span of each `tts:Facet-Range` facet, each facet under the filters of the others, and tiles take the same filters (`{key}=value` and `{key}.min`/`{key}.max`, prefixed `{collection}.` on `all`). The Map page lists a collection's facets under *Filter*, with counts, and redraws the map as values are picked; facets with one value fold into *Same for all*. Facets are counted in parallel and without a second sort key: on RINF DE+FR running tracks (44 facets) 0.5 s instead of 2.3 s unfiltered, 0.8 to 1.7 s instead of 3 to 5 s under a filter.
- Maps draw OpenStreetMap's standard tiles under them by default, with their credit (Mathias's choice); `--map-tiles none` turns the base map off, and `--map-tiles` names other tiles. Describe pages send their origin (`strict-origin`) as `Referer`, as tile servers ask, instead of none.
- The Map page opens a feature's describe page in a panel beside the map (#139), fetched with the page's token so it works on datasets that need one; links to other resources open in the panel, *Open page* in a new tab. Cached tiles count their layer name twice, as it is held twice.
- OGC API – Features Part 3 (#138): `filter` with CQL2 text or JSON (`filter-lang`,
  `filter-crs`) on the items, and `/collections/{id}/queryables`. Comparisons, `LIKE`,
  `BETWEEN`, `IN`, `IS NULL`, `CASEI`, timestamps and dates, the `S_*` spatial and the
  `T_*` temporal functions (with `INTERVAL`); arithmetic and array functions are refused
  with `400`, as are filters over the
  limits (64 KiB, 64 levels deep, 200 predicates, 1,000 `IN` values, 1,000 vertices).
  A top-level `IN` of strings is read once as a join with a `VALUES` table (on 40,000
  features, 1,000 strings: 0.5 s instead of 4.4 s).
- OGC API and tiles after a write (#475): the collections made before the write answer while
  new ones are made in the background, so a dataset without shapes no longer pays about 2 s
  (on the rail KG) for the next request after every write. A shapes change still applies at once.
- OGC API – Features collection extents (#138): `extent.spatial` (the box around the
  geometries, reprojected to CRS84) and `extent.temporal` (the span of the `tts:time` values), made in the
  background per data version (until a new fill is done, the last finished one is answered),
  and shown on the collection's HTML page. With them the OGC
  test suite runs its `bbox` tests too: 567 passed, none failed.
- OGC API – Features `datetime` (#138): an instant or an interval filters the items on the
  property shapes marked with the new `tts:time` (`tts:Time-Instant`, or `tts:Time-Start` and
  `tts:Time-End`); a date covers its day. Error replies under `/{ds}/ogc` carry `Vary: Accept`,
  and the HTML sketch leaves polygon holes empty.
- OGC API – Features passes the OGC conformance test suite (Team Engine, ets-ogcapi-features10:
  339 tests passed, none failed; the 8 skipped need the optional `numberMatched` and collection
  extents). For it: query parameters are declared `style: form, explode: false` in the
  OpenAPI definition, HTML links are typed `text/html`, and a feature id whose slashes are
  not percent-encoded is accepted.
- OGC API – Features HTML pages (#138): every resource as HTML for `f=html` or for a
  browser (`Accept` with HTML before JSON), made from the JSON document: landing page,
  conformance, API, collections, and items and features with a table of their properties
  and an SVG sketch of their geometries. The JSON documents link their HTML form
  (`rel=alternate`).
- OGC API – Features property filters (#138): `…/items?key=value` on the properties the
  shapes mark with `tts:facet`, listed in the OpenAPI definition.
- OGC API – Features Part 2 (#138): `crs` and `bbox-crs` with CRS84, EPSG:4326 and EPSG:3857,
  `Content-Crs` on items and features, and `crs` / `storageCrs` on the collections.
- Vector tiles per dataset at `/{ds}/tiles/{collection|all}/{z}/{x}/{y}.mvt` (#138): a layer
  per collection the `map` reader reads, from `tts:minZoom` on, each feature with its IRI,
  cached in memory (256 MiB) until the next write or shapes change.
  Layers that share a geometry path come from one query, run on up to four threads, and
  lines and polygons are simplified to a tile unit below zoom 14 (#458).
- OGC API – Features Part 1 per dataset at `/{ds}/ogc` (#138): landing page, conformance,
  an OpenAPI 3.0 definition, collections from the shapes the `ogc-features` reader reads,
  items as GeoJSON with `bbox`, `limit`, `offset` and next links, and single features by
  their percent-encoded IRI. A feature with several geometry values gets the most detailed
  one (`geometries=all`: a `GeometryCollection` of them all).

### Endpoint

- Map tiles, `bbox` reads and search areas read a geometry path made of alternatives (`A|B`, as RINF's shapes give the tracks and points) as a union of them, each next to the window's test, so the spatial index serves each one. Before, every instance's geometry was tested. A cold `all` tile of RINF Germany now takes 0 to 0.65 s instead of about 1.7 s at any zoom, with the same bytes (#947).
- `shapes import-atlas` writes the summary of a view's requirement checks (such as RINF Atlas's "meets every TEN-T requirement") so that each check is evaluated once per feature, and features none of the checks applies to are left out first. A section's checks look at its parts once per result. On RINF Germany the summary takes 1.2 s for the running tracks (was 4.6 s) and 1.6 s for the sections of line (was 2.4 s), with the same values. On all of RINF it reached the 10 s cap (#945).
- Computed facets (`tts:select`): a facet's value from a SPARQL pattern instead of a path, which the Map page counts, filters on and colours by; one whose query fails comes without values instead of failing the others, gets at most 10 seconds (so do counts and tiles filtered or coloured by it), and after a timeout is not counted again until the data or shapes change. The shape check refuses a pattern that does not parse, binds no `?value` or calls an outside `SERVICE`. `shapes import-atlas` turns RINF Atlas's view requirement checks (TEN-T, ERTMS, electrification) into computed facets of the checked classes and their sections (#148).
- Map views (`tts:MapView`): a named lens on the map, picked from a **View** list above the Map page's layers, with the classes it shows (`tts:showsClass`), the filters it sets (`tts:filter`) and the facet it colours by (`tts:colorFacet`) and the facets its filter panel lists first (`tts:listsFacets`); the link keeps it as `view={key}`. `tiles/style.json` lists them in `metadata."tripletrail:views"`, for the collections the caller sees. `shapes import-atlas` reads RINF Atlas's `views/` as map views, listing a view's group facet (`atlas:groupBy`) and parameters first (#148).
- `tts:colorBy` on a facet (a number): the Map page's "Colour by" lists such facets first, lowest first, and `tiles/facets/{collection}` answers it as `colorBy`. `shapes import-atlas` writes RINF Atlas's `atlas:colorBy` this way (#148).
- `shapes import-atlas` writes a facet's `atlas:unit` (a QUDT unit's local name) as `qudt:hasUnit`, so the map shows it with the facet's values, and a node shape's `atlas:order` as its `sh:order`, its place in the map's legend (#148).
- The boxes of `tts:lineBetween` lines are read in the background, one read per dataset, view and way at a time, so no request waits for them (a window builds every line until they are read), and those kept are capped at 128 MB, least recently used first (#148).
- Map tiles, `bbox` and search areas on `tts:lineBetween` ways build only the lines whose box meets the window, from the lines' boxes kept per store generation, and a page of features builds only its own lines (#148). On 100,000 sections of line, a zoom-10 tile went from 1.4 s to under 0.1 s and a page of OGC items or REST GeoJSON from about 1 s to 0.05 s.
- A line between two features (#148): a geometry way with `tts:lineBetween ( A B )` gives the instances without a value on the first `sh:path` way the straight line between the geometries at the end of the two paths, in the map's tiles, OGC API Features, the REST API and search. `shapes import-atlas` writes `atlas:lineBetween` this way, so RINF sections of line without a geometry are drawn between their operational points.
- `tripletrail shapes import-atlas FOLDER --out DIR [--hidden-from READER] [--prefix P]` writes RINF Atlas shapes (`atlas:` annotations) as a shape set in `tts:` terms, one file per node shape, and counts on standard error what TripleTrail has no reader for (#148).
- "View as" (#205) now also applies to the graph explorer and the top bar's search box: they send the view-as headers like the query page and the map, so they show the chosen caller's view rather than the admin's.
- The conformance runner runs the W3C RDF 1.1 Semantics tests (#224, `--suite rdf11-mt`): under RDFS it closes the action with TripleTrail's RDFS rules and checks that the result graph maps into the closure, with literals of a recognized datatype compared by value, or that the action is inconsistent (an ill-typed literal, or a literal outside the datatype of its property's range). 36 of 39 approved tests pass; the 3 that need the container membership axioms fail, as those are left out like in Jena's default RDFS rules. 9 tests the working group never classified are not run.
- `/.well-known/dcat`: a DCAT-AP catalog of the datasets for data portals such as data.europa.eu (#141). Each dataset has a distribution for its SPARQL endpoint and one for its N-Quads dump, and its endpoint is a `dcat:DataService`. `--catalog FILE` adds titles, descriptions, publisher, licence and keywords from a Turtle file whose relative IRIs are the server's own (`<#catalog>`, `<kg/void#dataset>`, or an alias's). Each caller sees only the datasets it may list.
- `OPTIONAL { SERVICE ?endpoint { … } ?s ex:p ?o }`, a SERVICE with more patterns in its group, is evaluated once per row of the patterns that bind `?endpoint` as well, as Fuseki does; before, only a SERVICE alone in its OPTIONAL group was.
- `OPTIONAL { SERVICE ?endpoint { … } }` after the patterns that bind `?endpoint` calls each endpoint once per row, and keeps the rows it has no answer for, as Fuseki does (follow-up to #224); before, it failed with an unbound endpoint.
- `SERVICE ?endpoint` after the patterns that bind `?endpoint` calls each endpoint they find, once per row, as Fuseki does (#224); before, the endpoint variable was always unbound there and the query failed, unless a `LATERAL` bound it. The service description describes the built-in SERVICEs (`pgr`, `st`, `path`, `window`) as supporting SPARQL 1.1 Query. The conformance runner now runs the W3C Service Description suite (3 of 3 pass) and the 6 Federated Query tests with mock endpoints (all 10 of the suite pass), each against a `tripletrail serve` of its own; graphs named by server path (4 Graph Store Protocol tests) stay not run, as Fuseki doesn't serve them.
- Reviewed access changes (#207, TripleTrail Enterprise): with `"review": true` in the auth configuration, a policy written or removed, anonymous access, a restore of the access history and a key for an admin are proposed (`202`) and made when a second admin approves them: `GET /$/access/proposals`, `POST /$/access/proposals/{n}/approve` or `…/reject`. Nobody approves their own, the built-in `--admin-token` neither proposes nor approves, and no access change is accepted under `X-TripleTrail-View-As`; the access history names both. The audit log names the admin behind a view-as request, with `viewAs` for whom they viewed as.
- `tripletrail audit report FILE` (#207, TripleTrail Enterprise): who did what, from the audit log, by agent and dataset: changes done, refused and failed, reads, quads added and removed per graph, how each agent signed in and from where; `--since`, `--until` (UTC), `--agent`, `--dataset` and `--json`. It checks the chain, and when it is not whole says so and exits 1.
- `--audit-syslog udp://HOST:PORT` or `tcp://HOST:PORT` (#207, TripleTrail Enterprise) sends each audit line to a syslog collector as an RFC 5424 message, from a queue so that requests never wait on it; lines it cannot send are counted in `tripletrail_audit_syslog_dropped_total`, and the file keeps them all.
- The audit log (#207) says what each change did to each graph: `graphs` with the quads added and removed per graph, and the totals; a bulk load, whose quads are not counted, has `"uncounted": true`. `--audit-reads` (`TRIPLETRAIL_AUDIT_READS`) also logs queries and other reads of a dataset, by agent and query hash.
- Audit log (#207, TripleTrail Enterprise): `tripletrail serve --audit-log FILE` appends a JSON line for each change and admin call, and each refused attempt at one: who (agent, groups, how they signed in, address), when, the dataset, path and graph, the outcome, the body size and the update's text hash (not its text). Lines are chained by SHA-256 hashes, so a removed, changed or moved line shows, and `tripletrail audit verify FILE` checks the chain. A restart goes on with it; a line cut off by a crash is ended and marked. Written before the answer is sent, whatever the licence says.
- The access explain page takes a single sign-on token (#198, TripleTrail Enterprise): `GET /$/access/datasets/{ds}/explain` with the header `X-TripleTrail-Explain-Token` explains the token's bearer, and `token.groupClaims` names the claim each group came from; `/$/sso`'s `signedIn` has `groupClaims` too.
- Browser sign-in to the web UI with OIDC (#198, TripleTrail Enterprise): an `auth.oidc` issuer with a `browser` client (`clientId`, `clientSecret`, `redirectUri`) lets people sign in with the provider. A browser opening the UI without credentials is sent to sign in; the server runs the authorization code flow with PKCE, exchanges the code itself, checks the ID token (and its nonce) and keeps a session, which the browser holds as an `HttpOnly`, `SameSite=Lax` cookie. Changes with a session must come from the server's own origin (CSRF). `GET /$/sso` lists the sign-ins and who is signed in, `POST /$/sso/logout` signs out; the UI's key button shows both. See [signing in with a browser](docs/server.md#signing-in-with-a-browser).
- Single sign-on with OIDC (#198, TripleTrail Enterprise, `sso` in a licence): `auth.oidc` in `--auth-config` lists the identity providers trusted (Keycloak, Entra ID, Okta, …), and a JWT sent as `Authorization: Bearer` is checked against the issuer's published keys (RS/PS/ES/EdDSA; `none` and `HS…` refused), its expiry and its audience. Claims become the caller's agent (a template such as `https://example.org/people/{preferred_username}`) and groups (claim paths such as `realm_access.roles`, renamed with `groupNames`; the server's own `tripletrail:` groups only through it). A refused token is a 401 with the reason; without a licence covering `sso`, tokens are refused while keys and passwords keep working. The open build does not start with `auth.oidc`. See [single sign-on](docs/server.md#single-sign-on-oidc).
- An update from a caller who may read only some graphs may call the `st:`, window, `path` and `pgr` services (#203), which were refused there: their sub-selects read the graphs of the update's `WHERE`. The operations of one update that call a service must read the same graphs. An update under row rules that calls a SERVICE is now refused (400), as a query is: its sub-select read rows the rules hide.
- GeoSPARQL relation triples (`?a geo:sfWithin ?b`) in the sub-select of a `st:`, window, `pgr` or `path` SERVICE are answered (#857): the spatial rewrite skipped every SERVICE, so they found nothing there, and spatial FILTERs in them ran without the index. For callers limited to some graphs the sub-selects are rewritten from the index of their graphs.
- With `--union-default-graph`, the `st:`, `window` and `pgr` services read the union of all graphs, as the query around them does (#861): a named network (`pgr:network`) stored in a named graph was not found ("no pgr:edgeQuery for network"), and the services' sub-selects read only the stored default graph. A SERVICE inside a stored `pgr:edgeQuery`, which nothing answers there, is a 400 instead of a 500.
- `/$/metrics` counts the queries that ran into a budget (#189): `tripletrail_budget_trips_total` by dataset and `budget`, `memory` (stopped by `--query-memory`), `rows` (refused past `max-rows`) or `partial` (cut there with `partial=true`). A query stopped by the memory limit is no longer counted in `tripletrail_timeouts_total`, nor is any other 503 (a read-only dataset, a damaged file). The Grafana dashboard's timeouts panel shows the trips too.
- A wrong parameter of one of TripleTrail's own services (`SERVICE <http://w3id.org/tripletrail/path>`, `pgr`, `window`, `st`), such as `path:exceptPredicate` with `path:predicate`, is answered 400 with the reason instead of 500.
- OpenTelemetry traces (#220): `--otlp-endpoint` (`OTEL_EXPORTER_OTLP_ENDPOINT`) sends a span per request, with child spans `sparql.prepare`, `sparql.evaluate`, `sparql.update` and `http.send`, to an OTLP collector over HTTP with JSON. A W3C `traceparent` joins the caller's trace and its sampling; `--otlp-sample`, `--otlp-headers` (`OTEL_EXPORTER_OTLP_HEADERS`) and `--otlp-service-name` (`OTEL_SERVICE_NAME`). Written without the OpenTelemetry SDK (no new dependency); feature `otel`, on by default.
- An access-history restore to a version that does not have a current policy file with row rules is a change of row-level policies, which needs a licence covering `row-policies` (#818 follow-up): the restored configuration may stop naming the file.
- Users with passwords, as on Fuseki (#825): `auth.users` in `--auth-config` sign in with HTTP
  Basic. Passwords are stored as PBKDF2-HMAC-SHA256 hashes (`tripletrail hash-password`) or
  Shiro's `$shiro1$` hashes, and `tripletrail import-shiro shiro.ini` converts a Fuseki
  `shiro.ini`. A 401 also asks for Basic when users exist.
- Row-level policies (`sg:visibleIf`, `sg:hideProperties`, `sg:editableIf`, #202) are now a TripleTrail Enterprise feature (#818). The open engine keeps the row filter and a `RowCompiler` hook; compiling and judging row rules moved to `tripletrail_enterprise::rows`. The open build refuses policy files with row rules (fail closed), and a library query under row rules without the compiler is refused. The enterprise build always enforces them, even with a lapsed licence or none; only changing a policy file that has row rules (a policy write, removal or history restore) needs a licence covering `row-policies` (403 otherwise). `/$/license` has `rowPolicies` and the start log warns. Their tests run in a new CI step with `--features enterprise`; guide examples of enterprise features are marked `<!-- test: enterprise … -->`.
- A shape pack installs from a git tag (#148): `PUT /$/datasets/{name}/shapes/pack` with `{"git": {"url", "tag", "path", "tokenFile"…}}` reads the pack's `.ttl` files from that tag (or a `ref`), named after the repository and versioned by the tag unless `name` and `version` are given, with the commit in its `source` and as `tts:commit`. With access control, installing from git needs `tripletrail:admin`, as a git binding does; a dataset's admins install a pack's files. A pack write that stops between its renames no longer loses the installed pack.
- `tripletrail serve --pack [NAME=]DIR` (#148) installs a shape pack from a folder as the dataset opens (named by its `pack.json`, else the folder's name and version `local`), and leaves a release that is installed already as it is.
- A check before a shape pack upgrade (#148): `PUT /$/datasets/{name}/shapes/pack?dry=true` installs nothing and answers what the release would do: its errors and the own set's, the shapes it adds, drops and changes against the installed release, the own set's overrides that go on changing a pack shape and those that would stand alone (`orphaned`), and its shapes for classes the data has no instances of (`noData`). `tripletrail shapes check --pack DIR [--installed DIR] [--own DIR] [--data FILE…]` makes the same check on folders, as text or `--json`, and exits 1 on errors (and with `--strict` on an orphaned override).
- Shape packs (#148): `PUT /$/datasets/{name}/shapes/pack` installs a set of shapes written for a domain (`name`, `version`, `files`, optional `source`) as a layer between the generated shapes and the dataset's own set, so generated < pack < own. `GET` shows it, `DELETE` removes it; a new version keeps the own set's overrides. `TripleTrail-Shapes` names it (`pack rail@1.0; local; version=3`), the shapes' SPARQL dataset has it in `urn:tripletrail:shapes:pack` (`tts:pack`, `tts:packVersion`), `customise` starts from the generated shapes with the pack on top, and snapshots, store backups and swaps carry it.
- A JavaScript client in `clients/js` (#223), for browsers and Node 18+, over `fetch` and with no dependencies: `select`, `ask`, `construct` and `query` (with the protocol's dataset, timeout, row budget and `partial`), `update` (with `using-graph-uri`), the Graph Store Protocol, and the admin API (ping, ready, server, datasets, create and delete, stats); `TripleTrailError` with the status and message; `toValue`/`toValues` for plain values; TypeScript types. Tested against a running server in CI, with the user guide's example (chapter 10). Not on npm yet. For pages on another origin, `--cors` now also allows the `X-API-Key` request header and exposes `X-Result-Incomplete`, `X-Cache` and `X-Truncated`.
- `COPY DEFAULT TO <g>` and `MOVE DEFAULT TO <g>` no longer lose `<g>`'s own triples when the default graph is a union that includes `<g>` (#782): with `--union-default-graph`, for a caller that reads only some graphs, or with `using-graph-uri` naming `<g>`. The source is read as it was before the request, on both stores; `<g>` ends up holding the whole union.
- With `--union-default-graph`, `COPY`, `MOVE` and `ADD DEFAULT TO <g>` take the stored default graph, as Fuseki does under `tdb2:unionDefaultGraph`, instead of the union (#782 follow-up). An `INSERT … WHERE { ?s ?p ?o }` written by hand still reads the union: the parser gives these operations variables no query can name (vendored spargebra patch 10). `USING <urn:x-arq:DefaultGraph>` in an update names the stored default graph, as in Jena. Where the default graph of a copy does include `<g>` (a caller that reads only some graphs, `USING <g>`), the drop of `<g>` is left out instead of being rewritten.
- Row rules checked against an independent evaluator (#208): random policies from the SHACL subset (`sg:visibleIf` and `sg:hideProperties`, with class, node, subjects-of and objects-of targets or none, and eight kinds of constraints) are judged by the engine and by a small evaluator in the test; queries under the rules must answer as a store holding only what the evaluator shows, also after random inserts and deletes, which bring the hidden set up to date incrementally. 400 seeded inputs in CI (`tests/row_filter.rs`, 9,000 more run locally), and in the `graph_grants` fuzz target. A test that breaks the incremental path fails it. Documented: a literal target is never hidden.
- Write tests for graph grants (#208): `MOVE`, `COPY`, `ADD`, `DROP`, `CLEAR`, `CREATE` and `LOAD` (also `SILENT`) under a write grant: a source the caller cannot read copies nothing, and an update that would change a graph it may not write is refused whole, nothing applied. Policies swapped through `/$/access` while two clients write: every update writing two graphs lands in both or neither, as its answer says, and none passes once the narrower policy is back.
- pgRouting under named graph grants (#203): `SERVICE <http://w3id.org/tripletrail/pgr>` builds its network (and reads its points, restrictions and `pgr:edgeQuery`) from the caller's readable graphs, cached apart for each set of graphs. `pgr:shapes`, `pgr:vehicle`, `pgr:compatibilityShapes` and `pgr:shaclRules` are refused for such callers.
- Path search under named graph grants (#203): `SERVICE <http://w3id.org/tripletrail/path>` follows only the edges of the caller's readable graphs (its default graphs, a `path:graph` it may read, or the edge sub-select on its dataset); `path:graph` on a graph it may not read finds no edges.
- The `st:` and window services under named graph grants (#203): a caller who reads only some graphs may call them, and their sub-selects read the graphs the query reads (its readable graphs, narrowed by `FROM`). Other services, one service inside another, and services in explain and updates are still refused for such callers. A new leak test compares the answers with a server that holds the readable graph only.
- Full-text search under access limits (#203): `tt:search`, `text:query` and the map search (`/{ds}/tiles/search`) answer callers who may read only some graphs, or under row rules, instead of 403. They search an index of what the caller can read alone, so hits, scores and limits are those of a store holding only that data; such indexes are kept per view and patched after writes like the full one. A query with a protocol dataset searches its graphs. Side fixes: the matches of a search (and other result tables) are read when the default graph is one named graph, and under row rules. Differential tests on random data, before and after writes, against an engine holding only the visible data; the two-server leak test asks the searches too. User guide, chapter 12: a search under row rules. Each view's index has a slot of its own: searches of one view wait for its one build or patch and share it, other searches go on, and a build stops with the query's timeout (a caller could ask for a new view with each protocol dataset), as does a search waiting for it. Tests: a build asks its stop and ends with its error; 8 searches at once of a view after a write do one patch and no build.
- Row rules in the `access` benchmark (#204): a `sg:visibleIf` shape hiding about 10% of the net elements costs 1.04 to 1.3 times a store holding only the rows it shows. A property hidden everywhere (`sg:hideProperties` without targets) now counts as absent: its estimate is 0, a basic graph pattern with it is empty and a scan with it fixed reads nothing. A query joining such a property took 11.2 ms against 0.1 ms in that store, now 0.1 ms. The same holds for a subject or object hidden everywhere. Test: such terms match nothing and are estimated so, a property hidden on some subjects only keeps its estimate.
- A Grafana dashboard for `/$/metrics` (#220): `deploy/grafana/tripletrail.json`, with requests, errors, latency percentiles, timeouts, limits, cache and memory per dataset. A test checks that every metric and label it reads is exported.
- User guide, chapter 12: a tested section on row rules (`sg:visibleIf`, `sg:editableIf`, refused writes, the access explain page).
- Writes under row rules judge only the resources they change (#700): the checks after the write and of `sg:editableIf` (before and after) no longer compile the rules over the whole store, under the writer lock, three times per write. A one-triple `INSERT DATA` with a `sg:visibleIf` and a `sg:editableIf` rule on 200,000 resources took 948 ms, now 4.8 ms. Differential test: on random data, the verdicts on some resources equal those of compiling all, also for shapes that read beyond the resource.
- Reads under row rules no longer sort and hash the hidden set on every query (#708): a row filter keeps its fingerprint once made, and the spatial index view is looked up only when the query has a spatial filter. A point read with a rule hiding 10,000 of 200,000 resources took 252 µs, now 20 µs, the same as without rules.
- More than four keep-alive connections opened at once are all served (#690): the vendored tiny_http queued them behind the first four, each held until its client closed it, so pooled clients hung. A patched check in `TaskPool::spawn` (vendor/tiny_http/TRIPLETRAIL.md). Test: 16 connections at once, all answered.
- Row rules (#202) are brought up to date after a write instead of compiled anew: the store logs the resources and predicates each commit touched (`Store::touched_between`), and only those are judged again when every shape is local and `rdfs:subClassOf` did not change. The first restricted query after a write took 440 ms for rules on 200,000 resources, now 2 to 4 ms. Differential test: after random writes, the filter brought up to date equals one compiled anew.
- Access explain (#202): `GET /$/access/datasets/{ds}/explain?agent=&groups=` gives a caller's access, the policies that apply and the row rules in force; `resource=` tells whether that IRI is visible and which shapes hide it, its hidden properties and what keeps it from being edited; `query=` lists the query's triple patterns with matches and visible matches (`Engine::explain_resource`, `Engine::query_patterns`).
- `sg:editableIf <shape>` (#202, proposed sparql-guard term): visible resources a writer may not change unless they conform to the shape, before and after the write; it hides nothing from reads. Applies to SPARQL updates, Graph Store and RDF4J writes under row rules.
- RDF4J API writes under row rules (#202): statement `POST`/`PUT`/`DELETE`, SPARQL updates and transactions from a caller with row rules who may write the whole dataset, with the checks of SPARQL updates under row rules; `PUT` removes only what the caller sees, and transaction `QUERY`/`GET`/`SIZE` read the caller's view.
- Graph Store Protocol writes under row rules (#202): `PUT`, `POST` and `DELETE` of one graph by a caller with row rules who may write, with the checks of SPARQL updates under row rules (`Engine::write_graph_rows`); `PUT` and `DELETE` remove only the quads the caller sees, and a graph with nothing visible in it is absent.
- SPARQL updates under row rules (#202): a caller with row rules who may write updates only what it sees. The `WHERE` matches the visible rows, deleting hidden quads changes nothing, and writing about or linking to a hidden resource, a hidden property, or an update that would move a touched resource out of the caller's view, is refused with 403 and rolled back. Only `INSERT DATA`, `DELETE DATA` and `DELETE`/`INSERT … WHERE` are taken from such callers. Checked inside the store's write transaction, against the rules compiled on the view before and after.
- `CLEAR`/`DROP` of a graph that does not exist and `CREATE` of one that exists, without `SILENT`, answer 400 Bad Request (as Fuseki does) instead of 500.
- Row rules (#202) apply to the describe page (HTML and `format=view`) and to `explain`: the page reads the view without what the rules hide, with shapes generated from it; explain answers the row count alone. Differential test against a server holding only the visible rows.
- Spatial queries under row rules (#202) use the spatial index again: the rewrite reads a view of the index holding only the geometries visible quads point to (kept per store version, graphs and filter), and evaluates its own side queries on the filtered view. Tiles, `bbox` and spatial joins for such callers no longer check every geometry. Differential test against a store holding only the visible rows, with the rewrite asserted to run.
- Row rules (#202) apply to OGC API Features and vector tiles: collections, queryables, extents, items and tiles are made from the view without what the rules hide (the dataset profile and generated shapes too, `Engine::dataset_profile_of`), cached per rules. Differential test: a contractor gets the same OGC and tile answers as from a server holding only the rows it may see.
- Row rules (#202) apply to the RDF4J API's reads too: queries, `statements`, `size` and `contexts` answer from the view without what the rules hide; its writes answer 403.
- Row rules (#202) now also apply to RDF descriptions (`describe`, Linked Data) and Graph Store Protocol reads, which read one view of the store without what the rules hide (a hidden resource or a graph with nothing visible is not found); compiling the rules stops with the query's timeout.
- Row rules of sparql-guard policies (#202), for SPARQL queries: `sg:visibleIf` (with `sg:hideReferences`), `sg:hideProperties` and `sg:requestingAgent` are compiled to a set of hidden resources, predicates and (subject, predicate) pairs, and every quad scan of the caller's query drops what they hide, so aggregates, `OPTIONAL`, `EXISTS` and `*`/`+` paths see only visible rows. Shapes outside the spec's SHACL subset, or recursive, make the policy file fail to load. Other services answer 403 to callers with row rules for now. Differential test: 400 random datasets and queries answer on the filtered view as on a store without the hidden quads.
- An answer after which the server closes the connection (the client sent `Connection: close`, HTTP/1.0 without keep-alive, or a body was left unread) now says `Connection: close` (#558). tiny_http closed such connections without the header, so clients pooling connections (Python `http.client`, `requests`) sent their next request on the closed socket and lost it: half of the small updates of a client sending `Connection: close` failed.
- Access change history (#205): every change through `/$/access` is kept as a version of the configuration and policy files in `.access-history/` (who, when, what; last 100), with `GET /$/access/history`, `GET /$/access/history/{n}` (with the version before it and the files as they are now, key hashes cut to 8 digits) and `POST /$/access/history/{n}/restore` (keeps the current API keys; files changed by hand since the last version are kept first, as "Changed outside the access pages"). The Access page lists the versions, shows a line diff and restores one.
- "View as" (#205): a server admin sending `X-TripleTrail-View-As` (agent IRI or `anonymous`) and `X-TripleTrail-View-As-Groups` runs the request with exactly that caller's access; others get 403. The Access page opens the query page as someone else, with a banner; the query page now sends the UI's admin token.
- API keys from the Access page (#205, part 3): `POST /$/access/keys` creates a random key, shown once, and stores only its hash in the configuration; `DELETE /$/access/keys/{id}` revokes one; `PUT /$/access/anonymous` switches anonymous access. The page lists when each key was last used (since start), creates and revokes keys, and has the anonymous switch.
- Access page in the UI (#205, part 2): `/$/ui/access` shows the datasets (warning about closed ones), API keys and groups, and edits a dataset's graph access matrix (graphs by policies, cells none / read / write, with a prefix bulk grant) through the access admin API. A new policy file now gets the `sg:` prefix after its opening comment lines; a change to a dataset that is neither attached nor configured answers 404 (a typo no longer creates a file and turns policies on); the configuration and policy files are written to a temporary file and renamed; removing a policy takes its trailing comment; an escaped `\#` in a local name is no comment.
- Access admin API (#205, part 1): `/$/access` shows server admins each dataset's policies, the API keys (without hashes) and the groups in use, lists a dataset's named graphs with counts and labels, and writes or removes one policy in a dataset's Turtle policy file, keeping comments and other policies; a dataset without policies of its own gets its own file, seeded from the default policies.
- Differential tests for updates under graph grants (#208): random updates (INSERT/DELETE DATA, DELETE/INSERT WHERE with WITH and USING, DELETE WHERE, CLEAR, DROP, ADD, COPY, MOVE, sequences) by a caller with random read and write grants must be refused exactly when they are on a store holding only those graphs, change the granted graphs as they change that store, never change another graph, and change nothing when refused. 400 inputs run with the tests (20,000 pass); the `graph_grants` fuzz target runs it too.
- Differential tests for named graph grants (#208): random datasets (triples repeated across the default graph and four named graphs), grants and queries (paths including `*` and `+`, OPTIONAL, MINUS, EXISTS, UNION, GRAPH, FROM, FROM NAMED, aggregates, ASK, CONSTRUCT); a caller limited to some graphs must get the same answers from the store as from a store holding only those graphs. 400 inputs run with the tests (`GRANTS_INPUTS` for more; 30,000 pass), and the new `graph_grants` fuzz target runs the same check.
- Faster joins under partial graph grants (#204): a lookup by subject or object reads all graphs in one seek and drops the copies of graphs not granted, instead of one seek per granted graph. Against a store holding only the granted graphs, a half grant now costs 1.05 to 1.7 times (was up to 3.6) in the `access` benchmark.
- Graph grants cost nothing when they cover the store (#204): a caller granted every graph that holds data ran queries 2.5 to 4 times slower than no access control, because its graphs were merged graph by graph. Such a grant is now read as the union, in one scan (ratios 0.88 to 1.03 in the new `access` benchmark of `tripletrail-bench`).
- Leak tests compare headers too (#208): the content type, `Link`, `X-Truncated`, whether `X-Cache` is sent and the `ETag`, with tiles compared byte for byte and queries also sent by POST. This found that the describe `ETag` of a caller limited to some graphs hashed the store's blank node labels, which differ with what else the store holds; they are now left out of the hash.
- Leak tests for named graph grants (#208): `tests/leaks.rs` asks two servers, one holding hidden graphs and one without them, about 170 requests (twice, the second time from the caches) as a caller limited to one graph (queries, explain and RDF4J queries, the Graph Store Protocol, describe, VoID, listings, OGC API Features, tiles and workspace samples), with and without a union default graph, and fails on any answer that differs.
- Workspace samples under named graph grants (#203, part 8): a caller who reads only some graphs of a dataset can sample it into a workspace, from those graphs only; an overlay of it is refused (403), since it would share every graph.
- RDF4J and dataset listings under named graph grants (#203, part 7): a caller who reads only some graphs gets the RDF4J API's reads (queries, statements, contexts, size, namespaces) from those graphs, and 403 for its writes and transactions; `/$/datasets`, `/.well-known/void` and the RDF4J repository list now name such a dataset, without its counts.
- No write signal under named graph grants (#203, part 6): for a caller who reads only some graphs, the `ETag` of a description is a hash of what it is shown, not the store's write generation, and query answers carry no `X-Cache` header, so a write to graphs it may not read no longer shows.
- Generated shapes under named graph grants (#203, part 5): for a caller who reads only some graphs, the OGC API collections, `/queryables`, filter parameters, `/api` and tile layers come from a profile of those graphs only (`Engine::dataset_profile_in`), so a class or property that is only in other graphs no longer shows. The profile is kept per set of grants until the next write.
- OGC API Features and vector tiles under named graph grants (#203, part 4): a caller who reads only some graphs sees the collections with features in them, and features, extents and tiles from those graphs only. The visible collections, extents and tiles are cached per set of grants.
- Explain and VoID under named graph grants (#203, part 3): `Engine::explain_readable` evaluates on the caller's readable graphs and answers the row count alone (the plan would tell what other graphs hold); `/{ds}/void` lists only the readable graphs' subsets.
- The spatial index under named graph grants (#203, part 2): a caller who reads only some graphs gets the spatial rewrite again, on a view of the index holding only the geometries of those graphs (`SpatialIndex::retain`), with the rewrite's own queries on the caller's dataset. Views are kept per set of grants until the next write. The `ETag` of a description also names the resource, so a tag of one resource no longer answers 304 for another.
- Readers under named graph grants (#203, part 1): describe, Linked Data and the service description now serve a caller who reads only some graphs, keeping to them. A resource that is only in other graphs answers 404, the `ETag` of a description includes the caller's view, and the service description lists only the readable graphs. `ReadableGraphs::fingerprint()` is the key that caches of such reads take.
- Named graph write access (#201): `sg:writeGraph <g>` lets a caller write only those graphs (and read them). An update that may change another graph is refused with 403 before anything is applied (`UpdateOptions::writable`); so are templates with `GRAPH ?g` and `CLEAR`/`DROP` of `NAMED` or `ALL`. The `WHERE` of an update by a caller that reads only some graphs is narrowed to them (`UpdateOptions::readable`). Graph Store writes must name a writable graph.
- Named graph read access (#201): a sparql-guard policy with `sg:readGraph <g>` lets a caller read only those graphs of a dataset (`<urn:x-arq:DefaultGraph>` for the default graph). The engine evaluates such a caller's queries on a dataset narrowed to the readable graphs (`QueryOptions::readable`): without `FROM` the default graph is their union and the named graphs are those graphs, `FROM`/`FROM NAMED` and the protocol's dataset only narrow, and other graphs look empty to `GRAPH ?g`, paths and the Graph Store Protocol (404). `SERVICE` is refused and the spatial rewrite left out for them, and the other services (the service description, describe, explain, Linked Data, OGC, tiles, RDF4J, workspaces) answer 403 until #203. Datasets without such policies are unchanged. A zero-length path (`?s :p* "x"`) to a term that is a node only of graphs outside the query's dataset now matches it, as for a term the store does not hold: this also fixes such queries with `FROM`.
- Pulls from git are capped (#419). `--git-fetch-mb` (256 by default) stops a fetch that adds more than that many MiB to the repository's copy on disk, for any URL scheme, and drops its pack. The shape files read from the commit may take that many MiB together, checked before each file is loaded, and number at most 10,000. A workspace pull gets the same fetch cap and reads within the workspace's caps. Both answer 502 naming the limit.
- `/$/ready`, the dataset description and `/$/stats` show the background check of a large store's files (#440): `files`/`fileCheck` is `checking`, `verified`, `damaged` or `stopped`, and `damaged_file`/`damagedFile` names the file. A damaged dataset no longer holds `/$/ready` at 503: it still answers queries and is listed under `damaged`. Updates and uploads to it answer 503 naming the file, not 500. A server that stops without having written to a dataset no longer writes it a new checkpoint.
- The Workbench (#402), a page of the web UI for developing shapes, rules and queries in a workspace: a file tree and an editor (CodeMirror 6) with syntax errors on their line, completion and hover; a Query tab with Explain and MatGUI; Validate with results grouped by shape and constraint, new and fixed since the last run, shape counts and coverage; Rules with every inferred triple's rule, focus node and pass, a rules table and Try in Query; a why? panel for any triple; six examples and a sample dialog. CodeMirror and Tabulator (MIT) are built in. `…/infer` describes every rule that ran, with its `rdfs:label`.
- Validation and inference over HTTP (#401): `/$/workspaces/{id}/validate` and `…/infer`, and reading only `/$/datasets/{name}/validate?shapes=` and `…/infer?shapes=`. JSON by default (results with shape statistics and coverage: classes no shape targets, shapes that match nothing; inferred triples with what each rule did), or the W3C report and the triples as RDF. `provenance=true` gives each inferred triple its rule, shape, focus node, group, pass and, for a SPARQL rule, the solution that made it, in the format the workbench's "why?" panel reads; `tripletrail infer --provenance FILE` writes the same. Off, inference costs what it did.

- Workbench workspaces (#400): `/$/workspaces` makes sandboxes for developing shapes, rules and queries next to the data. A workspace is a folder of files (`data/`, `shapes/`, `rules/`, `queries/`, `updates/`, `lift/`, `tests/`, `pipeline.yaml`) edited over the API, and a scratch store built from them that `/$/workspaces/{id}/sparql` queries (data in the default graph, shapes and rules in their own graphs). `POST …/sample` copies a sample of a dataset into it: N instances of some classes and what they point to, a few hops out. A workspace never writes to a dataset. Scratch workspaces are deleted after 24 h unused (`--workspace-ttl-hours`), saved ones are kept, and caps limit their number, triples and file sizes. Sampling 500 instances with 2 hops of a 1M-triple dataset takes about 10 ms in a release build.
- A store that was just closed sometimes could not be opened again ("in use by another
  process") while another thread was starting a child process, such as `git` for shapes:
  until the child runs its program, it holds a copy of the store's `LOCK` file. Opening a
  store now waits up to 2 s for a conflicting lock to go. This made the point-in-time restore
  test flaky.
- A backup task with `--backup-keep` now removes the old backups before it reports itself
  finished. Before, a client that waited for the task could still list the backup about to
  be removed, which made a test flaky.
- Shapes from a git repository (#137): `PUT /$/datasets/{name}/shapes/git` binds a dataset to
  a repository, ref and path; the server fetches the last commit with gix (pure Rust; https
  through ureq, with an optional token file), checks the `.ttl` files and saves them as the
  next version, naming the commit (`TripleTrail-Shapes: git; version=N; commit=…`, `tts:commit`).
  A commit that fails the check keeps the shapes as they were. Pulls at start, every `poll`
  seconds, on `POST …/shapes/pull`, which GitHub and GitLab push webhooks may call with the
  binding's secret. While bound, the set is not changed through the API.
- Release archives and the container image carry `THIRD_PARTY_LICENSES.md`: every crate
  linked into `tripletrail` (316 today, all platforms) with its version, license, source and the
  license and notice texts it ships, each distinct text once. It is written by
  `.github/scripts/third-party-licenses.py` from `cargo metadata`, with no new tool, and is
  also attached to each GitHub release. The image puts it, with LICENSE and NOTICE, in
  `/usr/share/doc/tripletrail`. A crate that ships no license file is covered by LICENSE when
  Apache-2.0 is one of its options, gets the standard MIT text with its authors when MIT is,
  and otherwise stops the script, so no crate goes out without its license text.
- Querying the shapes (#137): `/$/datasets/{name}/shapes/sparql` runs SPARQL over the shapes
  a reader reads, with each layer (`urn:tripletrail:shapes:generated`, `urn:tripletrail:shapes:local`
  and its `tts:version`) and the `tts:` vocabulary in named graphs.
- A dataset's shapes go with its data (#137): snapshots and store backups copy them, so a
  restore brings them back; a swap gives the new target the old one's shapes when it has none;
  detaching an in-memory dataset removes its shapes; a read-only dataset's shapes are not
  changed (`409`).
- A dataset's own shapes (#137): `POST /$/datasets/{name}/shapes/customise` writes the
  generated shapes as the dataset's own set, a folder of Turtle files (one per node shape,
  written to diff well), kept in versions in the store directory. `GET`/`PUT`/`DELETE
  …/shapes/files/{file}` edit it file by file, `…/validate` checks it, `…/rollback?version=N`
  brings back one of the last 10 versions. A change is kept only when the whole set parses
  and its `tts:` annotations check out (`422` with the errors otherwise). Its node shapes go on
  top of the generated ones by IRI (`tripletrail::shapes::overlay`).
- Generated shapes (#137): `GET /$/datasets/{name}/shapes` answers SHACL shapes generated from
  the dataset profile (`tripletrail::shapes::generate`): a node shape per class with its property
  shapes (node kind, datatype or class, `sh:in` for code lists, cardinalities when every
  instance was read) and reader annotations in the new `tts:` vocabulary
  (`http://w3id.org/tripletrail/shapes#`): keys, label path, geometry paths, map colour and zoom,
  facet kinds, describe groups. `reader=` and `profile=` answer a reader's projection
  (`tripletrail::shapes::project`): `tts:hiddenFrom`, `tts:onlyFor`, `tts:inProfile` and
  `sh:deactivated` honoured, superclass properties inherited.
- Dataset profile (#137): `GET /$/datasets/{name}/profile` (and `Engine::dataset_profile`)
  describes what a dataset contains. Per class it gives the instance count; from a sample of
  instances, the properties with their counts, cardinalities, datatypes, languages, target
  classes and code-list values; the label properties; and the paths to a geometry (up to four
  links, such as `era:netReference/geo:hasGeometry/geo:asWKT`) with the geometry types. It is
  the base for generated shapes and the map. It is kept until the data changes: 0.15 s on one
  country's RINF graph (1.2 million triples).
- Python: `dump` to a format of triples (Turtle, N-Triples, RDF/XML) without `from_graph`
  writes the default graph when the store has no named graph, instead of refusing (#381).
  With named graphs it still refuses, now naming them and saying to pass `DefaultGraph()` or
  a graph name.
- The conformance runner also runs the GeoSPARQL Compliance Benchmark (206 queries over the 30
  requirements of GeoSPARQL 1.0) and CI checks it like the W3C suites (#224). TripleTrail passes
  140 of 206, a compliance percentage of 68.1 % by the benchmark's weighting; the failures are
  listed in `docs/conformance.md`. The benchmark is fetched at a pinned commit, not copied.
- Store backups (#222): `POST /$/backup/{name}?kind=store` copies the dataset's store into
  the backup directory, and `from=` restores it without parsing (a file copy for `type=disk`).
  `POST /$/backups/{file}/verify` checks a backup (checksums of a store backup, a full read of
  an N-Quads one), `--backup-keep N` keeps the N newest backups per dataset, and
  `/$/backups-list` gives each backup's kind, dataset and time.
- Restore to a point in time (#222): with `--wal-archive DIR` (`TRIPLETRAIL_WAL_ARCHIVE`) the
  write-ahead logs of on-disk datasets are kept in `DIR/<dataset>/<timeline>`, and
  `POST /$/datasets?name=…&type=disk&from=<backup>.store&until=<RFC 3339 time|latest>`
  restores a store backup with the writes committed after it replayed up to that time.
- With `--backup-keep` and `--wal-archive`, the archive is pruned with the backups (#222):
  archived logs that no kept store backup of the dataset needs are deleted after each backup
  (`Store::prune_wal_archive`).
- A successful SPARQL update on `/{ds}/update` and `/{ds}/sparql` is answered `200` with
  Fuseki's "Update succeeded" page instead of `204`, as Fuseki answers it: a rail KG's ETL, written
  for Fuseki, accepts only `200` (#363). Graph Store responses are unchanged.
- SHACL validation now passes the whole W3C SHACL test suite (#224): SHACL Core 98 of 98 and
  SHACL-SPARQL 22 of 22. Validation reports name the values the spec asks for: one result
  per unexpected statement of `sh:closed` (with the property as `sh:resultPath`), per
  differing value of `sh:equals`, per out-of-order pair of `sh:lessThan`, per repeated
  language of `sh:uniqueLang`, and no `sh:value` for `sh:hasValue`. SPARQL-based
  constraints give one result per solution, with its `?value` and `?path`, and
  `sh:sourceConstraint`. Pre-binding binds `$this` in both branches of a `UNION`;
  constraint components may be typed with a subclass of `sh:ConstraintComponent`; boolean
  parameters are true only as `true` (not `"1"^^xsd:boolean`). Breaking change: SPARQL
  constraints and validators with `MINUS`, `SERVICE`, `VALUES`, a nested `SELECT` without
  `$this`, or `AS` assigning a pre-bound variable are refused when the shapes compile, as
  the spec asks (the rail KG shapes have none).
- W3C SHACL conformance (#224): the conformance runner also runs the SHACL Core and
  SHACL-SPARQL suites of w3c/data-shapes (`--shacl-tests`) through `Engine::validate`,
  comparing each validation report with the expected one. SHACL Core passes 89 of 98 and
  SHACL-SPARQL 1 of 22. The failures, listed in docs/conformance.md, are report details
  (`sh:value` and `sh:resultPath` for `sh:closed`, `sh:equals`, `sh:hasValue` and
  SPARQL-based constraints, missing `sh:sourceConstraint`), `sh:uniqueLang "1"`, and
  SPARQL constraints the spec says to refuse (`MINUS`, `VALUES`, `SERVICE`, nested
  `SELECT` and `AS` with pre-bound variables).
- W3C SPARQL 1.1 Protocol and Graph Store Protocol conformance (#224): with `--server`,
  the conformance runner replays the suites' HTTP requests against `tripletrail serve`: all 34
  Protocol tests and 8 of 9 Graph Store tests pass. The one left is `POST` without `?graph`,
  which adds to the default graph as Fuseki does rather than creating a new graph.
- SPARQL Protocol on `/{ds}/sparql`, `/{ds}/query` and `/{ds}/update` (#224):
  `default-graph-uri` and `named-graph-uri` set a query's dataset and `using-graph-uri` and
  `using-named-graph-uri` an update's (an update with its own `USING` or `WITH` and these
  parameters gets 400); relative IRIs resolve against the endpoint's URL; repeated `query` or
  `update` parameters, an operation in both body and URL, and parameters of the wrong kind
  get 400, and a charset other than UTF-8 gets 415. Graph Store `PUT` and `POST` take
  `multipart/form-data` uploads. In the library, `QueryOptions::base_iri` and
  `Engine::update_with_options` with `UpdateOptions` carry the base IRI and update dataset.
- W3C RDF conformance (#224): the conformance runner also runs the RDF 1.1 and 1.2 parser
  suites (N-Triples, N-Quads, Turtle, TriG, RDF/XML, N-Triples/N-Quads canonical form)
  through `Engine::load` and the store: 1,339 of 1,344 pass. The failures are RDF/XML
  `rdf:XMLLiteral` canonicalization and the N-Triples `VERSION` directive.
- W3C SPARQL conformance (#224): a new `tripletrail-testsuite` runner runs the SPARQL 1.0,
  1.1 (query, update, result formats, federated syntax) and 1.2 suites of w3c/rdf-tests
  against TripleTrail's store and engine. It writes an EARL report and
  [docs/conformance.md](docs/conformance.md): 1,238 of 1,277 tests pass. CI fails on a new
  failure, on a known failure that now passes (`known-failures.txt`), or when the page is
  out of date. `Engine::check_query` and `Engine::check_update` parse without evaluating.
- Release binaries for Linux (x86_64, aarch64), macOS (x86_64, arm64) and Windows (x86_64),
  with `SHA256SUMS`, from a "Release" workflow on `v*` tags. The notes are the CHANGELOG
  section and the commits since the last tag. The workflow refuses a tag whose version
  differs from Cargo.toml, CHANGELOG.md or whats-new.json. Started by hand, it does a dry
  run. CONTRIBUTING.md has the steps (#221).
- The Docker image is built for linux/amd64 and linux/arm64. The Dockerfile cross-compiles,
  so arm64 needs no emulation. Published images carry an SBOM and a provenance attestation.
  The Helm chart workflow can push the chart to `oci://ghcr.io/matdata-eu/charts/tripletrail`.
  Both workflows can sign with cosign (keyless), behind the repository variable
  `COSIGN_SIGN`, to be switched on once the repository is public (#221).
- Native HTTPS: `tripletrail serve --tls-cert <pem> --tls-key <pem>` (#221). It uses rustls, which
  was already in the dependency tree, and is behind the default `tls` feature. The server's
  own URLs are then https, and limits and failed-key counting still see the client's address.
  A renewed certificate is taken without a restart, when the files change or on `SIGHUP`.
  `tripletrail health` checks a TLS server over HTTPS.
- A Helm chart in `deploy/helm/tripletrail` (#221):
  - datasets on a persistent volume (created, attached or aliased from values);
  - the admin and update tokens and the auth config from Secrets;
  - the limits file from a ConfigMap;
  - startup, readiness and liveness probes;
  - an optional Ingress and Prometheus ServiceMonitor;
  - a non-root, read-only-root pod;
  - `helm test`.

  The "Helm chart" workflow lints and renders it on pull requests. Started by hand, it
  installs the chart on kind and runs `helm test`.
- A change to the limits over the admin API rereads the file first, so a hand edit made in
  the same second as the last write is kept, not overwritten (#225).
- A SPARQL update is parsed once again, as before #336. The quota check looked at whether an
  update only removes data by parsing it a second time, even with no quota set; it now does
  so only when the dataset is over a quota. On the rail KG (12.5M quads), a commit of 10k
  triples over HTTP takes about 79 ms again instead of 97 ms (#225).

### Changed

- Python: terms passed to `quads_for_pattern`, `objects`, `add`, `remove` and the other
  store methods are recognised by type first. pyo3 tried the variants of a term in turn and
  built a formatted error for each that did not match, which made a point lookup cost
  4.2 µs against pyoxigraph's 2.1 µs. It now takes 2.4 µs (pyoxigraph 2.9 µs on the same
  test). The rail KG railML generator, run on TripleTrail in place of pyoxigraph, takes 405 s for
  the complete network in railML 3.2 and 3.3 (pyoxigraph 401 s, with 6.6 GB of memory
  instead of 14 GB).
- Single writes interleaved with reads no longer slow down as the write delta grows. Each
  read after a write copied the whole uncompacted delta (up to 65,536 quads per index) into
  sorted arrays, so a lookup then a remove per triple, as rdflib's `graph.remove` does through
  oxrdflib, went from 12 µs to 1.6 ms over 60,000 removes. A read now takes its range from
  the delta's persistent sets, and the arrays are made only for a small delta or once a
  version has been read 64 times. It stays at 8 µs (`examples/remove_lookups.rs`). The rail KG
  railML generator's filters (130,000 removes) take 41 s instead of 7.3 min.
- A spatial join in a group with `OPTIONAL`s now uses the spatial index. The group's
  `FILTER` applies after the left join, so the rewrite saw an opaque left join and the test
  ran on every row. Its spatial conjuncts that read only variables the required part binds
  are now planned before the left join (and before `BIND`s of other variables), where they
  give the same answers. The rail KG post-process query that finds the network elements in
  siding areas drops from 4.0 s to 0.07 s (#292). With #293 and #295, the 56 rail KG
  post-process updates on `tripletrail serve` take 77 s instead of 143 s, and leave the same
  13,890,436 quads.
- Large updates refresh the spatial index faster. An update that only inserts (or only
  deletes) skips the pass that cancels out quads deleted and inserted again. The index no
  longer asks the store whether a geometry literal that was only added is still there, it
  checks the literals against the index on all cores, and it loads many new geometries into
  the tree in bulk. The rail KG post-process update that adds GPS coordinates (1.3M quads,
  282,000 geometry literals) spends 1.4 s refreshing instead of 8.8 s (#292).
- `sfContains`, `sfWithin`, `ST_Covers` and `ST_CoveredBy` answer "true" without the full
  DE-9IM matrix when every point of a point or line lies strictly inside a polygon and no
  segment meets its boundary. The test runs on the polygon's prepared, banded edges, so a
  large polygon is no longer rebuilt for each pair. The rail KG join of network elements in
  TEN-T areas (50,262 line/polygon pairs) drops from 25.6 s to 1.4 s with the same rows (#292).

- `STR` of a constant (`STR(ex:)`, `STR("x"@en)`) is folded into the string it is before
  evaluation. Oxigraph compiles the pattern of `REPLACE` and `REGEX` once only when it is a
  literal, so `REPLACE(STR(?x), STR(ex:), "")`, a common way to strip a namespace, compiled a
  regular expression for every row. One rail KG rule (RINF temporal validity) on 39,000 rows
  drops from 3.1 s to 0.3 s, and `tripletrail infer` on the rail KG with the RINF rules from 78 s
  to 56 s, with the same triples.
- `tripletrail infer --location` runs the rules' queries on the engine too (#260). It copies the
  data graph and the shapes graph into an in-memory store first (`InferOptions::scratch`), so
  the on-disk store is not changed apart from `--into`. On the rail KG with the RINF rules
  (`--all-constructed`, 1,203,292 triples), it takes 97 s instead of 142 s. One
  `SAMPLE` in the rules can pick another of its tied values, because the copy is in another
  order.
- Eager grouping on the tag of a variable (#243) now also takes `MIN`, `MAX` and `SAMPLE` of
  that variable, as MatGUI's "temporal properties" asks for the earliest and latest date per
  property and datatype. The `BIND`s and `FILTER`s run once per group of kind and tag, and only
  the rows of the groups they keep are grouped again on their values, so the dates and not
  every literal reach the evaluator. On 1M synthetic triples without dates the query takes
  145 ms instead of 420 ms. With 125,000 dates added, it takes 0.61-0.66 s, against
  0.66-0.79 s before.
- The degree of every node, `{ ?n ?p ?o } UNION { ?s ?p ?n }` grouped by `?n` with
  `COUNT(*)` (MatGUI's "hubs", #243; each side may have a `FILTER` of kind tests of `?n`), is
  counted from runs of equal subjects in subject order and of equal objects in object order,
  merged on ids, instead of a row per quad hashed into groups. A scan with nothing bound but
  the graph now reads the permutation that gives the order asked for (by predicate or by
  object). On 1M synthetic triples, the hubs query (top 100) takes 65-85 ms instead of
  270-285 ms.
- Eager grouping (#243) now also covers a variable that the `BIND`s and `FILTER`s read only
  through `LANG`, `DATATYPE`, `isLiteral`, `isIRI` and `isBlank`, such as MatGUI's
  "language-tagged properties" and per-property datatype queries. Its values are first
  grouped per kind and language or datatype, read from the dictionary keys under one lock
  (`Snapshot::literal_tags`), not decoded one by one. Numeric literals keep their own values.
  On 1M synthetic triples (result cache off) these queries take 85-110 ms instead of
  300-460 ms.
- SHACL rule inference keeps the triples it infers in `tripletrail_shacl::Inferred`, an
  insertion-ordered log with hash indexes on subject, predicate and object (and a hash set of
  the triples for duplicate checks), instead of an
  oxigraph `Graph`. `Inference::run` and `Engine::infer`, `infer_observed` and `infer_with`
  return it (breaking). Adding a triple to a `Graph` interned its terms into six ordered
  indexes, at about 6 µs per triple. The rule key sets of inferred triples are also computed
  once per predicate and class. On the rail knowledge graph with the RINF rules, inference takes
  78 s instead of 90 s, with the same triples.
- With `InferOptions::in_store` (`tripletrail infer --data`), SPARQL targets also run on the
  tripletrail engine, after the triples inferred so far are added to the store, as rule queries
  already did. On the rail knowledge graph with the RINF rules, inference takes 90 s instead of
  102 s, with the same triples.
- SHACL rule inference reuses the focus nodes it found for a shape. The next rule on the same
  shape and conditions, and the same rule in the next pass, take them as long as no triple
  inferred since has a predicate (or, for `rdf:type`, a class) that the shape's targets or the
  rule's conditions read. SPARQL targets were evaluated again for every rule and pass. On the
  rail knowledge graph with the RINF rules, inference takes 102 s instead of 123 s, with the same
  triples.
- `tripletrail infer --data` runs the rules' SPARQL queries on the tripletrail engine itself
  (`InferOptions::in_store`, #260). Each inferred triple is added to the in-memory store before
  the next query, so rules get the engine's planner and id-level evaluation instead of the
  SHACL engine's evaluator reading the store term by term. Blank-node focus nodes and
  semi-naive variants that read the delta graph still take the old path. On the rail knowledge
  graph with the RINF rules, inference takes 148 s instead of 183 s, with the same triples.
  About 39 s of that is adding the inferred triples to the store.
- A triple pattern that matches more than 16,384 delta triples no longer makes a rule run in
  full on all the data in a later pass. Its semi-naive variant now reads the delta triples
  through a subject, object and predicate index, joined like any other triple pattern; a
  variable predicate (`?instant ?p ?v`) matches every delta triple. Rules also skip the
  variants when none of their focus nodes ran before. On the rail knowledge graph with the
  RINF rules, pass 2 takes 52 s instead of 60 s and inference 183 s instead of 191 s, with the
  same triples.
- Inference stays semi-naive in more later passes: the limit of 16,384 delta triples per
  triple pattern now counts the triples that fit the pattern's constants, not every inferred
  triple of its predicate, so `?x a ex:C` is no longer evaluated in full because many other
  types were inferred. On the rail knowledge graph with the RINF rules, pass 2 takes 60 s
  instead of 122 s and inference 191 s instead of 250 s, with the same 1,203,292 triples.
- Inference reruns fewer rules. A rule no longer runs again for new triples it reads only
  under `NOT EXISTS` or on the right of `MINUS`, because those can only remove its results.
  This covers "default unless set" rules, which read the predicate they write. The patterns
  inside `EXISTS` and `NOT EXISTS` now count for stratification. Before, any `EXISTS` meant
  the rule could read anything, so the rule depended on every other rule. `infer --verbose`
  shows each rule's group, with `*` when the group runs to a fixpoint (#110).
- Inference matches `rdf:type` dependencies per class, using the subclasses in the data
  graph. A rule that types nodes `ex:D` feeds only the rules on `ex:D` and its superclasses,
  where before any rule that wrote a type fed every rule with a class target. A variable
  predicate that a `BIND(IF(…))` picks among constant IRIs, or that a `FILTER(?p IN (…))`
  keeps to constants, counts as those predicates and no longer as "any predicate" (#110).
- SHACL rules: a CONSTRUCT line that copies a triple the WHERE clause must match (such as
  `?instant ?p ?v` in both) is no longer a write. That triple is already in the graph, so it feeds
  no other rule; `--all-constructed` still outputs it (#110).
- The spatial index of the tripletrail store is built from bounding boxes alone: they are read
  from the geometries saved with the checkpoint, and a geometry is decoded only when a query
  first tests it. Index entries are also smaller, which avoids an R-tree bulk-load copy that
  kept about 1.3 KB per geometry. On the benchmark's large set (712k geometries) the build
  takes 0.5 s instead of 1.3 s, and the server uses 0.99 GB instead of 2.06 GB; query times
  are unchanged (#107).
- The Python package no longer needs pyoxigraph: it has pyoxigraph's classes and functions
  itself (`NamedNode`, `Literal`, `Quad`, `Dataset`, `RdfFormat`, the query results, `parse`,
  `serialize`, ...; `tripletrail.Store` is `Engine`), so `import tripletrail as ox` replaces
  `import pyoxigraph as ox`. Scans and lookups build these objects natively and run at
  pyoxigraph's speed (a full scan 1.0 → 0.25 µs per quad, pyoxigraph 0.31). Queries return
  pyoxigraph's own result classes, so a missing variable in a row is `None` instead of a
  `KeyError`, as in pyoxigraph. pyoxigraph terms are still accepted as input. The rdflib store
  `tripletrail.rdflib.TripleTrailStore` no longer needs oxrdflib and is registered as rdflib's
  `"TripleTrail"` store plugin. PyO3 0.30 (#132). Closes #108.

- The project is now called **TripleTrail**. Crates are
  `tripletrail`, `tripletrail-store`, `tripletrail-geo`, `tripletrail-pgr`, `tripletrail-routing`,
  `tripletrail-shacl`, `tripletrail-spatial`, `tripletrail-server` and `tripletrail-bench`; the binary is
  `tripletrail`; the Python package is `tripletrail`; the Docker image is
  `ghcr.io/matdata-eu/tripletrail`; environment variables start with `TRIPLETRAIL_`;
  `--store tripletrail` selects the TripleTrail store.
- The function and service namespaces are `http://w3id.org/tripletrail/...` (`st:`, `pgr:`,
  `rail:`, `compat:` and the `SERVICE` IRIs).
- Unchanged: the on-disk store and routing-graph formats, so existing data directories keep
  working.
- Nearest-neighbour queries start from a radius read off the spatial index and work on any
  indexed geometry predicate, not only `geo:asWKT` (about 4x faster on the benchmark).
- Spatial joins on the tripletrail store are computed on term ids: both sides are joined by the
  store, their geometries swept, and the joined rows handed to the evaluation as a table it
  reads by id, with no `VALUES` block and no pair cap (#127). Aggregates of geometry functions
  over a plain basic graph pattern read geometries by id the same way. On benchmark v2:
  `agg_total_length` 0.72 s to 0.35 s, `join_signal_ne_20m` 5.4 s to 1.5 s,
  `join_op_region` 0.56 s to 0.17 s, `agg_length_region` 5.9 s to 1.9 s.
- Join order from the data: on the tripletrail store, the SPARQL optimizer sizes triple
  patterns from the store's block index (and samples how many quads one value of a join key
  matches) instead of fixed guesses, and no longer starts from a one-row `VALUES` whose
  lookup matches a large part of the data.
- `DELETE`/`INSERT ... WHERE` keeps only the template's variables and, when the `INSERT`
  template has no blank nodes, each distinct row once; the quads are collected without
  duplicates instead of every solution, so a rule whose `WHERE` gives millions of rows for a
  few thousand triples no longer holds them all in memory.
- A spatial join whose side's rows each match many pairs (points in a few regions) binds
  that side from its evaluated rows instead of looking it up again for every pair.
- `tripletrail infer` stratifies the rules by the predicates they write and read (from their
  targets, conditions, paths, templates and queries): a rule runs after the rules that feed
  it, rules no rule of their group feeds run once, and in a group that loops a later pass
  reruns only the rules whose inputs changed.
- Python: `Engine.quads_for_pattern` and iterating an `Engine` build their quads through
  pyoxigraph's own parser, about 2.7 times faster. `tripletrail.QuadIter` is no longer exported.
  A lookup whose quads fit in one batch returns pyoxigraph's iterator directly.
- Python: `Engine.extend` / `bulk_extend` read pyoxigraph quads through their N-Quads form,
  about 1.5 times faster.

### Added

- Limits over the admin API (#225): `GET`/`PUT /$/limits` reads or replaces the limits
  file, and `GET`/`PUT`/`DELETE /$/limits/{name}` one dataset's entry. Changes are checked,
  written to the file and applied at once.

- `--memory-limit` on `tripletrail load` and `tripletrail serve` (and `Store::set_memory_limit`): a
  bulk load into a store on disk with more quads than fit in half the limit (32 bytes a quad)
  sorts them on disk instead. Full chunks are sorted and written as segment files, then
  merged into each index, which is written straight to its file. New dictionary keys move to
  mapped files once they take an eighth of the limit, so they sit in the page cache. Loading
  the rail KG (12.5M quads) with `--memory-limit 256M` peaks at 0.67 GB of heap instead of
  2.25 GB, and takes 30 s instead of 24 s. No limit by default.

- Disk and memory quotas per dataset in the `--limits` file (#225): `maxDisk` (the size of
  the dataset's files) and `maxMemory` (the heap held by its dictionary, quad index and result
  cache; TripleTrail's store only), in bytes or as `"10GB"` / `"512MiB"`. While a dataset is over
  a quota, writes that add data get `507 Insufficient Storage`; reads, `DELETE`s, and updates
  that only remove data still work. Stats show `memoryBytes` and `rejectedQuota`; metrics
  count `tripletrail_dataset_writes_rejected_quota_total`.

- Federated queries send the values they join on (#192): a remote `SERVICE` joined with the
  rest of its group, or alone in an `OPTIONAL`, gets the distinct values of the shared
  variables as `VALUES` blocks of 100 rows, one call per block, instead of being asked for
  everything (up to 10,000 values; above that, the SERVICE is sent as written).

- Federated queries (#192): `SERVICE <https://...>` calls remote SPARQL endpoints that
  `tripletrail serve --service-allow` lists (none by default), with a timeout
  (`--service-timeout`), an answer size limit (`--service-max-bytes`) and an optional answer
  cache (`--service-cache-seconds`). `SERVICE SILENT` and `SERVICE ?endpoint` after a
  `LATERAL` work. In the library: `Engine::with_remote_services` (feature `remote-service`,
  on in the server; it adds the `ureq` HTTP client).

- `--limits` also limits callers (#225): `callers` entries for `default`, `anonymous`
  (per client address), `agents` (per agent IRI) and `groups` (shared by the members) set
  `maxConcurrent` and `requestsPerMinute` with a `burst`. Over a limit the answer is 429 with
  `Retry-After`; `/$/metrics` counts the refusals by reason.

- `tripletrail serve --limits FILE`: limits per dataset (#225), read again when the file
  changes. `maxConcurrent` caps the requests a dataset answers at once; a request over it
  waits in a queue of `maxQueued` for up to `queueTimeout` seconds, then gets 429 with
  `Retry-After`, so a flood on one dataset leaves workers free for the others. `timeout`,
  `maxTimeout`, `maxRows` and `maxUpload` set the timeout, row and upload limits per dataset.
  `/$/stats` shows the limits and the running, queued and refused requests, and `/$/metrics`
  has them as `tripletrail_dataset_requests_{running,queued,rejected_total}`.

- RDF4J REST API, compliance (#223). RDF4J's repository test suite passes 383 of its 497
  tests against `HTTPRepository`. The changes:
  - Queries read every graph as the default graph unless they have `FROM`.
  - `rdf`, `rdfs`, `owl`, `xsd`, `fn` and `sesame` (and the repository's namespaces) need
    no `PREFIX`.
  - Requests take `baseURI`, `$name` bindings, `default-graph-uri` and `named-graph-uri`.
  - Uploads may be gzip or zip files, and their blank nodes are new unless the client sends
    `preserveNodeId`.
  - Errors carry RDF4J's types (`MALFORMED QUERY`, `MALFORMED DATA`), which the client
    turns into its exceptions.
  - `PREPARE` is accepted.

  Transactions still apply at commit, so their reads don't see their own changes (see
  docs/server.md).
- The RDF4J REST API (protocol 12, #223): every dataset is an RDF4J repository under
  `/rdf4j-server/repositories/{id}` (and `/repositories/{id}`, as on GraphDB), with queries,
  statements, contexts, size, namespaces and transactions. RDF4J 5's own `HTTPRepository`
  client adds, removes, queries and commits against it unchanged, including its default
  binary RDF uploads.
- Dataset access with sparql-guard policies (#200): `--auth-config` names policy files per
  dataset (`datasets.<name>.policies`) or for all (`policies`). `sg:readAllGraphs` grants
  reads, `sg:writeAllGraphs` writes, for `sg:agent`s (`sg:Anyone`, `sg:AuthenticatedAgent`,
  an IRI) and `sg:group`s; a dataset without policies is then closed. Per-dataset `admins` may
  detach and back up their dataset. Listings, VoID and Linked Data show only readable datasets;
  server-wide pages need `tripletrail:admin` or `tripletrail:monitor`. Policies that use graph grants
  or row rules (not enforced yet) fail to load.

- `tripletrail serve --auth-config FILE`: callers are identified by API key (stored as SHA-256
  hashes, `tripletrail hash-key`), by headers from an authenticating proxy (only from
  `trustedProxies` when listed) or as anonymous, with sparql-guard's `auth` configuration, so a
  sparql-guard file works unchanged. Writes need the group `tripletrail:writer` or
  `tripletrail:admin`, admin changes `tripletrail:admin`; no identity is 401, too little is 403.
  Keys can be limited to datasets and expire; the file reloads without a restart; unknown keys
  are rate-limited per address. `--update-token` and `--admin-token` keep working (#199).

- A result-row budget (#189): `--max-rows` (and a smaller `max-rows=` per request) refuses
  larger results with 413, or answers the first rows with `partial=true` and an
  `X-Result-Incomplete` header.
- Prometheus metrics at `/$/metrics` and a slow query log (#220): requests by dataset,
  operation and status, a latency histogram per operation, timeouts, triples, graphs, mapped
  bytes, result cache hits and misses, requests in flight, uptime and resident memory;
  `--slow-query-ms` writes the full text of slower queries and updates to standard error.
  See `docs/server.md`, Operations.
- Linked Data publishing (#141): with `--base-iri DATASET=PREFIX`, the dataset's IRIs
  dereference to their concise bounded description, in Turtle, JSON-LD, N-Triples, RDF/XML or
  a plain HTML page, chosen by `Accept`, a `.ttl`/`.jsonld`/`.nt`/`.rdf`/`.html` suffix or
  `?format=`. Hash-namespace resources (`IRI#...`) come with `IRI`. `Vary`, `Link`, `ETag` and
  `304` for caches, and `--see-other` for `303` redirects to the documents.
  `/{ds}/describe?iri=` describes any IRI. See `docs/server.md`, Linked Data.
- The XPath and Jena function libraries, so queries written for Jena, Fuseki or SPARQL
  Anything run unchanged (#231): `fn:` strings, numbers (`format-number`,
  `round-half-to-even`, ...), dates and durations, all of `math:`, the `afn:` functions
  (`localname`, `sprintf`, `strjoin`, `substr`, ...) and the casts to `xsd:int`, `xsd:long`
  and the other integer types. Calls that a SPARQL built-in already computes
  (`fn:matches`, `fn:upper-case`, `fn:year-from-date`, ...) are rewritten to that built-in.
  The list is in `docs/function-matrix.md`, D.1.
- ETL helpers (#233): `tt:skolem` for stable IRIs from values (as RDFox `SKOLEM`), `tt:iri`
  and `spif:buildURI` / `buildString` templates, `tt:parseDate` / `tt:formatDate` with Java
  date patterns (`dd.MM.yyyy`; also as `spif:parseDate` / `dateFormat`),
  `fn:format-dateTime` / `format-date` / `format-time` picture strings, days, months and years
  between dates (also as GraphDB's `ofn:`), Levenshtein, Jaro-Winkler and n-gram similarity,
  Kölner Phonetik, and padding and case helpers. The list is in
  `docs/function-matrix.md`, D.2.
- Property functions with Jena's IRIs (#232): `list:member`, `list:index`, `list:length`,
  `tt:member` and `apf:bag` / `seq` / `alt` for containers (`rdfs:member` stays a plain triple pattern), `apf:strSplit` (a string split
  into rows at a regular expression), `apf:splitIRI`, `apf:concat` and `apf:assign`. Each
  call is evaluated once per row of what comes before it in its group, so its arguments can
  come from earlier patterns and `BIND`s. The list is in `docs/function-matrix.md`, D.3.
- VoID descriptions at `/.well-known/void` and `/{ds}/void`, with class and property
  partitions and a subset per graph, from the counts kept with the indexes;
  `Engine::dataset_statistics` gives the same numbers in Rust. The service description now
  carries each graph's size and links to the VoID (#242).
- `?s ?p ?o GROUP BY ?p` with `COUNT(*)`, `COUNT(DISTINCT ?s)` or `COUNT(DISTINCT ?o)` is
  answered from the per-predicate counts, without reading the quads, while the store has only
  the default graph and no writes waiting to be folded into the indexes (#243).
- `GROUP BY` of a `BIND` expression over one triple pattern (MatGUI's "namespaces":
  `BIND(REPLACE(STR(?p), ...))` over all triples) is aggregated eagerly: counted on term ids
  per distinct value of the variables the expressions read, which then run once per value.
  At 1M triples "namespaces" takes 1.5 ms instead of 400 ms (#243).
- Every dataset endpoint serves a SPARQL 1.1 Service Description on a `GET` without a query
  (as Oxigraph's server did), generated from the registered functions, aggregates, SERVICEs,
  formats and named graphs. MatGUI's endpoint panel reads it (#241).
- A bounded result cache for repeated `SELECT` and `ASK` queries (#126): `tripletrail serve
  --result-cache-mb` (256 MiB per dataset by default), `Engine::set_result_cache` and
  `Engine.set_result_cache` in Python (off by default). Keyed by the parsed query, its options
  and the engine settings, and dropped by any write; the `X-Cache` header says whether a
  response came from it.
- Apache License 2.0 (`LICENSE`), `NOTICE`, `CONTRIBUTING.md` (Contributor License
  Agreement), `SECURITY.md` and this changelog.
- `deny.toml` and a `cargo deny` CI job that checks dependency licenses and sources.
- `tripletrail serve --update-token`: SPARQL updates and Graph Store writes need a bearer token.
  `--cors` takes a list of origins (`--cors` alone still allows every origin).
- `tripletrail serve --network-cache-mb` (2048 by default): routing networks built from inline
  edge sub-selects are dropped least recently used first past that memory.
- Checkpoints hold a `checksums` file; a damaged checkpoint file is reported as corrupt.
  Checkpoints without one (written before) are still read.
- Python: `Engine.objects`, `Engine.subjects` and `Engine.predicate_objects` return the terms
  of the matching quads as lists, without building quads (rdflib-style lookups).
- `tripletrail serve --union-default-graph NAME,...` (`*` for all; `unionDefaultGraph=true` in
  the admin API; `Engine::set_union_default_graph`; `Engine.union_default_graph` in Python):
  the default graph of queries and updates is the union of all graphs, as Fuseki's
  `unionDefaultGraph`, with the spatial rewrite still on.
- `tripletrail validate --stats` (`statistics=True` and `ValidationReport.shape_counts` in
  Python, `Engine::validate_counted`): how many focus and value nodes each shape was checked
  against, in the report as `ttsh:shapeStatistics`.
- `tripletrail infer --all-constructed` (`include_existing=True` in Python,
  `Engine::infer_with` with `InferOptions`): also output the constructed triples that are
  already in the data.

### Fixed

- A `SERVICE SILENT` that fails, joined with triples, now keeps the rows of those triples (as
  SPARQL's one empty solution should). The planner evaluated it first and dropped its empty
  row for leaving the linking variable unbound, so the query answered nothing.

- A request sent with `Expect: 100-continue` and answered without its body being read (for
  example a refused write) made the server read the next request on the connection as the
  rest of that body, and answer it with a bare 400. The server now reads such a body (up to
  1 MiB, else it closes the connection). RDF4J's client begins every transaction this way.
- Results formats: among media types of the same weight in `Accept`, CSV and TSV now come
  last. RDF4J's clients list `text/csv` first at the same weight as JSON, and CSV dropped
  every datatype.
- A SHACL-SPARQL constraint of a property shape that projects `$PATH` (`SELECT $this $PATH
  WHERE { $this $PATH ?v ... }`, as ERA's RINF shapes do in `LangStringEnRequiredIfPresent`)
  no longer stops the shapes from loading with "expected WHERE". `$PATH` stands for the path
  in the query's patterns. In a projection it stays a variable, unbound, as Jena reads it.
  `tripletrail validate` now checks a rail KG RINF export (1.2M triples, with ERA's vocabularies)
  against ERA's shapes in 13 s.

- `Engine.save` and the snapshot endpoint work on Windows: the new store's `CURRENT` file
  was still open when its directory was renamed ("Access is denied").
- A `sh:SPARQLRule` whose WHERE clause does not use `$this` (such as `WHERE { }`) constructs
  its template once per focus node, instead of nothing.
- Query timeouts stop routing functions and long-running geo functions (`503`), instead of
  letting them run to the end.
- Writes no longer wait for a spatial index build.
- `st:ST_LineInterpolatePoints` with a tiny repeat fraction no longer tries to make 10^12
  points.

## 0.0.1

Development versions before the first release: the store, GeoSPARQL 1.1 and PostGIS-style
functions, pgRouting-style routing, SHACL, the spatial and range indexes, the Fuseki-style
server with its web UI, the Python binding and benchmark v2. See the git history.
