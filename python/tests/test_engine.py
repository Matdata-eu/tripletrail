"""tripletrail against the acceptance test of issue #21."""

import io
import pickle
import threading
import time
import warnings

import tripletrail as ox
import pytest
from tripletrail import Engine

PREFIXES = """
PREFIX ex: <http://example.com/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX st: <http://w3id.org/tripletrail/st#>
"""

TTL = """
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:track geo:hasGeometry ex:g1 . ex:g1 geo:asWKT "LINESTRING Z(0 0 10, 10 0 20)"^^geo:wktLiteral .
ex:station geo:hasGeometry ex:g2 . ex:g2 geo:asWKT "POINT(50 50)"^^geo:wktLiteral .
"""


@pytest.fixture(params=["oxigraph", "tripletrail"])
def engine(request, tmp_path):
    e = Engine(store=request.param)
    path = tmp_path / "kg.ttl"
    path.write_text(TTL)
    e.load(path=str(path))
    return e


def test_query_returns_terms(engine):
    rows = list(engine.query(PREFIXES + "SELECT ?g (st:ST_LineInterpolatePoint(?w, 0.5) AS ?p) WHERE { ?g geo:asWKT ?w FILTER(geof:dimension(?w) = 1) }"))
    assert len(rows) == 1
    row = rows[0]
    assert row["g"] == ox.NamedNode("http://example.com/g1")
    assert row[0] == row["g"] == row[ox.Variable("g")]
    point = row["p"]
    assert isinstance(point, ox.Literal)
    assert point.value == "POINT Z(5 0 15)"
    assert point.datatype == ox.NamedNode("http://www.opengis.net/ont/geosparql#wktLiteral")


def test_update_with_spatial_filter(engine):
    engine.update(PREFIXES + """INSERT { ?f ex:inBox true } WHERE {
        ?f geo:hasGeometry/geo:asWKT ?w
        FILTER(geof:sfIntersects(?w, "POLYGON((-1 -1, 11 -1, 11 1, -1 1, -1 -1))"^^geo:wktLiteral)) }""")
    found = [q.subject for q in engine.quads_for_pattern(None, ox.NamedNode("http://example.com/inBox"), None)]
    assert found == [ox.NamedNode("http://example.com/track")]


def test_ask_construct_and_serialize(engine):
    assert engine.query("ASK { ?s ?p ?o }")
    assert not engine.query("ASK { ?s <http://example.com/none> ?o }")
    triples = list(engine.query("CONSTRUCT WHERE { ?s <http://www.opengis.net/ont/geosparql#hasGeometry> ?o }"))
    assert len(triples) == 2 and all(isinstance(t, ox.Triple) for t in triples)
    csv = engine.query("SELECT ?s WHERE { ?s <http://www.opengis.net/ont/geosparql#hasGeometry> ?o } ORDER BY ?s").serialize(format=ox.QueryResultsFormat.CSV)
    assert csv.replace(b"\r", b"") == b"s\nhttp://example.com/station\nhttp://example.com/track\n"
    out = io.BytesIO()
    engine.query("SELECT * { ?s ?p ?o } LIMIT 1").serialize(out, "application/sparql-results+json")
    assert out.getvalue().startswith(b'{"head":')


def test_load_into_named_graph_bytes_and_quads(engine):
    g = ox.NamedNode("http://example.com/step")
    engine.load(b'<http://example.com/a> <http://example.com/p> "x"@en .', ox.RdfFormat.N_TRIPLES, to_graph=g)
    quads = list(engine.quads_for_pattern(None, None, None, g))
    assert quads == [ox.Quad(ox.NamedNode("http://example.com/a"), ox.NamedNode("http://example.com/p"), ox.Literal("x", language="en"), g)]
    engine.add(ox.Quad(ox.NamedNode("http://example.com/b"), ox.NamedNode("http://example.com/p"), ox.Literal(1), g))
    assert len(list(engine.quads_for_pattern(None, None, None, g))) == 2
    engine.remove(ox.Quad(ox.NamedNode("http://example.com/b"), ox.NamedNode("http://example.com/p"), ox.Literal(1), g))
    assert len(engine) == 5


def test_load_keeps_blank_node_labels_unless_asked_to_rename():
    # As pyoxigraph's Store.load: a second load can refer to `_:b1` of the first (#840).
    nt = b'<http://example.com/a> <http://example.com/p> _:b1 .'
    count = "SELECT (COUNT(DISTINCT ?b) AS ?n) { ?s ?p ?b }"
    kept = Engine()
    kept.load(nt, "nt")
    kept.load(nt, "nt")
    assert next(kept.query(count))["n"].value == "1"
    assert ox.BlankNode("b1") in {q.object for q in kept.quads_for_pattern(None, None, None)}
    renamed = Engine()
    renamed.load(nt, "nt", rename_blank_nodes=True)
    renamed.bulk_load(nt, "nt", rename_blank_nodes=True)
    assert next(renamed.query(count))["n"].value == "2"


def test_named_graph_load_is_seen_by_the_spatial_index(engine):
    q = PREFIXES + 'SELECT (COUNT(*) AS ?n) WHERE { GRAPH ?x { ?g geo:asWKT ?w } FILTER(geof:sfWithin(?w, "POLYGON((0 0, 10 0, 10 10, 0 10, 0 0))"^^geo:wktLiteral)) }'
    assert next(engine.query(q))["n"].value == "0"
    engine.load('<http://example.com/b> <http://www.opengis.net/ont/geosparql#asWKT> "POINT(2 2)"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .', "nt", to_graph=ox.NamedNode("http://example.com/step"))
    assert next(engine.query(q))["n"].value == "1"


def test_errors_and_explain(engine):
    with pytest.raises(SyntaxError):
        engine.query("SELEC")
    explanation = engine.explain("SELECT * { ?s ?p ?o }")
    assert explanation.startswith('{"rows":4,')
    chain = "\n".join(f"<http://example.com/s{i}> <http://example.com/p> <http://example.com/s{i + 1}> ." for i in range(3000))
    engine.load(chain, "nt")
    # Four times every row with every row, 8 * 10^13 of them: no build does that in the time.
    pairs = " . ".join(f"?a{i} <http://example.com/p> ?b{i}" for i in range(4))
    with pytest.raises(TimeoutError):
        list(engine.query(f"SELECT (COUNT(*) AS ?n) WHERE {{ {pairs} FILTER(STR(?a0) < STR(?a3)) }}", timeout=0.2))


def test_tripletrail_store_on_disk(tmp_path):
    e = Engine(str(tmp_path / "db"), store="tripletrail")
    e.update(PREFIXES + 'INSERT DATA { ex:a ex:p "x" }')
    del e
    e = Engine(str(tmp_path / "db"), store="tripletrail")
    assert len(e) == 1
    with pytest.raises(ValueError):
        Engine(store="other")


def test_update_says_what_it_changed():
    # Net counts over the whole request (#1521): a guard that no longer holds changes nothing.
    e = Engine(store="tripletrail")
    assert e.update("INSERT DATA { <urn:x> <urn:rev> 1 }") == {"added": 1, "removed": 0}
    guarded = "DELETE { <urn:x> <urn:rev> 1 } INSERT { <urn:x> <urn:rev> 2 } WHERE { <urn:x> <urn:rev> 1 }"
    assert e.update(guarded) == {"added": 1, "removed": 1}
    assert e.update(guarded) == {"added": 0, "removed": 0}


def test_result_cache():
    e = Engine()
    e.update("INSERT DATA { <http://example.com/a> <http://example.com/p> 1 }")
    e.set_result_cache(1 << 20)
    q = "SELECT ?s WHERE { ?s <http://example.com/p> 1 }"
    assert len(list(e.query(q))) == 1
    assert len(list(e.query(q))) == 1
    assert e.result_cache_stats()["hits"] == 1
    e.update("DELETE DATA { <http://example.com/a> <http://example.com/p> 1 }")
    assert list(e.query(q)) == []


def test_prepared_query_runs_with_new_values(engine):
    q = engine.prepare(
        "SELECT ?f ?w WHERE { ?f geo:hasGeometry/geo:asWKT ?w }",
        prefixes={"geo": "http://www.opengis.net/ont/geosparql#"},
    )
    assert isinstance(q, ox.PreparedQuery)
    assert [v.value for v in q.variables] == ["f", "w"]
    station = ox.NamedNode("http://example.com/station")
    rows = engine.query(q, substitutions={ox.Variable("f"): station})
    assert [r["w"].value for r in rows] == ["POINT(50 50)"]
    assert len(list(engine.query(q))) == 2
    with pytest.raises(ValueError):
        engine.query(q, base_iri="http://example.com/")


def test_a_str_in_substitutions_is_a_type_error(engine):
    # A text and an IRI are both a str: as an IRI, a text with a colon found nothing (#1721).
    engine.update('INSERT DATA { <urn:t1> <urn:plate> "NL:1234" }')
    q = "SELECT ?s WHERE { ?s <urn:plate> $plate }"
    assert len(list(engine.query(q, substitutions={"plate": ox.Literal("NL:1234")}))) == 1
    says = r"substitutions\['plate'\] is a str: .*Literal.*NamedNode"
    for plate in ("NL:1234", "1-ABC-003"):
        for name in ("plate", "$plate", ox.Variable("plate")):
            with pytest.raises(TypeError, match=says):
                engine.query(q, substitutions={name: plate})
        with pytest.raises(TypeError, match=says):
            engine.query(engine.prepare(q), substitutions={"plate": plate})
        with pytest.raises(TypeError, match=says):
            engine.update("DELETE WHERE { ?s <urn:plate> ?plate }", substitutions={"plate": plate})


def test_deeply_nested_triple_terms_are_a_syntax_error(engine):
    # Far deeper than 128 levels overflowed the stack and killed the interpreter.
    depth = 20_000
    deep = "<urn:s> <urn:p> " + "<<( <urn:s> <urn:p> " * depth + "<urn:o>" + " )>>" * depth + " .\n"
    with pytest.raises(SyntaxError, match="nested triple terms"):
        list(ox.parse(deep.encode(), ox.RdfFormat.N_TRIPLES))
    with pytest.raises(SyntaxError, match="nested triple terms"):
        engine.load(deep, "nt")
    ok = "<urn:s> <urn:p> " + "<<( <urn:s> <urn:p> " * 128 + "<urn:o>" + " )>>" * 128 + " .\n"
    assert len(list(ox.parse(ok.encode(), ox.RdfFormat.N_TRIPLES))) == 1


@pytest.mark.parametrize(
    "form", ["SELECT (COUNT(*) AS ?n)", "CONSTRUCT { ?a ex:most ?m } WHERE { SELECT ?a (MAX(?x) AS ?m)", "ASK"]
)
@pytest.mark.parametrize("prepared", [False, True])
def test_other_threads_run_while_a_query_does(form, prepared):
    """The GIL is released while a query is evaluated and its results are read (#1720)."""
    e = Engine()
    numbers = " ".join(f"ex:s{i} ex:v {i} ." for i in range(700))
    e.update(PREFIXES + "INSERT DATA { " + numbers + " }")
    # Every pair of numbers, none of which ASK finds.
    never = " && ?x < 0" if form == "ASK" else ""
    text = PREFIXES + form + " WHERE { ?a ex:v ?x . ?b ex:v ?y FILTER(?x * ?y + ?x >= ?y - 700" + never + ") }"
    if form.startswith("CONSTRUCT"):
        text += " GROUP BY ?a }"
    query = e.prepare(text) if prepared else text
    done = threading.Event()
    times = []

    def beat():
        while not done.is_set():
            times.append(time.perf_counter())
            time.sleep(0.001)

    beating = threading.Thread(target=beat)
    beating.start()
    try:
        # Long enough that a stall stands out from a busy machine's own pauses.
        start = time.perf_counter()
        while time.perf_counter() - start < 0.5:
            results = e.query(query)
            assert not results if form == "ASK" else len(list(results)) > 0
            asked = time.perf_counter() - start
    finally:
        done.set()
        beating.join()
    during = [t for t in times if start <= t <= start + asked]
    # Without the GIL it beats some hundreds of times; with it, only between two queries.
    assert len(during) > 50, f"{len(during)} beats in {asked:.2f} s"


def test_results_in_another_thread():
    # #2039: a panic, which `except Exception` did not catch.
    from concurrent.futures import ThreadPoolExecutor

    e = Engine()
    e.update("INSERT DATA { <urn:a> <urn:p> 1, 2 }")
    select, construct = "SELECT ?o { ?s ?p ?o }", "CONSTRUCT WHERE { ?s ?p ?o }"
    with ThreadPoolExecutor(1) as pool:
        for q in (select, construct):
            assert len(pool.submit(lambda: list(e.query(q))).result()) == 2
            result = pool.submit(e.query, q).result()
            for read in (lambda: list(result), lambda: result.serialize(format=ox.RdfFormat.TURTLE if q == construct else ox.QueryResultsFormat.JSON)):
                with pytest.raises(RuntimeError, match="asyncio.to_thread"):
                    read()
            # Its own thread still can.
            assert len(pool.submit(list, result).result()) == 2
        # Let go of here, unread: the store can be written, and the pool's thread goes on.
        del result
        for _ in range(20):
            pool.submit(e.query, select).result()
        e.update("DELETE WHERE { ?s ?p ?o }")
        assert len(pool.submit(lambda: list(e.query(select))).result()) == 0
        # A parsed result is not tied to a thread.
        json = b'{"head":{"vars":["o"]},"results":{"bindings":[{"o":{"type":"literal","value":"x"}}]}}'
        parsed = pool.submit(ox.parse_query_results, json, ox.QueryResultsFormat.JSON).result()
        assert [v.value for v in parsed.variables] == ["o"] and len(list(parsed)) == 1


def test_language_tags_are_written_as_rfc_5646():
    # As Jena writes them (#2073), and the terms too (#2258).
    e = Engine()
    e.load(b'<http://e/a> <http://e/p> "colour"@en-gb .', format=ox.RdfFormat.N_TRIPLES)
    rows = list(e.query('SELECT ?l (LANG(?l) AS ?t) { ?s ?p ?l FILTER(LANG(?l) = "en-GB") }'))
    assert [(r["l"].language, r["t"].value) for r in rows] == [("en-GB", "en-GB")]
    assert b'"colour"@en-GB' in e.dump(format=ox.RdfFormat.N_QUADS)
    assert b'"colour"@en-GB' in ox.serialize(iter(e), format=ox.RdfFormat.N_QUADS)
    results = e.query("SELECT ?l { ?s ?p ?l }").serialize(format=ox.QueryResultsFormat.JSON)
    assert b'"en-GB"' in results


def test_terms_have_the_language_tag_lang_gives():
    e = Engine()
    tags = ["de-CH-1996", "en-GB", "fr", "zh-Hant-TW"]
    for tag in tags:
        e.load(f'<http://e/s> <http://e/p> "x"@{tag.upper()} .'.encode(), format=ox.RdfFormat.N_TRIPLES)
    rows = list(e.query("SELECT ?o (LANG(?o) AS ?l) { ?s ?p ?o } ORDER BY LANG(?o)"))
    assert [r["l"].value for r in rows] == tags
    assert [r["o"].language for r in rows] == tags
    assert sorted(t.object.language for t in e.query("CONSTRUCT WHERE { ?s ?p ?o }")) == tags
    quads = list(e.quads_for_pattern(None, None, None, None))
    assert sorted(q.object.language for q in quads) == tags
    # The same term whatever the case, and written one way.
    literal = ox.Literal("x", language="EN-gb")
    assert literal == ox.Literal("x", language="en-GB") and hash(literal) == hash(ox.Literal("x", language="en-gb"))
    assert literal in [q.object for q in quads]
    assert (literal.language, str(literal), repr(literal)) == ("en-GB", '"x"@en-GB', "<Literal value=x language=en-GB>")
    s, p = ox.NamedNode("http://e/s"), ox.NamedNode("http://e/p")
    assert str(ox.Quad(s, p, literal)) == str(ox.Triple(s, p, literal)) == '<http://e/s> <http://e/p> "x"@en-GB'
    assert '"x"@en-GB' in str(ox.Dataset([ox.Quad(s, p, literal)]))
    assert pickle.loads(pickle.dumps(literal)) == literal
    assert ox.Quad(s, p, literal) in e
    # A term of another library with the tag in upper case is that term too.
    other = type("Literal", (), {"value": "x", "language": "en-GB", "datatype": None})()
    assert len(list(e.quads_for_pattern(None, None, other, None))) == 1


MIXED = """PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX st: <http://w3id.org/tripletrail/st#>
"""
DISTANCE = 'st:ST_Distance(?w, "<http://www.opengis.net/def/crs/EPSG/0/28992> POINT(1 1)"^^geo:wktLiteral)'
TWO_SYSTEMS = "Geometries in two coordinate systems, CRS84 and EPSG:28992"


@pytest.mark.parametrize("read", [list, lambda r: r.serialize(format=ox.QueryResultsFormat.CSV)])
def test_two_coordinate_systems_give_one_warning(engine, read):
    """#2032: the text of the server's `TripleTrail-Warning`, at the line that reads the rows."""
    query = MIXED + f"SELECT ({DISTANCE} AS ?d) {{ ?g geo:asWKT ?w }}"
    for q in [query, engine.prepare(query)]:
        with pytest.warns(UserWarning) as said:
            read(engine.query(q))
        assert len(said) == 1
        assert str(said[0].message).startswith(TWO_SYSTEMS)
        assert said[0].filename == __file__


def test_two_coordinate_systems_in_ask_and_construct(engine):
    with pytest.warns(UserWarning, match=TWO_SYSTEMS):
        assert not engine.query(MIXED + f"ASK {{ ?g geo:asWKT ?w FILTER({DISTANCE} < 5) }}")
    construct = MIXED + f"CONSTRUCT {{ ?g <http://e/d> ?d }} {{ ?g geo:asWKT ?w BIND({DISTANCE} AS ?d) }}"
    with pytest.warns(UserWarning, match=TWO_SYSTEMS):
        assert list(engine.query(construct)) == []


def test_one_coordinate_system_gives_no_warning(engine):
    with warnings.catch_warnings():
        warnings.simplefilter("error")
        rows = engine.query(MIXED + 'SELECT (st:ST_Distance(?w, "POINT(1 1)"^^geo:wktLiteral) AS ?d) { ?g geo:asWKT ?w }')
        assert all(row["d"] is not None for row in rows)
