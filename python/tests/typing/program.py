"""A program that `mypy --strict` accepts (#2042). CI checks it, and doesn't run it."""

import rdflib

import tripletrail as ox
from tripletrail import Engine, connect, diff
from tripletrail.rdflib import TripleTrailStore


def in_process() -> Engine:
    engine = Engine()
    engine.load('<urn:a> <urn:b> "1" .', "text/turtle")
    engine.load(path="kg.ttl", to_graph=ox.NamedNode("urn:g"))
    engine.add(ox.Quad(ox.NamedNode("urn:a"), ox.NamedNode("urn:b"), ox.Literal(2)))
    rows = engine.query("SELECT ?s { ?s ?p ?o }", substitutions={"o": ox.Literal("1")})
    assert isinstance(rows, ox.QuerySolutions)
    names: list[str] = [row["s"].value for row in rows]
    data: bytes = engine.dump()
    engine.dump("copy.nq")
    before = ox.Store.read_only("kg")
    writable: bool = not engine.read_only
    print(names, len(data), writable, diff(before, engine)["added"])
    for quad in engine:
        print(quad.subject, quad.graph_name)
    report = engine.validate(ox.NamedNode("urn:shapes"))
    print(report.conforms, [r["focus_node"] for r in report.results])
    return engine


def on_a_server() -> None:
    dataset = connect("http://localhost:7878", dataset="kg")
    changed = dataset.update("INSERT DATA { <urn:a> <urn:b> 1 }", timeout=5)
    print(changed["added"] if changed else "not told")
    workspace = connect("http://localhost:7878", workspace="track shapes", create=True)
    workspace.load(path="sample.ttl")
    for triple in workspace.infer():
        print(triple.subject)


def with_rdflib(engine: Engine) -> int:
    graph = rdflib.Dataset(store=TripleTrailStore(store=engine))
    return len(graph)
