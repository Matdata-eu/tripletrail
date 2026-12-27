# Spatial index

Phase 0 measured spatial FILTERs as full scans: about 2.4 µs per geometry, so roughly 0.5 s per
query at 240k geometries, whatever the size of the result. This adds an R-tree and a query
rewrite that uses it.

## How it works

`tripletrail-spatial::SpatialIndex` collects every geometry literal in the store (`geo:wktLiteral`,
`geo:geoJSONLiteral`, `geo:gmlLiteral`, `geo:kmlLiteral`, H3), whatever predicate carries it,
parses each distinct literal once, and bulk-loads its envelope into a packed R-tree. The
TripleTrail store keeps geometry literals as their own kind of term, so it finds them from the quad
ids and decodes only the geometries; Oxigraph's store is scanned. Geographic geometries (CRS84,
EPSG:4326) and every projected geometry whose CRS transforms to CRS84 share one tree in the
lon/lat frame (#669, decision record 0011): a geographic geometry by its own box, a projected one
by its frame box, the box of its vertices and densified edges in CRS84 that the store saves with
the checkpoint (#522). Each entry keeps the tag of its source CRS (one byte beside its slot), so a
test that does not cross CRSs reads only its own CRS's entries. A CRS with no transform here
(and a geometry whose frame box would leave the globe or span more than 180 degrees) keeps a
tree of its own, in its own coordinates. Literals that are not valid, or are empty, are skipped
and counted.

Many datasets put their geometries on their own predicates (GeoNames, LinkedGeoData, CORINE,
osm2rdf), so the index is not limited to `geo:asWKT`. `IndexedPredicates` limits it to some
predicates (`only`) or leaves some out (`except`), for large geometries no query tests
spatially; set it with `Engine::set_indexed_predicates`, or the server's `--index-predicate` and
`--no-index-predicate`.

`rewrite_query` runs on the parsed query before evaluation. It looks for a FILTER conjunct of one
of these forms, where `?w` is the object of a triple pattern in the filtered pattern whose
predicate the index covers (a variable predicate when it covers every predicate). Values of `?w`
that are not geometry literals are an error for every spatial function, so the FILTER rejects
them anyway and the candidate block loses no row. Nearest-neighbour queries need every value of
`?w`, errors included, so they still need `?w` bound by `geo:asWKT`:

| Form | Candidates |
|---|---|
| `geof:sfIntersects / sfWithin / sfContains / sfTouches / sfCrosses / sfOverlaps / sfEquals / ehCovers / ehCoveredBy (?w, C)`, either argument order, and the `st:ST_*` equivalents | envelope of `C` |
| `geof:distance(?w, C [, unit]) < d` or `<= d`, either side | envelope of `C` grown by `d` metres |
| `st:ST_DWithinSphere(?w, C, d)`, `st:ST_DistanceSphere(?w, C) < d` | envelope of `C` grown by `d` metres |
| `st:ST_DWithin(?w, C, d)`, `st:ST_Distance(?w, C) < d` | envelope of `C` grown by `d` CRS units |

The distance, its bound, its unit or the constant geometry may also come through a variable of
the FILTER's own group (#727), as people often write them: the variable is read as its value
when the group binds it the same in every row, by a `BIND` of a constant or a `VALUES` block of
one row (`BIND(30 AS ?d) FILTER(geof:distance(?wa, ?wb, uom:metre) < ?d)`, `VALUES ?u {
uom:metre }`, `BIND(C AS ?p)`), and as the distance itself when a `BIND` computes it
(`BIND(geof:distance(?wa, ?wb, uom:metre) AS ?d) FILTER(?d < 30)`) from variables bound where
the `BIND` stands. The `BIND`s stay, so their variables are still returned, except a distance
`BIND` that the join answers (see below). Bindings under an `OPTIONAL`, a `UNION`, a `MINUS` or
a sub-select, and `VALUES` blocks of more rows, are not read: the FILTER keeps the variable, and
so is a `BIND` of an expression over the distance (`geof:distance(...) / 1000`) or a distance
`BIND` whose variable another pattern of the group also binds (where the `BIND` fails, that
pattern gives the variable its value). On 40,000 random points in a 0.5° box (a release build on
4 cores, the median of five runs, `--result-cache-mb 0`), the join's 42,424 pairs within 30 m
take 60 ms inline; within 2x of that are the bound from a `VALUES` (72 ms) or a `BIND` (73 ms)
and the unit from a `BIND` (60 ms). Selections of the 5 points within 300 m of a constant point
take 1.0 ms inline and 0.8-1.2 ms through a distance `BIND`, a `BIND` of the point or a `VALUES`
of it. Before, the joins ran past a 15 s timeout and the selections took 83-108 ms (#727).
`geof:sfWithin(?a, geof:buffer(?b, d, u))` is not read as a distance.

A distance `BIND` of the very call the join compares (the same function, the geometries in the
same order, the same unit) takes the distances the join measured (#1016): a join on term ids
hands them to the evaluation as a column of its table, with the values the `BIND` gives, and the
`BIND` is dropped. Before, it computed each row's distance again and took 184 ms, about 3x the
inline form. Timed with `crates/tripletrail/examples/distance_bind.rs` (the engine without the
server, the median of five runs, two rounds), the `BIND` form now takes 65-79 ms against 61-80
ms inline (202-222 ms before), and the inline FILTER with the same `BIND` 71-77 ms (206-229 ms
before). Within 150 m (97,958 pairs, most of them of two different points) the `BIND` form takes
249-257 ms against 141-196 ms inline (627-655 ms before). A `BIND` of another call (another
unit, the geometries the other way round), or next to a join answered other than on term ids,
still computes its own.

The tests of a group that do not read a `BIND`'s variable are planned under that `BIND`, on the
triples of the group, also when another test reads the variable or when more triples or an
`OPTIONAL` follow the `BIND`.

A test between two geometries that both come from one sub-select, inner group or `UNION` of the
group is planned in there, in one join with the tests it already has. Around a sub-select with a
`LIMIT`, an `OFFSET` or a `GROUP BY`, it is a test of the rows that the sub-select gives.

A join on a geometry that a `BIND` computes with a `geof:` or `st:` function, such as
`BIND(geof:buffer(?rw, 500, uom:metre) AS ?buf) FILTER(geof:sfWithin(?w, ?buf))`, computes each
geometry once for its box, as the box of a stored geometry is read, and once more when the join
tests it (#1796, #2438). The computed geometries are not held, so any number of them fits the
query's memory as stored ones do. With 40,069 buildings and 44,521 parcels, "the centroid lies in
the parcel" takes 0.17 s, against 0.11 s for "the building lies in the parcel". Where the query
also reads the computed geometry and its side has at most 10,000 rows by the estimate, that side is
evaluated once, its geometries probe the index, and the block holds them. The call written in the FILTER itself,
`FILTER(geof:sfWithin(?w, geof:buffer(?rw, 500, uom:metre)))`, is planned the same way (#1914). It does not matter where in the group the `BIND` stands, as long as what it reads
is not connected to the other geometry, and both geometries of the test may be computed. The
evaluator still tests every pair when the `BIND` stands under an `OPTIONAL`, for the tests that
hold between empty geometries (`sfEquals`), and, past 10,000 rows, when that side has a `UNION`, an
`OPTIONAL`, a `MINUS` or another `BIND` that the computed geometry does not read, or in a query with a dataset of its own (`FROM`) or of a user who
may read some graphs only.

A geometry that a sub-select computes (`{ SELECT ?d (st:ST_Union(?g) AS ?u) { … } GROUP BY ?d }`)
or that one of TripleTrail's own services gives, such as the cells of `st:ST_SquareGrid`, probes
the index as well: that side is evaluated once and the block holds its rows, up to 10,000 of them
(#2438). With more, or with a blank node among them, every pair is tested.

It then replaces `FILTER(e) { P }` with `FILTER(e') { VALUES ?w { candidates } P }`. Every
candidate has passed the test itself, on the geometry parsed once for the index, so the test is
taken out of `e` (`e'` is the rest of the FILTER, and without a rest there is no FILTER): every
row the block lets through passes it, and evaluating it again on each row would only parse and
test the same geometries a second time. A metre margin on
geographic data is converted to degrees conservatively (110 km per degree, widened for longitude
by the latitude). Geometries in other CRSs are candidates too, as described under [CRSs](#crss).

The Egenhofer and RCC8 relations are rewritten like their Simple Features counterparts. Not
rewritten: `sfDisjoint`, `ehDisjoint` and `rcc8dc` (most geometries qualify), a test in the group
around an `OPTIONAL` of a `?w` that only the `OPTIONAL` binds, and anything inside a `SERVICE`.

### Joins between two variables

A conjunct testing two variables, `geof:sfIntersects(?w1, ?w2)` or `geof:distance(?w1, ?w2) < d`,
becomes `VALUES (?w1 ?w2) { candidate pairs }`. The pairs come from probing the R-tree with each
geometry of one side:

- If a constant test in the same FILTER already narrows one variable (a window), that side is
  probed and the other side is left to the join.
- Otherwise, if the two variables are bound by parts of the pattern that share no variable, each
  side is evaluated on its own (a `SELECT DISTINCT ?w` over its triples) and the smaller side
  probes, keeping only partners from the larger side.
- Otherwise, if the pattern gives at most four times as many rows as there are geometries by the
  estimate (`?a ex:nr ?n . ?b ex:nr ?n`, #2439), the FILTER tests those rows.
- Otherwise every indexed geometry probes, up to 2 million candidate pairs; beyond that the
  FILTER is left to the evaluator. With the cost model and from 2000 indexed geometries, this
  join of every geometry with every other is swept instead (below). The sweep's time grows
  with its input and output, so only memory bounds it: beyond 5 million result pairs the
  FILTER is left to the evaluator (the 3.4 million pairs of the all-pairs join below took
  3.4 GB at peak).

When both sides are large, the cost model answers the join with a sweep-line join instead of
probing the R-tree once per geometry:

1. Each side's geometries are boxed (parsed geometries are cached), in parallel; the side that
   would have probed gets its boxes grown by the distance margin, exactly as for a probe
   (metres to degrees on geographic data, wider in longitude by the latitude). A side that was
   not evaluated takes the boxes of every indexed geometry. Geometries are grouped by
   coordinate space, like the index's trees.
2. The sweep axis (x) is cut into stripes holding about the same number of boxes, 4 per core.
   A box goes into every stripe its x range meets.
3. Each stripe is swept on its own, on every core: both sides' boxes in `minx` order, each side
   keeping its active set (boxes not yet closed at the sweep position). A box opening is tested
   against the other side's active boxes, after dropping those that closed before it. A pair
   is reported only by the stripe holding the lower-left corner of the two boxes'
   intersection (the larger `minx`), so a pair met in several stripes comes out once.
4. Each pair of meeting boxes gets the same exact test as a probe's candidate (the function
   itself, and the constant tests of the FILTER left to it), still on the stripe's core.

The pairs, and so the results, are those of the nested loop. As for a constant test, the
two-variable test is taken out of the FILTER: the block holds exactly the pairs that pass it.

On the tripletrail store, when both sides are triple patterns the join runs on term ids (#167):
each side's rows are read on ids, and its geometries enter the sweep as their bounding boxes,
read from the checkpoint. A checkpoint saves the box of every geometry whose binary record is
longer than 64 bytes (anything but a point or a short line) next to the records, so reading the
boxes of a side doesn't read its records: for 33 million landuse polygons that is about 1 GB
instead of about 30 GB. Pieces written before this keep reading the box from the record until
they are written again. The join then runs in two passes (#2):

1. The sweep reads the boxes of both sides and parses only the smaller side's geometries (the
   probe side, kept in the store's cache as usual). A pair is a candidate when a part of the
   probe comes near the other's box: a point, or the box of a segment of a line, grown by the
   margin. A long or bent line's box covers many polygons it never comes near, which this
   leaves out. A probe with an area keeps every pair whose boxes meet.
2. The candidates are grouped by the larger side's geometry, in id order, and tested on every
   core: each of those geometries is read once, in about the order the store keeps them, and
   is not kept in the cache.

So a join of 1.25 million tracks with 33 million landuse polygons reads only the polygons near
a track, each once, and holds few of them at a time (#754). On a synthetic set of 8 million
polygons and 308,000 lines (`cargo run --release -p tripletrail --example landuse_join`), the
join answers in 23 to 26 s at 6 GB peak; before, it kept every polygon it tested and ran out of
the machine's 15 GB. Beyond 64 million candidates (1 GB), the probe side is split in two along
x and each half is swept again against the polygons within its reach, until each part's
candidates fit (#340). Within a `--query-memory` under 16 GB the parts are smaller, for their
candidates to take about an eighth of it, though never under 1 million candidates (#1688).
Before #340, the pairs were then tested as the sweep found them, which kept
every polygon it read: on the synthetic set above with 2 million polygons and the cap lowered to
300,000, the join took 4.4 s at 3.4 GB before and takes 4.4 s at 450 MB now. On OSM Europe
(1.25 million tracks, 33 million landuse polygons) the heap reached 55 GB on a 64 GB machine
and the join timed out. Only a single probe geometry with more candidates than the cap still
tests them as they are found. A constant test of the FILTER still parses its side's geometries
first. This join
doesn't read the R-tree, and so doesn't wait for the index to be built or loaded.

### Exact tests

The exact tests run on the parsed geometries (`tripletrail_geo::geom_predicate`), the index entries'
for indexed candidates, not on RDF terms through the text-keyed parse cache. The relations take
fast paths before the full DE-9IM `relate()` of the `geo` crate, which builds a topology graph
of both geometries on every call:

- a point against a polygon is a point-in-polygon test, against a line an on-segment test, and
  against a point an equality; the DE-9IM matrix of these cases is fixed by the point's
  position, so every relation (Simple Features, Egenhofer, RCC8) is answered from it;
- `sfIntersects` and `sfDisjoint` of a point, line or polygon with a polygon look for a vertex
  inside the other geometry or a crossing pair of edges, and never build the matrix.

A polygon's edges are indexed once, in horizontal bands, and kept with its parsed geometry, so a
polygon met by many candidates (a region in a join) is prepared once. A geometry of 16 or more
coordinates that is tested against one in another coordinate system also keeps its coordinates in
that system, for the first such system only (#2439): at most as much again as the geometry itself.
The index nested loop
tests its candidate pairs on every core, as the sweep does. When one side of a join is clearly
smaller and probes, the other side is still evaluated if it is at least 4 times smaller than
the index: candidates of other classes found in the same place (track elements and signals in
a region, for operational points) are then skipped before their exact test rather than in the
final join.

A FILTER with several two-variable tests gets a pair block for each (#1478): a chain
(`?a`–`?b`–`?c`) or a cycle (the triangle `?a`–`?b`–`?c`–`?a`) of relations, in the FILTER form or
as relation triples (`?a geo:sfIntersects ?b . ?b geo:sfIntersects ?c`). The first is planned
as above. A later one whose side an earlier block binds, as a variable of the block or through
its side's triples (the feature whose geometry it is), probes the index with that block's
geometries only, an index nested-loop join, or sweeps them when both are large; the new block
joins the earlier one on that variable. The relation that closes a cycle finds both of its
variables bound and becomes a block joined on both. The `VALUES` blocks of one FILTER
together stay under 5 million pairs; each join on term ids (below) has its own cap of 128 M
term ids instead. Past that, the remaining tests are checked by the FILTER on the joined rows,
as before, and a slow query notes it in the log. On 5,000 squares of side 2 in a 100 x
100 box, a chain of two relations (463,000 rows) takes 0.45 s, the same from 10 seed features
10 ms, and the triangle 0.7 s; each timed out at 30 s before, testing the second relation on
every row of the first. The VALUES blocks are placed first in a left-deep join, and each following join
operand is picked to share a variable with what is already joined, so evaluation starts from the
candidates instead of the cartesian product of unconnected parts.

### Joins on term ids (TripleTrail store)

On the TripleTrail store, a two-variable test whose sides are plain basic graph patterns is
answered without the evaluator and without decoding a term:

1. each side is joined on term ids by the store (`Snapshot::join_ids`: triples from the
   smallest, each by a hash join over one scan of its permutation or an index nested loop,
   whichever costs less). The FILTER's tests of one side's variables alone that the id kernels
   evaluate (`STRSTARTS(STR(?w), "<http://www.opengis.net/def/crs/EPSG/0/25832>")`, which keeps
   one of the CRSs a feature has its geometry in) drop that side's rows as it is read (#784), so
   the literals they leave out are neither swept nor tested; the FILTER still tests them. Under
   the union default graph a side reads every graph, each triple once (#784);
2. the distinct geometry ids of each side are looked up in the store's parsed geometries, the
   constant tests left to the FILTER drop those that fail them, and the two sets are swept with
   the test's margin on the side with fewer geometries;
3. every pair of rows sharing a passing pair of geometries becomes a row of a result table of
   term ids, which the evaluation reads through virtual triples
   `_:row <urn:tripletrail:table:N:C> ?var` that the snapshot answers from the table. The table
   replaces both sides, so nothing is looked up again.

There is no pair cap: the table holds up to 128 M term ids (1 GB), beyond which the join falls
back to the `VALUES` path. Tables are registered on the thread that rewrites the query and taken
by the snapshots of its evaluation; they are dropped when the query (or update) ends. The
explain output shows the decision as `join ?a (n rows) x ?b (m rows) on term ids: ...`. With
the sweep join turned off, on Oxigraph's store or with a query dataset, joins go the `VALUES`
way described above. A join inside `GRAPH <g> { … }` is planned as the join of two patterns that
each name the graph, and so on ids. For `GRAPH ?g { … }` only the tests are taken out: its two
sides must come from the same graph, so the join reads the geometries each side takes over all
graphs, pairs those, and the evaluation keeps the pairs of one graph. On a synthetic graph of 90 multipolygons of up to
10,000 vertices (147,000 characters of WKT) and 11,000 lines, each in three CRSs, in 30 named graphs read as the union
default graph (`cargo run --release -p tripletrail --example contains_join`, with
`GRAPHS=30`), the `sfContains` join of the EPSG:25832 literals took 0.45 s on 4 cores, where it
ran out of 16 GB of memory before #784 (5 s in the default graph, pairing all nine CRS
combinations), and the same count as a box filter plus a test per pair in a `BIND` (26 s).

Aggregates over a plain basic graph pattern (`SUM(geof:metricLength(?w))` over every linear
element) are evaluated the same way: the pattern is joined on ids and the functions read each
geometry by its id, parsed, instead of by its text.

`geof:dimension`, `geof:geometryType`, `geof:isEmpty`, `geof:metricLength` and `geof:metricArea`
of a variable are read the same way in a `FILTER` or a `BIND`, on the query threads (#1692).

On benchmark v2 (large set, 4 cores), against the previous `VALUES` path:

| Query | Before | On term ids | PostGIS | QLever |
|---|---:|---:|---:|---:|
| `agg_total_length` (344k elements) | 0.72 s | 0.35 s | 0.33 s | 0.32 s |
| `join_signal_ne_20m` (316k pairs) | 5.4 s | 1.5 s | 1.07 s | 3.6 s |
| `join_op_region` | 0.56 s | 0.17 s | 0.06 s | 0.45 s |
| `agg_length_region` | 5.9 s | 1.9 s | 5.2 s | |

### Joins inside OPTIONAL, EXISTS and NOT EXISTS

`?p … ?wp OPTIONAL { ?b … ?wb FILTER(geof:sfWithin(?wb, ?wp)) }` tests a geometry of the group
around it. The evaluator would test every pair, so the join gets both sides (#2437): the distinct
values of `?wp`, from the triples of the group around it, are a sub-select inside the `OPTIONAL`,
the test is planned there as any join between two variables, and the result meets the outer rows
on `?wp`. `FILTER NOT EXISTS` with such a test becomes a `MINUS` of the values of `?wp` that have a
match, and `FILTER EXISTS` a join with them. With 28,900 parcels and 26,010 buildings, one
building in each of nine parcels in ten, the plain join takes 0.08 s, and the parcels with their
buildings and the parcels without one 0.18 s each.

The query is evaluated as written, pair by pair, when:

- the two sides share another variable, such as `?b ex:parcel ?p`: its rows are looked up from it;
- the outer rows may leave the geometry unbound, compute it with a `BIND`, or come only from a
  sub-select with a `LIMIT` or from a `SERVICE`;
- the test is not a conjunct of the FILTER of the `OPTIONAL` or `EXISTS`, or the `EXISTS` itself
  is not one of its FILTER (`?x || EXISTS { … }`), or another conjunct of that `EXISTS` reads
  `RAND()` or a user-defined function;
- all of it is inside a `GRAPH ?g`, or the `EXISTS` is inside any `GRAPH`.

### Relation triples

`?a geo:sfIntersects ?b` (any relation above) follows the GeoSPARQL Query Rewrite Extension. Each
side becomes its geometry literal: its own `geo:asWKT` if it is a geometry, its default geometry's,
or any geometry's if it has no default geometry. The relation is then a FILTER on those literals,
which goes through the same planning as a written FILTER. A join on term ids reads each way to
look a geometry up as rows of its own (#2439), so only the geometries of the classes in the group
are joined; a small side that meets few geometries in the index probes it instead. If the store
asserts relation triples with that predicate, the original pattern is unioned in. The rewrite ends
in a `DISTINCT` (a feature with several geometries matches once); the pattern's blank nodes are
kept in it as variables of their own and dropped after it, so the rows that differ in a blank node
alone stay apart (#1542). The "no default geometry" branch uses `MINUS` when the side is a
variable: `FILTER NOT EXISTS` was evaluated once per row and made the all-pairs query 100 times
slower. The branch is left out when the store has no `geo:hasDefaultGeometry`.

The relation triples are planned with their whole group (#1518), as the FILTER form is: the
group's other triples, also those a `VALUES` between them puts in another BGP, and its `VALUES`
narrow the relation's sides before the index is probed. `VALUES ?a { … 10 features … }
?a geo:sfIntersects ?b` on the 5,000 squares above takes 10 ms rather than 1.2 s (a sweep of
every pair, joined with the seeds afterwards), and a chain of two relations from the same seeds
22 ms rather than 5.9 s. A `VALUES` with a repeated row or an unbound value, or a BGP with a
blank node, stays outside the rewrite (it ends in a `DISTINCT`, which would merge its rows), and
is joined afterwards as before.

### Nearest neighbours

A SELECT whose solutions are ordered first by ascending `geof:distance(?w, C [, unit])`,
`st:ST_Distance(?w, C)` or `st:ST_DistanceSphere(?w, C)` (directly, or through a variable bound to
it) and cut by `LIMIT k` is answered by growing a radius `r`, starting at 10 (metres or CRS units)
and multiplying by 4. Each round runs the query with `?w` restricted to the geometries within `r`
(from the index) and keeps it if it returns `k` rows: every row it left out is farther than `r`,
so it sorts after those `k`. The radius is searched in every tree whose geometries the
distance transforms to (see [CRSs](#crss)). Rows whose distance is an error (an invalid or empty
literal, a tree whose CRS does not transform) are always kept, because SPARQL sorts errors before
every value. An `st:` distance refuses other CRSs; those geometries are left out instead of sorted
first, where they would fill the answer ahead of the nearest geometries on any dataset that mixes
CRSs (#520). `last_spatial_stats().other_crs` says how many were left out, and the server logs it
(`tripletrail-spatial: nearest geometries: left out N in another CRS …`). The rounds stop when the
radius takes in every geometry it searches; after 16 rounds the plain query runs.

### CRSs

The geometries of every CRS that transforms to CRS84 are in the frame tree. A `geof:` test or
distance between geometries in two CRSs transforms the second into the first's CRS (#525), so the
index looks at the other CRSs' geometries too, in that one tree:

- A constant test takes the constant's box (grown by the margin) into the frame once: the box's
  boundary, 8 points a side, transformed, with 1% added for the curves between them, and a box
  that does not transform (it reaches past what the projection covers) takes in everything. It
  reads the entries of its own CRS for an `st:` function or with `--strict-crs`, and of every CRS
  for a `geof:` test. A distance is measured in the first geometry's CRS, which may be another
  projected one, whose metres differ from those on the ground by its scale (well under 0.9 for
  ETRS89-LAEA far from its centre): a distance test across CRSs searches the entries of each
  CRS in the frame apart, the box grown by the margin in the coordinates the distance is
  measured in and then taken into the frame, so no fixed allowance is needed. In Mercator
  and the other projections of the whole world,
  where metres are measured on the ground, the margin is widened by the projection's scale at
  the latitude it reaches (#1795). Trees of CRSs with
  no transform are searched as before: the box transformed into theirs, when it can be.
- A join against every indexed geometry sweeps the probes in the frame (an indexed probe of a
  test with no margin by its frame box, with no transform) against the frame tree's boxes as
  they are; for a distance across CRSs, against each CRS's entries apart, as above.
- A join of two query sides on term ids whose geometries are all in one CRS is swept in that
  CRS's coordinates, where a line's segments refine the candidates. One whose sides mix CRSs,
  for a test with no margin (`geof:sfIntersects` and the other relations), sweeps every
  projected geometry by the frame box the store saved for it, with no transform (a Lambert 72
  class against a CRS84 class of 90,000 each: 0.8 s instead of 5.9 s, debug build); one without
  a saved box (written since the last checkpoint, or in a store kept in memory), and every
  geometry of a distance join across CRSs, is transformed into the probes' coordinates as
  before.
- The nearest geometries are searched in each CRS whose distances are numbers (one of its
  geometries tells); the first radius comes from the frame tree, around the constant's centre
  in lon/lat.

Every candidate is tested exactly, so the answers are those of the evaluator, and of an explicit
`geof:transform`. One exception: a single geometry that does not transform although its tree's CRS
does (it lies past what the projection covers) is an error in the evaluator, which sorts it first
in a nearest-neighbour query; the index path leaves it out, as it is not within any radius. Trees in a CRS that does not transform, and every other tree for an `st:`
function or with `--strict-crs`, are not searched: the test is an error for all their
geometries.

### Cost model

The choices above are fixed rules. With statistics (the default in `Engine`), the rewrite makes
three of them from cardinality estimates instead:

- **Triple patterns**: how many triples match, constants bound and variables free. The TripleTrail
  store answers from the block index of the quad permutation the pattern would scan: every block
  but the last holds 32 quads, so only the two blocks at the ends of the range are read, plus the
  write delta, and the count is exact. Oxigraph's store has no such count, so the matches are
  counted, stopping at 250,000. The engine caches the counts and drops those of a predicate when
  a write it knows of touches it (all of them on `load` and `invalidate`).
- **A join of patterns**: connected operands (through variables or blank nodes) are estimated
  by the smallest one, as joins through features and geometries are mostly one to one;
  unconnected groups multiply, a UNION adds up. For the rows binding a constant test's
  variable, triples alone are estimated by the TripleTrail store as its join planner does
  (#209): from the triple with the fewest matches, times the matches per value of each next
  triple, read from the per-predicate fanouts kept with the quad indexes. So
  `?v ex:country ?c . ?o ex:vendor ?v . ?o geo:hasGeometry/geo:asWKT ?w` counts a row per
  offer, not one per vendor, and a window over the offers is injected.
- **Index candidates of an envelope**: each R-tree has a 64 x 64 grid histogram of its entries'
  bounding-box centres, with the mean bounding-box size; the estimate sums the cells the
  envelope (grown by the mean half size) overlaps, by the share it overlaps. Below 4096 the
  R-tree entries are counted instead (no geometry tests). The histogram is built on the first
  estimate and dropped when the index is patched. The grid spans the bulk of the centres, from
  the 0.5% at either end of each axis (read from a sample of up to 65,536 entries), and the
  entries beyond it are counted in the edge cells; the mean size leaves out the largest 0.5%
  (#436). A few geometries far from the others would otherwise put every box in one cell: RINF
  holds 178 schematic drawings in pixel units (x up to 138,448) and a point at -100,000,000,
  which made a box of Brussels with 425 geometries an estimate of 227,275, so its test was left
  to the FILTER over all of them.

The decisions:

1. **Constant test: VALUES or not.** The candidates are injected only if the index estimate is at
   most half the estimated rows of the operands binding the variable (always at 32 or fewer).
   A test that takes in most of the store, or whose variable the rest of the pattern pins to a
   few rows (`?op era:opName "X"`), is left to the FILTER: each candidate costs an exact test at
   planning, a lookup and the FILTER again, where the FILTER alone costs one test per row. A
   constant test left to the FILTER still narrows a join of the same FILTER: geometries failing
   it are neither probed nor paired.
   The entries a constant test passes are kept with the index until it is patched, keyed by
   the test as written and its constant: the map counts the facets of every collection in one
   box with a few queries each, a test per geometry path in each, all against that box (#436:
   90 ms each on RINF). Each kept entry takes 4 bytes (its slot in the index, not its WKT),
   plus the key; when they would pass 64 MiB, all are dropped. They are counted in the
   spatial index's memory in `/$/stats`.
2. **Join: which side probes.** If one side is estimated at least 4 times smaller than the
   other (a side narrowed by a constant test counts with its exact size), only that side is
   evaluated and it probes; the other side is not evaluated, and its candidates are checked by
   the final join. Otherwise both sides are evaluated and compared, as before.
3. **Order of the candidate block.** Oxigraph's optimizer orders joins by guesses from which
   positions are constants: `?f a ex:C` is 1001 rows to it, whatever the data, a VALUES block
   its real size. When a lone candidate block is bigger than the guess for the triple the
   optimizer would start from, but smaller than that triple's estimate, the block and the
   triples binding its variables become `LATERAL(VALUES, triples)`, so each candidate is looked
   up in turn. Only plain triples go under the `LATERAL`, where binding the candidates first
   cannot change their solutions. When the triples joined to the block fall into groups that
   only the block connects (the two sides of a join), the optimizer joins each group and then
   takes their cartesian product: the block is pinned when it is smaller than the product of
   the groups' estimates.
4. **Join: index nested loop or sweep.** Once the geometries of each side are known (the
   probe side, and the other side or, if it was not evaluated, every indexed geometry), the
   sweep-line join is used when the smaller side has at least 2000 geometries and the larger
   at most 32 times as many: below that, the probes are few and cheap; above it, the sweep
   would sort a whole side to meet a few geometries the R-tree reaches directly. With the
   fixed rules, joins always probe.

`RewriteStats` (`Engine::last_spatial_stats()`) counts the skipped tests (`skipped`), the
constant tests whose `VALUES` block would pass the query memory (`values_over_memory`; of
those, `id_blocks` joined as a table of term ids instead, the rest left to the FILTER, see
`docs/server.md`), the join
sides evaluated (`sides_evaluated`), the swept joins (`sweeps`) and the pinned blocks
(`pinned`), and lists each decision
with its estimates (`decisions`); `Engine::explain` and the server's `/explain` include them.
`Engine::set_cost_model(false)` goes back to the fixed rules, `Engine::set_sweep_join(false)`
keeps the cost model but probes in every join, and
`Engine::estimate_triples` gives the estimate of one pattern.

The `Engine` builds the index on the first spatial query. After a write whose changed quads it
knows (`load_quads`, `insert`, `remove`, and `update` on the TripleTrail store), it adds and removes
the changed geometry literals in the trees, checking the store so that a literal stays as long
as some quad with an indexed predicate still has it. After any other write (`load`, `update` on Oxigraph's
store) it drops the index, which is rebuilt on the next spatial query, or at once, in the
background, after `Engine::warm_up` (which the server calls at start: the index is then ready
before the first spatial query, see `/$/status`).

### Timeouts and services

The rewrite runs before evaluation and can take a while (it evaluates join sides and tests
candidate pairs), so an engine with a cancellation token (`Engine::with_cancellation_token`, the
server's `--timeout`) checks it between candidate tests and stops: the query or update then
fails as cancelled (HTTP 503) instead of planning on past its deadline. A join on term ids
checks it too while it reads its sides' geometry boxes and while it sorts and sweeps them, and
a join whose side was given up on for the timeout ends there: it does not fall back to probing
the index, which would evaluate both sides again and, on a large dataset, run for minutes past
the timeout (#338).

A join on term ids that has run for 5 s logs each of its steps to standard error as the step
ends (#340), so a join cut off by its timeout still shows where its time went:

```text
tripletrail-spatial: slow join, at <seconds> s: side read: ?w1 <n> rows (<n> geometries)
tripletrail-spatial: slow join, at <seconds> s: sides read: ?w1 <n> rows (<n> geometries), ?w2 <n> rows (<n> geometries)
tripletrail-spatial: slow join, at <seconds> s: <n> probes swept against <n> geometries: more than 67108864 candidates
```

A join cut off while it reads a side says which one (`cut off while reading side ?w2`); a side
the store did not offer on term ids says so (`side ?w2 not read on term ids; joined another
way`). A side whose intermediate rows would take more than `--query-memory` (33.4M land-use
features at 1B triples) is joined in parts of the values of its smallest triple's subject,
each part within that memory, rather than given up on (#340); a part whose join still gives up
(a few features with two geometries take a part past what it was sized for) is read again in
halves. Within `--query-memory` the join
holds the side estimated smaller whole, in at most half of it, and sweeps the other against it
in parts of a quarter of it, the pairs' rows added to one table; when the held side, a part and
the table would pass the memory, the join stops (`past the query memory`) and the query fails
with the memory error (#811). It stops at the first pairs past what is left, without finding
the others (#1688). A join that is not on term ids writes its pairs as a block of values. The
size of the block is known before it is written: a geometry in many pairs, such as a large zone
with everything inside it, is written once rather than for each pair when that saves much, and a
block past the query memory is not written.

A side's group may hold one sub-select beside its triples (#1688). It is evaluated on its own,
and its rows, as term ids, start the join of the side, a part of them at a time. A sub-select
estimated at least 50 times smaller than the other side (a `LIMIT 10`) probes the index with its
few geometries instead, unless the pairs then pass the query memory. The steps
are reading each side, the constant tests, each sweep (with its candidates, or
"more than" the cap when the probes are split), the tests of the candidates and the table of
rows.

A join side may start from a `SERVICE`, such as a route from the in-process `pgr` service. The
planner (`plan.rs`) starts the join from the service rows and looks up the triples connected to
them once per row, with `LATERAL` joins, instead of Oxigraph's join with a full scan of those
triples (a variable bound by `BIND` is no join key for it). On bench v2's `mixed_route_signals`
(a route, then the main signals within 50 m of its elements) that took the large set from 17 s
to 0.8 s, under PostGIS's 1.16 s.

## Results

Synthetic ERA-shaped network, `tripletrail-bench 100 100 10`: 242k geometries, 2.9M triples, 4 cores.
Median of 5 runs for the indexed column.

| Filter | Hits | Full scan | Indexed |
|---|---:|---:|---:|
| sfIntersects, large polygon | 1269 | 520–790 ms | 25–28 ms |
| sfIntersects, small window | 24 | 420–520 ms | 0.6–0.9 ms |
| geof:distance < 2 km | 9 | 460–570 ms | 0.2–0.3 ms |
| ST_DWithinSphere 3 km | 26 | 530–570 ms | 0.3–0.5 ms |

Building the index takes 2.3–2.9 s for 242k geometries. About 1.1 s of that is reading the
`geo:asWKT` quads from Oxigraph's in-memory store (about 4.5 µs per quad), about 0.6 s is WKT
parsing (spread over all cores) and about 0.3 s is the R-tree bulk load. The large-polygon query
is dominated by evaluating the remaining FILTER and joins for its 1269 hits.

### The packed R-tree (#393)

Each tree is packed once, sort-tile-recursive: the entries are sorted by the centre of their box
along x, cut into vertical slices, each slice sorted along y, and every 16 entries share one box in
the level above, up to a single root. An entry is a box in `f32`, rounded outwards, and the slot
of its literal: 20 bytes, kept in one flat vector, and the levels above add about 5% to that.
Geometries inserted later go into a small `rstar` tree beside it, and removed ones are marked as
removed; once the changes pass an eighth of the entries (or 1,024), the tree is packed again.
Window queries read both, and nearest-neighbour queries merge both in order of distance.

It replaced an `rstar` tree, whose nodes cost about 47 bytes an entry. On OSM Norway (store from
`bench/`, two alternating runs each) the index's size in `/$/stats` went from 17,754,578 to
8,450,792 bytes, the server's anonymous memory at start from 137–141 MB to 123–124 MB, and every
query answered the same rows, at the same speed (warm best times: k nearest 9.9–11.2 ms before,
9.0–10.7 ms after; a window over Oslo 50.8–56.7 ms before, 48.5–52.7 ms after). On 4 million
random boxes, the pack takes 0.42–0.48 s instead of 0.68–0.77 s, 2,000 windows 275–281 ms instead
of 293–315 ms, and 2,000 10-nearest queries 23 ms instead of 39–42 ms.

Joins, same data, one run:

| Join | Rows | Time | Of which index lookups |
|---|---:|---:|---:|
| elements in a small window × elements they intersect (FILTER) | 72 | 2.9 ms | 1.0 ms |
| all pairs of intersecting elements (`?a geo:sfIntersects ?b`) | 3,378,400 | 34.6 s | 11.2 s |

Without the index both joins are nested loops over 242k × 242k pairs, which do not finish. The
all-pairs join is about 10 µs per result row, and its VALUES block of 3.4M pairs drives peak
memory to 3.4 GB; at 22k geometries it returns 308k rows in 2.0 s.

Nearest neighbours, same data, median of 5 runs:

| Query | Full sort | Indexed |
|---|---:|---:|
| 1 nearest geometry | 1047 ms | 1.6 ms |
| 10 nearest geometries | 945 ms | 1.6 ms |
| 100 nearest geometries | 991 ms | 6.1 ms |

### Saved with the checkpoint (#491)

On the TripleTrail store the index is saved as `spatial-<generation>-<timeline>.idx` in the
store's directory, named by the checkpoint the checkpoint's own `spatial.key` gives, and a store
opened again maps that file instead of building the index: the trees' entries and levels and the
slots' term ids and CRS tags stay in the page cache, not on the heap, and the first query reads
only the pages it needs. Only the literals left out of the trees (invalid and empty geometries,
about none) are read back from the dictionary at open. A join on `sfEquals` pairs the empty ones
apart from the boxes, since two empty geometries are equal (#1712).

- **When it is saved.** Each checkpoint takes the index the engine holds, while the writer's
  lock keeps the quads as the checkpoint wrote them, when the index holds exactly those quads:
  the engine follows the store generation each write's refresh patched the index to, and takes
  nothing when a refresh came out of order or a bulk load dropped the index. The index is then
  written on a thread of its own, after the lock is released, so the checkpoint does not wait
  for it. When no write changed the index since the last save, the checkpoint's `spatial.key`
  names the same files and nothing else is written. An index built on a store whose log is
  empty is saved at once.
- **Deltas (#702).** The full file holds each tree as it is packed in memory. The changes
  since the packing (entries added, packed entries removed, and slots added since the file)
  go to a delta file beside it, `spatial-<generation>-<timeline>.<n>.dlt`, named by the full
  file's origin and a number. Each delta holds every change since its full file, so a store
  opens with one full file and at most one delta. While every tree keeps the packing the full
  file holds, a checkpoint after geometry writes writes only a new delta: about the size of
  the changes since the full file, at most an eighth of the entries, never the whole index. A
  tree packs itself again once its changes pass an eighth of its entries (at least 1,024); the
  next save then writes a full file and removes the store's older files (a mapped one stays
  readable until it is unmapped). An index built rather than opened is written in full at its
  first save, and deltas follow. The delta is written to a `.tmp` file, synced and renamed,
  then the key naming it, and only then are the older deltas of the same full file removed: a
  crash at any point leaves a key whose files are whole, or a key naming a delta that is gone,
  which builds the index again. A server that stops waits for the save of its
  last checkpoint (`Engine::wait_for_saved_index`), and so does a deleted dataset before its
  files go. The save holds the store until the file is written, so the directory stays locked
  and a second open never finds a save half done (#707). When the last clone of an engine is
  dropped (a library user's engine, or a command such as `tripletrail query` that exits) it
  waits for a running save too, at most two minutes, and logs the wait when it takes over a
  second; a save still running after that goes on holding the store, and a `.tmp` left by a
  process that exits meanwhile is removed by the next open.
- **When it is used.** Only when the store holds the checkpoint it was saved for, untouched
  (no write in the log), for the same indexed predicates and transform version: `spatial.key`
  holds the file's origin (the checkpoint it was written for) and the checkpoint's key
  (generation and timeline) with a CRC-32; the index file's header holds its origin, a hash of
  the indexed predicates and the transform stamp (as a geometries file's, #1033: the grid only
  counts when the index's projected CRSs hold EPSG:31370), and a CRC-32 of the whole file closes it.
  `spatial.key` also names the delta, if any, which is checked the same way and must belong
  to that full file. Anything else, a damaged or cut-short file too, and the index is built as
  before. The delta's changes are read onto the heap, as a write's patches are, and counted
  in the index's memory (`/$/stats`, `--memory-limit`). A write after the open patches the
  mapped index: the slots it adds go on the heap after the mapped ones, and the trees it
  changes keep their changes beside the mapped entries.
- **Format.** `OXGSSPX1`, then the header above, the counts, the trees by CRS (the lon/lat frame
  first), each its entries (20 bytes: the box in `f32` and the slot) and its levels (16 bytes a
  node), the slots' term ids (8 bytes) and tags (1 byte), the CRS IRIs of the frame tree's tags
  and their counts, and the term ids of the literals left out; each part starts on an 8-byte
  boundary, little-endian. A delta is `OXGSSPD1`, then its header (the full file's origin, the
  checkpoint it was written for, its number, the slot counts, the counts left out), the slots
  added since the full file, the literals left out and the frame tree's CRSs and counts in
  full, then each tree's removed slots (4 bytes each) and added entries (20 bytes each), and a
  CRC-32. Caches like `dict.idx`: a build that does not know the files leaves them, and older
  releases never read them (a release that reads only `OXGSSPK1` builds the index). See
  [store formats](store-formats.md).
- **Measured.** 3M synthetic features (2.1M CRS84 points, 600k small CRS84 polygons, 300k
  Lambert 72 points), release build, two runs each: the index file takes 90 MB; the server's
  index is ready 1.0 s after start instead of 4.5 s; its anonymous memory after the first window
  query is 439 MB instead of 559 to 569 MB; the index in `/$/stats` takes 103 MB instead of
  194 MB (the rest is the literals the queries read); warm windows of about 40,000 features take
  130 to 153 ms instead of 136 to 160 ms, and 10-nearest queries 5.8 to 6.2 ms instead of 6.0 to
  6.4 ms. A checkpoint of 1M points takes the same 57 to 80 ms with a saved index as without
  one (release build, 6 checkpoints each, two runs); the save after it takes 60 to 332 ms on its
  own thread when a geometry was written, and 1 to 2 ms (the key file) when none was. With
  deltas (#702), a checkpoint after one point written on 1M points writes a delta of 208 to
  400 bytes in 4 to 8 ms instead of the 30 MB file in 341 to 403 ms (release build, 8
  checkpoints, two runs); the checkpoint itself takes the same 53 to 73 ms.
- **Not yet.** A store opened read-only builds the index as before, and Oxigraph's store has no
  checkpoint to save it with.

### Cost model

In [tripletrail-bench](https://github.com/Matdata-eu/tripletrail-bench), `cargo run --release -p tripletrail-bench --bin cost [h v k]` generates the network above with an
operational point (named, typed) every 25 net elements and a signal every other one, each with a
point geometry, and times each query with the fixed rules and with the cost model (median of 5,
after a first run), checking both return the same rows. With `h = v = 40, k = 20`: 72,000 net
elements, 2,880 operational points, 36,000 signals, 952k triples, 4 cores.

| Query | Rows | tripletrail: fixed | tripletrail: costed | Oxigraph: fixed | Oxigraph: costed | Decision |
|---|---:|---:|---:|---:|---:|---|
| named OP in a polygon around the whole network | 1 | 1358 ms | 0.5 ms | 1756 ms | 0.7 ms | leave to FILTER (~107k candidates vs 1 row) |
| every geometry in that polygon | 110,880 | 2319 ms | 741 ms | 2964 ms | 927 ms | leave to FILTER (~107k vs 111k) |
| net elements in a small window | 24 | 1.3 ms | 1.3 ms | 1.5 ms | 1.5 ms | inject (34 vs 72k) |
| net elements in a larger window | 2118 | 714 ms | 78 ms | 1278 ms | 96 ms | inject, and pin the 3155 candidates before `?ne a era:LinearElement` (72k) |
| net elements within 1 km of a named OP (join) | 4 | 484 ms | 1.2 ms | 830 ms | 1.3 ms | probe the OP side by estimate (1 vs 72k); the element side is not evaluated |
| signals within 200 m of OPs in a window (join) | 80 | 591 ms | 33 ms | 570 ms | 45 ms | leave the window to the FILTER (~3155 vs 2880), probe the OPs by estimate, filtered by the window |

The first run with the cost model gathers the counts its patterns need: 27 ms on the TripleTrail
store for the first query (with the histogram), 365 ms on Oxigraph's store, which counts
`geo:asWKT` and `geo:hasGeometry` triples; later queries reuse them.

### Sweep-line join

The same command prints a second table: joins of two large sides, each timed with the cost
model and the index nested loop (`Engine::set_sweep_join(false)`, the join as it was before)
and with the sweep-line join (median of 5, after a first run; `h = v = 40, k = 20`, 4 cores
shared with other builds, so the parallel speed-up is understated). *Rewrite* is the spatial
rewrite's whole time (evaluating the sides included), *pairing* the share spent finding the
pairs once the sides are known: the part the join algorithm changes.

| Join | Rows | Pairs | Store | Nested loop: query / rewrite / pairing | Sweep: query / rewrite / pairing | Pairing |
|---|---:|---:|---|---:|---:|---:|
| signals (36,000) within 20 m of net elements (72,000) | 92,720 | 73,520 | TripleTrail | 2484 / 1042 / 416 ms | 2114 / 721 / 197 ms | 2.1x |
| | | | Oxigraph | 3481 / 1585 / 476 ms | 3582 / 1261 / 209 ms | 2.3x |
| net relations whose elements intersect (sides joined: 111k x 111k geometries) | 76,720 | 289,880 | TripleTrail | 7717 / 1747 / 1663 ms | 7560 / 845 / 773 ms | 2.2x |
| | | | Oxigraph | 7695 / 1605 / 1511 ms | 7681 / 803 / 706 ms | 2.1x |
| signals (36,000) within 50 m of operational points (2,880) | 2,528 | 12,176 | TripleTrail | 324 / 68 / 54 ms | not swept | |

- The first join evaluates both sides (comparable estimates), then sweeps 36,000 points
  against 72,000 lines. The third is small x large for the sweep: the operational points are
  estimated 12 times fewer, so only they are evaluated, and the other side would be all
  111k indexed geometries, more than 32 times as many: the cost model keeps the nested loop.
- The second join's sides share variables (through the net relation), so neither can be
  evaluated on its own: every indexed geometry is paired with every other. The fixed rules
  probe the R-tree 111k times and give up past 2 million candidates; the sweep has no such
  limit, only the 5 million result pair memory guard.
- What remains is evaluation: side evaluation for the first join, and for both, the
  evaluator joining the `VALUES` block with the triples and checking the FILTER on every row
  (about 20 µs a row for the second).
- Before this change, the first join took 531 s on the TripleTrail store (9.2 s with
  `h = v = 20`): its pairs were not pinned, and Oxigraph's optimizer started from the
  cartesian product of `?s a era:Signal` and `?ne a era:LinearElement` (2.6 billion rows).
  The pin decision now compares the block with that product. The fixed rules still do this.

The pairing speed-up stayed near 2 on 4 cores because the exact tests built their arguments
as RDF terms and looked parsed geometries up in a shared cache, which the threads contended
for; they now run on the parsed geometries (see "Exact tests").

## Next

The index is patched by writes and saved with the store's checkpoint (#491). Still open:

- Open the saved index on a store opened read-only too.

- Joins on term ids on Oxigraph's store and inside `GRAPH ?g`; sides that are not plain basic
  graph patterns (`OPTIONAL`, or a `FILTER` the id kernels do not evaluate).
- Stream the result table instead of materialising it, for joins beyond 1 GB of ids.
- Sweep join: an interval tree on the active sets (each opening box is tested against the
  whole active set of the other side, fine while boxes are short along the sweep axis), and an
  external sort when the boxes do not fit in memory.
