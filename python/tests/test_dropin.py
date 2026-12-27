"""tripletrail.Engine in place of pyoxigraph.Store (issue #55)."""

import gc
import io
import re

import tripletrail as ox
import pytest
from tripletrail import Engine

EX = "http://example.com/"
NQ = f"""
<{EX}a> <{EX}p> "1"^^<http://www.w3.org/2001/XMLSchema#integer> .
<{EX}b> <{EX}p> "2"^^<http://www.w3.org/2001/XMLSchema#integer> <{EX}g1> .
<{EX}c> <{EX}p> "3"^^<http://www.w3.org/2001/XMLSchema#integer> <{EX}g2> .
"""


@pytest.fixture(params=["oxigraph", "tripletrail"])
def engine(request):
    e = Engine(store=request.param)
    e.bulk_load(NQ.encode(), ox.RdfFormat.N_QUADS)
    return e


def total(engine, **kwargs):
    rows = list(engine.query("SELECT (SUM(?o) AS ?s) WHERE { ?x <http://example.com/p> ?o }", **kwargs))
    return int(rows[0]["s"].value)


def test_dataset_options(engine):
    g1, g2 = ox.NamedNode(EX + "g1"), ox.NamedNode(EX + "g2")
    assert total(engine) == 1
    # The union of all graphs, the default one included, as in pyoxigraph.
    assert total(engine, use_default_graph_as_union=True) == 6
    assert total(engine, default_graph=g1) == 2
    assert total(engine, default_graph=[ox.DefaultGraph(), g2]) == 4
    rows = engine.query("SELECT ?g WHERE { GRAPH ?g { ?s ?p ?o } }", named_graphs=[g2])
    assert [r["g"] for r in rows] == [g2]


def test_prefixes_and_substitutions(engine):
    rows = list(
        engine.query(
            "SELECT ?x ?o WHERE { GRAPH ?g { ?x ex:p ?o } }",
            prefixes={"ex": EX},
            substitutions={ox.Variable("o"): ox.Literal(3)},
        )
    )
    assert [r["x"] for r in rows] == [ox.NamedNode(EX + "c")]
    engine.update("INSERT DATA { ex:d ex:p 4 }", prefixes={"ex": EX})
    assert total(engine) == 5
    # Any variable of the query, selected or not, and the variables of an update (#1522).
    rows = list(
        engine.query(
            "SELECT (COUNT(*) AS ?n) WHERE { GRAPH ?g { ?x ex:p ?o } }",
            prefixes={"ex": EX},
            substitutions={ox.Variable("g"): ox.NamedNode(EX + "g1")},
        )
    )
    assert rows[0]["n"].value == "1"
    engine.update(
        "INSERT { ?x ex:p ?v } WHERE { ?x ex:p 4 }",
        prefixes={"ex": EX},
        substitutions={ox.Variable("v"): ox.Literal(10)},
    )
    assert total(engine) == 15


def test_solution_get(engine):
    row = next(iter(engine.query("SELECT ?x ?y WHERE { ?x ?p ?o OPTIONAL { ?x ?q ?y FILTER(false) } }")))
    assert row.get("x") == ox.NamedNode(EX + "a")
    assert row.get("y") is None
    assert row.get("missing") is None
    assert row.get("missing", 7) == 7


def test_bulk_extend_and_graphs(engine):
    g3 = ox.NamedNode(EX + "g3")
    engine.bulk_extend([ox.Quad(ox.NamedNode(EX + "e"), ox.NamedNode(EX + "p"), ox.Literal(5), g3)])
    assert set(engine.named_graphs()) == {ox.NamedNode(EX + "g1"), ox.NamedNode(EX + "g2"), g3}
    assert engine.contains_named_graph(g3)
    engine.remove_graph(g3)
    assert not engine.contains_named_graph(g3)
    engine.clear_graph(ox.NamedNode(EX + "g1"))
    assert total(engine, use_default_graph_as_union=True) == 4
    engine.add_graph(g3)
    engine.clear()
    assert len(engine) == 0


def test_dump(engine):
    quads = list(ox.parse(engine.dump(format=ox.RdfFormat.N_QUADS), ox.RdfFormat.N_QUADS))
    assert len(quads) == 3
    out = io.BytesIO()
    engine.dump(out, ox.RdfFormat.TURTLE, from_graph=ox.NamedNode(EX + "g1"), prefixes={"ex": EX})
    assert b"ex:b" in out.getvalue()
    with pytest.raises(ValueError, match="DefaultGraph()"):
        engine.dump(format=ox.RdfFormat.TURTLE)


def test_dump_triples_without_from_graph():
    # Only a default graph: a format of triples writes it, without from_graph (#381).
    engine = Engine()
    engine.add(ox.Quad(ox.NamedNode(EX + "s"), ox.NamedNode(EX + "p"), ox.Literal("o")))
    out = engine.dump(format=ox.RdfFormat.N_TRIPLES)
    assert out == f'<{EX}s> <{EX}p> "o" .\n'.encode()
    assert b"<" in engine.dump(format=ox.RdfFormat.TURTLE)
    assert Engine().dump(format=ox.RdfFormat.TURTLE) == b""
    # A named graph too: which graph to write is the caller's choice.
    engine.add(ox.Quad(ox.NamedNode(EX + "s"), ox.NamedNode(EX + "p"), ox.Literal("o"), ox.NamedNode(EX + "g")))
    with pytest.raises(ValueError, match=EX + "g"):
        engine.dump(format=ox.RdfFormat.TURTLE)
    assert engine.dump(format=ox.RdfFormat.N_TRIPLES, from_graph=ox.DefaultGraph()) == out


def test_rdflib_store():
    rdflib = pytest.importorskip("rdflib")
    from tripletrail.rdflib import TripleTrailStore

    store = TripleTrailStore(store=Engine())
    ds = rdflib.Dataset(store=store)
    g = ds.graph(rdflib.URIRef(EX + "g"))
    g.parse(data=f"<{EX}s> <{EX}p> 1.0 .", format="turtle")
    g.add((rdflib.URIRef(EX + "s"), rdflib.URIRef(EX + "q"), rdflib.Literal("x")))
    assert len(g) == 2
    rows = list(g.query("SELECT ?o WHERE { ?s <http://example.com/q> ?o }"))
    assert [str(r[0]) for r in rows] == ["x"]
    assert rdflib.URIRef(EX + "g") in {c.identifier for c in ds.graphs()}
    assert b"<http://example.com/s>" in g.serialize(format="nt", encoding="utf-8")
    ds.remove_graph(g)
    assert len(store) == 0


def test_rdflib_store_gives_strings_as_rdflib_does():
    # #1783: a string had the datatype xsd:string, which rdflib does not treat as equal.
    rdflib = pytest.importorskip("rdflib")
    from rdflib import XSD, Literal

    s, p, q = (rdflib.URIRef(EX + n) for n in ("s", "p", "q"))
    for g in (rdflib.Graph(store="TripleTrail"), rdflib.Graph()):
        g.add((s, p, Literal("oak")))
        others = {Literal("chêne", lang="fr"), Literal(3), Literal("x", datatype=rdflib.URIRef(EX + "dt"))}
        for o in others:
            g.add((s, q, o))
        [row] = g.query(f"SELECT ?n (STR(?n) AS ?t) WHERE {{ ?s <{EX}p> ?n }}")
        made = g.query(f"CONSTRUCT {{ ?s <{EX}q> ?n }} WHERE {{ ?s <{EX}p> ?n }}").graph
        for v in (g.value(s, p), row[0], row[1], made.value(s, q)):
            assert v == Literal("oak") and v in {Literal("oak")} and v.datatype is None, repr(v)
        assert set(g.objects(s, q)) == others
    # Written with its datatype, it is the same term: found by, and given as, Literal("oak").
    g = rdflib.Graph(store="TripleTrail")
    g.parse(data=f'<{EX}s> <{EX}p> "oak"^^<{XSD.string}> .', format="nt")
    assert list(g.triples((None, None, Literal("oak")))) == [(s, p, Literal("oak"))]
    assert (s, p, Literal("oak", datatype=XSD.string)) in g


def test_literals_keep_their_lexical_form():
    # Documented difference (issue #55): the tripletrail store keeps lexical forms, Oxigraph's
    # store canonicalises; comparisons are by value in both.
    data = b'<http://example.com/a> <http://example.com/v> 100.0 .'
    # A computed decimal is written as Jena writes it on the tripletrail store ("100.0"),
    # canonically on Oxigraph's ("100").
    for store, expected, computed in [("tripletrail", "100.0", "100.0"), ("oxigraph", "100", "100")]:
        e = Engine(store=store)
        e.load(data, "text/turtle")
        assert [q.object.value for q in e] == [expected]
        assert len(list(e.query("SELECT ?s WHERE { ?s ?p ?v FILTER(?v = 100) }"))) == 1
        assert [r[0].value for r in e.query("SELECT (?v + 0 AS ?x) WHERE { ?s ?p ?v }")] == [computed]


def test_quads_for_pattern_matches_pyoxigraph():
    # Every kind of term, in the default and in named graphs, over several batches.
    data = f"""
_:b1 <{EX}p> "plain" .
_:b1 <{EX}p> "tekst"@nl <{EX}g1> .
<{EX}a> <{EX}p> "right"@ar--rtl _:g .
<{EX}a> <{EX}q> "line\\nbreak \\"quoted\\" \\\\ é"^^<{EX}dt> .
<{EX}a> <{EX}r> <<( <{EX}s> <{EX}p> _:b2 )>> <{EX}g1> .
""" + "".join(f"<{EX}s{i // 7}> <{EX}p{i % 7}> \"{i}\"^^<http://www.w3.org/2001/XMLSchema#integer> .\n" for i in range(10_000))
    pyox = pytest.importorskip("pyoxigraph")
    store = pyox.Store()
    store.load(data.encode(), pyox.RdfFormat.N_QUADS)
    for kind in ["oxigraph", "tripletrail"]:
        e = Engine(store=kind)
        e.load(data.encode(), ox.RdfFormat.N_QUADS)
        for pattern, pyox_pattern in [
            ((None, None, None), (None, None, None)),
            ((None, ox.NamedNode(EX + "p"), None), (None, pyox.NamedNode(EX + "p"), None)),
            ((ox.NamedNode(EX + "a"), None, None), (pyox.NamedNode(EX + "a"), None, None)),
        ]:
            # Blank node labels are each store's own.
            def norm(quads):
                return sorted(re.sub(r"_:\w+", "_:b", str(q)) for q in quads)
            assert norm(e.quads_for_pattern(*pattern)) == norm(store.quads_for_pattern(*pyox_pattern)), kind
            assert all(isinstance(q, ox.Quad) for q in e.quads_for_pattern(*pattern))
        assert len(list(e)) == len(store)
        # Taking a few quads does not read the rest.
        it = e.quads_for_pattern(None, None, None)
        assert isinstance(next(it), ox.Quad)


def test_lookups_and_projections():
    e = Engine()
    s, p, q = ox.NamedNode(EX + "s"), ox.NamedNode(EX + "p"), ox.NamedNode(EX + "q")
    g = ox.NamedNode(EX + "g")
    e.extend([ox.Quad(s, p, ox.Literal("1")), ox.Quad(s, p, ox.Literal("2", language="en")),
              ox.Quad(s, q, ox.NamedNode(EX + "o"), g)])
    # A lookup smaller than a batch, and one with nothing.
    assert [x.object for x in e.quads_for_pattern(s, q, None)] == [ox.NamedNode(EX + "o")]
    assert list(e.quads_for_pattern(q, q, None)) == []
    assert sorted(map(str, e.objects(s, p))) == ['"1"', '"2"@en']
    assert e.objects(s, q, ox.DefaultGraph()) == []
    assert e.objects(s, q, g) == [ox.NamedNode(EX + "o")]
    assert e.subjects(q, ox.NamedNode(EX + "o")) == [s]
    assert sorted(str(o) for _, o in e.predicate_objects(s)) == ['"1"', '"2"@en', f"<{EX}o>"]


def test_no_pyoxigraph_needed():
    import sys

    assert "pyoxigraph" not in sys.modules or ox.NamedNode is not sys.modules["pyoxigraph"].NamedNode
    assert ox.Store is Engine
    assert type(next(iter(Engine().query("SELECT (1 AS ?x) {}")))["x"]) is ox.Literal


def test_pyoxigraph_terms_are_accepted():
    pyox = pytest.importorskip("pyoxigraph")
    e = Engine()
    e.add(pyox.Quad(pyox.NamedNode(EX + "s"), pyox.NamedNode(EX + "p"), pyox.Literal("1", language="en")))
    e.extend([pyox.Quad(pyox.BlankNode("b"), pyox.NamedNode(EX + "p"), pyox.Literal(2), pyox.NamedNode(EX + "g"))])
    assert sorted(str(q) for q in e) == [
        f'<{EX}s> <{EX}p> "1"@en',
        f'_:b <{EX}p> "2"^^<http://www.w3.org/2001/XMLSchema#integer> <{EX}g>',
    ]
    assert e.objects(pyox.NamedNode(EX + "s"), pyox.NamedNode(EX + "p")) == [ox.Literal("1", language="en")]


def test_union_default_graph():
    e = Engine()
    e.update(f"INSERT DATA {{ GRAPH <{EX}a> {{ <{EX}x> <{EX}p> 1 }} GRAPH <{EX}b> {{ <{EX}y> <{EX}p> 2 }} }}")
    assert not e.union_default_graph
    e.union_default_graph = True
    assert len(list(e.query(f"SELECT * WHERE {{ ?s <{EX}p> ?o }}"))) == 2
    e.update(f"INSERT {{ ?s <{EX}q> ?o }} WHERE {{ ?s <{EX}p> ?o }}")
    assert len(list(e.quads_for_pattern(None, ox.NamedNode(EX + "q"), None, ox.DefaultGraph()))) == 2


def test_lenient_load_and_syntax_error(tmp_path):
    """`lenient=` on load and bulk_load, and SyntaxError for a document that does not parse, as pyoxigraph (#968)."""
    bad = tmp_path / "bad.nt"
    bad.write_text('<http://a> <http://p> "x" .\n<http://a b> <http://p> "y" .\n')
    store = ox.Store()
    with pytest.raises(SyntaxError):
        store.bulk_load(path=str(bad), format=ox.RdfFormat.N_TRIPLES)
    store = ox.Store()
    store.bulk_load(path=str(bad), format=ox.RdfFormat.N_TRIPLES, lenient=True)
    assert len(store) == 2
    other = ox.Store()
    other.load(bad.read_bytes(), ox.RdfFormat.N_TRIPLES, lenient=True)
    assert len(other) == 2


def test_a_store_opens_again_after_a_lenient_load(tmp_path):
    """IRIs that are not valid are in the store's log like any other, so it opens with them (#2225)."""
    path = str(tmp_path / "store")
    iris = ["http://x/asset 1", "rel", "http://x/a>b", "http://x/a\nb"]
    store = ox.Store(path)
    store.load(b"<urn:a> <urn:b> 1 .", ox.RdfFormat.TURTLE)
    for iri in iris:
        written = iri.replace(" ", "\\u0020").replace(">", "\\u003E").replace("\n", "\\u000A")
        store.load(f"<{written}> <urn:b> 2 .".encode(), ox.RdfFormat.TURTLE, lenient=True)
    store.load(b"<urn:c> <urn:b> 3 .", ox.RdfFormat.TURTLE)
    before = {(q.subject.value, q.object.value) for q in store}
    assert before == {("urn:a", "1"), ("urn:c", "3")} | {(iri, "2") for iri in iris}
    del store
    # An update that uses them, from a store whose data is in a checkpoint.
    store = ox.Store(path)
    assert {(q.subject.value, q.object.value) for q in store} == before
    store.optimize()
    store.update("INSERT { ?s <urn:seen> true } WHERE { ?s <urn:b> ?o }")
    del store
    store = ox.Store.read_only(path)
    seen = store.quads_for_pattern(None, ox.NamedNode("urn:seen"), None, None)
    assert {q.subject.value for q in seen} == {s for s, _ in before}


def test_flush_optimize_and_read_only(tmp_path):
    """`flush()`, `optimize()` and `Store.read_only(path)`, as pyoxigraph (#969)."""
    quad = ox.Quad(ox.NamedNode("http://a"), ox.NamedNode("http://p"), ox.Literal("x"))
    store = ox.Store(str(tmp_path / "db"))
    store.add(quad)
    store.flush()
    store.optimize()
    assert not store.read_only
    del store
    gc.collect()
    ro = ox.Store.read_only(str(tmp_path / "db"))
    assert ro.read_only
    assert list(ro) == [quad]
    memory = ox.Store()
    memory.flush()
    memory.optimize()


def test_rdflib_store_finds_and_removes_what_it_gives():
    # #2038: rdflib rewrote the literal, and the store had no such triple.
    rdflib = pytest.importorskip("rdflib")
    from tripletrail.rdflib import TripleTrailStore

    xsd = "http://www.w3.org/2001/XMLSchema#"
    for text, datatype in [
        ("2026-01-02T03:04:05Z", "dateTime"),
        ("01", "integer"),
        ("1.5e0", "double"),
        ("1", "boolean"),
        ("+5", "int"),
    ]:
        e = Engine()
        e.load(f'<{EX}s> <{EX}p> "{text}"^^<{xsd}{datatype}> .', "ttl")
        g = rdflib.Dataset(store=TripleTrailStore(store=e)).default_graph
        [t] = g
        assert str(t[2]) == text and t in g and list(g.subjects(t[1], t[2])) == [t[0]]
        assert t[2].toPython() == rdflib.Literal(text, datatype=t[2].datatype).toPython()
        g.remove(t)
        assert len(g) == 0, text


def test_rdflib_store_takes_the_bindings_rdflib_takes():
    # #2045
    rdflib = pytest.importorskip("rdflib")
    from rdflib import Literal

    query = f"SELECT ?s WHERE {{ ?s <{EX}code> ?c }}"
    for g in (rdflib.Graph(store="TripleTrail"), rdflib.Graph()):
        for n in range(5):
            g.add((rdflib.URIRef(f"{EX}{n}"), rdflib.URIRef(EX + "code"), Literal(f"B{n}")))
        assert len(list(g.query(query, initBindings={"?c": Literal("B1")}))) == 1
        assert len(list(g.query(query, initBindings={"c": Literal("B1"), "yy": Literal("B1"), "zz": Literal(1)}))) == 1
        assert len(list(g.query(query, initBindings={"zz": Literal("B1")}))) == 5
        g.update(f"DELETE {{ ?s ?p ?c }} WHERE {{ ?s ?p ?c }}", initBindings={"?c": Literal("B1"), "zz": Literal(1)})
        assert len(g) == 4
    with pytest.raises(RuntimeError, match="has no"):
        Engine().query(query, substitutions={ox.Variable("zz"): ox.Literal("B1")})


@pytest.mark.parametrize("load", ["load", "bulk_load"])
def test_two_files_with_one_label_have_a_node_each(load):
    # #2424: many tools number the blank nodes of every file from 0.
    pyox = pytest.importorskip("pyoxigraph")
    files = [f"<{EX}ann> <{EX}address> _:b0 .\n_:b0 <{EX}city> \"Gent\" .\n",
             f"<{EX}bob> <{EX}address> _:b0 .\n_:b0 <{EX}city> \"Brugge\" .\n"]
    for m in (pyox, ox):
        store = m.Store()
        for f in files:
            getattr(store, load)(f.encode(), m.RdfFormat.N_TRIPLES)
        rows = store.query(f"SELECT ?who ?city {{ ?who <{EX}address>/<{EX}city> ?city }}")
        assert sorted((r[0].value, r[1].value) for r in rows) == [(EX + "ann", "Gent"), (EX + "bob", "Brugge")], m


@pytest.mark.parametrize("store", ["tripletrail", "oxigraph"])
def test_rdflib_store_gives_a_triple_of_two_graphs_once(store):
    # #2427
    rdflib = pytest.importorskip("rdflib")
    from tripletrail.rdflib import TripleTrailStore

    amount, jan, feb = (rdflib.URIRef(EX + n) for n in ("amount", "jan", "feb"))
    for union in (lambda s: rdflib.Dataset(store=s, default_union=True), lambda s: rdflib.ConjunctiveGraph(store=s)):
        rows = []
        for s in ("default", TripleTrailStore(store=Engine(store=store))):
            d = union(s)
            for n in range(50):
                d.get_context(jan).add((rdflib.URIRef(f"{EX}o{n % 7}"), amount, rdflib.Literal(n)))
            for n in range(0, 80, 3):
                d.get_context(feb).add((rdflib.URIRef(f"{EX}o{n % 7}"), amount, rdflib.Literal(n)))
            one = rdflib.URIRef(EX + "o3")
            for pattern in ((None, None, None), (one, None, None), (None, amount, None), (None, None, rdflib.Literal(3))):
                found = list(d.triples(pattern))
                assert len(found) == len(set(found)), pattern
                rows.append(sorted(found))
            rows.append(sum(o.toPython() for o in d.objects(None, amount)))
            rows.append(sorted((s, p, o, getattr(g, "identifier", g)) for s, p, o, g in d.quads((None, None, None, None))))
        half = len(rows) // 2
        assert rows[:half] == rows[half:]
        assert len(rows[-1]) == 50 + 27, "one row per graph"


@pytest.mark.parametrize("extension", ["nq", "trig", "jsonld", "ttl", "nt", "rdf"])
def test_dump_takes_the_format_of_the_extension(tmp_path, extension):
    """#2426: as pyoxigraph, and as `load(path=...)` reads the file again."""
    quad = ox.Quad(ox.NamedNode(EX + "s"), ox.NamedNode(EX + "p"), ox.Literal("o"))
    store = ox.Store()
    store.add(quad)
    for name, graph in [("all", None), ("one", ox.DefaultGraph())]:
        path = tmp_path / f"{name}.{extension}"
        store.dump(path, from_graph=graph)
        again = ox.Store()
        again.load(path=path)
        assert list(again) == [quad]


@pytest.mark.parametrize("name", ["out.nq.gz", "out.foo", "out"])
def test_dump_to_an_unknown_extension_writes_no_file(tmp_path, name):
    with pytest.raises(ValueError):
        ox.Store().dump(str(tmp_path / name))
    assert not (tmp_path / name).exists()
    ox.Store().dump(str(tmp_path / name), ox.RdfFormat.N_QUADS)
    assert (tmp_path / name).exists()


def test_errors_are_of_the_classes_of_pyoxigraph(tmp_path):
    """#2429"""
    missing = str(tmp_path / "missing.ttl")
    for call in [
        lambda: ox.Store().load(path=missing),
        lambda: ox.Store.read_only(missing),
        lambda: ox.Store().dump(str(tmp_path / "no-folder" / "out.nq")),
    ]:
        with pytest.raises(FileNotFoundError) as error:
            call()
        assert error.value.errno == 2
        assert str(tmp_path) in error.value.filename
    for value in [("a", "b", "c"), "a", 1, None]:
        with pytest.raises(TypeError, match="Quad"):
            ox.Store().add(value)
        with pytest.raises(TypeError, match="Quad"):
            ox.Store().extend([value])


@pytest.mark.parametrize("extension", ["ttl", "nt", "nq"])
def test_a_syntax_error_says_where_it_is(tmp_path, extension):
    """#2429, also in a file large enough to be parsed in parts."""
    line = "<http://e/s> <http://e/p> <http://e/o> .\n"
    for before in [2, 150_000]:
        text = line * before + "<http://e/s> oops .\n" + line * before
        bad = tmp_path / f"bad.{extension}"
        bad.write_text(text)
        with pytest.raises(SyntaxError) as error:
            ox.Store().load(path=bad)
        assert error.value.filename == str(bad)
        assert error.value.lineno == before + 1
        assert error.value.offset == 14
        with pytest.raises(SyntaxError) as error:
            ox.Store().load(text, extension)
        assert error.value.filename is None
        assert error.value.lineno == before + 1


def test_a_store_of_pyoxigraph_is_told_apart_and_left_alone(tmp_path):
    """#2428"""
    pyoxigraph = pytest.importorskip("pyoxigraph")
    path = tmp_path / "kg"
    store = pyoxigraph.Store(str(path))
    store.load(NQ.encode(), pyoxigraph.RdfFormat.N_QUADS)
    del store
    gc.collect()
    files = {f.name: f.stat().st_mtime_ns for f in path.iterdir()}
    for opens in [ox.Store, ox.Store.read_only]:
        with pytest.raises(OSError, match="store of Oxigraph"):
            opens(str(path))
    assert {f.name: f.stat().st_mtime_ns for f in path.iterdir()} == files
    # The steps of the README.
    dump = str(tmp_path / "kg.nq")
    pyoxigraph.Store.read_only(str(path)).dump(dump)
    moved = ox.Store(str(tmp_path / "moved"))
    moved.bulk_load(path=dump)
    assert len(moved) == 3
