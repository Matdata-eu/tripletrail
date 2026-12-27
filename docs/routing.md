# Routing

## pgRouting functions

Routing works on any data model. As in pgRouting, you hand the routing function an edge set; here
the edge set is a SPARQL sub-select projecting `?id ?source ?target ?cost` and optionally
`?reverse_cost` and `?x1 ?y1 ?x2 ?y2`. Parameters and result columns keep pgRouting's names.

What is borrowed from pgRouting is written `pgr:` (its functions, their options and result
columns), and what is TripleTrail's own is written `tt:`: `tt:function`, `tt:network`, the
[functions beyond pgRouting](#beyond-pgrouting) and the options and columns pgRouting does not
have. **Deprecated:** before 1.0 our own functions were written `rail:`
(`http://w3id.org/tripletrail/rail#`), and our own options and columns `pgr:`. Those names give
the same answers in every 1.x release, also mixed with the new ones, and go in 2.0 (#1934).

```sparql
PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
PREFIX tt: <http://w3id.org/tripletrail/fn#>
PREFIX ex:  <http://example.com/>
SELECT ?seq ?node ?edge ?cost ?agg_cost WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstra ;
       pgr:start_vid ex:a ; pgr:end_vid ex:d ; pgr:directed true ;
       pgr:seq ?seq ; pgr:node ?node ; pgr:edge ?edge ; pgr:cost ?cost ; pgr:agg_cost ?agg_cost .
    { SELECT ?id ?source ?target ?cost ?reverse_cost WHERE {
        ?id a ex:Track ; ex:from ?source ; ex:to ?target ; ex:length ?cost .
        OPTIONAL { ?id ex:bidirectional true BIND(?cost AS ?reverse_cost) }
    } }
  }
}
```

- Triples with a constant object are parameters (`pgr:start_vid` and `pgr:end_vid` may repeat for
  many-to-many); triples with a variable object bind result columns.
  A parameter no routing function takes answers 400 naming it, with the nearest parameter
  when one differs by two edits at most (#467): `pgr:start_vd ex:a` gives `pgr: unknown
  parameter pgr:start_vd; did you mean pgr:start_vid?`. A misspelt result column names the
  nearest column the same way (`pgr:nod ?n`: `did you mean pgr:node?`), and so does a
  misspelt function (#1440): `tt:function pgr:pgr_dijkstr` gives `pgr: unknown function
  pgr:pgr_dijkstr; did you mean pgr:pgr_dijkstra?`. A pgRouting function TripleTrail does not
  run (`pgr:pgr_cuthillMckeeOrdering`, say) answers 400 saying so:
  `pgr:pgr_cuthillMckeeOrdering is a pgRouting function TripleTrail does not have`.
- These parameters may be repeated, and every value counts: `pgr:start_vid` (and `pgr:root_vid`,
  `pgr:root_vertex`), `pgr:end_vid`, `pgr:via`, `tt:fine_start_vid`, `tt:fine_end_vid`,
  `pgr:forbidden`, `pgr:methods`, `tt:criteria`, `pgr:point` and `tt:shape`. Every other one,
  `tt:constraint` included, takes one value: a second, different one answers 400 naming the
  parameter (#1717). Join several conditions with `&&` in one `tt:constraint`.
- The parameters that are true or false (`pgr:directed`, `pgr:strict`, `pgr:U_turn_on_edge`,
  `tt:wait`, `pgr:equicost`, `pgr:heap_paths`, `pgr:stop_on_first`) take `true`, `false`, `1` or `0`, also as a
  string. Anything else, such as `"yes"` or `"True"`, answers 400: `pgr:directed must be true or
  false, not "yes"` (#1718).
- The parameters that count something (`pgr:K`, `pgr:cap`, `pgr:max_depth`, `tt:max_paths`,
  `pgr:cycles`, and `pgr:heuristic`, `pgr:methods` and `pgr:initial_sol`, which number a choice)
  take a whole number, written `2` or `2.0`; `pgr:distance` and `pgr:tolerance` take a number of
  at least 0. Anything else answers 400: `pgr:K takes a whole number, not 1.9`.
- A negative `cost`/`reverse_cost` means no arc in that direction; `pgr:directed false` makes every
  arc usable both ways. Rows with an unbound id, source, target or cost are skipped, and an
  unbound `reverse_cost` leaves out the reverse arc. A bound `cost` or `reverse_cost` that is not
  a number is refused, as pgRouting refuses a cost column that is not numeric: the query answers
  400 `pgr: ?cost of edge <iri> is not a number ("…")` for the first such row (#741). A literal
  of any XSD numeric type is a number, and so is a string that reads as one (`"12.5"`).
- Results are ordinary bindings, so they join back to the data (edge geometries, attributes, ...).
  The join starts from the routing rows and looks their triples up. A row whose joining variable
  is unbound, such as the last row of a path (a node, no `?edge`), joins with nothing rather
  than with every triple, as if the variable were always bound: Oxigraph's own join treats
  SERVICE variables that way too, so both stores give that answer. Use `OPTIONAL` around the
  lookup to keep such rows.
- The graph built from an edge sub-select is cached by the sub-select's algebra and reused until
  the data changes, within `--network-cache-mb` (least recently used dropped first). Blank nodes
  in it, written as `[ ... ]` or made by a sequence path such as `ex:vendor/ex:country`, count by
  where they stand, not by name, so the same sub-select finds its graph again.
- A sub-select inside the `pgr`, `path`, `st` and `window` services is planned as the same
  `SELECT` on its own is, and answered on term ids where that query would be. The query's
  [hints](server.md#query-hints), such as `#pragma tt.executor`, hold for it too. Only a
  cached network that a write changed evaluates the sub-select for the changed edges as it is
  written, with the evaluator.

### What a write costs

A write whose predicates the edge sub-select does not read leaves the cached network as it is.
After any other write, the next query brings the network up to date (#1732): it finds the edges
that the changed triples lead to, evaluates the sub-select for those edges only, and puts their
rows in the place of the old ones. The network is the same as one built from nothing. On a
generated grid, in memory, on 4 cores, the first route after one road's speed changed takes:

| Roads | Whole network built | One changed speed | 1,000 changed speeds | One road closed |
|---|---|---|---|---|
| 79,600 | 480 ms | 9 ms | 25 ms | 110 ms |
| 1,001,112 | 6.6 s | 0.17 s | 0.18 s | 2.4 s |

A road that is new, or gone, costs more than a changed one, because the vertices and edges are
numbered again. With `tt:engine "ch"` the hierarchy is customized for the new costs too, which
then takes most of the time.

The whole network is built again when:

- more than a tenth of its edges (and more than 100) are touched, or more than 10,000 triples
  that the sub-select reads have changed since the network was last used;
- the changes are not known: after a bulk load or a compaction, after thousands of other writes, with
  `--store oxigraph`, or for a caller under row rules;
- the edges can't be told from the changed triples. That is so when `?id` is computed
  (`BIND(IRI(…) AS ?id)`) rather than read from a triple, and when the sub-select has a `+`, `*`
  or `?` path, a negated path, a variable predicate, `GROUP BY`, `LIMIT`, `OFFSET`, a sub-select,
  `SERVICE`, or `RAND`, `NOW`, `UUID`, `STRUUID` or `BNODE`;
- a changed triple has no path of triple patterns to `?id`, such as a factor for all roads kept
  on one node.

### Which graphs are read

The sub-selects read the graphs that the calling query reads: those of its `FROM` and `FROM NAMED`,
of `default-graph-uri` and `named-graph-uri`, or of `USING` and `WITH` in an update. Without them
they read the default graph (the union of all graphs with `--union-default-graph`). A caller who
may read only some graphs gets no more than those. Each dataset has networks of its own in the
cache. The `path`, `st` and `window` services read the same graphs (#2033).

With `FROM`, `tt:shapes`, `tt:vehicle` and the other functions that check shapes validate that
graph. With several graphs in `FROM` they need `tt:data_graph`, which names the one to check.

### When there are no rows

A start or an end that is not in the network gives no rows, and so do two
vertices without a way between them. [`/{ds}/why-empty`](server.md) (**Why empty** on the Query
page) tells these apart (#2235):

| Hint | What it means |
|---|---|
| `edges-empty` | the edges query gives no rows with an `?id`, a `?source` and a `?target` |
| `start-not-in-network`, `end-not-in-network`, `via-not-in-network` | the vertex is not the `?source` or `?target` of any edge, such as a misspelt IRI |
| `no-way-between` | both are in the network, but not connected, or only against the direction of the edges, or only over edges that `tt:constraint`, `tt:shapes` or `tt:vehicle` leaves out |

A route from a vertex to itself has no rows either, and gets no hint.

### Vertices from the data

`pgr:start_vid` (also `pgr:root_vid`, `pgr:root_vertex`) and `pgr:end_vid` take a variable whose
values come from the data (#785), bound in one of three ways:

- by the pattern before the `SERVICE` (`?s a ex:Station . SERVICE <…/pgr> { [] … pgr:start_vid
  ?s … }`), also inside `OPTIONAL` and in the `WHERE` of an `INSERT`/`DELETE` (the update's
  first operation): the engine evaluates that pattern first and hands the service its distinct
  rows of the variables the two share, up to 10,000 rows. A variable the `SERVICE` shares with
  the pattern but does not route on, such as a label, counts toward those rows too. The
  queries of SHACL rules and constraints do the same, in `validate` as in `infer`;
- by a `VALUES` block inside the `SERVICE` pattern;
- by a sub-select inside the `SERVICE` pattern that projects the variable (`{ SELECT ?s WHERE {
  ?s a ex:Station } }`), with no limit on the number of values.

The search runs once for all the values, as with as many constants, so a one-to-one function
such as `pgr_dijkstra` runs in its many-to-many form. Every answer row binds the variable to its
own start (or end) vertex, and the answers are joined with the rows of values: the other values
of those rows come along. When both `pgr:start_vid` and `pgr:end_vid` are variables, each row
is a pair, as in pgRouting's combinations form, not every start with every end: the search runs
once per start, with only that start's ends. A variable that nothing binds, and no constant,
answers 400 `pgr: pgr:start_vid ?s has no values: …` with the three ways to bind it. Vertices
are IRIs or literals: rows that bind the variable to a blank node are not handed over, so a
pattern that binds only blank nodes gives the same error. `pgr:via` keeps constants: its
vertices, in order, are the route.

```sparql
SELECT ?station ?km WHERE {
  ?station a ex:Station ; ex:region ex:Wallonia .
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstraCost ; pgr:start_vid ?station ; pgr:end_vid ex:LG ;
       pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost WHERE { ?id ex:from ?source ; ex:to ?target ; ex:length ?cost } }
  }
}
```

In an `sh:SPARQLRule`, `pgr:start_vid $this` routes from each focus node: the focus nodes,
pre-bound by a `VALUES` block, are put inside the `SERVICE` pattern too, so a batch of focus
nodes is one search. The network built from the edge sub-select is cached as before (its key does
not depend on the vertices).

### Named networks

Describe the edge query in the store and refer to it by IRI:

```sparql
INSERT DATA { ex:rinf a tt:Network ; tt:edgeQuery "SELECT ?id ?source ?target ?cost WHERE { ... }" }
# then: [] tt:function pgr:pgr_dijkstra ; tt:network ex:rinf ; ...
```

The network's description is read from the default graph (the union of all graphs with
`--union-default-graph`, or the caller's graphs). For a query with `FROM` it is looked for in
those graphs first, then in the default graph. Its edge query runs inside the routing
function, where no other SERVICE is answered: an edge query that calls one is refused with 400.

Implemented: `pgr_dijkstra`, `pgr_dijkstraCost` (and `pgr_dijkstraCostMatrix`), `pgr_bdDijkstra`,
`pgr_aStar` (pgRouting heuristics 0-5, plus 6 = geodesic for lon/lat with costs in metres),
`pgr_drivingDistance`, `pgr_KSP`, `pgr_trsp`, `pgr_turnRestrictedPath`, `pgr_dijkstraVia`, `pgr_connectedComponents`,
`pgr_strongComponents`, `pgr_articulationPoints`, `pgr_bridges`, `pgr_dijkstraNear`,
`pgr_dijkstraNearCost`, `pgr_bdDijkstraCost`, `pgr_aStarCost`, `pgr_bdAstar`,
`pgr_bdAstarCost` (the `*CostMatrix` forms too), `pgr_floydWarshall`, `pgr_johnson`,
`pgr_kruskal`, `pgr_prim`, `pgr_withPoints`, `pgr_withPointsCost` (and `CostMatrix`),
`pgr_withPointsKSP`, `pgr_withPointsDD`, `pgr_withPointsVia`, `pgr_bellmanFord`,
`pgr_edwardMoore`, `pgr_dagShortestPath`, `pgr_binaryBreadthFirstSearch`,
`pgr_breadthFirstSearch`, `pgr_depthFirstSearch`, `pgr_trspVia`, `pgr_trsp_withPoints`,
`pgr_trspVia_withPoints`, `pgr_kruskalBFS`, `pgr_kruskalDFS`, `pgr_kruskalDD`, `pgr_primBFS`,
`pgr_primDFS`, `pgr_primDD`, `pgr_maxFlow`, `pgr_pushRelabel`, `pgr_edmondsKarp`,
`pgr_boykovKolmogorov`, `pgr_maxFlowMinCost`, `pgr_maxFlowMinCost_Cost`,
`pgr_edgeDisjointPaths`, `pgr_maxCardinalityMatch`, `pgr_stoerWagner`, `pgr_TSP`,
`pgr_TSPeuclidean`, `pgr_lineGraph`, `pgr_lineGraphFull`, `pgr_contraction`,
`pgr_biconnectedComponents`, `pgr_degree`, `pgr_extractVertices`, `pgr_topologicalSort`,
`pgr_transitiveClosure`, `pgr_makeConnected`, `pgr_isPlanar`,
`pgr_lengauerTarjanDominatorTree`, `pgr_hawickCircuits`, `pgr_sequentialVertexColoring`,
`pgr_bipartite`, `pgr_edgeColoring`, `pgr_bandwidth`, `pgr_kingOrdering`, `pgr_sloanOrdering`,
`pgr_chinesePostman`, `pgr_chinesePostmanCost`, `pgr_pickDeliver`, `pgr_pickDeliverEuclidean`,
`pgr_vrpOneDepot`, `pgr_version` and `pgr_full_version`.

The `*CostMatrix` forms take one set of vertices, as pgRouting's
`pgr_dijkstraCostMatrix(edges, vids)` does: with `pgr:start_vid`s and no `pgr:end_vid`, they
answer every ordered pair of different vertices in the set. With `pgr:end_vid`s too, they answer
from each start to each end, as the `*Cost` forms do.

Functions that return a single value bind it with `pgr:` and pgRouting's column name
(`pgr:pgr_maxflow`, `pgr:pgr_isplanar`, ...) or a short form: `pgr:flow` (`pgr_maxFlow`),
`pgr:cost` (`pgr_maxFlowMinCost_Cost`, `pgr_chinesePostmanCost`), `pgr:planar`,
`pgr:bandwidth`, `pgr:version`. pgRouting's arrays (`contracted_vertices`, `target_array`,
`in_edges`, ...) are strings with the items separated by spaces, written as in restriction
paths. Functions that only need the network's arcs (components, orderings, colourings, flows,
...) accept an edge sub-select without `?cost`.

### Points along edges

The `withPoints` functions take a third sub-select placing extra
vertices on edges, such as signals, platforms or a train's position on a track:
`{ SELECT ?pid ?edge ?fraction WHERE { ... } }`, with `?fraction` running from 0 at the edge's
source to 1 at its target. A point's `?pid` can then be used as a `pgr:start_vid`, `pgr:end_vid`
or `pgr:via`. The edge is split at its points and each part keeps the edge's id and its share of
the costs. Points can be added to other path functions too (`pgr_aStar`, `pgr_dijkstraNear`, and
so on). pgRouting's `driving_side` and `details` options are not supported: a point is reached
along its edge in each direction the edge allows, and the points on the way are rows of the
answer, as with `details := true` in pgRouting.

### Nearest target

`pgr_dijkstraNear` returns the path from any `pgr:start_vid` to the nearest
`pgr:end_vid`, such as the closest depot or siding; `pgr:cap n` returns the `n` nearest, numbered
by `pgr:path_id`. `pgr_dijkstraNearCost` returns only their costs.

With several starts, `cap` counts over all of them together, as in pgRouting. `pgr:global false`
counts it for each start: with `pgr:cap 1`, the nearest depot of each order, and no row for an
order that reaches none. The rows come cheapest first either way. The search from each start
stops at its `cap` nearest ends, so many far depots add little. When the starts and the ends are
both [variables](#vertices-from-the-data), each start is searched with its own ends, so `cap`
always counts for each start.

```sparql
SELECT ?order ?depot ?km WHERE {
  ?order a ex:Order .
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstraNearCost ; pgr:global false ;
       pgr:start_vid ?order ; pgr:end_vid ex:depot1, ex:depot2 ;
       pgr:end_vid ?depot ; pgr:agg_cost ?km .
    { SELECT ?id ?source ?target ?cost WHERE { ?id ex:from ?source ; ex:to ?target ; ex:length ?cost } }
  }
}
```

### Via points

`pgr_dijkstraVia` takes the vertices to visit as repeated `pgr:via`, in the
order written, and returns one path per leg (`pgr:path_id`) with `pgr:route_agg_cost` running
over the whole route. A leg without a path is skipped, or empties the result with
`pgr:strict true`. The other legs keep their number: with `pgr:path_id` 1 and 3, there is no way
between the second and the third vertex. With `pgr:U_turn_on_edge false` a leg does not turn back
along the edge that the one before arrived by, unless there is no other way.

### Graph analysis

`pgr_connectedComponents` (arcs in either direction) and
`pgr_strongComponents` (following arc directions) return `pgr:component` and `pgr:node`; a
component is named by its smallest vertex: numbers by value, IRIs by their text. `tt:size` gives the number of vertices of the
component; without `pgr:node` there is one row per component. A query that groups the rows by
`?component` and counts `?node` is answered that way, without one row per vertex. `pgr_articulationPoints` returns the vertices
(`pgr:node`) and `pgr_bridges` the edges (`pgr:edge`) whose removal disconnects the network,
treating it as undirected: on a railway, the single points of failure. `pgr_floydWarshall`
and `pgr_johnson` return the cost between every pair of connected vertices
(`pgr:start_vid ?s ; pgr:end_vid ?t ; pgr:agg_cost ?c`); that is one row per pair, so use them
on small networks or a filtered edge set. `pgr_kruskal` and `pgr_prim` return
the edges of a minimum spanning forest (`pgr:edge`, `pgr:cost`, and `pgr:agg_cost` running over
the forest), cheapest first. None of them take `pgr:start_vid`.

The other analysis functions follow pgRouting's columns: `pgr_biconnectedComponents`
(`pgr:edge`, `pgr:component`), `pgr_degree` (`pgr:node`, `pgr:degree`), `pgr_extractVertices`
(`pgr:id`, `pgr:in_edges`, `pgr:out_edges`, and `pgr:x`, `pgr:y`, `pgr:geom` when the edges have
coordinates), `pgr_topologicalSort` (`pgr:sorted_v`; nothing when there is a cycle),
`pgr_transitiveClosure` (`pgr:vid`, `pgr:target_array`), `pgr_makeConnected` (the
`pgr:start_vid`, `pgr:end_vid` pairs to join), `pgr_isPlanar`, `pgr_lengauerTarjanDominatorTree`
(`pgr:root_vertex`; `pgr:vid`, `pgr:idom`), `pgr_hawickCircuits` (every elementary circuit as
a path, parallel edges and loops included), `pgr_sequentialVertexColoring` and `pgr_bipartite`
(`pgr:vertex_id`, `pgr:color_id`; nothing when the graph is not bipartite), `pgr_edgeColoring`
(`pgr:edge_id`, `pgr:color_id`), `pgr_bandwidth`, `pgr_kingOrdering` and `pgr_sloanOrdering`
(`pgr:seq`, `pgr:node`). Where pgRouting breaks ties by id these break them by vertex and edge
term, numbers by value. The colourings and orderings are greedy or heuristic as in Boost, so
`pgr_edgeColoring` may use more colours than Boost's Misra-Gries (at most twice the largest
degree, less one).

The answer of some functions grows much faster than the network: every pair of vertices
(`pgr_transitiveClosure`, `pgr_floydWarshall`, `pgr_johnson`), every circuit
(`pgr_hawickCircuits`) or as many paths as `pgr:K` asks for (`pgr_KSP`). What a function of this
service finds counts against the
[query memory](server.md#operations): `--query-memory` or the dataset's `queryMemory`, else
1 GiB. Past it the query fails with "needs more memory than its limit" (503 over HTTP): ask for
fewer vertices or paths, or give the edges of a part of the network. When a limit is set, the rows
of the call's sub-selects, such as the edges of the network, count against it as well, on their
own. So do the answers joined with the values of variable starts and ends ([vertices from the
data](#vertices-from-the-data)). All functions stop at the query's timeout.

### More shortest paths

`pgr_bellmanFord` and `pgr_edwardMoore` (queue-based Bellman-Ford) give the paths of
`pgr_dijkstra` by another algorithm; as everywhere, and as in pgRouting, a negative `cost` or
`reverse_cost` means that there is no arc in that direction. `pgr_dagShortestPath`
needs an acyclic graph and `pgr_binaryBreadthFirstSearch` costs of 0 and one other value.
`pgr_drivingDistance` and `pgr_withPointsDD` return every vertex within `pgr:distance` of each
`pgr:start_vid`, with the way to it: `pgr:start_vid`, `pgr:depth` (the number of edges from the
start), `pgr:pred`, `pgr:node`, `pgr:edge`, `pgr:cost`, `pgr:agg_cost`. With `pgr:equicost true` a
vertex is a row of its nearest start only, and of the first one given when two are as near, so the
starts divide the network between them.

`pgr_breadthFirstSearch` and `pgr_depthFirstSearch` return the traversal from each
`pgr:start_vid` (`pgr:depth`, `pgr:pred`, `pgr:node`, `pgr:edge`, `pgr:cost`, `pgr:agg_cost`),
down to `pgr:max_depth`. `pgr_kruskalBFS`, `pgr_kruskalDFS`, `pgr_primBFS` and `pgr_primDFS`
traverse the minimum spanning tree the same way, `pgr_kruskalDD` and `pgr_primDD` up to
`pgr:distance` along the tree.

### Flows

`pgr_maxFlow`, `pgr_pushRelabel`, `pgr_edmondsKarp` and `pgr_boykovKolmogorov` read
`?capacity` and optionally `?reverse_capacity` from the edge sub-select (a negative capacity means
no arc) and send flow from the `pgr:start_vid`s to the `pgr:end_vid`s. Capacities may have
decimals, which are added up exactly. With `pgr:directed false` an edge without a capacity for the
way back has its `?capacity` both ways. `pgr_maxFlow` returns the total; the others return the flow on each arc (`pgr:edge`, `pgr:start_vid`, `pgr:end_vid`,
`pgr:flow`, `pgr:residual_capacity`). All give a maximum flow, but may spread it differently;
`pgr_boykovKolmogorov` is computed with Dinic's algorithm. `pgr_maxFlowMinCost` and
`pgr_maxFlowMinCost_Cost` also read `?cost` (and `?reverse_cost`) per unit of flow.
`pgr_edgeDisjointPaths` returns the largest set of paths sharing no edge, `pgr_maxCardinalityMatch`
a maximum matching (Edmonds' blossom algorithm), and `pgr_stoerWagner` the edges of a minimum cut
(`pgr:edge`, `pgr:cost`, `pgr:mincut`). `pgr_chinesePostman` returns the cheapest closed walk
along every arc, when the arcs are strongly connected.

### Travelling salesperson

`pgr_TSP` takes a cost matrix sub-select,
`{ SELECT ?start_vid ?end_vid ?agg_cost WHERE { ... } }`, which may itself call
`pgr_dijkstraCostMatrix`, and optionally `pgr:start_id` and `pgr:end_id` (the last stop before
returning). `pgr_TSPeuclidean` takes `{ SELECT ?id ?x ?y WHERE { ... } }` instead. The tour is
undirected (of two costs between a pair the smaller is used) and found by nearest neighbour,
then improved by 2-opt and or-opt moves; it returns `pgr:seq`, `pgr:node`, `pgr:cost` and
`pgr:agg_cost`, ending back at the start.

### Vehicle routing

`pgr_pickDeliver` plans pickups and deliveries with capacities and time
windows. It takes three sub-selects, told apart by what they project: the orders (`?id
?demand ?p_node_id ?p_open ?p_close [?p_service] ?d_node_id ?d_open ?d_close [?d_service]`),
the vehicles (`?id ?capacity ?start_node_id ?start_open ?start_close [?start_service]
[?end_node_id ?end_open ?end_close ?end_service] [?number] [?speed]`; the end defaults to the
start, `?number` copies a vehicle) and the travel times
(`?start_vid ?end_vid ?agg_cost`; a pair given one way only is used both ways, a pair not
given cannot be travelled). `pgr_pickDeliverEuclidean` takes no matrix: places are
`?p_x ?p_y`, `?d_x ?d_y`, `?start_x ?start_y` (and `?end_x ?end_y`) and travel times their
distances. Both take `pgr:factor` (travel time multiplier, default 1), `pgr:max_cycles`
(default 10) and `pgr:initial_sol` (1-6, accepted but always the optimized insertion, 4).
They return, per vehicle used, its start, pickups, deliveries and end (`pgr:seq`,
`pgr:vehicle_seq`, `pgr:vehicle_id`, `pgr:stop_seq`, `pgr:stop_type` 1 start, 2 pickup,
3 delivery, 6 end, `pgr:stop_id`, `pgr:order_id` (-1 at the start and end), `pgr:cargo` on
leaving, `pgr:travel_time`, `pgr:arrival_time`, `pgr:wait_time`, `pgr:service_time`,
`pgr:departure_time`), then a summary row (`pgr:vehicle_seq` -2, `pgr:stop_type` -1) with the
total travel, wait, service and vehicle time. Plans use as few vehicles as they can, then the
least total time: cheapest feasible insertion, then moves of orders and whole routes. Orders
that no vehicle can serve make the query fail with their ids (pgRouting reports violations
instead). `pgr_vrpOneDepot` delivers from a depot: `pgr:depot_id`, the orders as pgRouting's
Solomon tables (`?id ?x ?y ?order_unit ?open_time ?close_time ?service_time`, the depot one of
them), the vehicles (`?vehicle_id ?capacity`) and optionally a matrix
(`?src_id ?dest_id ?traveltime`, or `?cost`; without one, the distances between `?x ?y`).
Each order is loaded at the depot and delivered at its place; the result has pgRouting's
`pgr:oid` (-1 at the depot), `pgr:opos`, `pgr:vid`, `pgr:tarrival`, `pgr:tdepart` and the
summary row (`-1, 0, 0, -1`, total time), as well as the `pgr_pickDeliver` columns. Nothing
here knows a data model: the sub-selects can read orders and fleets from any graph, and the
matrix can come from `pgr_dijkstraCostMatrix` over a network.

```sparql
[] tt:function pgr:pgr_pickDeliver ;
   pgr:vehicle_id ?truck ; pgr:stop_seq ?n ; pgr:order_id ?order ; pgr:arrival_time ?t .
{ SELECT ?id ?demand ?p_node_id ?p_open ?p_close ?d_node_id ?d_open ?d_close WHERE { ... } }
{ SELECT ?id ?capacity ?start_node_id ?start_open ?start_close WHERE { ... } }
{ SELECT ?start_vid ?end_vid ?agg_cost WHERE { SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function pgr:pgr_dijkstraCostMatrix ; ... } } }
```

### Line graphs and contraction

`pgr_lineGraph` returns the pairs of edges where one can follow
the other (`pgr:source`, `pgr:target`, with `pgr:cost` the first edge's cost and -1 for a way that
is not possible). `pgr_lineGraphFull` splits every vertex into one vertex per arc end, numbered
-1, -2, ... (a vertex with a single arc end keeps its id), so that each turn is an arc with an
unbound `pgr:edge`. `pgr_contraction` takes `pgr:methods` 1 (dead ends) and 2 (linear), repeated
in order `pgr:cycles` times, and `pgr:forbidden` vertices; it returns the vertices that absorbed
dead ends (`pgr:type "v"`) and the shortcuts (`pgr:type "e"`, `pgr:id` -1, -2, ...), each with its
`pgr:contracted_vertices`. A vertex is a dead end when it has one neighbour, and linear when it
has two and every way into it continues to the other.

`pgr_version` and `pgr_full_version` report the version of this implementation.

### Differences from pgRouting

`cargo test` compares every `pgr:` function with the answers of pgRouting 3.6 on small networks.
These differences are meant:

- The last row of a path has no `pgr:edge`, where pgRouting writes -1 or -2.
- The points on the way are rows of the answer, in the paths and in `pgr_withPointsDD`; pgRouting
  leaves them out unless `details` is true. `driving_side` is not taken.
- A start that is not in the network gives no row. pgRouting's `pgr_drivingDistance`,
  `pgr_kruskalDD` and `pgr_primDD` give the start itself at distance 0, which hides a misspelt
  IRI.
- With `pgr:equicost true` a vertex is always a row of its nearest start. pgRouting 3.6 leaves some
  at a farther one, when that one reached another start before.
- `pgr_KSP` counts two edges between the same vertices as two paths, such as two parallel tracks.
  pgRouting takes only the cheaper one.
- An edge is one vertex in the answer of `pgr_lineGraph`, also for its way back, as an edge can be
  an IRI. pgRouting gives the way back a negative number, and every row the cost 1.
- `pgr_stoerWagner` cuts an edge at its cheaper direction. pgRouting adds the two directions when
  they are not equal.
- `pgr_contraction` takes the vertices in order, so its shortcuts can differ. A vertex with edges
  in one direction only is no dead end unless it has one neighbour.
- Where several answers are as good, such as two paths of the same cost, another one may come.

pgRouting 3.6.1 itself is off in some answers that are right here: for example, `pgr_bdDijkstra`
and `pgr_aStar` on an undirected network with two costs for an edge can give a path that is not the
cheapest. All the calls that differ, each with the reason, are in
[`differences.txt`](../crates/tripletrail/tests/pgrouting/differences.txt).

### Contraction hierarchies

Add `tt:engine "ch"` to `pgr_dijkstra`, `pgr_dijkstraCost`,
`pgr_bdDijkstra` (and its cost variant) or `pgr_dijkstraNear` to answer the search from a
customizable contraction hierarchy. The hierarchy's shape depends only on which vertices are
connected, so it is built once on the first such query and cached with the network. When a write
only changes costs, the next query re-weights the existing hierarchy (customization) instead of
contracting again. The results are the same as Dijkstra, though equal-cost paths may be picked
differently. On a generated 604k-vertex grid, building the hierarchy takes 0.61 s (a classic
contraction hierarchy took 3.8 s), re-customizing after a cost change takes 0.12 s, and a query
takes 0.27 ms. Points (`withPoints`) are not contracted, so those queries use Dijkstra.

### Keeping networks across restarts

`Engine::with_network_dir(store, dir)` saves every built
network and contraction hierarchy to `dir`, and a restarted engine on the same data loads them
instead of rebuilding. On the generated 230k-vertex network, the first contracted query goes from
5.2 s (edge query, graph build, contraction) to 0.5 s, with 45 MB on disk. Writes through the
engine (`load`, `load_quads`, `update`) mark the saved networks stale, unless an update only
restates what is there (deletes and inserts the same triples). Writes made directly on the store
do not, so don't make any while using a network directory. Networks with `?c_*` columns are
saved too; ones with capacities or geometries are not, nor is a network brought up to date after a
write, so a restart after that builds it again. A saved hierarchy is checked and
customized only when a query first uses it, so a restarted engine answers Dijkstra without it.

### Network state

`tt:networkInfo` reports on a network (`tt:network <iri>`, or an edge
sub-select), building it first if it is not cached, in one row: `tt:network` (the IRI),
`pgr:directed`, `tt:vertices`, `tt:edges` (distinct ids), `tt:rows`, `tt:arcs`,
`tt:has_cost`, `tt:columns` (the `?c_*` columns, separated by spaces), `tt:hierarchy` (whether
the contraction hierarchy is built), `tt:filters` (constrained graphs cached for
`tt:constraint`, `tt:shapes` or `tt:vehicle`), `tt:customized` (how many of them have the
hierarchy customized), `tt:edge_query_time`, `tt:build_time`, `tt:hierarchy_time` and
`tt:customize_time` (seconds; unbound when not known, e.g. for a hierarchy loaded from disk),
`tt:cached` (whether it was in the cache before the call) and `tt:persisted` (saved in the
network directory; networks with `?c_*`, `?geom` or capacity columns are not saved).

```sparql
[] tt:function tt:networkInfo ; tt:network ex:rinf ;
   tt:vertices ?v ; tt:edges ?e ; tt:hierarchy ?ch ; tt:build_time ?t ; tt:persisted ?saved .
```

### K shortest paths

`pgr_KSP` takes `pgr:K` and optionally `pgr:heap_paths true`, and returns
loopless paths cheapest first (Yen's algorithm; each spur search is an
A* guided by exact distances to the target). `pgr:path_id` numbers them on over all starts and
ends, as in pgRouting, so with 2 starts, 1 end and `pgr:K 3` they are 1 to 6: group by it to get
one path at a time.

### Turn restrictions

`pgr_trsp` takes a second sub-select with the restricted edge sequences.
Traversing a whole sequence consecutively adds its `?cost`; with no `?cost` the sequence is
forbidden. Sequences of any length are supported, and edges are named by their IRI (or literal
value). Either one row per restriction, with the edges in a string:

```sparql
{ SELECT ?path ?cost WHERE { ?r a ex:NoTurn ; ex:edges ?path } }   # ?path = "http://ex/e1 http://ex/e2"
```

or one row per position, which suits restrictions stored as RDF:

```sparql
{ SELECT ?id ?seq ?edge WHERE { ?id ex:step [ ex:seq ?seq ; ex:edge ?edge ] } }
```

Without restriction rows `pgr_trsp` is plain Dijkstra. With restrictions it searches over
(vertex, position in a restricted sequence) pairs, which costs about twice a Dijkstra.
`pgr_trspVia` is `pgr_dijkstraVia` under restrictions, with the same options. `pgr_trsp_withPoints` and
`pgr_trspVia_withPoints` take a points sub-select as well.

`pgr_turnRestrictedPath` takes the same restriction sub-select and `pgr:K`, and runs Yen's K
shortest paths, checking each against the restrictions (which here only forbid; their costs are
not added). With `pgr:stop_on_first` (default true) the answer is the first path that follows
no restricted sequence; with `pgr:stop_on_first false` it is all K paths (and Yen's remaining
candidates with `pgr:heap_paths true`). `pgr:strict true` drops the paths that follow a
restricted sequence, so the result can be empty; with the default `false`, the paths found are
returned when none complies, as pgRouting does.

## Beyond pgRouting

Functions pgRouting does not have are named in the `tt:` namespace
(`PREFIX tt: <http://w3id.org/tripletrail/fn#>`) and run in the same SERVICE:
`[] tt:function tt:route`. The parameters and columns they share with pgRouting keep the `pgr:`
prefix (`pgr:start_vid`, `pgr:agg_cost`); the others are `tt:` too. They still only see edge
sets; nothing in them knows a data model.

### Constraints

The edge sub-select may project extra columns named `?c_*` (gauge,
electrification, axle load, ...). `tt:constraint` takes a SPARQL expression over them, and edges
with a row it does not accept are left out of the search:

```sparql
[] tt:function tt:route ; pgr:start_vid ex:a ; pgr:end_vid ex:d ;
   tt:constraint "?c_gauge = 1435 && ?c_electrified && coalesce(?c_axleLoad, 25) >= 22.5" ;
   pgr:seq ?seq ; pgr:edge ?edge ; pgr:agg_cost ?agg_cost .
{ SELECT ?id ?source ?target ?cost ?c_gauge ?c_electrified ?c_axleLoad WHERE { ... } }
```

`tt:route` is `pgr_dijkstra` and `tt:reachable` is `pgr_drivingDistance` (`pgr:distance`, or
`pgr:max_cost`), but `tt:constraint` works on every path and distance function (`pgr_aStar`,
`pgr_KSP`, `pgr_trsp`, the via and `withPoints` forms, ...), and on every other function over a
network of edges (#2261): components, bridges, articulation points, spanning trees, searches
from a root, flows, orderings and colourings. These answer as for an edge sub-select with the
same condition in a `FILTER`: a vertex whose edges are all left out is not in the network. Only
the functions that read geometries instead of a network, those without edges, and
`tt:networkInfo` refuse it.

A parameter that belongs to one function is refused on the others with 400 (#2477):
`tt:departure` and `tt:wait` (`tt:routeAt`), `tt:concavity` (`tt:isochrone`), `tt:max_paths`
(`tt:paretoRoutes`), `tt:fine_start_vid` and `tt:fine_end_vid` (`tt:routeHierarchical`).

The expression may use comparisons, `&&`, `||`, `!`, arithmetic, `IN`, `BOUND`, `IF`, `COALESCE`,
`STR`, `LCASE`, `UCASE`, `STRLEN`, `ABS`, `CONTAINS`, `STRSTARTS` and `STRENDS`, and the casts
`xsd:boolean`, `xsd:integer`, `xsd:decimal`, `xsd:double`, `xsd:float` and `xsd:string` (`xsd:` needs
no `PREFIX`). A number stored as text (`"15"`) needs one: `xsd:decimal(?c_kv) >= 15`, as text and a
number don't compare. As in `FILTER`, an error (an unbound column, a text that is not a number)
rejects the edge. It is evaluated once per edge, and the network without the rejected edges is
cached with the network (eight constraints per network), so the network is not built again and
the search loop does no extra work. With `tt:engine "ch"` the network's hierarchy is customized
for the constrained graph instead of contracting again.
On a generated railway-like network (390k vertices, lines crossing every 20 vertices),
evaluating and filtering takes 30 ms, customizing the hierarchy for the constraint 0.23 s, and
then a long query takes 1.2 ms on the hierarchy against 75 ms for Dijkstra: the hierarchy pays
off from a few queries with the same constraint, so it is used only when `tt:engine "ch"` asks
for it.

### Compatibility (SHACL)

Which edges a vehicle may use can also be said with SHACL, read
from the store rather than from the edge rows. A small vocabulary,
`PREFIX compat: <http://w3id.org/tripletrail/compat#>`, says how a property of the vehicle compares
with a property of what it runs on; `tt:vehicle` and `tt:rules` (a named graph of rules)
compile the rules with that vehicle's values into SHACL shapes, and edges whose focus node does
not conform are left out. A truck on roads with weight limits and bridges:

```turtle
GRAPH ex:roadRules {
  ex:weight a compat:Rule ; compat:vehiclePath ex:weight ; compat:edgePath osm:maxweight ;
      compat:constraint sh:minInclusive .              # every edge value >= the truck's
  ex:height a compat:Rule ; compat:vehiclePath ex:height ;
      compat:edgePath [ sh:alternativePath ( osm:maxheight ( ex:passesUnder osm:maxheight ) ) ] ;
      compat:constraint sh:minInclusive .              # on the road, or on a bridge over it
}
ex:truck ex:weight 30 ; ex:height 4.0 .
ex:s2 ex:passesUnder ex:lowBridge .  ex:lowBridge osm:maxheight 3.8 .
```

```sparql
[] tt:function tt:route ; pgr:start_vid ex:A ; pgr:end_vid ex:D ;
   tt:vehicle ex:truck ; tt:rules ex:roadRules ;
   pgr:seq ?seq ; pgr:edge ?edge ; pgr:agg_cost ?agg_cost .
{ SELECT ?id ?source ?target ?cost WHERE { ?id a ex:Road ; ex:from ?source ; ex:to ?target ; ex:len ?cost } }
```

The truck detours around `ex:s2`; a lower one goes under the bridge. A rule has a
`compat:vehiclePath` and a `compat:edgePath` (SHACL paths: predicates, sequences, inverse,
alternative and repeated paths), and a `compat:constraint`: `sh:minInclusive`,
`sh:minExclusive` (every edge value at least, or above, the vehicle's), `sh:maxInclusive`,
`sh:maxExclusive` (at most, below), `sh:hasValue` (the edge has one of the vehicle's values)
or `sh:in` (every edge value is one of the vehicle's). An edge without a value passes, unless
`compat:whenMissing compat:Fail` (or `compat:Unknown`, [below](#when-the-data-does-not-say)) or
[other data tells what it means](#when-other-data-tells-what-a-missing-value-means); `compat:noneValue` names a vehicle value meaning "also runs
where the edge has none" (a bi-mode train on a line without a contact line), and
`compat:factor` scales the vehicle's value for a numeric comparison (units). A rule the
vehicle has no value for is not checked; a vehicle with no value for any rule (one that is
not where validation reads, below) is an error, `tt:vehicle … has none of the values the rules
… compare`, rather than a route that ignores the rules (#949).

Categories that are ordered rather than numbers (weight classes, EN 15528 line categories)
are compared through `compat:rank`: one or more paths, read in the rules graph, from a
category to a number. With a range constraint, an edge value is accepted when every one of its
ranks is at least (`sh:minInclusive`; above, at most, below) the vehicle's; several ranks
make a partial order (line category C2 is above B2 in axle load and mass per metre, D2 is not
above C3). The vehicle gives a category, or a number when there is a single rank; with several
values, an edge value accepted for any of them passes. The order is data, not code:

```turtle
ex:W7_5 ex:tonnes 7.5 .  ex:W12 ex:tonnes 12 .  ex:W40 ex:tonnes 40 .
ex:class a compat:Rule ; compat:vehiclePath ex:weightClass ; compat:edgePath ex:weightClass ;
    compat:constraint sh:minInclusive ; compat:rank ex:tonnes .
```

The rule compiles, for that vehicle, to the list of the rules graph's categories it rejects
(`sh:not [ sh:in ( ex:W7_5 ) ]` for a 12 t class): an edge value without a rank passes like a
missing one, or, with `compat:whenMissing compat:Fail`, to the list it accepts (`sh:in`).
A rule with `compat:field` sub-rules compares the vehicle with records the edge path reaches
(a track's load capabilities, each a line category and a speed): with `compat:constraint
sh:hasValue` one record passes every field, with `sh:in` every record does; `compat:selectBy`
sub-rules pick the records that apply (a speed at least the vehicle's) and are checked only
together with a field. Each sub-rule's edge path starts at the record.

#### When the data does not say

With `compat:whenMissing compat:Unknown`, an edge without a value is neither compatible nor
incompatible: the rule leaves it open. So does an edge value without a rank, and a record whose
missing field or selection could change the answer. Two things follow:

- The filter keeps such an edge, or with `tt:unknown "fail"` leaves it out (`"pass"` is the
  default). An edge that another rule rejects is left out either way. So one rules graph gives
  the routes that may be possible and the routes known to be.
- [`tt:compatibilityReport`](#why-an-edge-is-left-out-ttcompatibilityreport) has a row for it,
  with `unknown` as `tt:result`.

The RINF profile takes a track without a gauge as passing. To tell the two apart, say so of the
rule, in the graph the profile is loaded in:

```sparql
INSERT DATA { GRAPH ex:rinf { rinf:wheelSetGauge compat:whenMissing compat:Unknown } }
```

When **no** edge of the network has a value for any of the rules, nothing was compared, and the route
looks like that of a vehicle that may go everywhere. This is nearly always a mistake in the query: the
values are on the tracks and `tt:focus "c_track"` is missing, say. The answer stays the same, and a
`TripleTrail-Warning` header, which the Query page shows, names the rules graph, the paths it looked
for and the node it looked at. This goes for every function that takes `tt:vehicle`, the report too.
One edge with a value, at a rule's `compat:edgePath` or its `compat:fallbackPath`, is enough for no
warning.

What a failure means (a technical limit, an operating rule) is not for the engine to know: give
the rules a property of your own, and join it on `tt:rule` from the rules graph, or choose the
rules by it.

#### Only some of the rules

A sub-select that projects `?rule` says which rules of the `tt:rules` graph are checked, so one graph
serves several levels of strictness. What tells the rules apart is a property of your own:

```sparql
[] tt:function tt:route ; pgr:start_vid ex:A ; pgr:end_vid ex:D ;
   tt:vehicle ex:truck ; tt:rules ex:roadRules ;
   pgr:seq ?seq ; pgr:edge ?edge .
{ SELECT ?rule WHERE { GRAPH ex:roadRules { ?rule a compat:Rule ; ex:level ex:technical } } }
{ SELECT ?id ?source ?target ?cost WHERE { ?id a ex:Road ; ex:from ?source ; ex:to ?target ; ex:len ?cost } }
```

`VALUES ?rule { ex:weight ex:height }` names them. This goes for every function that takes `tt:rules`.
What a rule says of the edges is kept per rule, with the network: another choice for the same vehicle
only checks the rules that were not checked before. A `?rule` that is no rule of the graph is an error, and so
is a sub-select that gives none: with nothing to check, every edge would pass. The sub-rules of a
record (`compat:field`, `compat:selectBy`) come with their rule and are not chosen themselves.

#### Penalties instead of leaving edges out

When no route passes every rule, the next question is which one is the least bad. The `?rule`
sub-select can give each rule a price:

```sparql
[] tt:function tt:route ; pgr:start_vid ex:A ; pgr:end_vid ex:D ;
   tt:vehicle ex:truck ; tt:rules ex:roadRules ;
   pgr:seq ?seq ; pgr:edge ?edge ; pgr:cost ?cost ; tt:penalty ?penalty ; tt:result ?result .
{ SELECT ?rule ?fail ?unknown WHERE {
    GRAPH ex:roadRules { ?rule ex:level ?level }
    VALUES (?level ?fail ?unknown) { (ex:technical UNDEF 1) (ex:operational 10 0) } } }
{ SELECT ?id ?source ?target ?cost WHERE { ?id a ex:Road ; ex:from ?source ; ex:to ?target ; ex:len ?cost } }
```

| Column | Value |
|---|---|
| `?fail` | a number `p` of at least 0: an edge that fails the rule stays and costs `p` times its cost more. Unbound: the edge is left out |
| `?unknown` | the same for an edge that the rule [leaves open](#when-the-data-does-not-say). Unbound: as `tt:unknown` says, so nothing is added, or with `"fail"` it counts as a failure of the rule |

So a road of 2 km that fails an operational rule counts as 22 km here, and one that fails a technical
rule is still left out. The penalties of all rules an edge fails add up. With a large number, such as
1000, a route that fails less goes before a shorter one. Because a penalty is a multiple of the
cost, it does not depend on how finely the network is cut into edges, and an edge that costs 0
gets none.

The search takes the cheapest route with the penalties in it, and the answer keeps them apart:

- `pgr:cost`, `pgr:agg_cost` and `pgr:route_agg_cost` are the edge set's own costs.
- `tt:penalty` is what was added on the step.
- `tt:result` is the worst that a checked rule says of the step's edge: `pass`, `unknown` or `fail`.
  It is there without penalties too, for every call with a vehicle and rules.

This works with `tt:route` and `pgr_dijkstra`, `pgr_dijkstraVia`, `pgr_KSP` and
`tt:alternativeRoutes`, also with `tt:engine "ch"`, and with
[`tt:routeStaged`](#one-route-over-several-vehicles-ttroutestaged). `pgr_KSP` and
`tt:alternativeRoutes` order their routes by the cost with
penalties, and `tt:max_shared` and `tt:max_stretch` compare those costs. In
[`tt:paretoRoutes`](#multi-criteria-routes) `penalty` can be a criterion, and
[`tt:routeBlockers`](#why-there-is-no-route-ttrouteblockers) counts only the edges that no price keeps.
The other functions refuse
penalties; [`tt:compatibilityReport`](#why-an-edge-is-left-out-ttcompatibilityreport) takes the same
sub-select without them, and gives the reasons.

#### A value from somewhere else

A road may have no height limit of its own while its district has one, as a track may leave a value
to its section of line. `compat:fallbackPath` is the path to read where `compat:edgePath` gives
nothing:

```turtle
ex:height a compat:Rule ; compat:vehiclePath ex:height ; compat:constraint sh:minInclusive ;
    compat:edgePath osm:maxheight ;
    compat:fallbackPath ( ex:district osm:maxheight ) .
```

An `sh:alternativePath` over the two is not the same: it compares both values, so the district's
limit would leave out a road that has a higher one of its own. The report gives the path that the
value was read on. A rule has one fallback path; in a `compat:field` or `compat:selectBy` sub-rule
it starts at the record, as its edge path does.

#### When other data tells what a missing value means

Some data says that a property does not apply, in another way than leaving it out: a road with
`ex:notApplicable osm:maxheight` has no height limit, and that is known. A rule with
`compat:whenMissing compat:Fail` would leave it out all the same. `compat:implied` on the rule says
what such a missing value means:

```turtle
ex:height a compat:Rule ; compat:vehiclePath ex:height ; compat:edgePath osm:maxheight ;
    compat:constraint sh:minInclusive ; compat:whenMissing compat:Fail ;
    compat:implied [ compat:when [ sh:path ex:notApplicable ; sh:hasValue osm:maxheight ] ] ,
                   [ compat:when [ sh:path ex:roadClass ; sh:hasValue ex:Motorway ] ;
                     compat:value 4.5 ] .
```

| Property of an implied value | Value |
|---|---|
| `compat:when` | a SHACL Core shape: the edges without a value that this is for |
| `compat:value` | the value such an edge counts as having (one or more); without it, the edge passes the rule |

It is only for an edge without a value: an edge's own value goes first, then one on the
[fallback path](#a-value-from-somewhere-else). Where no `compat:when`
applies, `compat:noneValue` and `compat:whenMissing` decide as before. Where several apply, the edge
counts as having all their values, and one without a `compat:value` passes it. "A missing wire height
only matters where there is a wire" is
`compat:implied [ compat:when [ sh:path ex:contactLine ; sh:maxCount 0 ] ]`.

The report says when an implied value fails: `the edge has none, which counts as 2.5`. A
`compat:field` or `compat:selectBy` sub-rule can have implied values too, and there `compat:when` is
a shape for the record. The rule that has the `compat:field`s can only have them without a
`compat:value`.

#### What a vehicle's value stands for

Some vehicle values are not edge values. A truck has a trailer or not; a road takes trailers, takes
them with a permit, or doesn't. `compat:option` on a rule with `sh:in` or `sh:hasValue` says which
edge values a vehicle's value accepts:

```turtle
ex:trailer a compat:Rule ; compat:constraint sh:in ;
    compat:vehiclePath ex:trailer ; compat:edgePath ex:trailersAllowed ;
    compat:option [ compat:choice ex:NoTrailer ; compat:anyEdge true ] ,
                  [ compat:choice ex:Trailer ; compat:accepts ex:Yes ; compat:maybe ex:WithPermit ] .
```

| Property of an option | Value |
|---|---|
| `compat:choice` | the vehicle's value (one or more) that the option is for |
| `compat:accepts` | the edge values it accepts |
| `compat:maybe` | the edge values it may accept: the rule leaves the edge [open](#when-the-data-does-not-say), so `tt:unknown` decides for the filter, and the report says `unknown` with the edge's value |
| `compat:anyEdge true` | every edge passes, one without a value too, even under `compat:whenMissing compat:Fail` |

A vehicle value that is no option's choice stands for itself. A vehicle with several values passes
where one of them would, as in the other rules.

A feature that an edge requires is a rule of this kind. Some roads need a toll transponder: a
vehicle with one runs everywhere, one without it only where none is required.

```turtle
ex:transponder a compat:Rule ; compat:constraint sh:in ;
    compat:vehiclePath ex:hasTransponder ; compat:edgePath ex:requiresTransponder ;
    compat:option [ compat:choice true  ; compat:anyEdge true ] ,
                  [ compat:choice false ; compat:accepts false ] .
```

#### A vehicle given in the query

The vehicle need not be in the store. A sub-select or `VALUES` block that gives `?v_property`
and `?v_value` holds its values, one per row, and nothing is written:

```sparql
[] tt:function tt:route ; pgr:start_vid ex:A ; pgr:end_vid ex:D ; tt:rules ex:roadRules ;
   pgr:seq ?seq ; pgr:edge ?edge .
VALUES (?v_property ?v_value) { (ex:weight 30) (ex:height 4.0) }
{ SELECT ?id ?source ?target ?cost WHERE { ?id a ex:Road ; ex:from ?source ; ex:to ?target ; ex:len ?cost } }
```

With `tt:vehicle` too, a property given in the query replaces that vehicle's values in the
store, and its other properties are read from the store. A third column, `?vehicle`, says whose
value each row is, for several vehicles; `tt:vehicle` then names one of them, or is a variable
for a run of each (`tt:vehicle ?v`), and [`tt:routeStaged`](#one-route-over-several-vehicles-ttroutestaged)
takes them all in one route. A row without a property or a value is left out. This
goes for every function that takes `tt:vehicle`.

Rail works the same way:
[`profiles/rinf-compatibility.ttl`](../profiles/rinf-compatibility.ttl) holds the RINF rules
(gauge, gauging profile, energy supply, contact wire heights, current, ETCS level, class B
protection, train detection, train length, wheel diameter, and axle load: the track's
EN 15528 load capabilities, ranked in the profile by axle load and mass per metre, against the
vehicle's line category or axle load, at its maximum speed when it has one) for routing an
`era:VehicleType` over running tracks, with what of the RINF atlas rules it leaves out and why.
`tt:compatibilityShapes` (`tt:vehicle`, `tt:rules`, optionally `tt:shape <iri>` naming
the shape) returns the compiled shapes as `tt:subject`, `tt:predicate`, `tt:object` rows,
to inspect them or `INSERT` them into a graph.

A compiled shape keeps the rule it came from: each property shape has `rdfs:seeAlso` the rule
(a `compat:field` or `compat:selectBy` sub-rule's shapes name the rule of their record) and an
`sh:message` that names the rule and what the vehicle needs: the rule's `rdfs:label` (in
English, or without a language tag, when it has several), or else its paths (`height /
maxheight`), then `the vehicle needs at least 4` (`more than`, `at most`, `less than` for the
other range constraints, the value itself or `one of ...` for `sh:hasValue`, `only values
among ...` for `sh:in`, a `compat:maybe` value followed by `(maybe)`, `by rank` after a ranked rule's), with `; an edge without a value
fails` under `compat:whenMissing compat:Fail` (`is unknown` under `compat:Unknown`). A `compat:field` rule says `Load capability: no
trackLoadCapability record passes for the vehicle's 90`. A rule's own `sh:message` is used as
it is instead. Paths and values show their local names, numbers in their shortest form (`4`,
whether the store keeps `4.0` or `4`). In the
`tripletrail-shacl` crate, `compat::Compiled::source_of` maps a validation result (or, for a
rule whose missing value passes, which is an `sh:or` of the vehicle's node shape, the first of
its details) to the rule and the vehicle's values, and `Validator::report_foci` gives the
report on a list of focus nodes (the edges of a route) with the SHACL-SPARQL constraints run
once for all of them. The routing filter itself stays the conform-only check.

#### Why an edge is left out: `tt:compatibilityReport`

The filter says whether an edge conforms, not why. `tt:compatibilityReport` takes the
filter's inputs (`tt:vehicle` with `tt:rules`, or `tt:shapes` and `tt:shape`, with
`tt:focus`, `tt:data_graph` and `tt:constraint`) and the same edge sub-select, checks every
edge it gives, and returns one row per failing or unknown result, in the order of the edges (the
`tt:constraint` rows of edges without a focus node come last):

| Column | Value |
|---|---|
| `pgr:edge` | the edge (`?id`) |
| `tt:focus_node` | the node checked: `?id`, or the `tt:focus` column |
| `tt:rule` | the `compat:Rule` (a sub-rule's failures name the rule of its record), or the failing shape of `tt:shapes` (often a blank property shape); unbound for `tt:constraint` |
| `tt:path` | the edge path: a predicate's IRI, another path in SPARQL syntax |
| `tt:value` | the edge's value, one row each (for `sh:hasValue` and `sh:minCount`, the values it has); unbound when it has none |
| `tt:vehicle_value` | the vehicle's value the rule compares with, one row each |
| `tt:message` | the shape's `sh:message` (see above) with the row's edge value: `Nominal track gauge: the vehicle needs 1435, the edge has 1668`, or `..., the edge has none`; a rule's own `sh:message` as it is; or `tt:constraint <expression> is false` |
| `pgr:seq` | route mode: the step, from 1 |
| `pgr:agg_cost` | route mode: the cost of the route up to the step's edge |
| `tt:conforms` | whether the filter keeps the row's edge: `false` when one of its rows is a failure, or with `tt:unknown "fail"` an unknown |
| `tt:result` | what the row's rule says: `fail`, or `unknown` (above). On the row of a route's step, what all rules say of its edge: `fail` when one fails, else `unknown` when one is unknown, else `pass` |

```sparql
SELECT ?edge ?rule ?value ?vehicle_value ?message WHERE {
  SERVICE <http://w3id.org/tripletrail/pgr> {
    [] tt:function tt:compatibilityReport ; tt:vehicle ex:truck ; tt:rules ex:roadRules ;
       pgr:edge ?edge ; tt:rule ?rule ; tt:value ?value ;
       tt:vehicle_value ?vehicle_value ; tt:message ?message .
    { SELECT ?id ?source ?target ?cost WHERE { ?id a ex:Road ; ex:from ?source ; ex:to ?target ; ex:len ?cost } }
  }
}
```

For the truck above this gives, among others, `ex:s2 ex:height 3.8 4 "height /
(maxheight|(passesUnder/maxheight)): the vehicle needs at least 4, the edge has 3.8"`: the
3.8 m bridge (with an `rdfs:label` on the rule, the label instead of the paths). The edge sub-select may restrict the
edges to a corridor, a line or a route computed before. A query that is only this `SERVICE`
passes its `LIMIT` (and `OFFSET`) in, and the check stops once that many rows are found. A
result gives one row per edge value and vehicle value, so it can give several rows, and the
`LIMIT` counts rows, not edges. The
vehicle can be a variable, bound by `VALUES` or a sub-select inside the `SERVICE` or by the
pattern before it: each vehicle gets its own report, its rows binding the variable (the
routing functions take a vehicle variable the same way, one route per vehicle). On a grid of
319,200 road edges with three rules, the report on every edge took 1.1 s (46,740 rows), with
`LIMIT 100` 0.2 s; the filter's check of the same edges takes 0.4 s.

With `pgr:start_vid` and `pgr:end_vid`, or with two or more `pgr:via` vertices, the report
is in route mode (#953): it finds the route `pgr_dijkstra` (or `pgr_dijkstraVia`) finds on
the network without the rules and without `tt:constraint`, the route the vehicle would take
if it were allowed everywhere, and checks that route's edges, step by step. Each step gives
one row with `pgr:seq`, `pgr:edge`, `pgr:agg_cost`, `tt:conforms` and `tt:result` (the other
columns unbound), followed by one row per failing result of its edge, as in edge mode, with the same
`pgr:seq` and `pgr:agg_cost`. A step whose edge has one row in the sub-select also gives its
`tt:focus_node`. Of an edge with several rows (one per track, with `tt:focus "c_track"`), every
row's node is checked, and the step fails when any of them does, as `tt:route` leaves the edge
out then. The rows of the vertices where a route or a leg ends are left
out. With the bridge above, the truck's direct route from `ex:A` to `ex:D` (over `ex:s1`, `ex:s2` and
`ex:s3`, 1 each) gives

```text
seq  edge   agg_cost  conforms  rule
1    ex:s1  0         true
2    ex:s2  1         false
2    ex:s2  1         false     ex:height
3    ex:s3  2         true
```

while `tt:route` with the same truck takes the long way round. The guide works through the
same on a network in the RINF vocabulary, with the profile's gauge rule:
[Which vehicles may go](guide/05-routing.md#which-vehicles-may-go). One end alone, or the ends
with `pgr:via`, is an error. The route's edges are checked together, as in edge mode, and a `LIMIT`
passed in keeps the first rows of the route's report.

#### Why there is no route: `tt:routeBlockers`

When a constraint, shapes or rules leave no route, `tt:route` gives no rows. `tt:routeBlockers`
(#945) takes the same input and names the edges in the way: the left-out edges of the route that
crosses **the fewest left-out edges**, and of those the cheapest. That is the smallest set to allow
for a route to exist, also when several of them follow each other, as at a change of gauge. Like
`tt:alternativeRoutes` it is written in `tt:` only.

```sparql
[] tt:function tt:routeBlockers ; pgr:start_vid ex:A ; pgr:end_vid ex:D ;
   tt:vehicle ex:truck ; tt:rules ex:roadRules ;
   tt:reason ?reason ; pgr:seq ?seq ; pgr:edge ?edge ; pgr:source ?from ; pgr:target ?to ;
   tt:rule ?rule ; tt:value ?value ; tt:vehicle_value ?vehicle_value ; tt:message ?message .
{ SELECT ?id ?source ?target ?cost WHERE { ?id a ex:Road ; ex:from ?source ; ex:to ?target ; ex:len ?cost } }
```

`tt:reason` says which case it is, for each pair of a start and an end:

| `tt:reason` | Rows |
|---|---|
| none | no rows: `tt:route` finds a route |
| `blocked` | for each edge in the way, one row per result that leaves it out |
| `disconnected` | one row: there is no route even with every edge allowed |
| `start_not_in_network`, `end_not_in_network` | one row: the edge set has no such vertex |

The other columns are those of
[`tt:compatibilityReport`](#why-an-edge-is-left-out-ttcompatibilityreport), here only for what leaves
the edge out: a rule that passes what is unknown, or only adds a [penalty](#penalties-instead-of-leaving-edges-out),
is not in the way. With them come:

| Column | Value |
|---|---|
| `pgr:source`, `pgr:target` | the vertices of the edge in the direction of the route, whichever way the edge set has them |
| `pgr:seq`, `pgr:agg_cost` | the place of the edge on that route, from 1, and the cost of the route up to it |
| `pgr:start_vid`, `pgr:end_vid` | the pair the row is about |

It is one search per start on the network that `tt:route` keeps, so asking after an empty answer
does not build it again. Points, several starts and ends, and a vehicle variable work as in `tt:route`. With penalties, the
cheapest is the cheapest with the penalties of the edges in it, and `pgr:agg_cost` is without them. When the
start and the end are the same vertex there is nothing to say, and no row.

#### One route over several vehicles: `tt:routeStaged`

Some journeys need more than one vehicle: cargo that changes trains where the gauge does, an
electric locomotive that hands over to a diesel one, a load that goes on in a smaller truck.
`tt:routeStaged` (#947) finds the cheapest route over all of them at once, with the places to change.
It is written in `tt:` only.

```sparql
[] tt:function tt:routeStaged ; pgr:start_vid ex:A ; pgr:end_vid ex:D ; tt:rules ex:roadRules ;
   tt:max_handovers 1 ;
   pgr:seq ?seq ; pgr:node ?node ; pgr:edge ?edge ; pgr:cost ?cost ; pgr:agg_cost ?agg_cost ;
   tt:leg ?leg ; tt:vehicle ?with .
VALUES (?vehicle ?v_property ?v_value) { (ex:truck ex:weight 30) (ex:van ex:weight 3) }
VALUES (?h_node ?h_from ?h_to ?h_cost) { (ex:Depot ex:truck ex:van 5) }
{ SELECT ?id ?source ?target ?cost WHERE { ?id a ex:Road ; ex:from ?source ; ex:to ?target ; ex:len ?cost } }
```

- **The vehicles** are a sub-select or `VALUES` block with `?vehicle`, as for
  [a vehicle given in the query](#a-vehicle-given-in-the-query), at most 16. For a vehicle that is
  in the store, a row without a value is enough: `(ex:truck UNDEF UNDEF)`. The route may start
  with any of them and end with any.
- **The places to change** are a sub-select or `VALUES` block:

  | Column | Value |
  |---|---|
  | `?h_node` | the vertex, or a point of the call |
  | `?h_from`, `?h_to` | the vehicles before and after. Unbound, or without the column: any |
  | `?h_cost` | what the change costs, in the unit of the edges' `?cost`; at least 0 |

  A row changes one way only. Rows with a place that is not in the network, or a vehicle that is not in the
  call, are left out, so one table can serve many calls.
- **`tt:max_handovers`** is how often a route may change: 2 unless given.

The rows are those of `tt:route`, with `tt:leg`, which counts from 1, and `tt:vehicle`, the vehicle of the
row. A change has a row of its own: the place as `pgr:node`, no `pgr:edge`, what it costs as
`pgr:cost`, and the leg and the vehicle before it. So `pgr:agg_cost` includes the changes, and of
routes that cost the same the one with the fewest changes is given. Without a route there are no rows.
With several starts and ends the routes are told apart by `pgr:start_vid` and `pgr:end_vid`, as in
`tt:route`.

The search holds a table of the whole network for each vehicle and number of changes that it reaches,
so a call with many vehicles needs more query memory than `tt:route`.

Each vehicle runs on the filtered network that `tt:route` keeps for it. Several starts and ends,
points, `tt:shapes`, `tt:constraint` and [penalties](#penalties-instead-of-leaving-edges-out) work
as in `tt:route`, for all vehicles alike; `tt:engine "ch"` does not.

Shapes can also be written by hand: `tt:shapes <graph>` validates each edge's focus node
against the shapes of a named graph, by their targets (`sh:targetClass`, ...), or against
every shape named with `tt:shape <iri>` whatever its targets. The focus node is `?id`, or
the `?c_*` column named by `tt:focus "c_track"` (the track behind an edge, say); a row
without one passes, and an edge is left out when any of its rows fails. Validation reads the
default graph, or `tt:data_graph <iri>`; a vehicle's values are read there and in the rules
graph. With `--union-default-graph` the default graph is every graph read as one (a triple in
several graphs once), so data and vehicles split over named graphs (one per data provider, say)
are validated without `tt:data_graph` (#949); a caller limited to some graphs still cannot use
the shape filters. The validator is SHACL Core (in the `tripletrail-shacl` crate): every target and path, and
`sh:class`, `sh:datatype`, `sh:nodeKind`, `sh:minCount`, `sh:maxCount`, the four ranges,
`sh:minLength`, `sh:maxLength`, `sh:pattern`, `sh:languageIn`, `sh:uniqueLang`, `sh:equals`,
`sh:disjoint`, `sh:lessThan`, `sh:lessThanOrEquals`, `sh:not`, `sh:and`, `sh:or`, `sh:xone`,
`sh:node`, `sh:property`, `sh:qualifiedValueShape`, `sh:closed`, `sh:hasValue` and `sh:in`, and
the SHACL 1.2 list constraints `sh:memberShape`, `sh:minListLength`, `sh:maxListLength` and
`sh:uniqueMembers`;
and SHACL-SPARQL, below. The filter says whether an edge conforms; `tt:compatibilityReport`, above,
says why. Shapes are compiled once and each distinct focus node is checked once, with
direct lookups in the store, on several threads. The filtered graph is cached with the
network like a constraint's (with `tt:engine "ch"`, the hierarchy is customized for it), by
shapes graph, or by rules graph and the values of the vehicle that the rules compare: vehicles
with the same values share it, stored or given in the query. A network keeps the 8 filtered
graphs used last, and their memory counts in `--network-cache-mb`. `tt:constraint`,
`tt:shapes` and `tt:vehicle` can be combined.

What a write does to a filtered graph depends on the predicates it touches, in whichever graph:

- One that the edge sub-select reads drops the filtered graphs, when it changes any edge.
- One that the shapes or rules read of the edges, any predicate used in the shapes or rules
  graph, and the SHACL and compat vocabularies drop the filtered graph.
- A vehicle's own properties drop nothing, unless an edge path or the rules graph uses them
  too: a vehicle whose values changed gets another filtered graph, and the other vehicles keep
  theirs. (With `tt:shapes` as well, they do drop it.)
- Any other predicate drops nothing, except when the shapes use SPARQL, rules or
  `sh:targetWhere`, which can read anything: then every write does.

With `--store oxigraph`, which does not say what an update changed, every update drops them all.

On a generated road grid of 319,200 edges (every seventh with a weight limit, length limit
or bridge), validating every edge against a truck's three rules takes 1.0 s on the TripleTrail
store (3.2 µs per edge, on 4 threads; 2.0 s on Oxigraph's store), and a later query with the
same truck finds the filtered graph cached: 36 ms, as fast as without a filter.

### SHACL-SPARQL and rules

A shape can check what Core cannot say with a SPARQL query:
`sh:sparql [ sh:select "..." ]` (with `sh:prefixes`; `$this`, `$PATH` in a property shape,
`$currentShape` and `$shapesGraph` are pre-bound, and every solution is a violation). Here a
bridge's clearance, less the safety margin its owner sets, must be above 4 m:

```turtle
GRAPH ex:shapes {
  ex:prefixes sh:declare [ sh:prefix "ex" ; sh:namespace "http://example.com/"^^xsd:anyURI ] .
  ex:Clearance a sh:NodeShape ; sh:targetClass ex:Road ;
      sh:sparql [ sh:prefixes ex:prefixes ; sh:select """
          SELECT $this WHERE {
              $this ex:passesUnder ?bridge .
              ?bridge osm:maxheight ?h ; ex:owner/ex:safetyMargin ?m .
              FILTER (?h - ?m <= 4.0)
          }""" ] .
}
```

SPARQL-based constraint components work too (`sh:ConstraintComponent` with `sh:parameter`,
`sh:validator` ASK validators, `sh:nodeValidator` and `sh:propertyValidator` SELECT
validators; parameters are pre-bound by their local names, so the 4.0 above can be
`$vehicle ex:height ?vh` with `ex:vehicle ex:truck` on the shape), and so do SPARQL-based
targets (`sh:target [ a sh:SPARQLTarget ; sh:select "SELECT ?this ..." ]`, and target types
with parameters). Queries run on the engine's evaluator, so they can call the geo functions,
with the data graph as default graph and the shapes graph as `GRAPH $shapesGraph`. Rather than
one query per edge, the focus nodes are bound by a `VALUES` block of a few thousand at a time
(as if it were the first element of the `WHERE` clause; a query that neither projects `$this`
nor can, such as one aggregating without grouping by it, runs per node): on that grid, a
bridge clearance check takes 1.1 s as a SPARQL constraint against 0.5 s as a Core path
constraint (3.5 and 1.7 µs per edge on the TripleTrail store; 6.1 and 4.0 µs on Oxigraph's), and
2.6 s (8.2 µs) when a triple rule first copies the clearance onto the roads.

SHACL-AF rules (`sh:rule`) derive values first: an `sh:TripleRule` makes `sh:subject
sh:predicate sh:object` triples from node expressions (`sh:this`, constants, `[ sh:path ... ]`
with `sh:nodes`, `[ sh:filterShape ... ]`, `sh:intersection`, `sh:union`), an `sh:SPARQLRule`
runs a CONSTRUCT (`sh:construct`) with `$this` pre-bound (also inside a pgr or path `SERVICE`,
for `pgr:start_vid $this`: see [vertices from the data](#vertices-from-the-data)). Rules run on their shape's focus
nodes that conform to their `sh:condition` shapes, in `sh:order`, in passes until nothing new
is inferred. When the `tt:shapes` graph has rules, they run in memory before validation, so
constraints (and compatibility rules) see the derived values; nothing is written to the
store. `tt:shaclRules` (`tt:shapes`, optionally `tt:data_graph`) returns what they infer as
`tt:subject`, `tt:predicate`, `tt:object` rows, to inspect or `INSERT`:

```sparql
INSERT { GRAPH ex:inferred { ?s ?p ?o } } WHERE { SERVICE <http://w3id.org/tripletrail/pgr> {
  [] tt:function tt:shaclRules ; tt:shapes ex:shapes ;
     tt:subject ?s ; tt:predicate ?p ; tt:object ?o . } }
```

Severities and messages (`sh:message`) are ignored, as no reports are made; `sh:values`
property values and function node expressions are not supported.

### Geometries

When the edge sub-select projects `?geom` (a line, from source to target), path
results can bind `pgr:geom`: the edge's geometry in the direction it is traversed (part of it
for a `withPoints` point). `tt:routeGeometry` (or `tt:route_geom`) is the whole route as one
`LINESTRING`, or a `MULTILINESTRING` where an edge does not start where the previous one ended,
and `tt:routeAsList` (or `tt:route_list`) its edges in order, as a string separated by spaces
like pgRouting's arrays. When only route-level columns are asked for (`pgr:path_id`,
`pgr:start_vid`, `pgr:end_vid`, `pgr:agg_cost` as the total, `tt:routeGeometry`,
`tt:routeAsList`), there is one row per route rather than one per step.

### Isochrones

`tt:isochrone` takes `pgr:start_vid` and `pgr:distance` and returns, per start,
`pgr:geom`: the concave hull (`tt:concavity`, default 2; lower is tighter) of the reached
vertices, the shapes of the reached edges and the points where the distance runs out along the
others; and `pgr:agg_cost`, the farthest cost reached. Coordinates come from `?x1 ?y1 ?x2 ?y2`
or from `?geom`.

### Time-dependent routing

`tt:routeAt` takes `tt:departure` (a number, or an
`xsd:dateTime`, counted in seconds) and a periods sub-select,
`{ SELECT ?edge ?t_from ?t_to ?t_cost ?t_reverse_cost WHERE { ... } }`: entering `?edge` at a
time in `[?t_from, ?t_to)` costs `?t_cost` (`?t_reverse_cost` against the edge's direction)
instead of its usual cost. An unbound or negative `?t_cost` closes the edge (a possession), a
higher one slows it (a temporary speed restriction), and an unbound `?t_from` or `?t_to` leaves
the period open on that side. Periods are a separate sub-select so that they can change without
the network being built again, and an edge can have many. A train may wait at a vertex for an
edge to open or get faster (`tt:wait false` forbids it); with waiting, arrival times never
decrease with departure times (FIFO) and the time-dependent Dijkstra is exact. Without waiting
it is exact only when no period lowers a cost. Costs then count time, waits included, and
`tt:time` gives the time each vertex is reached, as a date-time when the departure is one.

Where periods of an edge overlap, the one that starts latest wins: a peak from 07:00 to 09:00
counts over a period of the whole day, in whatever order they are given. Give an edge no two
periods with the same start.

#### Timetables

A train that leaves at 23:30 is an edge that exists only then (#2250). Give it the cost `-1`,
"no edge", and one period per departure with the time the ride takes as its `?t_cost`:

| Sub-select | Row | Meaning |
|---|---|---|
| edges | `(ex:ride ex:a ex:b -1)` | no way from a to b by itself |
| periods | `(ex:ride 100 101 60)` | leaves at 100, arrives at 160 |
| periods | `(ex:ride 200 201 60)` | leaves at 200, arrives at 260 |

- The period says when the edge can be entered, so a short one, such as a second, from the
  departure on. A departure at 100 catches the ride above, one at 101 waits for the next.
- Waiting for the departure is in the edge's `pgr:cost`, and after the last one the edge is
  closed.
- Such an edge runs from `?source` to `?target`. It can also be used the other way when a period
  has a `?t_reverse_cost`, or with `pgr:directed false`. An edge with a cost of its own in one
  direction stays one-way.
- A walk between two platforms is an ordinary edge, with its time as the cost.
- Write times as date-times, or as seconds from the start of the service day: ten past one in the
  night after it is 90600 (25:10).

One edge per ride lets `pgr:edge` name the trip to take. One edge per pair of stations, with a
period for every departure, keeps the network small when only the times matter. The guide has
[a journey by timetable](guide/05-routing.md#a-journey-by-timetable).

### Hierarchical routing

`tt:routeHierarchical` routes on a coarse network (the edge
sub-select, or `tt:network`) from `pgr:start_vid` to `pgr:end_vid`, then refines the route on a
fine network: `tt:fine_network <iri>`, or a sub-select projecting `?fine_id ?fine_source
?fine_target ?fine_cost` (and the other columns with `fine_` in front). A mapping sub-select,
`{ SELECT ?coarse_edge ?fine_edge WHERE { ... } }`, says which fine edges make up each coarse
edge. The fine route is the cheapest from `tt:fine_start_vid` to `tt:fine_end_vid` (by default
the coarse start and end; several are alternatives) using only the fine edges of the coarse
route's edges (the corridor); if they do not connect, the whole fine network is searched.
Its rows add `tt:coarse_edge` (the coarse edge a fine edge belongs to) and `tt:corridor`
(false after the fallback). `tt:refine` does the second half for a coarse route given as a
sub-select of `?coarse_edge` rows (ordered by `?seq` when projected), with the fine network as
the edge set. `tt:constraint` applies to the fine network.

### Alternative routes

`tt:alternativeRoutes` (#946) returns up to `pgr:K` routes from `pgr:start_vid` to
`pgr:end_vid` that differ from each other, cheapest first. `pgr_KSP` returns the K cheapest
paths, which on a network with parallel tracks are copies of one route with another track or
crossover in it.

The function and its own three parameters are written in `tt:` only: they are newer than the
older `pgr:` and `rail:` spellings of our own names, so those don't have them.

```sparql
[] tt:function tt:alternativeRoutes ; pgr:start_vid ex:a ; pgr:end_vid ex:d ;
   pgr:K 3 ; tt:max_shared 0.6 ; tt:max_stretch 1.5 ; tt:group_by "c_line" ;
   pgr:path_id ?route ; pgr:path_seq ?step ; pgr:edge ?edge ; pgr:agg_cost ?cost .
{ SELECT ?id ?source ?target ?cost ?c_line WHERE { ... } }
```

| Parameter | Default | Meaning |
|---|---|---|
| `pgr:K` | needed | The most routes to return, the best one included. |
| `tt:max_shared` | 0.6 | The largest share (0 to 1) of a route's cost on edges of any one cheaper route in the answer. |
| `tt:max_stretch` | 1.5 | The most a route may cost, as a multiple (at least 1) of the best one's cost. |
| `tt:group_by` | each edge is its own | A `?c_*` column of the edge set. Edges with the same value count as the same for `tt:max_shared`, such as all tracks of one line. An edge without a value is only the same as itself. |

The first route is a shortest path. Fewer than `pgr:K` routes is a normal answer: the network
has no more that differ enough, or none turned up. The search is the penalty method. It finds
the cheapest route, makes the edges (or groups) of that route 1.4 times dearer, and searches
again, at most 10 times `pgr:K`; it stops after ten searches in a row without a new route. The
raised costs only steer the search, and the costs in the answer are the edges' own. It finds
good alternatives rather than provably the cheapest set, and the same request on the same data
gives the same answer.

The result columns are those of `pgr_KSP`, with the route's number in `pgr:path_id`, per start
and end. `tt:constraint`, `tt:shapes`, `tt:vehicle` and a points sub-select work as for the
other path functions. `tt:engine "ch"` is refused, as the costs change with every search.

### Multi-criteria routes

`tt:paretoRoutes` returns the Pareto-optimal paths from
`pgr:start_vid` to `pgr:end_vid` under several costs: no other path is at least as good in every
one and better in one. `tt:criteria` names the cost columns of the edge set (or of
`tt:network`), in a string separated by spaces or commas or as repeated triples: `cost` (`?cost`,
and `?reverse_cost` the other way) and `?c_*` columns, whose value applies both ways along an
edge. Which arcs exist still follows `?cost`/`?reverse_cost`; rows with an unbound criterion and
arcs with a negative one are left out, and `tt:constraint`, `tt:shapes` and `tt:vehicle` filter
as for the other functions. `penalty` is a criterion too: what
[the rules add](#penalties-instead-of-leaving-edges-out) to the edges' costs, so
`tt:criteria "cost penalty"` gives the shortest route, the most compatible one and the trade-offs
between them.

```sparql
[] tt:function tt:paretoRoutes ; pgr:start_vid ex:a ; pgr:end_vid ex:d ;
   tt:criteria "c_time c_energy" ; tt:max_paths 20 ;
   pgr:path_id ?path ; tt:total_c_time ?time ; tt:total_c_energy ?energy ; tt:route_list ?edges .
{ SELECT ?id ?source ?target ?cost ?c_time ?c_energy WHERE { ... } }
```

The search is Martins' label-setting algorithm (labels settled in lexicographic order of their
costs, with target pruning). Paths come in lexicographic order of their costs (the first is the
best by the first criterion, ties broken by the next), numbered by `pgr:path_id` per start and
end; paths with equal costs are reported once. Columns: `seq`, `path_id`, `path_seq`, `start_vid`,
`end_vid`, `node`, `edge`, a criterion's name (the edge's cost in it), `agg_<name>` (before the
edge), `total_<name>` (the path's), and `route_list`; `cost`, `agg_cost` and `total_cost` are the
first criterion's unless one is named `cost`. With only `path_id`, `start_vid`, `end_vid`,
`total_*` and `route_list` asked for, there is one row per path. The Pareto set can grow
exponentially with the network, so `tt:max_paths` (default 100) caps it: at most that many
paths, and at most that many labels per vertex (a full vertex keeps its lexicographically
smallest ones). Within the cap the paths are Pareto-optimal and the first is always the
lexicographic optimum, but the set may be incomplete when the cap is reached. The
multi-criteria graph is built per query from the cached network (no hierarchy).

### Topology

These read the rows of an edge sub-select as they are, not a network:

- `tt:checkTopology` (`?id ?source ?target`, optionally `?cost ?reverse_cost`, `?geom` and
  `?x1 ?y1 ?x2 ?y2`) returns one row per problem: `tt:problem` is `dangling_vertex` (a vertex
  with one edge end), `ends_not_coincident` (an edge end further than `pgr:tolerance` from the
  first edge's end at the same vertex, by id; `tt:value` is the distance), `duplicate_id`
  (`tt:value` is the count), `self_loop`, `missing_cost`, `no_direction` (both costs negative),
  `missing_geometry` (when `?geom` is projected) or `incomplete` (no id, source or target), with
  `pgr:edge` and `pgr:node`.
- `pgr:analyzeGraph` returns one row: `tt:edges`, `tt:vertices`, `tt:dead_ends`,
  `tt:isolated` (edges with two dead ends), `tt:self_loops`, `tt:components`, and with
  `?geom` also `tt:gaps` (dead ends within the tolerance of another edge), `tt:intersections`
  (crossings away from edge ends) and `tt:ring_geometries`. Without `?source ?target` the
  topology is built from the geometries first.
- `tt:buildTopology` (`pgr_createTopology`) takes `?id ?geom` and gives every edge
  `pgr:source` and `pgr:target` vertices, numbered from 1, by snapping line ends within
  `pgr:tolerance` (default 0), plus the snapped `tt:x1 tt:y1 tt:x2 tt:y2`.
- `pgr_separateCrossing` and `pgr_separateTouching` return the pieces (`pgr:id`, `pgr:sub_id`,
  `pgr:geom`) of the edges cut where another edge crosses them, or ends on them within the
  tolerance; `pgr_nodeNetwork` cuts at both and numbers the pieces' vertices (`pgr:old_id`,
  `pgr:sub_id`, `pgr:source`, `pgr:target`, `pgr:geom`).
- `pgr_findCloseEdges` takes `pgr:point` geometries (or a `?pid ?geom` sub-select),
  `pgr:tolerance` and `pgr:cap` (default 1), and returns per point the closest edges:
  `pgr:edge_id`, `pgr:fraction`, `pgr:side` (`l`, `r` or `b`), `pgr:distance`, `pgr:geom` (the
  closest point) and `pgr:edge` (a line from the point to it), with `pgr:pid` (or `pgr:point`).
  Its rows fit a `withPoints` points sub-select. The points must be in the coordinate system of
  the edges, whose unit is that of the tolerance: a point in another one is an error that names
  both (#1924). Transform it with `st:ST_Transform`. A geometry without a system is in CRS84.
  On longitude and latitude the closest edge in degrees is often not the closest on the ground
  (a degree of longitude is shorter), so the answer has a `TripleTrail-Warning` header, which the
  Query page shows. Transform both sides to a system in metres, with the tolerance in metres:

  ```sparql
  SELECT ?pid ?edge ?fraction ?metres WHERE {
    SERVICE <http://w3id.org/tripletrail/pgr> {
      [] tt:function pgr:pgr_findCloseEdges ; pgr:tolerance 200 ;
         pgr:pid ?pid ; pgr:edge_id ?edge ; pgr:fraction ?fraction ; pgr:distance ?metres .
      { SELECT ?pid ?geom WHERE {
          ?pid a ex:Vehicle ; geo:asWKT ?p . BIND(st:ST_Transform(?p, 31370) AS ?geom) } }
      { SELECT ?id ?source ?target ?cost ?geom WHERE {
          ?id a ex:Road ; ex:from ?source ; ex:to ?target ; ex:length ?cost ; geo:asWKT ?g .
          BIND(st:ST_Transform(?g, 31370) AS ?geom) } }
    }
  }
  ```

Lengths and fractions are measured in the geometries' coordinates (planar).

### Network profiles

Network profiles are ready-made edge queries for a data model, in [`profiles/`](../profiles).
Which one suits depends on what the data publishes:

| Profile | For data with | An edge is | Pairs that connect |
|---|---|---|---|
| `era-sol.rq` | RINF sections of line | a section between two operational points | all of RINF 17 %, Norway 48 %, Lithuania 100 % |
| `era-sol-tracks.rq` | RINF sections of line with running tracks | a running track of a section | the same as `era-sol.rq` |
| `era-micro.rq` | RINF micro topology | a move from one track element to the next, as the switches allow it (never from one diverging leg to the other) | Norway 60 % |
| `era-micro-reversing.rq` | RINF micro topology | the same, and a reversal on every element | Norway 91 % |
| `era-micro-stations.rq` | RINF micro topology whose tracks name their elements | the same, and a reversal on the elements inside an operational point | Norway 89 % |
| `era-hybrid.rq` | any RINF data, of one network or several | what the data has: a move between track elements, or a running track of a section; and links between networks | all of RINF 92 % |
| `generic-triples.rq` | edges written with the `pgr:` vocabulary | what the data says | depends on the data |

The last column is the share of pairs of places (operational points, or track elements for the
micro topology, leaving and arriving in either direction) with a route between them, over all
pairs in the public RINF data of December 2026. Only Norway publishes a micro topology with
links between its elements there. RINF publishes no topology between national networks, so few
pairs over all of RINF connect without the links that `era-hybrid.rq` infers. Its share is of
all routes from 5,612 of the operational points.

With `era-sol-tracks.rq` parallel tracks are parallel edges, so a route names the track it uses,
and a rule (`tt:focus "c_track"`) or a constraint refuses one track and leaves the other. With
`era-sol.rq` and the tracks as rows of their section, a section is left out when any of its
tracks fails. A section that publishes no track is still an edge. The columns `?c_track`,
`?c_section`, `?c_country`, `?c_manager` and `?c_speed` (km/h) are there for constraints, unbound
where the data has no value: `tt:constraint "COALESCE(?c_speed, 0) >= 100"`. The edge's id is
the section's IRI and the track's with a space between, as one track may run over several sections:

```sparql
BIND(IRI(STRBEFORE(?edge, " ")) AS ?section)
BIND(IRI(STRAFTER(?edge, " ")) AS ?track)
```

For a section without a track, `STRAFTER(?edge, " ")` is the empty string.

The cost is the section's length in metres, the same for each of its tracks. To prefer the
faster track of two, change the cost to the running time in seconds, here with 50 km/h where no
speed is published:

```sparql
BIND(?km * 3600 / IF(COALESCE(?c_speed, 0) > 0, ?c_speed, 50) AS ?cost)
```

Without reversals many places cannot be reached, because a train cannot change between branches
that meet at a junction pointing away from each other. With `era-micro-reversing.rq` it may
reverse anywhere, also in the middle of a line. With `era-micro-stations.rq` it reverses only
on an element inside an operational point: one that a running track or siding of the point
names (`era:netReference`, `era:hasSequence`), and no track of a section of line. A reversal
costs the element's length plus 1000 m, which is how far a train would rather detour than
reverse once. To change that, change the one line `VALUES ?reversal { 1000 }`. The length of
the train is not checked against the element's.

`era-hybrid.rq` puts these together: the micro topology with reversals in stations where it is
published, the running tracks of the sections of line elsewhere, and links between the networks.
Two operational points with the same `era:uopid` are taken to be one place, which is how the
networks on both sides of a border name the same border point. The network is directed: with
`pgr:directed false` a route could enter and leave a point against that. No distance is used:
in the data of December 2026 border points of different networks within 300 m of each other
connect nothing that a shared identifier does not. A route goes
from `"<operational point>#in"` to `"<operational point>#out"`:

```sparql
[] tt:function pgr:pgr_dijkstra ;
   pgr:start_vid "http://example.org/op/Oslo#in" ; pgr:end_vid "http://example.org/op/Stockholm#out" ;
   pgr:edge ?edge ; pgr:agg_cost ?metres .
```

The first word of an edge's id says what it is, `STRBEFORE(?edge, " ")`: `element`, `reversal`
and `section` are published, `point` is the step on or off the tracks of an operational point
(cost 0), and `link` is inferred. A `link` costs nothing, except between two micro topologies
(`link turn`), where the switches at the border are not published: that costs as much as a
reversal, 1000 m. `?c_level` holds the same word for constraints, so
`tt:constraint "?c_level != 'link'"` keeps to published topology. The other columns are
`?c_track`, `?c_trackType`, `?c_section`, `?c_country`, `?c_manager` and `?c_speed`; points and
links have none of them, so write a constraint that accepts an unbound value
(`COALESCE(?c_speed, 100) >= 80`). The cost is the length in metres, set in one line, `BIND(?metres AS ?cost)`;
the profile's header has the expression for the running time, which prefers main tracks to
sidings and fast tracks to slow ones.

Other models (RailTopoModel, OSM, OpenTNF) are just other queries; the routing core does not
change.

## Paths over any predicates

`pgr:` routes over a weighted network built from an edge sub-select: the tool for rail routing,
costs, constraints and turn rules. For plain graph questions over any predicates, unweighted
("what is within 3 hops of this switch", "the chain of `skos:broader` up to the top", "how deep
is each class"), there are bounded property paths and the `path:` SERVICE (#234).

### Bounded property paths

`p{n}`, `p{n,m}`, `p{n,}` and `p{,m}` match `n` to `m` steps of `p`, as in Jena (from the SPARQL
1.1 drafts). Like `p+` they give each end once, however many walks reach it:

```sparql
SELECT ?near WHERE { ex:switch12 ex:connectedTo{1,3} ?near }
```

`{0,}`, `{1,}`, `{0,1}` and `{1}` are `*`, `+`, `?` and the predicate itself. Groups take
bounds too: `(ex:next/ex:next){2}`.

Paths without a repetition give a row for each way they match, as SPARQL 1.1 has it: `ex:a|ex:b`
is the `UNION` of its sides, so two nodes joined by both predicates give two rows. Write
`DISTINCT` to have each pair once.

### Path search

`SERVICE <http://w3id.org/tripletrail/path>` returns the paths themselves, as rows, in the manner
of QLever's path search and Stardog's path queries (`PREFIX path: <http://w3id.org/tripletrail/path#>`):

```sparql
SELECT ?step ?from ?edge ?to WHERE {
  SERVICE <http://w3id.org/tripletrail/path> {
    [] path:source ex:opA ; path:target ex:opB ; path:predicate era:netRelation ;
       path:step ?step ; path:from ?from ; path:edge ?edge ; path:to ?to .
  }
} ORDER BY ?step
```

| Parameter | Meaning |
|---|---|
| `path:source`, `path:target` | Where paths start and end: IRIs or literals, given once or more (or as a list). Without a target every node reached is an end; without a source the search runs backwards from the targets. A variable takes its values from the data as `pgr:start_vid` does ([vertices from the data](#vertices-from-the-data)), and binds each path's start (or end). |
| `path:predicate` | The edges: predicates followed from subject to object (once or more, or a list). Or, instead, a sub-select whose first two variables are an edge's ends and an optional third its label. With neither, every triple from an IRI to an IRI, read from the indexes as the search reaches each node. |
| `path:exceptPredicate` | Without `path:predicate` or a sub-select: predicates left out (once or more, or a list), such as `rdf:type`. |
| `path:direction` | `"out"` (default), `"in"` (object to subject) or `"both"`. |
| `path:graph` | Search one named graph's edges instead of the default graph's. |
| `path:minLength`, `path:maxLength` | In edges; 0 and unlimited by default. |
| `path:mode` | `"shortest"` (default): one shortest path from each start to each end it reaches, the first found breadth first. `"simple"`: every path that visits no node twice. `"all"`: every walk, nodes repeated, which needs `path:maxLength`. |
| `path:maxPaths` | At most this many paths from each start to each end (`simple` and `all`). |
| `path:nearest` | `k`, from 1 to 10,000 (#1345): at most the `k` nearest ends of each source, nearest first. The search runs breadth first from the source alone and stops once it has them. It needs a `path:source`, a `path:target` (the condition: a variable bound by a sub-select, `VALUES` or the pattern before the `SERVICE`) and the `shortest` mode. Ends nearer than `path:minLength` don't count. Which of the ends tied at the `k`-th distance come is not specified: add `ORDER BY ?len ?end` for a stable order. |

Outputs, each bound to a variable: `path:path` (the path's number, from 1), `path:start`,
`path:end`, `path:length`, and per edge `path:step` (from 1), `path:from`, `path:edge` and
`path:to`, in the direction walked. With a per-edge output there is a row for each edge (a
path of no edges gives one row with them unbound); without one, a row for each path. A call
returning more than a million edges in all is refused. The paths and their rows count against the
[query memory](server.md#operations) (else 1 GiB), as those of the `pgr` service do: past it the
query fails with "need more memory than its limit" (503 over HTTP). It stops at the query's timeout.

Over every predicate, a shortest path from one source to one target is searched breadth first
from both ends at once, a whole level of the smaller side at a time, until the two meet. It
reads the neighbours of the nodes within about half the path's length of each end, not the
whole dataset (#819). When several shortest paths tie, it may give another of them than the
search from the source alone would.

The nearest things that meet a condition, when the target is not known: the condition is the
target's sub-select, any pattern over the variable (a class, a predicate it has; a `text:query`
match goes in a sub-select before the `SERVICE`, as full-text search is not allowed inside one),
and `path:nearest` stops the search once it has that many:

```sparql
# The 3 stations nearest to the signal, along network links only.
SERVICE <http://w3id.org/tripletrail/path> {
  [] path:source ex:sig42 ; path:target ?station ; path:predicate ex:next ;
     path:direction "both" ; path:nearest 3 ; path:length ?hops .
  { SELECT ?station WHERE { ?station a ex:Station } }
}
```

`pgr_dijkstraNear` with `pgr:cap n` answers the same question on a weighted network: the `n`
nearest by the edges' costs (metres, minutes). Use it for routes, and `path:nearest` to count
links of any predicates, with no costs.

Hop counts, as Virtuoso's `t_step('step_no')`, are the shortest mode's ends and lengths:

```sparql
# The depth of each class below owl:Thing.
SERVICE <http://w3id.org/tripletrail/path> {
  [] path:target owl:Thing ; path:predicate rdfs:subClassOf ; path:minLength 1 ;
     path:start ?class ; path:length ?depth .
}
```
