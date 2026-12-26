"""The remote client (`tripletrail.connect`) and the notebook magics, against a `tripletrail serve`.

The server is the binary at `TRIPLETRAIL_BIN`, or the debug build of this repository; without one,
the tests are skipped.
"""

import os
import pathlib
import re
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

import tripletrail
from tripletrail import magics, remote

ROOT = pathlib.Path(__file__).resolve().parents[2]
E = "http://e/"


def _binary():
    found = os.environ.get("TRIPLETRAIL_BIN")
    if found:
        return found
    for target in [os.environ.get("CARGO_TARGET_DIR"), ROOT / "target"]:
        if target and (pathlib.Path(target) / "debug" / "tripletrail").exists():
            return str(pathlib.Path(target) / "debug" / "tripletrail")
    return None


@pytest.fixture(scope="module")
def server():
    binary = _binary()
    if binary is None:
        pytest.skip("no tripletrail binary: set TRIPLETRAIL_BIN")
    # The server keeps its workspaces in a folder under TMPDIR and removes it only on a graceful
    # stop; give it a private TMPDIR that goes away with the fixture.
    tmp = tempfile.TemporaryDirectory(prefix="tripletrail-remote-")
    process = subprocess.Popen(
        [binary, "serve", "--bind", "127.0.0.1:0"],
        stderr=subprocess.PIPE,
        text=True,
        env={**os.environ, "TMPDIR": tmp.name},
    )
    url = None
    for line in process.stderr:
        found = re.search(r"listening on (http://[^/ ]+)", line)
        if found:
            url = found.group(1)
            break
    assert url, "the server did not start"
    yield url
    process.terminate()
    process.wait(timeout=30)
    tmp.cleanup()


DATA = """@prefix e: <http://e/> .
e:x a e:Station ; e:km 3 .
e:y a e:Station .
"""
SHAPES = """@prefix sh: <http://www.w3.org/ns/shacl#> .
<http://e/S> a sh:NodeShape ; sh:targetClass <http://e/Station> ;
  sh:property [ sh:path <http://e/km> ; sh:minCount 1 ] .
"""
RULES = """@prefix sh: <http://www.w3.org/ns/shacl#> .
<http://e/R> a sh:NodeShape ; sh:targetClass <http://e/Station> ;
  sh:rule [ a sh:TripleRule ; sh:subject sh:this ; sh:predicate <http://e/seen> ; sh:object true ] .
"""


def test_workspace(server, tmp_path):
    ws = tripletrail.connect(server, workspace="remote test", create=True)
    assert remote.default is ws
    assert tripletrail.connect(server, workspace="remote test").id == ws.id
    path = tmp_path / "stations.ttl"
    path.write_text(DATA)
    ws.load(path=path)
    ws.write_file("shapes/s.ttl", SHAPES)
    ws.write_file("rules/r.ttl", RULES)
    assert sorted(ws.files()) == ["data/stations.ttl", "rules/r.ttl", "shapes/s.ttl"]
    assert ws.read_file("data/stations.ttl") == DATA

    rows = ws.query("SELECT ?s ?km WHERE { ?s a <http://e/Station> OPTIONAL { ?s <http://e/km> ?km } } ORDER BY ?s")
    assert isinstance(rows, tripletrail.QuerySolutions)
    rows = list(rows)
    assert rows[0]["s"] == tripletrail.NamedNode(E + "x")
    assert rows[0]["km"] == tripletrail.Literal("3", datatype=tripletrail.NamedNode("http://www.w3.org/2001/XMLSchema#integer"))
    assert rows[1]["km"] is None
    assert bool(ws.query("ASK { <http://e/x> ?p ?o }"))
    triples = ws.query("CONSTRUCT WHERE { ?s <http://e/km> ?o }")
    assert list(triples) == [tripletrail.Triple(tripletrail.NamedNode(E + "x"), tripletrail.NamedNode(E + "km"),
                                             tripletrail.Literal("3", datatype=tripletrail.NamedNode("http://www.w3.org/2001/XMLSchema#integer")))]
    assert b"<http://e/km>" in triples.serialize()
    assert "plan" in ws.explain("SELECT * { ?s ?p ?o }")

    report = ws.validate()
    assert not report.conforms and len(report) == 1
    result = report.results[0]
    assert result["focus_node"] == tripletrail.NamedNode(E + "y")
    assert result["result_path"] == "<http://e/km>"
    assert result["severity"] == tripletrail.NamedNode("http://www.w3.org/ns/shacl#Violation")
    assert b"ValidationReport" in report.serialize()
    assert any(t.object == tripletrail.NamedNode("http://www.w3.org/ns/shacl#ValidationReport") for t in report.triples())

    inferred = ws.infer()
    assert len(inferred) == 2 and all(t.predicate == tripletrail.NamedNode(E + "seen") for t in inferred)
    traced = ws.infer(provenance=True)
    assert traced[0][1]["kind"] == "rule"

    assert b"<http://e/km>" in ws.dump(from_graph=tripletrail.DefaultGraph())
    assert b"<http://e/km>" in ws.dump()

    with pytest.raises(NotImplementedError):
        ws.update("INSERT DATA { <a:a> <a:b> <a:c> }")
    with pytest.raises(remote.RemoteError) as error:
        ws.write_file("data/bad.ttl", "<a> <b")
    assert error.value.status == 400

    ws.write_file("updates/tag.ru", "INSERT { ?s <http://e/tag> 1 } WHERE { ?s a <http://e/Station> }")
    ws.write_file("pipeline.yaml", "steps:\n  - load: data/\n  - update: updates/tag.ru\n")
    run = ws.run_pipeline()
    assert [s["report"]["status"] for s in run["steps"]] == ["ok", "ok"]
    assert len(list(ws.query("SELECT * { ?s <http://e/tag> ?o }", step=2))) == 2
    assert len(list(ws.query("SELECT * { ?s <http://e/tag> ?o }", step=1))) == 0
    blame = ws.blame(tripletrail.NamedNode(E + "x"), tripletrail.NamedNode(E + "tag"),
                     tripletrail.Literal("1", datatype=tripletrail.NamedNode("http://www.w3.org/2001/XMLSchema#integer")))
    assert blame["events"][0]["file"] == "updates/tag.ru"

    with pytest.raises(LookupError):
        tripletrail.connect(server, workspace="no such workspace")


def test_dataset(server):
    ds = tripletrail.connect(server, dataset="ds")
    ds.update("DROP SILENT ALL")
    ds.load(DATA, "ttl")
    ds.load(SHAPES, "text/turtle", to_graph=tripletrail.NamedNode(E + "shapes"))
    assert len(list(ds.query("SELECT * { ?s a <http://e/Station> }"))) == 2
    changed = ds.update("INSERT DATA { GRAPH <http://e/g> { <http://e/x> <http://e/p> 1 } }")
    assert changed == {"added": 1, "removed": 0}
    assert ds.update("INSERT DATA { GRAPH <http://e/g> { <http://e/x> <http://e/p> 1 } }") == {"added": 0, "removed": 0}
    assert b"<http://e/p>" in ds.dump(from_graph=tripletrail.NamedNode(E + "g"))
    assert b"<http://e/g>" in ds.dump()
    report = ds.validate(tripletrail.NamedNode(E + "shapes"))
    assert not report.conforms and report.results[0]["focus_node"] == tripletrail.NamedNode(E + "y")
    assert len(report.results[0]["key"]) == 32
    assert report.summary["results"] == len(report.results)
    assert report.summary["cells"][0]["samples"][0]["key"] in {r["key"] for r in report.results}
    with pytest.raises(remote.RemoteError):
        ds.query("SELECT nonsense")


def test_two_coordinate_systems_give_a_warning(server):
    """#2032: the server's `TripleTrail-Warning`, at the line that asked."""
    ds = tripletrail.connect(server, dataset="ds")
    query = """PREFIX geo: <http://www.opengis.net/ont/geosparql#> PREFIX st: <http://w3id.org/tripletrail/st#>
        SELECT (st:ST_Distance("POINT(1 1)"^^geo:wktLiteral, ?b) AS ?d) {
          VALUES ?b { "<http://www.opengis.net/def/crs/EPSG/0/28992> POINT(1 1)"^^geo:wktLiteral } }"""
    with pytest.warns(UserWarning, match="Geometries in two coordinate systems, CRS84 and EPSG:28992") as said:
        assert [row["d"] for row in ds.query(query)] == [None]
    assert len(said) == 1 and said[0].filename == __file__


def test_validation_messages(server):
    """A shape's `sh:message` is on its results (#1725), as the validator in process has it."""
    ds = tripletrail.connect(server, dataset="ds")
    ds.update("DROP SILENT ALL")
    ds.load(DATA, "ttl")
    shapes = tripletrail.NamedNode(E + "message-shapes")
    ds.load(
        """@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix e: <http://e/> .
        e:A a sh:NodeShape ; sh:targetNode e:x ;
          sh:property [ sh:path e:km ; sh:maxInclusive 1 ; sh:message "Too long" ] .
        e:B a sh:NodeShape ; sh:targetNode e:y ;
          sh:property [ sh:path e:name ; sh:minCount 1 ; sh:message "No name"@en , "Geen naam"@nl ] .""",
        "text/turtle",
        to_graph=shapes,
    )
    report = ds.validate(shapes)
    by_node = {r["focus_node"]: r for r in report.results}
    plain = by_node[tripletrail.NamedNode(E + "x")]
    assert plain["message"] == tripletrail.Literal("Too long") and len(plain["messages"]) == 1
    tagged = by_node[tripletrail.NamedNode(E + "y")]
    assert {m.value for m in tagged["messages"]} == {"No name", "Geen naam"}
    assert tagged["message"] in tagged["messages"]


def test_substitutions(server):
    ds = tripletrail.connect(server, dataset="ds")
    ds.update("DROP SILENT ALL")
    ds.load(DATA, "ttl")
    count = "SELECT (COUNT(*) AS ?n) WHERE { ?s a ?class }"
    station = tripletrail.NamedNode(E + "Station")
    rows = list(ds.query(count, substitutions={tripletrail.Variable("class"): station}))
    assert rows[0]["n"].value == "2"
    # A value is a term, never query text.
    odd = tripletrail.Literal('} ; DROP ALL ; #"')
    rows = list(ds.query(count, substitutions={"class": odd}))
    assert rows[0]["n"].value == "0"
    ds.update(
        "INSERT { ?s <http://e/seen> ?v } WHERE { ?s a ?class }",
        substitutions={"class": station, "v": tripletrail.Literal("yes")},
    )
    assert len(list(ds.query("SELECT * { ?s <http://e/seen> \"yes\" }"))) == 2
    with pytest.raises(remote.RemoteError):
        ds.query(count, substitutions={"unused": station})
    # A str is a text or an IRI: refused before anything is sent (#1721).
    for run in (ds.query, ds.update):
        with pytest.raises(TypeError, match=r"substitutions\['class'\] is a str: .*Literal.*NamedNode"):
            run(count, substitutions={"?class": E + "Station"})


def _fuseki_step(base_url, dataset, graph):
    """A step as written for Fuseki: an update to `{base_url}/{dataset}/update`."""
    import urllib.parse
    import urllib.request

    update = f"INSERT {{ GRAPH <{graph}> {{ ?s <http://e/seen> true }} }} WHERE {{ ?s a <http://e/Station> }}"
    urllib.request.urlopen(urllib.request.Request(
        f"{base_url}/{dataset}/update", data=urllib.parse.urlencode({"update": update}).encode()))


def test_python_step(server):
    ws = tripletrail.connect(server, workspace="python step", create=True)
    ws.load(DATA, "ttl", file="data/a.ttl")
    ws.write_file("pipeline.yaml", "steps:\n  - load: data/\n  - python: dim.steps:run\n    graph: http://e/py\n"
                                   "  - update: updates/tag.ru\n")
    ws.write_file("updates/tag.ru", "INSERT { ?s <http://e/tag> 1 } WHERE { GRAPH <http://e/py> { ?s ?p ?o } }")
    run = ws.run_pipeline()
    assert run["steps"][1]["report"]["status"] == "waiting"
    assert ws.step_endpoint(2) == (f"{server}/$/workspaces/{ws.id}/pipeline", "2")
    done = ws.run_step(2, _fuseki_step, graph="http://e/py")
    assert done["steps"][1]["report"]["status"] == "ok"
    run = ws.run_pipeline()
    assert run["steps"][2]["report"]["status"] == "ok"
    assert len(list(ws.query("SELECT * { ?s <http://e/tag> 1 }", step=3))) == 2


def test_history(server):
    ws = tripletrail.connect(server, workspace="history", create=True)
    ws.load(DATA, "ttl", file="data/a.ttl")
    list(ws.query("SELECT * { ?s ?p ?o }"))
    runs = ws.history()
    assert runs[0]["op"] == "query"
    assert runs[0]["client"] == "python"
    assert runs[0]["text"] == "SELECT * { ?s ?p ?o }"


def test_overlay(server):
    ds = tripletrail.connect(server, dataset="ds")
    ds.load(DATA, "ttl")
    before = len(list(ds.query("SELECT * { ?s ?p ?o }")))
    ws = tripletrail.connect(server, workspace="overlay", create=True)
    with pytest.raises(NotImplementedError):
        ws.update("INSERT DATA { <http://e/x> a <http://e/T> }")
    assert ws.overlay() is None
    quads = len(list(ds.query("SELECT * { { ?s ?p ?o } UNION { GRAPH ?g { ?s ?p ?o } } }")))
    assert ws.overlay("ds")["quads"] == quads
    ws.update("INSERT DATA { <http://e/x> a <http://e/T> }")
    assert len(list(ws.query("SELECT * { ?s ?p ?o }"))) == before + 1
    assert len(list(ds.query("SELECT * { ?s ?p ?o }"))) == before
    assert "A <http://e/x>" in ws.patch()
    assert len(ws.patch("added").splitlines()) == 1
    ws.drop_changes()
    assert len(list(ws.query("SELECT * { ?s ?p ?o }"))) == before
    ws.detach()
    assert ws.overlay() is None


class FakeShell:
    def __init__(self):
        self.user_ns = {}
        self.magics = {}

    def register_magic_function(self, function, kind, name):
        self.magics[name] = function


def test_magics(server):
    shell = FakeShell()
    tripletrail.load_ipython_extension(shell)
    assert set(shell.magics) == {"sparql", "shacl"}
    engine = tripletrail.Engine()
    engine.load(DATA, "text/turtle")
    shell.user_ns["e"] = engine
    table = shell.magics["sparql"]("e --out rows", "SELECT ?s WHERE { ?s a <http://e/Station> } ORDER BY ?s")
    assert len(table) == 2 and len(shell.user_ns["rows"]) == 2
    table = shell.magics["shacl"]("e --out report", SHAPES)
    assert len(table) == 1 and not shell.user_ns["report"].conforms
    # The shapes are gone again.
    assert not engine.contains_named_graph(tripletrail.NamedNode(magics._SHAPES))

    ws = tripletrail.connect(server, workspace="magics", create=True)
    ws.load(DATA, "ttl", file="data/a.ttl")
    table = shell.magics["sparql"]("", "SELECT ?s WHERE { ?s a <http://e/Station> }")
    assert len(table) == 2
    table = shell.magics["shacl"]("", SHAPES)
    assert len(table) == 1
    assert "shapes/notebook.ttl" in ws.files()


PIPELINE = """name: export test
union_default_graph: true
parameters:
  country: NO
steps:
  - load: data/
    graph: http://e/data
  - name: enrich
    update: updates/
  - name: rules
    infer: rules/r.ttl
    graph: http://e/step
    clear: true
    ordered: true
    all_constructed: true
  - validate: shapes/
    fail_on: never
    report: out/report.ttl
  - export: out/all.nq
  - export: out/step.nt
    graph: http://e/step
"""


def _pipeline_folder(root):
    for sub in ["data", "updates", "rules", "shapes"]:
        (root / sub).mkdir(parents=True)
    (root / "data/a.ttl").write_text(DATA)
    (root / "updates/01.ru").write_text("INSERT { ?s <http://e/country> ?_country } WHERE { ?s a <http://e/Station> }")
    (root / "rules/r.ttl").write_text(RULES)
    (root / "shapes/s.ttl").write_text(SHAPES)
    (root / "pipeline.yaml").write_text(PIPELINE)


def _sorted_lines(path):
    return sorted(path.read_text().splitlines())


def test_pipeline_export(tmp_path):
    binary = _binary()
    if binary is None:
        pytest.skip("no tripletrail binary: set TRIPLETRAIL_BIN")
    import sys

    # The script, run in process, writes what `tripletrail pipeline run` writes.
    _pipeline_folder(tmp_path / "cli")
    subprocess.run([binary, "pipeline", "run", "pipeline.yaml"], cwd=tmp_path / "cli",
                   check=True, capture_output=True)
    _pipeline_folder(tmp_path / "py")
    script = subprocess.run([binary, "pipeline", "export", "pipeline.yaml", "--to", "python"],
                            cwd=tmp_path / "py", check=True, capture_output=True, text=True).stdout
    (tmp_path / "py/run.py").write_text(script)
    subprocess.run([sys.executable, "run.py"], cwd=tmp_path / "py", check=True)
    for f in ["out/all.nq", "out/step.nt"]:
        assert _sorted_lines(tmp_path / "py" / f) == _sorted_lines(tmp_path / "cli" / f), f
    assert len(_sorted_lines(tmp_path / "py/out/step.nt")) == 2

    # The DAG's tasks, run in order as Airflow would, on a dataset on disk.
    _pipeline_folder(tmp_path / "af")
    dag = subprocess.run([binary, "pipeline", "export", "pipeline.yaml", "--to", "airflow",
                          "--location", str(tmp_path / "af-kg")],
                         cwd=tmp_path / "af", check=True, capture_output=True, text=True).stdout
    tasks = []

    class Operator:
        def __init__(self, task_id, bash_command, env=None, append_env=False):
            tasks.append((task_id, bash_command, env))

        def __rshift__(self, other):
            return other

    class Dag:
        def __init__(self, **kwargs):
            pass

        def __enter__(self):
            return self

        def __exit__(self, *args):
            pass

    import types

    fake = {
        "airflow": types.SimpleNamespace(DAG=Dag),
        "airflow.providers.standard.operators.bash": types.SimpleNamespace(BashOperator=Operator),
        "pendulum": types.SimpleNamespace(datetime=lambda *a, **k: None),
    }
    saved = {k: sys.modules.get(k) for k in fake}
    sys.modules.update(fake)
    try:
        exec(compile(dag.replace('TRIPLETRAIL = "tripletrail"', f"TRIPLETRAIL = {binary!r}"), "dag.py", "exec"), {})
    finally:
        for k, v in saved.items():
            if v is None:
                sys.modules.pop(k)
            else:
                sys.modules[k] = v
    assert [t[0] for t in tasks] == ["load_1", "enrich", "rules", "validate_4", "export_5", "export_6"]
    for task_id, command, env in tasks:
        # Airflow renders the params into the environment.
        env = dict(os.environ, **{k: "NO" for k in env})
        subprocess.run(["bash", "-c", command], cwd=tmp_path / "af", env=env, check=True, capture_output=True)
    for f in ["out/all.nq", "out/step.nt"]:
        assert _sorted_lines(tmp_path / "af" / f) == _sorted_lines(tmp_path / "cli" / f), f


def test_load_with_a_base_iri(server):
    # #2041: ignored for the formats with graphs.
    ds = tripletrail.connect(server, dataset="ds")
    ds.update("DROP SILENT ALL")
    ds.load("<http://g/> { <x> <y> <z> . } <x> <y> 1 .", "trig", base_iri="http://base/")
    ds.load("<x> <y> 2 .", "ttl", base_iri="http://base/")
    lines = sorted(ds.dump().decode().splitlines())
    assert [l.split(" ")[0] for l in lines] == ["<http://base/x>"] * 3
    assert sum("<http://base/z> <http://g/>" in l for l in lines) == 1


def test_answers_that_break_off():
    # #2040: http.client.IncompleteRead, which is no TimeoutError and no OSError.
    import http.server
    import threading
    import time

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_POST(self):
            self.rfile.read(int(self.headers["Content-Length"]))
            self.send_response(200)
            self.send_header("Content-Type", "application/sparql-results+json")
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            self.wfile.write(b'5\r\n{"hea\r\n')
            self.wfile.flush()
            time.sleep(0.3)
            self.close_connection = True

        def log_message(self, *args):
            pass

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as fake:
        threading.Thread(target=fake.serve_forever, daemon=True).start()
        ds = tripletrail.connect(f"http://127.0.0.1:{fake.server_port}", dataset="ds")
        with pytest.raises(TimeoutError, match="0.2 s"):
            ds.query("SELECT * { ?s ?p ?o }", timeout=0.2)
        for timeout in (None, 60):
            with pytest.raises(remote.RemoteError, match="broke off") as e:
                ds.query("SELECT * { ?s ?p ?o }", timeout=timeout)
            assert e.value.__cause__ is not None
        fake.shutdown()


def test_a_read_from_a_replica_that_lags_sees_the_write_whose_version_it_gives(tmp_path):
    """#2099: the replica follows its leader through a proxy that can hold the leader's answers."""
    binary = _binary()
    if binary is None:
        pytest.skip("no tripletrail binary: set TRIPLETRAIL_BIN")
    flowing = threading.Event()
    flowing.set()
    servers = []

    def start(*args):
        log = open(tmp_path / f"log{len(servers)}", "w+")
        servers.append((subprocess.Popen([binary, "serve", "--bind", "127.0.0.1:0", *args], stderr=log), log))
        for _ in range(600):
            found = re.search(r"listening on (http://[^/ ]+)", pathlib.Path(log.name).read_text())
            try:
                if found:
                    urllib.request.urlopen(found.group(1) + "/$/ready").close()
                    return found.group(1)
            except urllib.error.HTTPError as e:
                e.close()  # 503: a dataset is still being opened
            time.sleep(0.05)
        raise AssertionError(pathlib.Path(log.name).read_text())

    class Between(BaseHTTPRequestHandler):
        def do_GET(self):
            asked = urllib.request.Request(
                leader_url + self.path, headers={"Authorization": self.headers["Authorization"]}
            )
            try:
                answer = urllib.request.urlopen(asked)
            except urllib.error.HTTPError as e:
                answer = e
            except OSError:
                return
            with answer:
                body = answer.read()
            flowing.wait()
            self.send_response(answer.status)
            for name, value in answer.headers.items():
                if name.lower() not in ("content-length", "transfer-encoding", "connection"):
                    self.send_header(name, value)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    between = ThreadingHTTPServer(("127.0.0.1", 0), Between)
    between.daemon_threads = True
    threading.Thread(target=between.serve_forever, daemon=True).start()
    try:
        leader_url = start("--location", str(tmp_path / "leader"), "--dataset", "kg", "--admin-token", "t")
        leader = remote.connect(leader_url, dataset="kg", token="t")
        assert leader.last_version is None
        assert leader.update("INSERT DATA { <http://e/a> <http://e/p> 1 }") == {"added": 1, "removed": 0}
        first = leader.last_version
        replica_url = start(
            "--location", str(tmp_path / "replica"), "--follow-token", "t",
            "--follow", f"kg=http://127.0.0.1:{between.server_port}/kg",
        )
        replica = remote.connect(replica_url, dataset="kg")
        assert replica.query("ASK { <http://e/a> <http://e/p> 1 }", min_version=first)

        flowing.clear()
        leader.load("<http://e/a> <http://e/p> 2 .", "text/turtle")
        assert leader.last_version != first and leader.last_replicas is None
        ask = "ASK { <http://e/a> <http://e/p> 2 }"
        assert not replica.query(ask)
        threading.Timer(0.3, flowing.set).start()
        assert replica.query(ask, min_version=leader.last_version)
        assert b'"2"' in replica.dump(min_version=leader.last_version)

        # The version of another leader is an error, not an old answer.
        with pytest.raises(remote.RemoteError, match="timeline") as refused:
            replica.query(ask, min_version="00:" + leader.last_version.split(":", 1)[1])
        assert refused.value.status == 503
    finally:
        flowing.set()
        for process, log in reversed(servers):
            process.terminate()
            process.wait(timeout=30)
            log.close()
        between.shutdown()
        between.server_close()


def test_the_newest_version_is_kept():
    later = remote._is_later
    assert later("t:2:5", "t:1:900") and later("t:1:100", "t:1:99")
    assert not later("t:1:99", "t:1:99") and not later("t:9:9", "u:1:1") and not later(None, "t:1:1")
