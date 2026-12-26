# Using TripleTrail as a library

The engine is a Rust crate (`tripletrail`) and a Python package (`tripletrail`, see
[python/README.md](../python/README.md)), so a pipeline can query and write in process without
going through HTTP. This page covers the Rust API; the Python package has the same methods.

## Rust

### Add it to your project

The crate is not on crates.io: it builds on patched copies of six Oxigraph crates, in `vendor/`.
Take it from the Git repository, at the tag of a release, and give your project the same six
patches. Cargo ignores the `[patch]` section of a dependency, so without them the build stops with
errors such as ``unresolved import `sparopt::estimate` ``. In `Cargo.toml`:

<!-- library-project: Cargo.toml -->
```toml
[dependencies]
tripletrail = { git = "https://github.com/Matdata-eu/tripletrail", tag = "v0.7.0" }

[patch.crates-io]
spargebra = { git = "https://github.com/Matdata-eu/tripletrail", tag = "v0.7.0" }
sparopt = { git = "https://github.com/Matdata-eu/tripletrail", tag = "v0.7.0" }
spareval = { git = "https://github.com/Matdata-eu/tripletrail", tag = "v0.7.0" }
oxrdfxml = { git = "https://github.com/Matdata-eu/tripletrail", tag = "v0.7.0" }
oxttl = { git = "https://github.com/Matdata-eu/tripletrail", tag = "v0.7.0" }
sparesults = { git = "https://github.com/Matdata-eu/tripletrail", tag = "v0.7.0" }
```

- Give all seven lines the same tag. To move to another release, change them all.
- The `[patch]` section belongs in the `Cargo.toml` at the root of your workspace. It replaces
  these six crates for your whole build, also where you use them, or `oxigraph`, yourself. Use the
  engine's own `tripletrail::oxigraph` rather than a second `oxigraph` dependency.
- It needs Rust 1.95 or later. Optional features of the crate: `geoparquet` (GeoParquet import and
  export) and `remote-service` (`SERVICE` to remote endpoints).

A first program, in `src/main.rs`, which prints `<urn:station>`:

<!-- library-project: src/main.rs -->
```rust
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::new()?;
    let data = r#"
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        <urn:station> geo:asWKT "POINT(4.36 50.85)"^^geo:wktLiteral .
    "#;
    engine.load(RdfFormat::Turtle, data.as_bytes())?;
    let query = "
        PREFIX geo: <http://www.opengis.net/ont/geosparql#>
        PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
        SELECT ?s WHERE {
            ?s geo:asWKT ?w
            FILTER(geof:sfWithin(?w, 'POLYGON((4 50, 5 50, 5 51, 4 51, 4 50))'^^geo:wktLiteral))
        }";
    if let QueryResults::Solutions(rows) = engine.query(query)? {
        for row in rows {
            println!("{}", row?.get("s").ok_or("no ?s")?);
        }
    }
    Ok(())
}
```

A term's `Literal::language()` and `to_string()` have the tag in lower case (`en-gb`), as Oxigraph
keeps it, while `LANG()` in a query and every written format give the form of RFC 5646 (`en-GB`).
`tripletrail::language::format_language_tag` makes the second of the first.

### The engine

```rust
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::NamedNode;

let engine = Engine::new()?;
engine.load(RdfFormat::Turtle, std::fs::File::open("data.ttl")?)?;
engine.load_into(NamedNode::new("http://example.com/g")?, RdfFormat::NTriples, reader)?;
let results = engine.query("SELECT ...")?;
```

A load's blank nodes are its own, as Jena's loaders have it: `_:b1` in two loads is two
blank nodes. `Engine::load_with_blank_nodes(parser, reader, BlankNodes::Keep)` keeps the labels
as written, so a document can refer to blank nodes already stored.

A query run many times with different values is parsed once and given the values as
bindings, never written into its text:

```rust
use tripletrail::QueryOptions;
use tripletrail::oxigraph::sparql::Variable;

let within = engine.prepare_query(
    "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
     SELECT ?f ?area WHERE { ?f geo:sfWithin ?area }",
    None, // base IRI
)?;
let options = QueryOptions {
    substitutions: vec![(Variable::new("area")?, NamedNode::new("http://example.com/zone")?.into())],
    ..Default::default()
};
let results = engine.query_prepared(&within, options)?;
```

`prepared.variables()` lists the variables it selects, the ones that can be bound. A bound
variable is bound when evaluation starts: GeoSPARQL relations and computed properties answer
as with the value written in the query, and the result cache keys on the values.

`Engine::new()` runs on the TripleTrail store (see [store.md](store.md)), as do
`Engine::new_tripletrail()` and `Engine::open_tripletrail(dir)`. `Engine::new_oxigraph()`, or
`Engine::new()` with the environment variable `TRIPLETRAIL_STORE=oxigraph`, uses Oxigraph's store
instead, and `Engine::from_store` takes an Oxigraph `Store`, for example one on RocksDB.
`engine.store()` is a `Dataset`, which wraps either store with the same methods.

`engine.with_strict_crs(true)` gives the same engine (the same store) with `geof:` tests and
distances between geometries in different CRSs an error, as before 0.4.0, instead of
computed in the first geometry's CRS (see [spatial.md](spatial.md)). It is the engine's own
setting: two engines in one process, one strict and one not, answer the same query each in
its own way at the same time. `tripletrail serve --strict-crs` sets it on every dataset.

The engine keeps the spatial index and routing graphs in step with its own writes (`load`,
`load_into`, `load_quads`, `insert`, `remove`, `update`). When it knows which quads a write
changed (`load_quads`, `insert` and `remove` on either store, `update` on the TripleTrail store), it
keeps the networks whose edge query reads none of the changed predicates and adds or removes the
changed geometries in the spatial index; otherwise it drops both. On the synthetic 30x30 grid
(59k elements), the next route query after adding a label costs 20 ms instead of a 2.3 s
rebuild, and the next indexed spatial query 1 ms instead of 0.45 s. After writing to
`engine.store()` directly, call `engine.invalidate()`.

## How some queries are planned

`FILTER EXISTS`/`NOT EXISTS` sub-patterns that share variables with the enclosing pattern are
planned from those variables: their triple patterns are ordered starting from the bound ones and
evaluated as nested lookups, rather than in written order as hash joins over the whole pattern
for every row (Oxigraph's optimizer does not reorder inside `EXISTS`).

A numeric range `FILTER(?km >= a && ?km <= b)` on a variable bound by `?x ex:km ?km` is answered
from a value-ordered index of `ex:km`'s numeric objects, built on first use (from the store's
count of quads per object, #1327: 50 ms for 4 million offers) or ahead by
`Engine::warm_range_columns(max_values, max_bytes)`, and patched by writes to `ex:km`: the literals in the range become a `VALUES` block the pattern starts from,
when the range is small next to the rest of the pattern (`explain` lists the decision). On 313 k
line references, "between km 100 and 100.2 on any line" takes 1.6 ms instead of 556 ms, and
"km above 199.9" 0.6 ms instead of 86 ms; with a selective line constant the pattern keeps
starting from the line (5 ms either way). A bound may be arithmetic on constants, as a client
builds it from a parameter (`?km <= 100 + 0.2`, #965).

The same index answers `ORDER BY ?v LIMIT k` when `?v` is the object of one triple pattern
with a constant predicate whose objects are all numbers (`?t a ex:Track ; ex:speed ?v ;
rdfs:label ?l`): the pattern is joined from the best values only, enough of them for a few
times `k` triples, and from more when too few rows come out; past a share of the predicate's
triples it is joined whole, as before. When another triple pattern with a constant subject or
object matches fewer than eight times `k` triples (`?o ex:product ex:p1 ; ex:price ?v`), the
pattern is joined whole from it and sorted instead, as the best values would seldom be its rows
(#1338). The pattern may be that one triple pattern alone
(`?t ex:speed ?v`), and the top-k may be a sub-select, also one that is only counted
(`SELECT (COUNT(*) AS ?n) { { SELECT … ORDER BY DESC(?v) LIMIT 20 } }`). This is for the
default graph, or one named graph when the pattern is inside `GRAPH <g>`, and the ids executor;
a predicate with more than about four million triples is left alone.

Each graph has value indexes of its own: inside `GRAPH <g>`, the range filter and the top-k read
the index of `<g>`'s triples (#533), so a query scoped to one graph is as fast as the same query
on the default graph. A query `FROM` one graph (or with one `default-graph-uri`) is read as that
query inside `GRAPH <g>` (#1707), so it is as fast. `GRAPH ?g`, and queries `FROM` several graphs,
which have to leave out the copies of a triple, don't use them.

## Saving and opening datasets

`engine.save(dir)` writes the data to a new dataset directory, and
`Engine::open_read_only(dir)` opens one memory-mapped and read-only (writes fail), with no load
step; `Engine::open_tripletrail(dir)` opens the same directory read-write, and creates it when
there is none. `dir` is the directory of one dataset, the one that holds `FORMAT` and `CURRENT`:
for a server with `--location /data`, the dataset `rail` is in `/data/rail`. `open_read_only`
answers "no store at …" for any other directory. In Python:
`engine.save(path)`, `Engine.open_read_only(path)` (or `Store.read_only(path)`, as in
pyoxigraph) and `engine.read_only`.

Validation, rules and entailment from the library are in
[validation-and-reasoning.md](validation-and-reasoning.md), GeoParquet in
[geoparquet.md](geoparquet.md).

## JavaScript client

`clients/js` (#223) is a client for browsers and Node 18 and later, over `fetch`, with no
dependencies and TypeScript types (`src/index.d.ts`). Releases publish it to npm as
`@matdata/tripletrail-client` (`npm install @matdata/tripletrail-client`, then
`import { TripleTrail } from "@matdata/tripletrail-client"`); from a checkout, import
`clients/js/src/index.js` by its path. Its tests start a `tripletrail serve` and run
against it (`cd clients/js && npm test`, with `TRIPLETRAIL_BIN` naming the binary when it is not
`target/debug/tripletrail`). A page on another origin needs the server started with `--cors <origin>` (see [CORS](server.md)).

```js
import { TripleTrail, toValues } from "./clients/js/src/index.js";

const kg = new TripleTrail("http://localhost:7878", { dataset: "kg", token: process.env.TOKEN });
await kg.update("INSERT DATA { <urn:a> <urn:b> 1 }");
const { variables, rows, incomplete } = await kg.select("SELECT * { ?s ?p ?o }");
```

| Call | Request |
|---|---|
| `new TripleTrail(url, {dataset, token, apiKey, headers, fetch})` | `token` as `Authorization: Bearer`, `apiKey` as `X-API-Key`; `dataset` is `ds` by default |
| `select(q, options)` | `POST /{ds}/query`: `{variables, rows, incomplete}`, each row a map from variable to SPARQL JSON term; `incomplete` when the row budget cut the answer (`partial: true`) |
| `ask(q)`, `construct(q, {accept})` | a boolean; RDF text (N-Triples unless `accept` names another format) |
| `query(q, {accept})` | the raw `Response` |
| `update(u, {bindings, usingGraphs, usingNamedGraphs})` | `POST /{ds}/update`: what it changed, net, as `{added, removed}` (and `version` and `replicas`, below), or `null` when the server doesn't say (a caller who may not read the whole dataset, a dataset on Oxigraph's store) |
| `graphs.get/put/post/delete(graph, …)` | the Graph Store Protocol on `/{ds}/data`; `null` is the default graph. The writes give `{version, replicas}` |
| `admin.ping/ready/server/datasets/dataset/stats` | `/$/ping`, `/$/ready` (no throw on 503), `/$/server`, `/$/datasets`, `/$/datasets/{name}`, `/$/stats` |
| `admin.createDataset(name, {type, location, mode, aliasOf, …})`, `admin.deleteDataset(name, {deleteFiles, force})` | `POST`/`DELETE /$/datasets` |
| `dataset(name)` | the same client for another dataset |

Query options: `bindings`, `defaultGraphs`, `namedGraphs` (the protocol's `default-graph-uri` and
`named-graph-uri`), `timeout` (seconds), `maxRows`, `partial`, `minVersion`, `signal` (an `AbortSignal`: on
Linux the server stops the query too).
An option that a call doesn't have is a `TypeError`.
`bindings` (#1722), for queries and updates, gives values to variables without writing them into
the text: `{ code: literal(input), station: iri("https://…") }`. They go out as the server's
[`$name` parameters](server.md), in the request's body. `literal(value)` takes text, a number
(`xsd:integer`, or `xsd:double` when it is not whole), a `bigint` or a boolean, and a language tag or
`iri(datatype)` after it. RDF/JS named nodes and literals, and the terms of a `select` row, are values
too. Anything else, such as plain text or `undefined`, is a `TypeError`. A value is matched as a term, as
in a query's text: `literal(0.5)` is a double and doesn't match a decimal `0.5` in a triple pattern.
A refused request throws `TripleTrailError` with `status` and `body`, and so does an answer that
breaks off before its end. The error's `timedOut` is true when the query's timeout passed, before the
answer began or during it. `toValue(term)` gives a
number (a `bigint` for an integer beyond 2^53), a boolean or the text of a term (of a triple term
its N-Triples text, `<<( <urn:s> <urn:p> "o" )>>`), and `toValues(result)` does that for every row.
In a row itself the `value` of a triple term is an object with `subject`, `predicate` and
`object`; the type `Term` tells the kinds of term apart by `type`.

A replica may lag its leader by a moment. To read your own write from one, give the write's
`version` as `minVersion` (#2099), also for `graphs.get`:

```js
const leader = new TripleTrail("http://leader:7878", { dataset: "rail", token });
const replica = new TripleTrail("http://replica:7878", { dataset: "rail" });
const { version } = await leader.update("INSERT DATA { <urn:a> <urn:b> 1 }");
await replica.ask("ASK { <urn:a> <urn:b> 1 }", { minVersion: version }); // true
```

The replica waits until it holds that write. If it doesn't within 10 seconds, or follows another
leader by now, the call throws a `TripleTrailError` with status 503: read from the leader then. The
version is there for datasets on disk, `replicas` (how many replicas hold the write) on a server with
`--sync-replicas`. `lastVersion` of the client is the version of the newest write made with it, also
when `update` gives `null`. See [read replicas](server.md) for the headers behind this.

In Node, `graphs.put` and `graphs.post` also take a stream, which is sent as it is read. A large
file then never is in memory as a whole:

```js
import { createReadStream } from "node:fs";

await kg.graphs.put("https://example.org/network", createReadStream("network.ttl"));
```

