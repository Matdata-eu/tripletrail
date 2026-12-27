#!/usr/bin/env python3
"""Asks a local pgRouting what its functions answer. See README.md beside this file.

    compare.py                    writes answers.txt, which `cargo test` reads
    compare.py random FILE SEED   other networks, for one run of the test: PGROUTING_ANSWERS=FILE

The database is the one that libpq's variables name (PGHOST, PGPORT, PGUSER, PGDATABASE).
Needs psycopg2."""

import os
import random
import sys
import time

import psycopg2

HERE = os.path.dirname(os.path.abspath(__file__))

# The arguments in front of the options, by function. E: the edges; R: turn restrictions;
# P: points on edges; S, T, V: starts, ends and via vertices as arrays; s: one start; the rest
# by the name that the call has.
ONE_PATH = "dijkstra bdDijkstra aStar bdAstar bellmanFord edwardMoore binaryBreadthFirstSearch"
ARGUMENTS = {
    **{name: "E S T" for name in ONE_PATH.split()},
    **{name: "E S T" for name in "dijkstraCost bdDijkstraCost aStarCost bdAstarCost".split()},
    "dijkstraCostMatrix": "E S",
    "bdDijkstraCostMatrix": "E S",
    "aStarCostMatrix": "E S",
    "bdAstarCostMatrix": "E S",
    "dagShortestPath": "E S T",
    "dijkstraNear": "E S T",
    "dijkstraNearCost": "E S T",
    "dijkstraVia": "E V",
    "KSP": "E S T K",
    "turnRestrictedPath": "E R s t K",
    "trsp": "E R S T",
    "trspVia": "E R V",
    "trsp_withPoints": "E R P S T",
    "trspVia_withPoints": "E R P V",
    "withPoints": "E P S T",
    "withPointsCost": "E P S T",
    "withPointsCostMatrix": "E P S",
    "withPointsKSP": "E P S T K driving_side",
    "withPointsDD": "E P S distance driving_side",
    "withPointsVia": "E P V",
    "drivingDistance": "E S distance",
    "breadthFirstSearch": "E S",
    "depthFirstSearch": "E S",
    "kruskalBFS": "E S",
    "kruskalDFS": "E S",
    "kruskalDD": "E S distance",
    "primBFS": "E S",
    "primDFS": "E S",
    "primDD": "E S distance",
    "maxFlow": "E S T",
    "boykovKolmogorov": "E S T",
    "edmondsKarp": "E S T",
    "pushRelabel": "E S T",
    "maxFlowMinCost": "E S T",
    "maxFlowMinCost_Cost": "E S T",
    "edgeDisjointPaths": "E S T",
    "lengauerTarjanDominatorTree": "E s",
    "contraction": "E methods",
    "TSP": "M",
    "TSPeuclidean": "X",
    "degree": "E N",
}
WHOLE = """connectedComponents strongComponents biconnectedComponents articulationPoints bridges
kruskal prim floydWarshall johnson maxCardinalityMatch stoerWagner lineGraph lineGraphFull
extractVertices topologicalSort transitiveClosure makeConnected isPlanar hawickCircuits
sequentialVertexColoring bipartite edgeColoring chinesePostman chinesePostmanCost""".split()
ARGUMENTS.update({name: "E" for name in WHOLE})

# The columns of the edges, by the word after `edges=`.
EDGES = {
    "plain": "id, source, target, cost, reverse_cost",
    "oneway": "id, source, target, cost",
    "xy": "id, source, target, cost, reverse_cost, x1, y1, x2, y2",
    "capacity": "id, source, target, cost::bigint AS capacity, reverse_cost::bigint AS reverse_capacity",
    "mincost": "id, source, target, cost::bigint AS capacity, reverse_cost::bigint AS reverse_capacity,"
    " (id % 4 + 1)::float8 AS cost, (id % 3 + 1)::float8 AS reverse_cost",
}


class Network:
    """`edges` as (id, source, target, cost, reverse_cost), `at` the coordinates by vertex,
    `points` as (pid, edge, fraction), `turns` as (cost, edges)."""

    def __init__(self, name, edges, at, points=(), turns=()):
        self.name, self.edges, self.at = name, edges, at
        self.points, self.turns = list(points), list(turns)

    def vertices(self):
        return sorted({v for e in self.edges for v in e[1:3]})

    def lines(self):
        def row(values):
            return " ".join(format(v, "g") for v in values)

        yield f"# edges {self.name} = " + "; ".join(map(row, self.edges))
        yield f"# at {self.name} = " + "; ".join(row((v, *xy)) for v, xy in self.at.items())
        if self.points:
            yield f"# points {self.name} = " + "; ".join(map(row, self.points))
        if self.turns:
            yield f"# turns {self.name} = " + "; ".join(row((c, *path)) for c, path in self.turns)

    def sql(self, kind):
        rows = ", ".join(
            f"({i}::bigint, {s}::bigint, {t}::bigint, {c}::float8, {r}::float8, {self.at[s][0]}::float8,"
            f" {self.at[s][1]}::float8, {self.at[t][0]}::float8, {self.at[t][1]}::float8)"
            for i, s, t, c, r in self.edges
        )
        names = "id, source, target, cost, reverse_cost, x1, y1, x2, y2"
        return f"SELECT {EDGES[kind]} FROM (VALUES {rows}) AS e({names})"

    def points_sql(self):
        rows = ", ".join(f"({p}::bigint, {e}::bigint, {f}::float8, 'b'::char)" for p, e, f in self.points)
        return f"SELECT * FROM (VALUES {rows}) AS p(pid, edge_id, fraction, side)"

    def turns_sql(self):
        rows = ", ".join(f"({c}::float8, ARRAY{list(path)}::bigint[])" for c, path in self.turns)
        return f"SELECT * FROM (VALUES {rows}) AS r(cost, path)"


def make(rnd, kind):
    """A network of 6 to 9 vertices whose numbers have one or two digits, on a small raster."""
    ids = rnd.sample(range(1, 21), rnd.randint(6, 9))
    spots = rnd.sample([(x, y) for x in range(5) for y in range(5)], len(ids))
    at = dict(zip(ids, spots))
    pairs = []
    if kind == "dag":
        ids.sort(key=lambda v: rnd.random())
        pairs = [(ids[a], ids[b]) for a in range(len(ids)) for b in range(a + 1, len(ids))]
        pairs = rnd.sample(pairs, len(ids) + 3)
    elif kind == "split":
        half = len(ids) // 2
        for part in (ids[:half], ids[half:]):
            pairs += [(part[i], part[i + 1]) for i in range(len(part) - 1)]
            pairs.append((part[-1], part[0]))
    else:
        # A tree, so that all is connected, and some more edges.
        for i in range(1, len(ids)):
            pairs.append(rnd.choice([(ids[i], rnd.choice(ids[:i])), (rnd.choice(ids[:i]), ids[i])]))
        pairs += [tuple(rnd.sample(ids, 2)) for _ in range(rnd.randint(2, 6))]
    if kind == "multi":
        pairs += [rnd.choice(pairs)] * 2 + [rnd.choice(pairs)[::-1]] + [(rnd.choice(ids),) * 2]
    numbers = rnd.sample(range(1, 3 * len(pairs)), len(pairs))
    # Costs that are all different, so that mostly one path is the cheapest. The others have
    # paths of equal cost.
    costs = rnd.sample(range(1, 200), 2 * len(pairs))
    edges = []
    for i, (s, t) in enumerate(pairs):
        if kind in ("ties", "zero"):
            cost = back = rnd.choice([0, 1] if kind == "zero" else [1, 2])
        else:
            cost, back = costs[2 * i : 2 * i + 2]
            if kind != "far":
                back = rnd.choice([cost, back])
        if kind == "dag" or (kind in ("oneway", "multi", "split") and rnd.random() < 0.4):
            back = -1
        elif kind in ("oneway", "multi") and rnd.random() < 0.3:
            cost = -1
        edges.append((numbers[i], s, t, cost, back))
    points = [
        (p + 1, rnd.choice(edges)[0], rnd.choice([0.25, 0.5, 0.75]))
        for p in range(3)
    ]
    points = list({(e, f): (p, e, f) for p, e, f in points}.values())
    return Network("", edges, at, points, turns(rnd, edges))


def turns(rnd, edges):
    """Two pairs of edges that follow each other, one that costs much more and one a little."""
    follow = [
        (a[0], b[0])
        for a in edges
        for b in edges
        if a[0] != b[0] and set(a[1:3]) & set(b[1:3])
    ]
    picked = rnd.sample(follow, 2)
    return [(1000, picked[0]), (5, picked[1])]


KINDS = "simple oneway multi split ties zero dag far".split()


def calls(rnd, net, kind):
    """The calls on a network, as answers.txt has them."""
    all_ = net.vertices()

    def some(n):
        return ",".join(map(str, rnd.sample(all_, min(n, len(all_)))))

    a, b = rnd.sample(all_, 2)
    unknown = 99
    both = ("", " directed=false")
    pairs = [f"start={a} end={b}", f"start={some(3)} end={some(3)}"]
    odd = [f"start={a} end={a}", f"start={a} end={unknown}", f"start={unknown},{a} end={b}"]
    for name in "dijkstra bdDijkstra bellmanFord edwardMoore dijkstraCost bdDijkstraCost".split():
        for d in both:
            for p in pairs + (odd if d == "" else []):
                yield f"{name} edges=plain {p}{d}"
    yield f"dijkstra edges=oneway {pairs[1]}"
    yield f"dijkstra edges=oneway {pairs[1]} directed=false"
    for name in "aStar bdAstar aStarCost bdAstarCost".split():
        for d in both:
            yield f"{name} edges=xy {pairs[1]}{d} heuristic=0"
        yield f"{name} edges=xy {odd[0]}"
    for name in "dijkstraCostMatrix bdDijkstraCostMatrix".split():
        for d in both:
            yield f"{name} edges=plain start={some(4)}{d}"
    for name in "aStarCostMatrix bdAstarCostMatrix".split():
        yield f"{name} edges=xy start={some(4)} heuristic=0"
    if kind in ("ties", "zero", "simple"):
        for d in both:
            yield f"binaryBreadthFirstSearch edges=plain {pairs[1]}{d}"
    yield f"dagShortestPath edges=oneway {pairs[1]}"
    apart = rnd.sample(all_, 5)
    two, three = ",".join(map(str, apart[:2])), ",".join(map(str, apart[2:]))
    for name in "dijkstraNear dijkstraNearCost".split():
        for d in both:
            yield f"{name} edges=plain start={two} end={three}{d}"
            yield f"{name} edges=plain start={two} end={three} cap=2{d}"
            yield f"{name} edges=plain start={two} end={three} cap=2 global=false{d}"
        for d in both:
            yield f"{name} edges=plain start={some(2)} end={some(3)}{d}"
        yield f"{name} edges=plain start={some(2)} end={some(3)} cap=2"
        yield f"{name} edges=plain start={some(2)} end={some(3)} cap=2 global=false"
    via = some(4)
    for d in both:
        side = "b" if d else "r"
        yield f"dijkstraVia edges=plain via={via}{d}"
        yield f"dijkstraVia edges=plain via={via}{d} U_turn_on_edge=false"
        yield f"trspVia edges=plain turns via={via}{d}"
        yield f"trspVia edges=plain turns via={via}{d} U_turn_on_edge=false"
        yield f"trspVia_withPoints edges=plain turns points via={a},-1,{b}{d} details=true"
        yield f"withPointsVia edges=plain points via={a},-1,{b}{d}"
        yield f"withPointsVia edges=plain points via={a},-1,{b}{d} details=true"
        for p in pairs:
            yield f"trsp edges=plain turns {p}{d}"
        yield f"turnRestrictedPath edges=plain turns start={a} end={b} K=3{d}"
        for heap in ("", " heap_paths=true"):
            yield f"KSP edges=plain start={a} end={b} K=3{d}{heap}"
        yield f"KSP edges=plain start={some(2)} end={some(2)} K=2{d}"
        for ends in (f"start=-1 end={b}", f"start={a},-1 end={b},-2"):
            for name in "withPoints withPointsCost".split():
                yield f"{name} edges=plain points {ends}{d}"
            yield f"withPoints edges=plain points {ends}{d} details=true"
            yield f"trsp_withPoints edges=plain turns points {ends}{d} details=true"
        yield f"withPointsCostMatrix edges=plain points start={a},-1,{b}{d}"
        yield f"withPointsKSP edges=plain points start=-1 end={b} K=2 driving_side={side}{d}"
        yield f"withPointsKSP edges=plain points start=-1 end={b} K=2 driving_side={side}{d} details=true"
        for far in (30, 150):
            yield f"drivingDistance edges=plain start={a} distance={far}{d}"
            yield f"drivingDistance edges=plain start={some(2)} distance={far}{d}"
            yield f"withPointsDD edges=plain points start=-1 distance={far} driving_side={side}{d}"
            yield f"withPointsDD edges=plain points start=-1 distance={far} driving_side={side}{d} details=true"
        for name in "breadthFirstSearch depthFirstSearch".split():
            yield f"{name} edges=plain start={a}{d}"
            yield f"{name} edges=plain start={some(2)}{d} max_depth=2"
        yield f"edgeDisjointPaths edges=plain start={a} end={b}{d}"
        yield f"edgeDisjointPaths edges=plain start={some(2)} end={some(2)}{d}"
        yield f"floydWarshall edges=plain{d}"
        yield f"johnson edges=plain{d}"
        for methods in ("1", "2", "1,2"):
            yield f"contraction edges=plain methods={methods}{d}"
        yield f"contraction edges=plain methods=1,2{d} forbidden={a}"
        yield f"lineGraph edges=plain{d}"
    yield f"drivingDistance edges=plain start={unknown} distance=3"
    yield f"drivingDistance edges=plain start={some(3)} distance=150 equicost=true"
    for name in ("kruskal", "prim"):
        yield name + " edges=plain"
        yield f"{name}BFS edges=plain start={a}"
        yield f"{name}BFS edges=plain start={some(2)} max_depth=2"
        yield f"{name}DFS edges=plain start={a}"
        yield f"{name}DFS edges=plain start={some(2)} max_depth=2"
        yield f"{name}DD edges=plain start={a} distance=100"
        yield f"{name}DD edges=plain start={unknown} distance=100"
    for name in "maxFlow boykovKolmogorov edmondsKarp pushRelabel".split():
        for p in [f"start={a} end={b}", f"start={a} end={unknown}"]:
            yield f"{name} edges=capacity {p}"
        s = rnd.sample(all_, 4)
        yield f"{name} edges=capacity start={s[0]},{s[1]} end={s[2]},{s[3]}"
    for name in "maxFlowMinCost maxFlowMinCost_Cost".split():
        yield f"{name} edges=mincost start={a} end={b}"
    for name in WHOLE:
        if name not in ("floydWarshall", "johnson", "kruskal", "prim", "lineGraph"):
            yield name + " edges=plain"
    yield "topologicalSort edges=oneway"
    yield "hawickCircuits edges=oneway"
    yield f"lengauerTarjanDominatorTree edges=plain start={a}"
    yield "degree edges=plain"
    yield f"TSP matrix=dijkstra start_id={a}"
    yield f"TSP matrix=dijkstra start_id={a} end_id={b}"
    yield f"TSPeuclidean coordinates start_id={a}"
    # Numbers of their own, so that adding calls here leaves the networks after this one as they are.
    rnd = random.Random(f"{a} {b}")
    for d in both:
        side = "b" if d else "r"
        for far in (60, 150):
            yield f"drivingDistance edges=plain start={some(3)} distance={far}{d} equicost=true"
            yield f"withPointsDD edges=plain points start=-1,{some(2)} distance={far} driving_side={side}{d} details=true equicost=true"


def sql_of(net, call):
    """The call in SQL."""
    name, *words = call.split(" ")
    given = dict(w.partition("=")[::2] for w in words)
    edges = net.sql(given.pop("edges", "plain"))

    def quoted(sql):
        return f"$q${sql}$q$"

    def array(values):
        return f"ARRAY[{values}]::bigint[]"

    def argument(letter):
        if letter == "E":
            return quoted(edges)
        if letter == "R":
            given.pop("turns")
            return quoted(net.turns_sql())
        if letter == "P":
            given.pop("points")
            return quoted(net.points_sql())
        if letter == "N":
            return quoted(f"SELECT * FROM pgr_extractVertices({'$v$' + edges + '$v$'})")
        if letter == "M":
            given.pop("matrix")
            ids = ",".join(map(str, net.vertices()))
            return quoted(
                f"SELECT * FROM pgr_dijkstraCostMatrix($v${edges}$v$, ARRAY[{ids}], directed := false)"
            )
        if letter == "X":
            given.pop("coordinates")
            rows = ", ".join(f"({v}, {x}::float8, {y}::float8)" for v, (x, y) in net.at.items())
            return quoted(f"SELECT * FROM (VALUES {rows}) AS c(id, x, y)")
        if letter in "ST":
            return array(given.pop({"S": "start", "T": "end"}[letter]))
        if letter in "st":
            return given.pop({"s": "start", "t": "end"}[letter])
        if letter == "V":
            return array(given.pop("via"))
        if letter == "methods":
            return array(given.pop("methods"))
        value = given.pop(letter)
        return f"'{value}'" if letter == "driving_side" else value

    arguments = [argument(a) for a in ARGUMENTS[name].split()]
    for key, value in given.items():
        if key == "forbidden":
            key, value = "forbidden_vertices", array(value)
        arguments.append(f"{key} := {value}")
    return f"SELECT * FROM pgr_{name}({', '.join(arguments)})"


def text(value):
    if value is None:
        return "NULL"
    if isinstance(value, bool):
        return str(value).lower()
    if isinstance(value, float):
        return format(value, ".15g")
    if isinstance(value, list):
        return "{" + " ".join(map(text, value)) + "}"
    return str(value)


def connect():
    """A new connection: some calls stop the server, which then needs a moment."""
    for wait in range(60):
        try:
            connection = psycopg2.connect("")
            break
        except psycopg2.OperationalError:
            if wait == 59:
                raise
            time.sleep(0.5)
    connection.autocommit = True
    cursor = connection.cursor()
    cursor.execute("set statement_timeout = '20s'; set client_min_messages = error")
    return cursor


def write(path, networks, rnd):
    cursor = connect()
    cursor.execute("select version(), postgis_lib_version(), pgr_version()")
    postgres, postgis, pgrouting = cursor.fetchone()
    versions = f"pgRouting {pgrouting}, PostGIS {postgis}, {postgres.split(' (')[0]}"
    out = ["# pgRouting's answers. Written by compare.py: don't edit.", "# " + versions]
    columns, answers, failed = {}, [], {}
    for net, kind in networks:
        out += net.lines()
        for call in dict.fromkeys(calls(rnd, net, kind)):
            name = call.split(" ")[0]
            try:
                cursor.execute(sql_of(net, call))
                rows = cursor.fetchall()
                columns[name] = [c.name for c in cursor.description]
                answer = "; ".join(",".join(map(text, row)) for row in rows)
            except psycopg2.Error as e:
                answer = "ERROR " + str(e).split("\n")[0]
                failed.setdefault((name, answer), call)
                if cursor.connection.closed:
                    cursor = connect()
            answers.append(f"{net.name}\t{call}\t{answer}")
    out += [f"# columns {name} = {' '.join(c)}" for name, c in sorted(columns.items())]
    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(out + answers) + "\n")
    print(len(answers), "calls of", len(columns), "functions")
    for (name, answer), call in failed.items():
        print(f"{answer[:150]}   in {call}", file=sys.stderr)


def networks(rnd, rounds):
    for i in range(rounds):
        for kind in KINDS:
            net = make(rnd, kind)
            net.name = f"{kind}{i + 1}"
            yield net, kind


if __name__ == "__main__":
    if sys.argv[1:] == []:
        rnd = random.Random(2538)
        write(os.path.join(HERE, "answers.txt"), list(networks(rnd, 1)), rnd)
    elif sys.argv[1:2] == ["random"] and len(sys.argv) == 4:
        rnd = random.Random(int(sys.argv[3]))
        write(sys.argv[2], list(networks(rnd, 5)), rnd)
    else:
        sys.exit(__doc__)
